//! Counters of engine events the game glue's probe reads and resets (`glue::probe`, on with
//! `KUBACHE_CREATE_PROBE`). Always counted: a relaxed atomic add each, where the event already
//! costs far more. They say where a belt's client update or a kinetic save came from, which the
//! glue cannot see from outside.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// A running count, taken (and zeroed) by the glue's report.
pub struct Count(AtomicU64);

impl Count {
    pub const fn new() -> Self {
        Count(AtomicU64::new(0))
    }

    #[inline]
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    /// The count since the last take, zeroed.
    pub fn take(&self) -> u64 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

impl Default for Count {
    fn default() -> Self {
        Self::new()
    }
}

/// A belt client update queued because a controller stopped being one (`clearKineticInformation`
/// of a belt segment on a state write that is not kinetically equivalent).
pub static BELT_CHANGE_DISSOLVED: Count = Count::new();
/// A belt client update queued because the controller's block state changed its segment.
pub static BELT_CHANGE_SEGMENT: Count = Count::new();
/// A belt client update queued because `initBelt` formed (or re-formed) the belt.
pub static BELT_CHANGE_FORMED: Count = Count::new();
/// A belt client update queued by an item added or removed through the engine (`belt_mutated`).
pub static BELT_CHANGE_MUTATED: Count = Count::new();
/// Belt segments whose kinetic information a state write cleared (controllers or not).
pub static BELT_SEGMENT_RESETS: Count = Count::new();
/// Kinetic parts whose saved fields changed, as taken by the glue to publish.
pub static KINETIC_SAVED_TAKEN: Count = Count::new();
/// Columns marked unsaved by the engine, as taken by the glue.
pub static UNSAVED_COLUMNS_TAKEN: Count = Count::new();
/// Speed events handed to the glue (each one a speed write to its block entity).
pub static KINETIC_SPEED_EVENTS: Count = Count::new();

/// Counts the speed events among `events`.
pub fn count_speed_events(events: &[crate::kinetics::Event]) {
    let n = events
        .iter()
        .filter(|e| matches!(e, crate::kinetics::Event::Speed { .. }))
        .count();
    if n > 0 {
        KINETIC_SPEED_EVENTS.add(n as u64);
    }
}

/// Every counter with its report name.
pub fn all() -> [(&'static str, &'static Count); 30] {
    [
        ("engine.belt_change.dissolved", &BELT_CHANGE_DISSOLVED),
        ("engine.belt_change.segment", &BELT_CHANGE_SEGMENT),
        ("engine.belt_change.formed", &BELT_CHANGE_FORMED),
        ("engine.belt_change.mutated", &BELT_CHANGE_MUTATED),
        ("engine.belt_segment_resets", &BELT_SEGMENT_RESETS),
        ("engine.kinetic_saved_taken", &KINETIC_SAVED_TAKEN),
        ("engine.unsaved_columns_taken", &UNSAVED_COLUMNS_TAKEN),
        ("engine.kinetic_speed_events", &KINETIC_SPEED_EVENTS),
        ("engine.walk.entities", &WALK_ENTITIES),
        ("engine.walk.kinetic", &WALK_KINETIC),
        ("engine.walk.turns", &WALK_TURNS),
        ("engine.walk.ns.order", &WALK_NS_ORDER),
        ("engine.walk.ns.belt_init", &WALK_NS_BELT_INIT),
        ("engine.walk.ns.kinetic", &WALK_NS_KINETIC),
        ("engine.walk.ns.finish", &WALK_NS_FINISH),
        ("engine.sleep.basin", &SLEEP_BASIN),
        ("engine.sleep.drill", &SLEEP_DRILL),
        ("engine.sleep.saw", &SLEEP_SAW),
        ("engine.sleep.fan", &SLEEP_FAN),
        ("engine.sleep.millstone", &SLEEP_MILLSTONE),
        ("engine.sleep.ore_drill", &SLEEP_ORE_DRILL),
        ("engine.sleep.crusher", &SLEEP_CRUSHER),
        ("engine.sleep.diesel", &SLEEP_DIESEL),
        ("engine.diesel.outputs", &DIESEL_OUTPUTS),
        ("engine.sched.slept", &SCHED_SLEPT),
        ("engine.sched.woken", &SCHED_WOKEN),
        ("engine.sched.missed_wake", &SCHED_MISSED_WAKE),
        ("engine.sleep.other", &SLEEP_OTHER),
        ("engine.sleep.rechecks", &SLEEP_RECHECKS),
        ("engine.sleep.missed_wake", &SLEEP_MISSED_WAKE),
    ]
}

/// Turns the level's walk did itself for an idle machine and handed no host (`KUBACHE_SLEEP`),
/// by family: a basin between its lazy ticks, a drill or saw resting, a fan between searches, a
/// millstone without speed or input, and the rest.
pub static SLEEP_BASIN: Count = Count::new();
pub static SLEEP_DRILL: Count = Count::new();
pub static SLEEP_SAW: Count = Count::new();
pub static SLEEP_FAN: Count = Count::new();
pub static SLEEP_MILLSTONE: Count = Count::new();
pub static SLEEP_ORE_DRILL: Count = Count::new();
pub static SLEEP_CRUSHER: Count = Count::new();
/// Create: Diesel Generators' engines: turns by formula (the walk drained their tank itself), and
/// outputs published to the network (`reActivateSource`; an engine flickering on a trickle of
/// fuel counts each change, `diesel-design.md` §3.1).
pub static SLEEP_DIESEL: Count = Count::new();
pub static DIESEL_OUTPUTS: Count = Count::new();
/// S2: parts put to sleep out of the walk, woken back into it, and found asleep with work by the
/// audit (a missed wake: should stay 0).
pub static SCHED_SLEPT: Count = Count::new();
pub static SCHED_WOKEN: Count = Count::new();
pub static SCHED_MISSED_WAKE: Count = Count::new();
pub static SLEEP_OTHER: Count = Count::new();
/// Turns handed to a sleeping machine anyway, to look whether it slept through a change.
pub static SLEEP_RECHECKS: Count = Count::new();
/// Of those, the machines that had work: a wake-up event that never came. Must stay zero.
pub static SLEEP_MISSED_WAKE: Count = Count::new();

/// Whether the walk's timers ([`span`]) run: the glue's probe turns it on with
/// `KUBACHE_WALK_PROBE=1`. Off, a span is one relaxed load.
pub static TIMING: AtomicBool = AtomicBool::new(false);
/// Entities the level's block entity walk visited (these three count while [`TIMING`] is on).
pub static WALK_ENTITIES: Count = Count::new();
/// Of those, the kinetic ones (their base tick is due at their turn).
pub static WALK_KINETIC: Count = Count::new();
/// Turns the walk handed to the host.
pub static WALK_TURNS: Count = Count::new();
/// Nanoseconds in the walk's order and state lookups.
pub static WALK_NS_ORDER: Count = Count::new();
/// Nanoseconds in belt segments' `initBelt` checks.
pub static WALK_NS_BELT_INIT: Count = Count::new();
/// Nanoseconds in kinetic base ticks.
pub static WALK_NS_KINETIC: Count = Count::new();
/// Nanoseconds in the rest of a turn: breaks, wheels and the entity's own turn.
pub static WALK_NS_FINISH: Count = Count::new();

/// Adds the nanoseconds it lived to its count when dropped, if [`TIMING`] was on.
pub struct Span(Option<(&'static Count, Instant)>);

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((count, start)) = self.0 {
            count.add(start.elapsed().as_nanos() as u64);
        }
    }
}

/// One more of `count`, while [`TIMING`] is on.
#[inline]
pub fn tally(count: &'static Count) {
    if TIMING.load(Ordering::Relaxed) {
        count.add(1);
    }
}

/// A [`Span`] adding to `count`.
#[inline]
pub fn span(count: &'static Count) -> Span {
    Span(
        TIMING
            .load(Ordering::Relaxed)
            .then(|| (count, Instant::now())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_returns_the_count_and_zeroes_it() {
        let c = Count::new();
        c.add(3);
        c.add(2);
        assert_eq!(c.take(), 5);
        assert_eq!(c.take(), 0);
    }
}
