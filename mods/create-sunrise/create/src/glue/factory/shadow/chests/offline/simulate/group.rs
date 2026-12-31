//! Isolated forecast. Explicit dispatch order, one physical output,
//! private inputs or ports bound to one common upstream inventory.
//! No calls into the live world's unload, save or commit hooks.
use super::Ticket;
#[cfg(test)]
use crate::glue::factory::persist;
use crate::glue::factory::shadow::chests::offline::column;
use factory::math::component::first_full;
use std::collections::BTreeSet;

pub mod forecast;
mod shared;
#[cfg(test)]
mod stand;
#[cfg(test)]
mod tests;

struct Group(Vec<Ticket>);

impl Group {
    fn check(&self) -> Option<()> {
        let first = self.0.first()?;
        let home = column(first.route.target);
        let mut claimed = BTreeSet::from([first.route.target]);
        for t in &self.0 {
            if t.at != first.at
                || t.route.target != first.route.target
                || t.space != first.space
                || t.output != first.output
                || t.input.is_empty()
                || t.output.is_empty()
                || t.output.contains('#')
                || !claimed.insert(t.route.source)
                || !claimed.insert(t.press_pos)
                || !claimed.insert(t.inlet_pos)
                || !claimed.insert(create_engine::funnel::behind(t.route.target, t.moving))
                || t.route.columns().len() != 1
                || column(t.shape.controller) != home
            {
                return None;
            }
            let [x, y, z] = t.shape.controller;
            let [dx, _, dz] = t.moving.offset();
            let sign = if t.speed > 0. { 1 } else { -1 };
            for i in 0..i32::from(t.shape.length) {
                if !claimed.insert([x + sign * dx * i, y, z + sign * dz * i]) {
                    return None;
                }
            }
        }
        Some(())
    }

    #[cfg(test)]
    fn save(&self) -> Option<Vec<u8>> {
        self.check()?;
        let mut lines = Vec::new();
        let mut tags = Vec::new();
        for t in &self.0 {
            let saved = t.belt.to_save();
            if saved
                .items
                .iter()
                .any(|i| i.held_externally || i.stalled || i.progress.is_some())
            {
                return None;
            }
            let line = persist::to_saved(t.shape.controller, &saved);
            let meta = t.metadata(&line)?;
            // Reject geometry or state the existing single-column codec
            // cannot represent, before giving up the running stores.
            let restored = Ticket::decode(
                &meta,
                column(t.shape.controller),
                std::slice::from_ref(&line),
            )?;
            if restored.route != t.route
                || restored.shape != t.shape
                || restored.inlet_pos != t.inlet_pos
                || restored.press_pos != t.press_pos
                || restored.press != t.press
                || restored.belt.items.len() != t.belt.items.len()
                || !restored.belt.saved_eq(&t.belt)
            {
                return None;
            }
            lines.push(line);
            tags.push(meta);
        }
        persist::tests::write_clocks(lines, tags)
    }

    #[cfg(test)]
    fn load(bytes: &[u8]) -> Option<Self> {
        let (lines, tags) = persist::tests::read_clocks(bytes)?;
        if lines.len() != tags.len() {
            return None;
        }
        let mut tickets = Vec::new();
        for (line, tag) in lines.iter().zip(&tags) {
            let t = Ticket::decode(tag, column(line.controller), std::slice::from_ref(line))?;
            tickets.push(t);
        }
        let group = Self(tickets);
        group.check()?;
        Some(group)
    }

    fn total(&self) -> Option<u64> {
        let mut units = 1728u64.checked_sub(self.0.first()?.space.into())?;
        for t in &self.0 {
            let saved = t.belt.to_save();
            units += u64::from(t.supply);
            for item in saved.items {
                if item.count != 1 || (item.item != t.input && item.item != t.output) {
                    return None;
                }
                units += 1;
            }
        }
        Some(units)
    }

    // Work on a private candidate decoded from the parked image. Failure
    // discards all lanes together, even after an earlier lane has advanced.
    #[cfg(test)]
    fn project(mut self, until: u64) -> Option<(Self, u64)> {
        let before = self.total()?;
        let first = self.0.first()?;
        let now = first.at;
        let mut room = first.space;
        let clocks = self.0.iter().map(Ticket::delivery).collect::<Vec<_>>();
        let cut = first_full(now, until, room.into(), &clocks).ok()?;
        let mut steps = 0;
        // Only the single scarce turn is arbitrated. Every line may keep
        // working after that turn until its belt backs up.
        let mut advance = |end: u64, ordered: bool| -> Option<()> {
            let initial = room;
            for t in &mut self.0 {
                if t.at == end {
                    continue;
                }
                t.space = if ordered { room } else { initial };
                let result = t.project(end)?;
                room = room.checked_sub(result.given)?;
                steps += result.steps;
                t.advance(end, result)?;
            }
            if ordered && room != 0 {
                return None;
            }
            for t in &mut self.0 {
                t.space = room;
            }
            Some(())
        };
        if let Some(tick) = cut
            && tick > now
        {
            advance(tick - 1, false)?;
            advance(tick, true)?;
        }
        advance(until, false)?;
        (self.total()? == before).then_some((self, steps))
    }
}
