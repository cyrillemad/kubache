use super::*;
use crate::lines::fake::{Fake, Machine};

mod transport;

/// Timed kernel only. No graph discovery, server load or platform callbacks.
#[test]
#[ignore = "release microbenchmark"]
fn free_travel_cost() {
    fn run(speed: f32, ticks: usize, projection: bool, reads: usize) -> (u128, Vec<ItemView>, u64) {
        let mut r = Rig::new(speed, &[2.2]);
        let mut ids = vec![r.id];
        for x in 1..2048 {
            let id = r.l.create(LineShape {
                controller: [x, 0, 0],
                ..r.l.shape(r.id)
            });
            r.l.set_speed(id, speed, &mut r.j);
            r.l.place(id, item(2.2), &mut r.j);
            ids.push(id);
        }
        let start = std::time::Instant::now();
        for t in 0..ticks {
            r.tick();
            if projection && t + 1 < ticks {
                r.l.project_motion(|_, _, _, n| n.min((ticks - 1 - t) as u32));
            }
            r.j.drain().for_each(|v| {
                std::hint::black_box(v);
            });
            if reads != 0 && t % reads == 0 {
                for &id in &ids {
                    std::hint::black_box(r.l.items(id).next().unwrap());
                }
            }
        }
        for &id in &ids {
            r.l.rouse(id);
        }
        let result = ids
            .iter()
            .map(|&id| r.l.items(id).next().unwrap())
            .collect();
        (
            start.elapsed().as_nanos(),
            result,
            r.l.take_projected_steps()[0],
        )
    }
    for (speed, ticks) in [(0.2, 32), (1. / 480., 320)] {
        for reads in [0, 1] {
            let mut plain = vec![];
            let mut live = vec![];
            let mut n = 0;
            for k in 0..10 {
                let a = run(speed, ticks, k % 2 == 0, reads);
                let b = run(speed, ticks, k % 2 != 0, reads);
                let (a, b) = if k % 2 == 0 { (b, a) } else { (a, b) };
                assert_eq!(a.1, b.1);
                n = b.2;
                if k != 0 {
                    plain.push(a.0);
                    live.push(b.0);
                }
            }
            plain.sort_unstable();
            live.sort_unstable();
            println!(
                "rpm={} ticks={ticks} reads={reads} plain_us={} live_us={} saved_ticks={n}",
                speed * 480.,
                plain[4] / 1000,
                live[4] / 1000
            );
        }
    }
}

fn item(pos: f32) -> NewItem {
    NewItem {
        item: ItemId(1),
        pos,
        side: -0.28,
        count: 1,
        tag: 0,
        from: None,
    }
}
struct Rig {
    l: Lines,
    id: LineId,
    j: Journal,
    world: Fake,
}
impl Rig {
    fn new(speed: f32, positions: &[f32]) -> Self {
        let mut l = Lines::new();
        let id = l.create(LineShape {
            controller: [0, 0, 0],
            facing: Dir::South,
            length: 20,
            slope: Slope::Horizontal,
        });
        let mut j = Journal::default();
        l.set_speed(id, speed, &mut j);
        for &p in positions {
            l.place(id, item(p), &mut j);
        }
        let mut world = Fake::new(Ending::Blocked);
        world.points = Some(Points {
            machines: 1 << 10,
            funnels: 1 | (1 << 19),
            tunnels: 0,
        });
        world.machines.insert(10, Machine::Eat);
        Self { l, id, j, world }
    }
    fn tick(&mut self) {
        self.l.tick(&mut self.world, &mut self.j);
    }
    fn arm(&mut self) -> usize {
        self.l
            .project_motion(|_, _, locked, n| if locked.is_some() { 0 } else { n })
    }
    fn check(&mut self, other: &mut Self) {
        assert_eq!(
            self.l.items(self.id).collect::<Vec<_>>(),
            other.l.items(other.id).collect::<Vec<_>>()
        );
        assert_eq!(
            self.j.drain().collect::<Vec<_>>(),
            other.j.drain().collect::<Vec<_>>(),
            "tick {} speed {} state {:?} moved {:?} pending {:?} pos {:?}",
            self.l.now,
            self.l.speed(self.id),
            self.l.state,
            self.l.moved_at,
            self.l.moved_pending,
            self.l.items(self.id).collect::<Vec<_>>()
        );
        assert_eq!(self.world.calls.process, other.world.calls.process);
        assert_eq!(self.world.calls.funnel, other.world.calls.funnel);
        assert_eq!(self.world.calls.ending, other.world.calls.ending);
        assert_eq!(self.l.is_awake(self.id), other.l.is_awake(other.id));
    }
}

#[test]
fn a_blocked_train_stays_exact_until_press_release_in_both_directions() {
    for speed in [0.2, -0.2] {
        let sign = f32::signum(speed);
        let make = || {
            let mut r = Rig::new(speed, &[10.5, 10.5 - sign, 10.5 - 2. * sign]);
            r.world.machines.insert(
                10,
                Machine::Press {
                    ticks: 200,
                    outputs: vec![],
                },
            );
            let head = r.l.items(r.id).find(|v| v.pos == 10.5).unwrap().uid;
            r.l.set_locked(r.id, head, true, &mut r.j);
            r.tick();
            r
        };
        let mut a = make();
        let mut b = make();
        assert_eq!(
            b.l.project_motion(|_, _, seg, _| {
                assert_eq!(seg, Some(10));
                20
            }),
            1
        );
        for _ in 0..15 {
            a.tick();
            b.tick();
            assert_eq!(
                a.l.items(a.id).collect::<Vec<_>>(),
                b.l.items(b.id).collect::<Vec<_>>()
            );
            assert_eq!(
                a.j.drain().collect::<Vec<_>>(),
                b.j.drain().collect::<Vec<_>>()
            );
        }
        b.l.rouse(b.id);
        assert_eq!(b.l.take_projected_steps(), [0, 15]);
        for r in [&mut a, &mut b] {
            r.world.machines.insert(10, Machine::Eat);
            r.tick();
        }
        assert_eq!(
            a.l.items(a.id).collect::<Vec<_>>(),
            b.l.items(b.id).collect::<Vec<_>>()
        );
        assert_eq!(
            a.j.drain().collect::<Vec<_>>(),
            b.j.drain().collect::<Vec<_>>()
        );
        let mut gap = make();
        gap.l.place(gap.id, item(10.5 - 4. * sign), &mut gap.j);
        assert_eq!(gap.l.project_motion(|_, _, _, _| 20), 0);
    }
}

#[test]
fn exact_positions_and_journal_at_every_read_including_clock_wrap() {
    for speed in [1. / 480., 0.07, 0.2, 0.499, -1. / 480., -0.07, -0.2, -0.499] {
        let start = if speed > 0. {
            [1.1, 3.8, 11.]
        } else {
            [8.9, 14.4, 18.95]
        };
        let mut a = Rig::new(speed, &start);
        let mut b = Rig::new(speed, &start);
        a.l.now = u32::MAX - 19;
        b.l.now = a.l.now;
        let mut skipped = 0;
        for _ in 0..5000 {
            a.tick();
            b.tick();
            a.check(&mut b);
            a.arm();
            skipped += usize::from(a.l.is_projected(a.id));
        }
        assert!(skipped > 0);
    }
}

#[test]
fn every_external_access_resumes_before_mutation() {
    for op in 0..10 {
        let mut a = Rig::new(0.1, &[2.0]);
        let mut b = Rig::new(0.1, &[2.0]);
        a.tick();
        b.tick();
        assert_eq!(a.arm(), 1);
        for _ in 0..6 {
            a.tick();
            b.tick();
        }
        assert!(a.l.is_projected(a.id));
        let mut removed = Vec::new();
        for r in [&mut a, &mut b] {
            let uid = r.l.items(r.id).next().unwrap().uid;
            match op {
                0 => r.l.wake(r.id),
                1 => r.l.set_speed(r.id, -0.2, &mut r.j),
                2 => r.l.hold_externally(r.id, uid, true),
                3 => {
                    r.l.queue_insert(r.id, item(0.));
                }
                4 => {
                    r.l.place(r.id, item(0.), &mut r.j);
                }
                5 => {
                    r.l.extract(r.id, uid, 1, &mut r.j).unwrap();
                }
                6 => r.l.set_locked(r.id, uid, true, &mut r.j),
                7 => r.l.reshape(
                    r.id,
                    LineShape {
                        length: 4,
                        ..r.l.shape(r.id)
                    },
                    &mut r.j,
                ),
                8 => {
                    let shape = r.l.shape(r.id);
                    removed.push(r.l.remove(r.id, &mut r.j));
                    r.id = r.l.create(shape);
                    r.l.set_speed(r.id, 0.2, &mut r.j);
                    r.l.place(r.id, item(0.), &mut r.j);
                }
                _ => r.l.rouse(r.id),
            }
        }
        assert!(!a.l.is_projected(a.id));
        if op == 8 {
            assert_eq!(removed[0], removed[1]);
        }
        a.check(&mut b);
        for _ in 0..100 {
            a.tick();
            b.tick();
            a.check(&mut b);
        }
    }
}

#[test]
fn near_collision_unknown_route_and_too_short_windows_stay_live() {
    for start in [&[2., 2.99][..], &[0.1][..], &[18.75][..], &[10.25][..]] {
        let mut a = Rig::new(0.1, start);
        a.tick();
        assert_eq!(a.arm(), 0);
    }
    let mut a = Rig::new(0.1, &[2.]);
    a.tick();
    assert_eq!(a.l.project_motion(|_, _, _, _| 1), 0);
    a.l.wake(a.id);
    assert_eq!(a.arm(), 0);
    a.world.points = None;
    a.tick();
    assert_eq!(a.arm(), 0);
}
