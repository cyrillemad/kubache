//! Property tests of conservation (design 4.10): random sequences of operations on random lines in
//! a world that answers at random. After every operation the ledger balances, and physically every
//! item put in is on a line, queued, with the world, extracted or handed back by `remove`.

use rustc_hash::FxHashMap;

use super::*;
use crate::ledger::Ledger;
use crate::surroundings::{FunnelOnBelt, Process, TunnelStep};

/// xorshift64*: no dependencies, reproducible from the seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn up_to(&mut self, n: u8) -> u8 {
        self.below(u64::from(n) + 1) as u8
    }

    fn f(&mut self, max: f32) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * max
    }

    fn dir(&mut self) -> Dir {
        [Dir::North, Dir::South, Dir::West, Dir::East, Dir::Up, Dir::Down][self.below(6) as usize]
    }
}

const KEYS: u64 = 6;

fn new_item(rng: &mut Rng, max_pos: f32) -> NewItem {
    NewItem {
        item: ItemId(rng.below(KEYS) as u32),
        count: 1 + rng.up_to(63),
        pos: rng.f(max_pos),
        side: rng.f(0.5) - 0.25,
        from: rng.chance(30).then(|| rng.dir()),
        tag: rng.below(4) as u32,
    }
}

/// A world that answers every question at random and keeps a tally of what it took and gave.
struct RandomWorld {
    rng: Rng,
    took: FxHashMap<ItemId, u64>,
    gave: FxHashMap<ItemId, u64>,
}

impl RandomWorld {
    fn take(&mut self, item: ItemId, n: u8) -> u8 {
        *self.took.entry(item).or_default() += u64::from(n);
        n
    }
}

impl Surroundings for RandomWorld {
    fn ending(&mut self, _: LineId) -> Ending {
        [Ending::Eject, Ending::Insert, Ending::Blocked][self.rng.below(3) as usize]
    }

    fn insert_at_end(&mut self, _: LineId, item: &ItemView) -> u8 {
        let n = if self.rng.chance(40) { 0 } else { self.rng.up_to(item.count) };
        self.take(item.item, n)
    }

    fn process(&mut self, _: LineId, _: u8, item: &ItemView, locked: bool) -> Option<Process> {
        match self.rng.below(10) {
            0..=3 => None,
            4 => Some(Process::Pass),
            5..=6 => Some(Process::Hold),
            7 => {
                self.take(item.item, item.count);
                Some(Process::Remove)
            }
            // An arriving item that a machine would convert is only held (`BeltInventory`): the
            // conversion comes when it asks about the held item.
            _ if !locked => Some(Process::Convert {
                held: None,
                outputs: vec![new_item(&mut self.rng, 20.0)],
            }),
            _ => {
                self.take(item.item, item.count);
                let mut outputs = Vec::new();
                for _ in 0..self.rng.below(3) {
                    outputs.push(new_item(&mut self.rng, 20.0));
                }
                let held = self.rng.chance(50).then(|| new_item(&mut self.rng, 20.0));
                for o in outputs.iter().chain(held.iter()) {
                    *self.gave.entry(o.item).or_default() += u64::from(o.count);
                }
                Some(Process::Convert { held, outputs })
            }
        }
    }

    fn eject(&mut self, _: LineId, item: &ItemView) {
        self.take(item.item, item.count);
    }

    fn tunnel(&mut self, _: LineId, _: u8, item: &ItemView) -> (TunnelStep, u8) {
        let step = [TunnelStep::Pass, TunnelStep::Pass, TunnelStep::Stuck, TunnelStep::Hold]
            [self.rng.below(4) as usize];
        let n = if self.rng.chance(70) { 0 } else { self.rng.up_to(item.count) };
        (step, self.take(item.item, n))
    }

    fn funnel(&mut self, _: LineId, _: u8) -> Option<FunnelOnBelt> {
        self.rng.chance(30).then(|| FunnelOnBelt {
            facing: self.rng.dir(),
            powered: self.rng.chance(20),
            extended: self.rng.chance(30),
        })
    }

    fn funnel_insert(&mut self, _: LineId, _: u8, item: &ItemView) -> u8 {
        let n = if self.rng.chance(50) { 0 } else { self.rng.up_to(item.count) };
        self.take(item.item, n)
    }

    fn points(&mut self, _: LineId) -> Points {
        if self.rng.chance(50) {
            Points::ALL
        } else {
            Points {
                machines: self.rng.next() as u32,
                funnels: self.rng.next() as u32,
                tunnels: self.rng.next() as u32,
            }
        }
    }
}

/// What the test itself moved in and out, per key.
#[derive(Default)]
struct Tally {
    put: FxHashMap<ItemId, u64>,
    extracted: FxHashMap<ItemId, u64>,
    returned: FxHashMap<ItemId, u64>,
}

fn add(m: &mut FxHashMap<ItemId, u64>, k: ItemId, n: u8) {
    *m.entry(k).or_default() += u64::from(n);
}

fn physical(lines: &Lines, world: &RandomWorld, t: &Tally) -> Result<(), String> {
    let mut there: FxHashMap<ItemId, u64> = FxHashMap::default();
    for l in lines.live() {
        for v in lines.items(l) {
            add(&mut there, v.item, v.count);
            if v.count == 0 {
                return Err(format!("an empty stack on {l:?}"));
            }
        }
        let i = l.index as usize;
        for (_, ni) in &lines.queued[i] {
            add(&mut there, ni.item, ni.count);
        }
        let items: Vec<_> = lines.items(l).collect();
        if !items.windows(2).all(|p| p[0].pos <= p[1].pos) {
            return Err(format!("{l:?} out of order: {items:?}"));
        }
    }
    let get = |m: &FxHashMap<ItemId, u64>, k| m.get(&k).copied().unwrap_or(0);
    for k in 0..KEYS as u32 {
        let k = ItemId(k);
        let came = get(&t.put, k) + get(&world.gave, k);
        let went = get(&there, k) + get(&world.took, k) + get(&t.extracted, k) + get(&t.returned, k);
        if came != went {
            return Err(format!(
                "{k:?}: {came} came in, {went} accounted for (lines and queues {}, world {}, \
                 extracted {}, returned {})",
                get(&there, k),
                get(&world.took, k),
                get(&t.extracted, k),
                get(&t.returned, k)
            ));
        }
    }
    Ok(())
}

fn run(seed: u64, ops: usize) {
    let mut rng = Rng::new(seed);
    let mut world = RandomWorld {
        rng: Rng::new(seed ^ 0xABCD),
        took: FxHashMap::default(),
        gave: FxHashMap::default(),
    };
    let mut lines = Lines::new();
    let mut journal = Journal::default();
    let mut ledger = Ledger::default();
    let mut tally = Tally::default();
    let mut live: Vec<LineId> = Vec::new();
    let speeds = [0.0, 0.03, -0.03, 0.1, -0.1, 0.25, -0.25, 1.0, -1.0];
    let shape = |rng: &mut Rng, n: i32| LineShape {
        controller: [n, 64, 0],
        length: 1 + rng.below(20) as u8,
        facing: rng.dir(),
        slope: if rng.chance(70) {
            Slope::Horizontal
        } else {
            Slope::Upward
        },
    };
    for op in 0..ops {
        let what = rng.below(100);
        if live.is_empty() || what < 5 {
            let l = lines.create(shape(&mut rng, op as i32));
            lines.set_speed(l, speeds[rng.below(9) as usize], &mut journal);
            live.push(l);
        } else {
            let l = live[rng.below(live.len() as u64) as usize];
            let len = lines.shape[l.index as usize].length;
            match what {
                5..=44 => lines.tick(&mut world, &mut journal),
                45..=64 => {
                    let now = rng.chance(30);
                    for _ in 0..1 + rng.below(30) {
                        let ni = new_item(&mut rng, f32::from(len));
                        add(&mut tally.put, ni.item, ni.count);
                        if now {
                            lines.place(l, ni, &mut journal);
                        } else {
                            lines.queue_insert(l, ni);
                        }
                    }
                }
                65..=74 => {
                    let items: Vec<_> = lines.items(l).collect();
                    if !items.is_empty() {
                        let v = items[rng.below(items.len() as u64) as usize];
                        let amount = rng.up_to(70);
                        if let Some((k, n)) = lines.extract(l, v.uid, amount, &mut journal) {
                            assert_eq!(k, v.item);
                            add(&mut tally.extracted, k, n);
                        }
                    }
                }
                75..=82 => lines.set_speed(l, speeds[rng.below(9) as usize], &mut journal),
                83..=85 => lines.wake(l),
                86..=87 => {
                    let items: Vec<_> = lines.items(l).collect();
                    if !items.is_empty() {
                        let v = items[rng.below(items.len() as u64) as usize];
                        if rng.chance(50) {
                            lines.hold_externally(l, v.uid, rng.chance(60));
                        } else {
                            lines.set_locked(l, v.uid, rng.chance(50), &mut journal);
                        }
                    }
                }
                88..=91 => {
                    let s = shape(&mut rng, lines.shape[l.index as usize].controller[0]);
                    lines.reshape(l, s, &mut journal);
                }
                _ => {
                    for v in lines.remove(l, &mut journal) {
                        add(&mut tally.returned, v.item, v.count);
                    }
                    live.retain(|&x| x != l);
                }
            }
        }
        for r in journal.drain() {
            ledger.record(&r);
        }
        if let Err(e) = ledger.check(&lines) {
            panic!("seed {seed}, op {op}: ledger: {e}");
        }
        if let Err(e) = physical(&lines, &world, &tally) {
            panic!("seed {seed}, op {op}: {e}");
        }
    }
}

#[test]
fn random_ops_conserve_items() {
    for seed in 0..200 {
        run(seed, 400);
    }
}

#[test]
fn long_random_runs_conserve_items() {
    for seed in 1000..1010 {
        run(seed, 4000);
    }
}

/// A fixed world for `sleeping_changes_nothing`: answers depend only on the segment.
fn fixed_world(rng: &mut Rng) -> super::fake::Fake {
    use super::fake::{Fake, Machine};
    let mut w = Fake::new([Ending::Eject, Ending::Insert, Ending::Blocked][rng.below(3) as usize]);
    w.end_takes = if rng.chance(50) { 0 } else { rng.up_to(20) };
    for s in 0..20u8 {
        match rng.below(10) {
            0 => {
                w.machines.insert(s, Machine::Eat);
            }
            1 => {
                let f = FunnelOnBelt {
                    facing: rng.dir(),
                    powered: rng.chance(20),
                    extended: rng.chance(30),
                };
                w.funnels.insert(s, (f, rng.up_to(3)));
            }
            2 => {
                let step = [TunnelStep::Pass, TunnelStep::Stuck, TunnelStep::Hold]
                    [rng.below(3) as usize];
                w.tunnels.insert(s, (step, rng.up_to(2)));
            }
            _ => {}
        }
    }
    w
}

/// Sleep and doze are invisible: lines that may sleep end every tick exactly where lines kept
/// awake do, in a world whose answers don't change.
#[test]
fn sleeping_changes_nothing() {
    for seed in 0..100 {
        let mut rng = Rng::new(seed);
        let mut world_a = fixed_world(&mut Rng::new(seed + 7));
        let mut world_b = fixed_world(&mut Rng::new(seed + 7));
        let (mut a, mut b) = (Lines::new(), Lines::new());
        let (mut ja, mut jb) = (Journal::default(), Journal::default());
        let mut ids = Vec::new();
        for n in 0..8 {
            let shape = LineShape {
                controller: [n, 0, 0],
                length: 1 + rng.below(20) as u8,
                facing: rng.dir(),
                slope: Slope::Horizontal,
            };
            let speed = [0.0, 0.05, -0.05, 0.2, -0.2][rng.below(5) as usize];
            let (la, lb) = (a.create(shape), b.create(shape));
            a.set_speed(la, speed, &mut ja);
            b.set_speed(lb, speed, &mut jb);
            ids.push((la, lb, shape.length));
        }
        for t in 0..300 {
            if rng.chance(10) {
                let (la, lb, len) = ids[rng.below(ids.len() as u64) as usize];
                let ni = new_item(&mut rng, f32::from(len));
                a.queue_insert(la, ni);
                b.queue_insert(lb, ni);
            }
            for i in 0..b.state.len() {
                b.wake_index(i);
            }
            a.tick(&mut world_a, &mut ja);
            b.tick(&mut world_b, &mut jb);
            for &(la, lb, _) in &ids {
                let ia: Vec<_> = a.items(la).collect();
                let ib: Vec<_> = b.items(lb).collect();
                assert_eq!(ia, ib, "seed {seed}, tick {t}, {la:?}");
            }
            ja.records.clear();
            jb.records.clear();
        }
    }
}
