//! The burner's glue (`create_engine::diesel::burner`; `BurnerBlock`, `BurnerBlockEntity`,
//! `BurnerRenderer`, Copyright (c) 2023 George VI, MIT).
//!
//! - **Turn.** The engine takes the burner's whole tick in the walk; its turn here only does what
//!   that tick does in the world ([`turn`]): sets the block state's `blaze` (heat level) and
//!   `lit` with `setBlockAndUpdate` (the basin, the tower and the boiler above read it), tells
//!   comparators of a new `redstoneOutput`, plays the ignition and extinguishing sounds, and
//!   tells its clients what they draw from.
//! - **Power.** Kubache: set by hand on a value box (`interaction::values`), not by the shaft nor
//!   by redstone. A burner saved with a redstone signal gets the top of the scale once ([`read`]),
//!   so what it heated stays superheated.
//! - **Heaters.** The basin and the tower read the burner's `blaze` as a blaze burner's (Create's
//!   `BasinBlockEntity.getHeatLevelOf`); the boiler asks [`boiler_heat`] (`BoilerHeater`).
//! - **Clients.** `BurnerRenderer`: the shaft turns as a shaft, and the two small gauge dials
//!   swing with the valve (`lerp(valve, -45, 45)`, over the whole scale). `tickAudio`'s fire
//!   sound and particles come from the same valve.

use crate::glue::kinetics;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    AnalogOutputEvent, BlockEntityDataReceivedEvent, BlockEntityDrawContext, BlockEntityPart,
    BlockPart, ClientHost, Compound, EntityInsideEvent, HasAnalogOutputEvent, HostSide, Identifier,
    LevelHost, ModelRef, OnChunkUnloadedEvent, ParticleKey, ParticleOptions, Registrar, SoundPlay,
    SoundSource, Tag,
};
use create_engine::Block;
use create_engine::client::Model;
use create_engine::diesel::Machine;
use create_engine::diesel::burner::{self, Burner};
use create_engine::fan::Heat;
use create_engine::fluids::Cell;
use create_engine::journal::Store;
use create_engine::kinetics::{Axis, Dir};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

// The saved fields (`BurnerBlockEntity.write`).
const VALVE: &str = "ValveState";
const HEAT: &str = "Heat";
const TICK: &str = "Tick";
const TANK: &str = "FluidContent";
const POWER: &str = "RedstonePower";
const OUTPUT: &str = "RedstoneOutput";

/// The keys the burner saves.
pub(crate) const KEYS: &[&str] = &[VALVE, HEAT, TICK, TANK, POWER, OUTPUT];

/// What the burner's clients draw from: `[valve, multiplier]` (0 multiplier: no fuel it can
/// burn).
pub const VIEW: &str = "BurnerView";

/// `CDGPartialModels.SMALL_GAUGE_DIAL`.
const DIAL: &str = "createdieselgenerators:block/basin_lid/gauge_dial";

/// The pipes reach its tank from every side but its top (`registerCapabilities`:
/// `context != Direction.UP`).
pub(crate) fn cell() -> Cell {
    Cell::Ports(0x3F & !Dir::Up.bit())
}

thread_local! {
    /// Each burner the client knows: what it draws and hears from.
    static CLIENT: RefCell<HashMap<[i32; 3], Shown>> = RefCell::new(HashMap::new());
    /// [`DIAL`] resolved on the last bake.
    static RESOLVED: RefCell<Option<ModelRef>> = const { RefCell::new(None) };
    /// Entities in a burner this tick, hurt in the level tick when it is lit.
    static INSIDE: RefCell<Vec<(usize, [i32; 3], u32)>> = const { RefCell::new(Vec::new()) };
}

static SMOKE: OnceLock<ParticleKey> = OnceLock::new();
static LARGE_SMOKE: OnceLock<ParticleKey> = OnceLock::new();
static FLAME: OnceLock<ParticleKey> = OnceLock::new();
static SOUL_FLAME: OnceLock<ParticleKey> = OnceLock::new();
static COSY_SMOKE: OnceLock<ParticleKey> = OnceLock::new();

/// A burner's turn the engine found work for: what its tick does in the world.
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((fx, heat, view)) = with_world(|w| {
        let b = w.dims[dim].diesel.burners.get_mut(&pos)?;
        let fx = b.take_effects();
        Some((fx, b.heat, [b.valve, b.multiplier]))
    })
    .flatten() else {
        return;
    };
    if fx.state {
        set_state(lv, pos, heat);
    }
    if fx.output {
        lv.update_output_signal(pos);
    }
    if fx.flint {
        // `FLINTANDSTEEL_USE`, 1.5, `nextFloat() * 0.4 + 0.7`.
        sound(lv, pos, "minecraft:item.flintandsteel.use", 1.5);
    }
    if fx.extinguish {
        sound(lv, pos, "minecraft:block.fire.extinguish", 0.3);
    }
    if fx.clients || fx.state {
        tell_clients(lv, pos, view);
    }
}

/// `setBlockAndUpdate` with the heat's level and `lit` (`heat > 0`), when its state differs.
fn set_state(lv: &mut ServerLevel<'_>, pos: [i32; 3], heat: f32) {
    let dim = lv.dim;
    let want = (burner::heat_level(heat), heat > 0.0);
    if let Some(state) = lv.block_state(pos) {
        let next = {
            let facts = crate::platform::HostBlockStates::block_states(&*lv.host);
            state
                .with(&facts, "blaze", heat_name(want.0))
                .and_then(|s| s.with(&facts, "lit", if want.1 { "true" } else { "false" }))
        };
        if let Ok(next) = next
            && next != state
        {
            lv.set_state(pos, next, crate::glue::server::update_all());
        }
    }
    with_world(|w| {
        if let Some(b) = w.dims[dim].diesel.burners.get_mut(&pos) {
            b.shown = Some(want);
        }
    });
}

/// `BlazeBurnerBlock.HeatLevel`'s name.
fn heat_name(h: Heat) -> &'static str {
    match h {
        Heat::None => "none",
        Heat::Smouldering => "smouldering",
        Heat::Fading => "fading",
        Heat::Kindled => "kindled",
        Heat::Seething => "seething",
    }
}

/// A block sound at the burner, its pitch `nextFloat() * 0.4 + 0.7` from the level's random.
fn sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], id: &str, volume: f32) {
    let pitch = lv
        .level
        .with_random(&mut *lv.host, |r| r.next_float())
        .map_or(0.9, |f| f * 0.4 + 0.7);
    let at = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        id,
        at,
        SoundSource::Blocks,
        volume,
        pitch,
        None,
    );
}

/// Tells the burner's clients its valve and multiplier.
fn tell_clients(lv: &mut ServerLevel<'_>, pos: [i32; 3], view: [f32; 2]) {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let v = view.iter().map(|f| Tag::Float(f.to_bits())).collect();
    let data = Compound::from([(VIEW.into(), Tag::List(v))]);
    let _ = entity.merge_data(&mut *lv.host, data);
}

/// `BoilerHeater` of the burner at `pos` (`CDGBlocks`): None when no burner keeps state there.
pub(crate) fn boiler_heat(dim: usize, pos: [i32; 3]) -> Option<i32> {
    with_world(|w| {
        w.dims[dim]
            .diesel
            .burners
            .get(&pos)
            .and_then(Burner::boiler_heat)
    })
    .flatten()
}

/// The burners' level tick: entities inside a lit burner hurt.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    hurt_inside(lv);
}

/// `write`: the burner's fields, its tank as a host transaction last committed it.
fn write(
    w: &create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    b: &Burner,
    out: &mut Compound,
) {
    out.insert(VALVE.into(), Tag::Float(b.valve.to_bits()));
    out.insert(HEAT.into(), Tag::Float(b.heat.to_bits()));
    out.insert(TICK.into(), Tag::Int(b.tick));
    let held = w.committed_fluid(dim, Store::Diesel(Machine::Burner), pos, b.tank);
    out.insert(
        TANK.into(),
        Tag::Compound(crate::glue::fluids::fluid_tank_tag(held)),
    );
    // Always none: [`read`] takes an older save's signal over into the valve once.
    out.insert(POWER.into(), Tag::Int(0));
    out.insert(OUTPUT.into(), Tag::Byte(b.output as i8));
}

/// The live fields of the burner at `pos`.
pub(crate) fn live_fields(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(b) = w.dims[dim].diesel.burners.get(&pos) {
            write(w, dim, pos, b, fields);
        }
    });
}

/// The burners of column `chunk`, into its save.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    with_world(|w| {
        for (p, b) in w.dims[dim].diesel.burners.iter() {
            if [p[0] >> 4, p[2] >> 4] == chunk {
                write(w, dim, *p, b, out.entry(*p).or_default());
            }
        }
    });
}

/// `read`: what [`write`] wrote. The block state is looked at again in its first turn.
pub(crate) fn load_entity(dim: usize, pos: [i32; 3], tag: &Compound) {
    let Some(b) = read(tag) else {
        return;
    };
    with_world(|w| {
        w.dims[dim].diesel.burners.insert(pos, b);
    });
}

/// The burner [`write`] wrote into `tag`; None when it holds none of its keys.
fn read(tag: &Compound) -> Option<Burner> {
    if !KEYS.iter().any(|k| tag.get(&(*k).into()).is_some()) {
        return None;
    }
    let float = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Float(v)) => f32::from_bits(*v),
        _ => 0.0,
    };
    let int = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => 0,
    };
    let mut b = Burner::default();
    let top = burner::POWER_MAX as f32 / 10.0;
    // A burner a redstone signal held open (`4 × power`, superheated with any fuel) keeps its
    // heat: the top of the scale.
    b.valve = if int(POWER) > 0 {
        top
    } else {
        crate::glue::finite_f32(float(VALVE)).clamp(0.0, top)
    };
    b.heat = float(HEAT);
    b.tick = int(TICK);
    b.tank = match tag.get(&TANK.into()) {
        Some(Tag::Compound(c)) => crate::glue::fluids::fluid_tank_of_tag(c),
        _ => None,
    };
    b.output = int(OUTPUT);
    Some(b)
}

/// The burner's analog output (`getAnalogOutputSignal`: `redstoneOutput`).
fn analog(dim: usize, pos: [i32; 3]) -> i32 {
    crate::glue::world::try_with_world(|w| w.dims[dim].diesel.burners.get(&pos).map(|b| b.output))
        .flatten()
        .unwrap_or(0)
}

/// Registers the burner's block part (comparators, `entityInside`) and its drawing and listening
/// part on the kinetic block entity.
pub(crate) fn register(r: &mut dyn Registrar) {
    let _ = SMOKE.set(r.particle_key("minecraft:smoke"));
    let _ = LARGE_SMOKE.set(r.particle_key("minecraft:large_smoke"));
    let _ = FLAME.set(r.particle_key("minecraft:flame"));
    let _ = SOUL_FLAME.set(r.particle_key("minecraft:soul_fire_flame"));
    let _ = COSY_SMOKE.set(r.particle_key("minecraft:campfire_cosy_smoke"));
    r.block_part(
        crate::glue::states::key(Block::CreatedieselgeneratorsBurner),
        BurnerBlock,
    );
    let Some(kind) = kinetics::kind() else {
        return;
    };
    if let Err(e) = r.block_entity_part(&kind, BurnerEntity) {
        crate::create_log!("[create] the burner's block entity part was refused: {e:?}");
    }
}

/// The model to bake ([`DIAL`]).
pub(crate) fn standalone_models(models: &mut Vec<String>) {
    models.push(DIAL.to_owned());
}

pub(crate) fn models_baked(host: &dyn ClientHost) {
    let m = Identifier::parse(DIAL)
        .ok()
        .and_then(|id| host.render_assets().model(&id).ok());
    RESOLVED.with_borrow_mut(|r| *r = m);
}

pub(crate) fn client_reset() {
    RESOLVED.with_borrow_mut(|r| *r = None);
    CLIENT.with_borrow_mut(HashMap::clear);
}

/// A burner on a turning shaft is drawn each frame (its shaft, its dials).
pub(crate) fn animated(block: Block, entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    block == Block::CreatedieselgeneratorsBurner && kinetics::speeds_of(entity.nbt())[0] != 0.0
}

struct BurnerBlock;

#[crate::platform::sunrise_part]
impl BlockPart for BurnerBlock {
    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut AnalogOutputEvent,
    ) {
        let Some(dim) = crate::glue::world::level_index(event.dimension.key().id()) else {
            return;
        };
        event.output = analog(dim, [event.pos.x, event.pos.y, event.pos.z]);
    }

    /// `BurnerBlock.entityInside`: a living entity in a lit burner takes 1 campfire damage.
    fn entity_inside(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut EntityInsideEvent<'_>,
    ) {
        if event.kind == "minecraft:item" || event.kind.ends_with("arrow") {
            return;
        }
        let Some(dim) = crate::glue::world::level_index(event.dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        INSIDE.with_borrow_mut(|i| i.push((dim, pos, event.entity as u32)));
    }
}

/// The entities inside a lit burner take their damage (`entity.hurt(campfire, 1)`).
fn hurt_inside(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let inside: Vec<_> = INSIDE.with_borrow_mut(|b| {
        if b.is_empty() {
            return Vec::new();
        }
        let (here, rest): (Vec<_>, Vec<_>) = b.drain(..).partition(|(d, _, _)| *d == dim);
        *b = rest;
        here
    });
    for (_, pos, id) in inside {
        let lit = lv
            .level
            .block_property(&*lv.host, pos, "lit")
            .is_some_and(|v| v == "true");
        if !lit {
            continue;
        }
        if let Some(entity) = lv.host.entity(id) {
            let _ = entity.hurt(&mut *lv.host, "minecraft:campfire", 1.0, None, None);
        }
    }
}

/// What the client knows of a burner.
#[derive(Clone, Copy, Debug, Default)]
struct Shown {
    valve: f32,
    multiplier: f32,
}

/// `tickAudio` for every burner the client knows: the fire's sound every 20 ticks and the
/// particles over its top.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    let Some(now) = host
        .level(host.dimension())
        .and_then(|l| l.game_time(&*host))
        .map(|t| t as f64)
    else {
        return;
    };
    let Some(camera) = host.camera_entity().and_then(|e| e.position(&*host)) else {
        return;
    };
    let tick = now as i64;
    let burners: Vec<([i32; 3], Shown)> = CLIENT.with_borrow(|c| {
        c.iter()
            .filter(|(p, _)| {
                super::distance_squared(camera, p.map(|v| f64::from(v) + 0.5)) < 32.0 * 32.0
            })
            .map(|(p, s)| (*p, *s))
            .collect()
    });
    for (pos, s) in burners {
        if !host
            .level(host.dimension())
            .and_then(|l| l.block_state(&*host, pos))
            .and_then(|state| crate::glue::client_state(&*host, state))
            .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsBurner)
        {
            CLIENT.with_borrow_mut(|c| c.remove(&pos));
            continue;
        }
        let heat = burner::heat_of(s.valve, s.multiplier);
        let open = s.valve;
        if open == 0.0 || heat == -1.0 {
            continue;
        }
        let at = pos.map(|v| f64::from(v) + 0.5);
        if tick % 20 == 0 && super::in_audio_range(camera, at) {
            let play = SoundPlay::at("minecraft:block.fire.ambient", SoundSource::Blocks, at)
                .with_volume(fire_volume(heat))
                .with_pitch(1.0);
            let _ = host.play_local_sound(&play, 0);
        }
        let t = (tick & 0xFFFF) as i32;
        if matches!(t & 15, 5 | 6 | 9 | 10) {
            continue;
        }
        let mut puff = |key: &OnceLock<ParticleKey>, velocity: f32, y: f64| {
            let Some(&k) = key.get() else {
                return;
            };
            let at = [
                f64::from(pos[0]) + 0.3475 + f64::from(t & 3) / 9.0,
                f64::from(pos[1]) + y,
                f64::from(pos[2]) + 0.3475 + f64::from(t & 12) / 36.0,
            ];
            host.add_particle(
                &ParticleOptions::simple(k),
                at,
                [0.0, 0.02 * f64::from(velocity), 0.0],
            );
        };
        puff(&SMOKE, open, 0.75);
        // `chance(1)`: `nextInt(1) != 1`, always true.
        // Past the original's valve (`redstonePower != 0` there) it smokes hard.
        if open > 1.0 && heat >= 1.8 {
            puff(&LARGE_SMOKE, open, 0.75);
            puff(&FLAME, open, 0.75);
            puff(&COSY_SMOKE, open, 1.75);
        }
        let soul = heat >= 1.8 && {
            let bound = (1.0 + heat * 2.0) as i64;
            // `chance(bound)`: `nextInt(bound) != 1`, rolled from the client's tick and place.
            bound <= 1 || ((i64::from(t) * 31 + i64::from(pos[0] ^ pos[2])).rem_euclid(bound)) != 1
        };
        puff(if soul { &SOUL_FLAME } else { &FLAME }, open, 0.75);
    }
}

// A volume above 1 widens the range a sound is heard in.
fn fire_volume(heat: f32) -> f32 {
    (heat * 0.3).clamp(0.0, 1.0)
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    fn no_power_extends_the_fire_sound() {
        assert_eq!(fire_volume(2.0), 0.6);
        for power in 0..=burner::POWER_MAX {
            assert!(fire_volume(burner::heat_of(power as f32 / 10.0, 1.5)) <= 1.0);
        }
        assert!(super::super::in_audio_range([0.0; 3], [15.9, 0.0, 0.0]));
        assert!(!super::super::in_audio_range([0.0; 3], [0.0, 16.0, 0.0]));
        assert!(!super::super::in_audio_range([0.0; 3], [12.0, 0.0, 12.0]));
    }
}

struct BurnerEntity;

#[crate::platform::sunrise_part]
impl BlockPart for BurnerEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for BurnerEntity {
    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        let Some(Tag::List(v)) = kinetics::synced(event.tag, VIEW) else {
            return;
        };
        let Some(pos) = event.subject.with_view(|v| v.position()) else {
            return;
        };
        let f = |i: usize| match v.get(i) {
            Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
            _ => 0.0,
        };
        let shown = Shown {
            valve: f(0).clamp(0.0, burner::POWER_MAX as f32 / 10.0),
            multiplier: f(1),
        };
        CLIENT.with_borrow_mut(|c| c.insert(pos, shown));
    }

    fn on_chunk_unloaded(&self, host: HostSide, event: &mut OnChunkUnloadedEvent<'_>) {
        if let HostSide::Client(_) = host {
            CLIENT.with_borrow_mut(|c| {
                c.remove(&event.pos);
            });
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let event = crate::glue::Submit::of(event);
        let Some((Block::CreatedieselgeneratorsBurner, info)) =
            crate::glue::client_state(host, event.state)
        else {
            return;
        };
        let Some(axis) = info.axis else {
            return;
        };
        let rpm = kinetics::speeds_of(event.entity.nbt())[0];
        let valve =
            CLIENT.with_borrow(|c| c.get(&event.pos).map_or(burner::VALVE_PLACED, |s| s.valve));
        draw(event.draw, event.pos, axis, rpm, valve);
    }
}

/// `BurnerRenderer.renderSafe`: the shaft (`ShaftRenderer`) and the two dials at x 0.25 and 0.75,
/// y 0.25, z 0.5 (the whole turned a quarter about y on the x axis), swinging
/// `±lerp(valve, -45, 45)` degrees about x, the valve as a share of its scale.
fn draw(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], axis: Axis, rpm: f32, valve: f32) {
    let phase =
        create_engine::client::rotation_offset(Block::CreatedieselgeneratorsBurner, axis, pos);
    draw.spin(kinetics::axis_vector(axis), [0.5; 3], rpm * 0.3, phase);
    crate::glue::kinetic_models::draw(&mut *draw, Model::Shaft(axis));
    draw.still();
    let Some(dial) = RESOLVED.with_borrow(|r| *r) else {
        return;
    };
    let rotation = -45.0 + 90.0 * valve * 10.0 / burner::POWER_MAX as f32;
    for (x, angle) in [(0.25f32, rotation), (0.75, -rotation)] {
        draw.push();
        if axis == Axis::X {
            draw.rotate_about([0.0, 1.0, 0.0], 90.0, [0.5; 3]);
        }
        draw.translate([x, 0.25, 0.5]);
        draw.rotate_about([1.0, 0.0, 0.0], angle, [0.0; 3]);
        let _ = draw.model(dial, 0xFFFF_FFFF);
        draw.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_tank_is_reached_from_every_side_but_the_top() {
        let Cell::Ports(sides) = cell() else {
            panic!("not ports");
        };
        for d in [Dir::Down, Dir::North, Dir::South, Dir::West, Dir::East] {
            assert_ne!(sides & d.bit(), 0, "{d:?}");
        }
        assert_eq!(sides & Dir::Up.bit(), 0);
    }

    #[test]
    fn a_saved_burner_reads_back_as_it_was() {
        let mut b = Burner::default();
        b.valve = 0.75;
        b.heat = 1.05;
        b.tick = 1234;
        b.output = 6;
        let mut tag = Compound::new();
        tag.insert(VALVE.into(), Tag::Float(b.valve.to_bits()));
        tag.insert(HEAT.into(), Tag::Float(b.heat.to_bits()));
        tag.insert(TICK.into(), Tag::Int(b.tick));
        tag.insert(POWER.into(), Tag::Int(0));
        tag.insert(OUTPUT.into(), Tag::Byte(b.output as i8));
        let got = read(&tag).unwrap();
        assert_eq!(got, b);
        // A lever's burner of an older save, whole signal or boolean: the top of the scale.
        for signal in [Tag::Int(1), Tag::Int(15), Tag::Byte(1)] {
            tag.insert(POWER.into(), signal);
            assert_eq!(read(&tag).unwrap().power(), burner::POWER_MAX);
        }
        // A broken valve stays on the scale.
        tag.insert(POWER.into(), Tag::Int(0));
        tag.insert(VALVE.into(), Tag::Float(99.0f32.to_bits()));
        assert_eq!(read(&tag).unwrap().power(), burner::POWER_MAX);
        assert_eq!(read(&Compound::new()), None);
    }
}
