//! Behaviour of one line: the basics, and the single-belt tests of the engine's `Inventory::tick`
//! (`E/belt.rs`), ported to `Lines` (design 4.9). Every test feeds its journal to a `Ledger` and
//! checks the balance after each tick.

use super::fake::{Fake, Machine};
use super::*;
use crate::ledger::Ledger;
use crate::surroundings::{Ending, FunnelOnBelt, Points, TunnelStep};

/// 96 rpm: 0.2 blocks a tick (`movement_speed`).
const RPM96: f32 = 96.0 / 480.0;
/// 32 rpm.
const RPM32: f32 = 32.0 / 480.0;

fn shape(length: u8) -> LineShape {
    LineShape {
        controller: [0, 64, 0],
        length,
        facing: Dir::South,
        slope: Slope::Horizontal,
    }
}

fn ni(item: u32, count: u8, pos: f32) -> NewItem {
    NewItem {
        item: ItemId(item),
        count,
        pos,
        side: 0.0,
        from: None,
        tag: 0,
    }
}

/// Lines, a journal and a ledger that sees every record.
struct Bench {
    lines: Lines,
    journal: Journal,
    ledger: Ledger,
}

impl Bench {
    fn new() -> Bench {
        Bench {
            lines: Lines::new(),
            journal: Journal::default(),
            ledger: Ledger::default(),
        }
    }

    fn line(&mut self, length: u8, speed: f32, items: &[NewItem]) -> LineId {
        let mut s = shape(length);
        s.controller[0] = self.lines.live().count() as i32;
        let l = self.lines.create(s);
        self.lines.set_speed(l, speed, &mut self.journal);
        for i in items {
            self.lines.queue_insert(l, *i);
        }
        self.flush();
        l
    }

    fn flush(&mut self) {
        for r in self.journal.drain() {
            self.ledger.record(&r);
        }
        self.ledger.check(&self.lines).unwrap();
    }

    fn tick(&mut self, world: &mut Fake) {
        self.lines.tick(world, &mut self.journal);
        self.flush();
    }

    fn ticks(&mut self, world: &mut Fake, n: usize) {
        for _ in 0..n {
            self.tick(world);
        }
    }

    fn items(&self, l: LineId) -> Vec<ItemView> {
        self.lines.items(l).collect()
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn side_entry_centres_by_travel_in_both_directions() {
    for speed in [RPM32, -RPM32, RPM96, -RPM96] {
        for side in [-0.675, 0.675] {
            let mut b = Bench::new();
            let mut stack = ni(1, 3, 5.0);
            stack.side = side;
            let l = b.line(12, 0.0, &[stack]);
            let mut w = Fake::new(Ending::Blocked);
            b.tick(&mut w);
            let first = b.items(l)[0];
            assert_eq!(first.side, side);
            let target = (first.uid.belt_angle() - 180) as f32 / 1080.0;
            b.lines.set_speed(l, speed, &mut b.journal);
            b.tick(&mut w);
            let next = b.items(l)[0];
            assert!(close(next.pos, first.pos + speed));
            let expected = side + (target - side) * (speed.abs() * 6.0).min(1.0);
            assert!(close(next.side, expected));
            b.ticks(&mut w, 23);
            let last = b.items(l)[0];
            assert!(close(last.side, target));
            assert!(last.side.abs() <= 1.0 / 6.0 + 1e-5);
        }
    }
}

#[test]
fn create_and_line_at() {
    let mut lines = Lines::new();
    let a = lines.create(shape(4));
    let mut s = shape(3);
    s.controller = [5, 64, 5];
    let b = lines.create(s);
    assert_ne!(a, b);
    assert_eq!(lines.line_at([0, 64, 0]), Some(a));
    assert_eq!(lines.line_at([5, 64, 5]), Some(b));
    assert_eq!(lines.line_at([1, 1, 1]), None);
    assert_eq!(lines.items(a).count(), 0);
}

#[test]
fn insert_lands_next_tick() {
    let mut b = Bench::new();
    let l = b.line(4, 0.0, &[]);
    b.lines.queue_insert(l, ni(1, 3, 1.0));
    assert!(b.items(l).is_empty(), "not on the line before the tick");
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    let items = b.items(l);
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].item, items[0].count, items[0].pos), (ItemId(1), 3, 1.0));
}

#[test]
fn items_move_by_speed_and_read_from_the_start() {
    let mut b = Bench::new();
    let l = b.line(10, 0.1, &[ni(1, 1, 5.0), ni(2, 1, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    let items = b.items(l);
    assert_eq!(items[0].item, ItemId(2), "from the start of the line");
    assert!(close(items[0].pos, 1.1) && close(items[1].pos, 5.1));
    // Negative: both go back.
    b.lines.set_speed(l, -0.1, &mut b.journal);
    b.flush();
    b.ticks(&mut w, 2);
    let items = b.items(l);
    assert!(close(items[0].pos, 0.9) && close(items[1].pos, 4.9));
}

/// `E/belt.rs` `items_keep_a_block_apart_and_fall_off_the_end`.
#[test]
fn items_keep_a_block_apart_and_fall_off_the_end() {
    let mut b = Bench::new();
    let l = b.line(3, RPM96, &[ni(1, 1, 0.5), ni(2, 1, 0.0)]);
    let mut w = Fake::new(Ending::Eject);
    b.tick(&mut w);
    let items = b.items(l);
    assert!(close(items[1].pos, 0.7), "the one ahead moves");
    assert_eq!(items[0].pos, 0.0, "less than a block behind it waits");
    b.ticks(&mut w, 30);
    assert_eq!(w.ejected.len(), 2, "both thrown off the end");
    assert_eq!(w.ejected[0].item, ItemId(1), "the one ahead first");
    assert!(b.items(l).is_empty());
}

/// `E/belt.rs` `a_blocked_end_stops_items_short`.
#[test]
fn a_blocked_end_stops_items_short() {
    let mut b = Bench::new();
    let l = b.line(2, RPM96, &[ni(1, 1, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.ticks(&mut w, 40);
    assert!(close(b.items(l)[0].pos, 2.0 - 0.45));
}

#[test]
fn end_insert_takes_part_and_keeps_rest() {
    let mut b = Bench::new();
    let l = b.line(2, RPM96, &[ni(1, 10, 1.5)]);
    let mut w = Fake::new(Ending::Insert);
    w.end_takes = 4;
    // Tick 1 reaches 1.7; ticks 2 and 3 are at the insert margin and hand over 4 each.
    b.ticks(&mut w, 3);
    let items = b.items(l);
    assert!(close(items[0].pos, 2.0 - 0.25), "held at the insert margin");
    assert_eq!(items[0].count, 2, "4 a tick for two ticks");
    b.ticks(&mut w, 1);
    assert!(b.items(l).is_empty());
    assert_eq!(w.took[&ItemId(1)], 10);
}

/// `E/belt.rs` `removed_end_stack_blocks_for_the_rest_of_the_tick` (Java issue #27): the stack
/// that leaves at the end this tick still stops the one behind it for the rest of the tick.
#[test]
fn removed_end_stack_blocks_for_the_rest_of_the_tick() {
    for positive in [false, true] {
        for ending in [Ending::Insert, Ending::Eject] {
            let end = if ending == Ending::Insert { 4.75 } else { 5.0 };
            let lead_at = if positive { end } else { 5.0 - end };
            let at = lead_at + if positive { -1.0 } else { 1.0 };
            let speed = if positive { RPM32 } else { -RPM32 };
            let mut b = Bench::new();
            let l = b.line(5, speed, &[ni(1, 7, lead_at), ni(2, 16, at)]);
            let mut w = Fake::new(ending);
            w.end_takes = 64;
            b.tick(&mut w);
            let items = b.items(l);
            assert_eq!(items.len(), 1, "{positive} {ending:?}");
            assert_eq!(items[0].pos, at);
            b.tick(&mut w);
            assert_eq!(b.items(l)[0].pos, at + speed);
        }
    }
}

/// `E/belt.rs` `a_tunnel_takes_part_of_a_stack_as_it_enters_its_segment`.
#[test]
fn a_tunnel_takes_part_of_a_stack_as_it_enters_its_segment() {
    let mut b = Bench::new();
    let l = b.line(4, RPM96, &[ni(1, 5, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    w.tunnels.insert(2, (TunnelStep::Pass, 2));
    b.ticks(&mut w, 40);
    assert_eq!(w.calls.tunnel, 3, "asked once per segment entered: 1, 2, 3");
    assert_eq!(b.items(l)[0].count, 3);
    // A full tunnel holds the next stack before it.
    let l2 = b.line(4, RPM96, &[ni(2, 5, 0.0)]);
    w.tunnels.insert(2, (TunnelStep::Hold, 0));
    b.ticks(&mut w, 40);
    assert!(b.items(l2)[0].pos < 2.0, "waits before the full tunnel");
}

/// `E/belt.rs` `item_stuck_at_tunnel_stops_at_99_or_01_and_clears_stalled_that_tick`.
#[test]
fn item_stuck_at_tunnel_stops_at_99_or_01() {
    let mut b = Bench::new();
    let l = b.line(5, RPM32, &[ni(1, 4, 1.970_834_1)]);
    let mut w = Fake::new(Ending::Blocked);
    w.tunnels.insert(2, (TunnelStep::Stuck, 0));
    b.tick(&mut w);
    assert_eq!(b.items(l)[0].pos, 1.99);
    b.tick(&mut w);
    assert_eq!(b.items(l)[0].pos, 1.99);

    let mut b = Bench::new();
    let l = b.line(5, -RPM32, &[ni(1, 4, 2.029_166)]);
    let mut w = Fake::new(Ending::Blocked);
    w.tunnels.insert(1, (TunnelStep::Stuck, 0));
    b.ticks(&mut w, 2);
    assert_eq!(b.items(l)[0].pos, 2.01);

    let mut b = Bench::new();
    let l = b.line(5, RPM32, &[ni(1, 4, 1.970_834_1)]);
    let mut w = Fake::new(Ending::Blocked);
    w.tunnels.insert(2, (TunnelStep::Hold, 0));
    b.tick(&mut w);
    assert_eq!(b.items(l)[0].pos, 1.970_834_1, "hold keeps it where it is");
}

/// `E/belt.rs` `processing_holds_items_at_the_segment_centre`: held at 1.5 (plus 1/512) when it
/// crosses the centre on tick 8, turned into a sheet on the press's fifth ask, the sheet on the
/// line the tick after.
#[test]
fn processing_holds_items_at_the_segment_centre() {
    let mut b = Bench::new();
    let l = b.line(3, RPM96, &[ni(1, 1, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    w.machines.insert(
        1,
        Machine::Press {
            ticks: 4,
            outputs: vec![ni(9, 1, 1.5)],
        },
    );
    b.ticks(&mut w, 8);
    let items = b.items(l);
    assert!(items[0].locked);
    assert_eq!(items[0].pos, 1.5 + 1.0 / 512.0);
    b.ticks(&mut w, 5);
    let items = b.items(l);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].item, ItemId(9));
    assert!(!items[0].locked);
}

#[test]
fn empty_deployer_remainders_cannot_produce_another_item() {
    for speed in [RPM96, -RPM96] {
        let mut b = Bench::new();
        let pos = 1.5 - speed.signum() / 512.0;
        let l = b.line(3, speed, &[ni(1, 0, pos)]);
        let mut w = Fake::new(Ending::Blocked);
        w.machines.insert(
            1,
            Machine::Press {
                ticks: 1,
                outputs: vec![ni(9, 1, 1.5 + speed.signum() / 512.0)],
            },
        );
        b.ticks(&mut w, 5);
        assert!(w.gave.is_empty(), "processed a zero-count stack");
        assert_eq!(w.calls.process, 0);
        assert!(b.items(l).is_empty());
    }
}

#[test]
fn a_machine_that_eats_removes_the_item() {
    let mut b = Bench::new();
    let l = b.line(3, RPM96, &[ni(1, 6, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    w.machines.insert(1, Machine::Eat);
    b.ticks(&mut w, 10);
    assert!(b.items(l).is_empty());
    assert_eq!(w.took[&ItemId(1)], 6);
}

/// `E/belt.rs` `funnels_over_a_belt_take_what_passes_them`.
#[test]
fn funnels_over_a_belt_take_what_passes_them() {
    // A belt of four moving south; a funnel facing north over segment 2 (against the belt)
    // takes 3 of a stack of 5.
    let blocking = FunnelOnBelt {
        facing: Dir::North,
        powered: false,
        extended: false,
    };
    let mut b = Bench::new();
    let l = b.line(4, 0.1, &[ni(1, 5, 2.0)]);
    let mut w = Fake::new(Ending::Blocked);
    w.funnels.insert(2, (blocking, 3));
    b.ticks(&mut w, 6);
    assert_eq!(w.took[&ItemId(1)], 3);
    let items = b.items(l);
    assert_eq!((items[0].count, items[0].pos), (2, 2.5));
    // Room again: the rest goes in, and the stack leaves at once.
    w.funnels.insert(2, (blocking, 64));
    b.tick(&mut w);
    assert!(b.items(l).is_empty());
    // Powered, a blocking funnel still holds items but takes none.
    w.funnels.insert(
        2,
        (
            FunnelOnBelt {
                powered: true,
                ..blocking
            },
            64,
        ),
    );
    b.lines.queue_insert(l, ni(2, 1, 2.45));
    b.ticks(&mut w, 3);
    assert!(!w.took.contains_key(&ItemId(2)));
    assert_eq!(b.items(l)[0].pos, 2.5);

    // A pulling funnel beside the belt takes from items passing under it, and lets them go on.
    let mut b = Bench::new();
    let l = b.line(4, 0.1, &[ni(3, 2, 1.3)]);
    let mut w = Fake::new(Ending::Blocked);
    let beside = FunnelOnBelt {
        facing: Dir::East,
        powered: false,
        extended: false,
    };
    w.funnels.insert(1, (beside, 1));
    b.ticks(&mut w, 3);
    assert_eq!(w.took[&ItemId(3)], 1, "takes once, as the item crosses its entry");
    let items = b.items(l);
    assert_eq!(items[0].count, 1);
    assert!(items[0].pos > 1.5);
}

/// `E/belt.rs` `a_funnels_emptied_stack_lingers_one_tick_where_it_was_taken`, without the lingering
/// (plan, decision 3): an extended funnel facing against a belt moving at -32 rpm takes the whole
/// stack at its entry 2.999.
#[test]
fn an_extended_funnel_takes_at_its_shifted_entry() {
    let mut b = Bench::new();
    let l = b.line(5, -0.1, &[ni(1, 10, 2.6)]);
    let mut w = Fake::new(Ending::Blocked);
    let f = FunnelOnBelt {
        facing: Dir::South,
        powered: false,
        extended: true,
    };
    w.funnels.insert(2, (f, 0));
    b.tick(&mut w);
    assert!(close(b.items(l)[0].pos, 2.999), "held at the entry");
    w.funnels.insert(2, (f, 10));
    b.tick(&mut w);
    assert_eq!(w.took[&ItemId(1)], 10);
    assert!(b.items(l).is_empty());
}

/// `E/belt.rs` `the_handler_takes_from_the_segment_and_only_marks_when_empty`, as `extract`.
#[test]
fn extract_part_and_all() {
    let mut b = Bench::new();
    let l = b.line(4, 0.0, &[ni(1, 8, 2.25), ni(2, 3, 2.75)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    let gold = b.items(l)[0].uid;
    assert_eq!(b.lines.extract(l, gold, 0, &mut b.journal), None, "zero takes nothing");
    assert_eq!(
        b.lines.extract(l, gold, 5, &mut b.journal),
        Some((ItemId(1), 5))
    );
    b.flush();
    assert_eq!(b.items(l)[0].count, 3);
    assert_eq!(
        b.lines.extract(l, gold, 4, &mut b.journal),
        Some((ItemId(1), 3))
    );
    b.flush();
    let items = b.items(l);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].item, ItemId(2));
    assert_eq!(b.lines.extract(l, gold, 1, &mut b.journal), None, "gone");
}

#[test]
fn remove_returns_landed_and_queued() {
    let mut b = Bench::new();
    let l = b.line(4, 0.0, &[ni(1, 2, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    b.lines.queue_insert(l, ni(2, 5, 3.0));
    let all = b.lines.remove(l, &mut b.journal);
    b.flush();
    let mut got: Vec<_> = all.iter().map(|i| (i.item, i.count)).collect();
    got.sort();
    assert_eq!(got, vec![(ItemId(1), 2), (ItemId(2), 5)]);
    assert_eq!(b.lines.line_at([0, 64, 0]), None);
    // The queued one never lands anywhere.
    b.tick(&mut w);
    assert_eq!(b.lines.live().count(), 0);
}

#[test]
fn stale_line_id_sees_nothing() {
    let mut b = Bench::new();
    let old = b.line(4, 0.0, &[ni(1, 1, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    b.lines.remove(old, &mut b.journal);
    b.flush();
    let new = b.line(4, 0.0, &[ni(2, 1, 2.0)]);
    b.tick(&mut w);
    assert_eq!(new.index, old.index, "the slot is reused");
    assert_ne!(new, old);
    assert_eq!(b.lines.items(old).count(), 0);
    assert_eq!(b.items(new).len(), 1);
    let uid = b.items(new)[0].uid;
    assert_eq!(b.lines.extract(old, uid, 1, &mut b.journal), None);
    assert!(b.lines.remove(old, &mut b.journal).is_empty());
}

#[test]
fn reversing_keeps_spacing() {
    let mut b = Bench::new();
    let l = b.line(10, 0.3, &[ni(1, 1, 4.0), ni(2, 1, 5.0), ni(3, 1, 6.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.ticks(&mut w, 40);
    b.lines.set_speed(l, -0.3, &mut b.journal);
    b.flush();
    b.ticks(&mut w, 60);
    let items = b.items(l);
    assert!(close(items[0].pos, 0.45), "stopped at the start, short of the blocked end");
    for pair in items.windows(2) {
        assert!(pair[1].pos - pair[0].pos >= 1.0 - 1e-5, "{items:?}");
    }
}

#[test]
fn reshape_keeps_items_within_the_new_length() {
    let mut b = Bench::new();
    let l = b.line(10, 0.0, &[ni(1, 1, 8.0), ni(2, 1, 2.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    b.lines.reshape(l, shape(5), &mut b.journal);
    assert!(b.journal.records.contains(&Record::Reshaped { line: l }));
    b.flush();
    let items = b.items(l);
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.pos <= 5.0));
}

#[test]
fn many_items_overflow_and_compact_the_pool() {
    let mut b = Bench::new();
    let mut ls = Vec::new();
    for _ in 0..50 {
        ls.push(b.line(20, 0.0, &[]));
    }
    let mut w = Fake::new(Ending::Blocked);
    for round in 0..6 {
        for (n, &l) in ls.iter().enumerate() {
            for k in 0..(5 + n % 7) {
                b.lines.queue_insert(l, ni(n as u32, 1, (k + round) as f32 * 0.5));
            }
        }
        b.tick(&mut w);
        // Remove every third line and make it again: holes in the pool.
        for n in (round % 3..ls.len()).step_by(3) {
            b.lines.remove(ls[n], &mut b.journal);
            b.flush();
            ls[n] = b.line(20, 0.0, &[]);
        }
    }
    for &l in &ls {
        let items = b.items(l);
        assert!(items.windows(2).all(|p| p[0].pos <= p[1].pos));
    }
}

// Sleep, wake and the cache of points of interest.

#[test]
fn empty_and_stopped_lines_sleep() {
    let mut b = Bench::new();
    let empty = b.line(4, 0.1, &[]);
    let stopped = b.line(4, 0.0, &[ni(1, 1, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    assert!(!b.lines.is_awake(empty));
    assert!(!b.lines.is_awake(stopped));
    b.lines.set_speed(stopped, 0.1, &mut b.journal);
    assert!(b.lines.is_awake(stopped), "a new speed wakes it");
    b.flush();
    b.tick(&mut w);
    assert!(close(b.items(stopped)[0].pos, 1.1));
}

#[test]
fn blocked_end_sleeps_and_wake_resumes() {
    let mut b = Bench::new();
    let l = b.line(2, RPM96, &[ni(1, 1, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.ticks(&mut w, 5);
    assert!(close(b.items(l)[0].pos, 1.55));
    assert!(!b.lines.is_awake(l), "everything stands at a blocked end");
    let calls = w.calls;
    b.ticks(&mut w, 50);
    assert_eq!(w.calls.ending, calls.ending, "a sleeping line asks nothing");
    // The block past the end goes: the world wakes the line, which looks at the end again.
    w.ending = Ending::Eject;
    b.lines.wake(l);
    b.ticks(&mut w, 3);
    assert!(b.items(l).is_empty());
    assert_eq!(w.ejected.len(), 1);
}

#[test]
fn refused_insert_dozes_and_retries_after_8() {
    let mut b = Bench::new();
    let l = b.line(2, RPM96, &[ni(1, 4, 1.5)]);
    let mut w = Fake::new(Ending::Insert);
    w.end_takes = 0;
    b.ticks(&mut w, 3);
    assert!(!b.lines.is_awake(l), "dozing");
    let asked = w.calls.insert;
    b.ticks(&mut w, DOZE_TICKS as usize - 1);
    assert_eq!(w.calls.insert, asked, "not asked while dozing");
    w.end_takes = 64;
    b.tick(&mut w);
    assert_eq!(w.calls.insert, asked + 1, "asked again after DOZE_TICKS");
    assert!(b.items(l).is_empty());
}

#[test]
fn locked_item_keeps_line_awake() {
    let mut b = Bench::new();
    let l = b.line(3, RPM96, &[ni(1, 1, 1.4)]);
    let mut w = Fake::new(Ending::Blocked);
    w.machines.insert(
        1,
        Machine::Press {
            ticks: 100,
            outputs: vec![],
        },
    );
    b.ticks(&mut w, 3);
    assert!(b.items(l)[0].locked);
    for _ in 0..5 {
        b.tick(&mut w);
        assert!(b.lines.is_awake(l));
    }
}

#[test]
fn points_skip_world_calls() {
    let mut b = Bench::new();
    let _ = b.line(10, 0.1, &[ni(1, 1, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    w.points = Some(Points {
        machines: 0,
        funnels: 1 << 4,
        tunnels: 0,
    });
    b.ticks(&mut w, 100);
    assert_eq!(w.calls.points, 1, "asked once");
    assert_eq!(w.calls.process, 0);
    assert_eq!(w.calls.tunnel, 0);
    assert!(w.calls.funnel >= 1, "the funnel segment is asked");
    let funnels = w.calls.funnel;
    // Without the cache every segment crossed is asked.
    let mut b = Bench::new();
    let _ = b.line(10, 0.1, &[ni(1, 1, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.ticks(&mut w, 100);
    assert!(w.calls.process > 0 && w.calls.tunnel > 0);
    assert!(w.calls.funnel > funnels);
}

#[test]
fn wake_drops_the_ending_cache() {
    let mut b = Bench::new();
    let l = b.line(10, 0.5, &[ni(1, 1, 8.0), ni(2, 1, 6.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.ticks(&mut w, 3);
    assert_eq!(w.calls.ending, 1, "the end is looked at once and kept");
    assert_eq!(w.calls.points, 1);
    b.lines.wake(l);
    b.tick(&mut w);
    assert_eq!(w.calls.ending, 2);
    assert_eq!(w.calls.points, 2);
}

#[test]
fn moved_at_most_every_40_ticks_and_on_sleep() {
    let mut b = Bench::new();
    let l = b.line(20, 0.1, &[ni(1, 1, 0.0)]);
    let mut w = Fake::new(Ending::Blocked);
    let mut moved = Vec::new();
    for t in 0..300 {
        b.lines.tick(&mut w, &mut b.journal);
        for r in b.journal.drain() {
            if r == (Record::Moved { line: l }) {
                moved.push(t);
            }
            b.ledger.record(&r);
        }
    }
    assert!(!b.lines.is_awake(l));
    // At most once per 40 ticks while moving; the last one, at the stop, may come sooner.
    let moving = &moved[..moved.len() - 1];
    assert!(moving.windows(2).all(|p| p[1] - p[0] >= MOVED_EVERY as usize), "{moved:?}");
    // It stops around tick 196 (19.55 at 0.1 a tick); the last Moved is at the stop.
    assert!(moved.last().is_some_and(|&t| (192..=200).contains(&t)), "{moved:?}");
}

#[test]
fn queued_insert_wakes_a_sleeping_line() {
    let mut b = Bench::new();
    let l = b.line(4, 0.1, &[]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    assert!(!b.lines.is_awake(l));
    b.lines.queue_insert(l, ni(1, 1, 0.0));
    assert!(b.lines.is_awake(l));
    b.tick(&mut w);
    assert!(close(b.items(l)[0].pos, 0.1));
}

// Contract additions for the bridge (F4) and the network (F3).

#[test]
fn queued_inserts_land_next_tick_at_any_speed() {
    for speed in [0.0, 0.1, -0.1] {
        let mut b = Bench::new();
        let l = b.line(4, speed, &[]);
        let mut w = Fake::new(Ending::Blocked);
        b.ticks(&mut w, 3);
        assert!(!b.lines.is_awake(l), "an empty line sleeps");
        b.lines.queue_insert(l, ni(1, 2, 2.0));
        assert!(b.lines.is_awake(l), "queue_insert wakes it");
        assert!(b.items(l).is_empty(), "not before the tick");
        b.tick(&mut w);
        let items = b.items(l);
        assert_eq!(items.len(), 1, "speed {speed}");
        assert!(close(items[0].pos, 2.0 + speed));
    }
}

#[test]
fn place_puts_an_item_on_at_once() {
    let mut b = Bench::new();
    let l = b.line(4, 0.0, &[]);
    let mut item = ni(3, 5, 1.5);
    item.tag = 77;
    let uid = b.lines.place(l, item, &mut b.journal);
    assert_eq!(
        b.journal.records,
        vec![Record::Inserted {
            line: l,
            uid,
            item: ItemId(3),
            count: 5,
            pos: 1.5,
            tag: 77,
        }]
    );
    b.flush();
    let items = b.items(l);
    assert_eq!((items[0].uid, items[0].count, items[0].pos), (uid, 5, 1.5));
    // It can be taken before any tick.
    assert_eq!(b.lines.extract(l, uid, 2, &mut b.journal), Some((ItemId(3), 2)));
    b.flush();
}

#[test]
fn tags_reach_inserted_for_queued_items_and_machine_outputs() {
    let mut b = Bench::new();
    let mut ingot = ni(1, 1, 0.0);
    ingot.tag = 5;
    let mut sheet = ni(9, 1, 1.5);
    sheet.tag = 6;
    let _ = b.line(3, RPM96, &[]);
    let l = b.lines.live().next().unwrap();
    b.lines.queue_insert(l, ingot);
    let mut w = Fake::new(Ending::Blocked);
    w.machines.insert(
        1,
        Machine::Press {
            ticks: 1,
            outputs: vec![sheet],
        },
    );
    let mut tags = Vec::new();
    for _ in 0..12 {
        b.lines.tick(&mut w, &mut b.journal);
        for r in b.journal.drain() {
            if let Record::Inserted { item, tag, .. } = r {
                tags.push((item, tag));
            }
            b.ledger.record(&r);
        }
    }
    assert_eq!(tags, vec![(ItemId(1), 5), (ItemId(9), 6)]);
}

#[test]
fn a_held_item_stays_and_stops_the_one_behind_until_let_go() {
    let mut b = Bench::new();
    let l = b.line(10, 0.1, &[ni(1, 1, 5.0), ni(2, 1, 3.5)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    let lead = b.items(l)[1].uid;
    b.lines.hold_externally(l, lead, true);
    b.ticks(&mut w, 20);
    let items = b.items(l);
    assert!(close(items[1].pos, 5.1), "held where it was");
    assert!(close(items[0].pos, 4.1), "the one behind stops a block short");
    assert!(!b.lines.is_awake(l), "nothing moves: the line sleeps");
    b.lines.hold_externally(l, lead, false);
    assert!(b.lines.is_awake(l), "letting go wakes it");
    b.tick(&mut w);
    assert!(close(b.items(l)[1].pos, 5.2));
}

#[test]
fn shape_and_speed_read_back() {
    let mut b = Bench::new();
    let l = b.line(7, -0.2, &[]);
    assert_eq!(b.lines.shape(l), shape(7));
    assert_eq!(b.lines.speed(l), -0.2);
    let mut s = shape(3);
    s.controller = [9, 9, 9];
    b.lines.reshape(l, s, &mut b.journal);
    b.flush();
    assert_eq!(b.lines.shape(l), s);
    assert_eq!(b.lines.line_at([9, 9, 9]), Some(l));
}

#[test]
fn set_locked_is_journaled_and_unlocks_without_a_machine() {
    let mut b = Bench::new();
    let l = b.line(4, 0.0, &[ni(1, 1, 1.5)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    let uid = b.items(l)[0].uid;
    b.lines.set_locked(l, uid, true, &mut b.journal);
    b.lines.set_locked(l, uid, true, &mut b.journal);
    assert_eq!(
        b.journal.records,
        vec![Record::Locked {
            line: l,
            uid,
            pos: 1.5
        }],
        "once"
    );
    b.flush();
    assert!(b.items(l)[0].locked);
    b.ticks(&mut w, 3);
    assert!(b.items(l)[0].locked, "a stopped line asks no machine");
    // Moving, the tick asks the machine about it; none acts, so it is let go and moves on.
    b.lines.set_speed(l, 0.1, &mut b.journal);
    b.lines.tick(&mut w, &mut b.journal);
    assert!(b.journal.records.contains(&Record::Unlocked {
        line: l,
        uid,
        pos: 1.5
    }));
    b.flush();
    assert!(!b.items(l)[0].locked);
    assert!(close(b.items(l)[0].pos, 1.6));
}

#[test]
fn removing_any_line_is_journaled() {
    let mut b = Bench::new();
    let empty = b.line(4, 0.0, &[]);
    b.lines.remove(empty, &mut b.journal);
    assert_eq!(b.journal.records, vec![Record::Reshaped { line: empty }]);
    b.flush();
    let full = b.line(4, 0.0, &[ni(1, 1, 1.0)]);
    let mut w = Fake::new(Ending::Blocked);
    b.tick(&mut w);
    b.lines.remove(full, &mut b.journal);
    assert!(matches!(
        b.journal.records.as_slice(),
        [Record::Removed { .. }, Record::Reshaped { line }] if *line == full
    ));
    b.flush();
}
