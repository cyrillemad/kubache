//! Observed physical dependencies of always-active machines. Keep actual
//! entities and moving actors in the game simulation, with no synthetic
//! animal yields, drop duplication, or recursive expansion from tickets.
use create_engine::{
    actors::Actor,
    world::{CreateWorld, Dimension},
};
use std::collections::BTreeSet;

type Columns = BTreeSet<[i32; 2]>;

fn around(set: &mut Columns, [x, _, z]: [i32; 3], reach: i32) {
    for px in [x.saturating_sub(reach), x.saturating_add(reach)] {
        for pz in [z.saturating_sub(reach), z.saturating_add(reach)] {
            if (-30_000_000..30_000_000).contains(&px) && (-30_000_000..30_000_000).contains(&pz) {
                set.insert([px >> 4, pz >> 4]);
            }
        }
    }
}

fn actor(set: &mut Columns, a: &Actor) {
    if a.disabled {
        return;
    }
    if let Some(at) = a.position
        && at.iter().all(|v| v.is_finite())
    {
        around(set, at.map(|v| v.floor() as i32), 1);
    }
    if let Some((_, p)) = a.waiting {
        around(set, p, 0);
    }
}

pub(crate) fn moving(d: &Dimension) -> Columns {
    let mut set = Columns::new();
    let carried = d
        .windmills
        .values()
        .map(|m| &m.extras)
        .chain(d.pistons.values().map(|m| &m.carried))
        .chain(d.gantries.iter().map(|m| &m.carried));
    for part in carried {
        for a in &part.actors {
            actor(&mut set, a);
        }
    }
    set
}

// The opposite end can be a vanilla fluid block or an open mouth.
fn pipe_edges(d: &Dimension, set: &mut Columns) {
    for (&[x, _, z], pipe) in &d.fluid_transport.pipes {
        if !matches!(x & 15, 0 | 15) && !matches!(z & 15, 0 | 15) {
            continue;
        }
        for (dir, _) in &pipe.interfaces {
            let [dx, _, dz] = dir.offset();
            let p = [x.saturating_add(dx), 0, z.saturating_add(dz)];
            if [x >> 4, z >> 4] != [p[0] >> 4, p[2] >> 4] {
                around(set, p, 0);
            }
        }
    }
}

pub(super) fn dependencies(w: &CreateWorld, dim: usize, d: &Dimension) -> Columns {
    let mut set = moving(d);
    pipe_edges(d, &mut set);
    // A stationary deployer reaches its target two blocks away. Vanilla
    // chests and livestock there have no Create block entity of their own.
    for (&pos, n) in d
        .deployers
        .keys()
        .map(|p| (p, 2))
        .chain(d.funnels.keys().map(|p| (p, -1)))
    {
        if let Some(facing) = w
            .state_at(dim, pos)
            .and_then(|id| w.table.get(id))
            .and_then(|(_, s)| s.facing)
        {
            let v = facing.offset();
            around(
                &mut set,
                std::array::from_fn(|i| pos[i].saturating_add(n * v[i])),
                1,
            );
        }
    }
    for p in d
        .crushers
        .keys()
        .chain(d.chutes.keys())
        .chain(d.saws.keys())
    {
        around(&mut set, *p, 1);
    }
    for p in &d.running_fans {
        if let Some(fan) = d.fans.get(p) {
            for &(pos, _) in &fan.handlers {
                around(&mut set, pos, 0);
            }
        }
    }
    set
}

pub(super) fn retain_loaded(base: &mut Columns, edges: Columns, loaded: impl Fn([i32; 2]) -> bool) {
    for p in edges {
        if !base.contains(&p) && loaded(p) {
            base.insert(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::{actors::Kind, chunkload::Keeper, kinetics::Dir};

    #[test]
    fn pipes_only_retain_connected_faces_across_loaded_borders() {
        use create_engine::fluids::transport::FluidTransportBehaviour;
        let mut d = Dimension::default();
        for (x, face) in [(15, Dir::East), (-16, Dir::West), (31, Dir::West)] {
            d.fluid_transport
                .pipes
                .insert([x, 60, 0], FluidTransportBehaviour::new(face.bit()));
        }
        let mut edges = Columns::new();
        pipe_edges(&d, &mut edges);
        assert_eq!(edges, Columns::from([[-2, 0], [1, 0]]));
        let mut wanted = Columns::new();
        retain_loaded(&mut wanted, edges, |p| p[0] > 0);
        assert_eq!(wanted, Columns::from([[1, 0]]));
    }

    #[test]
    fn moving_harvester_keeps_only_loaded_targets_then_releases() {
        let mut d = Dimension::default();
        let mut a = Actor::new([2, 0, 0], Kind::Harvester, Dir::East, 0);
        a.position = Some([-0.5, 65., 15.4]);
        let base = [-1, 0];
        let field = [0, 0];
        d.pistons
            .entry([-2, 64, 5])
            .or_default()
            .carried
            .actors
            .push(a);
        let mut wanted = Columns::from([base]);
        retain_loaded(&mut wanted, moving(&d), |p| p == field);
        assert_eq!(wanted, Columns::from([base, field]));
        let mut keeper = Keeper::default();
        assert_eq!(keeper.sweep(&wanted, |_| true, 100).hold.len(), 2);
        d.pistons.clear();
        let mut rest = Columns::from([base]);
        retain_loaded(&mut rest, moving(&d), |_| true);
        assert!(keeper.sweep(&rest, |_| true, 100).release.is_empty());
        assert_eq!(keeper.sweep(&rest, |_| true, 100).release, vec![field]);
    }

    #[test]
    fn disabled_and_invalid_actors_never_create_tickets() {
        let mut a = Actor::new([0; 3], Kind::Deployer, Dir::East, 0);
        let mut set = Columns::new();
        a.position = Some([f64::NAN, 0., 0.]);
        actor(&mut set, &a);
        a.position = Some([15., 0., 15.]);
        a.disabled = true;
        actor(&mut set, &a);
        assert!(set.is_empty());
    }
}
