//! An unload ticket is evidence, never another inventory. No world access
//! while parked. Revalidate once, after entity loads and before machine turns.
pub(in crate::glue::factory) mod checkpoint;
mod commit;
pub(super) mod drive;
mod exchange;
pub mod journal;
mod parking;
pub(super) mod proof;
mod shared;
mod simulate;
#[cfg(test)]
pub(super) mod tests;
use super::{CHAINS, Chain, Route, Store, items, route, run};
use crate::glue::owned::LevelLists;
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

#[derive(Clone)]
struct Ticket {
    group_size: u8,
    input_turn: Option<u8>,
    output_turn: Option<u8>,
    // Absent for legacy clocks and observation-only projections.
    power: Option<Vec<i32>>,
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
    fn capture(
        w: &CreateWorld,
        dim: usize,
        s: &Store,
        chain: &Chain,
        at: u64,
        game_tick: u64,
    ) -> Option<Self> {
        let r = chain.run.as_ref()?;
        let c = s.controller_of(chain.line)?;
        let d = &w.dims[dim];
        let b = d.belts.get(&c)?;
        let shape = s.lines.shape(chain.line);
        if b.chain.len() != usize::from(shape.length)
            || !b.passengers.is_empty()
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
        let last = r.batch.feed(r.fed.checked_sub(1)?)?;
        let cooldown =
            u64::from(funnel::EXTRACTION_COOLDOWN).saturating_sub(at.checked_sub(last)?) as u32;
        let due = *d.funnels.get(&inlet_pos)?;
        if cooldown != funnel::cooldown(due, d.clock.max(0) as u64)
            || (r.fed < r.supply && due == u64::MAX)
        {
            return None;
        }
        let full = r.batch.full_at();
        if let Some(end) = full.or_else(|| r.batch.drained_at()) {
            drive::observe(
                w,
                dim,
                [c, press_pos],
                end.saturating_sub(at),
                full.is_some(),
            );
        }
        Some(Self {
            group_size: 1,
            input_turn: None,
            output_turn: None,
            power: None,
            at: game_tick,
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
            next_exit: game_tick.checked_add(r.batch.attempt(r.delivered)?.checked_sub(at)?)?,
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

    // Even in the explicit closed-world mode, never advance an unaccounted
    // motor, an input crossing a column, or an occupied production area.
    fn can_publish(&self, lv: &ServerLevel<'_>) -> bool {
        let c = self.shape.controller;
        let home = column(c);
        if self.route.columns().len() != 1 || self.resources().iter().any(|&p| column(p) != home) {
            return false;
        }
        let stable = with_world(|w| {
            if w.dims
                .get(lv.dim)
                .is_none_or(|d| crate::glue::chunkload::worksites::moving(d).contains(&home))
            {
                return false;
            }
            self.power
                .as_ref()
                .is_some_and(|before| drive::matches_power(w, lv.dim, [c, self.press_pos], before))
        });
        if stable != Some(true) {
            crate::glue::probe::count("factory.offline_unconfirmed_power", 1);
            return false;
        }
        let a = self.route.source;
        let b = self.route.target;
        let lo = std::array::from_fn(|i| f64::from(a[i].min(b[i])) - 1.);
        let hi = std::array::from_fn(|i| f64::from(a[i].max(b[i])) + 2.);
        let clear = lv
            .level
            .entities_in(&*lv.host, lo, hi)
            .is_some_and(|v| v.is_empty());
        if !clear {
            crate::glue::probe::count("factory.offline_dynamic", 1);
        }
        clear
    }

    fn validate(&self, lv: &mut ServerLevel<'_>) -> Option<items::Items> {
        let c = self.shape.controller;
        let dim = lv.dim;
        // Do not ask for capabilities across a missing boundary.
        if self
            .route
            .columns()
            .iter()
            .any(|&[x, z]| !lv.is_loaded([x * 16, c[1], z * 16]))
        {
            return None;
        }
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
        Some(source)
    }

    fn try_resume(
        self,
        lv: &mut ServerLevel<'_>,
        apply: bool,
        settled: Option<simulate::ResultLine>,
    ) -> Option<()> {
        let source = self.validate(lv)?;
        // The current tick will still run normally, including the inlet.
        let game_tick = u64::try_from(lv.game_time()).ok()?;
        let now = game_tick.checked_sub(1)?;
        let result = self.result_at(now, settled)?;
        self.publish_single(lv, apply, source, game_tick, result)
    }

    fn result_at(
        &self,
        now: u64,
        settled: Option<simulate::ResultLine>,
    ) -> Option<simulate::ResultLine> {
        let result = if now == self.at {
            // Disk flattens the queue. Even without elapsed time, restore
            // the pending result before the first live tick moves it.
            simulate::ResultLine {
                belt: self.belt.clone(),
                press: self.press,
                cooldown: self.cooldown,
                taken: 0,
                given: 0,
                steps: 0,
                settled_at: None,
            }
        } else if let Some(r) = settled.filter(|r| r.settled_at.is_some_and(|at| at <= now)) {
            crate::glue::probe::count("factory.offline_cache_hit", 1);
            r
        } else {
            self.project(now)?
        };
        Some(result)
    }

    fn publish_single(
        mut self,
        lv: &mut ServerLevel<'_>,
        apply: bool,
        source: items::Items,
        game_tick: u64,
        result: simulate::ResultLine,
    ) -> Option<()> {
        let now = game_tick.checked_sub(1)?;
        let c = self.shape.controller;
        let dim = lv.dim;
        // The host can roll back a transaction, but independent column
        // saves cannot be rolled back together after a crash.
        let local = self.local_writes(result.taken, result.given);
        if !local {
            if let Some(bytes) = self
                .preview_exchange(now, &result)
                .and_then(|x| x.encode().ok())
            {
                crate::glue::probe::count("factory.offline_wal_bytes", bytes.len() as u64);
            }
        }
        if apply && !local {
            crate::glue::probe::count("factory.offline_cross_column_preview", 1);
        }
        let apply = apply && local && self.can_publish(lv);
        if apply {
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
        if apply && !result.belt.is_empty() {
            self.advance(now, result)?;
            remember(dim, self);
        }
        Some(())
    }
}

#[derive(Default)]
struct Parking {
    owners: HashMap<usize, parking::Owners>,
    clock: HashMap<usize, u64>,
}

thread_local! { static STATE:RefCell<Parking>=RefCell::new(Parking::default()); }
pub(super) fn reset() {
    STATE.with_borrow_mut(|s| *s = Parking::default());
}

pub(super) fn completed(dim: usize, clock: i64) {
    STATE.with_borrow_mut(|s| {
        s.clock.insert(dim, clock.max(0) as u64);
    });
}

fn remember(dim: usize, t: Ticket) {
    STATE.with_borrow_mut(|s| {
        s.owners.entry(dim).or_default().insert(t, None);
    });
}

impl Ticket {
    fn advance(&mut self, now: u64, result: simulate::ResultLine) -> Option<()> {
        self.next_exit = self
            .next_exit
            .checked_add(self.period.checked_mul(result.given.into())?)?;
        self.supply = self.supply.checked_sub(result.taken)?;
        self.space = self.space.checked_sub(result.given)?;
        self.at = now;
        self.cooldown = result.cooldown;
        self.press = result.press;
        self.belt = result.belt;
        Some(())
    }

    // A resumed line has no new first admission. Prove continuity against
    // the live belt before exporting another checkpoint. UIDs only affect
    // lateral easing and the cosmetic rotation of an otherwise identical item.
    fn continued(mut self, w: &CreateWorld, dim: usize, s: &Store, now: u64) -> Option<Self> {
        let c = self.shape.controller;
        let actual = s.export(c)?;
        if actual.is_empty() {
            return None;
        }
        if now != self.at {
            let result = self.project(now)?;
            self.advance(now, result)?;
        }
        let mut predicted = self.belt.to_save();
        let mut observed = actual.to_save();
        if self.belt.items.len() != actual.items.len() {
            return None;
        }
        for i in predicted.items.iter_mut().chain(&mut observed.items) {
            if i.held_externally || i.stalled {
                return None;
            }
            i.side_offset = 0.0;
            i.angle = 0;
        }
        if !predicted.saved_eq(&observed)
            || funnel::cooldown(*w.dims[dim].funnels.get(&self.inlet_pos)?, now) != self.cooldown
        {
            return None;
        }
        self.belt = actual;
        self.matches(w, dim).then_some(self)
    }
}

fn snapshot(dim: usize, chunk: [i32; 2]) -> Vec<Ticket> {
    let Some((now, mut prior)) = STATE.with_borrow(|s| {
        Some((
            *s.clock.get(&dim)?,
            s.owners
                .get(&dim)
                .map(|o| o.live(chunk))
                .unwrap_or_default(),
        ))
    }) else {
        return Vec::new();
    };
    let mut tickets = Vec::new();
    let mut readings = HashMap::new();
    let mut uses = HashMap::<Pos, usize>::new();
    let mut count = |route: Route| {
        for p in [route.source, route.target] {
            *uses.entry(p).or_default() += 1;
        }
    };
    crate::glue::world::try_with_world(|w| {
        bridge::read_store(dim, |s| {
            CHAINS.with_borrow(|map| {
                if let Some(chains) = map.get(&dim)
                    && let Some(sites) = chains.columns.get(&chunk)
                {
                    for c in sites {
                        prior.remove(c);
                        let Some(chain) = chains.sites.get(c) else {
                            continue;
                        };
                        count(chain.route);
                        if let Some(t) =
                            Ticket::capture(w, dim, s, chain, phase::completed(dim), now)
                        {
                            if let Some(r) = &chain.run {
                                readings.insert(
                                    *c,
                                    shared::Reading {
                                        at: r.sampled_at,
                                        space: r.space - r.sampled_delivered,
                                        given: r.delivered - r.sampled_delivered,
                                        stock: r.supply - r.sampled_fed,
                                        fed: r.fed - r.sampled_fed,
                                        line_index: Some(chain.line.index),
                                        order: w.block_entity_turn(dim, t.inlet_pos),
                                    },
                                );
                            }
                            tickets.push(t);
                        }
                    }
                }
            });
            for t in prior.into_values() {
                count(t.route);
                if let Some(t) = t.continued(w, dim, s, now) {
                    tickets.push(t);
                }
            }
            if applying() {
                for t in &mut tickets {
                    if t.route.columns().len() == 1 {
                        t.power = drive::local_power(w, dim, [t.shape.controller, t.press_pos]);
                    }
                }
            }
        })
    });
    let mut tickets = shared::select(tickets, &uses, &readings);
    tickets.sort_by_key(|t| t.shape.controller);
    tickets
}

pub(crate) fn unload(dim: usize, chunk: [i32; 2]) {
    if !crate::glue::factory::enabled() || !super::super::enabled() {
        return;
    }
    let sites = snapshot(dim, chunk);
    CHAINS.with_borrow_mut(|map| {
        if let Some(chains) = map.get_mut(&dim) {
            for c in chains.columns.remove(&chunk).unwrap_or_default() {
                if let Some(chain) = chains.sites.get(&c) {
                    chains.cancel(chain.line);
                }
            }
        }
    });
    STATE.with_borrow_mut(|s| {
        s.owners.entry(dim).or_default().unload(chunk, sites);
    });
}

pub(crate) fn loaded(dim: usize, chunk: [i32; 2]) {
    STATE.with_borrow_mut(|s| {
        if let Some(o) = s.owners.get_mut(&dim) {
            o.loaded(chunk);
        }
    });
}

fn applying() -> bool {
    static APPLY: OnceLock<bool> = OnceLock::new();
    *APPLY.get_or_init(|| std::env::var("KUBACHE_MATH_OFFLINE").is_ok_and(|v| v == "closed"))
}

pub(crate) fn resume(lv: &mut ServerLevel<'_>) {
    if !crate::glue::factory::enabled() || !super::super::enabled() {
        return;
    }
    let apply = applying();
    let pending = STATE.with_borrow_mut(|s| {
        let Some(owners) = s.owners.get_mut(&lv.dim) else {
            return Vec::new();
        };
        if apply {
            owners.settle_due(lv.game_time().max(0) as u64);
        }
        owners.take()
    });
    if !pending.is_empty() {
        crate::glue::factory::ensure_port(lv);
    }
    let mut groups = std::collections::BTreeMap::<Pos, Vec<_>>::new();
    for (ticket, frozen, settled) in pending {
        if ticket.group_size > 1 {
            groups
                .entry(ticket.common_port())
                .or_default()
                .push((ticket, frozen, settled));
        } else if ticket.try_resume(lv, apply && frozen, settled).is_none() {
            crate::glue::probe::count("factory.offline_rejected", 1);
        }
    }
    for group in groups.into_values() {
        if !apply || shared::resume(lv, group).is_none() {
            crate::glue::probe::count("factory.shared_rejected", 1);
        }
    }
}
