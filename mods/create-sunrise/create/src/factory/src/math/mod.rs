//! Experimental deterministic production graphs. Each buffer is dedicated to
//! one item key. Operation order is the arbitration order for shared resources.
//! Times are server ticks. Observations are at the end of a tick.
//! The caller owns the graph exclusively and stops at each external event.
pub mod air;
mod batch;
pub use batch::{Batch, Stroke};
mod checkpoint;
pub mod closure;
pub mod component;
mod cycles;
mod detached;
pub mod exchange;
pub mod partition;
pub mod runtime;
pub mod transport;
pub use detached::Detached;
mod press;
pub use press::{isolated_press, isolated_press_at, press_path};
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Buffer {
    /// Stable item key including components or assembly stage, never an interner index.
    pub key: String,
    pub capacity: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Operation {
    /// (buffer index, units per batch). Inputs are claimed together.
    pub inputs: Vec<(usize, u64)>,
    pub output: (usize, u64),
    pub ticks: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Graph {
    buffers: Vec<Buffer>,
    ops: Vec<Operation>,
    groups: Vec<partition::Group>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGraph,
    InvalidCheckpoint,
    InvalidTransfer,
    UnknownOperation,
    UnknownSite,
    TimeReversed,
}

impl Graph {
    pub fn new(buffers: Vec<Buffer>, ops: Vec<Operation>) -> Result<Self, Error> {
        if ops.is_empty()
            || buffers.iter().any(|b| {
                let name = b.key.split('#').next().unwrap_or_default();
                b.capacity == 0 || name.is_empty() || name == "minecraft:air"
            })
        {
            return Err(Error::InvalidGraph);
        }
        let valid = |(i, n): (usize, u64)| n > 0 && buffers.get(i).is_some_and(|b| n <= b.capacity);
        for op in &ops {
            let mut distinct = BTreeSet::new();
            if op.ticks == 0
                || op.inputs.is_empty()
                || !valid(op.output)
                || op
                    .inputs
                    .iter()
                    .any(|&(i, n)| !valid((i, n)) || i == op.output.0 || !distinct.insert(i))
            {
                return Err(Error::InvalidGraph);
            }
        }
        let groups = partition::compile(&ops, buffers.len());
        Ok(Self {
            buffers,
            ops,
            groups,
        })
    }

    pub fn start(self, now: u64) -> Plant {
        Plant {
            now,
            bins: vec![Stock::default(); self.buffers.len()],
            jobs: vec![
                Job {
                    powered: true,
                    remaining: 0,
                    finished: 0
                };
                self.ops.len()
            ],
            graph: self,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stock {
    pub available: u64,
    /// Space claimed for unfinished work, including unpowered machines.
    pub reserved: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub powered: bool,
    /// Nonzero means the operation owns exactly one batch of its inputs.
    pub remaining: u32,
    pub finished: u64,
}

/// Owns the inventory and in-flight work even when no world is loaded.
#[derive(Debug, PartialEq, Eq)]
pub struct Plant {
    graph: Graph,
    now: u64,
    bins: Vec<Stock>,
    jobs: Vec<Job>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Number of individual group intervals executed, saturating on overflow.
    pub intervals: u64,
    /// Sum of local ticks skipped across groups, saturating on overflow.
    /// Use Plant::now for elapsed world time.
    pub skipped_ticks: u64,
}

impl Plant {
    /// Operations whose material state can be advanced together between
    /// external events. The caller still owns any shared power boundary.
    pub fn operation_groups(&self) -> impl ExactSizeIterator<Item = &[usize]> {
        self.graph.groups.iter().map(|g| g.ops.as_slice())
    }
    pub fn now(&self) -> u64 {
        self.now
    }
    pub fn stocks(&self) -> &[Stock] {
        &self.bins
    }
    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn insert(&mut self, i: usize, n: u64) -> Result<(), Error> {
        let b = self.bins.get_mut(i).ok_or(Error::InvalidTransfer)?;
        if n == 0 || n > self.graph.buffers[i].capacity - b.available - b.reserved {
            return Err(Error::InvalidTransfer);
        }
        b.available += n;
        Ok(())
    }

    pub fn take(&mut self, i: usize, n: u64) -> Result<(), Error> {
        let b = self.bins.get_mut(i).ok_or(Error::InvalidTransfer)?;
        if n == 0 || n > b.available {
            return Err(Error::InvalidTransfer);
        }
        b.available -= n;
        Ok(())
    }

    pub fn set_power(&mut self, op: usize, powered: bool) -> Result<(), Error> {
        self.jobs
            .get_mut(op)
            .ok_or(Error::UnknownOperation)?
            .powered = powered;
        Ok(())
    }

    fn ready(&self, op: &Operation) -> bool {
        let (i, n) = op.output;
        let b = self.bins[i];
        n <= self.graph.buffers[i].capacity - b.available - b.reserved
            && op.inputs.iter().all(|&(i, n)| self.bins[i].available >= n)
    }

    /// The next representable start or completion, if any.
    pub fn next_event(&self) -> Option<u64> {
        self.graph
            .ops
            .iter()
            .zip(&self.jobs)
            .filter_map(|(op, job)| {
                if !job.powered {
                    return None;
                }
                if job.remaining > 0 {
                    return self.now.checked_add(u64::from(job.remaining));
                }
                if self.ready(op) {
                    self.now.checked_add(1)
                } else {
                    None
                }
            })
            .min()
    }

    /// Start in graph order, then run until the first completion or the horizon.
    /// No new input becomes visible between these two boundaries.
    fn interval(&mut self, group: usize, mut dt: u64) -> u64 {
        let members = &self.graph.groups[group].ops;
        for &i in members {
            let op = &self.graph.ops[i];
            if !self.jobs[i].powered {
                continue;
            }
            if self.jobs[i].remaining == 0 {
                if !self.ready(op) {
                    continue;
                }
                for &(b, n) in &op.inputs {
                    self.bins[b].available -= n;
                }
                self.bins[op.output.0].reserved += op.output.1;
                self.jobs[i].remaining = op.ticks;
            }
            dt = dt.min(u64::from(self.jobs[i].remaining));
        }
        // A later consumer may have freed a buffer after its producer's
        // turn. That producer must get a second chance on the very next tick.
        if dt > 1
            && members.iter().any(|&i| {
                let j = &self.jobs[i];
                j.powered && j.remaining == 0 && self.ready(&self.graph.ops[i])
            })
        {
            dt = 1;
        }
        for &index in members {
            let op = &self.graph.ops[index];
            let job = &mut self.jobs[index];
            if !job.powered || job.remaining == 0 {
                continue;
            }
            job.remaining -= dt as u32;
            if job.remaining == 0 {
                let (i, n) = op.output;
                self.bins[i].reserved -= n;
                self.bins[i].available += n;
                job.finished += 1;
            }
        }
        dt
    }

    /// Apply external changes after this call, before simulating the following
    /// tick. Cycle evidence never spans calls.
    pub fn advance_to(&mut self, until: u64) -> Result<Stats, Error> {
        self.run(until, true)
    }

    fn run(&mut self, until: u64, accelerate: bool) -> Result<Stats, Error> {
        if until < self.now {
            return Err(Error::TimeReversed);
        }
        let mut stats = Stats::default();
        // No group can observe another group's intermediate time. Work in
        // place and publish the common clock only after all groups arrive.
        for group in 0..self.graph.groups.len() {
            let mut now = self.now;
            let mut history = cycles::History::default();
            while now < until {
                if accelerate && until - now > 1 {
                    let jump = history.skip(self, group, now, until);
                    if jump > 0 {
                        now += jump;
                        stats.skipped_ticks = stats.skipped_ticks.saturating_add(jump);
                        continue;
                    }
                }
                now += self.interval(group, until - now);
                stats.intervals = stats.intervals.saturating_add(1);
            }
        }
        self.now = until;
        Ok(stats)
    }
}
