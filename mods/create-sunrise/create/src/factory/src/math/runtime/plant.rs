//! Compile a confirmed, single connected recipe graph. Items are units and
//! fluids are integer mB. The controller tank is distinct from its upstream
//! supply. The host resolves pump order and the actual last powered tick.
use super::Tank;
use crate::{
    Pos,
    math::{
        Error, Plant, Stats,
        closure::{Drive, Plan, Port},
    },
};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Motor {
    pub supply: usize,
    pub fluid: String,
    pub capacity: u32,
    pub tank: Tank,
    /// Confirmed additional whole mB consumed per powered turn from this
    /// controller (e.g. a steady burner). Rebind on any demand change.
    pub auxiliary_mb: u32,
}

impl Motor {
    // Keep engine debt independent of any whole-unit withdrawals.
    fn remaining(&self, ticks: u64) -> Option<Tank> {
        let mut tank = self.tank.project(ticks)?.tank;
        let used = ticks.checked_mul(u64::from(self.auxiliary_mb))?;
        tank.amount = tank.amount.saturating_sub(u32::try_from(used).ok()?);
        Some(tank)
    }

    fn safe_ticks(&self, ticks: u64) -> Option<u64> {
        if self.auxiliary_mb == 0 {
            return Some(horizon([self.tank], ticks)?.0);
        }
        // Between transfers both consumers only withdraw. Search only if
        // the endpoint is already dry. Leave the last unit to the host.
        let mut hi = ticks.min(u64::from(
            (self.tank.amount.checked_sub(1)?) / self.auxiliary_mb,
        ));
        if self.remaining(hi)?.amount > 0 {
            return Some(hi);
        }
        let mut lo = 0;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if self.remaining(mid)?.amount > 0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(lo)
    }
}

/// Earliest uncertain turn for a group of shared engines. At most one
/// tank per physical controller; a duration is relative to the snapshot.
pub fn horizon(tanks: impl IntoIterator<Item = Tank>, ticks: u64) -> Option<(u64, bool)> {
    let mut safe = ticks;
    for tank in tanks {
        if tank.amount == 0 {
            return None;
        }
        let b = tank.project(safe)?;
        if b.tank.amount == 0 {
            safe = b.elapsed.checked_sub(1)?;
        }
    }
    Some((safe, safe < ticks))
}

/// Choose a profitable, confirmed interval or let the host step normally.
/// The minimum is a host measurement for the specific fallback and group.
/// The final drain and any event outside this window still belong to the host.
pub fn autonomous_ticks(
    tanks: impl IntoIterator<Item = Tank>,
    ticks: u64,
    minimum: u64,
) -> Option<u64> {
    if ticks < minimum || ticks == 0 {
        return None;
    }
    let (safe, _) = horizon(tanks, ticks)?;
    (safe > 0 && safe >= minimum).then_some(safe)
}

pub struct Circuit {
    pub(super) plant: Plant,
    pub(super) motors: BTreeMap<Pos, Motor>,
    plan: Plan,
    pub(super) bindings: Vec<Option<Pos>>,
}
pub struct Prefix {
    pub through: u64,
    pub power_boundary: bool,
    pub stats: Stats,
}
impl Circuit {
    /// None in the binding table means a proven fixed drive, never unknown.
    /// Caller supplies one complete group in deterministic game order.
    pub fn compile(
        plant: Plant,
        bindings: &[Option<Pos>],
        motors: BTreeMap<Pos, Motor>,
    ) -> Option<Self> {
        if motors.values().any(|m| m.tank.amount == 0) {
            return None;
        }
        Self::bind(plant, bindings, motors)
    }

    // A dry controller is valid only for a closed circuit with an explicit
    // restart policy. The conservative prefix API still requires fuel.
    pub(super) fn bind(
        plant: Plant,
        bindings: &[Option<Pos>],
        motors: BTreeMap<Pos, Motor>,
    ) -> Option<Self> {
        let mut drives = Vec::new();
        let mut referenced = std::collections::BTreeSet::new();
        for p in bindings {
            drives.push(if let Some(p) = p {
                let m = motors.get(p)?;
                if m.capacity == 0
                    || m.tank.amount > m.capacity
                    || m.fluid != plant.graph.buffers.get(m.supply)?.key
                {
                    return None;
                }
                m.tank.project(0)?;
                referenced.insert(*p);
                Drive::Engine {
                    supply: m.supply,
                    change: None,
                }
            } else {
                Drive::Fixed
            });
        }
        if referenced.len() != motors.len() {
            return None;
        }
        let plan = plant.discover(0, &drives, &vec![Port::Owned; plant.bins.len()])?;
        if plan.operations.len() != plant.jobs.len() || plan.buffers.len() != plant.bins.len() {
            return None;
        }
        Some(Self {
            plant,
            motors,
            plan,
            bindings: bindings.to_vec(),
        })
    }
    fn powered_ticks(&self, ticks: u64) -> Result<u64, Error> {
        self.motors.values().try_fold(ticks, |limit, motor| {
            motor.safe_ticks(limit).ok_or(Error::InvalidGraph)
        })
    }
    pub fn plant(&self) -> &Plant {
        &self.plant
    }
    pub fn motor(&self, p: Pos) -> Option<&Motor> {
        self.motors.get(&p)
    }
    pub fn affected(&self, operations: &[usize], buffers: &[usize]) -> bool {
        self.plan.affected(operations, buffers)
    }
    pub fn into_parts(self) -> (Plant, BTreeMap<Pos, Motor>) {
        (self.plant, self.motors)
    }
    /// Changes at this boundary apply before the next simulated tick.
    pub fn transfer(&mut self, controller: Pos, limit: u32) -> Result<u32, Error> {
        let m = self.motors.get_mut(&controller).ok_or(Error::UnknownSite)?;
        self.plant
            .refuel(m.supply, &m.fluid, &mut m.tank.amount, m.capacity, limit)
    }
    /// One alarm for the next observation, capped by the first uncertain
    /// turn. Internal recipe completions are handled by advance, not by
    /// waking the host. A stalled producer can still have a running motor.
    pub fn wake_at(&self, observe: u64) -> Result<Option<u64>, Error> {
        let now = self.plant.now();
        let ticks = observe.checked_sub(now).ok_or(Error::TimeReversed)?;
        if self.plant.next_event().is_none() && self.motors.is_empty() {
            return Ok(None);
        }
        let safe = self.powered_ticks(ticks)?;
        Ok(Some(now + safe))
    }
    pub fn advance(&mut self, until: u64) -> Result<Prefix, Error> {
        let ticks = until
            .checked_sub(self.plant.now())
            .ok_or(Error::TimeReversed)?;
        let safe = self.powered_ticks(ticks)?;
        let power_boundary = safe < ticks;
        let through = self.plant.now() + safe;
        let mut next = Vec::new();
        for m in self.motors.values() {
            next.push(m.remaining(safe).ok_or(Error::InvalidGraph)?);
        }
        let stats = self.plant.advance_to(through)?;
        for (m, tank) in self.motors.values_mut().zip(next) {
            m.tank = tank;
        }
        Ok(Prefix {
            through,
            power_boundary,
            stats,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Buffer, Graph, Operation};
    #[test]
    fn choose_using_confirmed_ticks_before_the_first_drain() {
        let short = Tank {
            amount: 3,
            debt: 0.0,
            rate: 0.25,
        };
        let long = Tank {
            amount: 100,
            ..short
        };
        assert_eq!(autonomous_ticks([], 10, 10), Some(10));
        assert_eq!(autonomous_ticks([], 0, 0), None);
        assert_eq!(autonomous_ticks([long], 9, 10), None);
        assert_eq!(autonomous_ticks([long, short], 1000, 12), None);
        assert_eq!(autonomous_ticks([short, long], 1000, 11), Some(11));
        assert_eq!(
            autonomous_ticks([Tank { amount: 0, ..long }], 1000, 10),
            None
        );
        assert_eq!(
            autonomous_ticks(
                [Tank {
                    rate: f32::NAN,
                    ..long
                }],
                1000,
                10
            ),
            None
        );
    }

    fn setup() -> Circuit {
        setup_with(50, 2, 0.25)
    }
    fn setup_with(stock: u64, amount: u32, rate: f32) -> Circuit {
        // A fuel producer, a lava mixer and a press. Both machines share
        // one running engine. Stock upstream is not already in the engine.
        let bins = [
            ("crude", stock),
            ("gas", stock * 2),
            ("stone", stock * 2),
            ("lava", 200),
            ("flint", stock * 2),
            ("gravel", stock),
            ("andesite", stock),
        ]
        .map(|(key, capacity)| Buffer {
            key: key.into(),
            capacity,
        })
        .into_iter()
        .collect();
        let ops = vec![
            Operation {
                inputs: vec![(0, 1)],
                output: (1, 2),
                ticks: 3,
            },
            Operation {
                inputs: vec![(2, 1)],
                output: (3, 50),
                ticks: 2,
            },
            Operation {
                inputs: vec![(3, 100), (4, 2), (5, 1)],
                output: (6, 1),
                ticks: 4,
            },
        ];
        let mut p = Graph::new(bins, ops).unwrap().start(0);
        for (i, n) in [(0, stock), (2, stock * 2), (4, stock * 2), (5, stock)] {
            p.insert(i, n).unwrap();
        }
        let pos = [0; 3];
        let motor = Motor {
            auxiliary_mb: 0,
            supply: 1,
            fluid: "gas".into(),
            capacity: 1000,
            tank: Tank {
                amount,
                rate,
                debt: 0.,
            },
        };
        Circuit::compile(p, &[None, Some(pos), Some(pos)], [(pos, motor)].into()).unwrap()
    }
    #[test]
    #[ignore = "manual scaling bench, outside the server"]
    fn scale_circuits() {
        use std::{hint::black_box, time::Instant};
        // Enough materials and energy to stay busy throughout. Compare
        // equal initial snapshots, excluding construction on both paths.
        const TICKS: u64 = 1000;
        for copies in [10, 100, 1000, 10000] {
            let mut timings = [Vec::new(), Vec::new()];
            for trial in 0..6 {
                let mut reference = (0..copies)
                    .map(|_| setup_with(1000, 1000, 0.1))
                    .collect::<Vec<_>>();
                let mut fast = (0..copies)
                    .map(|_| setup_with(1000, 1000, 0.1))
                    .collect::<Vec<_>>();
                let mut skipped = 0;
                for method in [trial % 2, 1 - trial % 2] {
                    let start = Instant::now();
                    if method == 0 {
                        for c in &mut reference {
                            let motor = c.motors.get_mut(&[0; 3]).unwrap();
                            for t in 1..=TICKS {
                                c.plant.run(t, false).unwrap();
                                motor.tank.debt += motor.tank.rate;
                                if motor.tank.debt >= 1.0 {
                                    motor.tank.debt -= 1.;
                                    motor.tank.amount -= 1;
                                }
                            }
                        }
                        black_box(&reference);
                    } else {
                        for c in &mut fast {
                            let prefix = c.advance(TICKS).unwrap();
                            assert_eq!(prefix.through, TICKS);
                            skipped += prefix.stats.skipped_ticks;
                        }
                        black_box(&fast);
                    }
                    if trial > 0 {
                        timings[method].push(start.elapsed().as_nanos());
                    }
                }
                for (a, b) in reference.iter().zip(&fast) {
                    assert_eq!(a.plant, b.plant);
                    assert_eq!(a.motor([0; 3]).unwrap().tank, b.motor([0; 3]).unwrap().tank);
                }
                if trial == 5 {
                    let [slow, quick] = timings.each_mut().map(|x| {
                        x.sort();
                        x[2]
                    });
                    println!(
                        "copies={copies} tick_ns={slow} fast_ns={quick} skipped={skipped} each={}",
                        fast[0].plant.stocks()[6].available
                    );
                }
            }
        }
    }

    #[test]
    fn scheduled_group_wakes_once_and_sleeps_without_a_clock() {
        use crate::math::runtime::Schedule;
        let mut q = Schedule::default();
        let c = setup();
        let pos = [0; 3];
        let target = [1; 3];
        assert!(
            q.park([pos, target].into(), c.wake_at(500).unwrap(), c)
                .is_ok()
        );
        assert!(q.due(6).is_none());
        let (tick, mut c) = q.due(7).unwrap();
        assert_eq!(c.advance(tick).unwrap().through, 7);
        assert_eq!(c.wake_at(500).unwrap(), Some(7)); // host must decide
        c.transfer(pos, 4).unwrap();
        assert_eq!(c.wake_at(500).unwrap(), Some(23));
        assert!(q.park([pos, target].into(), Some(23), c).is_ok());
        let mut changed = q.take(target).unwrap();
        changed.advance(11).unwrap();
        assert_eq!(changed.advance(9).err(), Some(Error::TimeReversed));
        assert!(q.due(23).is_none());
        let empty = Graph::new(
            vec![
                Buffer {
                    key: "a".into(),
                    capacity: 1,
                },
                Buffer {
                    key: "b".into(),
                    capacity: 1,
                },
            ],
            vec![Operation {
                inputs: vec![(0, 1)],
                output: (1, 1),
                ticks: 2,
            }],
        )
        .unwrap()
        .start(0);
        let sleeping = Circuit::compile(empty, &[None], BTreeMap::new()).unwrap();
        assert_eq!(sleeping.wake_at(u64::MAX).unwrap(), None);
        assert!(q.park([pos, target].into(), None, sleeping).is_ok());
        assert!(q.due(u64::MAX).is_none());
        let (mut plant, motors) = q.take(pos).unwrap().into_parts();
        plant.advance_to(100).unwrap();
        plant.insert(0, 1).unwrap();
        let restarted = Circuit::compile(plant, &[None], motors).unwrap();
        assert_eq!(restarted.wake_at(140).unwrap(), Some(140));
    }

    #[test]
    fn one_motor_stops_disjoint_lines_at_one_boundary() {
        use crate::math::tests::{bin, op};
        let make = || {
            let mut plant = Graph::new(
                vec![
                    bin("oil", 100),
                    bin("gas", 100),
                    bin("ore", 100),
                    bin("plate", 100),
                    bin("ore", 100),
                    bin("plate", 100),
                ],
                vec![
                    op(&[(0, 1)], (1, 1), 3),
                    op(&[(2, 1)], (3, 1), 5),
                    op(&[(4, 1)], (5, 1), 7),
                ],
            )
            .unwrap()
            .start(0);
            for b in [0, 2, 4] {
                plant.insert(b, 100).unwrap();
            }
            let id = [1, 0, 0];
            let motor = Motor {
                auxiliary_mb: 0,
                supply: 1,
                fluid: "gas".into(),
                capacity: 64,
                tank: Tank {
                    amount: 10,
                    rate: 0.25,
                    debt: 0.,
                },
            };
            Circuit::compile(plant, &[None, Some(id), Some(id)], [(id, motor)].into()).unwrap()
        };
        let mut c = make();
        let mut reference = make();
        assert_eq!(c.plant.operation_groups().len(), 3);
        let prefix = c.advance(500).unwrap();
        assert_eq!(prefix.through, 39);
        assert!(prefix.power_boundary);
        assert_eq!(c.motor([1, 0, 0]).unwrap().tank.amount, 1);
        assert_eq!(c.advance(500).unwrap().through, 39);
        for t in 1..=39 {
            reference.advance(t).unwrap();
        }
        assert_eq!(c.plant.checkpoint(), reference.plant.checkpoint());
        assert_eq!(c.transfer([1, 0, 0], 7).unwrap(), 7);
        reference.transfer([1, 0, 0], 7).unwrap();
        assert_eq!(c.advance(500).unwrap().through, 67);
        for t in 40..=67 {
            reference.advance(t).unwrap();
        }
        assert_eq!(c.plant.checkpoint(), reference.plant.checkpoint());
        assert_eq!(
            c.motor([1, 0, 0]).unwrap().tank,
            reference.motor([1, 0, 0]).unwrap().tank
        );
    }

    fn check_closed_fuel(stock: u64, ticks: u64) {
        use crate::math::runtime::Pump;
        let feed = Pump {
            controller: [0; 3],
            first: 7,
            every: 11,
            limit: 3,
        };
        let make = || setup_with(stock, 1, 0.4);
        let mut closed = make().close(vec![feed]).unwrap();
        let mut reference = make();
        let mut moved = 0;
        let mut burned = 0;
        let mut stops = 0;
        let mut starts = 0;
        for t in 1..=ticks {
            let m = reference.motors.get_mut(&feed.controller).unwrap();
            let powered = m.tank.amount > 0;
            if powered {
                m.tank.debt += m.tank.rate;
                if m.tank.debt >= 1. {
                    m.tank.debt -= 1.;
                    m.tank.amount -= 1;
                    burned += 1;
                }
            }
            reference.plant.advance_to(t).unwrap();
            if t >= feed.first && (t - feed.first) % feed.every == 0 {
                moved += u64::from(reference.transfer(feed.controller, feed.limit).unwrap());
            }
            let on = reference.motor(feed.controller).unwrap().tank.amount != 0;
            starts += u64::from(!powered && on);
            stops += u64::from(powered && !on);
            for op in [1, 2] {
                reference.plant.set_power(op, on).unwrap();
            }
        }
        let report = closed.advance_to(ticks).unwrap();
        let tank = closed.motor(feed.controller).unwrap().tank;
        assert_eq!(closed.plant(), reference.plant());
        assert_eq!(tank, reference.motor(feed.controller).unwrap().tank);
        assert_eq!(
            (report.starts, report.stops, report.moved, report.burned),
            (starts, stops, moved, burned)
        );
        assert_eq!(1 + moved, burned + u64::from(tank.amount));
        assert_eq!(
            2 * closed.plant().jobs()[0].finished,
            moved + closed.plant().stocks()[1].available
        );
        let output = closed.plant().stocks()[6].available;
        assert!(output > 0 && starts > 0 && stops > 0 && report.boundaries < ticks);
        println!(
            "closed ticks={ticks} boundaries={} stops={stops} starts={starts} moved={moved} burned={burned} tank={} andesite={output}",
            report.boundaries, tank.amount
        );
    }

    #[test]
    fn resume_with_dry_tank_preserves_work_and_fractional_debt() {
        use crate::math::runtime::{ClosedCircuit, Pump};
        let pumps = vec![Pump {
            controller: [0; 3],
            first: 7,
            every: 11,
            limit: 3,
        }];
        let bindings = [None, Some([0; 3]), Some([0; 3])];
        let make = || setup_with(40, 1, 0.4).close(pumps.clone()).unwrap();
        let mut full = make();
        full.advance_to(200).unwrap();
        let mut first = make();
        first.advance_to(3).unwrap();
        let (p, m) = first.into_parts();
        assert_eq!(m[&[0; 3]].tank.amount, 0);
        assert!(m[&[0; 3]].tank.debt > 0.);
        assert!(p.jobs()[1].remaining > 0 && !p.jobs()[1].powered);
        let mut restored = ClosedCircuit::compile(p, &bindings, m, pumps).unwrap();
        for end in [3, 6, 7, 8, 50, 200] {
            restored.advance_to(end).unwrap();
        }
        assert_eq!(full.plant(), restored.plant());
        assert_eq!(
            full.motor([0; 3]).unwrap().tank,
            restored.motor([0; 3]).unwrap().tank
        );
    }

    #[test]
    fn fixed_refinery_restarts_two_shared_jobs() {
        check_closed_fuel(30, 200);
        check_closed_fuel(30, 1000);
    }

    #[test]
    #[ignore = "refinery, shared drive and recipe parity over one hour"]
    fn compare_closed_fuel() {
        check_closed_fuel(10000, 72000);
    }

    #[test]
    fn combustion_and_shared_resources_match_tick_reference() {
        let mut plan = setup();
        assert!(plan.affected(&[], &[1]));
        let first = plan.advance(1000).unwrap();
        assert!(first.power_boundary);
        assert_eq!(first.through, 7);
        assert_eq!(plan.motor([0; 3]).unwrap().tank.amount, 1);
        assert_eq!(plan.plant().stocks()[1].available, 4);
        assert_eq!(plan.advance(1000).unwrap().through, 7);
        assert_eq!(plan.transfer([0; 3], 9).unwrap(), 4);
        assert_eq!(plan.transfer([0; 3], 9).unwrap(), 0);
        assert_eq!(plan.advance(1000).unwrap().through, 23);
        assert_eq!(plan.transfer([0; 3], 10).unwrap(), 10);
        let mut reference = setup();
        for t in 1..=62 {
            reference.advance(t).unwrap();
            if t == 7 || t == 23 {
                reference.transfer([0; 3], 10).unwrap();
            }
        }
        plan.advance(62).unwrap();
        assert_eq!(plan.plant(), reference.plant());
        assert_eq!(
            plan.motor([0; 3]).unwrap().tank,
            reference.motor([0; 3]).unwrap().tank
        );
        assert_eq!(plan.plant().stocks()[6].available, 14);
        assert_eq!(plan.plant().stocks()[1].available + 14, 40);
    }
}
