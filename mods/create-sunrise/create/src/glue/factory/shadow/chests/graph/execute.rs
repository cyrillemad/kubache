//! Compile a read-only prefix from one dimension at the end of a belt phase.
use super::super::{Events, Route, Transfer, offline::proof::Proof};
use super::{Chain, CreateWorld, Index, Node, Pos, Snapshot, Store, count, drive};
use factory::math::component::{self, Line, Port, Projection, Stop};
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

use create_engine::tank::Fluid;
use factory::math::runtime::{self, Schedule, Tank};

// All engines sharing a source see its stock exactly once. Predict the
// total, not a division of transfers between pump branches.
#[derive(Default)]
struct Fuel {
    engines: BTreeMap<Pos, (Pos, Fluid, Tank)>,
    sources: BTreeMap<Pos, Fluid>,
    totals: BTreeMap<Pos, u64>,
}
impl Fuel {
    fn add(&mut self, source: Pos, n: u32) {
        *self.totals.entry(source).or_default() += u64::from(n);
    }
    fn capture(
        w: &CreateWorld,
        dim: usize,
        nodes: &BTreeSet<Node>,
        supplies: &BTreeMap<Pos, Pos>,
    ) -> Option<Self> {
        let mut fuel = Self::default();
        for &n in nodes {
            match n {
                Node::Tank(p) => {
                    let (at, m) = w.tank(dim, p)?;
                    if at != p {
                        return None;
                    }
                    let f = m.tank.fluid?;
                    fuel.sources.insert(p, f);
                    fuel.add(p, m.tank.amount);
                }
                Node::Generator(p) => {
                    if let Some(e) = w.dims.get(dim)?.diesel.engines.get(&p) {
                        let f = e.tank?.0;
                        let tank = drive::tank(e)?;
                        let source = *supplies.get(&p)?;
                        fuel.engines.insert(p, (source, f, tank));
                        fuel.add(source, tank.amount);
                    }
                }
                _ => {}
            }
        }
        Some(fuel)
    }
    fn advance(&mut self, ticks: u64) -> Option<()> {
        for (source, _, tank) in self.engines.values_mut() {
            let b = tank.project(ticks)?;
            if b.tank.amount == 0 {
                return None;
            }
            let total = self.totals.get_mut(source)?;
            *total = total.checked_sub(u64::from(tank.amount - b.tank.amount))?;
            *tank = b.tank;
            count("factory.fuel_steps", b.steps);
            count("factory.fuel_skipped", ticks - b.steps);
        }
        Some(())
    }
    fn matches(&self, w: &CreateWorld, dim: usize) -> bool {
        let mut actual = BTreeMap::<Pos, u64>::new();
        for (&p, &(source, f, tank)) in &self.engines {
            let Some(e) = w.dims[dim].diesel.engines.get(&p) else {
                return false;
            };
            let Some((fluid, n)) = e.tank else {
                return false;
            };
            if fluid != f
                || e.debt.to_bits() != tank.debt.to_bits()
                || e.settled_burn_rate() != Some(tank.rate)
            {
                return false;
            }
            *actual.entry(source).or_default() += u64::from(n);
        }
        for (&p, &f) in &self.sources {
            let Some((at, m)) = w.tank(dim, p) else {
                return false;
            };
            if at != p || (m.tank.amount > 0 && m.tank.fluid != Some(f)) {
                return false;
            }
            *actual.entry(p).or_default() += u64::from(m.tank.amount);
        }
        actual == self.totals
    }
}

pub(super) struct Window {
    projection: Projection,
    proof: Option<Proof>,
    fuel: Fuel,
    members: BTreeSet<Pos>,
    actual: BTreeMap<Pos, (u64, u64)>,
}

#[derive(Default)]
pub(super) struct Checks {
    windows: Schedule<Window>,
    revoked: Vec<Pos>,
    #[cfg(test)]
    results: (usize, usize),
}

impl Checks {
    pub(super) fn cancel(&mut self, p: Pos) {
        if let Some(window) = self.windows.take(p) {
            if window.proof.is_some() && (cfg!(test) || super::super::live::enabled()) {
                self.revoked.extend(window.projection.lines.keys().copied());
            }
            count(
                "factory.component_cancelled",
                window.projection.lines.len() as u64,
            );
        }
    }
    pub(super) fn arm(&mut self, now: u64, mut window: Window) {
        let r = &window.projection;
        let ticks = r.through - now;
        let stop = r.stop;
        let expected = r.lines.values().map(|d| d.given).sum();
        if ticks > 0 {
            let members = std::mem::take(&mut window.members);
            if self
                .windows
                .park(members, Some(now + ticks), window)
                .is_err()
            {
                count("factory.component_rejected", 1);
                return;
            }
        }
        count("factory.component_projected", 1);
        count("factory.component_ticks", ticks);
        count("factory.component_expected", expected);
        count(
            match stop {
                Stop::Power => "factory.component_power",
                Stop::Stock => "factory.component_stock",
                Stop::Contention => "factory.component_contention",
                Stop::Drained => "factory.component_drained",
                Stop::Blocked => "factory.component_blocked",
            },
            1,
        );
    }
}

impl Index {
    pub(in crate::glue::factory::shadow::chests) fn live_until(&self, c: Pos) -> Option<u64> {
        let w = self.checks.windows.get(c)?;
        w.proof.as_ref()?;
        w.projection
            .lines
            .contains_key(&c)
            .then_some(w.projection.through)
    }

    pub(in crate::glue::factory::shadow::chests) fn has_windows(&self) -> bool {
        self.checks.windows.next().is_some()
    }

    pub(in crate::glue::factory::shadow::chests) fn revoked(
        &mut self,
    ) -> impl Iterator<Item = Pos> + '_ {
        self.checks.revoked.drain(..)
    }

    #[cfg(test)]
    pub(in crate::glue::factory::shadow::chests) fn results(&self) -> (usize, usize) {
        self.checks.results
    }
    #[cfg(test)]
    pub(in crate::glue::factory::shadow::chests) fn has_proof(&self, c: Pos) -> bool {
        self.checks
            .windows
            .get(c)
            .is_some_and(|w| w.proof.is_some())
    }
    #[cfg(test)]
    pub(in crate::glue::factory::shadow::chests) fn deadline(&self, c: Pos) -> Option<u64> {
        self.checks.windows.get(c).map(|w| w.projection.through)
    }

    // Before Chains consumes receipts and removes drained lines. No world
    // queries while waiting, including for groups with a running engine.
    pub(in crate::glue::factory::shadow::chests) fn verify(
        &mut self,
        now: u64,
        s: &Store,
        events: &Events,
        w: &CreateWorld,
        dim: usize,
        sites: &HashMap<Pos, Chain>,
    ) {
        if self.checks.windows.next().is_none() {
            return;
        }
        for (&c, feed) in &events.feeds {
            if let Some(window) = self.checks.windows.get_mut(c) {
                if !sites
                    .get(&c)
                    .is_some_and(|l| l.route == feed.route && l.input == feed.key)
                    || !window.actual.contains_key(&c)
                {
                    self.checks.cancel(c);
                    continue;
                }
                window.actual.get_mut(&c).unwrap().0 += 1;
            }
        }
        for (&c, r) in &events.receipts {
            if let Some(window) = self.checks.windows.get_mut(c) {
                if r.outcome == Transfer::Delivered
                    && sites
                        .get(&c)
                        .is_some_and(|l| l.route.target == r.target && l.output == r.key)
                    && let Some(n) = window.actual.get_mut(&c)
                {
                    n.1 += 1;
                } else {
                    self.checks.cancel(c);
                }
            }
        }
        while let Some((t, window)) = self.checks.windows.due(now) {
            let fuel_ok = window.fuel.matches(w, dim);
            if !window.fuel.engines.is_empty() {
                count(
                    if fuel_ok {
                        "factory.fuel_verified"
                    } else {
                        "factory.fuel_changed"
                    },
                    1,
                );
            }
            let r = window.projection;
            // Changes to the supply path or generator set may have arrived
            // outside the belt's block callbacks. Revalidate only on wake.
            let paths_ok = r.lines.keys().all(|&c| {
                let Some(line) = sites.get(&c) else {
                    return false;
                };
                Snapshot::line(w, dim, s, c, line).is_some_and(|g| {
                    g.unknown.is_empty()
                        && self.lines.get(&c).is_some_and(|before| {
                            before.edges == g.edges && before.supplies == g.supplies
                        })
                })
            });
            if !paths_ok {
                self.pending.extend(r.lines.keys().copied());
            }
            let physical = if t == now
                && paths_ok
                && fuel_ok
                && let Some(proof) = window.proof
            {
                Some(proof.verify(w, dim, s, &r))
            } else {
                None
            };
            let ok = physical != Some(false)
                && t == now
                && r.lines.iter().all(|(&c, d)| {
                    let Some(line) = sites.get(&c) else {
                        return false;
                    };
                    let Some(run) = &line.run else { return false };
                    if run.batch.fed_by(now) != run.fed + u64::from(events.feeds.contains_key(&c))
                        || run.batch.delivered_by(now)
                            != run.delivered + u64::from(events.receipts.contains_key(&c))
                    {
                        return false;
                    }
                    // Include converted products queued for the next turn.
                    let actual = s.export(c).map(|inv| {
                        inv.to_save()
                            .items
                            .iter()
                            .map(|i| u64::from(i.count))
                            .sum::<u64>()
                    });
                    window.actual[&c] == (d.taken, d.given) && actual == Some(d.in_flight)
                });
            if physical.is_some() {
                count(
                    if ok {
                        "factory.physical_verified"
                    } else {
                        "factory.physical_mismatch"
                    },
                    r.lines.len() as u64,
                );
            }
            count(
                if !ok {
                    "factory.component_mismatch"
                } else if !fuel_ok || !paths_ok {
                    "factory.component_cancelled"
                } else {
                    "factory.component_verified"
                },
                r.lines.len() as u64,
            );
            #[cfg(test)]
            if ok && fuel_ok && paths_ok {
                self.checks.results.0 += 1;
            } else {
                self.checks.results.1 += 1;
            }
            // An empty input does not imply the line has drained. Recompile
            // after receipts, including fuel actually delivered since the snapshot.
            // A zero safe horizon never registers another alarm.
            if ok && fuel_ok && paths_ok && matches!(r.stop, Stop::Stock | Stop::Power) {
                self.pending.extend(r.lines.keys().copied());
            }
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
    ) -> Option<Window> {
        let mut lines = Vec::new();
        let mut nodes = BTreeSet::new();
        let mut supplies = BTreeMap::new();
        for &c in group {
            let chain = sites.get(&c)?;
            let r = chain.run.as_ref()?;
            let current = Snapshot::line(w, dim, s, c, chain)?;
            if self.stale_stock.contains(&c)
                || chain.blocked
                || !current.unknown.is_empty()
                || current.edges != self.lines.get(&c)?.edges
                || current.supplies != self.lines.get(&c)?.supplies
                || r.fed.checked_sub(r.delivered)? != chain.queue.len() as u64
            {
                return None;
            }
            nodes.extend(current.nodes());
            supplies.extend(current.supplies);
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
        if !nodes.iter().any(|n| matches!(n, Node::Generator(_))) {
            return None;
        }
        let mut fuel = Fuel::capture(w, dim, &nodes, &supplies)?;
        let mut projection = component::project(now, &lines, None)?;
        let (safe, limited) = runtime::horizon(
            fuel.engines.values().map(|(_, _, t)| *t),
            projection.through - now,
        )?;
        if limited {
            projection =
                component::project(now, &lines, Some(now.checked_add(safe)?.checked_add(1)?))?;
        }
        fuel.advance(projection.through - now)?;
        let members = nodes.into_iter().map(Node::pos).collect();
        let actual = group.iter().map(|&c| (c, (0, 0))).collect();
        let proof = if projection.through > now {
            let candidate = Proof::capture(w, dim, s, sites, &lines, now);
            count(
                if candidate.is_some() {
                    "factory.physical_candidates"
                } else {
                    "factory.physical_rejected"
                },
                lines.len() as u64,
            );
            candidate
        } else {
            None
        };
        Some(Window {
            proof,
            projection,
            fuel,
            members,
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fuel_is_local_to_a_source_even_for_the_same_fluid() {
        let mut f = Fuel::default();
        for (engine, source) in [(0, 4), (1, 4), (2, 5)] {
            f.engines.insert(
                [engine; 3],
                (
                    [source; 3],
                    Fluid::Lava,
                    Tank {
                        amount: 10,
                        debt: 0.,
                        rate: 0.25,
                    },
                ),
            );
            f.add([source; 3], 10);
        }
        f.add([4; 3], 100);
        f.add([5; 3], 100);
        f.advance(8).unwrap();
        assert_eq!(f.totals[&[4; 3]], 116);
        assert_eq!(f.totals[&[5; 3]], 108);
    }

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
