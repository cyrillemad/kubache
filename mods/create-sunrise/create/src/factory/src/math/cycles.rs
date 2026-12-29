//! A repeat is exact equality of all internal inventories and machine timers.
//! Reservations are implied by nonzero timers. Power is constant for one run.
//! External sources only decrease, sinks only fill. A failed boundary check
//! stays false, and all successful claims still fit if a whole period fits.
use super::{Plant, Stats};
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
    pub(super) fn skip(&mut self, p: &mut Plant, until: u64, stats: &mut Stats) -> bool {
        let phase: Vec<_> = p
            .jobs
            .iter()
            .map(|j| u64::from(j.remaining))
            .chain(p.graph.internal.iter().map(|&i| p.bins[i].available))
            .collect();
        let Some(old) = self.phases.get(&phase) else {
            if self.phases.len() == MAX_PHASES {
                self.phases.clear();
            }
            self.phases.insert(
                phase,
                Point {
                    tick: p.now,
                    available: p.bins.iter().map(|b| b.available).collect(),
                    finished: p.jobs.iter().map(|j| j.finished).collect(),
                },
            );
            return false;
        };
        let period = p.now - old.tick;
        let mut repeats = (until - p.now) / period;
        for ((bin, spec), &before) in p.bins.iter().zip(&p.graph.buffers).zip(&old.available) {
            let n = bin.available;
            if n < before {
                repeats = repeats.min(n / (before - n));
            } else if n > before {
                let free = spec.capacity - n - bin.reserved;
                repeats = repeats.min(free / (n - before));
            }
        }
        if repeats == 0 {
            return false;
        }
        for (bin, &before) in p.bins.iter_mut().zip(&old.available) {
            let n = bin.available;
            if n < before {
                bin.available -= (before - n) * repeats;
            } else {
                bin.available += (n - before) * repeats;
            }
        }
        for (job, &before) in p.jobs.iter_mut().zip(&old.finished) {
            // At most one completion per tick, so finished <= now.
            job.finished += (job.finished - before) * repeats;
        }
        let jump = repeats * period;
        p.now += jump;
        stats.skipped_ticks += jump;
        self.phases.clear();
        true
    }
}
