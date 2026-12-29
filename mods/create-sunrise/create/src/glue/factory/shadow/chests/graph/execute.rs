//! Compile a read-only prefix from one dimension at the end of a belt phase.
use super::super::{Events, Route, Transfer};
use super::{Chain, CreateWorld, Index, Node, Pos, Snapshot, Store, count, drive};
use factory::math::component::{self, Delta, Line, Port, Projection, Stop};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// The first stock sample is taken after extraction. Later transactions in
// this phase must change that same sample, even across different controllers.
#[derive(Default)]
pub(in crate::glue::factory::shadow::chests) struct Samples {
    input: HashMap<Pos, Option<u64>>,
    space: HashMap<Pos, Option<u64>>,
}
impl Samples {
    pub(in crate::glue::factory::shadow::chests) fn feed(
        &mut self,
        route: Route,
        stock: Option<(u64, u64)>,
    ) {
        if let Some((before, space)) = stock {
            self.input.insert(route.source, before.checked_sub(1));
            self.space.insert(route.target, Some(space));
        } else if let Some(n) = self.input.get_mut(&route.source) {
            *n = n.and_then(|v| v.checked_sub(1));
        }
    }
    pub(in crate::glue::factory::shadow::chests) fn receive(&mut self, p: Pos, outcome: Transfer) {
        if let Some(n) = self.space.get_mut(&p) {
            *n = match outcome {
                Transfer::Delivered => n.and_then(|v| v.checked_sub(1)),
                Transfer::Full => Some(0),
                Transfer::Unknown => None,
            };
        }
    }
    pub(in crate::glue::factory::shadow::chests) fn clear(&mut self) {
        self.input.clear();
        self.space.clear();
    }
}

struct Watch {
    through: u64,
    expected: Delta,
    taken: u64,
    given: u64,
}

#[derive(Default)]
pub(super) struct Checks {
    live: BTreeMap<Pos, Watch>,
    due: BTreeSet<(u64, Pos)>,
}

impl Checks {
    pub(super) fn cancel(&mut self, p: Pos) {
        if let Some(v) = self.live.remove(&p) {
            self.due.remove(&(v.through, p));
            count("factory.component_cancelled", 1);
        }
    }
    pub(super) fn arm(&mut self, now: u64, r: Projection) {
        count("factory.component_projected", 1);
        count("factory.component_ticks", r.through - now);
        count(
            match r.stop {
                Stop::Power => "factory.component_power",
                Stop::Stock => "factory.component_stock",
                Stop::Contention => "factory.component_contention",
                Stop::Drained => "factory.component_drained",
                Stop::Blocked => "factory.component_blocked",
            },
            1,
        );
        for (c, expected) in r.lines {
            if r.through == now {
                continue;
            }
            count("factory.component_expected", expected.given);
            self.due.insert((r.through, c));
            self.live.insert(
                c,
                Watch {
                    through: r.through,
                    expected,
                    taken: 0,
                    given: 0,
                },
            );
        }
    }
}

impl Index {
    #[cfg(test)]
    pub(in crate::glue::factory::shadow::chests) fn deadline(&self, c: Pos) -> Option<u64> {
        self.checks.live.get(&c).map(|w| w.through)
    }
    // Called before Chains consumes the events or removes drained lines.
    pub(in crate::glue::factory::shadow::chests) fn verify(
        &mut self,
        now: u64,
        s: &Store,
        events: &Events,
    ) {
        let checks = &mut self.checks;
        if checks.live.is_empty() {
            return;
        }
        for c in events.feeds.keys() {
            if let Some(v) = checks.live.get_mut(c) {
                v.taken += 1;
            }
        }
        for (c, r) in &events.receipts {
            if let Some(v) = checks.live.get_mut(c) {
                if r.outcome == Transfer::Delivered {
                    v.given += 1;
                } else {
                    checks.cancel(*c);
                }
            }
        }
        while let Some(&(t, c)) = checks.due.first() {
            if t > now {
                break;
            }
            checks.due.pop_first();
            let v = checks.live.remove(&c).unwrap();
            // A press can already own a converted product that lands on
            // the next tick. Include queued items exactly as persistence does.
            let actual = s.export(c).map(|inv| {
                inv.to_save()
                    .items
                    .iter()
                    .map(|i| u64::from(i.count))
                    .sum::<u64>()
            });
            let ok = t == now
                && v.taken == v.expected.taken
                && v.given == v.expected.given
                && actual == Some(v.expected.in_flight);
            count(
                if ok {
                    "factory.component_verified"
                } else {
                    "factory.component_mismatch"
                },
                1,
            );
        }
    }

    fn budget(&self, map: &HashMap<Pos, Option<u64>>, p: Pos, own: u64) -> Option<u64> {
        if let Some(n) = map.get(&p) {
            return *n;
        }
        // Old per-line counters cannot reveal other consumers' withdrawals.
        (self.users.get(&Node::Inventory(p))?.len() == 1).then_some(own)
    }

    pub(super) fn forecast(
        &self,
        w: &CreateWorld,
        dim: usize,
        s: &Store,
        sites: &HashMap<Pos, Chain>,
        group: &BTreeSet<Pos>,
        now: u64,
        samples: &Samples,
    ) -> Option<Projection> {
        let mut lines = Vec::new();
        let mut generators = BTreeSet::new();
        for &c in group {
            let chain = sites.get(&c)?;
            let r = chain.run.as_ref()?;
            let current = Snapshot::line(w, dim, s, c, chain)?;
            if chain.blocked
                || !current.unknown.is_empty()
                || current.edges != self.lines.get(&c)?.edges
                || r.fed.checked_sub(r.delivered)? != chain.queue.len() as u64
            {
                return None;
            }
            for node in current.nodes() {
                if let Node::Generator(p) = node {
                    generators.insert(p);
                }
            }
            let a = chain.route.source;
            let b = chain.route.target;
            lines.push(Line {
                controller: c,
                input: Port {
                    pos: a,
                    key: &chain.input,
                    remaining: self.budget(&samples.input, a, r.supply.checked_sub(r.fed)?)?,
                },
                output: Port {
                    pos: b,
                    key: &chain.output,
                    remaining: self.budget(&samples.space, b, r.space.checked_sub(r.delivered)?)?,
                },
                fed: r.fed,
                delivered: r.delivered,
                batch: &r.batch,
            });
        }
        if generators.is_empty() {
            return None;
        }
        let result = component::project(now, &lines, None)?;
        let mut end = result.through;
        // A generator shared by a belt, press and pump burns once. No
        // physical tank credit from future, unconfirmed pipe transfers.
        for p in generators {
            if let drive::Drive::Diesel(Some(t)) = drive::trace(w, dim, p, end - now)? {
                end = now.checked_add(t)?.checked_sub(1)?;
            }
        }
        if end == result.through {
            Some(result)
        } else {
            component::project(now, &lines, end.checked_add(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contemporaneous_samples_do_not_duplicate_inventory() {
        let r = Route {
            source: [0; 3],
            target: [2; 3],
            extended: false,
        };
        let mut s = Samples::default();
        s.feed(r, Some((5, 7)));
        s.feed(r, None);
        s.receive(r.target, Transfer::Delivered);
        assert_eq!(s.input[&r.source], Some(3));
        assert_eq!(s.space[&r.target], Some(6));
        s.feed(r, Some((3, 6)));
        assert_eq!(s.input[&r.source], Some(2));
        s.receive(r.target, Transfer::Unknown);
        assert_eq!(s.space[&r.target], None);
        s.clear();
        assert!(s.input.is_empty() && s.space.is_empty());
    }
}
