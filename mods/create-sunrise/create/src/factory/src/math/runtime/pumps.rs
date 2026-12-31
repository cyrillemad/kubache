//! Exact, confirmed pump schedules. On each transfer turn, production
//! and fuel burn happen first. A transfer is never credit for that turn.
//! The caller owns pipe validation and must stop at any external change.
use super::{Circuit, Prefix, Tank};
use crate::{
    Pos,
    math::{Error, Stats},
};

#[derive(Clone, Copy, Debug)]
pub struct Pump {
    pub controller: Pos,
    /// First transfer after this tick's production. The snapshot at
    /// plant.now() already includes all transfers through that tick.
    pub first: u64,
    pub every: u64,
    pub limit: u32,
}

pub struct Pumped {
    pub prefix: Prefix,
    pub attempts: u64,
    pub moved: u64,
}

impl Pump {
    fn at_or_after(self, earliest: u64) -> Option<u64> {
        if earliest <= self.first {
            return Some(self.first);
        }
        let periods = (earliest - self.first).div_ceil(self.every);
        self.first.checked_add(periods.checked_mul(self.every)?)
    }

    pub(super) fn next(self, circuit: &Circuit, until: u64) -> Result<Option<u64>, Error> {
        let p = circuit.plant();
        let m = circuit.motor(self.controller).ok_or(Error::UnknownSite)?;
        let ticks = until - p.now();
        let mut wait = 1;
        if p.stocks()[m.supply].available == 0 {
            // No other input can appear inside a closed horizon. A stopped
            // producer cannot wake here. A ready producer costs a full batch.
            if p.next_event().is_none() {
                return Ok(None);
            }
            let Some(producer) = p
                .graph
                .ops
                .iter()
                .zip(p.jobs())
                .filter(|(op, job)| op.output.0 == m.supply && job.powered)
                .map(|(op, job)| {
                    if job.remaining > 0 {
                        job.remaining
                    } else {
                        op.ticks
                    }
                })
                .min()
            else {
                return Ok(None);
            };
            wait = u64::from(producer);
        }
        if m.tank.amount == m.capacity && m.auxiliary_mb == 0 {
            // Simulate one mB with identical fractional debt to find the
            // first usable slot, including f32 rounding.
            let drain = Tank {
                amount: 1,
                ..m.tank
            }
            .project(ticks)
            .ok_or(Error::InvalidGraph)?;
            if drain.tank.amount != 0 {
                return Ok(None);
            }
            wait = wait.max(drain.elapsed);
        }
        Ok(p.now()
            .checked_add(wait)
            .and_then(|at| self.at_or_after(at))
            .filter(|&t| t <= until))
    }
}

impl Circuit {
    /// Pumps competing for a buffer run in the supplied host order. Never
    /// move unfinished output, never wake on behalf of an empty engine.
    /// On a power boundary the caller resolves the next tick in the world.
    pub fn advance_pumped(&mut self, until: u64, pumps: &[Pump]) -> Result<Pumped, Error> {
        if until < self.plant().now() {
            return Err(Error::TimeReversed);
        }
        self.validate_pumps(pumps)?;
        self.run_pumped(until, pumps)
    }

    pub(super) fn validate_pumps(&self, pumps: &[Pump]) -> Result<(), Error> {
        // One confirmed path per controller. Two indistinguishable feeds
        // could count the same pump twice.
        let mut sinks = std::collections::BTreeSet::new();
        for pump in pumps {
            if !sinks.insert(pump.controller)
                || pump.every == 0
                || pump.limit == 0
                || self.motor(pump.controller).is_none()
            {
                return Err(Error::InvalidTransfer);
            }
        }
        Ok(())
    }

    fn run_pumped(&mut self, until: u64, pumps: &[Pump]) -> Result<Pumped, Error> {
        let mut stats = Stats::default();
        let (mut attempts, mut moved) = (0u64, 0u64);
        let mut due = Vec::with_capacity(pumps.len());
        while self.plant().now() < until {
            let mut end = until;
            due.clear();
            for pump in pumps {
                let t = pump.next(self, end)?;
                if let Some(t) = t {
                    end = t;
                }
                due.push(t);
            }
            let prefix = self.advance(end)?;
            stats.intervals = stats.intervals.saturating_add(prefix.stats.intervals);
            stats.skipped_ticks = stats
                .skipped_ticks
                .saturating_add(prefix.stats.skipped_ticks);
            if prefix.power_boundary {
                break;
            }
            for (pump, &t) in pumps.iter().zip(&due) {
                if t != Some(end) {
                    continue;
                }
                let amount = self.transfer(pump.controller, pump.limit)?;
                attempts = attempts.saturating_add(1);
                moved = moved.saturating_add(u64::from(amount));
            }
        }
        let through = self.plant().now();
        Ok(Pumped {
            prefix: Prefix {
                through,
                power_boundary: through < until,
                stats,
            },
            attempts,
            moved,
        })
    }
}

#[cfg(test)]
mod tests;
