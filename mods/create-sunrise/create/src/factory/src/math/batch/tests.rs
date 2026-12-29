use super::*;
use crate::{
    Dir, Ending, FunnelOnBelt, ItemId, ItemView, Journal, LineId, LineShape, Lines, NewItem,
    Process, Record, Slope, Surroundings, TunnelStep,
};

struct Clock {
    tick: u64,
    press: u8,
    out: u8,
    wide: bool,
    forward: bool,
    hit: u64,
    release: u64,
    locked: u64,
    made: u64,
}

fn unit(id: u32, pos: f32) -> NewItem {
    NewItem {
        item: ItemId(id),
        count: 1,
        pos,
        side: 0.0,
        from: None,
        tag: 0,
    }
}

impl Surroundings for Clock {
    fn ending(&mut self, _: LineId) -> Ending {
        Ending::Blocked
    }
    fn insert_at_end(&mut self, _: LineId, _: &ItemView) -> u8 {
        unreachable!()
    }
    fn eject(&mut self, _: LineId, _: &ItemView) {
        unreachable!()
    }
    fn tunnel(&mut self, _: LineId, _: u8, _: &ItemView) -> (TunnelStep, u8) {
        (TunnelStep::Pass, 0)
    }
    fn process(
        &mut self,
        _: LineId,
        segment: u8,
        item: &ItemView,
        locked: bool,
    ) -> Option<Process> {
        if segment != self.press {
            return None;
        }
        if !locked {
            self.locked = self.tick;
        } else if self.tick - self.locked == self.hit {
            return Some(Process::Convert {
                held: None,
                outputs: vec![unit(2, item.pos)],
            });
        } else if self.tick - self.locked == self.release {
            return Some(Process::Pass);
        }
        Some(Process::Hold)
    }
    fn funnel(&mut self, _: LineId, segment: u8) -> Option<FunnelOnBelt> {
        (segment == self.out).then_some(FunnelOnBelt {
            facing: if self.forward { Dir::North } else { Dir::South },
            powered: false,
            extended: self.wide,
        })
    }
    fn funnel_insert(&mut self, _: LineId, _: u8, item: &ItemView) -> u8 {
        assert_eq!(item.item, ItemId(2));
        self.made += 1;
        1
    }
}

fn compare(length: u8, segment: u8, speed: f32, rate: u64, wide: bool) {
    let shape = LineShape {
        controller: [0; 3],
        facing: Dir::South,
        length,
        slope: Slope::Horizontal,
    };
    let forward = speed > 0.0;
    let start = if forward { 0.0 } else { length as f32 };
    let press = if forward {
        segment
    } else {
        length - 1 - segment
    };
    let mut clock = Clock {
        tick: 0,
        press,
        out: if forward { length - 1 } else { 0 },
        wide,
        forward,
        hit: 120u64.div_ceil(rate),
        release: 120u64.div_ceil(rate) + 120 / rate + 2,
        locked: 0,
        made: 0,
    };
    let mut journal = Journal::default();
    let mut lines = Lines::new();
    let l = lines.create(shape);
    lines.set_speed(l, speed, &mut journal);
    let mut feeds = vec![];
    let mut forecast = None;
    let mut first = 0;
    for t in 1..=40000 {
        clock.tick = t;
        if feeds.len() < 32
            && feeds.last().is_none_or(|&prev| t >= prev + 9)
            && lines.items(l).all(|v| (v.pos - start).abs() > 1.0)
        {
            feeds.push(t);
            lines.queue_insert(l, unit(1, start));
        }
        lines.tick(&mut clock, &mut journal);
        for r in std::mem::take(&mut journal.records) {
            match r {
                Record::Inserted {
                    uid,
                    item: ItemId(2),
                    ..
                } => lines.set_locked(l, uid, true, &mut journal),
                Record::Locked { .. } if first == 0 => first = t,
                _ => {}
            }
        }
        if forecast.is_none() && clock.made == 1 {
            let stroke = Stroke {
                feed: 1,
                capture: first,
                release: first + clock.release,
                exit: t,
            };
            forecast = Batch::predict(stroke, length, press, speed, 8, 32, 32);
        }
        if let Some(b) = &forecast {
            assert_eq!(
                b.delivered_by(t),
                clock.made,
                "output t={t} length={length} press={press} v={speed} rate={rate} wide={wide} {b:?}"
            );
        }
        if clock.made == 32 {
            break;
        }
    }
    assert_eq!(clock.made, 32);
    let b = forecast.unwrap();
    for (i, t) in feeds.into_iter().enumerate() {
        assert_eq!(
            b.feed(i as u64),
            Some(t),
            "feed {i} length={length} press={press} v={speed} rate={rate} wide={wide} {b:?}"
        );
    }
}

#[test]
fn period_and_input_backpressure_match_dense_lines() {
    compare_speeds([8, 16, 32, 48, 60, 80, 96, 120, 128, 160, 192, 232]);
}

#[test]
#[ignore = "extended differential check over 7648 lines"]
fn all_integer_belt_speeds() {
    compare_speeds(1..=239);
}

fn compare_speeds(speeds: impl IntoIterator<Item = u32> + Clone) {
    for (length, segment) in [(4, 1), (5, 2), (12, 4), (20, 17)] {
        for rpm in speeds.clone() {
            for sign in [1.0, -1.0] {
                for rate in [1, 12, 30, 60] {
                    compare(
                        length,
                        segment,
                        sign * rpm as f32 / 480.0,
                        rate,
                        rpm % 3 == 0,
                    );
                }
            }
        }
    }
}

const FIRST: Stroke = Stroke {
    feed: 1,
    capture: 13,
    release: 35,
    exit: 43,
};

#[test]
fn empty_full_blocked_and_drained_are_distinct() {
    let run = |supply, space| Batch::predict(FIRST, 5, 2, 0.2, 8, supply, space).unwrap();
    let b = run(4, 4);
    assert_eq!(b.period(), 25);
    assert_eq!(b.empty_at(), Some(37));
    assert_eq!(b.next_boundary(), 37);
    assert_eq!(b.full_at(), Some(118));
    assert_eq!(b.drained_at(), Some(118));
    assert_eq!(b.blocked_at(), None);
    assert_eq!(b.delivered_by(117), 3);
    assert_eq!(b.delivered_by(118), 4);
    let b = run(64, 5);
    assert_eq!(b.output(), 5);
    assert_eq!(b.empty_at(), None);
    assert_eq!(b.full_at(), Some(143));
    assert_eq!(b.next_boundary(), 143);
    assert_eq!(b.blocked_at(), Some(168));
    assert_eq!(b.drained_at(), None);
    assert_eq!(b.attempt(6), None);
    assert_eq!(b.delivered_by(u64::MAX), 5);
    let b = run(64, 0);
    assert_eq!(b.next_boundary(), 1);
    assert_eq!(b.blocked_at(), Some(43));
    assert_eq!(b.output(), 0);
    assert_eq!(b.feed(3), Some(37));
    assert_eq!(b.feed(4), None);
    let b = run(1, 64);
    assert_eq!(b.empty_at(), Some(1));
    assert_eq!(b.full_at(), None);
    assert_eq!(b.drained_at(), Some(43));
}

#[test]
fn large_stock_uses_constant_size_schedule_and_checked_ticks() {
    let run = |supply| Batch::predict(FIRST, 5, 2, 0.2, 8, supply, u64::MAX);
    assert!(run(0).is_none());
    assert!(run(u64::MAX).is_none());
    let b = run(1_000_000_000).unwrap();
    assert_eq!(b.startup.len(), 4);
    assert_eq!(b.empty_at(), Some(24_999_999_937));
    assert_eq!(b.drained_at(), Some(25_000_000_018));
}
