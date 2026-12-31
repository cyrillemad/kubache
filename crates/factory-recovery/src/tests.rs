use super::*;
use std::{
    process::{self, Command},
    sync::Once,
};
use sunrise_core::{
    nbt::{Limits, Tag},
    position::ChunkPos,
};
use sunrise_sim::save::LevelShape;
use sunrise_world::{
    compression::Compression,
    region::{ChunkRecord, RegionFile},
};

pub(crate) const DIM: &str = "minecraft:overworld";
const CHILD: &str = "KUBACHE_TEST_REGION_INTERRUPTION";
const BEFORE: [u8; 3] = [64, 1, 0];
const AFTER: [u8; 3] = [0, 64, 1];
static REGISTER: Once = Once::new();

thread_local! {
    pub(crate) static STOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub(super) fn interrupt_after_write() {
    STOP.with(|n| match n.get() {
        0 => (),
        1 => process::exit(73),
        k => n.set(k - 1),
    });
}

fn changes() -> [Change; 3] {
    std::array::from_fn(|i| Change {
        pos: [(i as i32 - 1) * 16 + 3, 64, 5],
        slot: 1,
        material: Material::IronIngot,
        before: BEFORE[i],
        after: AFTER[i],
    })
}

fn image(edit: Change, count: u8) -> NamedTag {
    let [x, y, z] = edit.pos;
    let items = if count == 0 {
        vec![]
    } else {
        vec![Tag::compound([
            ("Slot", Tag::Byte(1)),
            ("id", Tag::String("minecraft:iron_ingot".into())),
            ("count", Tag::Int(count.into())),
        ])]
    };
    let id = if x < 0 {
        "minecraft:chest"
    } else {
        "minecraft:barrel"
    };
    NamedTag {
        name: "".into(),
        tag: Tag::compound([
            ("xPos", Tag::Int(x >> 4)),
            ("zPos", Tag::Int(z >> 4)),
            ("Status", Tag::String("minecraft:full".into())),
            ("untouched", Tag::LongArray(vec![i64::MAX, -15])),
            (
                "block_entities",
                Tag::List(vec![Tag::compound([
                    ("x", Tag::Int(x)),
                    ("y", Tag::Int(y)),
                    ("z", Tag::Int(z)),
                    ("id", Tag::String(id.into())),
                    ("Items", Tag::List(items)),
                    ("CustomName", Tag::String("factory".into())),
                ])]),
            ),
        ]),
    }
}

pub(crate) struct World(pub(crate) PathBuf);
impl World {
    fn new() -> Self {
        Self::from_records(
            changes()
                .into_iter()
                .map(|edit| (edit.column(), image(edit, edit.before))),
        )
    }
    pub(crate) fn from_records(records: impl IntoIterator<Item = (Column, NamedTag)>) -> Self {
        REGISTER.call_once(install);
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).unwrap();
        let root =
            std::env::temp_dir().join(format!("kubache-anvil-{:032x}", u128::from_le_bytes(bytes)));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("region")).unwrap();
        for ([x, z], tag) in records {
            let path = root.join(format!("region/r.{}.{}.mca", x >> 5, z >> 5));
            let record =
                ChunkRecord::from_nbt(&tag, Compression::Zlib, 0, Limits::saved()).unwrap();
            let mut file = RegionFile::open_writable(path, true).unwrap();
            file.write(ChunkPos::new(x, z), &record).unwrap();
            file.sync_all().unwrap();
        }
        Self(root)
    }
    pub(crate) fn open(&self) -> SaveDir {
        open(self.0.clone())
    }
    pub(crate) fn wal(&self) -> PathBuf {
        self.0.join(JOURNAL_DIR).join("pending.wal")
    }
    fn check(&self, counts: [u8; 3]) {
        let mut disk = self.open();
        for (edit, n) in changes().into_iter().zip(counts) {
            assert_eq!(
                disk.read_exclusive_column(edit.column()).unwrap(),
                image(edit, n)
            );
        }
    }
}
pub(crate) fn open(root: PathBuf) -> SaveDir {
    let mut disk = SaveDir::new(root, LevelShape::OVERWORLD, None);
    disk.mark_server_owned();
    disk
}
impl Drop for World {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn process_exit_between_anvil_writes() {
    if let Ok(value) = std::env::var(CHILD) {
        let (id, stop) = value.split_once(':').unwrap();
        let id = u128::from_str_radix(id, 16).unwrap();
        let mut disk = open(std::env::temp_dir().join(format!("kubache-anvil-{id:032x}")));
        prepare(&mut disk, DIM, &changes()).unwrap();
        let stop: usize = stop.parse().unwrap();
        if stop == 0 {
            process::exit(73);
        }
        STOP.with(|n| n.set(stop));
        replay(&mut disk, DIM).unwrap();
        panic!("missing interruption");
    }

    for stop in 0..=3 {
        let w = World::new();
        let id =
            w.0.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_prefix("kubache-anvil-")
                .unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::process_exit_between_anvil_writes",
                "--test-threads=1",
            ])
            .env(CHILD, format!("{id}:{stop}"))
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(73), "{child:?}");
        assert!(w.wal().exists());
        w.check(std::array::from_fn(|i| {
            if i < stop { AFTER[i] } else { BEFORE[i] }
        }));
        assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 3 - stop);
        assert!(!w.wal().exists());
        w.check(AFTER);
        assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 0);
        w.check(AFTER);
    }
}

pub(crate) fn kill_writer(w: &World, test: &str, variable: &str, suffix: &str) {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let id =
        w.0.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("kubache-anvil-")
            .unwrap();
    let trace = w.0.join("writer.log");
    fs::write(w.0.join(".sunrise-save-fault-armed"), []).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--test-threads=1", "--nocapture"])
        .current_dir(&w.0)
        .env(variable, format!("{id}:{suffix}"))
        .env("SUNRISE_CRASH_FIXTURE", "save-region:0,0")
        .stderr(Stdio::from(File::create(&trace).unwrap()))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let reached = loop {
        if fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains("save crash fixture reached region")
        {
            break true;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let _ = child.kill();
    child.wait().unwrap();
    assert!(reached, "{}", fs::read_to_string(trace).unwrap());
}

#[test]
fn kill_background_writer_after_payload_before_header() {
    let w = World::new();
    kill_writer(&w, "tests::process_exit_between_anvil_writes", CHILD, "9");
    // First region was forced. The second still references its old payload.
    w.check([0, 1, 0]);
    assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 2);
    w.check(AFTER);
    assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 0);
    w.check(AFTER);
}

#[test]
fn bad_balance_wrong_material_and_stale_slots_never_publish() {
    let w = World::new();
    for field in 0..5 {
        let mut bad = changes();
        match field {
            0 => bad[2].after = 2,
            1 => bad[2].material = Material::Andesite,
            2 => bad[1].slot = 9,
            3 => bad[2].after = 65,
            _ => bad[2].pos = bad[1].pos,
        }
        assert!(transfer(&mut w.open(), DIM, &bad).is_err());
        assert!(!w.wal().exists());
        w.check(BEFORE);
    }
    assert_eq!(transfer(&mut w.open(), DIM, &changes()).unwrap(), 3);
    w.check(AFTER);
}

#[test]
fn no_registered_recovery_never_publishes_pending_world() {
    // Registration belongs to the binary. Isolate this check from the
    // process-wide handler installed by other tests.
    const COLD: &str = "KUBACHE_TEST_COLD_OPEN";
    if std::env::var_os(COLD).is_none() {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::no_registered_recovery_never_publishes_pending_world",
            ])
            .env(COLD, "yes")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        return;
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).unwrap();
    let w = World(
        std::env::temp_dir().join(format!("kubache-cold-{:032x}", u128::from_le_bytes(bytes))),
    );
    fs::create_dir(&w.0).unwrap();
    assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 0);
    fs::create_dir(w.0.join(JOURNAL_DIR)).unwrap();
    fs::write(w.wal(), b"unknown-intent").unwrap();
    let e = w.open().recover_before_streaming(DIM).unwrap_err();
    assert!(e.to_string().contains("recovery-enabled"));
    assert_eq!(fs::read(w.wal()).unwrap(), b"unknown-intent");
}

#[test]
fn refuse_component_stacks_and_reject_corrupt_log() {
    let w = World::new();
    let first = changes()[0];
    let plain = image(first, 64);
    let mut special = plain.clone();
    let Some(Tag::List(entities)) = special.tag.get_mut("block_entities") else {
        panic!()
    };
    let Some(Tag::List(items)) = entities[0].get_mut("Items") else {
        panic!()
    };
    let Tag::Compound(item) = &mut items[0] else {
        panic!()
    };
    item.insert(
        "components".into(),
        Tag::compound([("example:colour", Tag::Int(3))]),
    );
    w.open()
        .replace_exclusive_column(first.column(), &plain, &special)
        .unwrap();
    assert!(transfer(&mut w.open(), DIM, &changes()).is_err());
    assert!(!w.wal().exists());
    w.open()
        .replace_exclusive_column(first.column(), &special, &plain)
        .unwrap();
    prepare(&mut w.open(), DIM, &changes()).unwrap();
    let mut data = fs::read(w.wal()).unwrap();
    data.pop();
    fs::write(w.wal(), &data).unwrap();
    assert!(w.open().recover_before_streaming(DIM).is_err());
    assert_eq!(fs::read(w.wal()).unwrap(), data);
    w.check(BEFORE);
}

#[test]
fn proto_or_missing_column_cannot_be_filled_during_recovery() {
    let w = World::new();
    let last = changes()[2];
    let full = image(last, 0);
    let mut proto = full.clone();
    *proto.tag.get_mut("Status").unwrap() = Tag::String("minecraft:features".into());
    w.open()
        .replace_exclusive_column(last.column(), &full, &proto)
        .unwrap();
    assert!(transfer(&mut w.open(), DIM, &changes()).is_err());
    assert!(!w.wal().exists());
    assert_eq!(
        w.open().read_exclusive_column(last.column()).unwrap(),
        proto
    );
    let mut absent = changes();
    absent[2].pos[0] = 512;
    assert!(transfer(&mut w.open(), DIM, &absent).is_err());
    assert!(!w.wal().exists());
    assert!(!w.0.join("region/r.1.0.mca").exists());
    let first = changes()[0];
    assert_eq!(
        w.open().read_exclusive_column(first.column()).unwrap(),
        image(first, 64)
    );
}

#[test]
fn conflict_in_last_column_refuses_before_first_write() {
    let w = World::new();
    prepare(&mut w.open(), DIM, &changes()).unwrap();
    let last = changes()[2];
    w.open()
        .replace_exclusive_column(last.column(), &image(last, 0), &image(last, 7))
        .unwrap();
    assert!(w.open().recover_before_streaming(DIM).is_err());
    assert!(w.wal().exists());
    w.check([64, 1, 7]);
}

#[test]
fn failed_sync_stale_journal_and_wrong_dimension_block_open() {
    let w = World::new();
    prepare(&mut w.open(), DIM, &changes()).unwrap();
    let bytes = fs::read(w.wal()).unwrap();
    assert!(
        w.open()
            .recover_before_streaming("minecraft:the_nether")
            .is_err()
    );
    let mut disk = w.open();
    disk.inject_sync_error_for_test(io::Error::other("forced sync failure"));
    assert!(disk.recover_before_streaming(DIM).is_err());
    drop(disk);
    assert!(w.wal().exists());
    w.check(BEFORE);
    assert_eq!(w.open().recover_before_streaming(DIM).unwrap(), 3);
    fs::write(w.wal(), bytes).unwrap();
    assert!(w.open().recover_before_streaming(DIM).is_err());
    w.check(AFTER);
}
