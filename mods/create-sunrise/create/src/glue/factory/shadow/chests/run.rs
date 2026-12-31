//! A conditional forecast. A changed chest or a skipped funnel turn can
//! invalidate it without invalidating the individual item receipts.
use super::{Route, Store, items};
use crate::{glue::server::ServerLevel, platform::ItemResource};
use create_engine::{funnel::EXTRACTION_COOLDOWN, kinetics::Dir};
use factory::{
    LineId,
    math::{Batch, Stroke},
};

pub(super) fn stock(
    lv: &mut ServerLevel<'_>,
    route: Route,
    side: Dir,
    source: &items::Items,
    key: &str,
) -> Option<(u64, u64)> {
    let output = super::super::product(key)?;
    if items::blocked(lv, route.target) {
        return None;
    }
    let target = items::items_at(lv, route.target, Some(items::face(side)))?;
    if target.size(&mut *lv.host) != 27 {
        return None;
    }
    let input = ItemResource::of(&items::stack_of(&*lv.host, key, 1)?);
    let product = ItemResource::of(&items::stack_of(&*lv.host, &output, 1)?);
    let limit = u32::from(items::stack_limit(&*lv.host, &output).min(64));
    let mut supply = 0;
    let mut space = 0;
    for i in 0..27 {
        let n = source.amount(&mut *lv.host, i);
        if n > 0 && source.resource(&mut *lv.host, i)? != input {
            return None;
        }
        supply += u64::from(n);
        let n = target.amount(&mut *lv.host, i);
        if n == 0 || target.resource(&mut *lv.host, i)? == product {
            space += u64::from(limit.saturating_sub(n));
        }
    }
    Some((supply, space))
}

pub(super) struct Run {
    pub(super) sampled_at: u64,
    pub(super) sampled_fed: u64,
    pub(super) sampled_delivered: u64,
    pub(super) batch: Batch,
    stroke: Stroke,
    pub(super) supply: u64,
    pub(super) space: u64,
    pub(super) fed: u64,
    pub(super) delivered: u64,
}

pub(super) enum Event {
    Feed { empty: bool },
    Attempt { full: bool },
}

#[derive(Default)]
pub(super) struct Stats {
    pub started: u64,
    pub verified: u64,
    pub changed: u64,
}

impl Stats {
    pub fn start(
        &mut self,
        s: &Store,
        line: LineId,
        stroke: Stroke,
        (supply, space): (u64, u64),
    ) -> Option<Run> {
        let length = s.lines.shape(line).length;
        let speed = s.lines.speed(line);
        let initial = if speed > 0.0 { 0.0 } else { f32::from(length) };
        if s.lines.items(line).next()?.pos != initial + speed {
            return None;
        }
        let segment = s.lines.observed_points(line)?.0.machines.trailing_zeros() as u8;
        let batch = Batch::predict(
            stroke,
            length,
            segment,
            speed,
            EXTRACTION_COOLDOWN,
            supply,
            space,
        )?;
        self.started += 1;
        crate::glue::probe::count("factory.batch_started", 1);
        if self.started <= 8 {
            crate::create_log!(
                "[math] batch controller={:?} tick={} supply={supply} space={space} output={} period={} next={} empty={:?} full={:?} blocked={:?} drained={:?}",
                s.controller_of(line),
                stroke.feed,
                batch.output(),
                batch.period(),
                batch.next_boundary(),
                batch.empty_at(),
                batch.full_at(),
                batch.blocked_at(),
                batch.drained_at()
            );
        }
        Some(Run {
            sampled_at: stroke.feed,
            sampled_fed: 0,
            sampled_delivered: 0,
            batch,
            stroke,
            supply,
            space,
            fed: 0,
            delivered: 0,
        })
    }

    /// Check only the corresponding receipt and arm its successor.
    pub fn observe(&mut self, run: &mut Option<Run>, now: u64, event: Event) -> Option<u64> {
        let r = run.as_mut()?;
        let b = &r.batch;
        match event {
            Event::Feed { empty }
                if b.feed(r.fed) == Some(now) && empty == (b.empty_at() == Some(now)) =>
            {
                r.fed += 1;
                return b.feed(r.fed);
            }
            Event::Attempt { full }
                if b.attempt(r.delivered) == Some(now) && full == (b.blocked_at() == Some(now)) =>
            {
                r.delivered += 1;
                if let Some(t) = b.attempt(r.delivered) {
                    return Some(t);
                }
                // A missing feed in this phase must not pass as verification.
                if b.feed(r.fed).is_none() {
                    self.verified += 1;
                    crate::glue::probe::count("factory.batch_verified", 1);
                    *run = None;
                    return None;
                }
            }
            _ => {}
        }
        self.cancel(run);
        None
    }

    pub fn cancel(&mut self, run: &mut Option<Run>) {
        if run.take().is_none() {
            return;
        }
        self.changed += 1;
        crate::glue::probe::count("factory.batch_changed", 1);
    }
}

impl Run {
    // A new sample includes the current extraction, but only future free
    // space. Keep the original stroke and the entire observed prefix.
    pub(super) fn resample(
        &mut self,
        s: &Store,
        line: LineId,
        now: u64,
        (stock, free): (u64, u64),
    ) -> Option<()> {
        let supply = self.fed.checked_add(stock)?;
        let space = self.delivered.checked_add(free)?;
        let segment = s.lines.observed_points(line)?.0.machines;
        if segment.count_ones() != 1 || self.batch.feed(self.fed) != Some(now) {
            return None;
        }
        let batch = Batch::predict(
            self.stroke,
            s.lines.shape(line).length,
            segment.trailing_zeros() as u8,
            s.lines.speed(line),
            EXTRACTION_COOLDOWN,
            supply,
            space,
        )?;
        if batch.feed(self.fed) != Some(now)
            || batch.attempt(self.delivered) != self.batch.attempt(self.delivered)
        {
            return None;
        }
        self.sampled_at = now;
        self.sampled_fed = self.fed;
        self.sampled_delivered = self.delivered;
        self.supply = supply;
        self.space = space;
        self.batch = batch;
        Some(())
    }

    pub fn attempt(&self) -> u64 {
        self.batch.attempt(self.delivered).unwrap()
    }
    pub fn missed(&self, t: u64) -> bool {
        self.batch.feed(self.fed) == Some(t) || self.attempt() == t
    }
}
