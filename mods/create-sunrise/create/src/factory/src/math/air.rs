//! One shared catchment for all emitters whose drops can interact.
//! A certified trajectory is reusable until geometry or launch motion changes.
//! No world entities are spawned. Unknown paths must stay with live physics.
use std::collections::BTreeMap;

pub type Point = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    ticks: u64,
    pub landing: Point,
}

pub enum Segment {
    Clear,
    // Feet after collision resolution, supplied by the geometry adapter.
    Rest(Point),
    Unknown,
}

impl Flight {
    /// Compile once per distinct launch. Inspect the swept item box, not
    /// just the end cell. Fluids, pickup, merging or uncertain contacts
    /// require an explicit model or Unknown. Never extrapolate past evidence.
    pub fn trace(
        mut p: Point,
        mut v: Point,
        known_ticks: u64,
        mut inspect: impl FnMut(Point, Point) -> Segment,
    ) -> Option<Self> {
        if !p.into_iter().chain(v).all(f64::is_finite) {
            return None;
        }
        for ticks in 1..=known_ticks {
            v[1] -= 0.04;
            let q = std::array::from_fn(|i| p[i] + v[i]);
            if !q.into_iter().all(f64::is_finite) {
                return None;
            }
            match inspect(p, q) {
                Segment::Unknown => return None,
                Segment::Rest(landing) => {
                    return landing
                        .into_iter()
                        .all(f64::is_finite)
                        .then_some(Self { ticks, landing });
                }
                Segment::Clear => {}
            }
            p = q;
            v = v.map(|x| x * f64::from(0.98f32));
        }
        None
    }
    pub fn ticks(self) -> u64 {
        self.ticks
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Stack {
    pub key: String,
    pub count: u32,
}

#[derive(Default)]
struct Queue {
    // Landing time, then emission order for simultaneous arrivals.
    drops: BTreeMap<(u64, u64), (Point, Stack)>,
    serial: u64,
    held: u64,
}

/// Both limits apply through flight AND while waiting on the floor.
/// Supply remaining physical budgets after accounting for existing entities.
pub struct Air {
    items: u64,
    stacks: usize,
    queue: Queue,
}

/// Peak simultaneous occupancy from a periodic source. Include a launch
/// on the landing tick (source may run before pickup). A blocked receiver
/// consumes this same budget, never an additional unbounded floor queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub items: u64,
    pub stacks: usize,
}

impl Budget {
    pub fn periodic(flight: Flight, period: u64, burst: Self) -> Option<Self> {
        if burst.stacks == 0 || burst.items < u64::try_from(burst.stacks).ok()? {
            return None;
        }
        let batches = flight.ticks.checked_div(period)?.checked_add(1)?;
        Some(Self {
            items: burst.items.checked_mul(batches)?,
            stacks: burst.stacks.checked_mul(batches.try_into().ok()?)?,
        })
    }

    pub fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            items: self.items.checked_add(other.items)?,
            stacks: self.stacks.checked_add(other.stacks)?,
        })
    }

    /// Intersect demand with the site's physical limits. Deduct existing
    /// ground entities even if the player placed them before detachment.
    pub fn open(self, site: Self, occupied: Self) -> Air {
        Air::new(
            self.items.min(site.items).saturating_sub(occupied.items),
            self.stacks.min(site.stacks).saturating_sub(occupied.stacks),
        )
    }
}

impl Air {
    pub fn new(items: u64, stacks: usize) -> Self {
        Self {
            items,
            stacks,
            queue: Queue::default(),
        }
    }
    pub fn held(&self) -> u64 {
        self.queue.held
    }
    pub fn stacks(&self) -> usize {
        self.queue.drops.len()
    }
    pub fn fits(&self, n: u32) -> bool {
        n > 0 && self.stacks() < self.stacks && u64::from(n) <= self.items - self.held()
    }
    /// One actual item entity per emission. Return the entire stack on
    /// backpressure. No pending overflow list and no partial source debit.
    pub fn emit(&mut self, now: u64, flight: Flight, stack: Stack) -> Result<(), Stack> {
        let Some(at) = now.checked_add(flight.ticks) else {
            return Err(stack);
        };
        let Some(id) = self.queue.serial.checked_add(1) else {
            return Err(stack);
        };
        if !self.fits(stack.count) || stack.key.is_empty() {
            return Err(stack);
        }
        self.queue.serial = id;
        self.queue.held += u64::from(stack.count);
        self.queue.drops.insert((at, id), (flight.landing, stack));
        Ok(())
    }
    /// One recipe can throw several different outputs. Preflight every
    /// landing before taking ownership of any part of the batch.
    pub fn emit_batch(
        &mut self,
        now: u64,
        batch: Vec<(Flight, Stack)>,
    ) -> Result<(), Vec<(Flight, Stack)>> {
        let mut room = self.items - self.held();
        if batch.is_empty()
            || batch.len() > self.stacks - self.stacks()
            || self.queue.serial.checked_add(batch.len() as u64).is_none()
        {
            return Err(batch);
        }
        for (flight, s) in &batch {
            let n = u64::from(s.count);
            if n == 0 || n > room || s.key.is_empty() || now.checked_add(flight.ticks).is_none() {
                return Err(batch);
            }
            room -= n;
        }
        for (flight, s) in batch {
            self.emit(now, flight, s).expect("preflighted batch");
        }
        Ok(())
    }
    /// After a blocked landing wake on receiver change or a new arrival.
    pub fn next_arrival(&self, now: u64) -> Option<u64> {
        use std::ops::Bound::*;
        self.queue
            .drops
            .range((Excluded((now, u64::MAX)), Unbounded))
            .next()
            .map(|(&(t, _), _)| t)
    }
    /// Run at arrival or on a receiver change. The callback gives the
    /// remaining room for this stack in a shadow receiver and reserves
    /// min(room, count) there. No credit for the remainder.
    pub fn collect(&mut self, now: u64, mut accept: impl FnMut(Point, &Stack) -> u32) -> u64 {
        let before = self.held();
        let q = &mut self.queue;
        q.drops.retain(|&(t, _), (point, s)| {
            if t <= now {
                let n = accept(*point, s).min(s.count);
                q.held -= u64::from(n);
                s.count -= n;
            }
            s.count > 0
        });
        before - self.held()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stone(n: u32) -> Stack {
        Stack {
            key: "stone".into(),
            count: n,
        }
    }
    fn fall() -> Flight {
        Flight::trace([0., 0.1, 0.], [0.25, 0., 0.], 2, |_, q| {
            if q[1] <= 0. {
                Segment::Rest([q[0], 0., q[2]])
            } else {
                Segment::Clear
            }
        })
        .unwrap()
    }
    #[test]
    fn simultaneous_arrivals_and_existing_entities_share_capacity() {
        let burst = Budget {
            items: 32,
            stacks: 1,
        };
        let peak = Budget::periodic(fall(), 1, burst).unwrap();
        assert_eq!(
            peak,
            Budget {
                items: 96,
                stacks: 3
            }
        );
        let both = peak
            .plus(Budget::periodic(fall(), 3, burst).unwrap())
            .unwrap();
        let a = both.open(
            Budget {
                items: 100,
                stacks: 3,
            },
            Budget {
                items: 50,
                stacks: 1,
            },
        );
        assert!(a.fits(50));
        assert!(!a.fits(51));
        assert!(!both.open(both, both).fits(1));
        assert!(Budget::periodic(fall(), 0, burst).is_none());
        assert!(
            Budget::periodic(
                fall(),
                1,
                Budget {
                    items: u64::MAX,
                    stacks: 1
                }
            )
            .is_none()
        );
    }
    #[test]
    fn multi_output_admission_is_atomic() {
        let mut a = Air::new(64, 2);
        let batch = vec![(fall(), stone(63)), (fall(), stone(2))];
        let mut rejected = a.emit_batch(0, batch).unwrap_err();
        assert_eq!((a.held(), a.stacks()), (0, 0));
        rejected[1].1.count = 1;
        a.emit_batch(0, rejected).unwrap();
        assert_eq!((a.held(), a.stacks()), (64, 2));
    }
    #[test]
    fn compile_air_once_or_decline() {
        let f = fall();
        assert_eq!(f.ticks(), 2);
        assert_eq!(f.landing, [0.25 + 0.25 * f64::from(0.98f32), 0., 0.]);
        assert!(Flight::trace([0.; 3], [0.; 3], 3, |_, _| Segment::Unknown).is_none());
        assert!(Flight::trace([0.; 3], [0.; 3], 3, |_, _| Segment::Clear).is_none());
    }
    #[test]
    fn shared_floor_does_not_accumulate_during_absence() {
        let mut a = Air::new(65, 2);
        let f = fall();
        a.emit(0, f, stone(64)).unwrap();
        assert_eq!(a.emit(0, f, stone(2)), Err(stone(2)));
        a.emit(1, f, stone(1)).unwrap();
        assert_eq!(a.next_arrival(0), Some(2));
        assert_eq!(a.collect(1, |_, _| panic!()), 0);
        assert_eq!(a.collect(2, |_, _| 10), 10);
        assert_eq!(a.next_arrival(2), Some(3));
        assert!(!a.fits(1));
        let later = 1_000_000_000;
        assert_eq!(a.collect(later, |_, _| 0), 0);
        assert_eq!(a.next_arrival(later), None);
        assert_eq!(a.emit(later, f, stone(1)), Err(stone(1)));
        assert_eq!(a.held(), 55);
        assert_eq!(a.collect(later, |_, s| s.count), 55);
        assert_eq!(a.collect(later, |_, _| panic!()), 0);
        assert!(a.fits(64));
        assert_eq!(a.emit(u64::MAX, f, stone(1)), Err(stone(1)));
    }
}
