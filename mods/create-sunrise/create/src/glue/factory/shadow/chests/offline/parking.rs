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
    // None means live since an earlier partial return.
    missing: Option<BTreeSet<Chunk>>,
}

#[derive(Default)]
pub(super) struct Owners {
    entries: HashMap<Pos, Entry>,
    index: HashMap<Chunk, BTreeSet<Pos>>,
    claims: HashMap<Pos, Pos>,
    ready: BTreeSet<Pos>,
}

impl Owners {
    pub(super) fn insert(&mut self, t: Ticket, missing: Option<Chunk>) -> bool {
        let c = t.shape.controller;
        let resources = [c, t.route.source, t.route.target, t.press_pos, t.inlet_pos];
        if resources.iter().any(|p| self.claims.contains_key(p)) {
            return false;
        }
        for p in resources {
            self.claims.insert(p, c);
        }
        for chunk in t.route.columns() {
            self.index.entry(chunk).or_default().insert(c);
        }
        self.entries.insert(
            c,
            Entry {
                ticket: t,
                missing: missing.map(|k| BTreeSet::from([k])),
            },
        );
        true
    }

    fn remove(&mut self, c: Pos) -> Ticket {
        let t = self.entries.remove(&c).unwrap().ticket;
        for p in [c, t.route.source, t.route.target, t.press_pos, t.inlet_pos] {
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
        for c in self.index.get(&k).cloned().unwrap_or_default() {
            self.ready.remove(&c);
            if let Some(m) = &mut self.entries.get_mut(&c).unwrap().missing {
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
            if let Some(m) = &mut self.entries.get_mut(&c).unwrap().missing
                && m.remove(&k)
                && m.is_empty()
            {
                self.ready.insert(c);
            }
        }
    }

    pub(super) fn take(&mut self) -> Vec<Ticket> {
        std::mem::take(&mut self.ready)
            .into_iter()
            .map(|c| self.remove(c))
            .collect()
    }
}
