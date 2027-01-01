//! What other mods built into the same game tell Create of their blocks. The game sets the functions
//! before the mods load; without them Create goes by its own rules.

use std::sync::{OnceLock, RwLock};

use create_engine::burner::Burner;
use create_engine::ponder::live::Foreign;

use super::world;
use crate::platform::{Compound, Direction, LevelRef, ServerHost, Text};

/// What a harvester does with a dead crop that remembers what it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Withered {
    /// The block is no dead crop.
    No,
    /// It stays: nothing would grow here now.
    Leave,
    /// It is broken, and this block state is planted with one of the items that fall out.
    Replant(String),
}

type AskWithered = fn(dimension: &str, pos: [i32; 3], block: &str, crop: &str) -> Withered;

static WITHERED: OnceLock<AskWithered> = OnceLock::new();

/// Sets who knows dead crops: blocks with a property `crop`. The first call counts.
pub fn set_withered(ask: AskWithered) {
    let _ = WITHERED.set(ask);
}

pub(crate) fn withered(
    dimension: &str,
    pos: [i32; 3],
    block: &str,
    props: &[(String, String)],
) -> Withered {
    ask_withered(WITHERED.get().copied(), dimension, pos, block, props)
}

fn ask_withered(
    ask: Option<AskWithered>,
    dimension: &str,
    pos: [i32; 3],
    block: &str,
    props: &[(String, String)],
) -> Withered {
    let crop = props.iter().find(|(name, _)| name == "crop");
    match (ask, crop) {
        (Some(ask), Some((_, crop))) => ask(dimension, pos, block, crop),
        _ => Withered::No,
    }
}

/// A number that players set on a block of another mod with Create's value box and board, and
/// what goggles tell of that block. It is kept in the data of its block entity, on both sides.
#[derive(Clone, Copy)]
pub struct ForeignDial {
    pub block: &'static str,
    /// Where the box is on a block in this state (`a:block[facing=north]`): its centre, 0 to 1
    /// along each axis, and the side it is used from.
    pub slot: fn(state: &str) -> Option<([f64; 3], Direction)>,
    /// The key of the board's title.
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub read: fn(&Compound) -> i32,
    pub write: fn(&mut dyn ServerHost, LevelRef, [i32; 3], i32),
    /// The lines that goggles show; the first is the title. `now`: the game time.
    pub goggles: fn(&Compound, now: i64) -> Vec<Text>,
}

static DIALS: RwLock<Vec<ForeignDial>> = RwLock::new(Vec::new());

/// Gives blocks of other mods a value box. The first dial of a block counts.
pub fn add_dials(new: impl IntoIterator<Item = ForeignDial>) {
    if let Ok(mut dials) = DIALS.write() {
        dials.extend(new);
    }
}

/// The dial of the block with this id.
pub(crate) fn dial(block: &str) -> Option<ForeignDial> {
    let dials = DIALS.read().ok()?;
    dials.iter().find(|dial| dial.block == block).copied()
}

static SCENES: RwLock<Vec<Foreign>> = RwLock::new(Vec::new());

/// Gives items Ponder scenes, in this order and after Create's own.
pub fn add_scenes(new: impl IntoIterator<Item = Foreign>) {
    if let Ok(mut scenes) = SCENES.write() {
        scenes.extend(new);
    }
}

/// The scenes that other mods gave `item`.
pub(crate) fn scenes_of(item: &str) -> Vec<Foreign> {
    let Ok(scenes) = SCENES.read() else {
        return Vec::new();
    };
    let of = scenes.iter().filter(|scene| scene.items.contains(&item));
    of.copied().collect()
}

/// The fuel that a blaze burner has left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurnerFuel {
    /// Ticks of special fuel.
    pub special: i64,
    /// Ticks of normal fuel after it.
    pub normal: i64,
    /// A creative burner.
    pub endless: bool,
}

impl BurnerFuel {
    fn of(burner: &Burner) -> Self {
        let (special, normal) = burner.left();
        BurnerFuel {
            special,
            normal,
            endless: burner.creative.is_some(),
        }
    }
}

/// `None` if there is no burner.
pub fn burner_fuel(dimension: &str, p: [i32; 3]) -> Option<BurnerFuel> {
    let dim = world::known_level_index(dimension)?;
    world::with_world(|w| w.dims[dim].burners.get(&p).map(BurnerFuel::of)).flatten()
}

/// The burner at `p` burned for `ticks` ticks while its chunk was not there. Its block shows that
/// after the next tick of its level.
pub fn burn_burner(dimension: &str, p: [i32; 3], ticks: i64) {
    if let Some(dim) = world::known_level_index(dimension) {
        world::with_world(|w| w.burn_burner(dim, p, ticks));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::burner::Fuel;

    #[test]
    fn a_burner_tells_its_fuel() {
        let mut burner = Burner::default();
        let of = |special, normal, endless| BurnerFuel {
            special,
            normal,
            endless,
        };
        assert_eq!(BurnerFuel::of(&burner), of(0, 0, false));
        burner.try_fuel(Fuel::Special, 700, true);
        assert_eq!(BurnerFuel::of(&burner), of(700, 5000, false));
        burner.creative_fuel(create_engine::fan::Heat::Kindled);
        assert_eq!(BurnerFuel::of(&burner), of(0, 0, true));
    }

    fn dead_wheat(dimension: &str, pos: [i32; 3], block: &str, crop: &str) -> Withered {
        assert_eq!((dimension, pos, block), ("a:level", [1, 2, 3], "a:dead"));
        Withered::Replant(format!("a:{crop}"))
    }

    #[test]
    fn only_blocks_with_a_crop_are_asked_about() {
        let ask = |ask, props: &[(&str, &str)]| {
            let props: Vec<_> = props
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            ask_withered(ask, "a:level", [1, 2, 3], "a:dead", &props)
        };
        let props = [("age", "1"), ("crop", "wheat")];
        let wheat = Withered::Replant("a:wheat".to_owned());
        assert_eq!(ask(Some(dead_wheat), &props), wheat);
        assert_eq!(ask(Some(dead_wheat), &props[..1]), Withered::No);
        assert_eq!(ask(None, &props), Withered::No);
    }
}
