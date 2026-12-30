//! Whole-line replay at pressure refresh boundaries. The isolated gasoline
//! circuit and the machines may repeat after different numbers of frames.
use super::*;
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

pub(super) const FRAME: i64 = 40;
const HISTORY: usize = 384;

#[derive(Default, Debug)]
pub(super) struct Stats {
    pub skipped: i64,
    pub periods: u32,
    pub produced: u32,
    pub first_period: i64,
    pub fuel_period: i64,
    #[cfg(test)]
    pub last_productive_jump: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fuel {
    pub inlet: u32,
    pub motor: u32,
    pub fire: u32,
    pub refill_in: i64,
}
impl Fuel {
    pub fn read(l: &Level, refill_at: i64) -> Self {
        Self {
            inlet: l.stock[&up(l.graph.pump)].1,
            motor: l.stock[&l.graph.motor].1,
            fire: l.stock[&l.graph.fire].1,
            refill_in: refill_at - l.now,
        }
    }
    pub fn write(self, l: &mut Level) {
        for (p, n) in [
            (up(l.graph.pump), self.inlet),
            (l.graph.motor, self.motor),
            (l.graph.fire, self.fire),
        ] {
            l.stock.get_mut(&p).unwrap().1 = n;
        }
    }
}

#[derive(PartialEq)]
pub(super) struct Phase {
    pub inventories: [u32; 8],
    pub cargo: [VecDeque<i64>; 7],
    pub arms: [bool; 3],
    pub timers: [i64; 2],
    pub drills: Vec<(Pos, drill::Breaker, i64)>,
    pub mixer: Mixer,
    pub press: Press,
    pub mill: Millstone,
    pub crusher: crusher::Crusher,
    pub pipes: Transport,
}

impl Phase {
    fn normalize(&mut self, drive: i64) {
        for q in &mut self.cargo {
            for due in q {
                *due -= drive;
            }
        }
        for t in &mut self.timers {
            *t = (*t - drive).max(0);
        }
        for (_, d, wake) in &mut self.drills {
            // Breakers are immediately rearmed on every break. The lazy
            // callback only acts at -1, which never survives a turn here.
            d.lazy = Default::default();
            *wake = (*wake - drive).max(0);
        }
    }
}

pub(super) struct Point {
    pub tick: i64,
    pub drive: i64,
    pub vault: u32,
    pub made: u32,
    pub poured: u32,
    pub counts: [u32; 7],
    pub calls: Vec<u32>,
    pub fuel: Fuel,
    pub phase: Phase,
}

struct Frame {
    point: Point,
    low: u32,
    high: u32,
    debits: u64,
}

pub(super) struct Jump {
    pub ticks: i64,
    pub periods: u32,
    pub since: i64,
    pub vault: u32,
    pub counts: [u32; 7],
    pub calls: Vec<u32>,
    pub from: usize,
    pub fuel: Fuel,
    pub poured: u32,
    pub motor: engine::Engine,
}

pub(super) struct History {
    frames: Vec<Frame>,
    fuel_pipes: BTreeSet<Pos>,
    low: u32,
    high: u32,
    debits: u64,
    pub stats: Stats,
}

// Conservative isolation. Even adjacent pipes with closed faces are grouped.
// Neither a tank alias nor any pipe may link the two fluid domains.
fn isolated(l: &Level, tr: &Transport) -> Option<BTreeSet<Pos>> {
    let g = l.graph;
    let fuel = [up(g.pump), g.motor, g.fire];
    let mut pending = vec![g.pump];
    for (&p, cell) in &l.cells {
        if matches!(cell, Cell::Tank) && fuel.contains(l.aliases.get(&p).unwrap_or(&p)) {
            for d in Dir::ALL {
                let q = step(p, d);
                if tr.pipes.contains_key(&q) {
                    pending.push(q);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(p) = pending.pop() {
        if !seen.insert(p) {
            continue;
        }
        for d in Dir::ALL {
            let q = step(p, d);
            if tr.pipes.contains_key(&q) {
                pending.push(q);
            } else if matches!(l.cells.get(&q), Some(Cell::Tank))
                && !fuel.contains(l.aliases.get(&q).unwrap_or(&q))
            {
                return None;
            }
        }
    }
    Some(seen)
}

impl History {
    pub fn new(l: &Level, tr: &Transport) -> Option<Self> {
        Some(Self {
            frames: vec![],
            fuel_pipes: isolated(l, tr)?,
            low: u32::MAX,
            high: 0,
            debits: 0,
            stats: Stats::default(),
        })
    }
    pub fn reset(&mut self) {
        self.frames.clear();
        self.low = u32::MAX;
        self.high = 0;
        self.debits = 0;
    }
    pub fn stock(&mut self, n: u32) {
        self.low = self.low.min(n);
        self.high = self.high.max(n);
    }
    pub fn debit(&mut self, tick: i64) {
        self.debits |= 1 << ((tick - 1) % FRAME);
    }

    // All samples have the same absolute phase modulo 40 and the same
    // pressure state on the fuel side. No demand from lava can reach it.
    fn same_pressure(&self, a: &Transport, b: &Transport) -> bool {
        self.fuel_pipes
            .iter()
            .all(|p| a.pipes.get(p) == b.pipes.get(p) && a.pumps.get(p) == b.pumps.get(p))
    }

    pub fn sample(
        &mut self,
        mut p: Point,
        case: Case,
        capacity: u32,
        e: &engine::Engine,
    ) -> Option<Jump> {
        p.phase.normalize(p.drive);
        if self.frames.len() == HISTORY
            || self.frames.last().is_some_and(|f| {
                p.tick - f.point.tick != FRAME
                    || p.drive - f.point.drive != FRAME
                    || !self.same_pressure(&p.phase.pipes, &f.point.phase.pipes)
            })
        {
            self.reset();
        }
        self.frames.push(Frame {
            low: self.low,
            high: self.high,
            debits: self.debits,
            point: p,
        });
        self.low = u32::MAX;
        self.high = 0;
        self.debits = 0;
        let end = self.frames.len() - 1;
        let now = &self.frames[end].point;
        let past = &self.frames[..end];
        let f = past.iter().rposition(|r| r.point.fuel == now.fuel)?;
        let i = past.iter().rposition(|r| r.point.phase == now.phase)?;
        let old = &past[i].point;
        let period = now.tick - old.tick;
        let gain = now.made - old.made;
        let (low, high) = self.frames[i + 1..]
            .iter()
            .fold((old.vault, old.vault), |(a, b), r| {
                (a.min(r.low), b.max(r.high))
            });
        let mut limit = ((LIMIT - now.tick - 1) / period) as u32;
        // Never skip the turn on which the barrel first becomes full.
        if let Some(fits) = (case.space - now.made).saturating_sub(1).checked_div(gain) {
            limit = limit.min(fits);
        }
        let drift = now.vault as i64 - old.vault as i64;
        limit = limit.min(vault_limit(low, high, capacity, drift));
        if limit == 0 {
            return None;
        }
        let mut motor = e.clone();
        let mut poured = now.poured;
        let mut cursor = f;
        let mut accepted = None;
        'repeat: for periods in 1..=limit {
            for _ in i..end {
                let next = &self.frames[cursor + 1];
                poured += next.point.poured - self.frames[cursor].point.poured;
                // Reproduce expiry and the final pour on the ordinary path.
                if poured >= case.buckets {
                    break 'repeat;
                }
                if !verify_debits(&mut motor, next.debits) {
                    break 'repeat;
                }
                cursor += 1;
                if cursor == end {
                    cursor = f;
                }
            }
            accepted = Some((
                periods,
                poured,
                motor.clone(),
                self.frames[cursor].point.fuel,
            ));
        }
        let (periods, poured, motor, fuel) = accepted?;
        let ticks = period * i64::from(periods);
        let jump = Jump {
            ticks,
            periods,
            since: old.drive,
            vault: (i64::from(now.vault) + drift * i64::from(periods)) as u32,
            counts: std::array::from_fn(|j| (now.counts[j] - old.counts[j]) * periods),
            calls: now
                .calls
                .iter()
                .zip(&old.calls)
                .map(|(a, b)| (a - b) * periods)
                .collect(),
            from: old.made as usize,
            fuel,
            poured,
            motor,
        };
        if self.stats.first_period == 0 {
            self.stats.first_period = period;
            self.stats.fuel_period = now.tick - past[f].point.tick;
        }
        self.stats.periods += periods;
        self.stats.skipped += ticks;
        self.stats.produced += gain * periods;
        #[cfg(test)]
        if gain > 0 {
            self.stats.last_productive_jump = now.tick + ticks;
        }
        self.reset();
        Some(jump)
    }
}

// A changing vault must stay strictly interior even between arrival and
// extraction in a single turn. If it touched either boundary, replay directly.
fn vault_limit(low: u32, high: u32, capacity: u32, drift: i64) -> u32 {
    if drift == 0 {
        return u32::MAX;
    }
    if low == 0 || high >= capacity {
        return 0;
    }
    if drift > 0 {
        (capacity - high - 1) / drift as u32
    } else {
        (low - 1) / (-drift) as u32
    }
}

// Fuel debt drifts in f32. Only a matching debit on every turn keeps
// the recorded pump deliveries valid. The scratch motor is discarded
// on a mismatch. With a continuously fed modular engine the amount held
// above the next debit doesn't influence debt arithmetic.
fn verify_debits(e: &mut engine::Engine, mask: u64) -> bool {
    let gas = e.tank.unwrap().0;
    e.tank = Some((gas, 1000));
    for i in 0..FRAME {
        if e.quiet_turn() != (mask & (1 << i) != 0) {
            return false;
        }
    }
    true
}

pub(super) fn shift(t: &mut i64, j: &Jump) {
    if *t > j.since {
        *t += j.ticks;
    }
}
