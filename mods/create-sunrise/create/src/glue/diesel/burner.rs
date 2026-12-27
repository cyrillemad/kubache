//! The burner's glue (`create_engine::diesel::burner`; `BurnerBlock`, `BurnerBlockEntity`,
//! `BurnerRenderer`, Copyright (c) 2023 George VI, MIT).
//!
//! - **Turn.** The engine takes the burner's whole tick in the walk; its turn here only does what
//!   that tick does in the world ([`turn`]): sets the block state's `blaze` (heat level) and
//!   `lit` with `setBlockAndUpdate` (the basin, the tower and the boiler above read it), tells
//!   comparators of a new `redstoneOutput`, plays the ignition and extinguishing sounds, and
//!   tells its clients what they draw from.
//! - **Signal.** `neighborChanged`: `redstonePower` is the best neighbour signal, read in the
//!   level tick after a neighbour changed.
//! - **Heaters.** The basin and the tower read the burner's `blaze` as a blaze burner's (Create's
//!   `BasinBlockEntity.getHeatLevelOf`); the boiler asks [`boiler_heat`] (`BoilerHeater`).
//! - **Clients.** `BurnerRenderer`: the shaft turns as a shaft, and the two small gauge dials
//!   swing with the valve (`lerp(valve, -45, 45)`). The client counts the valve itself from the
//!   last one it was told and the shaft's speed, as Java's client ticks it; `tickAudio`'s fire
//!   sound and particles come from the same numbers.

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

/// What the burner's clients draw from: `[valve, redstone power, multiplier]` (0 multiplier: no
/// fuel it can burn).
pub const VIEW: &str = "BurnerView";

/// `CDGPartialModels.SMALL_GAUGE_DIAL`.
const DIAL: &str = "createdieselgenerators:block/basin_lid/gauge_dial";

/// The pipes reach its tank from every side but its top (`registerCapabilities`:
/// `context != Direction.UP`).
pub(crate) fn cell() -> Cell {
    Cell::Ports(0x3F & !Dir::Up.bit())
}

thread_local! {
    /// Burners whose neighbour changed, by level.
    static SIGNALS: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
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
        Some((fx, b.heat, [b.valve, b.redstone as f32, b.multiplier]))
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

/// Tells the burner's clients its valve, redstone power and multiplier.
fn tell_clients(lv: &mut ServerLevel<'_>, pos: [i32; 3], view: [f32; 3]) {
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

/// A neighbour of the block at `pos` (state `state`) changed: a burner's signal is read in the
/// level tick.
pub(crate) fn neighbor_changed(dim: usize, pos: [i32; 3], state: u32) {
    let burner = with_world(|w| {
        w.table
            .get(state)
            .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsBurner)
    });
    if burner == Some(true) {
        SIGNALS.with_borrow_mut(|c| c.push((dim, pos)));
    }
}

/// The burners' level tick: signals read, entities inside a lit burner hurt.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now: Vec<[i32; 3]> = SIGNALS.with_borrow_mut(|c| {
        if c.is_empty() {
            return Vec::new();
        }
        let (now, later): (Vec<_>, Vec<_>) = c.drain(..).partition(|e| e.0 == dim);
        *c = later;
        now.into_iter().map(|e| e.1).collect()
    });
    for pos in now {
        let power = lv.best_neighbor_signal(pos);
        with_world(|w| {
            if let Some(b) = w.dims[dim].diesel.burners.get_mut(&pos)
                && b.set_redstone(power)
            {
                w.mark_unsaved(dim, pos);
            }
        });
    }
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
    out.insert(POWER.into(), Tag::Int(b.redstone));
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

/// `read`: what [`write`] wrote (an old `RedstonePower` boolean reads as 15). The block state is
/// looked at again in its first turn.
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
    b.valve = float(VALVE);
    b.heat = float(HEAT);
    b.tick = int(TICK);
    b.tank = match tag.get(&TANK.into()) {
        Some(Tag::Compound(c)) => crate::glue::fluids::fluid_tank_of_tag(c),
        _ => None,
    };
    b.redstone = int(POWER);
    b.output = int(OUTPUT);
    if matches!(tag.get(&POWER.into()), Some(Tag::Byte(1))) {
        b.redstone = 15;
    }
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

/// What the client knows of a burner: the valve it was told, from when, and how fast it moves.
#[derive(Clone, Copy, Debug, Default)]
struct Shown {
    /// The valve at `since` (game time), moving `rate` a tick.
    valve: f32,
    since: f64,
    rate: f32,
    redstone: i32,
    multiplier: f32,
}

impl Shown {
    /// The valve at game time `now`, clamped as the server's.
    fn valve_at(&self, now: f64) -> f32 {
        if self.since.is_nan() {
            return self.valve;
        }
        (self.valve + self.rate * (now - self.since) as f32).clamp(0.0, 1.0)
    }

    /// A new shaft speed at `now`: the valve keeps where it is.
    fn set_rate(&mut self, rate: f32, now: f64) {
        if rate != self.rate {
            self.valve = self.valve_at(now);
            self.since = now;
            self.rate = rate;
        }
    }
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
        let valve = s.valve_at(now);
        let heat = burner::heat_of(valve, s.redstone, s.multiplier);
        // `Math.min(3, redstonePower != 0 ? 10 : valveState)`.
        let open = (if s.redstone != 0 { 10.0 } else { valve }).min(3.0);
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
        if s.redstone != 0 && heat >= 1.8 {
            puff(&LARGE_SMOKE, open, 0.75);
            puff(&FLAME, open, 0.75);
            puff(&COSY_SMOKE, valve, 1.75);
        }
        let soul = heat >= 1.8 && {
            let bound = (1.0 + heat * 2.0) as i64;
            // `chance(bound)`: `nextInt(bound) != 1`, rolled from the client's tick and place.
            bound <= 1 || ((i64::from(t) * 31 + i64::from(pos[0] ^ pos[2])).rem_euclid(bound)) != 1
        };
        puff(if soul { &SOUL_FLAME } else { &FLAME }, open, 0.75);
    }
}

// Redstone multiplies heat by up to 61. Scaling range by that value
// made a single burner audible hundreds of blocks away.
fn fire_volume(heat: f32) -> f32 {
    (heat * 0.3).clamp(0.0, 1.0)
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    fn redstone_cannot_extend_the_fire_sound() {
        assert_eq!(fire_volume(2.0), 0.6);
        for power in 0..=15 {
            assert!(fire_volume(burner::heat_of(1.0, power, 1.5)) <= 1.0);
        }
        assert!(super::super::in_audio_range([0.0; 3], [15.9, 0.0, 0.0]));
        assert!(!super::super::in_audio_range([0.0; 3], [0.0, 16.0, 0.0]));
        assert!(!super::super::in_audio_range([0.0; 3], [12.0, 0.0, 12.0]));
        let shown = Shown {
            valve: 0.7,
            since: f64::NAN,
            ..Shown::default()
        };
        assert_eq!(shown.valve_at(150.0), 0.7);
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
        let (valve, redstone, multiplier) = (f(0).clamp(0.0, 1.0), f(1) as i32, f(2));
        CLIENT.with_borrow_mut(|c| {
            let s = c.entry(pos).or_default();
            // The valve is taken from now on; `since` is set at its first draw or tick.
            s.valve = valve;
            s.since = f64::NAN;
            s.redstone = redstone;
            s.multiplier = multiplier;
        });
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
        let now = event.draw.game_time() as f64 + f64::from(event.draw.partial());
        let valve = CLIENT.with_borrow_mut(|c| {
            let s = c.entry(event.pos).or_insert(Shown {
                valve: burner::VALVE_PLACED,
                ..Shown::default()
            });
            if s.since.is_nan() {
                s.since = now;
            }
            s.set_rate(rpm / 5000.0, now);
            s.valve_at(now)
        });
        draw(event.draw, event.pos, axis, rpm, valve);
    }
}

/// `BurnerRenderer.renderSafe`: the shaft (`ShaftRenderer`) and the two dials at x 0.25 and 0.75,
/// y 0.25, z 0.5 (the whole turned a quarter about y on the x axis), swinging
/// `±lerp(valve, -45, 45)` degrees about x.
fn draw(draw: &mut dyn BlockEntityDrawContext, pos: [i32; 3], axis: Axis, rpm: f32, valve: f32) {
    let phase =
        create_engine::client::rotation_offset(Block::CreatedieselgeneratorsBurner, axis, pos);
    draw.spin(kinetics::axis_vector(axis), [0.5; 3], rpm * 0.3, phase);
    crate::glue::kinetic_models::draw(&mut *draw, Model::Shaft(axis));
    draw.still();
    let Some(dial) = RESOLVED.with_borrow(|r| *r) else {
        return;
    };
    let rotation = -45.0 + 90.0 * valve;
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
        b.redstone = 3;
        b.output = 6;
        let mut tag = Compound::new();
        tag.insert(VALVE.into(), Tag::Float(b.valve.to_bits()));
        tag.insert(HEAT.into(), Tag::Float(b.heat.to_bits()));
        tag.insert(TICK.into(), Tag::Int(b.tick));
        tag.insert(POWER.into(), Tag::Int(b.redstone));
        tag.insert(OUTPUT.into(), Tag::Byte(b.output as i8));
        let got = read(&tag).unwrap();
        assert_eq!(got, b);
        assert_eq!(read(&Compound::new()), None);
    }
}
