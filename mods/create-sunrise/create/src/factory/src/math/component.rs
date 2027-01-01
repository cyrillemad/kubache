//! Exact prefix of connected one-to-one press lines. Independent clocks
//! remain valid until a common budget runs out or power changes. No
//! arbitration of same-tick conflicts outside the host.
mod delivery;
pub use delivery::{Delivery, first_full};

use super::Batch;
use crate::Pos;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub struct Port<'a> {
    pub pos: Pos,
    pub key: &'a str,
    /// Available inputs or compatible free slots at the end of now.
    pub remaining: u64,
}

pub struct Line<'a> {
    pub controller: Pos,
    pub input: Port<'a>,
    pub output: Port<'a>,
    pub batch: &'a Batch,
    pub fed: u64,
    pub delivered: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delta {
    pub taken: u64,
    pub given: u64,
    pub in_flight: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Stock,
    Contention,
    Power,
    Drained,
    Blocked,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Projection {
    /// Inclusive end of the safe prefix. A contested transfer or power
    /// change belongs to the next tick, never to this projection.
    pub through: u64,
    pub stop: Stop,
    pub lines: BTreeMap<Pos, Delta>,
    pub remaining: BTreeMap<Pos, u64>,
}

struct Clock<'a> {
    line: &'a Line<'a>,
    src: usize,
    dst: usize,
}

impl Clock<'_> {
    fn delta(&self, t: u64) -> Option<Delta> {
        let l = self.line;
        let fed = l.batch.fed_by(t);
        let given = l.batch.delivered_by(t);
        Some(Delta {
            taken: fed.checked_sub(l.fed)?,
            given: given.checked_sub(l.delivered)?,
            in_flight: fed.checked_sub(given)?,
        })
    }
}

/// Power deadline is the first tick whose order is not proven. The caller
/// must aggregate shared generators once and invalidate on external writes.
pub fn project(now: u64, lines: &[Line<'_>], power: Option<u64>) -> Option<Projection> {
    let mut end = u64::MAX;
    let mut stop = Stop::Drained;
    let mut slots = BTreeMap::new();
    let mut limits = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    let mut clocks = Vec::new();
    for l in lines {
        if !ids.insert(l.controller)
            || l.batch.fed_by(now) != l.fed
            || l.batch.delivered_by(now) != l.delivered
            || l.fed <= l.delivered
            || l.input.key.is_empty()
            || l.output.key.is_empty()
        {
            return None;
        }
        let (last, why) = if let Some(t) = l.batch.blocked_at() {
            (t.checked_sub(1)?, Stop::Blocked)
        } else {
            (l.batch.drained_at()?, Stop::Drained)
        };
        if last < end || (last == end && why == Stop::Blocked) {
            end = last;
            stop = why;
        }
        let mut bind = |port: Port<'_>, out: bool| {
            let (i, key, role) = slots.entry(port.pos).or_insert_with(|| {
                let i = limits.len();
                limits.push(port.remaining);
                (i, port.key.to_owned(), out)
            });
            (*role == out && key == port.key && limits[*i] == port.remaining).then_some(*i)
        };
        clocks.push(Clock {
            line: l,
            src: bind(l.input, false)?,
            dst: bind(l.output, true)?,
        });
    }
    if let Some(t) = power
        && t <= end
    {
        end = t.checked_sub(1)?;
        stop = Stop::Power;
    }
    if clocks.is_empty() || end < now {
        return None;
    }
    let mut left = limits.clone();
    let check = |t: u64, remaining: &mut [u64]| -> Option<Option<Stop>> {
        remaining.copy_from_slice(&limits);
        let mut hit = None;
        for c in &clocks {
            let d = c.delta(t)?;
            for (i, n) in [(c.src, d.taken), (c.dst, d.given)] {
                if n == 0 {
                    continue;
                }
                let Some(rest) = remaining[i].checked_sub(n) else {
                    return Some(Some(Stop::Contention));
                };
                remaining[i] = rest;
                if rest == 0 {
                    hit = Some(Stop::Stock);
                }
            }
        }
        Some(hit)
    };
    // Monotone demand on each port. Never iterate over ticks or stacks.
    if check(end, &mut left)?.is_some() {
        let mut lo = now;
        while end - lo > 1 {
            let mid = lo + (end - lo) / 2;
            if check(mid, &mut left)?.is_some() {
                end = mid;
            } else {
                lo = mid;
            }
        }
        stop = check(end, &mut left)??;
        if stop == Stop::Contention {
            end = lo;
            check(end, &mut left)?;
        }
    }
    let mut result = BTreeMap::new();
    for c in clocks {
        result.insert(c.line.controller, c.delta(end)?);
    }
    Some(Projection {
        through: end,
        stop,
        lines: result,
        remaining: slots
            .into_iter()
            .map(|(p, (i, _, _))| (p, left[i]))
            .collect(),
    })
}

#[cfg(test)]
mod tests;
