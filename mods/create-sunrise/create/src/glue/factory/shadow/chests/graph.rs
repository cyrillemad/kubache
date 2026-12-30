//! Observed physical dependencies, not an executable recipe. Never move
//! inventory from these snapshots. Rebuild on local edits, discard on cancel.
mod changes;
mod dot;
pub(super) mod execute;
mod pipes;
use super::{Chain, CreateWorld, Dir, Pos, Store, offline::drive};
use crate::glue::probe::count;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Inventory(Pos),
    Inlet(Pos),
    Belt(Pos),
    Press(Pos),
    Outlet(Pos),
    Generator(Pos),
    Tank(Pos),
    Pump(Pos),
    Pipe(Pos),
    Air(Pos),
    Collector(Pos),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Link {
    Item(String),
    Power,
    Fluid(String),
}

#[derive(Default)]
struct Snapshot {
    edges: BTreeSet<(Node, Node, Link)>,
    unknown: BTreeSet<Node>,
    supplies: BTreeMap<Pos, Pos>,
    watch: BTreeSet<Pos>,
}

impl Snapshot {
    fn path(&mut self, nodes: &[Node], key: &str) {
        for pair in nodes.windows(2) {
            self.edges
                .insert((pair[0], pair[1], Link::Item(key.to_owned())));
        }
    }

    fn fuel(&mut self, w: &CreateWorld, dim: usize, engine: Pos) -> Option<Vec<Pos>> {
        let d = w.dims.get(dim)?;
        let (fluid, _) = d.diesel.engines.get(&engine)?.tank?;
        let (tank, paths) =
            pipes::feeds(&d.fluid_transport, engine, fluid, &mut self.watch, |p| {
                Some(w.tank(dim, p)?.0)
            })?;
        let (controller, m) = w.tank(dim, tank)?;
        if controller != tank {
            return None;
        }
        self.watch
            .extend(create_engine::tank::blocks(tank, m.width, m.height));
        if m.tank.fluid != Some(fluid)
            || m.tank.amount == 0
            || m.tank.amount > m.capacity()
            || d.boilers.contains_key(&tank)
        {
            return None;
        }
        self.supplies.insert(engine, tank);
        let mut pumps = BTreeSet::new();
        for source in paths {
            pumps.extend(source.pumps);
            let mut last = Node::Tank(tank);
            for p in source.path {
                let next = if d.fluid_transport.pumps.contains_key(&p) {
                    Node::Pump(p)
                } else {
                    Node::Pipe(p)
                };
                self.edges.insert((last, next, Link::Fluid(fluid.key())));
                last = next;
            }
            self.edges
                .insert((last, Node::Generator(engine), Link::Fluid(fluid.key())));
        }
        Some(pumps.into_iter().collect())
    }

    fn power(&mut self, w: &CreateWorld, dim: usize, parts: [(Pos, Node); 2]) {
        let mut todo = VecDeque::from(parts);
        let mut seen = BTreeSet::new();
        let mut engines = BTreeSet::new();
        while let Some((p, node)) = todo.pop_front() {
            if !seen.insert(node) {
                continue;
            }
            let Some(roots) = drive::traced_sources(w, dim, [p, p], |pos| {
                self.watch.insert(pos);
            }) else {
                self.unknown.insert(node);
                continue;
            };
            for root in roots {
                let generator = Node::Generator(root);
                self.edges.insert((generator, node, Link::Power));
                if !engines.insert(root) {
                    continue;
                }
                match drive::trace(w, dim, root, 0) {
                    Some(drive::Drive::Water | drive::Drive::Wind | drive::Drive::Motor) => {}
                    Some(drive::Drive::Diesel(_)) => {
                        if let Some(pumps) = self.fuel(w, dim, root) {
                            todo.extend(pumps.into_iter().map(|pos| (pos, Node::Pump(pos))));
                        } else {
                            self.unknown.insert(generator);
                        }
                    }
                    None => {
                        self.unknown.insert(generator);
                    }
                }
            }
        }
    }

    fn line(w: &CreateWorld, dim: usize, s: &Store, c: Pos, chain: &Chain) -> Option<Self> {
        use Node::*;
        let d = w.dims.get(dim)?;
        let belt = d.belts.get(&c)?;
        let mask = s.lines.observed_points(chain.line)?.0.machines;
        if mask.count_ones() != 1 {
            return None;
        }
        let mut press = *belt.chain.get(mask.trailing_zeros() as usize)?;
        press[1] += 2;
        d.presses.get(&press)?;
        let speed = s.lines.speed(chain.line);
        if !speed.is_finite() || speed == 0. {
            return None;
        }
        let (mut inlet, mut outlet) = (c, *belt.chain.last()?);
        if speed < 0. {
            std::mem::swap(&mut inlet, &mut outlet);
        }
        inlet[1] += 1;
        outlet[1] += 1;
        let mut g = Self::default();
        let from = Inventory(chain.route.source);
        let to = Inventory(chain.route.target);
        g.path(&[from, Inlet(inlet), Belt(c), Press(press)], &chain.input);
        g.path(&[Press(press), Outlet(outlet), to], &chain.output);
        if chain.run.is_none() || from == to {
            g.unknown.extend([from, to]);
        }
        g.power(w, dim, [(c, Belt(c)), (press, Press(press))]);
        Some(g)
    }

    fn nodes(&self) -> BTreeSet<Node> {
        self.edges.iter().flat_map(|(a, b, _)| [*a, *b]).collect()
    }
}

#[derive(Default)]
pub(super) struct Index {
    checks: execute::Checks,
    pending: BTreeSet<Pos>,
    regroup: BTreeSet<Pos>,
    watches: BTreeMap<Pos, BTreeSet<Pos>>,
    stale_stock: BTreeSet<Pos>,
    lines: BTreeMap<Pos, Snapshot>,
    users: BTreeMap<Node, BTreeSet<Pos>>,
}

impl Index {
    pub(super) fn admit(&mut self, c: Pos) {
        if super::live::observing() {
            self.pending.insert(c);
        }
    }
    pub(super) fn remove(&mut self, c: Pos) {
        self.stale_stock.remove(&c);
        self.pending.remove(&c);
        self.unlink(c, true);
    }

    fn unlink(&mut self, c: Pos, retiring: bool) {
        self.checks.cancel(c);
        if let Some(line) = self.lines.remove(&c) {
            for &pos in &line.watch {
                if let Some(set) = self.watches.get_mut(&pos) {
                    set.remove(&c);
                    if set.is_empty() {
                        self.watches.remove(&pos);
                    }
                }
            }
            for n in line.nodes() {
                if let Some(set) = self.users.get_mut(&n) {
                    set.remove(&c);
                    // A survivor's own counters omit this consumer's transfers.
                    // Replacing a snapshot preserves its immutable chest route.
                    if retiring && matches!(n, Node::Inventory(_)) {
                        self.stale_stock.extend(set.iter().copied());
                    }
                    // One survivor per old join reaches every fragment after a split.
                    if let Some(&next) = set.first() {
                        self.regroup.insert(next);
                    } else {
                        self.users.remove(&n);
                    }
                }
            }
        }
    }
    fn insert(&mut self, c: Pos, mut g: Snapshot) {
        self.unlink(c, false);
        for n in g.nodes() {
            g.watch.insert(n.pos());
            self.users.entry(n).or_default().insert(c);
        }
        for &pos in &g.watch {
            self.watches.entry(pos).or_default().insert(c);
        }
        self.lines.insert(c, g);
    }
    fn component(&self, start: Node) -> BTreeSet<Pos> {
        let mut lines = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo = VecDeque::from([start]);
        while let Some(n) = todo.pop_front() {
            if !seen.insert(n) {
                continue;
            }
            for &c in self.users.get(&n).into_iter().flatten() {
                if lines.insert(c) {
                    todo.extend(self.lines[&c].nodes());
                }
            }
        }
        lines
    }
    #[cfg(test)]
    pub(super) fn contains_route(&self, c: Pos, source: Pos, target: Pos) -> bool {
        self.component(Node::Inventory(source)).contains(&c)
            && self.component(Node::Inventory(target)).contains(&c)
    }
    #[cfg(test)]
    pub(super) fn request(&mut self, c: Pos) {
        self.pending.insert(c);
    }

    pub(super) fn update(
        &mut self,
        w: &CreateWorld,
        dim: usize,
        s: &Store,
        sites: &std::collections::HashMap<Pos, Chain>,
        now: u64,
        samples: &execute::Samples,
    ) {
        if self.pending.is_empty() && self.regroup.is_empty() {
            return;
        }
        let _timing = crate::glue::probe::timer("factory.graph_update");
        let mut pending = std::mem::take(&mut self.pending);
        for &c in &pending {
            let Some(g) = sites
                .get(&c)
                .and_then(|line| Snapshot::line(w, dim, s, c, line))
            else {
                self.remove(c);
                count("factory.graph_unresolved", 1);
                continue;
            };
            count("factory.graph_lines", 1);
            count("factory.graph_edges", g.edges.len() as u64);
            count("factory.graph_unknown", g.unknown.len() as u64);
            count(
                "factory.graph_fuel_paths",
                g.nodes()
                    .iter()
                    .filter(|n| matches!(n, Node::Tank(_)))
                    .count() as u64,
            );
            self.insert(c, g);
        }
        pending.append(&mut self.regroup);
        let mut visited = BTreeSet::new();
        for c in pending {
            if !visited.contains(&c) {
                let group = self.component(Node::Belt(c));
                if group.len() > 1 {
                    count("factory.graph_joined", 1);
                }
                if !group.is_empty() && dot::enabled() {
                    dot::print(dim, group.iter().map(|c| &self.lines[c]));
                }
                if !group.is_empty() {
                    for &p in &group {
                        self.checks.cancel(p);
                    }
                    match self.forecast(w, dim, s, sites, &group, now, samples) {
                        Some(r) => self.checks.arm(now, r),
                        None => count("factory.component_rejected", 1),
                    }
                }
                visited.extend(group);
            }
        }
    }
}

// Live entities are the owners. Keep only a witness until collection,
// despawn, dimension change or reset. Never synthesize a receipt.
pub(crate) struct Launch {
    dim: usize,
    origin: Pos,
    key: String,
    count: u32,
}

thread_local! {
    static DROPS:std::cell::RefCell<std::collections::HashMap<u32,Launch>>=Default::default();
}

pub(crate) fn launch(
    lv: &super::ServerLevel<'_>,
    at: [f64; 3],
    stack: &crate::platform::ItemStack,
) -> Option<Launch> {
    if !super::enabled() || !crate::glue::probe::on() {
        return None;
    }
    Some(Launch {
        dim: lv.dim,
        origin: at.map(|x| x.floor() as i32),
        key: super::items::key_of(&*lv.host, stack),
        count: stack.count() as u32,
    })
}
pub(crate) fn spawned(id: u32, witness: Option<Launch>) {
    if let Some(w) = witness {
        DROPS.with_borrow_mut(|m| m.insert(id, w));
    }
}
pub(crate) fn left(id: u32) {
    if crate::glue::probe::on() {
        DROPS.with_borrow_mut(|m| m.remove(&id));
    }
}
pub(super) fn reset() {
    DROPS.with_borrow_mut(|m| m.clear());
}

fn receipt(
    w: &mut Launch,
    dim: usize,
    key: &str,
    before: u32,
    after: u32,
    collector: Pos,
    target: Pos,
) -> Option<Snapshot> {
    if w.dim != dim || w.key != key || w.count != before || after >= before {
        return None;
    }
    w.count = after;
    let mut g = Snapshot::default();
    g.path(
        &[
            Node::Air(w.origin),
            Node::Collector(collector),
            Node::Inventory(target),
        ],
        key,
    );
    Some(g)
}

pub(crate) fn received(
    lv: &super::ServerLevel<'_>,
    id: u32,
    stack: &crate::platform::ItemStack,
    after: u32,
    collector: Pos,
    target: Pos,
) {
    if !super::live::observing() {
        return;
    }
    if after < stack.count() as u32 {
        super::CHAINS.with_borrow_mut(|levels| {
            if let Some(chains) = levels.get_mut(&lv.dim) {
                chains.graph.external_transfer(target);
            }
        });
    }
    let route = DROPS.with_borrow_mut(|m| {
        let w = m.get_mut(&id)?;
        let key = super::items::key_of(&*lv.host, stack);
        let route = receipt(
            w,
            lv.dim,
            &key,
            stack.count() as u32,
            after,
            collector,
            target,
        );
        if after == 0 || route.is_none() {
            m.remove(&id);
        }
        route
    });
    let Some(route) = route else {
        return;
    };
    if dot::enabled() {
        dot::print(lv.dim, [&route]);
    }
    count("factory.graph_drop_receipts", 1);
    count(
        "factory.graph_drop_items",
        stack.count() as u64 - u64::from(after),
    );
    super::CHAINS.with_borrow(|levels| {
        if let Some(chains) = levels.get(&lv.dim) {
            let connected = route
                .nodes()
                .into_iter()
                .flat_map(|n| chains.graph.component(n))
                .collect::<BTreeSet<_>>();
            count("factory.graph_drop_lines", connected.len() as u64);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_observed_decrements_can_link_drops() {
        let mut w = Launch {
            dim: 0,
            origin: [0; 3],
            key: "iron".into(),
            count: 4,
        };
        let mut take =
            |dim, key, before, after| receipt(&mut w, dim, key, before, after, [1; 3], [2; 3]);
        assert!(take(1, "iron", 4, 2).is_none());
        assert!(take(0, "gold", 4, 2).is_none());
        assert!(take(0, "iron", 5, 0).is_none());
        assert_eq!(take(0, "iron", 4, 2).unwrap().edges.len(), 2);
        assert!(take(0, "iron", 4, 2).is_none());
        assert!(
            take(0, "iron", 2, 0)
                .unwrap()
                .nodes()
                .contains(&Node::Inventory([2; 3]))
        );
    }
    #[test]
    fn shared_storage_and_power_join_lines_only_until_removal() {
        let mut index = Index::default();
        let [a, b, c, d] = [1, 2, 3, 4].map(|x| [x, 0, 0]);
        for (p, q) in [(a, b), (b, c), (c, d)] {
            let mut s = Snapshot::default();
            s.path(
                &[Node::Inventory(p), Node::Belt(p), Node::Inventory(q)],
                "iron",
            );
            index.insert(p, s);
        }
        assert_eq!(
            index.component(Node::Inventory(a)),
            BTreeSet::from([a, b, c])
        );
        index.remove(b);
        assert_eq!(index.component(Node::Inventory(a)), BTreeSet::from([a]));
        for p in [a, c] {
            let mut s = Snapshot::default();
            s.edges
                .insert((Node::Generator(d), Node::Belt(p), Link::Power));
            index.insert(p, s);
        }
        assert_eq!(index.component(Node::Belt(a)), BTreeSet::from([a, c]));
        assert!(index.component(Node::Inventory(a)).is_empty());
        index.remove(a);
        index.remove(c);
        assert!(index.users.is_empty());
    }
}
