//! Read-only physical replay of the exact common prefix selected by the
//! server's component scheduler. No park, load or inventory writes here.
use super::{Chain, CreateWorld, Pos, Store, Ticket};
use crate::glue::probe::count;
use create_engine::{belt::Inventory, funnel};
use factory::math::component::{Line, Projection};
use std::collections::HashMap;

#[cfg(test)]
#[test]
fn verify_uses_physical_phase_and_landing_queue() {
    use crate::glue::factory::bridge::parity;
    use factory::math::component::{Delta, Stop};
    let t = super::tests::sample();
    let c = t.shape.controller;
    let mut w = parity::long_belt_world(5, 96);
    for now in [10, 23, 24, 43, 122] {
        let r = t.project(now).unwrap();
        let delta = Delta {
            taken: r.taken.into(),
            given: r.given.into(),
            in_flight: r.belt.to_save().items.len() as u64,
        };
        let projection = Projection {
            through: now,
            stop: Stop::Stock,
            lines: [(c, delta)].into(),
            remaining: Default::default(),
        };
        let mut store = Store::default();
        store.attach_projected(c, r.belt);
        let d = &mut w.dims[0];
        d.clock = now as i64;
        d.presses.insert(t.press_pos, r.press);
        d.funnels
            .insert(t.inlet_pos, funnel::due_after(r.cooldown, now));
        assert!(
            Proof(vec![t.clone()]).verify(&w, 0, &store, &projection),
            "tick {now}"
        );
        w.dims[0].presses.get_mut(&t.press_pos).unwrap().ticks += 1;
        assert!(!Proof(vec![t.clone()]).verify(&w, 0, &store, &projection));
    }
}

pub(in crate::glue::factory::shadow::chests) struct Proof(Vec<Ticket>);

fn same_belt(mut expected: Inventory, actual: Inventory) -> bool {
    if expected.items.len() != actual.items.len() {
        return false;
    }
    expected = expected.to_save();
    let mut actual = actual.to_save();
    for item in expected.items.iter_mut().chain(&mut actual.items) {
        if item.held_externally || item.stalled || item.progress.is_some() {
            return false;
        }
        // Cosmetic offsets and rotation depend on the allocator's live UID.
        item.side_offset = 0.;
        item.angle = 0;
    }
    expected.saved_eq(&actual)
}

impl Proof {
    pub(in crate::glue::factory::shadow::chests) fn capture(
        w: &CreateWorld,
        dim: usize,
        s: &Store,
        sites: &HashMap<Pos, Chain>,
        lines: &[Line<'_>],
        now: u64,
    ) -> Option<Self> {
        let mut tickets = Vec::new();
        for l in lines {
            let chain = sites.get(&l.controller)?;
            let mut t = Ticket::capture(w, dim, s, chain, now, now)?;
            let points = s.lines.observed_points(chain.line)?.0;
            if points.tunnels != 0
                || points.machines != 1 << t.segment
                || points.funnels != 1 | (1 << (t.shape.length - 1))
                || t.next_exit <= now
                || t.period == 0
            {
                return None;
            }
            // The common prefix stops before a contested turn. Each lane
            // sees the same sampled budget, never a private entitlement.
            t.supply = l.input.remaining.try_into().ok()?;
            t.space = l.output.remaining.try_into().ok()?;
            tickets.push(t);
        }
        Some(Self(tickets))
    }

    pub(in crate::glue::factory::shadow::chests) fn verify(
        self,
        w: &CreateWorld,
        dim: usize,
        s: &Store,
        forecast: &Projection,
    ) -> bool {
        let Some(d) = w.dims.get(dim) else {
            return false;
        };
        self.0.len() == forecast.lines.len()
            && self.0.into_iter().all(|t| {
                let c = t.shape.controller;
                let Some(delta) = forecast.lines.get(&c) else {
                    return false;
                };
                let Some(prediction) = t.project(forecast.through) else {
                    return false;
                };
                count("factory.physical_steps", prediction.steps);
                let Some(press) = d.presses.get(&t.press_pos) else {
                    return false;
                };
                let Some(&due) = d.funnels.get(&t.inlet_pos) else {
                    return false;
                };
                let expected = prediction.press;
                u64::from(prediction.taken) == delta.taken
                    && u64::from(prediction.given) == delta.given
                    && (press.mode, press.running, press.ticks, press.finished)
                        == (
                            expected.mode,
                            expected.running,
                            expected.ticks,
                            expected.finished,
                        )
                    && funnel::cooldown(due, d.clock.max(0) as u64) == prediction.cooldown
                    && s.export(c)
                        .is_some_and(|actual| same_belt(prediction.belt, actual))
            })
    }
}
