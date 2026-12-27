//! Switches for engine cuts that keep the results and only change the cost, so a bench can
//! compare both from one build.

use std::sync::OnceLock;

/// `KUBACHE_WALK_FIX` (on unless `=0`): the level's block entity walk skips work it can tell is
/// nothing ([`crate::world::BlockEntityTicks`]): a second read of a state it just read, the
/// lookups of water wheels and sequenced gearshifts when the level has none, a belt segment's
/// speed when it is not a controller, and a fresh allocation for each kinetic base tick.
pub fn walk_fix() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_WALK_FIX").map_or(true, |v| v != "0"))
}

/// `KUBACHE_SLEEP` (on unless `=0`): the level's block entity walk does itself what an idle
/// machine's turn would do, and hands the host no turn for it ([`crate::world::BlockEntityTicks`]):
/// a basin between its lazy ticks with nothing to hand out or tell, a drill or saw resting, a fan
/// between entity searches with nothing caught, a millstone without speed or with nothing in it.
/// The lines' tick asks the world only at the belt segments with a machine, funnel or tunnel
/// over them (BELT-02 candidate 2). The results are the same; only the cost changes.
/// `KUBACHE_SCHED` (`new` unless `=old`): S2, the level's block entity walk visits only the
/// awake. A shaft, cogwheel, gearbox, clutch, gearshift or chain drive whose base tick has
/// nothing to do sleeps until its part has work again (an attach, initialize, validation,
/// network update, reactivation or chain signal); the walk keeps the level's order.
pub fn sched_awake() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_SCHED").map_or(true, |v| v != "old"))
}

pub fn machine_sleep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_SLEEP").map_or(true, |v| v != "0"))
}
