//! Read-only longitudinal projection. An anchor is valid only until the
//! first external contact or revision, whichever comes first.
use super::Snapshot;
use crate::{LineId, Slope, Uid};

// Any integer on this lattice within a u8 length is exactly representable
// by f32. Thus repeated addition has the same result as the direct formula.
const SCALE: i32 = 65536;
fn fixed(x: f32) -> Option<i32> {
    let scaled = x * SCALE as f32;
    (scaled.abs() < (1u32 << 24) as f32 && scaled.fract() == 0.).then_some(scaled as i32)
}

#[derive(Clone, Debug)]
pub struct Flow {
    pub line: LineId,
    pub revision: u32,
    at: u64,
    end: u64,
    speed: i32,
    items: Vec<(i32, Uid)>,
}

impl Flow {
    pub fn capture(s: &Snapshot, at: u64, until: u64) -> Option<Self> {
        let speed = fixed(s.speed)?;
        if s.shape.slope != Slope::Horizontal
            || s.items.is_empty()
            || speed == 0
            || speed.abs() >= SCALE / 2
            || until < at
        {
            return None;
        }
        let mut end = until;
        let mut items = Vec::with_capacity(s.items.len());
        for item in &s.items {
            let x = fixed(item.pos)?;
            let length = i32::from(s.shape.length) * SCALE;
            if item.locked || item.count == 0 || x <= 0 || x >= length {
                return None;
            }
            let room = if speed > 0 { length - x } else { x };
            end = end.min(at.saturating_add(((room - 1) / speed.abs()) as u64));
            items.push((x, item.uid));
        }
        items.sort_unstable_by_key(|p| p.0);
        if items.windows(2).any(|p| p[1].0 - p[0].0 <= SCALE) {
            return None;
        }
        Some(Self {
            line: s.line,
            revision: s.seq,
            at,
            end,
            speed,
            items,
        })
    }

    fn offset(&self, tick: u64) -> Option<i32> {
        if tick > self.end {
            return None;
        }
        self.speed
            .checked_mul(tick.checked_sub(self.at)?.try_into().ok()?)
    }

    pub fn positions(&self, tick: u64) -> Option<impl Iterator<Item = (Uid, f32)> + '_> {
        let dx = self.offset(tick)?;
        Some(
            self.items
                .iter()
                .map(move |&(x, id)| (id, (x + dx) as f32 / SCALE as f32)),
        )
    }

    // Candidates only. Inventory mutation still belongs to the host.
    pub fn segment(&self, tick: u64, segment: u8) -> Option<impl Iterator<Item = Uid> + '_> {
        let dx = self.offset(tick)?;
        let centre = f32::from(segment) + 0.5;
        let delta = move |x: i32| (x + dx) as f32 / SCALE as f32 - centre;
        let start = self.items.partition_point(|&(x, _)| delta(x) <= -0.55);
        Some(
            self.items[start..]
                .iter()
                .take_while(move |&&(x, _)| delta(x) < 0.55)
                .map(|p| p.1),
        )
    }
}

/// Difference in elapsed ticks between two observations. Does not infer
/// one-way latency from packet arrival or extrapolate through a server pause.
#[derive(Default)]
pub struct Clock {
    last: Option<(u64, u64)>,
}
impl Clock {
    pub fn observe(&mut self, server: u64, local: u64) -> Option<i64> {
        if self.last.is_some_and(|(s, _)| s == server) {
            return None;
        }
        let (s, l) = self.last.replace((server, local))?;
        let ds = server.checked_sub(s)?;
        let dl = local.checked_sub(l)?;
        (i128::from(dl) - i128::from(ds)).try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dir, ItemId, ItemView, LineShape};
    fn sample(speed: f32) -> Snapshot {
        Snapshot {
            line: LineId {
                index: 1,
                generation: 2,
            },
            seq: 9,
            shape: LineShape {
                controller: [0; 3],
                length: 20,
                facing: Dir::South,
                slope: Slope::Horizontal,
            },
            speed,
            items: (0..5)
                .map(|i| ItemView {
                    uid: Uid(i),
                    item: ItemId(1),
                    count: 1,
                    pos: 4.5 + 2. * i as f32,
                    side: 0.,
                    locked: false,
                })
                .collect(),
        }
    }
    #[test]
    fn exact_for_both_directions_and_late_queries() {
        for speed in [-0.125, 0.125, 0.03125] {
            let mut s = sample(speed);
            let at = 1u64 << 42;
            let f = Flow::capture(&s, at, at + 32).unwrap();
            assert!(f.positions(at - 1).is_none() && f.positions(at + 33).is_none());
            for tick in at..=at + 32 {
                assert!(
                    f.positions(tick)
                        .unwrap()
                        .eq(s.items.iter().map(|v| (v.uid, v.pos)))
                );
                for seg in 0..20 {
                    assert!(
                        f.segment(tick, seg).unwrap().eq(s
                            .items
                            .iter()
                            .filter(|v| (v.pos - (seg as f32 + 0.5)).abs() < 0.55)
                            .map(|v| v.uid))
                    );
                }
                for v in &mut s.items {
                    v.pos += speed;
                }
            }
        }
    }
    #[test]
    fn reject_unproven_motion() {
        let mut s = sample(0.2);
        assert!(Flow::capture(&s, 0, 10).is_none());
        s.speed = 0.125;
        assert!(Flow::capture(&s, 0, 100).unwrap().positions(60).is_none());
        s.items[0].locked = true;
        assert!(Flow::capture(&s, 0, 1).is_none());
        s.items[0].locked = false;
        s.items[1].pos = 5.;
        assert!(Flow::capture(&s, 0, 1).is_none());
    }
    #[test]
    fn same_tick_packets_and_restarts() {
        let mut c = Clock::default();
        assert_eq!(c.observe(100, 50), None);
        assert_eq!(c.observe(100, 51), None);
        assert_eq!(c.observe(103, 55), Some(2));
        assert_eq!(c.observe(2, 56), None);
        assert_eq!(c.observe(5, 58), Some(-1));
    }
}

#[cfg(test)]
#[test]
#[ignore = "explicit 2500-block transport comparison"]
fn compare_transport() {
    use super::double::EjectAtEnd;
    use super::{Frame, HoldAtEnd, Replica, proto};
    use crate::{Dir, ItemId, Journal, LineShape, Lines, NewItem};
    use std::hint::black_box;
    use std::time::Instant;
    let mut lines = Lines::new();
    let mut j = Journal::default();
    let mut snapshots = Vec::new();
    for n in 0..125 {
        let shape = LineShape {
            controller: [20 * n, 64, 0],
            length: 20,
            facing: Dir::East,
            slope: Slope::Horizontal,
        };
        let line = lines.create(shape);
        let speed = if n % 2 == 0 { 0.03125 } else { -0.03125 };
        lines.set_speed(line, speed, &mut j);
        for i in 0..8 {
            lines.place(
                line,
                NewItem {
                    pos: 4. + i as f32 * 1.625,
                    side: 0.,
                    from: None,
                    tag: 0,
                    item: ItemId(0),
                    count: 1,
                },
                &mut j,
            );
        }
        snapshots.push(Snapshot {
            line,
            shape,
            speed,
            seq: 0,
            items: lines.items(line).collect(),
        });
    }
    let packets = snapshots
        .iter()
        .map(|s| proto::encode(0, &[Frame::Line(s.clone())]))
        .collect::<Vec<_>>();
    let make = || {
        snapshots
            .iter()
            .map(|s| Flow::capture(s, 0, 100).unwrap())
            .collect::<Vec<_>>()
    };
    let anchors = make();
    let mut trace = Vec::new();
    let mut server = std::time::Duration::ZERO;
    for tick in 1..=100 {
        j.records.clear();
        let begin = Instant::now();
        lines.tick(&mut EjectAtEnd, &mut j);
        server += begin.elapsed();
        let mut expected = Vec::new();
        for a in &anchors {
            let mut actual = lines
                .items(a.line)
                .map(|i| (i.uid, i.pos))
                .collect::<Vec<_>>();
            actual.sort_by(|a, b| a.1.total_cmp(&b.1));
            assert!(a.positions(tick).unwrap().eq(actual.iter().copied()));
            expected.extend(actual);
        }
        assert_eq!(expected.len(), 1000);
        trace.push(expected);
    }
    let begin = Instant::now();
    let flow = make();
    for a in &flow {
        for p in a.positions(100).unwrap() {
            black_box(p);
        }
    }
    let end_only = begin.elapsed();
    println!(
        "server lines=125 stacks=1000 ticks=100 tick_loop_us={} anchor_and_end_only_us={} initial_snapshot_bytes={}",
        server.as_micros(),
        end_only.as_micros(),
        packets.iter().map(Vec::len).sum::<usize>()
    );
    for viewers in [0, 1, 10, 50] {
        let mut clients = (0..viewers)
            .map(|_| {
                let mut r = Replica::new(Lines::new());
                for p in &packets {
                    assert!(r.apply(p));
                }
                r
            })
            .collect::<Vec<_>>();
        let mut actual = Vec::with_capacity(1000);
        let mut buffer = Vec::new();
        let start = Instant::now();
        for expected in &trace {
            for client in &mut clients {
                client.tick(&mut HoldAtEnd);
                actual.clear();
                for s in &snapshots {
                    client.view(s.shape.controller, &mut buffer).unwrap();
                    buffer.sort_by(|a, b| a.0.pos.total_cmp(&b.0.pos));
                    actual.extend(buffer.iter().map(|(i, _)| (i.uid, i.pos)));
                }
                assert_eq!(&actual, expected);
            }
        }
        let replica = start.elapsed();
        let projected = (0..viewers).map(|_| make()).collect::<Vec<_>>();
        let start = Instant::now();
        for (idx, expected) in trace.iter().enumerate() {
            for client in &projected {
                actual.clear();
                for a in client {
                    actual.extend(a.positions(idx as u64 + 1).unwrap());
                }
                assert_eq!(&actual, expected);
            }
        }
        println!(
            "viewers={viewers} replica_view_us={} axial_only_us={} checks={}",
            replica.as_micros(),
            start.elapsed().as_micros(),
            viewers * 100_000
        );
    }
}
