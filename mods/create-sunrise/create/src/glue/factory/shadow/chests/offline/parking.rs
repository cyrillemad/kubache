//! One ticket per controller. Columns index owners, never inventory copies.
use super::{Pos, Route, Ticket, column, simulate::ResultLine};
use std::collections::{BTreeSet, HashMap};

type Chunk = [i32; 2];

// Only the straight, isolated one-to-one press solver uses this key.
// Translation, lateral easing and rotation do not affect delivery. Never
// reuse a result containing a stack, even one waiting for insertion.
#[derive(Hash, Eq, PartialEq)]
struct DrainKey {
    at: u64,
    next_exit: u64,
    period: u64,
    input: String,
    output: String,
    supply: u32,
    space: u32,
    cooldown: u32,
    length: u8,
    segment: u8,
    moving: i32,
    facing: u8,
    extended: bool,
    positive: bool,
    speed: u32,
    rpm: u32,
    press: (u8, i32, bool, bool),
    queue: Vec<(u32, bool, bool, i32, Option<i32>, bool)>,
}

impl DrainKey {
    fn new(t: &Ticket) -> Option<Self> {
        let belt = &t.belt;
        if t.shape.slope != factory::Slope::Horizontal
            || t.supply as usize + belt.items.len() > t.space as usize
            || belt.transported().items.len() != belt.items.len()
        {
            return None;
        }
        let mut queue = Vec::with_capacity(belt.items.len());
        for i in &belt.items {
            if i.removing
                || i.held_externally
                || i.stalled
                || i.count != 1
                || i.progress.is_some()
                || i.fan != Default::default()
                || (i.item != t.input && i.item != t.output)
            {
                return None;
            }
            queue.push((
                i.position.to_bits(),
                i.item == t.output,
                i.locked,
                i.inserted_at,
                i.inserted_from.map(|d| d.index()),
                i.at_funnel,
            ));
        }
        Some(Self {
            at: t.at,
            next_exit: t.next_exit,
            period: t.period,
            input: t.input.clone(),
            output: t.output.clone(),
            supply: t.supply,
            space: t.space,
            cooldown: t.cooldown,
            length: t.shape.length,
            segment: t.segment,
            moving: t.moving.index(),
            facing: t.shape.facing as u8,
            extended: t.route.extended,
            positive: belt.positive,
            speed: t.speed.to_bits(),
            rpm: t.rpm.to_bits(),
            press: (
                t.press.mode.index(),
                t.press.ticks,
                t.press.running,
                t.press.finished,
            ),
            queue,
        })
    }
}

impl Route {
    // Horizontal straight belts. The chests are one block beyond the ends.
    pub(in crate::glue::factory::shadow::chests) fn columns(self) -> BTreeSet<Chunk> {
        let [x, z] = column(self.source);
        let [u, v] = column(self.target);
        (x.min(u)..=x.max(u))
            .flat_map(|i| (z.min(v)..=z.max(v)).map(move |j| [i, j]))
            .collect()
    }
}

impl Ticket {
    // The outlet and every intermediate segment belong to this line too.
    // A competing claim on one of them must not survive a restart.
    pub(super) fn resources(&self) -> BTreeSet<Pos> {
        let c = self.shape.controller;
        let [x, y, z] = c;
        let [dx, _, dz] = self.moving.offset();
        let sign = if self.speed > 0. { 1 } else { -1 };
        let mut positions = BTreeSet::from([
            c,
            self.inlet_pos,
            self.press_pos,
            self.route.source,
            self.route.target,
        ]);
        for i in 0..i32::from(self.shape.length) {
            positions.insert([x + dx * sign * i, y, z + dz * sign * i]);
        }
        let [u, v, w] = self.route.target;
        positions.insert([u - dx, v, w - dz]);
        positions
    }

    pub(super) fn local_writes(&self, taken: u32, given: u32) -> bool {
        let home = column(self.shape.controller);
        column(self.press_pos) == home
            && column(self.inlet_pos) == home
            && (taken == 0 || column(self.route.source) == home)
            && (given == 0 || column(self.route.target) == home)
    }
}

struct Entry {
    ticket: Ticket,
    alarm: Option<u64>,
    settled: Option<ResultLine>,
    // If the controller could have ticked during the gap, never publish.
    frozen: bool,
    // None means live since an earlier partial return.
    missing: Option<BTreeSet<Chunk>>,
}

#[derive(Default)]
pub(super) struct Owners {
    entries: HashMap<Pos, Entry>,
    index: HashMap<Chunk, BTreeSet<Pos>>,
    claims: HashMap<Pos, Pos>,
    ready: BTreeSet<Pos>,
    restored: BTreeSet<Chunk>,
    alarms: BTreeSet<(u64, Pos)>,
}

impl Owners {
    // One disk admission per loaded column. Preflight *all* claims before
    // registering any. An existing unload ticket remains authoritative.
    pub(super) fn restore(&mut self, chunk: Chunk, tickets: Vec<Ticket>) -> bool {
        if tickets.is_empty() || !self.restored.insert(chunk) {
            return false;
        }
        if !self.can_claim(chunk, &tickets) {
            return false;
        }
        for ticket in tickets {
            // No callbacks or competing access after the validation pass.
            self.register(ticket, Some(chunk));
        }
        true
    }

    fn can_claim(&self, chunk: Chunk, tickets: &[Ticket]) -> bool {
        let mut seen = BTreeSet::new();
        let mut groups = std::collections::BTreeMap::<Pos, Vec<&Ticket>>::new();
        for t in tickets {
            if t.group_size > 1 {
                groups.entry(t.common_port()).or_default().push(t);
            }
            for p in t.resources() {
                if column(p) != chunk || self.claims.contains_key(&p) {
                    return false;
                }
                if t.group_size > 1 && p == t.common_port() {
                    continue;
                }
                if !seen.insert(p) {
                    return false;
                }
            }
        }
        groups
            .into_iter()
            .all(|(target, members)| seen.insert(target) && super::shared::valid(&members))
    }

    pub(super) fn insert(&mut self, t: Ticket, missing: Option<Chunk>) -> bool {
        if t.group_size != 1 {
            return false;
        }
        if t.resources().iter().any(|p| self.claims.contains_key(p)) {
            return false;
        }
        self.register(t, missing);
        true
    }

    fn register(&mut self, t: Ticket, missing: Option<Chunk>) {
        let c = t.shape.controller;
        for p in t.resources() {
            self.claims.insert(p, c);
        }
        for chunk in t.route.columns() {
            self.index.entry(chunk).or_default().insert(c);
        }
        // Schedule only on actual unload. Disk admissions are already
        // returning and must use the elapsed interval from the checkpoint.
        self.entries.insert(
            c,
            Entry {
                alarm: None,
                settled: None,
                ticket: t,
                frozen: missing == Some(column(c)),
                missing: missing.map(|k| BTreeSet::from([k])),
            },
        );
    }

    fn remove(&mut self, c: Pos) -> Ticket {
        let e = self.entries.remove(&c).unwrap();
        if let Some(at) = e.alarm {
            self.alarms.remove(&(at, c));
        }
        let t = e.ticket;
        for p in t.resources() {
            self.claims.remove(&p);
        }
        for k in t.route.columns() {
            let ids = self.index.get_mut(&k).unwrap();
            ids.remove(&c);
            if ids.is_empty() {
                self.index.remove(&k);
            }
        }
        t
    }

    pub(super) fn live(&self, k: Chunk) -> HashMap<Pos, Ticket> {
        self.index
            .get(&k)
            .into_iter()
            .flatten()
            .filter_map(|&c| {
                let e = &self.entries[&c];
                e.missing.is_none().then(|| (c, e.ticket.clone()))
            })
            .collect()
    }

    pub(super) fn unload(&mut self, k: Chunk, sites: Vec<Ticket>) {
        self.restored.remove(&k);
        for c in self.index.get(&k).cloned().unwrap_or_default() {
            self.ready.remove(&c);
            let entry = self.entries.get_mut(&c).unwrap();
            if let Some(m) = &mut entry.missing {
                if m.is_empty() && k != column(c) {
                    entry.frozen = false;
                }
                m.insert(k);
            } else {
                self.remove(c);
            }
        }
        let mut groups = std::collections::BTreeMap::<Pos, Vec<Ticket>>::new();
        for t in sites {
            if t.group_size > 1 {
                groups.entry(t.common_port()).or_default().push(t);
            } else {
                let c = t.shape.controller;
                if self.insert(t, Some(k)) {
                    self.arm(c);
                }
            }
        }
        for group in groups.into_values() {
            if self.can_claim(k, &group) {
                for t in group {
                    let c = t.shape.controller;
                    self.register(t, Some(k));
                    self.arm(c);
                }
            }
        }
    }

    fn arm(&mut self, c: Pos) {
        let e = self.entries.get_mut(&c).unwrap();
        if e.frozen
            && e.ticket.input_turn.is_none()
            && e.ticket.output_turn.is_none()
            && e.ticket.power.is_some()
            && e.ticket.route.columns().len() == 1
            && let Some(at) = e.ticket.terminal_alarm()
        {
            e.alarm = Some(at);
            self.alarms.insert((at, c));
        }
        crate::glue::probe::count("factory.offline_parked", 1);
    }

    pub(super) fn loaded(&mut self, k: Chunk) {
        for &c in self.index.get(&k).into_iter().flatten() {
            let e = self.entries.get_mut(&c).unwrap();
            if let Some(m) = &mut e.missing
                && m.remove(&k)
            {
                if m.is_empty() {
                    self.ready.insert(c);
                } else if k == column(c) {
                    e.frozen = false;
                }
            }
        }
    }

    // The original ticket remains authoritative. This is a disposable
    // forecast, never an inventory or a second source of checkpoint data.
    pub(super) fn settle_due(&mut self, now: u64) -> usize {
        let mut drains = HashMap::<DrainKey, ResultLine>::new();
        let mut reused = 0;
        while let Some(&(at, c)) = self.alarms.first() {
            if at > now {
                break;
            }
            self.alarms.pop_first();
            let e = self.entries.get_mut(&c).unwrap();
            e.alarm = None;
            if !e.frozen || self.ready.contains(&c) {
                continue;
            }
            let key = DrainKey::new(&e.ticket);
            if let Some(r) = key.as_ref().and_then(|k| drains.get(k)) {
                let mut result = r.clone();
                // Basin state belongs to this press and is not advanced by a belt stroke.
                result.press.operator = e.ticket.press.operator;
                e.settled = Some(result);
                reused += 1;
                crate::glue::probe::count("factory.offline_reused", 1);
                crate::glue::probe::count("factory.offline_settled", 1);
                continue;
            }
            let _timer = crate::glue::probe::timer("factory.offline_settle");
            // Run until proven quiescence. The solver bounds work between
            // deliveries and rejects any discrepancy with the batch clock.
            e.settled = e
                .ticket
                .project(u64::MAX)
                .filter(|r| r.settled_at.is_some());
            if let Some(r) = &e.settled {
                if let Some(key) = key
                    && r.belt.is_empty()
                    && r.taken == e.ticket.supply
                {
                    drains.insert(key, r.clone());
                }
                crate::glue::probe::count("factory.offline_settled", 1);
            }
        }
        reused
    }

    pub(super) fn take(&mut self) -> Vec<(Ticket, bool, Option<ResultLine>)> {
        std::mem::take(&mut self.ready)
            .into_iter()
            .map(|c| {
                let e = self.entries.get_mut(&c).unwrap();
                let frozen = e.frozen;
                let result = e.settled.take();
                (self.remove(c), frozen, result)
            })
            .collect()
    }
}
