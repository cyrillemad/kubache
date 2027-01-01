use super::*;
use crate::tests::{DIM, STOP, World, open};
use factory::{Dir, save::SavedItem};
use std::process::{self, Command};

const C: Pos = [3, 8, 0];
const SOURCE: Pos = [3, 9, -1];
const TARGET: Pos = [3, 9, 16];
const PRESS: Pos = [3, 10, 2];
const INLET: Pos = [3, 9, 0];
const OUTLET: Pos = [3, 9, 15];
const COLS: [Column; 3] = [[0, -1], [0, 0], [0, 1]];

fn expected() -> SavedLine {
    SavedLine {
        controller: C,
        positive: true,
        items: vec![SavedItem {
            key: INPUT.into(),
            count: 1,
            pos: 0.2,
            side: 0.,
            locked: false,
            angle: 0,
            inserted_at: 0,
            inserted_from: Some(Dir::South),
            assembly: None,
        }],
    }
}

fn window(through: u64) -> Window {
    Window {
        tick: 1,
        next_exit: 98,
        through,
        fields: [
            3,
            8,
            0,
            16,
            2,
            3,
            0,
            0.2f32.to_bits() as i32,
            96f32.to_bits() as i32,
            0,
            0,
            0,
            0,
            8,
            65,
            1665,
            25,
            0,
        ],
    }
}

fn stack(id: &str, slot: i8, count: i32) -> Tag {
    Tag::compound([
        ("Slot", Tag::Byte(slot)),
        ("id", Tag::String(id.into())),
        ("count", Tag::Int(count)),
    ])
}

fn block(id: &str, [x, y, z]: Pos, extra: &[(&str, Tag)]) -> Tag {
    let base = [
        ("x", Tag::Int(x)),
        ("y", Tag::Int(y)),
        ("z", Tag::Int(z)),
        ("id", Tag::String(id.into())),
        ("create:fields", Tag::Byte(1)),
    ];
    Tag::compound(base.into_iter().chain(extra.iter().cloned()))
}

fn initial() -> Snapshots {
    let mut world = Snapshots::new();
    for [x, z] in COLS {
        let entities = match z {
            -1 => vec![block(
                "minecraft:chest",
                SOURCE,
                &[(
                    "Items",
                    Tag::List(vec![stack(INPUT, 0, 64), stack(INPUT, 4, 1)]),
                )],
            )],
            1 => vec![block(
                "minecraft:barrel",
                TARGET,
                &[("Items", Tag::List(vec![stack(OUTPUT, 7, 63)]))],
            )],
            _ => {
                let mut v = (0..16)
                    .map(|i| block("create:kinetic", [3, 8, i], &[]))
                    .collect::<Vec<_>>();
                v.push(block(
                    "create:kinetic",
                    PRESS,
                    &[
                        ("Running", Tag::Byte(0)),
                        ("Mode", Tag::Int(0)),
                        ("Finished", Tag::Byte(0)),
                        ("Ticks", Tag::Int(0)),
                        ("NeedsUpdate", Tag::Byte(1)),
                    ],
                ));
                v.push(block(
                    "create:kinetic",
                    INLET,
                    &[("TransferCooldown", Tag::Int(8))],
                ));
                v.push(block("create:kinetic", OUTLET, &[]));
                v
            }
        };
        let mut fields = vec![
            ("Status", Tag::String("minecraft:full".into())),
            ("xPos", Tag::Int(x)),
            ("zPos", Tag::Int(z)),
            ("block_entities", Tag::List(entities)),
            ("custom", Tag::Long(600)),
        ];
        if z == 0 {
            let other = SavedLine {
                controller: [10, 8, 4],
                ..expected()
            };
            let value = Tag::compound([
                ("format", Tag::Int(save::FORMAT.into())),
                ("lines", Tag::ByteArray(save::encode(&[expected(), other]))),
            ]);
            let belt = Tag::compound([("value", value)]);
            let create = Tag::compound([("belts", belt)]);
            fields.push(("sunrise:attachments", Tag::compound([("create", create)])));
        }
        world.insert(
            [x, z],
            NamedTag {
                name: "".into(),
                tag: Tag::compound(fields),
            },
        );
    }
    world
}

fn read(w: &World) -> Snapshots {
    let mut save = w.open();
    COLS.into_iter()
        .map(|c| (c, save.read_exclusive_column(c).unwrap()))
        .collect()
}

fn verify(mut world: Snapshots, w: Window) {
    let p = w.project(&expected()).unwrap();
    let (lines, i) = line(world.get_mut(&[0, 0]).unwrap(), C).unwrap();
    assert_eq!(lines[i], p.line);
    assert_eq!(
        lines[1],
        SavedLine {
            controller: [10, 8, 4],
            ..expected()
        }
    );
    let press = kinetic(&mut world, PRESS).unwrap();
    assert_eq!(press.get("NeedsUpdate"), Some(&Tag::Byte(1)));
    assert_eq!(press.get("Ticks"), Some(&Tag::Int(p.ticks)));
    assert_eq!(press.get("Mode"), Some(&Tag::Int(p.mode)));
    assert_eq!(press.get("Running"), Some(&Tag::Byte(p.running as i8)));
    assert_eq!(press.get("Finished"), Some(&Tag::Byte(p.finished as i8)));
    assert_eq!(
        kinetic(&mut world, INLET)
            .unwrap()
            .get("TransferCooldown")
            .unwrap_or(&Tag::Int(0)),
        &Tag::Int(p.cooldown as i32)
    );
    let mut sum = lines[i]
        .items
        .iter()
        .map(|i| u32::from(i.count))
        .sum::<u32>();
    for (pos, id, n) in [
        (SOURCE, INPUT, 65 - p.taken),
        (TARGET, OUTPUT, 63 + p.given),
    ] {
        let e = entity(world.get_mut(&column(pos)).unwrap(), pos).unwrap();
        let Some(Tag::List(items)) = e.get("Items") else {
            panic!()
        };
        let mut count = 0;
        for item in items {
            assert_eq!(item.get("id"), Some(&Tag::String(id.into())));
            let Some(Tag::Int(q @ 1..=64)) = item.get("count") else {
                panic!()
            };
            count += *q as u32;
        }
        assert_eq!(count, n);
        sum += n;
        if pos == TARGET && n == 129 {
            assert_eq!(
                items,
                &vec![
                    stack(OUTPUT, 7, 64),
                    stack(OUTPUT, 0, 64),
                    stack(OUTPUT, 1, 1)
                ]
            );
        }
    }
    assert_eq!(sum, 129);
}

#[test]
fn press_restart_at_each_commit_boundary() {
    const CHILD: &str = "KUBACHE_TEST_PRESS_INTERRUPTION";
    if let Ok(value) = std::env::var(CHILD) {
        let (id, rest) = value.split_once(':').unwrap();
        let (tick, stop) = rest.split_once(':').unwrap();
        let w = window(tick.parse().unwrap());
        let id = u128::from_str_radix(id, 16).unwrap();
        let mut disk = open(std::env::temp_dir().join(format!("kubache-anvil-{id:032x}")));
        prepare(&mut disk, DIM, w, &expected()).unwrap();
        let stop: usize = stop.parse().unwrap();
        if stop == 0 {
            process::exit(73);
        }
        STOP.with(|n| n.set(stop));
        replay(&mut disk, DIM).unwrap();
        panic!("no interruption");
    }
    for tick in [102, 5000] {
        let w = window(tick);
        let p = w.project(&expected()).unwrap();
        if tick == 5000 {
            assert_eq!((p.taken, p.given, p.line.items.len()), (65, 66, 0));
        } else {
            assert!(p.taken > 0 && p.given > 0 && !p.line.items.is_empty());
        }
        for stop in 0..=3 {
            let world = World::from_records(initial());
            let id = world
                .0
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_prefix("kubache-anvil-")
                .unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "press::tests::press_restart_at_each_commit_boundary",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env(CHILD, format!("{id}:{tick}:{stop}"))
                .output()
                .unwrap();
            assert_eq!(child.status.code(), Some(73), "{child:?}");
            assert!(world.wal().exists());
            assert_eq!(
                world.open().recover_before_streaming(DIM).unwrap(),
                3 - stop
            );
            let committed = read(&world);
            verify(committed.clone(), w);
            assert_eq!(world.open().recover_before_streaming(DIM).unwrap(), 0);
            assert_eq!(read(&world), committed);
        }
        let world = World::from_records(initial());
        crate::tests::kill_writer(
            &world,
            "press::tests::press_restart_at_each_commit_boundary",
            CHILD,
            &format!("{tick}:9"),
        );
        let partial = read(&world);
        let old = initial();
        assert_ne!(partial[&COLS[0]], old[&COLS[0]]);
        assert_eq!(partial[&COLS[1]], old[&COLS[1]]);
        assert_eq!(partial[&COLS[2]], old[&COLS[2]]);
        assert_eq!(world.open().recover_before_streaming(DIM).unwrap(), 2);
        verify(read(&world), w);
        assert_eq!(world.open().recover_before_streaming(DIM).unwrap(), 0);
        verify(read(&world), w);
    }
}

#[test]
fn partially_processed_belt_and_passive_output_are_preserved() {
    for tick in [10, 21, 35, 102, 137] {
        let w = window(tick);
        let p = w
            .project(&expected())
            .unwrap_or_else(|| panic!("no projection for {tick}"));
        let world = World::from_records(initial());
        let n = transfer(&mut world.open(), DIM, w, &expected()).unwrap();
        assert_eq!(n, if p.given > 0 { 3 } else { 2 });
        verify(read(&world), w);
    }
}

#[test]
fn restart_in_flight_then_finish_matches_uninterrupted_run() {
    let w = window(102);
    let p = w.project(&expected()).unwrap();
    let world = World::from_records(initial());
    transfer(&mut world.open(), DIM, w, &expected()).unwrap();
    let mut snapshot = read(&world);
    let (lines, idx) = line(snapshot.get_mut(&column(C)).unwrap(), C).unwrap();
    assert!(!lines[idx].items.is_empty());
    assert!(transfer(&mut world.open(), DIM, w, &expected()).is_err());
    assert!(!world.wal().exists());
    assert_eq!(read(&world), snapshot);
    let mut next = window(5000);
    next.tick = w.through;
    next.next_exit += u64::from(p.given) * w.fields[16] as u64;
    next.fields[9..=13].copy_from_slice(&[
        p.mode,
        p.running as i32,
        p.finished as i32,
        p.ticks,
        p.cooldown as i32,
    ]);
    next.fields[14] -= p.taken as i32;
    next.fields[15] -= p.given as i32;
    transfer(&mut world.open(), DIM, next, &lines[idx]).unwrap();
    let reference = World::from_records(initial());
    transfer(&mut reference.open(), DIM, window(5000), &expected()).unwrap();
    assert_eq!(read(&world), read(&reference));
    verify(read(&world), window(5000));
}

#[test]
fn valid_checksum_cannot_authorize_an_extra_sheet() {
    let world = World::from_records(initial());
    let w = window(102);
    let before = initial();
    let mut after = before.clone();
    apply(&mut after, w, None).unwrap();
    let target = entity(after.get_mut(&column(TARGET)).unwrap(), TARGET).unwrap();
    let Some(Tag::List(items)) = target.get_mut("Items") else {
        panic!()
    };
    items.push(stack(OUTPUT, 18, 1));
    let (dir, epoch) = begin(&world.open()).unwrap();
    let mut tx = Exchange::new(epoch.scope(DIM));
    for (c, old) in before {
        tx.add(
            c,
            Image {
                revision: epoch.version(),
                data: encode(w, false, &old).unwrap(),
            },
            encode(w, true, &after[&c]).unwrap(),
        )
        .unwrap();
    }
    fs::write(dir.join("pending.wal"), tx.encode().unwrap()).unwrap();
    assert!(world.open().recover_before_streaming(DIM).is_err());
    assert!(world.wal().exists());
    assert_eq!(read(&world), initial());
}

#[test]
fn changed_read_only_target_blocks_recovery_before_debit() {
    let world = World::from_records(initial());
    prepare(&mut world.open(), DIM, window(21), &expected()).unwrap();
    let mut disk = world.open();
    let c = column(TARGET);
    let old = disk.read_exclusive_column(c).unwrap();
    let mut other = old.clone();
    *other.tag.get_mut("custom").unwrap() = Tag::Long(601);
    disk.replace_exclusive_column(c, &old, &other).unwrap();
    drop(disk);
    let before = read(&world);
    assert!(world.open().recover_before_streaming(DIM).is_err());
    assert_eq!(read(&world), before);
    assert!(world.wal().exists());
}

#[test]
fn stale_participants_never_publish_the_intent() {
    for case in 0..7 {
        let mut data = initial();
        let mut line = expected();
        let mut w = window(5000);
        match case {
            0 => *kinetic(&mut data, PRESS).unwrap().get_mut("Ticks").unwrap() = Tag::Int(10),
            1 => {
                *kinetic(&mut data, INLET)
                    .unwrap()
                    .get_mut("TransferCooldown")
                    .unwrap() = Tag::Int(1)
            }
            2 => line.items[0].pos = 0.3,
            3 => w.fields[14] -= 1,
            4 => w.fields[15] -= 1,
            5 => {
                let Tag::Compound(e) = kinetic(&mut data, C).unwrap() else {
                    panic!()
                };
                e.insert("Inventory".into(), Tag::compound([("legacy", Tag::Int(1))]));
            }
            _ => {
                let Tag::Compound(e) = kinetic(&mut data, OUTLET).unwrap() else {
                    panic!()
                };
                e.insert("TransferCooldown".into(), Tag::Int(4));
            }
        }
        let world = World::from_records(data.clone());
        assert!(
            transfer(&mut world.open(), DIM, w, &line).is_err(),
            "{case}"
        );
        assert!(!world.wal().exists());
        assert_eq!(read(&world), data);
    }
}
