//! Create Ore Excavation's drilling machine (`createoreexcavation:drilling_machine`,
//! `DrillBlockEntity`): the rules are the engine's (`create_engine::ore_drill`). Its slots are the
//! queue, 0 to 15, which hoppers and funnels take from, and the head, 16. A player puts a head in
//! with a click (`ExcavatingBlockEntity.onClick`) and takes it back with an empty hand.
//!
//! The upper centre is the only machine. Its 17 casing blocks provide collision and forward
//! interactions without creating extra inventories or ticking block entities.

pub(super) mod structure;

use super::{recipes, stacks};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{ItemStack, PlayerRef};
use create_engine::kinetics::Dir;
use create_engine::ore_drill::{self, Context, HEAD, QUEUE, Recipe, SLOTS};
use create_engine::processing::Rng;
use std::collections::HashMap;

/// The front pipe enters the bottom layer. The rear funnel leaves the top layer.
/// Casing cells encode their controller even when two machines touch.
pub(crate) fn rim_candidate(p: [i32; 3], out: Dir, fluid: bool) -> Option<([i32; 3], Dir)> {
    let [x, y, z] = out.offset();
    if y != 0 {
        return None;
    }
    Some((
        [p[0] - x, p[1] + i32::from(fluid), p[2] - z],
        if fluid { out } else { out.opposite() },
    ))
}

pub(crate) fn rim_controller(
    lv: &ServerLevel<'_>,
    p: [i32; 3],
    out: Dir,
    fluid: bool,
) -> Option<[i32; 3]> {
    let (at, facing) = rim_candidate(p, out, fluid)?;
    if !lv.is_loaded(p) || !lv.is_loaded(at) {
        return None;
    }
    let (create_engine::Block::CreateoreexcavationDrillingStructure, info) = lv.info(p)? else {
        return None;
    };
    (ore_drill::controller_at(p, info.drill_cell) == at
        && lv.facing_of(at, create_engine::Block::CreateoreexcavationDrillingMachine)
            == Some(facing))
    .then_some(at)
}

/// The tag of the heads (`CreateOreExcavation.DRILL_TAG`).
pub const DRILLS: &str = "createoreexcavation:drills";

/// `ExcavatingBlockEntity.tick` at the drill's turn in the level's block-entity order.
pub(crate) fn ore_drill_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if !recipes::ready() {
        return;
    }
    let dim = lv.dim;
    let Some(mut drill) = with_world(|w| {
        let d = &w.dims[dim];
        if d.drill_deferred.contains(&pos) || d.drill_checks.contains(&pos) {
            return None;
        }
        d.ore_drills.get(&pos).cloned()
    })
    .flatten() else {
        return;
    };
    let Some(slots) = lv.slots(pos, SLOTS) else {
        return;
    };
    let host = &*lv.host;
    let mut queue: Vec<create_engine::processing::Slot> = slots[..QUEUE]
        .iter()
        .map(|s| stacks::slot_of(host, s))
        .collect();
    let head = slots[HEAD].as_ref().map(|s| stacks::id(host, s));
    // The structural pass already checked all nine supports. Pending/unloaded drills
    // never enter this turn, and a change to any support invalidates the coast.
    let ground = true;
    let chunk = [pos[0] >> 4, pos[2] >> 4];
    let vein = vein_of(lv, dim, pos, chunk);
    let speed = lv.speed(pos);
    let stress_now = with_world(|w| w.impact_setting(dim, pos)).unwrap_or(ore_drill::IDLE_STRESS);
    // `canExtract`: a recipe needing a fluid waits for its amount in the tank.
    let held = drill.tank;
    let fluid = |r: &Recipe| ore_drill::has_fluid(held, r);
    let context = Context {
        speed,
        vein: vein.as_deref(),
        head: head.as_deref(),
        queue_space: ore_drill::has_space(&queue),
        ground,
        fluid: &fluid,
    };
    let mut rng = Rng::new(lv.seed_at(pos));
    let Some(step) = recipes::with(|r| {
        ore_drill::tick(&mut drill, &r.ore_drilling, &context, stress_now, &mut rng)
    }) else {
        return;
    };
    // `lazyTick` (every 20 ticks) `notifyUpdate`: what the goggles show.
    if ore_drill::show_turn(lv.game_time(), pos) {
        let shown = shown_now(lv, pos, &drill, head.clone(), ground, speed);
        show(lv, pos, &shown);
    }
    // SIM-S1: its next turns, while nothing wakes it, are the engine's alone (`Coast`), for no
    // more turns than its vein is trusted for, so the vein's look comes when it would.
    drill.coast = None;
    if create_engine::switches::machine_sleep() && step.stress.is_none() && step.finished.is_none()
    {
        let left = VEINS.with_borrow(|v| v.get(&(dim, pos)).map_or(0, |e| e.1));
        drill.coast = recipes::with(|r| {
            ore_drill::coast_after(&drill, &r.ore_drilling, &context, stress_now, left)
        })
        .flatten();
        if drill.coast.is_some() {
            VEINS.with_borrow_mut(|v| {
                if let Some(e) = v.get_mut(&(dim, pos)) {
                    e.1 = 0;
                }
            });
        }
    }
    let changed = with_world(|w| {
        let d = &mut w.dims[dim];
        let changed = d.ore_drills.get(&pos) != Some(&drill);
        if let Some(stored) = d.ore_drills.get_mut(&pos) {
            *stored = drill;
        }
        if let Some(s) = step.stress {
            w.set_impact(dim, pos, s);
        }
        changed
    })
    .unwrap_or(false);
    if changed {
        with_world(|w| w.mark_unsaved(dim, pos));
    }
    let Some(finished) = step.finished else {
        return;
    };
    // `data.extract(1)`: the vein gives one cycle's worth; a vein run dry since the last look
    // gives nothing.
    if !crate::glue::ore_veins::extract(lv, chunk, 1) {
        VEINS.with_borrow_mut(|v| v.remove(&(dim, pos)));
        return;
    }
    // `onFinished`: the cycle's fluid leaves the tank.
    if finished.drain.is_some() {
        with_world(|w| {
            if let Some(o) = w.dims[dim].ore_drills.get_mut(&pos) {
                ore_drill::drain_cycle(&mut o.tank, finished.drain);
                w.fluid_store_changed(dim, pos);
            }
        });
    }
    let host = &*lv.host;
    ore_drill::enqueue(&mut queue, &finished.outputs, |i| stacks::limit(host, i));
    let changes: Vec<(usize, Option<ItemStack>)> = queue
        .iter()
        .enumerate()
        .filter(|(i, s)| stacks::slot_of(host, &slots[*i]) != **s)
        .map(|(i, s)| (i, stacks::from_slot(host, s)))
        .collect();
    if !changes.is_empty() && !lv.set_slots(pos, &changes) {
        crate::create_log!("[create] a drill's outputs were not queued");
    }
}

/// The key of what the drill shows its clients' goggles ([`ore_drill::Shown`]).
pub const SHOWN_KEY: &str = "OreDrillShown";

/// `notifyUpdate`: `shown` into the drill's block entity data, for its clients; written only when
/// it changed.
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3], s: &ore_drill::Shown) {
    let c = shown_tag(s);
    super::basin::set_shown(
        lv,
        pos,
        &[(SHOWN_KEY, Some(crate::platform::Tag::Compound(c)))],
    );
}

/// What the goggles show of the drills that coasted through their show turn
/// (`Dimension::drill_shows`, SIM-S1): the drill's turn is not the glue's then, and what it shows
/// is built as its turn would (its head, ground, speed, recipe, vein and the engine's progress
/// and tank), without the rest of its turn. Clients also need the head without goggles.
pub(crate) fn coasted_shows(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due = with_world(|w| std::mem::take(&mut w.dims[dim].drill_shows)).unwrap_or_default();
    if due.is_empty() {
        return;
    }
    for pos in due {
        refresh_head(lv, pos);
    }
}
fn refresh_head(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    // The casing check is event-driven, including while the display is refreshed.
    let Some((drill, ground)) = with_world(|w| {
        let d = &w.dims[dim];
        let ground = !d.drill_deferred.contains(&pos) && !d.drill_checks.contains(&pos);
        Some((d.ore_drills.get(&pos)?.clone(), ground))
    })
    .flatten() else {
        return;
    };
    let head = lv.slot(pos, HEAD).map(|s| stacks::id(&*lv.host, &s));
    let shown = shown_now(lv, pos, &drill, head, ground, lv.speed(pos));
    show(lv, pos, &shown);
}

/// What the goggles show of `drill` at `pos` (`ExcavatingBlockEntity`'s client data), its head
/// `head`, standing on `ground`, turning at `speed`.
fn shown_now(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    drill: &ore_drill::Drill,
    head: Option<String>,
    ground: bool,
    speed: f32,
) -> ore_drill::Shown {
    let current = drill.recipe.as_deref().and_then(|id| {
        recipes::with(|r| r.ore_drilling.iter().find(|r| r.id == id).cloned()).flatten()
    });
    let found = crate::glue::ore_veins::vein_at(lv, [pos[0] >> 4, pos[2] >> 4]);
    ore_drill::Shown {
        state: ore_drill::state(found.as_ref().map(|v| v.left), current.is_some()),
        vein: found.as_ref().map(|v| v.name_key.clone()),
        left: found.as_ref().map_or(0, |v| ore_drill::remaining(v.left)),
        progress: current.as_ref().map(|r| (drill.progress, r.ticks)),
        bad_drill: current.as_ref().is_some_and(|r| !r.takes(head.as_deref())),
        no_fluid: current
            .as_ref()
            .is_some_and(|r| !ore_drill::has_fluid(drill.tank, r)),
        head,
        turning: speed.abs() >= create_engine::gauge::MEDIUM_SPEED,
        ground,
        tank: drill.tank,
    }
}

/// The compound [`show`] writes under [`SHOWN_KEY`].
fn shown_tag(s: &ore_drill::Shown) -> crate::platform::Compound {
    use crate::platform::{Compound, Tag};
    let mut c = Compound::new();
    c.insert("State".into(), Tag::Byte(s.state.byte()));
    if let Some(v) = &s.vein {
        c.insert("Vein".into(), Tag::String(v.as_str().into()));
    }
    c.insert("Left".into(), Tag::Long(s.left));
    if let Some((progress, ticks)) = s.progress {
        // Whole ticks, as the addon counts them: a fraction would rewrite it at every look.
        c.insert("Progress".into(), Tag::Int(progress as i32));
        c.insert("Ticks".into(), Tag::Int(ticks));
    }
    if let Some(h) = &s.head {
        c.insert("Head".into(), Tag::String(h.as_str().into()));
    }
    let flags = [s.bad_drill, s.no_fluid, s.turning, s.ground]
        .iter()
        .enumerate()
        .fold(0i8, |f, (i, b)| f | (i8::from(*b) << i));
    c.insert("Flags".into(), Tag::Byte(flags));
    c.insert(
        "Tank".into(),
        Tag::Compound(crate::glue::fluids::fluid_tank_tag(s.tank)),
    );
    c
}

/// What the drill whose block entity data is `data` shows ([`show`]); none before its first
/// update.
pub(crate) fn shown(data: &crate::platform::Compound) -> Option<ore_drill::Shown> {
    use crate::platform::Tag;
    let Some(Tag::Compound(c)) = data.get(&SHOWN_KEY.into()) else {
        return None;
    };
    let get = |k: &str| c.get(&k.into());
    let int = |k: &str| match get(k) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    };
    let string = |k: &str| match get(k) {
        Some(Tag::String(v)) => Some(v.to_string_lossy()),
        _ => None,
    };
    let flags = match get("Flags") {
        Some(Tag::Byte(f)) => *f,
        _ => 0,
    };
    let flag = |i: u8| flags & (1 << i) != 0;
    Some(ore_drill::Shown {
        state: match get("State") {
            Some(Tag::Byte(b)) => ore_drill::State::of_byte(*b),
            _ => ore_drill::State::NoError,
        },
        vein: string("Vein"),
        left: match get("Left") {
            Some(Tag::Long(v)) => *v,
            _ => 0,
        },
        progress: int("Progress")
            .zip(int("Ticks"))
            .map(|(p, t)| (p as f32, t)),
        head: string("Head"),
        bad_drill: flag(0),
        no_fluid: flag(1),
        turning: flag(2),
        ground: flag(3),
        tank: match get("Tank") {
            Some(Tag::Compound(t)) => crate::glue::fluids::fluid_tank_of_tag(t),
            _ => None,
        },
    })
}

/// The goggles' lines for the drill at `pos` on a client (`ExcavatingBlockEntityImpl
/// .addToGoggleTooltip`), from what it shows ([`shown`]); `hint` cuts Create's speed hint into
/// lines. Asked by the goggles' overlay, which has the font that cutting needs.
pub(crate) fn goggle_lines(
    host: &dyn crate::platform::ClientHost,
    pos: [i32; 3],
    hint: &dyn Fn(&str) -> Vec<Vec<(String, u32)>>,
) -> Vec<Vec<(String, u32)>> {
    let Some(s) = host
        .level(host.dimension())
        .and_then(|l| host.block_entity(l, pos))
        .and_then(|e| e.data(host))
        .as_ref()
        .and_then(shown)
    else {
        return Vec::new();
    };
    ore_drill::goggle_lines(&s, &crate::glue::interaction::ClientLang(host), hint)
}

/// How many of the drill's turns a looked-up vein is trusted for before it is asked again.
const VEIN_TURNS: u32 = 100;

/// The vein each drill (dimension, position) last saw (its type id, `None` for none or run dry)
/// and the turns left before the next look.
type SeenVeins = HashMap<(usize, [i32; 3]), (Option<String>, u32)>;

thread_local! {
    /// What each drill last saw: the vein of a chunk changes only as it runs dry.
    static VEINS: std::cell::RefCell<SeenVeins> = Default::default();
}

/// The vein under the drill at `pos` it can extract from (`OreData.canExtract`), looked up every
/// [`VEIN_TURNS`] turns.
fn vein_of(lv: &mut ServerLevel<'_>, dim: usize, pos: [i32; 3], chunk: [i32; 2]) -> Option<String> {
    if let Some(v) = VEINS.with_borrow_mut(|v| {
        let e = v.get_mut(&(dim, pos))?;
        e.1 = e.1.checked_sub(1)?;
        Some(e.0.clone())
    }) {
        return v;
    }
    use create_engine::ore_veins::Left;
    let id = crate::glue::ore_veins::vein_at(lv, chunk)
        .filter(|v| !matches!(v.left, Left::Depleted))
        .map(|v| v.id);
    VEINS.with_borrow_mut(|v| v.insert((dim, pos), (id.clone(), VEIN_TURNS)));
    id
}

/// `ExcavatingBlockEntity.onClick`: a head (an item of `#createoreexcavation:drills`) goes into an
/// empty head slot; an empty hand takes the head back. True when the click was the drill's.
pub fn use_ore_drill(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    stack: Option<&ItemStack>,
) -> bool {
    match (lv.slot(pos, HEAD), stack) {
        (Some(_), Some(_)) => false,
        (Some(head), None) => {
            if lv.give(player, head) && !lv.set_slots(pos, &[(HEAD, None)]) {
                crate::create_log!("[create] a drill head was given but not cleared");
            }
            refresh_head(lv, pos);
            true
        }
        (None, Some(stack)) => {
            let id = stacks::id(&*lv.host, stack);
            if !crate::glue::logistics::items::in_tag(&*lv.host, &id, DRILLS) {
                return false;
            }
            // `item.split(1)`.
            let mut one = stack.clone();
            if one.set_count(1).is_err() {
                return true;
            }
            if (lv.creative(player) || lv.take_held(player, 1))
                && !lv.set_slots(pos, &[(HEAD, Some(one))])
            {
                crate::create_log!("[create] a drill head was taken but not put in");
            }
            refresh_head(lv, pos);
            true
        }
        (None, None) => false,
    }
}

/// The drilling recipes of the data in force (`createoreexcavation:drilling`), their heads' tags
/// read into items.
pub fn read_recipes(host: &dyn crate::platform::ReloadContext) -> Vec<Recipe> {
    host.recipes_of_type(RECIPE_TYPE)
        .iter()
        .filter_map(|r| {
            let json = &*r.json;
            let drill = match &json["drill"] {
                v if v.is_null() => Vec::new(),
                v => recipes::ingredient(host, v)?,
            };
            let output = json["output"]
                .as_array()?
                .iter()
                .map(|o| recipes::output(host, o))
                .collect::<Option<Vec<_>>>()?;
            let fluid = match &json["fluid"] {
                v if v.is_null() => None,
                v => Some(fluid_ingredient(host, v)?),
            };
            Some(Recipe {
                id: r.id.clone(),
                vein: json["veinId"].as_str()?.to_owned(),
                drill,
                priority: json["priority"].as_i64().unwrap_or(0) as i32,
                ticks: json["ticks"].as_i64()? as i32,
                stress: json["stress"].as_f64()? as f32,
                fluid,
                output,
            })
        })
        .collect()
}

/// The addon's fluid ingredient (`FluidIngredient` with its amount: `{"amount", "ingredient":
/// {"fluid"}}`) as Create's sized one.
fn fluid_ingredient(
    host: &dyn crate::platform::ReloadContext,
    v: &crate::platform::serde_json::Value,
) -> Option<(create_engine::tank::Ingredient, u32)> {
    let mut sized = v["ingredient"].as_object()?.clone();
    sized.insert("amount".into(), v["amount"].clone());
    recipes::recipe_ingredient(host, &crate::platform::serde_json::Value::Object(sized))
}

/// The addon's recipe types, each a raw serializer of the same id: the drilling machine's, and
/// the fluid extractor's, so the addon's data loads (the veins' is `ore_veins`').
pub const RECIPE_TYPE: &str = "createoreexcavation:drilling";
pub const SERIALIZERS: [&str; 2] = [
    "createoreexcavation:drilling",
    "createoreexcavation:extracting",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_pipe_and_rear_output_reach_the_same_controller() {
        for d in [Dir::North, Dir::South, Dir::West, Dir::East] {
            let [x, _, z] = d.offset();
            let controller = Some(([15, 64, -16], d));
            assert_eq!(rim_candidate([15 + x, 63, -16 + z], d, true), controller);
            assert_eq!(
                rim_candidate([15 - x, 64, -16 - z], d.opposite(), false),
                controller
            );
        }
        assert_eq!(rim_candidate([0; 3], Dir::Up, true), None);
    }

    #[test]
    fn what_the_goggles_show_reaches_the_client_whole() {
        let sent = ore_drill::Shown {
            state: ore_drill::State::NoRecipe,
            vein: Some("item.minecraft.raw_iron".into()),
            left: 17_999,
            progress: Some((150.0, 600)),
            head: Some("createoreexcavation:drill".into()),
            bad_drill: true,
            no_fluid: false,
            turning: true,
            ground: true,
            tank: Some((create_engine::tank::Fluid::Lava, 3000)),
        };
        let mut data = crate::platform::Compound::new();
        assert_eq!(shown(&data), None);
        data.insert(
            SHOWN_KEY.into(),
            crate::platform::Tag::Compound(shown_tag(&sent)),
        );
        assert_eq!(shown(&data), Some(sent.clone()));
        let none = ore_drill::Shown::default();
        data.insert(
            SHOWN_KEY.into(),
            crate::platform::Tag::Compound(shown_tag(&none)),
        );
        assert_eq!(shown(&data), Some(none));
    }
}
