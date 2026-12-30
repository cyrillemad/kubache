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
pub mod runtime;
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
    internal: Vec<usize>,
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
        let mut read = BTreeSet::new();
        let mut written = BTreeSet::new();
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
            read.extend(distinct);
            written.insert(op.output.0);
        }
        let internal = read.intersection(&written).copied().collect();
        Ok(Self {
            buffers,
            ops,
            internal,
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
    pub intervals: u64,
    pub skipped_ticks: u64,
}

impl Plant {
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
    fn interval(&mut self, until: u64) {
        let mut dt = until - self.now;
        for i in 0..self.jobs.len() {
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
            && self
                .graph
                .ops
                .iter()
                .zip(&self.jobs)
                .any(|(op, j)| j.powered && j.remaining == 0 && self.ready(op))
        {
            dt = 1;
        }
        for (op, job) in self.graph.ops.iter().zip(&mut self.jobs) {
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
        self.now += dt;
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
        let mut history = cycles::History::default();
        while self.now < until {
            if accelerate && until - self.now > 1 && history.skip(self, until, &mut stats) {
                continue;
            }
            self.interval(until);
            stats.intervals += 1;
        }
        Ok(stats)
    }
}
