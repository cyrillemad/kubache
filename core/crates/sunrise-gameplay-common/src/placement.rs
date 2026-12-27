//! Optional world policy supplied by the embedding game. Each predicate reads
//! its own logical side's current session, including on an integrated server.
use std::sync::OnceLock;
pub use sunrise_world::level::{Growth, GrowthAsk, IceNote, SkyAnswer, SkyAsk};

#[derive(Debug)]
pub struct Policy {
    /// Track cultivated plants by game-time deadlines on the server.
    pub algebraic_farm: bool,
    /// Decides how cultivated plants grow, live and die, if `algebraic_farm` tracks them. It runs
    /// in the middle of a tick and must not touch the world.
    pub growth: Option<fn(&GrowthAsk) -> Growth>,
    /// Decides whether it rains or snows in a place, freezes and thaws, on both sides; `None` for
    /// an answer leaves it to the biome. Asked in the middle of a tick or a frame: none of these
    /// three may touch the world.
    pub sky: Option<fn(&SkyAsk) -> Option<SkyAnswer>>,
    /// Hears of ice that came or went by `sky`: the dimension and the place.
    pub ice: Option<fn(&str, [i32; 3], IceNote)>,
    /// Whether the ice in a place may melt when `sky` thaws it.
    pub may_melt: Option<fn(&str, [i32; 3]) -> bool>,
    pub server_banned: fn(&str) -> bool,
    pub client_banned: fn(&str) -> bool,
    pub fire_spread: fn() -> bool,
    pub explosion_block_damage: fn() -> bool,
}

static POLICY: OnceLock<Policy> = OnceLock::new();

pub fn install(policy: Policy) {
    POLICY.set(policy).expect("world policy already installed");
}

pub fn algebraic_farm() -> bool {
    POLICY.get().is_some_and(|p| p.algebraic_farm)
}

pub fn growth() -> Option<fn(&GrowthAsk) -> Growth> {
    POLICY.get().filter(|p| p.algebraic_farm)?.growth
}

pub fn sky(ask: &SkyAsk) -> Option<SkyAnswer> {
    (POLICY.get()?.sky?)(ask)
}

pub fn note_ice(dimension: &str, pos: [i32; 3], note: IceNote) {
    if let Some(ice) = POLICY.get().and_then(|p| p.ice) {
        ice(dimension, pos, note);
    }
}

pub fn may_melt(dimension: &str, pos: [i32; 3]) -> bool {
    let may_melt = POLICY.get().and_then(|p| p.may_melt);
    may_melt.is_some_and(|may_melt| may_melt(dimension, pos))
}

pub fn fire_spread() -> bool {
    POLICY.get().is_none_or(|p| (p.fire_spread)())
}

pub fn explosion_block_damage() -> bool {
    POLICY.get().is_none_or(|p| (p.explosion_block_damage)())
}

pub fn server_banned(id: &str) -> bool {
    POLICY.get().is_some_and(|p| (p.server_banned)(id))
}

pub fn client_banned(id: &str) -> bool {
    POLICY.get().is_some_and(|p| (p.client_banned)(id))
}
