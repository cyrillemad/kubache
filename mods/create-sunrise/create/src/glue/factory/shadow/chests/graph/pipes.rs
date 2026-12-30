//! Reverse walk through completed half-flows. Never infer pressure from adjacency.
use super::{Dir, Pos};
use create_engine::{
    fluids::{
        runtime::{Face, Transport},
        transport::{Source, UpdatePhase},
    },
    tank::Fluid,
};
use std::collections::BTreeSet;

#[derive(Debug, PartialEq)]
pub(super) struct Supply {
    pub tank: Pos,
    pub path: Vec<Pos>,
    pub pumps: Vec<Pos>,
}

fn handler(source: &Option<Source>) -> bool {
    matches!(source,Some(Source::Handler(h)) if h.cached())
}

// Several independent feeds are one supply only if every path resolves
// to the same physical controller. Never select a winner by face order.
pub(super) fn feeds(
    t: &Transport,
    engine: Pos,
    fluid: Fluid,
    watch: &mut BTreeSet<Pos>,
    mut controller: impl FnMut(Pos) -> Option<Pos>,
) -> Option<(Pos, Vec<Supply>)> {
    let mut owner = None;
    let mut paths = Vec::new();
    let mut valid = true;
    watch.insert(engine);
    for side in Dir::ALL {
        let end = Face { pos: engine, side }.opposite();
        watch.insert(end.pos);
        if t.connection(end).is_none() {
            continue;
        }
        // Watch every frontier, including a second incomplete feed.
        let Some(path) = walk(t, engine, fluid, watch, end) else {
            valid = false;
            continue;
        };
        let Some(root) = controller(path.tank) else {
            valid = false;
            continue;
        };
        valid &= *owner.get_or_insert(root) == root;
        paths.push(path);
    }
    valid.then_some((owner?, paths))
}

fn walk(
    t: &Transport,
    engine: Pos,
    fluid: Fluid,
    watch: &mut BTreeSet<Pos>,
    mut out: Face,
) -> Option<Supply> {
    if !handler(&t.connection(out)?.source) {
        return None;
    }
    let mut path = vec![];
    let mut pumps = vec![];
    let mut seen = BTreeSet::new();
    loop {
        // Keep the frontier even when the flow is still incomplete.
        watch.insert(out.pos);
        if !seen.insert(out.pos) {
            return None;
        }
        let pipe = t.pipes.get(&out.pos)?;
        if pipe.phase != UpdatePhase::Idle || pipe.interfaces.len() != 2 {
            return None;
        }
        let output = t.connection(out)?;
        let flow = output.flow?;
        if flow.inbound || !flow.complete || flow.fluid != fluid {
            return None;
        }
        if !path.is_empty() && !matches!(output.source, Some(Source::OtherPipe)) {
            return None;
        }
        path.push(out.pos);
        if let Some(pump) = t.pumps.get(&out.pos) {
            if pump.pending != 0 || !pump.speed.is_finite() || pump.speed == 0. {
                return None;
            }
            pumps.push(out.pos);
        }
        let (side, input) = pipe.interfaces.iter().find(|(side, _)| *side != out.side)?;
        let flow = input.flow?;
        if !flow.inbound || !flow.complete || flow.fluid != fluid {
            return None;
        }
        out = Face {
            pos: out.pos,
            side: *side,
        }
        .opposite();
        watch.insert(out.pos);
        if handler(&input.source) {
            if pumps.is_empty() || seen.contains(&out.pos) || out.pos == engine {
                return None;
            }
            path.reverse();
            return Some(Supply {
                tank: out.pos,
                path,
                pumps,
            });
        }
        if !matches!(input.source, Some(Source::OtherPipe)) {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::fluids::{
        runtime::Pump,
        transport::{Flow, FluidTransportBehaviour},
    };
    fn supply(t: &Transport, engine: Pos, fluid: Fluid) -> Option<Supply> {
        feeds(t, engine, fluid, &mut BTreeSet::new(), Some)?.1.pop()
    }

    fn line() -> Transport {
        let mut t = Transport::default();
        for x in 1..=3 {
            let mut pipe = FluidTransportBehaviour::new(Dir::East.bit() | Dir::West.bit());
            pipe.phase = UpdatePhase::Idle;
            for (side, c) in &mut pipe.interfaces {
                let inbound = *side == Dir::West;
                c.flow = Some(Flow {
                    fluid: Fluid::Water,
                    inbound,
                    progress: 1.,
                    complete: true,
                });
                c.source = Some(if (x == 1 && inbound) || (x == 3 && !inbound) {
                    let s = Source::handler();
                    if let Source::Handler(h) = &s {
                        h.manage();
                    }
                    s
                } else {
                    Source::OtherPipe
                });
            }
            t.pipes.insert([x, 0, 0], pipe);
        }
        t.pumps.insert(
            [2, 0, 0],
            Pump {
                speed: 32.,
                pending: 0,
            },
        );
        t
    }
    #[test]
    fn idle_pump_is_watched_even_when_the_path_cannot_be_confirmed() {
        let mut t = line();
        let pump = [2, 0, 0];
        t.pumps.get_mut(&pump).unwrap().speed = 0.;
        let mut watch = BTreeSet::new();
        assert!(feeds(&t, [4, 0, 0], Fluid::Water, &mut watch, Some).is_none());
        assert!(watch.contains(&pump));
        assert!(!watch.contains(&[0; 3]));
    }

    #[test]
    fn multiple_ports_require_one_controller_and_all_paths_ready() {
        let mut t = line();
        for ([x, y, z], mut pipe) in line().pipes {
            for (side, _) in &mut pipe.interfaces {
                *side = side.opposite();
            }
            t.pipes.insert([8 - x, y, z], pipe);
        }
        t.pumps.insert(
            [6, 0, 0],
            Pump {
                speed: -32.,
                pending: 0,
            },
        );
        let trace = |t: &Transport, owner: fn(Pos) -> Option<Pos>| {
            feeds(t, [4, 0, 0], Fluid::Water, &mut BTreeSet::new(), owner)
        };
        assert!(trace(&t, Some).is_none());
        assert_eq!(trace(&t, |_| Some([0; 3])).unwrap().1.len(), 2);
        t.pumps.get_mut(&[6, 0, 0]).unwrap().pending = 1;
        assert!(trace(&t, |_| Some([0; 3])).is_none());
    }

    #[test]
    fn trace_only_matching_stable_paths() {
        let mut t = line();
        let trace = |t: &Transport| supply(t, [4, 0, 0], Fluid::Water);
        assert_eq!(
            trace(&t).unwrap(),
            Supply {
                tank: [0; 3],
                path: vec![[1, 0, 0], [2, 0, 0], [3, 0, 0]],
                pumps: vec![[2, 0, 0]]
            }
        );
        assert!(supply(&t, [4, 0, 0], Fluid::Lava).is_none());
        assert!(supply(&t, [0; 3], Fluid::Water).is_none());
        t.pumps.get_mut(&[2, 0, 0]).unwrap().pending = 1;
        assert!(trace(&t).is_none());
        let mut t = line();
        t.pipes
            .get_mut(&[1, 0, 0])
            .unwrap()
            .interfaces
            .push((Dir::North, Default::default()));
        assert!(trace(&t).is_none());
        let mut t = line();
        t.connection_mut(Face {
            pos: [2, 0, 0],
            side: Dir::West,
        })
        .unwrap()
        .flow
        .as_mut()
        .unwrap()
        .complete = false;
        assert!(trace(&t).is_none());
    }
}
