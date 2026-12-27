//! Pours: liquid cement (`ConcreteFluid`, the 16 `<color>_cement` world fluids). D6.
//!
//! Asphalt, its slab and stairs are plain blocks here: the addon's `speedFactor(1.25f)` is left
//! out on purpose (owner, 2026-12-24). A cement source with air below it falls instead of flowing: its
//! scheduled tick moves it a block down (`ConcreteFluid.tick`), and the moved source ticks again
//! as a placed fluid does. Here the tick is cancelled (`fluid_tick` only reads) and the move is
//! made by the level's tick that follows, with the same checks: the source moves after the
//! entities and block entities of that tick rather than inside the fluid ticks (a later fluid
//! tick of the same tick sees it where it was).
//!
//! Cement hardens (`ConcreteFluid.randomTick`): its source ticks randomly (`random_ticks` in its
//! world fluid), twice a draw as lava's does, and each time becomes the vanilla concrete of its
//! colour one time in 30, about 17 minutes on average at the default random tick speed.

use crate::glue::server::ServerLevel;
use crate::platform::{BlockKey, BlockPart, Flow, LevelWriteHost, RandomTickEvent, Registrar};
use std::sync::Mutex;
use std::sync::OnceLock;

/// `DyeColor.values()`, the cement colours in order.
pub(crate) const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// The colour of the cement fluid `id` (`createdieselgenerators:<color>_cement`); a flowing one
/// has none, as only the source is a `ConcreteFluid`.
pub(crate) fn cement_color(id: &str) -> Option<&'static str> {
    let name = id
        .strip_prefix("createdieselgenerators:")?
        .strip_suffix("_cement")?;
    COLORS.iter().copied().find(|c| *c == name)
}

/// `ConcreteFluid.randomTick`: `random.nextInt(30) == 0`.
pub(crate) const HARDENING_ODDS: i32 = 30;

/// The vanilla concrete of each colour, by [`COLORS`] order.
static CONCRETE: OnceLock<Vec<BlockKey>> = OnceLock::new();

struct Cement(usize);

#[crate::platform::sunrise_part]
impl BlockPart for Cement {
    /// `ConcreteFluid.randomTick`: one time in 30 the source becomes `<color>_concrete`. Only the
    /// source ticks randomly, so a flowing cement never hardens.
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let hardens = level
            .with_random(|r| r.next_int_bound(HARDENING_ODDS))
            .is_some_and(|roll| roll == 0);
        if hardens
            && let Some(key) = CONCRETE.get().and_then(|keys| keys.get(self.0))
            && let Some(concrete) = level.block_state_default(*key)
        {
            let pos = [event.pos.x, event.pos.y, event.pos.z];
            level.set_block(pos, concrete, crate::glue::server::update_all());
        }
        Flow::Continue
    }
}

pub(crate) fn register(r: &mut dyn Registrar) {
    let _ = CONCRETE.set(
        COLORS
            .iter()
            .map(|c| r.block_key(&format!("minecraft:{c}_concrete")))
            .collect(),
    );
    for (i, c) in COLORS.iter().enumerate() {
        let key = r.block_key(&format!("createdieselgenerators:{c}_cement"));
        r.block_part(key, Cement(i));
    }
}

/// The cement sources whose tick was cancelled to fall: dimension and cell.
static FALLING: Mutex<Vec<(String, [i32; 3])>> = Mutex::new(Vec::new());

/// `ConcreteFluid.tick`'s test: a cement source with air below falls rather than flows.
pub(crate) fn fluid_tick(
    level: &dyn crate::platform::LevelHost,
    event: &mut crate::platform::FluidTickEvent<'_>,
) {
    if cement_color(event.fluid).is_none() {
        return;
    }
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let states = level.block_states();
    let source = level
        .block_state(pos)
        .and_then(|s| s.fluid_state(&states))
        .is_some_and(|f| f.source);
    let below = [pos[0], pos[1] - 1, pos[2]];
    let air = level.block_state(below).and_then(|s| states.is_air(s)) == Some(true);
    if source && air {
        event.cancelled = true;
        FALLING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((event.dimension.key().id().to_owned(), pos));
    }
}

/// The falls cancelled ticks asked for in this level: the source set below
/// (`setBlockAndUpdate(pos.below(), state.createLegacyBlock())`), then air where it was.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let mine: Vec<[i32; 3]> = {
        let mut all = FALLING.lock().unwrap_or_else(|e| e.into_inner());
        if all.is_empty() {
            return;
        }
        let dim = lv.dimension.to_owned();
        let (mine, rest): (Vec<_>, Vec<_>) = all.drain(..).partition(|(d, _)| *d == dim);
        *all = rest;
        mine.into_iter().map(|(_, p)| p).collect()
    };
    let air = crate::glue::trains::default_state(&*lv.host, "minecraft:air");
    for pos in mine {
        let below = [pos[0], pos[1] - 1, pos[2]];
        let (Some(here), Some(under), Some(air)) =
            (lv.block_state(pos), lv.block_state(below), air)
        else {
            continue;
        };
        let is_air = lv.state_name(under).is_some_and(|n| {
            matches!(
                n.as_str(),
                "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
            )
        });
        let cement = lv
            .state_name(here)
            .is_some_and(|n| cement_color(n.split('[').next().unwrap_or(&n)).is_some());
        let source = lv
            .level
            .fluid_state(&*lv.host, pos)
            .is_some_and(|f| f.source);
        if !(is_air && cement && source) {
            continue;
        }
        lv.set_state(below, here, crate::glue::server::update_all());
        lv.set_state(pos, air, crate::glue::server::update_all());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cement_is_known_by_its_colour() {
        assert_eq!(
            cement_color("createdieselgenerators:white_cement"),
            Some("white")
        );
        assert_eq!(
            cement_color("createdieselgenerators:light_blue_cement"),
            Some("light_blue")
        );
        assert_eq!(
            cement_color("createdieselgenerators:flowing_white_cement"),
            None
        );
        assert_eq!(cement_color("createdieselgenerators:diesel"), None);
        assert_eq!(cement_color("minecraft:water"), None);
    }
}
