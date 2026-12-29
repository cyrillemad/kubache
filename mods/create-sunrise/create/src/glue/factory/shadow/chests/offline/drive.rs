//! Conditional forecast only. Following the driver does not prove that
//! every other contributor to network capacity will remain available.
use super::{CreateWorld, Pos};
use create_engine::{
    Block, contraption,
    diesel::engine::{Engine, Kind},
    waterwheel,
};
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
enum Drive {
    Water,
    Wind,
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
fn depletion(mut e: Engine, until: u64) -> Option<u64> {
    for tick in 1..=until {
        let debt = e.debt;
        if e.quiet_turn() {
            if e.tank.is_none() {
                return Some(tick);
            }
        } else if debt == e.debt {
            break;
        }
    }
    None
}

fn trace(w: &CreateWorld, dim: usize, mut p: Pos, until: u64) -> Option<Drive> {
    let d = w.dims.get(dim)?;
    let k = &d.kinetics;
    let net = k.network_membership(p)?.0;
    if k.network_stale_members(p)? != 0 {
        return None;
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
            p = q;
            continue;
        }
        if k.generated(p)? != rpm {
            return None;
        }
        if let Some(m) = d.windmills.get(&p) {
            return (contraption::windmill_speed(m.sails, m.clockwise) == rpm)
                .then_some(Drive::Wind);
        }
        if let Some(e) = d.diesel.engines.get(&p) {
            if e.kind != Kind::Normal
                || !e.settled()
                || e.over
                || e.last.speed != rpm
                || e.tank?.1 == 0
                || !(0.0..1.0).contains(&e.debt)
            {
                return None;
            }
            return Some(Drive::Diesel(depletion(e.clone(), until)));
        }
        let size = match w.table.get(w.state_at(dim, p)?)?.0 {
            Block::WaterWheel => 1,
            Block::LargeWaterWheel => 2,
            _ => return None,
        };
        return (waterwheel::generated_speed(w.wheel_flow(dim, p)?.into(), size) == rpm)
            .then_some(Drive::Water);
    }
}

pub(super) fn observe(w: &CreateWorld, dim: usize, parts: [Pos; 2], until: u64, full: bool) {
    use crate::glue::probe::count;
    let mut first = None;
    for p in parts {
        let key = match trace(w, dim, p, until) {
            Some(Drive::Water) => "factory.drive_water",
            Some(Drive::Wind) => "factory.drive_wind",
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
