//! An unload ticket is evidence, never another inventory. No world access
//! while parked. Revalidate once, after entity loads and before machine turns.
mod commit;
mod simulate;
#[cfg(test)]
pub(super) mod tests;
use super::{CHAINS, Chain, Route, Store, items, route, run};
use crate::glue::{
    factory::{
        bridge::{self, side::OldWorld, store::dir_to_core},
        phase,
    },
    server::ServerLevel,
    world::with_world,
};
use create_engine::{
    belt::{self, Inventory},
    funnel,
    kinetics::Dir,
    press::Press,
    world::CreateWorld,
};
use factory::{LineShape, Points, Pos};
use std::{cell::RefCell, collections::HashMap, sync::OnceLock};

struct Ticket {
    at: u64,
    shape: LineShape,
    segment: u8,
    moving: Dir,
    speed: f32,
    rpm: f32,
    route: Route,
    inlet_pos: Pos,
    press_pos: Pos,
    belt: Inventory,
    press: Press,
    cooldown: u32,
    input: String,
    output: String,
    supply: u32,
    space: u32,
    period: u64,
    next_exit: u64,
}

pub(super) fn column(p: Pos) -> [i32; 2] {
    [p[0] >> 4, p[2] >> 4]
}

impl Ticket {
    fn capture(w: &CreateWorld, dim: usize, s: &Store, chain: &Chain) -> Option<Self> {
        let r = chain.run.as_ref()?;
        let c = s.controller_of(chain.line)?;
        let d = &w.dims[dim];
        let b = d.belts.get(&c)?;
        let shape = s.lines.shape(chain.line);
        if b.chain.len() != usize::from(shape.length)
            || !b.passengers.is_empty()
            || b.chain
                .iter()
                .copied()
                .chain([chain.route.source, chain.route.target])
                .any(|p| column(p) != column(c))
            || chain.input.contains('#')
            || chain.input == chain.output
        {
            return None;
        }
        let speed = s.lines.speed(chain.line);
        let rpm = w.speed(dim, c)?;
        if speed != belt::direction_aware_speed(rpm, b.segment.facing) {
            return None;
        }
        let moving = belt::movement_facing(rpm, b.segment.facing);
        let segment = s
            .lines
            .observed_points(chain.line)?
            .0
            .machines
            .trailing_zeros() as u8;
        let mut press_pos = *b.chain.get(usize::from(segment))?;
        press_pos[1] += 2;
        let mut inlet_pos = if speed > 0.0 { c } else { *b.chain.last()? };
        inlet_pos[1] += 1;
        let press = *d.presses.get(&press_pos)?;
        let rpm = w.speed(dim, press_pos)?;
        if rpm == 0.0 || !rpm.is_finite() {
            return None;
        }
        let belt = s.export(c)?;
        let saved = belt.to_save();
        if saved.items.len() != chain.queue.len()
            || r.fed.checked_sub(r.delivered)? != saved.items.len() as u64
            || saved.items.is_empty()
            || saved.items.iter().any(|i| {
                i.count != 1
                    || i.progress.is_some()
                    || i.held_externally
                    || i.stalled
                    || (i.item != chain.input && i.item != chain.output)
            })
        {
            return None;
        }
        let at = phase::completed(dim);
        let last = r.batch.feed(r.fed.checked_sub(1)?)?;
        let cooldown =
            u64::from(funnel::EXTRACTION_COOLDOWN).saturating_sub(at.checked_sub(last)?) as u32;
        let due = *d.funnels.get(&inlet_pos)?;
        if cooldown != funnel::cooldown(due, d.clock.max(0) as u64)
            || (r.fed < r.supply && due == u64::MAX)
        {
            return None;
        }
        Some(Self {
            at,
            shape,
            segment,
            moving,
            speed,
            rpm,
            route: chain.route,
            inlet_pos,
            press_pos,
            belt,
            press,
            cooldown,
            input: chain.input.clone(),
            output: chain.output.clone(),
            supply: r.supply.checked_sub(r.fed)?.try_into().ok()?,
            space: r.space.checked_sub(r.delivered)?.try_into().ok()?,
            period: r.batch.period(),
            next_exit: r.batch.attempt(r.delivered)?,
        })
    }

    fn matches(&self, w: &CreateWorld, dim: usize) -> bool {
        let c = self.shape.controller;
        let d = &w.dims[dim];
        let Some(b) = d.belts.get(&c) else {
            return false;
        };
        let Some(p) = d.presses.get(&self.press_pos) else {
            return false;
        };
        let Some(rpm) = w.speed(dim, c) else {
            return false;
        };
        let same = w.has_belt_items_port(dim)
            && b.chain.len() == usize::from(self.shape.length)
            && b.segment.slope == belt::Slope::Horizontal
            && dir_to_core(b.segment.facing) == self.shape.facing
            && b.passengers.is_empty()
            && d.funnels.contains_key(&self.inlet_pos)
            && belt::direction_aware_speed(rpm, b.segment.facing) == self.speed
            && w.speed(dim, self.press_pos) == Some(self.rpm)
            && p.running == self.press.running
            && p.ticks == self.press.ticks
            && p.mode == self.press.mode
            && p.finished == self.press.finished;
        same && bridge::read_store(dim, |s| s.export(c).is_some_and(|i| i.saved_eq(&self.belt)))
            == Some(true)
    }

    fn try_resume(self, lv: &mut ServerLevel<'_>, apply: bool) -> Option<()> {
        let c = self.shape.controller;
        let dim = lv.dim;
        let (actual, out) = route(lv, c, self.inlet_pos, self.inlet())?;
        if actual != self.route
            || out != self.moving.opposite()
            || items::blocked(lv, self.route.source)
            || items::blocked(lv, self.inlet_pos)
            || items::blocked(lv, funnel::behind(self.route.target, self.moving))
            || super::super::product(&self.input)? != self.output
            || !with_world(|w| self.matches(w, dim))?
        {
            return None;
        }
        let points = bridge::game::GameWorld::new(lv).points(c);
        if points
            != (Points {
                machines: 1 << self.segment,
                funnels: 1 | (1 << (self.shape.length - 1)),
                tunnels: 0,
            })
        {
            return None;
        }
        let source = items::items_at(lv, self.route.source, Some(items::face(self.moving)))?;
        if source.size(&mut *lv.host) != 27
            || run::stock(lv, self.route, out, &source, &self.input)?
                != (self.supply.into(), self.space.into())
        {
            return None;
        }
        let now = phase::completed(dim);
        let result = self.project(now)?;
        if apply {
            let game_tick = lv.game_time().max(0) as u64;
            self.commit(lv, &source, game_tick, &result)?;
        }
        crate::glue::probe::count(
            if apply {
                "factory.offline_applied"
            } else {
                "factory.offline_preview"
            },
            1,
        );
        crate::create_log!(
            "[math] offline controller={c:?} dim={dim} apply={apply} elapsed={} steps={} taken={} delivered={} on_belt={}",
            now - self.at,
            result.steps,
            result.taken,
            result.given,
            result.belt.to_save().items.len()
        );
        Some(())
    }
}

#[derive(Default)]
struct Parking {
    parked: HashMap<(usize, [i32; 2]), Vec<Ticket>>,
    ready: HashMap<usize, Vec<Ticket>>,
}

thread_local! { static STATE:RefCell<Parking>=RefCell::new(Parking::default()); }
pub(super) fn reset() {
    STATE.with_borrow_mut(|s| *s = Parking::default());
}

pub(crate) fn unload(dim: usize, chunk: [i32; 2]) {
    if !crate::glue::factory::enabled() || !super::super::enabled() {
        return;
    }
    let sites = CHAINS.with_borrow_mut(|map| {
        let mut tickets = Vec::new();
        if let Some(chains) = map.get_mut(&dim) {
            let mut uses = HashMap::<Pos, usize>::new();
            for c in chains.columns.remove(&chunk).unwrap_or_default() {
                let Some(chain) = chains.sites.get(&c) else {
                    continue;
                };
                let id = chain.line;
                for p in [chain.route.source, chain.route.target] {
                    *uses.entry(p).or_default() += 1;
                }
                if let Some(t) =
                    with_world(|w| bridge::read_store(dim, |s| Ticket::capture(w, dim, s, chain)))
                        .flatten()
                        .flatten()
                {
                    tickets.push(t);
                }
                chains.cancel(id);
            }
            tickets.retain(|t| uses[&t.route.source] == 1 && uses[&t.route.target] == 1);
        }
        tickets
    });
    STATE.with_borrow_mut(|s| {
        if let Some(v) = s.ready.get_mut(&dim) {
            v.retain(|t| column(t.shape.controller) != chunk);
        }
        if !sites.is_empty() {
            crate::glue::probe::count("factory.offline_parked", sites.len() as u64);
            s.parked.insert((dim, chunk), sites);
        }
    });
}

pub(crate) fn loaded(dim: usize, chunk: [i32; 2]) {
    STATE.with_borrow_mut(|s| {
        if let Some(v) = s.parked.remove(&(dim, chunk)) {
            s.ready.entry(dim).or_default().extend(v);
        }
    });
}

pub(crate) fn resume(lv: &mut ServerLevel<'_>) {
    if !crate::glue::factory::enabled() || !super::super::enabled() {
        return;
    }
    static APPLY: OnceLock<bool> = OnceLock::new();
    let apply =
        *APPLY.get_or_init(|| std::env::var("KUBACHE_MATH_OFFLINE").is_ok_and(|v| v == "closed"));
    let pending = STATE
        .with_borrow_mut(|s| s.ready.remove(&lv.dim))
        .unwrap_or_default();
    for ticket in pending {
        if ticket.try_resume(lv, apply).is_none() {
            crate::glue::probe::count("factory.offline_rejected", 1);
        }
    }
}
