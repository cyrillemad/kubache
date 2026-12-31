//! Real Store, gates, deferred hand-offs and save views. Only the shape of
//! the test world and the answer at the last belt are scripted.
use super::super::{flush_deferred, new_port, parity::long_belt_world, side::OldWorld};
use super::*;
use create_engine::belt::{Ending, HANDOFF_EXTRA, TunnelStep};
use factory::{LineShape, Points, Pos, Record, Slope};

const LEN: i32 = 20;
fn controller(i: i32) -> Pos {
    [0, 8, i * LEN]
}

struct Route {
    world: CreateWorld,
    last: Pos,
    blocked_at: Option<u32>,
    tick: u32,
    open: bool,
    transfers: usize,
    delivered: Vec<u8>,
}

impl OldWorld for Route {
    fn points(&mut self, _: Pos) -> Points {
        Points {
            machines: 0,
            funnels: 0,
            tunnels: 0,
        }
    }
    fn ending(&mut self, c: Pos) -> Ending {
        if c != self.last {
            Ending::Insert
        } else if self.open {
            Ending::Eject
        } else {
            self.blocked_at.get_or_insert(self.tick);
            Ending::Blocked
        }
    }
    fn insert(&mut self, c: Pos, item: &Item) -> Option<u8> {
        let next = [0, 8, c[2] + LEN];
        if !accepts_from_side(&self.world, 0, next, 0, Dir::South, Dir::South) {
            return Some(item.count);
        }
        let mut handed = item.clone();
        handed.position = -HANDOFF_EXTRA;
        handed.inserted_at = 0;
        handed.inserted_from = Some(Dir::South);
        assert!(add(&mut self.world, 0, next, handed));
        self.transfers += 1;
        Some(0)
    }
    fn eject(&mut self, c: Pos, item: &Item) {
        assert_eq!(c, self.last);
        assert!(self.open);
        self.delivered.push(item.count);
    }
    fn process(&mut self, _: Pos, _: i32, _: &mut Item, _: bool) -> Option<Process> {
        unreachable!()
    }
    fn tunnel(&mut self, _: Pos, _: i32, _: &mut Item) -> TunnelStep {
        unreachable!()
    }
    fn funnel(&mut self, _: Pos, _: i32) -> Option<(create_engine::funnel::OnBelt, Dir)> {
        unreachable!()
    }
    fn funnel_insert(&mut self, _: Pos, _: i32, _: &Item) -> Option<u8> {
        unreachable!()
    }
}

#[derive(PartialEq, Debug)]
struct Frame {
    journal: Vec<Record>,
    saved: Vec<(Pos, Inventory)>,
    transfers: usize,
    delivered: Vec<u8>,
}

fn run(n: i32, projected: bool, mut check: impl FnMut(Frame)) -> (u32, u64) {
    let mut w = long_belt_world(LEN, 0);
    let belt = w.dims[0].belts[&controller(0)].clone();
    w.install_belt_items(0, new_port(0));
    with_store(0, |s| {
        for i in 0..n {
            let c = controller(i);
            if i > 0 {
                w.dims[0].belts.insert(c, belt.clone());
                s.attach(c, Inventory::default());
            }
            s.set_shape(
                c,
                LineShape {
                    controller: c,
                    length: LEN as u8,
                    facing: factory::Dir::South,
                    slope: Slope::Horizontal,
                },
            );
            s.set_speed(c, 96. / 480.);
        }
    })
    .unwrap();
    let mut route = Route {
        world: w,
        last: controller(n - 1),
        tick: 0,
        blocked_at: None,
        open: false,
        transfers: 0,
        delivered: vec![],
    };
    let mut skipped = 0;
    let mut sent = 0u8;
    for t in 0..(n as u32 * 110 + 600) {
        route.tick = t;
        with_store(0, |s| {
            if sent < 8 && t % 14 == 0 {
                let mut item = Item::new("minecraft:cobblestone", sent + 1, 0, false);
                item.position = 0.5;
                item.inserted_from = Some(Dir::Up);
                assert!(s.tx_insert(controller(0), 0, Dir::South, item));
                sent += 1;
            }
            if t == 43 || t == 52 {
                s.set_speed(controller(0), if t == 43 { 0. } else { 96. / 480. });
            }
            if route.blocked_at.is_some_and(|at| t == at + 160) {
                route.open = true;
                s.wake(route.last);
            }
            s.tick(&mut route);
            if projected {
                s.lines.project_transport();
                skipped += s.lines.take_projected_steps()[0];
            }
        })
        .unwrap();
        flush_deferred(0);
        with_store(0, |s| {
            let journal = s.take_records();
            let mut saved = vec![];
            let mut counts = route.delivered.clone();
            for i in 0..n {
                let c = controller(i);
                if !s.is_empty(c) {
                    let inv = s.export(c).unwrap().to_save();
                    for item in &inv.items {
                        assert_eq!(item.item, "minecraft:cobblestone");
                        counts.push(item.count);
                    }
                    saved.push((c, inv));
                }
            }
            // Different sizes label each stack. Include queued arrivals
            // in the very tick their old line gave them up.
            counts.sort_unstable();
            assert!(
                counts.into_iter().eq(1..=sent),
                "lost or duplicate stack at {t}"
            );
            check(Frame {
                journal,
                saved,
                transfers: route.transfers,
                delivered: route.delivered.clone(),
            });
        })
        .unwrap();
        if route.delivered.len() == 8 {
            assert!(route.delivered.iter().copied().eq(1..=8));
            assert_eq!(route.transfers, (n as usize - 1) * 8);
            return (t + 1, skipped);
        }
    }
    panic!("route stalled after {} transfers", route.transfers);
}

fn compare(n: i32) {
    let mut trace = Vec::new();
    let (ticks, _) = run(n, false, |frame| trace.push(frame));
    let mut expected = trace.into_iter().enumerate();
    let (elapsed, skipped) = run(n, true, |frame| {
        let (t, reference) = expected.next().unwrap();
        assert_eq!(reference, frame, "route tick {t}");
    });
    assert_eq!(elapsed, ticks);
    assert!(expected.next().is_none());
    assert!(skipped > 0);
    println!(
        "route lines={n} ticks={ticks} transfers={} delivered=36 skipped_line_ticks={skipped}",
        (n - 1) * 8
    );
}

#[test]
fn transfer_and_save_through_stop_and_backpressure() {
    compare(3);
}

#[test]
#[ignore = "connected 2500-block transport trace"]
fn compare_connected_transport() {
    compare(125);
}
