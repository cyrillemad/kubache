//! Conditional on unchanged network, throttle and surroundings.
use super::{CreateWorld, Pos};
use create_engine::{Block, contraption, diesel::engine::Engine, waterwheel};
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub(in crate::glue::factory::shadow::chests) enum Drive {
    Water,
    Wind,
    Motor,
    Diesel(Option<u64>),
}

fn stable(rpm: f32, stress: f32, capacity: f32, over: bool) -> bool {
    rpm.is_finite()
        && rpm != 0.
        && stress.is_finite()
        && capacity.is_finite()
        && stress >= 0.
        && capacity >= stress
        && !over
}

// Stop at the first empty tank or the supplied external event, whichever
// comes first. Never spend the live tank or assume a future delivery.
pub(in crate::glue::factory::shadow::chests) fn tank(
    e: &Engine,
) -> Option<factory::math::runtime::Tank> {
    Some(factory::math::runtime::Tank {
        amount: e.tank?.1,
        debt: e.debt,
        rate: e.settled_burn_rate()?,
    })
}

pub(in crate::glue::factory::shadow::chests) fn sources(
    w: &CreateWorld,
    dim: usize,
    parts: [Pos; 2],
) -> Option<Vec<Pos>> {
    traced_sources(w, dim, parts, |_| {})
}

pub(in crate::glue::factory::shadow::chests) fn traced_sources(
    w: &CreateWorld,
    dim: usize,
    parts: [Pos; 2],
    mut visit: impl FnMut(Pos),
) -> Option<Vec<Pos>> {
    let k = &w.dims.get(dim)?.kinetics;
    let mut networks = HashSet::new();
    let mut roots = std::collections::BTreeSet::new();
    for mut p in parts {
        visit(p);
        let net = k.network_membership(p)?.0;
        if networks.insert(net) {
            let (_, stress, capacity, _) = k.network(p)?;
            if k.network_totals(p)? != (stress, capacity) {
                return None;
            }
            let sources = k.loaded_sources(p)?;
            if sources.is_empty() {
                return None;
            }
            for source in sources {
                visit(source);
                if k.saved_state(source)?.source.is_some() {
                    return None;
                }
                roots.insert(source);
            }
        }
        let mut seen = HashSet::new();
        loop {
            let (rpm, stress, capacity, over) = k.network(p)?;
            let s = k.saved_state(p)?;
            if !seen.insert(p)
                || k.network_membership(p)?.0 != net
                || s.needs_speed_update
                || s.sequence.is_some()
                || !stable(rpm, stress, capacity, over)
            {
                return None;
            }
            if let Some(q) = s.source {
                visit(q);
                p = q;
                continue;
            }
            if !roots.contains(&p) {
                return None;
            }
            break;
        }
    }
    Some(roots.into_iter().collect())
}

pub(in crate::glue::factory::shadow::chests) fn trace(
    w: &CreateWorld,
    dim: usize,
    p: Pos,
    until: u64,
) -> Option<Drive> {
    let d = w.dims.get(dim)?;
    let k = &d.kinetics;
    let (rpm, stress, capacity, over) = k.network(p)?;
    let s = k.saved_state(p)?;
    if !stable(rpm, stress, capacity, over) || s.needs_speed_update || s.sequence.is_some() {
        return None;
    }
    if k.generated(p)? != rpm {
        return None;
    }
    if let Some(m) = d.windmills.get(&p) {
        if m.stalled || !matches!(m.kind, create_engine::world::BearingKind::Windmill) {
            return None;
        }
        return (contraption::windmill_speed(m.sails, m.clockwise) == rpm).then_some(Drive::Wind);
    }
    if let Some(e) = d.diesel.engines.get(&p) {
        if !e.settled()
            || e.over
            || e.last.speed != rpm
            || e.tank?.1 == 0
            || !(0.0..1.0).contains(&e.debt)
        {
            return None;
        }
        let b = tank(e)?.project(until)?;
        return Some(Drive::Diesel((b.tank.amount == 0).then_some(b.elapsed)));
    }
    let size = match w.table.get(w.state_at(dim, p)?)?.0 {
        Block::CreativeMotor => return Some(Drive::Motor),
        Block::WaterWheel => 1,
        Block::LargeWaterWheel => 2,
        _ => return None,
    };
    return (waterwheel::generated_speed(w.wheel_flow(dim, p)?.into(), size) == rpm)
        .then_some(Drive::Water);
}

pub(super) fn observe(w: &CreateWorld, dim: usize, parts: [Pos; 2], until: u64, full: bool) {
    use crate::glue::probe::count;
    let mut first = None;
    if !crate::glue::probe::on() {
        return;
    }
    let Some(roots) = sources(w, dim, parts) else {
        count("factory.drive_unknown", 1);
        return;
    };
    for p in roots {
        let key = match trace(w, dim, p, until) {
            Some(Drive::Water) => "factory.drive_water",
            Some(Drive::Wind) => "factory.drive_wind",
            Some(Drive::Motor) => "factory.drive_motor",
            Some(Drive::Diesel(t)) => {
                first = first.into_iter().chain(t).min();
                "factory.drive_diesel"
            }
            None => {
                count("factory.drive_unknown", 1);
                return;
            }
        };
        count(key, 1);
    }
    count(
        match first {
            Some(t) if t == until => "factory.boundary_tie",
            Some(_) => "factory.boundary_fuel",
            None if full => "factory.boundary_full",
            None => "factory.boundary_drained",
        },
        1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_capacity_can_run_but_unknown_or_excess_load_cannot() {
        assert!(stable(-8., 12., 12., false));
        assert!(!stable(8., 13., 12., false));
        assert!(!stable(8., 1., 12., true));
        assert!(!stable(0., 0., 12., false));
        assert!(!stable(8., f32::NAN, 12., false));
    }
}
