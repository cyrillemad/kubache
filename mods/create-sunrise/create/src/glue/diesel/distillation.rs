//! The distillation tower's glue (`create_engine::diesel::distillation`; `DistillationTankBlock`,
//! `DistillationTankBlockEntity`, `DistillationControllerItem`, `DistillationTankRenderer`,
//! Copyright (c) 2023 George VI, MIT).
//!
//! - **Recipes**: `createdieselgenerators:distillation`, read with the tags.
//! - **Level tick**: the blocks whose tower changed take `top`, `bottom`, `shape` and their
//!   texture group (the tower); bottoms read the heat under them; finished cycles sound;
//!   clients learn what changed. The still itself runs in the engine's walk.
//! - **Controller item** turns a Create fluid tank at least 3 high into a tower, its fluid kept
//!   in the bottom level; the wrench toggles a level's windows and, sneaking, turns a level back
//!   into fluid tanks.
//! - **Client**: the fluid in each level, the bottom level's four gauges with the cycle's
//!   progress, the bubbling while it works, the goggles.

use crate::glue::kinetics;
use crate::glue::server::{ServerLevel, UPDATE_CLIENTS};
use crate::glue::world::with_world;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockEntityPart, BlockPart, ClientHost, Compound, HostSide,
    Identifier, InteractionResult, ItemPart, ItemStack, ModelRef, OnChunkUnloadedEvent, PlayerRef,
    Registrar, SoundPlay, SoundSource, Tag, UseOnEvent,
};
use create_engine::Block;
use create_engine::basin::HeatReq;
use create_engine::diesel::Machine;
use create_engine::diesel::distillation::{self, Distillation, Recipe};
use create_engine::fan::Heat;
use create_engine::journal::Store;
use create_engine::tank::{Fluid, Multi, SavedTank, Tank};
use std::cell::RefCell;
use std::collections::HashMap;

/// The saved compound of a tower block: `Controller`, `Window`, `Uninitialized` and, for a
/// controller, `Contents` (its fluid, `Size`, `Window`).
pub const SAVED: &str = "DistillationTank";
pub const KEYS: &[&str] = &[SAVED];
/// What clients see of a tower block: `C` its level's controller; a controller adds `W` width,
/// `Win` windows, `B` bottom, `T` its fluid, `P` and `D` the cycle's time left and length, `F`
/// an output full, `At` the game time `P` was read.
pub const VIEW: &str = "DistillationView";
/// `CDGPartialModels.DISTILLATION_GAUGE`.
const GAUGE: &str = "createdieselgenerators:block/distillation_tank/gauge";
const ITEM: &str = "createdieselgenerators:distillation_controller";
/// `CDGConfig.DISTILLATION_MIN_HEIGHT`.
const MIN_HEIGHT: u8 = 3;

thread_local! {
    /// [`GAUGE`] resolved on the last bake.
    static RESOLVED: RefCell<Option<ModelRef>> = const { RefCell::new(None) };
    /// Each tower bottom the client knows: where it bubbles, whether it works, its sound.
    static CLIENT: RefCell<HashMap<[i32; 3], Bubbling>> = RefCell::new(HashMap::new());
}

#[derive(Default)]
struct Bubbling {
    at: [f64; 3],
    working: bool,
    sound: Option<crate::platform::SoundRef>,
}

/// A tower block's turn: its whole tick is the engine's ([`level_tick`] does the rest).
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let _ = (lv, pos);
}

// ---- recipes ----

/// The `DistillationRecipe`s of the data load, the hottest first.
pub(crate) fn read_recipes(host: &dyn crate::platform::ReloadContext) {
    use crate::glue::processing::recipes::{recipe_fluid, recipe_ingredient};
    let recipes = host
        .recipes_of_type(super::SERIALIZERS[0])
        .iter()
        .filter_map(|r| {
            let json = &*r.json;
            let (input, amount) = recipe_ingredient(host, json["ingredients"].get(0)?)?;
            let results = json["results"]
                .as_array()?
                .iter()
                .map(recipe_fluid)
                .collect::<Option<Vec<_>>>()?;
            Some(Recipe {
                id: r.id.clone(),
                input,
                amount,
                heat: HeatReq::read(json["heat_requirement"].as_str()),
                time: json["processing_time"].as_i64().unwrap_or(0) as i32,
                results,
            })
        })
        .collect();
    distillation::set_recipes(recipes);
    with_world(|w| {
        for d in w.dims.iter_mut() {
            d.diesel.distillation.recipes_changed();
        }
    });
}

// ---- server ----

fn is_tower(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.info(pos)
        .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsDistillationTank)
}

/// A neighbour of the tower block at `pos` (state `state`) changed (`neighborChanged`,
/// `updateShape` from below): its tower looks at itself again.
pub(crate) fn neighbor_changed(dim: usize, pos: [i32; 3], state: u32) {
    with_world(|w| {
        if w.table
            .get(state)
            .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsDistillationTank)
        {
            w.dims[dim].diesel.distillation.shape_changed(pos);
        }
    });
}

/// The towers' level tick.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let states = with_world(|w| w.dims[dim].diesel.distillation.take_states()).unwrap_or_default();
    for pos in states {
        set_states(lv, pos);
        crate::glue::persist::mark_pos_unsaved(dim, pos);
    }
    let mut checks =
        with_world(|w| std::mem::take(&mut w.dims[dim].diesel.distillation.heat_checks))
            .unwrap_or_default();
    checks.sort();
    checks.dedup();
    for c in checks {
        let Some(width) = with_world(|w| {
            let d = &w.dims[dim].diesel.distillation;
            d.levels
                .multis
                .get(&c)
                .filter(|_| d.is_bottom(c))
                .map(|m| m.width)
        })
        .flatten() else {
            continue;
        };
        // `getHeat`, `getNumberOfHeat`: the highest heat under the level, how many have it.
        let mut heats = Vec::new();
        for x in 0..i32::from(width) {
            for z in 0..i32::from(width) {
                let p = [c[0] + x, c[1], c[2] + z];
                heats.push(crate::glue::processing::basin::basin_heat(lv, p));
            }
        }
        let top = heats.iter().copied().max().unwrap_or(Heat::None);
        let count = heats.iter().filter(|h| **h == top).count() as u32;
        with_world(|w| w.dims[dim].diesel.distillation.heat_read(c, top, count));
    }
    let done = with_world(|w| std::mem::take(&mut w.dims[dim].diesel.distillation.done))
        .unwrap_or_default();
    for (c, width) in done {
        // `BREWING_STAND_BREW` and `FIRE_EXTINGUISH`, 0.05 and 0.5, at `offset(w/2, h/2, w/2)`.
        let half = i32::from(width / 2);
        let at = [c[0] + half, c[1], c[2] + half].map(f64::from);
        for id in [
            "minecraft:block.brewing_stand.brew",
            "minecraft:block.fire.extinguish",
        ] {
            lv.level
                .play_sound(&mut *lv.host, id, at, SoundSource::Blocks, 0.05, 0.5, None);
        }
        crate::glue::persist::mark_pos_unsaved(dim, c);
    }
    let mut views = with_world(|w| std::mem::take(&mut w.dims[dim].diesel.distillation.views))
        .unwrap_or_default();
    views.sort();
    views.dedup();
    let now = lv.game_time();
    for pos in views {
        if !lv.is_loaded(pos) {
            continue;
        }
        let Some(view) = with_world(|w| view(&w.dims[dim].diesel.distillation, pos, now)) else {
            continue;
        };
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            let data = Compound::from([(VIEW.into(), view)]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// What clients see of the tower block at `pos` ([`VIEW`]); an empty list off any level.
fn view(d: &Distillation, pos: [i32; 3], now: i64) -> Tag {
    let Some((c, m)) = d.levels.get(pos) else {
        return Tag::LongArray(Vec::new());
    };
    let mut v = Compound::from([("C".into(), Tag::IntArray(c.to_vec()))]);
    if c == pos {
        let s = d.stills.get(&c).cloned().unwrap_or_default();
        let fluid = m.tank.fluid.map(|f| (f, m.tank.amount));
        v.insert("W".into(), Tag::Int(i32::from(m.width)));
        v.insert("Win".into(), Tag::Byte(i8::from(m.window)));
        v.insert("B".into(), Tag::Byte(i8::from(d.is_bottom(c))));
        v.insert(
            "T".into(),
            Tag::Compound(crate::glue::fluids::fluid_tank_tag(fluid)),
        );
        v.insert("P".into(), Tag::Int(s.processing));
        v.insert("D".into(), Tag::Int(s.duration));
        v.insert("F".into(), Tag::Byte(i8::from(s.full)));
        v.insert("At".into(), Tag::Long(now));
    }
    Tag::Compound(v)
}

/// `updateVerticalMulti`, `setWindows`: the block's `top`, `bottom` and `shape`, and its texture
/// group its tower (`DistillationTankCTBehavior`); clients told, no neighbour updates.
fn set_states(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    if !lv.is_loaded(pos) || !is_tower(lv, pos) {
        return;
    }
    let Some((want, bottom)) =
        with_world(|w| w.dims[dim].diesel.distillation.block_state(pos)).flatten()
    else {
        return;
    };
    crate::glue::connection_group(lv, pos, Some(bottom));
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let flag = |b: bool| if b { "true" } else { "false" };
    let next = {
        let meta = crate::platform::HostBlockStates::block_states(&*lv.host);
        state
            .with(&meta, "top", flag(want.top))
            .and_then(|s| s.with(&meta, "bottom", flag(want.bottom)))
            .and_then(|s| s.with(&meta, "shape", want.shape.name()))
    };
    if let Ok(next) = next
        && next != state
    {
        lv.set_state(pos, next, UPDATE_CLIENTS);
    }
}

/// The wrench on a tower block: its level's windows (`onWrenched`, `toggleWindows`); sneaking,
/// the level back into Create's fluid tanks with its fluid, its controllers back to the player
/// outside creative (`onSneakWrenched`).
pub(crate) fn wrenched(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    sneaking: bool,
) -> bool {
    let dim = lv.dim;
    if !sneaking {
        with_world(|w| w.dims[dim].diesel.distillation.toggle_windows(pos));
        crate::glue::persist::mark_pos_unsaved(dim, pos);
        return true;
    }
    let Some((c, m)) = with_world(|w| {
        let d = &w.dims[dim].diesel.distillation;
        d.levels.get(pos).map(|(c, m)| (c, *m))
    })
    .flatten() else {
        return true;
    };
    let fluid = m.tank.fluid.filter(|_| m.tank.amount > 0);
    let Some(tank_state) = lv.host.block_state_id("create:fluid_tank") else {
        return true;
    };
    for x in 0..i32::from(m.width) {
        for z in 0..i32::from(m.width) {
            lv.set_state(
                [c[0] + x, c[1], c[2] + z],
                tank_state,
                crate::glue::server::update_all(),
            );
        }
    }
    // `WRENCH_REMOVE` (each sound at .25 and .75 times) at the level's middle, 2 and 1.
    let half = f64::from(m.width) / 2.0;
    let at = [
        f64::from(c[0]) + half,
        f64::from(c[1]) + 0.5,
        f64::from(c[2]) + half,
    ];
    for id in ["create:wrench_remove", "create:wrench_remove_compounded_1"] {
        lv.level
            .play_sound(&mut *lv.host, id, at, SoundSource::Blocks, 0.5, 0.75, None);
    }
    if let Some(f) = fluid {
        with_world(|w| {
            if let Some((_, t)) = w.tank(dim, c) {
                let mut tank = t.tank;
                tank.fill_amount(f, m.tank.amount, t.capacity());
                w.set_tank(dim, c, tank);
            }
        });
    }
    if !crate::glue::items::creative(&*lv.host, player)
        && let Some(stack) = stack_of(&*lv.host, u32::from(m.width) * u32::from(m.width))
    {
        crate::glue::items::give_back(&mut *lv.host, player, stack);
    }
    true
}

fn stack_of(host: &dyn crate::platform::Host, count: u32) -> Option<ItemStack> {
    let key = host.item_key(&Identifier::parse(ITEM).ok()?)?;
    ItemStack::new(key, count)
}

/// `DistillationControllerItem`.
struct ControllerItem;

#[crate::platform::sunrise_part]
impl ItemPart for ControllerItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let dimension = player.level(&*host)?.dimension().id(&*host)?.to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        convert(&mut lv, player, event)
    }
}

fn red_line(
    key: &str,
    english: &str,
    args: Vec<crate::platform::text::Text>,
) -> crate::platform::text::Text {
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some("red".to_owned());
    crate::platform::text::Text::translate_with_fallback(key.to_owned(), english, args)
        .with_style(style)
}

/// `DistillationControllerItem.useOn` on a Create fluid tank: a tank at least [`MIN_HEIGHT`]
/// high becomes a tower, one controller a block outside creative; its fluid fills the bottom
/// level.
fn convert(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    event: &UseOnEvent<'_>,
) -> Option<InteractionResult> {
    let dim = lv.dim;
    if !lv
        .info(event.pos)
        .is_some_and(|(b, _)| b == Block::FluidTank)
    {
        return None;
    }
    let (c, m) = with_world(|w| w.tank(dim, event.pos)).flatten()?;
    if m.height < MIN_HEIGHT {
        let line = red_line(
            "createdieselgenerators.actionbar.distillation_controller.too_short",
            "Distillation Tower too short! Minimum height: %s",
            vec![crate::platform::text::Text::literal(MIN_HEIGHT.to_string())],
        );
        let _ = player.action_bar(&mut *lv.host, line);
        return Some(InteractionResult::Fail);
    }
    let creative = crate::glue::items::creative(&*lv.host, player);
    let count = event.stack.count();
    let mut positions = Vec::new();
    with_world(|w| {
        for y in 0..i32::from(m.height) {
            for z in 0..i32::from(m.width) {
                for x in 0..i32::from(m.width) {
                    if positions.len() as u32 >= count && !creative {
                        break;
                    }
                    // `ConnectivityHandler.isConnected`: the same tank.
                    let p = [c[0] + x, c[1] + y, c[2] + z];
                    if w.tank(dim, p).map(|(cc, _)| cc) == Some(c) {
                        positions.push(p);
                    }
                }
            }
        }
    });
    let needed = u32::from(m.width) * u32::from(m.width) * u32::from(m.height);
    if !creative && needed > count {
        let line = red_line(
            "createdieselgenerators.actionbar.distillation_controller.not_enough",
            "Not enough Distillation Controllers!",
            Vec::new(),
        );
        let _ = player.action_bar(&mut *lv.host, line);
        return Some(InteractionResult::Fail);
    }
    let fluid = m.tank.fluid.filter(|_| m.tank.amount > 0);
    let state = lv
        .host
        .block_state_id("createdieselgenerators:distillation_tank")?;
    for p in &positions {
        lv.set_state(*p, state, crate::glue::server::update_all());
    }
    // `WRENCH_ROTATE` (the sound at .25 and 1.25 times) at the tank's middle, 2 and 1.
    let at = [
        f64::from(c[0]) + f64::from(m.width) / 2.0,
        f64::from(c[1]) + f64::from(m.height) / 2.0,
        f64::from(c[2]) + f64::from(m.width) / 2.0,
    ];
    lv.level.play_sound(
        &mut *lv.host,
        "create:wrench_rotate",
        at,
        SoundSource::Blocks,
        0.5,
        1.25,
        None,
    );
    if !creative {
        let _ = crate::glue::items::shrink_held(
            &mut *lv.host,
            player,
            event.hand,
            positions.len() as u32,
        );
    }
    if let Some(f) = fluid {
        with_world(|w| {
            let d = &mut w.dims[dim].diesel.distillation;
            if let Some((_, level)) = d.levels.get(c) {
                let mut t = level.tank;
                t.fill_amount(f, m.tank.amount, level.capacity());
                d.set_tank(c, t.fluid.map(|f| (f, t.amount)));
            }
        });
        crate::glue::persist::mark_pos_unsaved(dim, c);
    }
    Some(InteractionResult::Success)
}

// ---- saving ----

fn int_array(c: &Compound, key: &str) -> Option<[i32; 3]> {
    match c.get(&key.into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    }
}

fn flag(c: &Compound, key: &str) -> bool {
    matches!(c.get(&key.into()), Some(Tag::Byte(b)) if *b != 0)
}

fn int(c: &Compound, key: &str) -> i32 {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

/// `write` of a tower block, its controller's fluid as committed (`held`).
fn write(saved: &SavedTank, held: Option<(Fluid, u32)>) -> Compound {
    let part = saved.part;
    let mut c = Compound::from([
        ("Controller".into(), Tag::IntArray(part.controller.to_vec())),
        ("Window".into(), Tag::Byte(i8::from(part.window))),
        (
            "Uninitialized".into(),
            Tag::Byte(i8::from(part.update_connectivity)),
        ),
    ]);
    if let Some(m) = saved.multi {
        let mut contents = crate::glue::fluids::fluid_tank_tag(held);
        contents.insert("Size".into(), Tag::Int(i32::from(m.width)));
        contents.insert("Window".into(), Tag::Byte(i8::from(m.window)));
        c.insert("Contents".into(), Tag::Compound(contents));
    }
    Compound::from([(SAVED.into(), Tag::Compound(c))])
}

/// What [`write`] wrote, for the block at `pos`.
fn read(pos: [i32; 3], tag: &Compound) -> Option<SavedTank> {
    let Some(Tag::Compound(c)) = tag.get(&SAVED.into()) else {
        return None;
    };
    let part = create_engine::tank::Part {
        controller: int_array(c, "Controller").unwrap_or(pos),
        window: flag(c, "Window"),
        update_connectivity: flag(c, "Uninitialized"),
    };
    let multi = match c.get(&"Contents".into()) {
        Some(Tag::Compound(m)) => {
            let fluid = crate::glue::fluids::fluid_tank_of_tag(m);
            Some(Multi {
                tank: Tank {
                    fluid: fluid.map(|f| f.0),
                    amount: fluid.map_or(0, |f| f.1),
                },
                width: int(m, "Size").clamp(1, create_engine::tank::MAX_WIDTH) as u8,
                height: 1,
                window: flag(m, "Window"),
            })
        }
        _ => None,
    };
    Some(SavedTank { part, multi })
}

fn saved_of(w: &create_engine::world::CreateWorld, dim: usize, p: [i32; 3]) -> Option<Compound> {
    let saved = w.dims[dim].diesel.distillation.levels.saved(p)?;
    let held = saved.multi.and_then(|m| {
        let fluid = m.tank.fluid.map(|f| (f, m.tank.amount));
        w.committed_fluid(dim, Store::Diesel(Machine::Distillation), p, fluid)
    });
    Some(write(&saved, held))
}

pub(crate) fn live_fields(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(c) = saved_of(w, dim, pos) {
            for (k, v) in c {
                fields.insert(k, v);
            }
        }
    });
}

/// The tower blocks of column `chunk`, into its save.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    with_world(|w| {
        let mut here: Vec<[i32; 3]> = w.dims[dim]
            .diesel
            .distillation
            .levels
            .parts
            .keys()
            .filter(|p| [p[0] >> 4, p[2] >> 4] == chunk)
            .copied()
            .collect();
        here.sort();
        for p in here {
            if let Some(c) = saved_of(w, dim, p) {
                let entry = out.entry(p).or_default();
                for (k, v) in c {
                    entry.insert(k, v);
                }
            }
        }
    });
}

pub(crate) fn load_entity(dim: usize, pos: [i32; 3], tag: &Compound) {
    let Some(saved) = read(pos, tag) else {
        return;
    };
    with_world(|w| w.dims[dim].diesel.distillation.read(pos, saved));
}

// ---- client ----

pub(crate) fn register(r: &mut dyn Registrar) {
    let item = r.item_key(ITEM);
    r.item_part(item, ControllerItem);
    let Some(kind) = kinetics::kind() else {
        return;
    };
    if let Err(e) = r.block_entity_part(&kind, TowerEntity) {
        crate::create_log!(
            "[create] the distillation tower's block entity part was refused: {e:?}"
        );
    }
}

pub(crate) fn standalone_models(models: &mut Vec<String>) {
    models.push(GAUGE.to_owned());
}

pub(crate) fn models_baked(host: &dyn ClientHost) {
    let m = Identifier::parse(GAUGE)
        .ok()
        .and_then(|id| host.render_assets().model(&id).ok());
    RESOLVED.with_borrow_mut(|r| *r = m);
}

pub(crate) fn client_reset() {
    RESOLVED.with_borrow_mut(|r| *r = None);
    CLIENT.with_borrow_mut(HashMap::clear);
}

/// What a controller's [`VIEW`] says.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    controller: [i32; 3],
    width: u8,
    window: bool,
    bottom: bool,
    tank: Tank,
    processing: i32,
    duration: i32,
    full: bool,
    at: i64,
}

impl Shown {
    /// The controller at `pos`'s view in `nbt`; None for another block.
    fn of(pos: [i32; 3], nbt: &Compound) -> Option<Shown> {
        let Some(Tag::Compound(v)) = kinetics::synced(nbt, VIEW) else {
            return None;
        };
        let controller = int_array(v, "C")?;
        if controller != pos {
            return None;
        }
        let tank = match v.get(&"T".into()) {
            Some(Tag::Compound(t)) => crate::glue::fluids::fluid_tank_of_tag(t),
            _ => None,
        };
        Some(Shown {
            controller,
            width: int(v, "W").clamp(1, create_engine::tank::MAX_WIDTH) as u8,
            window: flag(v, "Win"),
            bottom: flag(v, "B"),
            tank: Tank {
                fluid: tank.map(|t| t.0),
                amount: tank.map_or(0, |t| t.1),
            },
            processing: match v.get(&"P".into()) {
                Some(Tag::Int(p)) => *p,
                _ => -1,
            },
            duration: int(v, "D"),
            full: flag(v, "F"),
            at: match v.get(&"At".into()) {
                Some(Tag::Long(t)) => *t,
                _ => 0,
            },
        })
    }

    /// Whether its still works (`isController() && isBottom() && processingTime > -1`).
    fn working(&self) -> bool {
        self.bottom && self.processing > -1
    }

    /// The cycle's progress at game time `now` (`(processingTime - partialTicks) / duration`):
    /// the time left counts down while no output is full.
    fn progress(&self, now: f64) -> f32 {
        if !self.working() || self.duration <= 0 {
            return 0.0;
        }
        let left = if self.full {
            f64::from(self.processing)
        } else {
            (f64::from(self.processing) - (now - self.at as f64)).max(0.0)
        };
        (left / f64::from(self.duration)).clamp(0.0, 1.0) as f32
    }
}

/// A working tower's bottom is drawn each frame (its gauges move).
pub(crate) fn animated(
    block: Block,
    pos: [i32; 3],
    entity: crate::platform::BlockEntityDataView<'_>,
) -> bool {
    block == Block::CreatedieselgeneratorsDistillationTank
        && Shown::of(pos, entity.nbt()).is_some_and(|s| s.working())
}

/// `tickClient`: a working tower bubbles (`DistillationSoundInstance`: the bubble column's
/// upward ambient, looping, 0.5 and 0.45) until it stops.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    CLIENT.with_borrow_mut(|c| {
        c.retain(|_, b| {
            if !b.working {
                if let Some(s) = b.sound.take() {
                    s.stop(&*host);
                }
                return false;
            }
            let stopped = b.sound.is_none_or(|s| {
                matches!(
                    s.state(&*host),
                    Some(crate::platform::SoundState::Stopped) | None
                )
            });
            if stopped {
                let play = SoundPlay::at(
                    "minecraft:block.bubble_column.upwards_ambient",
                    SoundSource::Blocks,
                    b.at,
                )
                .with_volume(0.5)
                .with_pitch(0.45)
                .looping(0);
                b.sound = host.play_local_sound(&play, 0);
            }
            true
        });
    });
}

/// The tower level the block at `pos` belongs to, and the bottom level of its tower.
fn looked_at(host: &dyn ClientHost, pos: [i32; 3]) -> Option<(Shown, Shown)> {
    let data = |p: [i32; 3]| {
        let level = host.level(host.dimension())?;
        host.block_entity(level, p)?.data(host)
    };
    let Some(Tag::Compound(v)) = data(pos)?.get(&VIEW.into()).cloned() else {
        return None;
    };
    let c = int_array(&v, "C")?;
    let s = Shown::of(c, &data(c)?)?;
    let mut bottom = s;
    while !bottom.bottom {
        let below = [
            bottom.controller[0],
            bottom.controller[1] - 1,
            bottom.controller[2],
        ];
        match data(below).and_then(|d| Shown::of(below, &d)) {
            Some(b) if b.width == s.width => bottom = b,
            _ => break,
        }
    }
    Some((s, bottom))
}

/// Whether the tower of the block at `pos` waits for room in an output (`addToTooltip`, from the
/// bottom level): the overlay's `distiller_full` hint, which it wraps to the font's widths.
pub(crate) fn output_full(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    looked_at(host, pos).is_some_and(|(_, bottom)| bottom.full && bottom.working())
}

/// The goggles on a tower block: its level's fluid (`containedFluidTooltip`).
pub(crate) fn goggle_tooltip(
    host: &dyn ClientHost,
    pos: [i32; 3],
    lines: &mut Vec<Vec<(String, u32)>>,
) {
    let Some((s, _)) = looked_at(host, pos) else {
        return;
    };
    lines.extend(create_engine::tank::tooltip(
        s.tank,
        Distillation::capacity(s.width),
        &crate::glue::interaction::ClientLang(host),
    ));
}

struct TowerEntity;

#[crate::platform::sunrise_part]
impl BlockPart for TowerEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for TowerEntity {
    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        let Some(pos) = event.subject.with_view(|v| v.position()) else {
            return;
        };
        let Some(s) = Shown::of(pos, event.tag) else {
            return;
        };
        // `getBlockPos().offset(width / 2, height / 2, width / 2)`, at its centre.
        let half = i32::from(s.width / 2);
        let at = [
            f64::from(pos[0] + half) + 0.5,
            f64::from(pos[1]) + 0.5,
            f64::from(pos[2] + half) + 0.5,
        ];
        CLIENT.with_borrow_mut(|c| {
            let b = c.entry(pos).or_default();
            b.at = at;
            b.working = s.working();
        });
    }

    fn on_chunk_unloaded(&self, host: HostSide, event: &mut OnChunkUnloadedEvent<'_>) {
        if let HostSide::Client(h) = host {
            CLIENT.with_borrow_mut(|c| {
                if let Some(b) = c.remove(&event.pos)
                    && let Some(s) = b.sound
                {
                    s.stop(&*h);
                }
            });
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let event = crate::glue::Submit::of(event);
        let Some((Block::CreatedieselgeneratorsDistillationTank, _)) =
            crate::glue::client_state(host, event.state)
        else {
            return;
        };
        let Some(s) = Shown::of(event.pos, event.entity.nbt()) else {
            return;
        };
        let now = event.draw.game_time() as f64 + f64::from(event.draw.partial());
        if s.bottom {
            draw_gauges(&mut *event.draw, s.width, s.progress(now));
        }
        let m = Multi {
            tank: s.tank,
            width: s.width,
            height: 1,
            window: s.window,
        };
        let (level, settled) = crate::glue::fluids::client::tank_level(
            event.pos,
            (m.width, m.height),
            0,
            create_engine::tank::fill_state(&m),
            event.draw.animation_time(),
        );
        crate::glue::fluids::client::draw_tank_fluid(&mut *event.draw, &m, level);
        if settled && !s.working() {
            event.draw.keep();
        }
    }
}

/// `renderAsBoiler`: a gauge on each side of the bottom level, its dial at
/// `-145 * progress + 90` degrees.
fn draw_gauges(draw: &mut dyn crate::platform::BlockEntityDrawContext, width: u8, progress: f32) {
    let Some(gauge) = RESOLVED.with_borrow(|r| *r) else {
        return;
    };
    let dial = crate::glue::states::partial("part_boiler_gauge_dial");
    let w = f32::from(width);
    // `Iterate.horizontalDirections` (south, west, north, east) and their `toYRot`.
    for y_rot in [0.0f32, 90.0, 180.0, 270.0] {
        draw.push();
        draw.translate([w / 2.0, 0.5, w / 2.0]);
        draw.rotate_about([0.0, 1.0, 0.0], y_rot, [0.0; 3]);
        draw.translate([-0.5, -0.5, -0.5]);
        draw.translate([w / 2.0 - 6.0 / 16.0, 0.0, 0.0]);
        let _ = draw.model(gauge, 0xFFFF_FFFF);
        if let Some(dial) = dial {
            draw.rotate_about(
                [1.0, 0.0, 0.0],
                -145.0 * progress + 90.0,
                [0.0, 6.0 / 16.0, 8.0 / 16.0],
            );
            crate::glue::states::draw_block(&mut *draw, dial, &[("facing", "south")]);
        }
        draw.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_tower_block_reads_back_as_it_was() {
        let mut d = Distillation::default();
        for x in 0..2 {
            for z in 0..2 {
                d.placed([x, 0, z]);
            }
        }
        d.set_tank([0, 0, 0], Some((Fluid::Water, 5000)));
        for p in [[0, 0, 0], [1, 0, 1]] {
            let saved = d.levels.saved(p).unwrap();
            let fluid = saved
                .multi
                .and_then(|m| m.tank.fluid.map(|f| (f, m.tank.amount)));
            let tag = write(&saved, fluid);
            assert_eq!(read(p, &tag), Some(saved), "{p:?}");
        }
        assert_eq!(read([0, 0, 0], &Compound::new()), None);
    }

    #[test]
    fn the_gauge_counts_down_unless_an_output_is_full() {
        let mut s = Shown {
            controller: [0; 3],
            width: 1,
            window: false,
            bottom: true,
            tank: Tank::default(),
            processing: 60,
            duration: 60,
            full: false,
            at: 100,
        };
        assert_eq!(s.progress(100.0), 1.0);
        assert_eq!(s.progress(130.0), 0.5);
        assert_eq!(s.progress(200.0), 0.0);
        s.full = true;
        assert_eq!(s.progress(130.0), 1.0);
        s.processing = -1;
        assert_eq!(s.progress(130.0), 0.0);
    }
}
