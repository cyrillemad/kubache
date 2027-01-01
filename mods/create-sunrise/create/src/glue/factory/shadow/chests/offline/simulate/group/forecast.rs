//! Read-only group execution from fenced, single-column press snapshots.
use super::{Group, shared::Supply};
use crate::glue::factory::{persist, shadow::chests::offline::journal::Window};
use create_engine::diesel::engine::TANK;
use factory::{
    Pos,
    math::runtime::{Tank, horizon},
    save::SavedLine,
};

/// Confirmed pump opportunity after the powered turn. The source and
/// controller retain separate balances. No credit for an expected train.
#[derive(Clone, Copy, Debug)]
pub struct Feed {
    pub tick: u64,
    pub limit_mb: u32,
}

pub struct SharedLane {
    pub line: SavedLine,
    /// The saved line flattens queued insertions. Keep this phase separate.
    pub pending: bool,
    pub taken: u32,
    pub given: u32,
    pub cooldown: u32,
    pub mode: u8,
    pub ticks: i32,
    pub running: bool,
    pub finished: bool,
    pub next_exit: u64,
}

pub struct SharedForecast {
    pub through: u64,
    pub power_boundary: bool,
    pub stock: u32,
    pub target: Pos,
    pub space: u32,
    pub tank: Tank,
    pub reserve_mb: u32,
    pub feeds_processed: usize,
    pub steps: u64,
    pub lanes: Vec<SharedLane>,
}

/// One confirmed upstream inventory with separate ports, one output chest,
/// one settled engine. Lane order MUST be Create's dispatch order. Input
/// budgets on individual clocks must be zero. Nothing here writes a world.
/// Stop before a final drain, even if a pump is scheduled on that tick.
pub fn forecast_shared(
    lanes: &[(Window, SavedLine)],
    stock: u32,
    tank: Tank,
    mut reserve_mb: u32,
    feeds: &[Feed],
) -> Option<SharedForecast> {
    let first = &lanes.first()?.0;
    let until = first.through;
    let mut now = first.tick;
    let mut last = now;
    for feed in feeds {
        if feed.tick <= last || feed.tick > until || feed.limit_mb == 0 {
            return None;
        }
        last = feed.tick;
    }
    let mut tickets = Vec::with_capacity(lanes.len());
    for (window, line) in lanes {
        if window.through != until {
            return None;
        }
        tickets.push(window.ticket(line)?);
    }
    let mut group = Group(tickets);
    group.check()?;
    let mut free = group.0[0].space;
    let mut supply = Supply { stock, tank };
    supply.valid(&group)?;
    let mut steps = 0u64;
    let mut feeds_processed = 0;
    loop {
        if supply.tank.amount == 0 {
            break;
        }
        let feed = feeds.get(feeds_processed);
        let end = feed.map_or(until, |f| f.tick);
        let (safe, limited) = horizon([supply.tank], end.checked_sub(now)?)?;
        if safe > 0 {
            now += safe;
            let (next, work) = group.project_shared(now, &mut supply)?;
            steps = steps.checked_add(work)?;
            group = next;
        }
        if limited {
            break;
        }
        let Some(feed) = feed else {
            break;
        };
        let moved = feed
            .limit_mb
            .min(reserve_mb)
            .min(TANK.checked_sub(supply.tank.amount)?);
        reserve_mb -= moved;
        supply.tank.amount += moved;
        feeds_processed += 1;
        if now == until {
            break;
        }
    }
    let target = group.0[0].route.target;
    let space = group.0[0].space;
    let mut results = Vec::with_capacity(lanes.len());
    let mut available = stock;
    for (t, (window, line)) in group.0.into_iter().zip(lanes) {
        let saved = t.belt.to_save();
        let elapsed = t.next_exit.checked_sub(window.next_exit)?;
        if elapsed % t.period != 0 {
            return None;
        }
        let given = u32::try_from(elapsed / t.period).ok()?;
        let taken = given
            .checked_add(u32::try_from(saved.items.len()).ok()?)?
            .checked_sub(u32::try_from(line.items.len()).ok()?)?;
        available = available.checked_sub(taken)?;
        free = free.checked_sub(given)?;
        results.push(SharedLane {
            line: persist::to_saved(t.shape.controller, &saved),
            pending: t.belt.items.len() != saved.items.len(),
            taken,
            given,
            cooldown: t.cooldown,
            mode: t.press.mode.index(),
            ticks: t.press.ticks,
            running: t.press.running,
            finished: t.press.finished,
            next_exit: t.next_exit,
        });
    }
    if available != supply.stock || free != space {
        return None;
    }
    Some(SharedForecast {
        through: now,
        power_boundary: now < until,
        stock: available,
        target,
        space,
        tank: supply.tank,
        reserve_mb,
        feeds_processed,
        steps,
        lanes: results,
    })
}
