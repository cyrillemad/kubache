//! A real child process exits without destructors in the middle of replay.
//! Uses the on-disk fixture, never a game installation or a world directory.
use super::*;
use std::process::{self, Command};

struct Interrupted {
    disk: std::mem::ManuallyDrop<Disk>,
    stop: usize,
}

impl Storage for Interrupted {
    fn read_durable(&mut self, c: Column) -> io::Result<Image> {
        self.disk.read_durable(c)
    }

    fn replace(&mut self, c: Column, old: &Image, new: &Image) -> io::Result<()> {
        self.disk.replace(c, old, new)?;
        if self.disk.writes == self.stop {
            process::exit(73);
        }
        Ok(())
    }
}

#[test]
fn process_exit_between_column_writes() {
    const KEY: &str = "KUBACHE_TEST_EXCHANGE_CHILD";
    if let Ok(value) = std::env::var(KEY) {
        let (pid, stop) = value.split_once(':').unwrap();
        let pid = pid.parse::<u32>().unwrap();
        let stop = stop.parse::<usize>().unwrap();
        let root = std::env::temp_dir().join(format!("kubache-exchange-{pid}-restart"));
        let mut child = Interrupted {
            disk: std::mem::ManuallyDrop::new(Disk {
                root: root.clone(),
                writes: 0,
                fail: None,
                ignore: false,
            }),
            stop,
        };
        let tx = batch(&child.disk);
        tx.prepare(&root, &mut child).unwrap();
        if stop == 0 {
            process::exit(73);
        }
        recover(&root, S, &mut child).unwrap();
        panic!("no interruption");
    }

    for stop in 0..=3 {
        let mut disk = Disk::new("restart");
        let dir = disk.root.clone();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "math::exchange::tests::restart::process_exit_between_column_writes",
                "--test-threads=1",
            ])
            .env(KEY, format!("{}:{stop}", process::id()))
            .output()
            .unwrap();
        assert_eq!(status.status.code(), Some(73), "{status:?}");
        assert!(dir.join("pending.wal").exists());
        assert_eq!(recover(&dir, S, &mut disk).unwrap(), 3 - stop);
        assert_eq!(recover(&dir, S, &mut disk).unwrap(), 0);
        let counts = [-1, 0, 1].map(|x| {
            let img = disk.read_durable([x, 0]).unwrap();
            assert_eq!(img.revision, 43);
            img.data[0]
        });
        assert_eq!(counts, [0, 0, 129]);
        assert_eq!(counts.map(u32::from).iter().sum::<u32>(), 129);
    }
}
