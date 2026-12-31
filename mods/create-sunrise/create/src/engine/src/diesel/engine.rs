//! The diesel engines (`DieselEngineBlockEntity`, `ModularDieselEngineBlockEntity`,
//! `HugeDieselEngineBlockEntity`, and the huge engine's `PoweredEngineShaftBlockEntity`): sources
//! of rotation that burn the fuel in their tank (`IEngine`). D1.
//!
//! Numbers come from the fuel registry ([`super::fuel`]); the server config is the mod's default
//! (`CDGConfig`): analog speed control on, so the throttle is `(15 - signal) / 15` and an engine
//! with fuel is enabled whatever its `powered`; engines are not filled with items. No upgrades
//! are ported yet (`EngineUpgrades.EMPTY`: speed, capacity and burn as they are).
//!
//! # Sleep (`sim-pipeline.md` §1, `diesel-design.md` §3.1)
//!
//! Java's tick does three things: it computes the engine's output and re-activates the source
//! when it differs from the last; it adds `burn × fuel throttle` to a fuel debt; it drains 1 mB
//! each time the debt reaches 1. None of the output's inputs changes by itself between ticks:
//! the fluid (an empty tank or another fluid), the signal, the direction, the line of a modular
//! engine and the huge engine's shaft change only on an event, each of which un-settles the
//! engine ([`Engine::wake`]). A settled engine's turn is a turn by formula
//! ([`Engine::quiet_turn`]): the engine adds the debt and drains its tank itself, on the same
//! ticks and in the same `f32` steps as Java, without the glue; the tick its tank runs dry, it
//! un-settles, so the next turn computes the output again, as Java's next tick would. Overload
//! is read from the network at each turn (as a millstone reads its speed); a change of it gives
//! the engine its full turn. The tank's level is thus always the world's, and nothing is counted
//! "lazily" on a read (`sim-pipeline.md` S2.2: no background arithmetic).
//!
//! With the sleep off (`KUBACHE_SLEEP=0`) every turn is the full one ([`tick`]).

use super::fuel::{EngineKind, PerEngine};
use crate::Block;
use crate::kinetics::{Axis, Dir, Kinetics, Part, convert_to_direction};
use crate::parts::{Settings, StateInfo};
use crate::tank::Fluid;
use crate::world::CreateWorld;
use std::collections::HashMap;

/// `SmartFluidTankBehaviour.single(this, 1000)` of the normal engine; the modular engine's
/// `SmartFluidTank(1000)` (the line's, whatever its length).
pub const TANK: u32 = 1000;
/// The huge engine's tank (`SmartFluidTankBehaviour.single(this, 100)`).
pub const HUGE_TANK: u32 = 100;
/// `ModularDieselEngineBlockEntity.getMaxLength`.
pub const MAX_LENGTH: u8 = 21;

/// Which of the engines (or the huge engine's shaft) a block is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    Modular,
    Huge,
    /// `PoweredEngineShaftBlockEntity`: the shaft the huge engines turn.
    Shaft,
}

impl Kind {
    pub fn of(block: Block) -> Option<Kind> {
        Some(match block {
            Block::CreatedieselgeneratorsDieselEngine => Kind::Normal,
            Block::CreatedieselgeneratorsLargeDieselEngine => Kind::Modular,
            Block::CreatedieselgeneratorsHugeDieselEngine => Kind::Huge,
            Block::CreatedieselgeneratorsPoweredEngineShaft => Kind::Shaft,
            _ => return None,
        })
    }

    fn fuel_kind(self) -> EngineKind {
        match self {
            Kind::Modular => EngineKind::Modular,
            Kind::Huge => EngineKind::Huge,
            Kind::Normal | Kind::Shaft => EngineKind::Normal,
        }
    }

    /// The tank's capacity; the shaft has none.
    pub fn capacity(self) -> u32 {
        match self {
            Kind::Normal | Kind::Modular => TANK,
            Kind::Huge => HUGE_TANK,
            Kind::Shaft => 0,
        }
    }
}

/// What a source block generates, as its part reads it from [`Settings::diesel`]: the RPM along
/// its axis and the stress capacity per RPM (`getGeneratedSpeed`,
/// `calculateAddedStressCapacity`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Output {
    pub speed: f32,
    pub capacity: f32,
}

/// `IEngine`'s fuel cache (`lastCachedFluid` and what `getFuelType` cached for it).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cache {
    /// The fluid's registry id (`FluidStack.isSameFluid`: components aside).
    fluid: &'static str,
    /// None for a fluid that is no fuel (`FuelType.EMPTY`).
    fuel: Option<PerEngine>,
    sound_pitch: f32,
}

/// A huge engine's entry on its shaft (`PoweredEngineShaftBlockEntity.engines`): position,
/// stress capacity, speed.
pub type ShaftEngine = ([i32; 3], f32, f32);

/// One engine's (or engine shaft's) state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Engine {
    pub kind: Kind,
    /// Its block's `facing` (the positive end of the shaft's axis), learned at its full turn.
    pub facing: Option<Dir>,
    /// The tank: fluid and amount (a modular engine's lives in its controller).
    pub tank: Option<(Fluid, u32)>,
    /// `analogSignal`.
    pub signal: u8,
    /// `movementDirection` is 1 (`RotationDirection.COUNTER_CLOCKWISE`).
    pub reverse: bool,
    /// `fuelDebt`: not saved (`read` sets it to 0).
    pub debt: f32,
    cache: Option<Cache>,
    /// `lastSpeed`, `lastCapacity`: the output last made the source's.
    pub last: Output,
    /// `isOverStressed()` as of its last turn (the huge engine's `overStressed`, its shaft's).
    pub over: bool,
    /// A modular engine's line: its controller (None: it is one) and, on the controller, the
    /// line's length (`Height`).
    pub controller: Option<[i32; 3]>,
    pub length: u8,
    /// A modular engine whose line must be formed again (`updateConnectivity`).
    pub reform: bool,
    /// The shaft's engines, its speed and its direction (`movementDirection`, 0 for none).
    pub engines: Vec<ShaftEngine>,
    pub shaft_speed: f32,
    pub shaft_dir: i8,
    /// A huge engine whose last full turn burned (enabled, with its shaft, turning its way).
    pub burns: bool,
    /// Whether its turn may be the formula's: false after any event, until its full turn.
    settled: bool,
    /// Last sound sent to clients. Fuel and redstone can change *between* full turns,
    /// including when the quiet drain consumes the last drop.
    last_sound: (f32, u8),
}

impl Engine {
    pub fn new(kind: Kind) -> Engine {
        Engine {
            kind,
            length: 1,
            reform: kind == Kind::Modular,
            ..Engine::default()
        }
    }

    /// An event changed one of its output's inputs: its next turn is the full one.
    pub fn wake(&mut self) {
        self.settled = false;
    }

    /// Whether its next turn may be the formula's.
    pub fn settled(&self) -> bool {
        self.settled
    }

    /// The walk's question ([`super::Diesel::turn`]): whether the glue has work for it this
    /// tick, and whether its tank changed. `over` is its network's overload now. A settled
    /// engine whose overload did not change takes its turn by formula here, without the glue.
    pub fn busy(&mut self, sleep: bool, over: bool) -> (bool, bool) {
        if !sleep || !self.settled || over != self.over {
            return (true, false);
        }
        // Let the full turn publish silence on the tick that consumes the last
        // fuel. The quiet path cannot send an update to tracking clients.
        if self.last_sound.0 > 0.0
            && (self.kind != Kind::Huge || self.burns)
            && let Some((_, amount)) = self.tank
        {
            let scale = if self.kind == Kind::Modular {
                f32::from(self.length)
            } else {
                1.0
            };
            if self.debt + scale * self.cached_burn() * self.fuel_throttle() >= amount as f32 {
                return (true, false);
            }
        }
        (false, self.quiet_turn())
    }

    /// The tail of Java's tick for a settled engine: the debt and its drains (the output stays,
    /// as nothing it reads changed). True when the tank changed. An engine whose tank runs dry
    /// un-settles: its next tick computes its output again.
    pub fn quiet_turn(&mut self) -> bool {
        let drained = match self.kind {
            Kind::Normal => self.burn_normal(),
            Kind::Modular => self.controller.is_none() && self.burn_modular(),
            // As its last full turn found it (`HugeDieselEngineBlockEntity.tick`): nothing it
            // read there changed since.
            Kind::Huge => self.burns && self.burn(1.0),
            Kind::Shaft => false,
        };
        if drained && self.tank.is_none() {
            self.settled = false;
        }
        drained
    }

    /// `getFuelType` and `validFS`: the fuel of its tank, None when empty or not a fuel. The
    /// cache follows the fluid, as Java's does (it stays while the tank is empty).
    fn fuel(&mut self) -> Option<PerEngine> {
        let (fluid, _) = self.tank?;
        let id = fluid.id();
        if self.cache.is_none_or(|c| c.fluid != id) {
            let fuels = super::fuel::fuels();
            let t = fuels.of(id);
            self.cache = Some(Cache {
                fluid: id,
                fuel: (!t.id.is_empty()).then(|| t.generated(self.kind.fuel_kind())),
                sound_pitch: t.sound_pitch,
            });
        }
        self.cache?.fuel
    }

    /// `cachedBurnRate`: what the cache holds, stale or not.
    fn cached_burn(&self) -> f32 {
        self.cache.and_then(|c| c.fuel).map_or(0.0, |f| f.burn_rate)
    }

    /// Unrounded increment used by a settled, powered tank controller.
    /// Discard this sample on any fuel, throttle, load or assembly change.
    pub fn settled_burn_rate(&self) -> Option<f32> {
        if !self.settled
            || self.over
            || self.controller.is_some()
            || self.reform
            || self.cache?.fluid != self.tank?.0.id()
        {
            return None;
        }
        let scale = match self.kind {
            Kind::Normal => 1.0,
            Kind::Modular if (1..=MAX_LENGTH).contains(&self.length) => f32::from(self.length),
            _ => return None,
        };
        let rate = scale * self.cached_burn() * self.fuel_throttle();
        (rate.is_finite() && rate > 0.0).then_some(rate)
    }

    /// `getFuelSoundPitch`.
    pub fn sound_pitch(&self) -> f32 {
        self.cache.map_or(0.0, |c| c.sound_pitch)
    }

    /// `getThrottle` (analog speed control).
    pub fn throttle(&self) -> f32 {
        (15 - i32::from(self.signal)) as f32 / 15.0
    }

    /// `getFuelThrottle`.
    pub fn fuel_throttle(&self) -> f32 {
        let t = self.throttle();
        if t == 0.0 { 0.0 } else { 0.25 + t * 0.75 }
    }

    /// `enabled()` with analog control: fuel in the tank.
    pub fn enabled(&mut self) -> bool {
        self.fuel().is_some()
    }

    /// `movementDirection.getValue() == 1 ? -1 : 1`.
    fn sign(&self) -> f32 {
        if self.reverse { -1.0 } else { 1.0 }
    }

    /// `fuelDebt += multiplier * cachedBurnRate * getFuelThrottle(); while (fuelDebt >= 1)
    /// drain(1)`. True when it drained.
    fn burn(&mut self, multiplier: f32) -> bool {
        self.debt += multiplier * self.cached_burn() * self.fuel_throttle();
        let mut drained = false;
        while self.debt >= 1.0 {
            if let Some((f, n)) = self.tank {
                self.tank = (n > 1).then_some((f, n - 1));
                drained = true;
            }
            self.debt -= 1.0;
        }
        drained
    }

    /// The normal engine's burn: `enabled() && !isOverStressed()`.
    fn burn_normal(&mut self) -> bool {
        self.enabled() && !self.over && self.burn(1.0)
    }

    /// The modular controller's burn: `isOverStressed()` returns first; the rest burns with the
    /// cache it has (`length * cachedBurnRate * …`), fuel or not.
    fn burn_modular(&mut self) -> bool {
        !self.over && self.burn(f32::from(self.length))
    }

    /// `DieselEngineBlockEntity.getGeneratedSpeed`.
    fn generated_speed(&mut self, facing: Dir) -> f32 {
        let Some(f) = self.fuel() else {
            return 0.0;
        };
        let t = self.throttle();
        if t == 0.0 {
            return 0.0;
        }
        convert_to_direction(self.sign() * f.speed * t, facing)
    }

    /// The output the normal engine's tick computes (`currentSpeed`, `currentCapacity`).
    pub fn normal_output(&mut self, facing: Dir) -> Output {
        let mut out = Output::default();
        if let Some(f) = self.fuel() {
            let t = self.throttle();
            if t != 0.0 || self.last.speed != 0.0 {
                let base_speed = f.speed * t;
                out.capacity = (fuel_capacity(f) * f.speed * t) / base_speed.max(0.01);
                out.speed = self.generated_speed(facing);
            }
        }
        out
    }

    /// The output the modular controller's tick computes.
    pub fn modular_output(&mut self, facing: Dir) -> Output {
        let mut out = Output::default();
        if let Some(f) = self.fuel() {
            let t = self.throttle();
            if t != 0.0 {
                let base_speed = f.speed * t;
                out.capacity = (fuel_capacity(f) * f.speed * t * f32::from(self.length))
                    / base_speed.max(0.01);
                out.speed = if self.controller.is_none() {
                    self.generated_speed(facing)
                } else {
                    0.0
                };
            }
        }
        out
    }

    /// What a huge engine gives its shaft (`shaft.update`): direction, capacity, speed; None
    /// when it gives nothing (`enabled() && getThrottle() > 0` fails).
    pub fn huge_entry(&mut self) -> Option<(i8, f32, f32)> {
        let f = self.fuel()?;
        let t = self.throttle();
        (t > 0.0).then(|| {
            (
                if self.reverse { -1 } else { 1 },
                fuel_capacity(f) * t,
                f.speed * t,
            )
        })
    }

    /// The shaft's output (`getGeneratedSpeed`, `calculateAddedStressCapacity`).
    pub fn shaft_output(&self) -> Output {
        Output {
            speed: f32::from(self.shaft_dir) * self.shaft_speed,
            capacity: if self.shaft_dir == 0 {
                0.0
            } else {
                self.engines.iter().map(|e| e.1).sum()
            },
        }
    }

    /// `PoweredEngineShaftBlockEntity.update`. True when the shaft re-activates.
    pub fn shaft_update(&mut self, at: [i32; 3], dir: i8, stress: f32, speed: f32) -> bool {
        if let Some(i) = self.engines.iter().position(|e| e.0 == at) {
            if self.engines[i].1 == stress && self.engines[i].2 == speed {
                return false;
            }
            self.engines.remove(i);
        }
        self.engines.push((at, stress, speed));
        self.shaft_speed = self
            .engines
            .iter()
            .map(|e| e.2)
            .fold(0.0, |m, s| if s > m { s } else { m });
        self.shaft_dir = dir;
        true
    }

    /// `PoweredEngineShaftBlockEntity.removeGenerator`. True when the shaft re-activates.
    pub fn shaft_remove(&mut self, at: [i32; 3]) -> bool {
        let before = self.engines.len();
        self.engines.retain(|e| e.0 != at);
        if self.engines.is_empty() {
            self.shaft_dir = 0;
            self.shaft_speed = 0.0;
        }
        self.engines.len() != before
    }

    fn sound_changed(&mut self) -> bool {
        let pitch = self.heard();
        let length = if pitch > 0.0 && self.kind == Kind::Modular {
            self.length
        } else {
            0
        };
        let next = (pitch, length);
        std::mem::replace(&mut self.last_sound, next) != next
    }

    /// What its clients hear (`tickClient`): its sound's pitch, 0 when silent.
    pub fn heard(&mut self) -> f32 {
        let t = self.throttle();
        let on = match self.kind {
            Kind::Normal | Kind::Modular => {
                self.controller.is_none() && self.enabled() && t > 0.0 && !self.over
            }
            // The huge engine plays while enabled, at half the pitch.
            Kind::Huge => self.enabled(),
            Kind::Shaft => false,
        };
        if !on {
            return 0.0;
        }
        let half = if self.kind == Kind::Huge { 0.5 } else { 1.0 };
        self.sound_pitch() * half * t
    }
}

/// `getFuelCapacity`: `strength / speed` (0 for speed 0).
fn fuel_capacity(f: PerEngine) -> f32 {
    if f.speed == 0.0 {
        0.0
    } else {
        f.strength / f.speed
    }
}

/// The kinetic part of the mod's block `block` (`parts::parts`), its output read from
/// `settings.diesel`:
/// - the normal engine (`DirectionalKineticBlock`): a shaft along its facing;
/// - the modular engine (`HorizontalKineticBlock`): a shaft along its facing, the line's
///   controller the source;
/// - the huge engine: `HugeDieselEngineBlock` is a plain block with no shaft; the port gives it
///   a part that joins nothing, so that it keeps its block entity and its turn;
/// - the huge engine's shaft (`PoweredShaftBlock`): a shaft along its axis.
pub fn part(block: Block, s: &StateInfo, settings: &Settings) -> Option<Part> {
    let out = settings.diesel;
    let source = |p: Part| Part {
        generated: out.speed,
        capacity: out.capacity,
        ..p
    };
    match Kind::of(block)? {
        Kind::Normal | Kind::Modular => s.facing.map(|f| source(Part::shaft(f.axis()))),
        Kind::Huge => s.facing.map(|f| Part {
            shafts: 0,
            ..Part::shaft(f.axis())
        }),
        Kind::Shaft => s.axis.map(|a| source(Part::shaft(a))),
    }
}

/// The position `n` blocks from `pos` toward `d`.
pub fn step(pos: [i32; 3], d: Dir, n: i32) -> [i32; 3] {
    let o = d.offset();
    [pos[0] + o[0] * n, pos[1] + o[1] * n, pos[2] + o[2] * n]
}

/// The shaft a huge engine facing `facing` at `pos` turns (`getShaft`: two blocks ahead).
pub fn shaft_of(pos: [i32; 3], facing: Dir) -> [i32; 3] {
    step(pos, facing, 2)
}

/// The state, block and decoded state at `pos`, when it is a kinetic block.
fn block_at(w: &CreateWorld, dim: usize, pos: [i32; 3]) -> Option<(u32, Block, StateInfo)> {
    let state = *w.dims[dim].states.get(&pos)?;
    let (block, info) = w.table.get(state)?;
    Some((state, block, *info))
}

/// An engine shaft placed at `at` (a huge engine made it of a plain shaft): the huge engines two
/// blocks away take a turn, so those that face it join it (`PoweredEngineShaftBlockEntity`'s
/// engines find it in their next tick in Java; ours sleep until an event).
pub fn shaft_placed(engines: &mut HashMap<[i32; 3], Engine>, at: [i32; 3]) {
    for d in Dir::ALL {
        if let Some(e) = engines.get_mut(&step(at, d, 2))
            && e.kind == Kind::Huge
        {
            e.wake();
        }
    }
}

/// A pick on the engine's rotation direction (`movementDirection.setValue` and its callback):
/// a normal engine takes it (`reActivateSource`); a modular line's controller and members all
/// take it (`ModularDieselEngineBlockEntity.onDirectionChanged`); a huge engine's shaft's engines
/// all take it (`HugeDieselEngineBlockEntity.onDirectionChanged`), or the engine alone without a
/// shaft. Returns the engines whose value changed (to be saved and synced).
pub fn set_direction(
    engines: &mut HashMap<[i32; 3], Engine>,
    pos: [i32; 3],
    reverse: bool,
) -> Vec<[i32; 3]> {
    let Some(e) = engines.get(&pos) else {
        return Vec::new();
    };
    let mut all = vec![pos];
    match e.kind {
        Kind::Modular => {
            let c = tank_at(engines, pos);
            if let Some(ce) = engines.get(&c) {
                all = match ce.facing {
                    Some(f) => {
                        let along = Dir::from_axis(f.axis(), true);
                        (0..i32::from(ce.length.max(1)))
                            .map(|i| step(c, along, i))
                            .collect()
                    }
                    None => vec![c, pos],
                };
            }
        }
        Kind::Huge => {
            if let Some(f) = e.facing
                && let Some(s) = engines.get(&shaft_of(pos, f))
                && s.kind == Kind::Shaft
                && !s.engines.is_empty()
            {
                all = s.engines.iter().map(|e| e.0).collect();
                if !all.contains(&pos) {
                    all.push(pos);
                }
            }
        }
        Kind::Normal | Kind::Shaft => {}
    }
    let mut changed = Vec::new();
    for p in all {
        if let Some(e) = engines.get_mut(&p)
            && e.kind != Kind::Shaft
            && e.reverse != reverse
        {
            e.reverse = reverse;
            e.settled = false;
            changed.push(p);
        }
    }
    changed
}

/// An engine or engine shaft read from a save, its fields in place: before its first tick it
/// takes the output it had at once, as a Java engine's `getGeneratedSpeed` reads its loaded
/// fields. The network restores its saved total at the first tick and takes out each source's
/// own share by its generated speed then (`addSilently`); with 0 there the share would count
/// twice. A huge engine's share is its shaft's. Read later (`/data` on a running engine), its
/// next turn publishes what changed (the glue keeps its last output).
pub fn restore(w: &mut CreateWorld, dim: usize, pos: [i32; 3]) {
    let Some((_, block, info)) = block_at(w, dim, pos) else {
        return;
    };
    if !w.dims[dim].kinetics.before_first_tick(pos) {
        return;
    }
    let Some(e) = w.dims[dim].diesel.engines.get_mut(&pos) else {
        return;
    };
    let out = match Kind::of(block) {
        Some(Kind::Normal) | Some(Kind::Modular) if e.controller.is_none() => {
            let Some(facing) = info.facing else {
                return;
            };
            e.facing = Some(facing);
            let out = if e.kind == Kind::Normal {
                e.normal_output(facing)
            } else {
                e.modular_output(facing)
            };
            e.last = out;
            out
        }
        Some(Kind::Shaft) => e.shaft_output(),
        _ => return,
    };
    w.restore_diesel_output(dim, pos, out);
}

/// Older saves can have a modular line driven by a former controller. Once
/// demoted it no longer generates speed, so first-tick validation would stop
/// it and break the still-turning neighbours. Reverse only a complete saved
/// path to that obsolete source, never a path to an external drive.
pub(crate) fn repair_saved_line(
    engines: &HashMap<[i32; 3], Engine>,
    kinetics: &mut Kinetics,
    pos: [i32; 3],
) {
    let Some(member) = engines.get(&pos).filter(|e| e.kind == Kind::Modular) else {
        return;
    };
    let head = member.controller.unwrap_or(pos);
    let Some(controller) = engines.get(&head) else {
        return;
    };
    let Some(facing) = controller.facing else {
        return;
    };
    if controller.controller.is_some() || controller.length < 2 || controller.last.speed == 0.0 {
        return;
    }
    let Some(first) = kinetics.saved_state(head) else {
        return;
    };
    let Some(net) = first.network else {
        return;
    };
    let along = Dir::from_axis(facing.axis(), true);
    if first.speed != controller.last.speed
        || first.source != Some(step(head, along, 1))
        || !kinetics.before_first_tick(head)
    {
        return;
    }

    let mut path = Vec::new();
    let mut prev = head;
    for _ in 1..controller.length {
        let next = step(prev, along, 1);
        let Some(saved) = kinetics.saved_state(next) else {
            return;
        };
        let Some(other) = saved.network else {
            return;
        };
        if !kinetics.before_first_tick(next)
            || !engines
                .get(&next)
                .is_some_and(|e| e.kind == Kind::Modular && e.controller == Some(head))
            || other.id != net.id
            || saved.speed != first.speed
        {
            return;
        }
        path.push(next);
        if saved.source.is_none() {
            if net.id == crate::kinetics::network_id(next) && other.added_capacity > 0.0 {
                kinetics.reroot_saved_path(head, &path);
            }
            return;
        }
        if saved.source != Some(step(next, along, 1)) {
            return;
        }
        prev = next;
    }
}

/// Makes `out` the output of the source at `pos` (`reActivateSource`).
fn publish(w: &mut CreateWorld, dim: usize, pos: [i32; 3], out: Output) {
    if let Some((state, _, _)) = block_at(w, dim, pos) {
        let settings = Settings {
            diesel: out,
            ..Settings::default()
        };
        w.set_settings(dim, pos, state, settings);
        crate::probe::DIESEL_OUTPUTS.add(1);
    }
}

/// Whether the network of the part at `pos` is overstressed.
pub fn overstressed(kinetics: &Kinetics, pos: [i32; 3]) -> bool {
    kinetics.theoretical(pos).is_some_and(|t| t.1)
}

/// The position whose network an engine's overload is read from: its own, the huge engine's
/// shaft's.
pub fn load_at(e: &Engine, pos: [i32; 3]) -> [i32; 3] {
    match (e.kind, e.facing) {
        (Kind::Huge, Some(f)) => shaft_of(pos, f),
        _ => pos,
    }
}

/// What a full turn changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turned {
    /// The tank lost fuel.
    pub drained: bool,
    /// What its clients hear (on, pitch) changed.
    pub heard: bool,
}

/// The engine's full turn: Java's tick on the server (output, re-activation, burn).
pub fn tick(w: &mut CreateWorld, dim: usize, pos: [i32; 3]) -> Turned {
    let mut turned = Turned::default();
    let Some((_, block, info)) = block_at(w, dim, pos) else {
        return turned;
    };
    let Some(kind) = Kind::of(block) else {
        return turned;
    };
    let facing = if kind == Kind::Shaft {
        info.axis.map(|a| Dir::from_axis(a, true))
    } else {
        info.facing
    };
    let Some(facing) = facing else {
        return turned;
    };
    if kind == Kind::Modular
        && w.dims[dim]
            .diesel
            .engines
            .get(&pos)
            .is_some_and(|e| e.reform)
    {
        form_line(w, dim, pos, facing.axis());
    }
    let d = &mut w.dims[dim];
    let Some(e) = d.diesel.engines.get_mut(&pos) else {
        return turned;
    };
    e.facing = Some(facing);
    e.settled = true;
    let over = overstressed(&d.kinetics, load_at(e, pos));
    let out = match kind {
        Kind::Normal | Kind::Modular => {
            if e.controller.is_some() {
                turned.heard = e.sound_changed();
                return turned;
            }
            let out = if kind == Kind::Normal {
                e.normal_output(facing)
            } else {
                e.modular_output(facing)
            };
            e.over = over;
            let changed = out != e.last;
            e.last = out;
            turned.drained = if kind == Kind::Normal {
                e.burn_normal()
            } else {
                e.burn_modular()
            };
            if e.tank.is_none() && turned.drained {
                e.settled = false;
            }
            turned.heard = e.sound_changed();
            changed.then_some(out)
        }
        Kind::Huge => {
            turned = huge_tick(w, dim, pos, facing, over);
            if let Some(e) = w.dims[dim].diesel.engines.get_mut(&pos) {
                turned.heard = e.sound_changed();
            }
            None
        }
        Kind::Shaft => None,
    };
    if let Some(out) = out {
        publish(w, dim, pos, out);
    }
    turned
}

/// `HugeDieselEngineBlockEntity.tick` on the server.
fn huge_tick(w: &mut CreateWorld, dim: usize, pos: [i32; 3], facing: Dir, over: bool) -> Turned {
    let mut turned = Turned::default();
    let at = shaft_of(pos, facing);
    let engines = &mut w.dims[dim].diesel.engines;
    let has_shaft = engines.get(&at).is_some_and(|s| s.kind == Kind::Shaft);
    let Some(e) = engines.get_mut(&pos) else {
        return turned;
    };
    e.over = has_shaft && over;
    e.burns = false;
    let entry = e.huge_entry();
    let reverse = e.reverse;
    let over = e.over;
    if !has_shaft {
        return turned;
    }
    let mut shaft_changed = false;
    let Some(s) = engines.get_mut(&at) else {
        return turned;
    };
    let shaft_dir = s.shaft_dir;
    shaft_changed |= match entry {
        Some((dir, stress, speed)) => s.shaft_update(pos, dir, stress, speed),
        None => s.shaft_remove(pos),
    };
    if !over && let Some((dir, _, _)) = entry {
        if shaft_dir != 0 && shaft_dir != dir {
            // A shaft another engine turns the other way: this one leaves it and turns all its
            // engines its own way (`onDirectionChanged`).
            shaft_changed |= s.shaft_remove(pos);
            let others: Vec<[i32; 3]> = s.engines.iter().map(|e| e.0).collect();
            for p in others {
                if let Some(o) = engines.get_mut(&p) {
                    o.reverse = reverse;
                    o.settled = false;
                }
            }
            // It joins again once the shaft is free of the other way (Java ticks it again).
            if let Some(e) = engines.get_mut(&pos) {
                e.settled = false;
            }
        } else if let Some(e) = engines.get_mut(&pos) {
            e.burns = true;
            turned.drained = e.burn(1.0);
            if e.tank.is_none() && turned.drained {
                e.settled = false;
            }
        }
    }
    if shaft_changed {
        let out = engines
            .get(&at)
            .map(Engine::shaft_output)
            .unwrap_or_default();
        publish(w, dim, at, out);
    }
    turned
}

/// A modular engine at `pos` on `axis` forms its line again (`ConnectivityHandler.formMulti`
/// for a line one block wide): the run of modular engines on that axis through it, from its
/// lowest end, in lines of up to [`MAX_LENGTH`], each controlled by its lowest block. A line's
/// tank is its controller's; the tanks of controllers that join another line pour into its
/// controller's (same fluid, up to its capacity).
pub fn form_line(w: &mut CreateWorld, dim: usize, pos: [i32; 3], axis: Axis) {
    let along = Dir::from_axis(axis, true);
    let member = |w: &CreateWorld, p: [i32; 3]| {
        block_at(w, dim, p).is_some_and(|(_, b, i)| {
            b == Block::CreatedieselgeneratorsLargeDieselEngine
                && i.facing.is_some_and(|f| f.axis() == axis)
        }) && w.dims[dim].diesel.engines.contains_key(&p)
    };
    let mut start = pos;
    while member(w, step(start, along, -1)) {
        start = step(start, along, -1);
    }
    let mut run = Vec::new();
    let mut p = start;
    while member(w, p) {
        run.push(p);
        p = step(p, along, 1);
    }
    let engines = &mut w.dims[dim].diesel.engines;
    let mut demoted = Vec::new();
    for line in run.chunks(usize::from(MAX_LENGTH)) {
        let controller = line[0];
        let mut tank = engines
            .get(&controller)
            .and_then(|e| if e.controller.is_none() { e.tank } else { None });
        for &m in &line[1..] {
            let Some(e) = engines.get_mut(&m) else {
                continue;
            };
            if e.controller.is_none()
                && let Some((f, n)) = e.tank
            {
                crate::fluid_handler::fill_tank(&mut tank, TANK, f, n);
            }
            if e.controller != Some(controller) {
                e.controller = Some(controller);
                e.settled = false;
            }
            e.length = 1;
            e.reform = false;
            e.tank = None;
            if e.last != Output::default() {
                e.last = Output::default();
                demoted.push(m);
            }
        }
        if let Some(c) = engines.get_mut(&controller) {
            let length = line.len() as u8;
            if c.controller.is_some() || c.length != length {
                c.settled = false;
            }
            c.controller = None;
            c.length = length;
            c.reform = false;
            c.tank = tank;
        }
    }
    // Clear the actual shaft output too, before the new controller starts.
    for pos in demoted {
        publish(w, dim, pos, Output::default());
    }
}

/// The position holding the tank of the engine at `pos`: a modular engine's controller, else
/// `pos`.
pub fn tank_at(engines: &HashMap<[i32; 3], Engine>, pos: [i32; 3]) -> [i32; 3] {
    engines
        .get(&pos)
        .and_then(|e| (e.kind == Kind::Modular).then_some(e.controller).flatten())
        .unwrap_or(pos)
}

/// The engine `gone` at `pos` was removed: the shaft it turned forgets it, a modular line it was
/// part of forms again around the gap, a removed shaft wakes its engines. Returns a shaft whose
/// output must be published again ([`shaft_turn`]).
pub fn removed(
    engines: &mut HashMap<[i32; 3], Engine>,
    pos: [i32; 3],
    gone: &Engine,
) -> Option<[i32; 3]> {
    match gone.kind {
        Kind::Huge => {
            let at = shaft_of(pos, gone.facing?);
            let s = engines.get_mut(&at)?;
            if s.kind == Kind::Shaft && s.shaft_remove(pos) {
                s.settled = false;
                return Some(at);
            }
        }
        Kind::Shaft => {
            for (p, _, _) in &gone.engines {
                if let Some(e) = engines.get_mut(p) {
                    e.wake();
                }
            }
        }
        Kind::Modular => {
            let along = Dir::from_axis(gone.facing?.axis(), true);
            for n in 1..=i32::from(MAX_LENGTH) {
                for d in [along, along.opposite()] {
                    if let Some(e) = engines.get_mut(&step(pos, d, n))
                        && e.kind == Kind::Modular
                    {
                        e.reform = true;
                        e.settled = false;
                    }
                }
            }
        }
        Kind::Normal => {}
    }
    None
}

/// A shaft whose engine was removed re-activates (`removeGenerator`): its output from the
/// engines it has left.
pub fn shaft_turn(w: &mut CreateWorld, dim: usize, at: [i32; 3]) {
    let Some(s) = w.dims[dim].diesel.engines.get_mut(&at) else {
        return;
    };
    if s.kind != Kind::Shaft || s.settled {
        return;
    }
    s.settled = true;
    let out = s.shaft_output();
    publish(w, dim, at, out);
}

#[cfg(test)]
mod tests;
