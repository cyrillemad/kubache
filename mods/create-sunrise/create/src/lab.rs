//! Read-only snapshots for the distribution's test server, between ticks.
use crate::glue::world::{level_id, try_with_world};
use create_engine::{basin, tank::Fluid, world::dimension_index};
use serde_json::{Value, json};

pub fn lab_inspect(level: &str, pos: [i32; 3]) -> Value {
    try_with_world(|w| {
        let dim = dimension_index(level).or_else(|| {
            (0..w.dims.len()).find(|&i| level_id(i).as_deref() == Some(level))
        })?;
        let d = w.dims.get(dim)?;
        let mut out = json!({});
        if let Some((theoretical, stress, capacity, overstressed)) = d.kinetics.network(pos) {
            let network = d.kinetics.network_membership(pos).map(|(id, members)| {
                json!({"id":id.to_string(), "members":members})
            });
            out["kinetics"] = json!({"rpm":d.kinetics.speed(pos), "theoretical_rpm":theoretical,
                "stress":stress, "capacity":capacity,"overstressed":overstressed, "network":network});
        }
        if let Some(fan) = d.fans.get(&pos) {
            out["fan"] = json!({"pushing":fan.current.pushing,"distance":fan.current.max,
                "caught_ids":fan.caught, "search_cooldown":fan.search_cooldown});
        }
        for (creative, tanks) in [(false, &d.tanks), (true, &d.creative_tanks)] {
            if let Some((controller, multi)) = tanks.get(pos) {
                out["tank"] = json!({"controller":controller, "creative":creative,
                    "fluid":multi.tank.fluid.map(Fluid::key), "amount_mb":multi.tank.amount,
                    "capacity_mb":multi.capacity()});
                break;
            }
        }
        if let Some(b) = d.basin_fluids.get(&pos) {
            let slot = |s: Option<(Fluid,u32)>| json!({
                "fluid":s.map(|(fluid,_)| fluid.key()),"amount_mb":s.map_or(0,|(_,n)| n),
                "capacity_mb":basin::TANK
            });
            out["basin"] = json!({"input":b.input.map(slot), "output":b.output.map(slot)});
        }
        Some(out)
    }).flatten().unwrap_or(Value::Null)
}
