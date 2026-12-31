//! A repeat is exact equality of all internal inventories and machine timers.
//! Reservations are implied by nonzero timers. Power is constant for one run.
//! External sources only decrease, sinks only fill. A failed boundary check
//! stays false, and all successful claims still fit if a whole period fits.
use super::Plant;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub(super) struct History {
    phases: FxHashMap<Vec<u64>, Point>,
}

struct Point {
    tick: u64,
    available: Vec<u64>,
    finished: Vec<u64>,
}

// Bound speculative storage per graph. A missed repeat only costs time.
const MAX_PHASES: usize = 128;

impl History {
    pub(super) fn skip(&mut self, p: &mut Plant, group: usize, now: u64, until: u64) -> u64 {
        let g = &p.graph.groups[group];
        let phase: Vec<_> = g
            .ops
            .iter()
            .map(|&i| u64::from(p.jobs[i].remaining))
            .chain(g.internal.iter().map(|&i| p.bins[i].available))
            .collect();
        let Some(old) = self.phases.get(&phase) else {
            if self.phases.len() == MAX_PHASES {
                self.phases.clear();
            }
            self.phases.insert(
                phase,
                Point {
                    tick: now,
                    available: g.bins.iter().map(|&i| p.bins[i].available).collect(),
                    finished: g.ops.iter().map(|&i| p.jobs[i].finished).collect(),
                },
            );
            return 0;
        };
        let period = now - old.tick;
        let mut repeats = (until - now) / period;
        for (&i, &before) in g.bins.iter().zip(&old.available) {
            let bin = &p.bins[i];
            let spec = &p.graph.buffers[i];
            let n = bin.available;
            if n < before {
                repeats = repeats.min(n / (before - n));
            } else if n > before {
                let free = spec.capacity - n - bin.reserved;
                repeats = repeats.min(free / (n - before));
            }
        }
        if repeats == 0 {
            return 0;
        }
        for (&i, &before) in g.bins.iter().zip(&old.available) {
            let bin = &mut p.bins[i];
            let n = bin.available;
            if n < before {
                bin.available -= (before - n) * repeats;
            } else {
                bin.available += (n - before) * repeats;
            }
        }
        for (&i, &before) in g.ops.iter().zip(&old.finished) {
            let job = &mut p.jobs[i];
            // At most one completion per tick, so finished <= now.
            job.finished += (job.finished - before) * repeats;
        }
        let jump = repeats * period;
        self.phases.clear();
        jump
    }
}
