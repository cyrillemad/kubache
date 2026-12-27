//! The diesel engines' glue (`create_engine::diesel::engine`): their turn, saved fields,
//! redstone signal, the huge engine's shaft, and their sound. D1.
//!
//! - **Turn.** The engine's full turn is the engine's ([`engine::tick`]); the glue marks the
//!   column unsaved when the tank drained and tells clients when what they hear changed.
//! - **Signal.** `neighborChanged`: the engine's `analogSignal` is the best neighbour signal (a
//!   modular line's, the best of its blocks'), its `powered` the neighbour signal; a new signal
//!   wakes it. As in Java, an engine reads its signal only when a neighbour changes, not when it
//!   is placed.
//! - **Huge engine's shaft.** `HugeDieselEngineBlock.onPlace`: a plain shaft two blocks ahead,
//!   across the engine's axis, becomes the engine shaft. `onRemove` schedules the shaft's tick:
//!   a shaft no huge engine faces any more turns back into a plain shaft
//!   (`PoweredShaftBlock.tick`, `PoweredEngineShaftBlock.stillValid`).
//! - **Sound.** The server sends `DieselSound` (pitch, volume, offset of a modular line's
//!   middle) when it changes; the client loops the positional sound while in range.

use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{
    BlockEntityDataReceivedEvent, BlockEntityPart, BlockPart, BlockState, ClientHost, Compound,
    HostBlockStates, HostSide, OnChunkUnloadedEvent, Registrar, SoundPlay, SoundRef, SoundSource,
    StateConstraint, Tag,
};
use create_engine::Block;
use create_engine::diesel::Machine;
use create_engine::diesel::engine::{self, Engine, Kind};
use create_engine::fluids::Cell;
use create_engine::journal::Store;
use create_engine::kinetics::{Axis, Dir};
use std::cell::RefCell;
use std::collections::HashMap;

/// What the engine's clients hear: `[pitch, volume, dx, dz]` (`DieselSound`).
pub const SOUND: &str = "DieselSound";
/// `CDGSoundEvents.ENGINE_NORMAL`.
const ENGINE_SOUND: &str = "createdieselgenerators:engine_normal";

// The saved fields (`write`, `SmartFluidTankBehaviour`, `ScrollOptionBehaviour`).
/// `ModularDieselEngineBlockEntity`'s key; fluids sync `Tank` to clients, so it is not free.
const TANK: &str = "TankContent";
const SIGNAL: &str = "AnalogSignal";
const DIRECTION: &str = "ScrollValue";
const CONTROLLER: &str = "Controller";
const HEIGHT: &str = "Height";
const OVERSTRESSED: &str = "OverStressed";
// `PoweredEngineShaftBlockEntity.write`: the engines turning it, its direction and speed.
const ENGINES: &str = "Engines";
const SHAFT_DIRECTION: &str = "Direction";
const SHAFT_SPEED: &str = "GeneratedSpeed";

/// Huge engines placed or removed: level, position, and the facing a placed one has.
type ShaftQueue = Vec<(usize, [i32; 3], Option<Dir>)>;

thread_local! {
    /// Engines whose neighbour changed, by level.
    static SIGNALS: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// Huge engines placed (their shaft to make) and removed (their shaft to look at), by level.
    static SHAFTS: RefCell<ShaftQueue> = const { RefCell::new(Vec::new()) };
}

/// An engine's turn the engine found work for: its full turn.
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(turned) = with_world(|w| {
        let t = engine::tick(w, dim, pos);
        if t.drained {
            w.mark_unsaved(dim, pos);
        }
        t
    }) else {
        return;
    };
    if turned.heard {
        tell_heard(lv, pos);
    }
}

/// Sends what the engine at `pos` sounds like to its clients.
fn tell_heard(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(heard) = with_world(|w| {
        let e = w.dims[dim].diesel.engines.get_mut(&pos)?;
        let pitch = e.heard();
        let volume = if e.kind == Kind::Huge {
            0.5 * e.throttle()
        } else {
            0.5
        };
        // A modular line plays at its middle (`tickClient`).
        let half = if e.kind == Kind::Modular {
            f32::from(e.length) / 2.0 - 0.5
        } else {
            0.0
        };
        let (dx, dz) = match e.facing.map(Dir::axis) {
            Some(Axis::X) => (half, 0.0),
            _ => (0.0, half),
        };
        Some([pitch, volume, dx, dz])
    })
    .flatten() else {
        return;
    };
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let v = heard.iter().map(|f| Tag::Float(f.to_bits())).collect();
    let data = Compound::from([(SOUND.into(), Tag::List(v))]);
    if entity.merge_data_quiet(&mut *lv.host, data).is_ok() {
        let _ = entity.sync(lv.host);
    }
}

/// The one side pipes reach the engine's tank through (`registerCapabilities`), for [`cell`]:
/// a horizontal normal engine's bottom, the modular engine's top (Java: where its `pipe` is
/// shown). A vertical normal engine and a huge engine are reached from every side ([`cell`]);
/// their one side here (east or south, north or bottom) is what a single port would be.
pub(crate) fn port(block: Block, info: &create_engine::parts::StateInfo) -> Option<Dir> {
    let facing = info.facing?;
    match engine::Kind::of(block)? {
        Kind::Normal => Some(match facing {
            Dir::Down => Dir::East,
            Dir::Up => Dir::South,
            _ => Dir::Down,
        }),
        Kind::Modular => Some(Dir::Up),
        Kind::Huge => Some(if facing.axis() == Axis::Y {
            Dir::North
        } else {
            Dir::Down
        }),
        Kind::Shaft => None,
    }
}

/// The centre of an engine's value box on `side` (`DieselEngineValueBox`,
/// `ModularDieselEngineValueBox`, `HugeDieselEngineValueBox`), in the block's own coordinates:
/// the normal engine's top (a vertical one's west or north side), the modular engine's top face,
/// the huge engine's every side across its axis, at the face's middle.
pub(crate) fn value_box_slot(
    block: Block,
    info: &create_engine::parts::StateInfo,
    side: Dir,
) -> Option<[f64; 3]> {
    let facing = info.facing?;
    let px = |x: f64, y: f64, z: f64| [x / 16.0, y / 16.0, z / 16.0];
    match engine::Kind::of(block)? {
        Kind::Normal => match facing {
            Dir::Up => (side == Dir::West).then(|| px(3.0, 8.0, 8.0)),
            Dir::Down => (side == Dir::North).then(|| px(8.0, 8.0, 3.0)),
            _ => (side == Dir::Up).then(|| px(8.0, 13.0, 8.0)),
        },
        Kind::Modular => (side == Dir::Up).then(|| px(8.0, 16.0, 8.0)),
        Kind::Huge => (side.axis() != facing.axis())
            .then(|| create_engine::board::sided_offset([0.5, 0.5, 1.0], side)),
        Kind::Shaft => None,
    }
}

/// The engine's rotation direction as its value box shows it (`movementDirection.getValue`:
/// 0 clockwise, 1 counter-clockwise).
pub(crate) fn direction(dim: usize, pos: [i32; 3]) -> Option<i32> {
    with_world(|w| {
        w.dims[dim]
            .diesel
            .engines
            .get(&pos)
            .map(|e| i32::from(e.reverse))
    })
    .flatten()
}

/// A pick on the engine's rotation direction ([`engine::set_direction`]): the engines that took
/// it are saved.
pub(crate) fn set_direction(dim: usize, pos: [i32; 3], value: i32) {
    with_world(|w| {
        let changed = engine::set_direction(&mut w.dims[dim].diesel.engines, pos, value == 1);
        for p in changed {
            w.mark_unsaved(dim, p);
        }
    });
}

/// What an engine is to pipes (`DieselGeneratorBlockEntity` capabilities): a vertical normal
/// engine takes pipes on the two sides of its port axis (x facing down, z facing up), a huge
/// engine on the four sides off its facing axis; the rest by [`port`].
pub(crate) fn cell(block: Block, info: &create_engine::parts::StateInfo) -> Option<Cell> {
    let facing = info.facing?;
    let across = |axis: Axis| {
        Dir::ALL
            .into_iter()
            .filter(|d| d.axis() == axis)
            .fold(0, |m, d| m | d.bit())
    };
    match engine::Kind::of(block)? {
        Kind::Normal if facing == Dir::Down => Some(Cell::Ports(across(Axis::X))),
        Kind::Normal if facing == Dir::Up => Some(Cell::Ports(across(Axis::Z))),
        Kind::Huge => Some(Cell::Ports(0x3F & !across(facing.axis()))),
        _ => port(block, info).map(Cell::Port),
    }
}

/// The fields an engine saves.
pub(crate) fn saved_keys(block: Block) -> &'static [&'static str] {
    match Kind::of(block) {
        Some(Kind::Normal) => &[TANK, SIGNAL, DIRECTION],
        Some(Kind::Modular) => &[TANK, SIGNAL, DIRECTION, CONTROLLER, HEIGHT],
        Some(Kind::Huge) => &[TANK, SIGNAL, DIRECTION, OVERSTRESSED],
        Some(Kind::Shaft) => &[ENGINES, SHAFT_DIRECTION, SHAFT_SPEED],
        None => &[],
    }
}

/// `write`: the engine's tank (as a host transaction last committed it), signal and direction; a
/// modular line's member its controller, the controller the line's height and tank.
fn write(
    w: &create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    e: &Engine,
    out: &mut Compound,
) {
    if e.kind == Kind::Shaft {
        let engines = e
            .engines
            .iter()
            .map(|(p, capacity, speed)| {
                Tag::Compound(Compound::from([
                    ("Capacity".into(), Tag::Float(capacity.to_bits())),
                    ("Speed".into(), Tag::Float(speed.to_bits())),
                    ("Pos".into(), Tag::IntArray(p.to_vec())),
                ]))
            })
            .collect();
        out.insert(ENGINES.into(), Tag::List(engines));
        out.insert(SHAFT_DIRECTION.into(), Tag::Int(i32::from(e.shaft_dir)));
        out.insert(SHAFT_SPEED.into(), Tag::Float(e.shaft_speed.to_bits()));
        return;
    }
    out.insert(SIGNAL.into(), Tag::Int(i32::from(e.signal)));
    out.insert(DIRECTION.into(), Tag::Int(i32::from(e.reverse)));
    if let Some(c) = e.controller {
        out.insert(CONTROLLER.into(), Tag::IntArray(c.to_vec()));
        return;
    }
    let held = w.committed_fluid(dim, Store::Diesel(Machine::Engine), pos, e.tank);
    out.insert(
        TANK.into(),
        Tag::Compound(crate::glue::fluids::fluid_tank_tag(held)),
    );
    match e.kind {
        Kind::Modular => {
            out.insert(HEIGHT.into(), Tag::Int(i32::from(e.length)));
        }
        Kind::Huge => {
            out.insert(OVERSTRESSED.into(), Tag::Byte(i8::from(e.over)));
        }
        _ => {}
    }
}

/// The live fields of the engine at `pos`.
pub(crate) fn live_fields(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(e) = w.dims[dim].diesel.engines.get(&pos) {
            write(w, dim, pos, e, fields);
        }
    });
}

/// The engines of column `chunk`, into its save.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    with_world(|w| {
        for (p, e) in w.dims[dim].diesel.engines.iter() {
            if [p[0] >> 4, p[2] >> 4] == chunk {
                write(w, dim, *p, e, out.entry(*p).or_default());
            }
        }
    });
}

/// `read`: what [`write`] wrote. The fuel debt starts at 0 and the cache empty, as in Java; the
/// engine takes its output at once ([`engine::restore`]) and looks at the world at its first turn.
pub(crate) fn load_entity(dim: usize, pos: [i32; 3], block: Block, tag: &Compound) {
    with_world(|w| read(w, dim, pos, block, tag));
}

/// [`load_entity`] inside the world, also at the block entity's load (`kinetics::read_entity`):
/// a column loaded during a tick has its entities' first tick before the subsystems' load, and
/// the engine's output must be its part's by then.
pub(crate) fn read(
    w: &mut create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    block: Block,
    tag: &Compound,
) {
    let Some(kind) = Kind::of(block) else {
        return;
    };
    let has = |k: &str| tag.get(&k.into()).is_some();
    // A block entity placed without data: nothing to read.
    if !saved_keys(block).iter().any(|k| has(k)) {
        return;
    }
    let int = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    {
        let e = w.dims[dim]
            .diesel
            .engines
            .entry(pos)
            .or_insert_with(|| Engine::new(kind));
        // `/data` on a running engine: the output its part has stays its last one.
        let last = e.last;
        *e = Engine::new(kind);
        e.last = last;
        if kind == Kind::Shaft {
            e.engines = shaft_engines(tag);
            e.shaft_dir = int(SHAFT_DIRECTION).clamp(-1, 1) as i8;
            e.shaft_speed = float(tag, SHAFT_SPEED);
            engine::restore(w, dim, pos);
            return;
        }
        e.signal = int(SIGNAL).clamp(0, 15) as u8;
        e.reverse = int(DIRECTION) == 1;
        e.tank = match tag.get(&TANK.into()) {
            Some(Tag::Compound(c)) => crate::glue::fluids::fluid_tank_of_tag(c),
            _ => None,
        };
        e.over = matches!(tag.get(&OVERSTRESSED.into()), Some(Tag::Byte(1)));
        if kind == Kind::Modular {
            e.controller = match tag.get(&CONTROLLER.into()) {
                Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
                _ => None,
            };
            e.length = int(HEIGHT).clamp(1, i32::from(engine::MAX_LENGTH)) as u8;
            // A saved line stands as saved; data without one (placed with a tank) forms it.
            e.reform = !has(HEIGHT) && !has(CONTROLLER);
            if e.controller.is_some() {
                e.tank = None;
            }
        }
        engine::restore(w, dim, pos);
    }
}

/// A float field, 0 when missing.
fn float(tag: &Compound, key: &str) -> f32 {
    match tag.get(&key.into()) {
        Some(Tag::Float(v)) => f32::from_bits(*v),
        _ => 0.0,
    }
}

/// The engines a saved engine shaft lists: position, capacity, speed.
fn shaft_engines(tag: &Compound) -> Vec<engine::ShaftEngine> {
    let Some(Tag::List(list)) = tag.get(&ENGINES.into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else {
                return None;
            };
            let Some(Tag::IntArray(p)) = c.get(&"Pos".into()) else {
                return None;
            };
            (p.len() == 3).then(|| ([p[0], p[1], p[2]], float(c, "Capacity"), float(c, "Speed")))
        })
        .collect()
}

/// A block changed: a huge engine placed makes its shaft, one removed has its shaft looked at.
pub(crate) fn block_changed(dim: usize, pos: [i32; 3], old: u32, new: u32) {
    let of = |s: u32| {
        with_world(|w| {
            w.table
                .get(s)
                .filter(|(b, _)| *b == Block::CreatedieselgeneratorsHugeDieselEngine)
                .map(|(_, i)| i.facing)
        })
        .flatten()
    };
    let (was, is) = (of(old), of(new));
    match (was, is) {
        // Placed: its facing is read in the level tick. Removed: its old facing.
        (None, Some(_)) => SHAFTS.with_borrow_mut(|s| s.push((dim, pos, None))),
        (Some(Some(f)), None) => SHAFTS.with_borrow_mut(|s| s.push((dim, pos, Some(f)))),
        _ => {}
    }
}

/// A neighbour of `state` at `pos` changed: an engine reads its signal in the level tick.
pub(crate) fn neighbor_changed(dim: usize, pos: [i32; 3], state: u32) {
    let engine = with_world(|w| {
        w.table
            .get(state)
            .and_then(|(b, _)| Kind::of(b))
            .is_some_and(|k| k != Kind::Shaft)
    });
    if engine == Some(true) {
        SIGNALS.with_borrow_mut(|c| c.push((dim, pos)));
    }
}

/// Takes level `dim`'s entries from a queue.
fn take<T: Copy>(
    q: &'static std::thread::LocalKey<RefCell<Vec<T>>>,
    dim: usize,
    at: fn(&T) -> usize,
) -> Vec<T> {
    q.with_borrow_mut(|c| {
        if c.is_empty() {
            return Vec::new();
        }
        let (now, later): (Vec<T>, Vec<T>) = c.drain(..).partition(|e| at(e) == dim);
        *c = later;
        now
    })
}

/// The engines' level tick: signals read, shafts made or turned back.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for (_, pos) in take(&SIGNALS, dim, |e| e.0) {
        read_signal(lv, pos);
    }
    for (_, pos, f) in take(&SHAFTS, dim, |e| e.0) {
        // Placed: `f` is None and the engine's facing is read; removed: its old facing.
        match f {
            None => place_shaft(lv, pos),
            Some(f) => {
                let at = engine::shaft_of(pos, f);
                with_world(|w| engine::shaft_turn(w, dim, at));
                if !shaft_still_valid(lv, at) {
                    swap_shaft(lv, at, "create:shaft");
                }
            }
        }
    }
}

/// `neighborChanged`: `powered` and, with analog control, the signal.
fn read_signal(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some((kind, controller, line)) = with_world(|w| {
        let engines = &w.dims[dim].diesel.engines;
        let e = engines.get(&pos)?;
        let c = engine::tank_at(engines, pos);
        let line = engines.get(&c).map_or(1, |c| c.length);
        let axis = engines.get(&c).and_then(|c| c.facing).map(Dir::axis);
        Some((e.kind, c, (line, axis)))
    })
    .flatten() else {
        return;
    };
    let powered = lv.has_neighbor_signal(pos);
    if property(lv, pos, "powered").is_some_and(|p| (p == "true") != powered) {
        lv.set_property(
            pos,
            "powered",
            if powered { "true" } else { "false" },
            crate::glue::server::UPDATE_CLIENTS,
        );
    }
    let signal = match (kind, line) {
        // The best signal along the line, from its controller.
        (Kind::Modular, (length, Some(axis))) => (0..i32::from(length))
            .map(|i| {
                lv.best_neighbor_signal(engine::step(controller, Dir::from_axis(axis, true), i))
            })
            .max()
            .unwrap_or(0),
        _ => lv.best_neighbor_signal(pos),
    }
    .clamp(0, 15) as u8;
    let changed = with_world(|w| {
        let e = w.dims[dim].diesel.engines.get_mut(&controller)?;
        (e.signal != signal).then(|| {
            e.signal = signal;
            e.wake();
        })
    })
    .flatten();
    if changed.is_some() {
        with_world(|w| w.mark_unsaved(dim, controller));
    }
}

/// `HugeDieselEngineBlock.onPlace`: a plain shaft two ahead, across the engine's axis, becomes
/// the engine shaft.
fn place_shaft(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let facing = with_world(|w| {
        let (b, i) = w.table.get(lv.block(pos))?;
        (b == Block::CreatedieselgeneratorsHugeDieselEngine)
            .then_some(i.facing)
            .flatten()
    })
    .flatten();
    let Some(facing) = facing else {
        return;
    };
    let at = engine::shaft_of(pos, facing);
    let shaft = with_world(|w| {
        w.table
            .get(lv.block(at))
            .filter(|(b, _)| *b == Block::Shaft)
            .and_then(|(_, i)| i.axis)
    })
    .flatten();
    if shaft.is_some_and(|a| a != facing.axis()) {
        swap_shaft(lv, at, "createdieselgenerators:powered_engine_shaft");
    }
}

/// `PoweredEngineShaftBlock.stillValid`: a huge engine two blocks away across the shaft's axis
/// faces it. True for anything that is not the engine shaft.
fn shaft_still_valid(lv: &ServerLevel<'_>, at: [i32; 3]) -> bool {
    with_world(|w| {
        let Some((b, i)) = w.table.get(lv.block(at)) else {
            return true;
        };
        if b != Block::CreatedieselgeneratorsPoweredEngineShaft {
            return true;
        }
        let Some(axis) = i.axis else {
            return true;
        };
        Dir::ALL.into_iter().filter(|d| d.axis() != axis).any(|d| {
            let p = engine::step(at, d, 2);
            w.table.get(lv.block(p)).is_some_and(|(b, i)| {
                b == Block::CreatedieselgeneratorsHugeDieselEngine
                    && i.facing.is_some_and(|f| engine::shaft_of(p, f) == at)
            })
        })
    })
    .unwrap_or(true)
}

/// `PoweredEngineShaftBlock.getEquivalent` and its way back: the shaft at `at` becomes block
/// `name`, its axis and waterlogging kept.
fn swap_shaft(lv: &mut ServerLevel<'_>, at: [i32; 3], name: &str) {
    let axis = property(lv, at, "axis").unwrap_or_default();
    let water = property(lv, at, "waterlogged").unwrap_or_default();
    if let Some(state) = state_with(lv, name, &[("axis", &axis), ("waterlogged", &water)]) {
        lv.set_state(at, state, crate::glue::server::update_all());
    }
}

/// A property of the state at `pos`.
fn property(lv: &ServerLevel<'_>, pos: [i32; 3], key: &str) -> Option<String> {
    lv.level
        .block_property(&*lv.host, pos, key)
        .map(str::to_owned)
}

/// The state of block `name` with `props`, the rest default.
fn state_with(lv: &ServerLevel<'_>, name: &str, props: &[(&str, &str)]) -> Option<BlockState> {
    let key = lv.host.block_key(name)?;
    let constraints: Vec<StateConstraint> = props
        .iter()
        .map(|(k, v)| StateConstraint::new(*k, *v))
        .collect();
    BlockState::of(&lv.host.block_states(), key, &constraints).ok()
}

/// One engine as its client hears it.
#[derive(Default)]
struct Heard {
    pitch: f32,
    volume: f32,
    at: [f64; 3],
    sound: Option<SoundRef>,
    playing: Option<(f32, f32, [f64; 3])>,
}

thread_local! {
    static CLIENT: RefCell<HashMap<[i32; 3], Heard>> = RefCell::new(HashMap::new());
}

/// Registers the part that hears the engines' sound data.
pub(crate) fn register(r: &mut dyn Registrar) {
    let Some(kind) = crate::glue::kinetics::kind() else {
        return;
    };
    if let Err(e) = r.block_entity_part(&kind, Listen) {
        crate::create_log!("[create] the diesel engines' block entity part was refused: {e:?}");
    }
}

pub(crate) fn client_reset() {
    CLIENT.with_borrow_mut(|c| c.clear());
}

/// Leaving range stops the voice but keeps the synchronized parameters for a return.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    let camera = host.camera_entity().and_then(|e| e.position(&*host));
    let level = host.level(host.dimension());
    CLIENT.with_borrow_mut(|c| {
        c.retain(|&pos, h| {
            let active = h.pitch > 0.0 && h.volume > 0.0;
            let close = camera.is_some_and(|p| super::in_audio_range(p, h.at));
            let present = !close
                || level
                    .and_then(|l| l.block_state(&*host, pos))
                    .and_then(|s| crate::glue::client_state(&*host, s))
                    .is_some_and(|(b, _)| Machine::of(b) == Some(Machine::Engine));
            if !active || !close || !present {
                if let Some(s) = h.sound.take() {
                    s.stop(&*host);
                }
                h.playing = None;
                return active && present;
            }
            let stopped = h.sound.is_none_or(|s| {
                matches!(
                    s.state(&*host),
                    Some(crate::platform::SoundState::Stopped) | None
                )
            });
            let params = (h.pitch, h.volume, h.at);
            if stopped {
                let play = SoundPlay::at(ENGINE_SOUND, SoundSource::Neutral, h.at)
                    .with_volume(h.volume.max(0.0001))
                    .with_pitch(h.pitch)
                    .looping(0);
                h.sound = host.play_local_sound(&play, 0);
                h.playing = Some(params);
            } else if h.playing != Some(params)
                && let Some(s) = h.sound
            {
                s.move_to(&*host, h.at);
                s.set_pitch(&*host, h.pitch);
                s.fade(&*host, h.volume, 1);
                h.playing = Some(params);
            }
            true
        });
    });
}

/// Hears the engines' `DieselSound`.
struct Listen;

#[crate::platform::sunrise_part]
impl BlockPart for Listen {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Listen {
    fn block_entity_data_received(&self, event: &mut BlockEntityDataReceivedEvent<'_>) {
        let Some(Tag::List(v)) = crate::glue::kinetics::synced(event.tag, SOUND) else {
            return;
        };
        let Some(pos) = event.subject.with_view(|v| v.position()) else {
            return;
        };
        let f = |i: usize| match v.get(i) {
            Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
            _ => 0.0,
        };
        let at = [
            f64::from(pos[0]) + 0.5 + f64::from(f(2)),
            f64::from(pos[1]) + 0.5,
            f64::from(pos[2]) + 0.5 + f64::from(f(3)),
        ];
        CLIENT.with_borrow_mut(|c| {
            let h = c.entry(pos).or_default();
            h.pitch = f(0);
            h.volume = f(1);
            h.at = at;
        });
    }

    fn on_chunk_unloaded(&self, host: HostSide, event: &mut OnChunkUnloadedEvent<'_>) {
        if let HostSide::Client(_) = host {
            CLIENT.with_borrow_mut(|c| {
                if let Some(h) = c.get_mut(&event.pos) {
                    h.pitch = 0.0;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::world::{CreateWorld, StateTable};

    const NORMAL_EAST: u32 = 10;
    const HUGE_UP: u32 = 11;
    const NORMAL_DOWN: u32 = 12;
    const NORMAL_UP: u32 = 13;
    const HUGE_EAST: u32 = 14;
    const A: [i32; 3] = [0, 64, 0];

    fn world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            (
                "createdieselgenerators:diesel_engine",
                vec![
                    ("facing", "east"),
                    ("powered", "false"),
                    ("waterlogged", "false"),
                ],
            ),
            (
                "createdieselgenerators:huge_diesel_engine",
                vec![("facing", "up")],
            ),
            (
                "createdieselgenerators:diesel_engine",
                vec![
                    ("facing", "down"),
                    ("powered", "false"),
                    ("waterlogged", "false"),
                ],
            ),
            (
                "createdieselgenerators:diesel_engine",
                vec![
                    ("facing", "up"),
                    ("powered", "false"),
                    ("waterlogged", "false"),
                ],
            ),
            (
                "createdieselgenerators:huge_diesel_engine",
                vec![("facing", "east")],
            ),
        ];
        CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ))
    }

    #[test]
    fn a_picked_direction_is_saved_and_read_back() {
        crate::glue::world::with_test_world(world(), || {
            with_world(|w| {
                w.block_loaded(0, A, NORMAL_EAST);
                let e = w.dims[0].diesel.engines.entry(A);
                e.or_insert_with(|| Engine::new(Kind::Normal)).facing = Some(Dir::East);
            });
            assert_eq!(direction(0, A), Some(0));
            set_direction(0, A, 1);
            assert_eq!(direction(0, A), Some(1));
            let mut tag = Compound::new();
            with_world(|w| {
                let e = w.dims[0].diesel.engines[&A].clone();
                write(w, 0, A, &e, &mut tag);
                // The block entity read again from its save (a reload).
                w.dims[0].diesel.engines.get_mut(&A).unwrap().reverse = false;
                read(w, 0, A, Block::CreatedieselgeneratorsDieselEngine, &tag);
            });
            assert_eq!(tag.get(&DIRECTION.into()), Some(&Tag::Int(1)));
            assert_eq!(direction(0, A), Some(1));
        });
    }

    #[test]
    fn engines_have_their_value_boxes_where_java_puts_them() {
        let table = world().table;
        let info = |s: u32| *table.get(s).unwrap().1;
        let normal = Block::CreatedieselgeneratorsDieselEngine;
        let huge = Block::CreatedieselgeneratorsHugeDieselEngine;
        assert_eq!(
            value_box_slot(normal, &info(NORMAL_EAST), Dir::Up),
            Some([0.5, 13.0 / 16.0, 0.5])
        );
        assert_eq!(value_box_slot(normal, &info(NORMAL_EAST), Dir::North), None);
        // A huge engine facing up: its four sides, not its top or bottom.
        assert!(value_box_slot(huge, &info(HUGE_UP), Dir::Up).is_none());
        let north = value_box_slot(huge, &info(HUGE_UP), Dir::North).unwrap();
        assert!(
            (north[2]).abs() < 1e-9 && (north[1] - 0.5).abs() < 1e-9,
            "{north:?}"
        );
        // A huge engine facing up takes pipes on its four sides, a horizontal normal one on its
        // bottom only.
        let sides = [Dir::North, Dir::South, Dir::West, Dir::East]
            .into_iter()
            .fold(0, |m, d| m | d.bit());
        assert_eq!(cell(huge, &info(HUGE_UP)), Some(Cell::Ports(sides)));
        assert_eq!(
            cell(normal, &info(NORMAL_EAST)),
            Some(Cell::Port(Dir::Down))
        );
        // Only Java's sides, not all six: a vertical normal engine across X (facing down) or Z
        // (facing up), a huge one facing east on every side but east and west.
        let bits = |ds: &[Dir]| ds.iter().fold(0, |m, d| m | d.bit());
        let down = Cell::Ports(bits(&[Dir::East, Dir::West]));
        assert_eq!(cell(normal, &info(NORMAL_DOWN)), Some(down));
        let up = Cell::Ports(bits(&[Dir::North, Dir::South]));
        assert_eq!(cell(normal, &info(NORMAL_UP)), Some(up));
        let east = Cell::Ports(bits(&[Dir::North, Dir::South, Dir::Up, Dir::Down]));
        assert_eq!(cell(huge, &info(HUGE_EAST)), Some(east));
        // A pipe joins from those sides only (`connects` looks from the pipe toward the engine).
        use create_engine::fluids::connects;
        assert!(connects(down, Dir::West) && connects(down, Dir::East));
        assert!(!connects(down, Dir::North) && !connects(down, Dir::Up));
        assert!(!connects(east, Dir::West) && connects(east, Dir::Down));
    }
}
