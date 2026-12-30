//! Build physical components before assigning them roles in the replay.
//! An unknown connection can only disable independent projection.
use super::*;
use factory::math::partition::components;
use std::collections::BTreeSet;
#[cfg(test)]
mod tests;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Domain {
    pub pipes: BTreeSet<Pos>,
    pub tanks: BTreeSet<Pos>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Resource {
    Pipe(Pos),
    Tank(Pos),
}

/// Group all pipe runs, including disconnected runs and idle pumps. Pressure
/// propagation can visit a neighbour from one side, so a stopped pump or a
/// closed valve does not prove independence. Conservatively include adjacent
/// tank faces, even on a side not currently accepting flow.
pub(super) fn discover(l: &Level, tr: &Transport) -> Option<Vec<Domain>> {
    use create_engine::fluids::runtime::sides;
    let mut nodes = Vec::new();
    for (&p, &cell) in &l.cells {
        if matches!(cell, Cell::Tank) {
            let root = l.aliases.get(&p).copied().unwrap_or(p);
            if !l.stock.contains_key(&root)
                || !matches!(l.cells.get(&root), Some(Cell::Tank))
                || l.aliases.get(&root).is_some_and(|&other| other != root)
            {
                return None;
            }
            nodes.push(vec![Resource::Tank(root)]);
        } else if tr.pipes.contains_key(&p) {
            if sides(cell) == 0 {
                return None;
            }
            let mut resources = vec![Resource::Pipe(p)];
            for side in Dir::ALL {
                let q = step(p, side);
                match l.cells.get(&q) {
                    Some(Cell::Tank) => {
                        resources.push(Resource::Tank(l.aliases.get(&q).copied().unwrap_or(q)))
                    }
                    Some(_) if tr.pipes.contains_key(&q) => {
                        if sides(cell) & side.bit() != 0 {
                            resources.push(Resource::Pipe(q));
                        }
                    }
                    None | Some(Cell::Solid) => {}
                    _ => return None,
                }
            }
            nodes.push(resources);
        }
    }
    if !tr.pipes.keys().all(|p| l.cells.contains_key(p))
        || !l
            .stock
            .keys()
            .all(|p| matches!(l.cells.get(p), Some(Cell::Tank)))
    {
        return None;
    }
    Some(
        components(nodes.iter().map(|n| n.iter().copied()))
            .into_iter()
            .map(|group| {
                let mut d = Domain::default();
                for i in group {
                    match nodes[i][0] {
                        Resource::Pipe(p) => {
                            d.pipes.insert(p);
                        }
                        Resource::Tank(p) => {
                            d.tanks.insert(p);
                        }
                    }
                }
                d
            })
            .collect(),
    )
}

/// Only the two confirmed roles have replay semantics in this example.
/// Mixed or incomplete groups still run through the regular simulator.
pub(super) fn fuel_pipes(l: &Level, tr: &Transport) -> Option<BTreeSet<Pos>> {
    let g = l.graph;
    let mut groups = discover(l, tr)?;
    let fuel = BTreeSet::from([up(g.pump), g.motor, g.fire]);
    let lava = BTreeSet::from([g.mix, g.vat, g.press]);
    if fuel.len() != 3
        || lava.len() != 3
        || !fuel.is_disjoint(&lava)
        || !groups.iter().any(|d| d.tanks == lava)
    {
        return None;
    }
    let i = groups
        .iter()
        .position(|d| d.tanks == fuel && d.pipes.contains(&g.pump))?;
    Some(groups.swap_remove(i).pipes)
}

pub(super) fn report(l: &Level, tr: &Transport) {
    let Some(groups) = discover(l, tr) else {
        println!("domains=unknown");
        return;
    };
    println!(
        "domains={} separate_fuel={}",
        groups.len(),
        fuel_pipes(l, tr).is_some()
    );
    for (i, d) in groups.iter().enumerate() {
        let pumps = d.pipes.iter().filter(|p| tr.pumps.contains_key(*p)).count();
        let types = d
            .tanks
            .iter()
            .map(|p| l.stock[p].0.key())
            .collect::<BTreeSet<_>>();
        println!(
            "domain={i} pipes={} pumps={pumps} tanks={} fluids={types:?}",
            d.pipes.len(),
            d.tanks.len()
        );
    }
}
