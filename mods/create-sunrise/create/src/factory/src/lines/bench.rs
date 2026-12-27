//! Microbench (plan F1, task 7): 10 000 lines of 20 items, asleep and moving. Run in release:
//!
//! `cargo test --release --manifest-path mods/create-sunrise/create/src/factory/Cargo.toml
//!  --target-dir .local/fp-tests -- --ignored --nocapture lines_bench`

use std::time::Instant;

use super::*;
use crate::surroundings::{FunnelOnBelt, Process, TunnelStep};

const LINES: usize = 10_000;
const ITEMS: usize = 20;

/// A world with nothing on the belts: one ending for all, ejected items noted to go round again.
struct Plain {
    ending: Ending,
    ejected: Vec<(LineId, ItemId, u8)>,
}

impl Surroundings for Plain {
    fn ending(&mut self, _: LineId) -> Ending {
        self.ending
    }
    fn insert_at_end(&mut self, _: LineId, _: &ItemView) -> u8 {
        0
    }
    fn process(&mut self, _: LineId, _: u8, _: &ItemView, _: bool) -> Option<Process> {
        None
    }
    fn eject(&mut self, line: LineId, item: &ItemView) {
        self.ejected.push((line, item.item, item.count));
    }
    fn tunnel(&mut self, _: LineId, _: u8, _: &ItemView) -> (TunnelStep, u8) {
        (TunnelStep::Pass, 0)
    }
    fn funnel(&mut self, _: LineId, _: u8) -> Option<FunnelOnBelt> {
        None
    }
    fn funnel_insert(&mut self, _: LineId, _: u8, _: &ItemView) -> u8 {
        0
    }
    fn points(&mut self, _: LineId) -> Points {
        Points {
            machines: 0,
            funnels: 0,
            tunnels: 0,
        }
    }
}

fn filled(speed: f32) -> (Lines, Vec<LineId>, Journal) {
    let mut lines = Lines::new();
    let mut journal = Journal::default();
    let mut ids = Vec::with_capacity(LINES);
    for n in 0..LINES {
        let l = lines.create(LineShape {
            controller: [n as i32, 64, 0],
            length: ITEMS as u8,
            facing: Dir::South,
            slope: Slope::Horizontal,
        });
        lines.set_speed(l, speed, &mut journal);
        for k in 0..ITEMS {
            lines.queue_insert(
                l,
                NewItem {
                    item: ItemId((k % 7) as u32),
                    count: 16,
                    pos: k as f32,
                    side: 0.0,
                    from: None,
                    tag: 0,
                },
            );
        }
        ids.push(l);
    }
    (lines, ids, journal)
}

#[test]
#[ignore = "microbench: run in release with --ignored --nocapture"]
fn lines_bench() {
    // Asleep: every item stands at a blocked end or behind another.
    let (mut lines, ids, mut journal) = filled(0.1);
    let mut world = Plain {
        ending: Ending::Blocked,
        ejected: Vec::new(),
    };
    for _ in 0..20 {
        lines.tick(&mut world, &mut journal);
        journal.records.clear();
    }
    let awake = ids.iter().filter(|&&l| lines.is_awake(l)).count();
    assert_eq!(awake, 0, "all settled and asleep");
    let ticks = 10_000;
    let t = Instant::now();
    for _ in 0..ticks {
        lines.tick(&mut world, &mut journal);
    }
    let asleep_ns = t.elapsed().as_nanos() as f64 / f64::from(ticks);
    assert!(journal.records.is_empty());

    // Moving: everything goes, the first item of each line falls off the end every 20 ticks
    // and is put back at the start.
    let (mut lines, ids, mut journal) = filled(0.05);
    let mut world = Plain {
        ending: Ending::Eject,
        ejected: Vec::new(),
    };
    let step = |lines: &mut Lines, world: &mut Plain, journal: &mut Journal| {
        lines.tick(world, journal);
        journal.records.clear();
        for (l, item, count) in world.ejected.drain(..) {
            lines.queue_insert(
                l,
                NewItem {
                    item,
                    count,
                    pos: 0.0,
                    side: 0.0,
                    from: None,
                    tag: 0,
                },
            );
        }
    };
    for _ in 0..40 {
        step(&mut lines, &mut world, &mut journal);
    }
    let ticks = 400;
    let t = Instant::now();
    for _ in 0..ticks {
        step(&mut lines, &mut world, &mut journal);
    }
    let moving_ns = t.elapsed().as_nanos() as f64 / f64::from(ticks);
    let on: usize = ids.iter().map(|&l| lines.items(l).count()).sum();
    let awake = ids.iter().filter(|&&l| lines.is_awake(l)).count();
    let per_item = moving_ns / (LINES * ITEMS) as f64;
    println!(
        "lines_bench: {LINES} lines × {ITEMS} items\n  asleep: {asleep_ns:.0} ns a tick\n  \
         moving: {:.3} ms a tick, {per_item:.2} ns an item ({on} items on lines, {awake} awake)",
        moving_ns / 1e6
    );
    assert!(on >= LINES * (ITEMS - 1), "items go round, none lost: {on}");
}
