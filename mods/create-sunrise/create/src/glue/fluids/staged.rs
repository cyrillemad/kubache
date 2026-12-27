//! What the fluids' renderers read of a Ponder scene's block entity: the same data a server
//! would send of one, worked out from the scene's own pipes and tanks at each frame.

use super::drawn::DRAIN_ITEM;
use super::flows::{FLOW, FLOW_FLUIDS};
use super::rims::RIMS;
use super::{HOSE, SPOUT_START, TANK, TANK_FLUIDS, plumbing};
use crate::glue::processing::basin::{FLUIDS_KEY, FLUIDS_KEYS_KEY};
use crate::platform::{Compound, Tag};
use create_engine::fluids::Rim;
use create_engine::ponder::geom::Pos;
use create_engine::ponder::machines::Machine;
use create_engine::ponder::plumbing::BASIN_CAPACITY;
use create_engine::ponder::world::{Entity, World};
use create_engine::schematic::Nbt;
use create_engine::tank::{Codes, Fluid};
use create_engine::{drain, spout};

fn lerp(v: [f32; 2], pt: f32) -> f32 {
    v[0] + (v[1] - v[0]) * pt
}

fn string(s: &str) -> Tag {
    Tag::String(s.into())
}

/// Ints under `key` and the keys of the fluids they number.
fn put(out: &mut Compound, [key, keys]: [&str; 2], ints: Vec<i32>, codes: &Codes) {
    out.insert(key.into(), Tag::IntArray(ints));
    let named = codes.keys.iter().map(|k| string(k)).collect();
    out.insert(keys.into(), Tag::List(named));
}

/// Adds what the block entity `e` at `pos` shows of its fluids, `pt` into the scene's `tick`.
pub(crate) fn data(world: &World, pos: Pos, e: &Entity, tick: i64, pt: f32, out: &mut Compound) {
    let mut codes = Codes::default();
    if let Some((rims, casing)) = world.rims(pos) {
        let ordinal = |r: Rim| Rim::ALL.iter().position(|x| *x == r).unwrap_or(0) as i32;
        let mut v: Vec<i32> = rims.into_iter().map(ordinal).collect();
        v.push(i32::from(casing));
        out.insert(RIMS.into(), Tag::IntArray(v));
        let mut v = Vec::new();
        for s in world.streams(pos) {
            // One that grows by a whole a tick and is, `pt` into this one, where it should be.
            let from = pt - lerp(s.progress, pt);
            v.extend([
                s.side.index(),
                codes.code(Some(s.fluid)),
                i32::from(s.inbound) | i32::from(s.open) << 1,
                tick as i32,
                from.to_bits() as i32,
                1.0f32.to_bits() as i32,
                i32::MAX,
            ]);
        }
        put(out, [FLOW, FLOW_FLUIDS], v, &codes);
    }
    if e.ty == "smart_fluid_pipe"
        && let Some(Nbt::Compound(c)) = e.nbt.get("Filter")
        && let Some(Nbt::String(id)) = c.get("id")
    {
        out.insert(plumbing::FILTER.into(), string(id));
    }
    let mut held = |fluid: Option<(Fluid, u32)>, capacity: u32| {
        let (fluid, amount) = fluid.map_or((None, 0), |(f, n)| (Some(f), n));
        let v = vec![codes.code(fluid), amount as i32, capacity as i32];
        put(out, [TANK, TANK_FLUIDS], v, &codes);
    };
    match &e.machine {
        // Only the controller has a tank to draw.
        Machine::Tank(t) if t.controller.is_none() => {
            let m = t.shown();
            let v = vec![
                codes.code(m.tank.fluid),
                m.tank.amount as i32,
                i32::from(m.width),
                i32::from(m.height),
                i32::from(m.window),
            ];
            put(out, [TANK, TANK_FLUIDS], v, &codes);
        }
        Machine::Tank(_) => {
            out.remove(&TANK.into());
        }
        Machine::Spout(s) => {
            held(s.tank.drawn(spout::CAPACITY, pt), spout::CAPACITY);
            if s.ticks >= 0 {
                let start = tick - i64::from(spout::FILLING_TIME - s.ticks);
                out.insert(SPOUT_START.into(), Tag::IntArray(vec![start as i32]));
            }
        }
        Machine::Drain(d) => {
            held(d.cistern.drawn(drain::CAPACITY, pt), drain::CAPACITY);
            if let Some(h) = &d.work.held {
                let v = vec![
                    string(&h.item),
                    Tag::Int(i32::from(h.count)),
                    Tag::Float(h.position.to_bits()),
                    Tag::Float(h.prev.to_bits()),
                    Tag::Int(h.from as i32),
                ];
                out.insert(DRAIN_ITEM.into(), Tag::List(v));
            }
        }
        Machine::Hose(h) => {
            let offset = lerp([h.prev, h.hose.offset], pt);
            let v = vec![
                Tag::Float(offset.to_bits()),
                Tag::Float(0.0f32.to_bits()),
                Tag::Long(tick),
            ];
            out.insert(HOSE.into(), Tag::List(v));
        }
        Machine::Basin(b) => {
            let mut v = Vec::new();
            for c in &b.fluids {
                match c.drawn(BASIN_CAPACITY, pt) {
                    Some((f, n)) => v.extend([codes.code(Some(f)), n as i32]),
                    None => v.extend([-1, 0]),
                }
            }
            put(out, [FLUIDS_KEY, FLUIDS_KEYS_KEY], v, &codes);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::ponder::geom::at;
    use create_engine::ponder::world::State;
    use create_engine::schematic::Structure;

    fn shown(blocks: &[([i32; 3], State)], p: [i32; 3], f: impl FnOnce(&mut Entity)) -> Compound {
        let mut w = World::new(&Structure::default());
        for (p, s) in blocks {
            w.put(at(p[0], p[1], p[2]), s.clone());
        }
        let p = at(p[0], p[1], p[2]);
        f(w.entity_mut(p).unwrap());
        let mut out = Compound::default();
        data(&w, p, w.entity(p).unwrap(), 100, 0.5, &mut out);
        out
    }

    #[test]
    fn a_pipe_shows_its_rim_on_a_tank_and_the_item_it_lets_by() {
        let smart = State::of("create:smart_fluid_pipe")
            .with("face", "floor")
            .with("facing", "east");
        let blocks = [
            ([0, 0, 0], State::of("create:fluid_tank")),
            ([1, 0, 0], smart),
        ];
        let d = shown(&blocks, [1, 0, 0], |e| {
            e.put_item("Filter", "minecraft:lava_bucket");
        });
        let Some(Tag::IntArray(rims)) = d.get(&RIMS.into()) else {
            panic!("no rims")
        };
        assert_eq!(rims.len(), 7);
        assert!(rims[..6].iter().any(|r| *r != rims[0]), "{rims:?}");
        assert_eq!(
            d.get(&plumbing::FILTER.into()),
            Some(&string("minecraft:lava_bucket"))
        );
        assert!(super::super::flows::shown(&d).is_empty());
    }

    #[test]
    fn a_tank_and_a_spout_at_work_are_read_as_a_server_s() {
        let d = shown(
            &[([0, 0, 0], State::of("create:fluid_tank"))],
            [0, 0, 0],
            |e| {
                if let Machine::Tank(t) = &mut e.machine {
                    t.multi.tank.fill_amount(Fluid::Honey, 3000, 8000);
                }
            },
        );
        let m = super::super::tank_in(&d).unwrap();
        assert_eq!((m.tank.fluid, m.tank.amount), (Some(Fluid::Honey), 3000));
        let d = shown(&[([0, 0, 0], State::of("create:spout"))], [0, 0, 0], |e| {
            if let Machine::Spout(s) = &mut e.machine {
                s.ticks = 15;
                s.tank.tank.fill_amount(Fluid::Water, 500, 1000);
                s.tank.shown = Some(Fluid::Water);
                s.tank.level = [0.25, 0.5];
            }
        });
        assert_eq!(
            d.get(&SPOUT_START.into()),
            Some(&Tag::IntArray(vec![95])),
            "five of its twenty ticks are past"
        );
        let Some(Tag::IntArray(v)) = d.get(&TANK.into()) else {
            panic!("no tank")
        };
        assert_eq!(v[1..], [375, 1000], "half way between its two levels");
    }
}
