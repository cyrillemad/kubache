//! One ticket per controller. Columns index owners, never inventory copies.
use super::{Pos, Route, Ticket, column};
use std::collections::{BTreeSet, HashMap};

type Chunk = [i32; 2];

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
}

impl Owners {
    // One disk admission per loaded column. Preflight *all* claims before
    // registering any. An existing unload ticket remains authoritative.
    pub(super) fn restore(&mut self, chunk: Chunk, tickets: Vec<Ticket>) -> bool {
        if tickets.is_empty() || !self.restored.insert(chunk) {
            return false;
        }
        let mut seen = BTreeSet::new();
        if tickets.iter().any(|t| {
            t.resources()
                .iter()
                .any(|p| column(*p) != chunk || self.claims.contains_key(p) || !seen.insert(*p))
        }) {
            return false;
        }
        for ticket in tickets {
            // No callbacks or competing access after the validation pass.
            self.register(ticket, Some(chunk));
        }
        true
    }

    pub(super) fn insert(&mut self, t: Ticket, missing: Option<Chunk>) -> bool {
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
        self.entries.insert(
            c,
            Entry {
                ticket: t,
                frozen: missing == Some(column(c)),
                missing: missing.map(|k| BTreeSet::from([k])),
            },
        );
    }

    fn remove(&mut self, c: Pos) -> Ticket {
        let t = self.entries.remove(&c).unwrap().ticket;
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
        for t in sites {
            if self.insert(t, Some(k)) {
                crate::glue::probe::count("factory.offline_parked", 1);
            }
        }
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

    pub(super) fn take(&mut self) -> Vec<(Ticket, bool)> {
        std::mem::take(&mut self.ready)
            .into_iter()
            .map(|c| {
                let frozen = self.entries[&c].frozen;
                (self.remove(c), frozen)
            })
            .collect()
    }
}
