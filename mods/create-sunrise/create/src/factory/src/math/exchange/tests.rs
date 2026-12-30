use super::*;
mod restart;
use std::fs;
const S: &str = "world-a/overworld";

struct Disk {
    root: std::path::PathBuf,
    writes: usize,
    fail: Option<usize>,
    ignore: bool,
}

impl Disk {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("kubache-exchange-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self {
            root: dir,
            writes: 0,
            fail: None,
            ignore: false,
        }
    }
    fn path(&self, c: Column) -> std::path::PathBuf {
        self.root.join(format!("{}-{}.bin", c[0], c[1]))
    }
    fn save(&self, c: Column, img: &Image) {
        let staging = self.path(c).with_extension("staging");
        let mut f = File::create(&staging).unwrap();
        f.write_all(&img.revision.to_le_bytes()).unwrap();
        f.write_all(&img.data).unwrap();
        f.sync_all().unwrap();
        drop(f);
        fs::rename(staging, self.path(c)).unwrap();
        sync_directory(&self.root).unwrap();
    }
}
impl Drop for Disk {
    fn drop(&mut self) {
        for file in fs::read_dir(&self.root).unwrap() {
            fs::remove_file(file.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.root).unwrap();
    }
}
impl Storage for Disk {
    fn read_durable(&mut self, c: Column) -> io::Result<Image> {
        let b = fs::read(self.path(c))?;
        let (rev, data) = b.split_at_checked(8).ok_or_else(invalid)?;
        Ok(Image {
            revision: u64::from_le_bytes(rev.try_into().unwrap()),
            data: data.to_vec(),
        })
    }
    fn replace(&mut self, c: Column, old: &Image, new: &Image) -> io::Result<()> {
        if &self.read_durable(c)? != old {
            return Err(conflict());
        }
        if self.ignore {
            return Ok(());
        }
        self.save(c, new);
        self.writes += 1;
        if Some(self.writes) == self.fail {
            return Err(io::Error::other("lost acknowledgement"));
        }
        Ok(())
    }
}

fn batch(d: &Disk) -> Exchange {
    let mut tx = Exchange::new(S.into());
    for (x, a, b) in [(-1, 65, 0), (0, 1, 0), (1, 63, 129)] {
        let c = [x, 0];
        let old = Image {
            revision: 42,
            data: vec![a],
        };
        d.save(c, &old);
        tx.add(c, old, vec![b]).unwrap();
    }
    tx
}

#[test]
fn every_partial_save_and_uncertain_commit_recovers_once() {
    for mask in 0u32..8 {
        let mut d = Disk::new("partial");
        let dir = d.root.clone();
        let tx = batch(&d);
        tx.prepare(&dir, &mut d).unwrap();
        assert!(tx.prepare(&dir, &mut d).is_err());
        for (i, (&c, (_, new))) in tx.changes.iter().enumerate() {
            if mask & (1 << i) != 0 {
                d.save(c, new);
            }
        }
        let log = fs::read(dir.join("pending.wal")).unwrap();
        drop(tx);
        d.fail = Some(1);
        if mask != 7 {
            assert!(recover(&dir, S, &mut d).is_err());
        }
        d.fail = None;
        recover(&dir, S, &mut d).unwrap();
        assert_eq!(recover(&dir, S, &mut d).unwrap(), 0);
        // A crash before directory synchronization can bring the log back.
        fs::write(dir.join("pending.wal"), log).unwrap();
        assert_eq!(recover(&dir, S, &mut d).unwrap(), 0);
        assert_eq!(d.writes, 3 - mask.count_ones() as usize);
        let counts = [-1, 0, 1].map(|x| d.read_durable([x, 0]).unwrap().data[0]);
        assert_eq!(counts, [0, 0, 129]);
    }
}

#[test]
fn stale_or_missing_participant_blocks_all_writes() {
    let mut d = Disk::new("conflict");
    let dir = d.root.clone();
    batch(&d).prepare(&dir, &mut d).unwrap();
    fs::remove_file(d.path([1, 0])).unwrap();
    assert!(recover(&dir, S, &mut d).is_err());
    d.save(
        [1, 0],
        &Image {
            revision: 44,
            data: vec![63],
        },
    );
    assert!(recover(&dir, S, &mut d).is_err());
    d.save(
        [1, 0],
        &Image {
            revision: 43,
            data: vec![128],
        },
    );
    assert!(recover(&dir, S, &mut d).is_err());
    assert_eq!(d.writes, 0);
    d.save(
        [1, 0],
        &Image {
            revision: 42,
            data: vec![63],
        },
    );
    d.ignore = true;
    assert!(recover(&dir, S, &mut d).is_err());
    assert!(dir.join("pending.wal").exists());
    d.ignore = false;
    assert_eq!(recover(&dir, S, &mut d).unwrap(), 3);
}

#[test]
fn malformed_intents_never_publish() {
    let mut d = Disk::new("corrupt");
    let dir = d.root.clone();
    let tx = batch(&d);
    let bytes = tx.encode().unwrap();
    assert_eq!(Exchange::decode(&bytes, S).unwrap(), tx);
    for i in 0..bytes.len() {
        assert!(Exchange::decode(&bytes[..i], S).is_err());
        let mut torn = bytes.clone();
        torn[i] ^= 1;
        assert!(Exchange::decode(&torn, S).is_err());
    }
    fs::write(dir.join("pending.wal"), &bytes).unwrap();
    assert!(recover(&dir, "another-world", &mut d).is_err());
    fs::write(dir.join("pending.wal"), &bytes[..12]).unwrap();
    assert!(recover(&dir, S, &mut d).is_err());
    assert_eq!(d.writes, 0);
    assert!(dir.join("pending.wal").exists());
}
