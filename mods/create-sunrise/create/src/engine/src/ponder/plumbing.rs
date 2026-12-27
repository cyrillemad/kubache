//! Create's fluids inside of a scene. The pipes run by the engine's own `fluids::runtime`: a
//! `PonderLevel` is a client level whose block entities are `isVirtual`, and those move fluids as
//! a server's do. Tanks, spouts, drains and hose pulleys keep what they hold in their `Machine`.

use super::geom::{Pos, Selection, V3, at, v3};
use super::machines::{Basin, Machine, beside, dir, direction, stack};
use super::scene::Spawn;
use super::world::{State, World};
use crate::drain;
use crate::fluids::runtime::{Face, Host, Pump, Transport, sides};
use crate::fluids::transport::{
    FluidTransportBehaviour, SavedConnection, SavedFlow, Source, UpdatePhase,
};
use crate::fluids::{self, Cell, Gate, Piped, Pointer, Rim, SmartFilter};
use crate::hose;
use crate::kinetics::{Axis, Dir};
use crate::open_end;
use crate::schematic::Nbt;
use crate::spout::{self, FILLING_TIME};
use crate::tank::{Fluid, Multi, Tank, fill_state};
use std::collections::{BTreeMap, HashMap};

type Data = BTreeMap<String, Nbt>;
type Cube = [i32; 3];

/// A basin's tank (`SmartFluidTankBehaviour(.., 2, 1000, ..)`), two in and two out.
pub const BASIN_CAPACITY: u32 = 1000;
/// `PipeConnection.IDLE_PARTICLE_SPAWN_CHANCE`.
const IDLE_CHANCE: f32 = 1.0 / 1000.0;
/// `PipeConnection.RIM_RADIUS`.
const RIM_RADIUS: f64 = 1.0 / 4.0 + 1.0 / 64.0;

/// `SmartFluidTankBehaviour.TankSegment`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cistern {
    pub tank: Tank,
    /// `fluidLevel`, the tick before and now, of its capacity.
    pub level: [f32; 2],
    /// `renderedFluid`: what it last held.
    pub shown: Option<Fluid>,
}

impl Cistern {
    fn read(nbt: &Nbt) -> Cistern {
        let tank = child(nbt, "TankContent").map(contents).unwrap_or_default();
        let level = match child(nbt, "Level").and_then(|l| child(l, "Value")) {
            Some(Nbt::Float(v)) => f32::from_bits(*v),
            _ => 0.0,
        };
        Cistern {
            tank,
            level: [level; 2],
            shown: tank.fluid,
        }
    }
    pub(super) fn tick(&mut self, capacity: u32) {
        self.shown = self.tank.fluid.or(self.shown);
        self.level[0] = self.level[1];
        chase(
            &mut self.level[1],
            self.tank.amount as f32 / capacity as f32,
            0.25,
        );
    }
    /// The fluid drawn and how much of it, `pt` into the tick; None when there is too little.
    pub fn drawn(&self, capacity: u32, pt: f32) -> Option<(Fluid, u32)> {
        let units = lerp(self.level, pt) * capacity as f32;
        (units >= 1.0).then_some((self.shown?, units as u32))
    }
}

/// `FluidTankBlockEntity` and `CreativeFluidTankBlockEntity`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vat {
    /// From this block to its controller; None for the controller.
    pub controller: Option<Cube>,
    pub multi: Multi,
    pub creative: bool,
    /// `fluidLevel`, the tick before and now.
    pub level: [f32; 2],
}

impl Vat {
    fn fill_state(&self) -> f32 {
        fill_state(&self.shown())
    }
    /// The tank as it is drawn: a creative one is full of what it gives.
    pub fn shown(&self) -> Multi {
        let mut m = self.multi;
        if self.creative && m.tank.fluid.is_some() {
            m.tank.amount = m.capacity();
        }
        m
    }
}

/// `SpoutBlockEntity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spout {
    pub tank: Cistern,
    /// `processingTicks`: -1 at rest.
    pub ticks: i32,
}

/// `ItemDrainBlockEntity`: its tank is `cistern`, the drain's own `fluid` following it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drain {
    pub cistern: Cistern,
    pub work: drain::Drain,
}

/// `HosePulleyBlockEntity`.
#[derive(Clone, Debug, Default)]
pub struct Pulley {
    pub hose: hose::Hose,
    /// `offset` a tick ago.
    pub prev: f32,
}

impl PartialEq for Pulley {
    fn eq(&self, o: &Pulley) -> bool {
        self.prev == o.prev && self.hose.offset == o.hose.offset && self.hose.tank == o.hose.tank
    }
}

/// `FluidValveBlockEntity.pointer` and where it stood a tick ago.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Valve {
    pub pointer: Pointer,
    pub prev: f32,
}

/// The pipes of a scene.
#[derive(Clone, Debug, Default)]
pub(super) struct Plumbing {
    transport: Transport,
    /// How far each flow was before its pipe's last tick.
    before: HashMap<(Cube, Dir), f32>,
    /// `Level.getGameTime`.
    clock: i64,
}

/// A flow in a pipe, as its renderer takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stream {
    pub side: Dir,
    pub fluid: Fluid,
    pub inbound: bool,
    pub open: bool,
    /// The tick before and now.
    pub progress: [f32; 2],
}

fn lerp(v: [f32; 2], pt: f32) -> f32 {
    v[0] + (v[1] - v[0]) * pt
}

/// `Chaser.EXP`.
fn chase(v: &mut f32, target: f32, speed: f32) {
    *v += (target - *v) * speed;
    if (target - *v).abs() < 1.0 / 512.0 {
        *v = target;
    }
}

fn pos(p: Cube) -> Pos {
    at(p[0], p[1], p[2])
}

// What structures save.

fn child<'a>(nbt: &'a Nbt, key: &str) -> Option<&'a Nbt> {
    match nbt {
        Nbt::Compound(c) => c.get(key),
        _ => None,
    }
}

fn number(nbt: Option<&Nbt>) -> i32 {
    match nbt {
        Some(Nbt::Byte(v)) => i32::from(*v),
        Some(Nbt::Short(v)) => i32::from(*v),
        Some(Nbt::Int(v)) => *v,
        _ => 0,
    }
}

/// `FluidStack`: `id` and `amount`, or `FluidName` and `Amount` in structures saved before
/// 1.20.5.
fn fluid_stack(nbt: &Nbt) -> Option<(Fluid, u32)> {
    let (id, amount) = match (child(nbt, "id"), child(nbt, "FluidName")) {
        (Some(id), _) => (id, "amount"),
        (_, Some(id)) => (id, "Amount"),
        _ => return None,
    };
    let Nbt::String(id) = id else { return None };
    // Create's milk became NeoForge's.
    let id = if id == "create:milk" {
        "minecraft:milk"
    } else {
        id
    };
    let amount = u32::try_from(number(child(nbt, amount))).ok()?;
    (amount > 0).then_some((Fluid::of_registry_id(id)?, amount))
}

/// `FluidTank.readFromNBT`.
fn contents(nbt: &Nbt) -> Tank {
    fluid_stack(child(nbt, "Fluid").unwrap_or(nbt))
        .map(|(fluid, amount)| Tank {
            fluid: Some(fluid),
            amount,
        })
        .unwrap_or_default()
}

fn block_pos(nbt: Option<&Nbt>) -> Option<Cube> {
    match nbt? {
        Nbt::IntArray(v) => v.as_slice().try_into().ok(),
        c @ Nbt::Compound(_) => Some(["X", "Y", "Z"].map(|k| number(child(c, k)))),
        _ => None,
    }
}

fn cisterns(nbt: &Data, key: &str) -> Vec<Cistern> {
    match nbt.get(key) {
        Some(Nbt::List(l)) => l.iter().map(Cistern::read).collect(),
        _ => Vec::new(),
    }
}

/// The saved sides of a pipe (`FluidTransportBehaviour.read`).
fn connections(nbt: &Data) -> Vec<(Dir, SavedConnection)> {
    let float = |n: Option<&Nbt>| match n {
        Some(Nbt::Float(v)) => f32::from_bits(*v),
        _ => 0.0,
    };
    super::geom::Face::ALL
        .into_iter()
        .filter_map(|f| {
            let c = nbt.get(f.name())?;
            let pressure = match child(c, "Pressure") {
                Some(Nbt::List(p)) => Some([float(p.first()), float(p.get(1))]),
                _ => None,
            };
            let flow = child(c, "Flow").and_then(|f| {
                let (fluid, _) = fluid_stack(child(f, "Fluid").unwrap_or(f))?;
                Some(SavedFlow {
                    fluid,
                    inbound: number(child(f, "In")) != 0,
                    progress: child(f, "Progress").map(|p| float(child(p, "Value"))),
                })
            });
            let saved = SavedConnection {
                pressure,
                open_end: None,
                flow,
            };
            Some((dir(f), saved))
        })
        .collect()
}

/// What a block entity that holds fluids starts with; None for the others.
pub(super) fn machine(ty: &str, nbt: &Data) -> Option<Machine> {
    Some(match ty {
        "fluid_tank" | "creative_fluid_tank" => {
            let here = block_pos(nbt.get("LastKnownPos")).unwrap_or_default();
            let size = |k: &str| u8::try_from(number(nbt.get(k)).max(1)).unwrap_or(1);
            let mut vat = Vat {
                controller: block_pos(nbt.get("Controller"))
                    .map(|c| [0, 1, 2].map(|i| c[i] - here[i])),
                multi: Multi {
                    width: size("Size"),
                    height: size("Height"),
                    window: !nbt.contains_key("Window") || number(nbt.get("Window")) != 0,
                    tank: nbt.get("TankContent").map(contents).unwrap_or_default(),
                },
                creative: ty == "creative_fluid_tank",
                level: [0.0; 2],
            };
            vat.level = [vat.fill_state(); 2];
            Machine::Tank(vat)
        }
        "spout" => Machine::Spout(Spout {
            tank: cisterns(nbt, "Tanks").first().copied().unwrap_or_default(),
            ticks: match nbt.get("ProcessingTicks") {
                Some(t) => number(Some(t)),
                None => -1,
            },
        }),
        "item_drain" => {
            let cistern = cisterns(nbt, "Tanks").first().copied().unwrap_or_default();
            Machine::Drain(Drain {
                cistern,
                ..Drain::default()
            })
        }
        "hose_pulley" => {
            let offset = match nbt.get("Offset").and_then(|o| child(o, "Value")) {
                Some(Nbt::Float(v)) => f32::from_bits(*v),
                _ => 0.0,
            };
            Machine::Hose(Pulley {
                hose: hose::Hose {
                    offset,
                    moving: true,
                    tank: nbt.get("Tank").map(contents).unwrap_or_default(),
                    ..hose::Hose::default()
                },
                prev: offset,
            })
        }
        "fluid_valve" => {
            let of = |k: &str| match nbt.get("Pointer").and_then(|p| child(p, k)) {
                Some(Nbt::Float(v)) => f32::from_bits(*v),
                _ => 0.0,
            };
            let pointer = Pointer {
                value: of("Value"),
                target: of("Target"),
                speed: of("Speed"),
            };
            Machine::Valve(Valve {
                pointer,
                prev: pointer.value,
            })
        }
        "basin" => {
            let mut fluids = [Cistern::default(); 4];
            for (key, from) in [("InputTanks", 0), ("OutputTanks", 2)] {
                let saved = cisterns(nbt, key).into_iter();
                (fluids[from..from + 2].iter_mut().zip(saved)).for_each(|(f, s)| *f = s);
            }
            let mut basin = Basin::default();
            basin.fluids = fluids;
            Machine::Basin(basin)
        }
        _ => return None,
    })
}

// Blocks as pipes see them.

/// A fluid block's fluid and `level`.
pub(super) fn liquid(s: &State) -> Option<(Fluid, u8)> {
    let fluid = match s.name.as_str() {
        "minecraft:water" => Fluid::Water,
        "minecraft:lava" => Fluid::Lava,
        "create:honey" => Fluid::Honey,
        "create:chocolate" => Fluid::Chocolate,
        _ => return None,
    };
    let level = s.get("level").and_then(|l| l.parse().ok()).unwrap_or(0);
    Some((fluid, level))
}

fn waterloggable(s: &State) -> bool {
    ["shaft", "cogwheel"]
        .iter()
        .any(|n| s.name.starts_with("create:") && s.name.ends_with(n) && !s.name.contains("cased"))
}

fn open_sides(s: &State, default: bool) -> u8 {
    super::geom::Face::ALL
        .into_iter()
        .filter(|f| s.get(f.name()).map_or(default, |v| v == "true"))
        .fold(0, |m, f| m | dir(f).bit())
}

/// The kind of pipe a block is (`PipeAttachmentModel`); `Piped::Other` for the rest.
fn piped(s: Option<&State>) -> Piped {
    let other = |fluid, hose| Piped::Other { fluid, hose };
    let Some(s) = s else {
        return other(false, false);
    };
    let axis = || s.rotation_axis().unwrap_or(Axis::Y);
    let facing = || direction(s, "facing").unwrap_or(Dir::North);
    match s.name.strip_prefix("create:").unwrap_or("") {
        "fluid_pipe" => Piped::Pipe(open_sides(s, true)),
        "encased_fluid_pipe" => Piped::Encased(open_sides(s, false)),
        "glass_fluid_pipe" => Piped::Glass(axis()),
        "smart_fluid_pipe" => Piped::Smart(fluids::smart_pipe_axis(
            s.get("face") == Some("wall"),
            facing(),
        )),
        "fluid_valve" => Piped::Valve(fluids::valve_pipe_axis(
            facing(),
            s.get("axis_along_first") == Some("true"),
        )),
        "mechanical_pump" => Piped::Pump(facing()),
        "fluid_tank" | "creative_fluid_tank" | "spout" | "item_drain" | "basin" => {
            other(true, false)
        }
        "hose_pulley" => other(true, true),
        _ => other(false, false),
    }
}

impl World {
    fn cell_at(&self, p: Pos) -> Cell {
        let Some(s) = self.state(p) else {
            return Cell::Open;
        };
        match piped(Some(s)) {
            Piped::Pipe(m) => return Cell::Pipe(m),
            Piped::Encased(m) => return Cell::Encased(m),
            Piped::Glass(a) => return Cell::Axis(a, Gate::Open),
            Piped::Valve(a) => {
                let open = s.get("enabled") == Some("true");
                return Cell::Axis(a, if open { Gate::Open } else { Gate::Closed });
            }
            Piped::Smart(a) => {
                let item = self.entity(p).and_then(|e| e.nbt.get("Filter"));
                let gate = item.and_then(stack).map_or(Gate::Open, |(item, _)| {
                    let fluid = Fluid::of_bucket(&item);
                    SmartFilter { item, fluid }.gate()
                });
                return Cell::Axis(a, gate);
            }
            Piped::Pump(d) => return Cell::Pump(d),
            Piped::Other { .. } => {}
        }
        let all = Dir::ALL.iter().fold(0, |m, d| m | d.bit());
        match s.name.as_str() {
            "create:fluid_tank" | "create:creative_fluid_tank" | "create:basin" => Cell::Tank,
            "create:item_drain" => Cell::Ports(all & !Dir::Up.bit()),
            "create:spout" => Cell::Ports(all & !Dir::Down.bit()),
            "create:hose_pulley" => Cell::Port(hose::pipe_side(
                direction(s, "facing").unwrap_or(Dir::North),
            )),
            name if fluids::vanilla_target(name, s.get("honey_level").is_some()) => {
                Cell::VanillaTarget
            }
            _ if liquid(s).is_some() || waterloggable(s) => Cell::Open,
            _ => Cell::Solid,
        }
    }

    /// `getRenderedRimAttachment` on each side of the pipe at `p` and whether its casing shows;
    /// None for what is no pipe.
    pub fn rims(&self, p: Pos) -> Option<([Rim; 6], bool)> {
        let own = piped(self.state(p));
        if !own.draws_rims() {
            return None;
        }
        let rims = Dir::ALL.map(|d| fluids::rim(own, d, piped(self.state(beside(p, d)))));
        let casing = matches!(own, Piped::Pipe(s) if fluids::draws_casing(s));
        Some((rims, casing))
    }

    /// The flows of the pipe at `p`.
    pub fn streams(&self, p: Pos) -> Vec<Stream> {
        let Some(pipe) = self.plumbing.transport.pipes.get(&p.array()) else {
            return Vec::new();
        };
        let stream = |(side, c): &(Dir, crate::fluids::transport::PipeConnection)| {
            let f = c.flow?;
            let key = (p.array(), *side);
            let was = self.plumbing.before.get(&key).copied();
            // One that has gone back to its start is another flow.
            let was = was.filter(|w| *w <= f.progress);
            Some(Stream {
                side: *side,
                fluid: f.fluid,
                inbound: f.inbound,
                open: matches!(c.source, Some(Source::Open(_))),
                progress: [was.unwrap_or(0.0), f.progress],
            })
        };
        pipe.interfaces.iter().filter_map(stream).collect()
    }

    // Pipes.

    /// The pipe at `p` as its block entity saves it, or none when there is no pipe any more.
    pub(super) fn lay_pipe(&mut self, p: Pos) {
        let key = p.array();
        let cell = self.cell_at(p);
        let (Some(e), true) = (self.entity(p), sides(cell) != 0) else {
            self.plumbing.transport.pipes.remove(&key);
            self.plumbing.transport.pumps.remove(&key);
            return;
        };
        let pipe = FluidTransportBehaviour::read(&connections(&e.nbt), sides(cell));
        let speed = e.speed().abs();
        for (d, c) in &pipe.interfaces {
            let progress = c.flow.map_or(0.0, |f| f.progress);
            self.plumbing.before.insert((key, *d), progress);
        }
        let t = &mut self.plumbing.transport;
        t.pipes.insert(key, pipe);
        t.pumps.remove(&key);
        if matches!(cell, Cell::Pump(_)) {
            t.pumps.insert(key, Pump { speed, pending: 0 });
        }
    }
    /// Every pipe as it is saved.
    pub(super) fn lay_pipes(&mut self) {
        self.plumbing = Plumbing::default();
        for p in self.entity_positions() {
            self.lay_pipe(p);
        }
    }
    pub(super) fn advance_clock(&mut self) {
        self.plumbing.clock += 1;
    }

    /// `PumpBlockEntity.onSpeedChanged(0)`.
    pub(super) fn pipe_change(&mut self, p: Pos) {
        let Cell::Pump(front) = self.cell_at(p) else {
            return;
        };
        if self.speed(p) == 0.0 {
            return;
        }
        let mut t = std::mem::take(&mut self.plumbing.transport);
        for d in [front, front.opposite()] {
            t.propagate_changed_pipe(self, beside(p, d).array());
        }
        if let Some(pipe) = t.pipes.get_mut(&p.array()) {
            pipe.wipe_pressure(sides(Cell::Pump(front)));
        }
        if let Some(pump) = t.pumps.get_mut(&p.array()) {
            pump.pending = 3;
        }
        self.plumbing.transport = t;
    }

    /// `FluidTransportBehaviour.tick` of the pipe at `p`, a pump's own after it. A pump saved as
    /// `Reversed` is not turned about (`scheduleFlip`): Ponder plays from a backup of the loaded
    /// block entities, and a pump does not save that.
    pub(super) fn tick_pipe(&mut self, p: Pos) {
        let key = p.array();
        let mut t = std::mem::take(&mut self.plumbing.transport);
        let Some(pipe) = t.pipes.get(&key) else {
            self.plumbing.transport = t;
            return;
        };
        let runs = pipe.phase == UpdatePhase::Idle;
        for (d, c) in &pipe.interfaces {
            let progress = c.flow.map_or(0.0, |f| f.progress);
            self.plumbing.before.insert((key, *d), progress);
        }
        // A scene sets speeds by the saved data, which tells no pump of the change
        // (`KineticBlockEntity.read`); `propagatePipeChange` does.
        for (q, pump) in &mut t.pumps {
            pump.speed = self.speed(pos(*q)).abs();
        }
        t.tick_pipe(self, key);
        self.plumbing.transport = t;
        if runs {
            for s in self.streams(p) {
                self.flow_particles(p, s);
            }
        }
    }

    /// `PipeConnection.spawnParticles`.
    fn flow_particles(&mut self, p: Pos, s: Stream) {
        let out = {
            let [x, y, z] = s.side.offset().map(f64::from);
            v3(x, y, z)
        };
        let across = |v: V3| {
            let keep = |v: f64, d: f64| if d == 0.0 { v } else { 0.0 };
            v3(keep(v.x, out.x), keep(v.y, out.y), keep(v.z, out.z))
        };
        let center = p.center();
        let fluid = s.fluid;
        if s.open {
            // `FluidFX.spawnPouringLiquid`.
            let far = 0.5 + f64::from(self.random()) / 4.0;
            let v = across(self.jitter(RIM_RADIUS * 0.75)) + out * far;
            let mut motion = v * 0.25;
            let mut at = center + v;
            if s.inbound {
                at = at + motion;
                motion = (center + out * 0.5 - at) * (1.0 / 16.0);
            }
            let at = at.add(0.0, -1.0 / 16.0, 0.0);
            self.spawns.push(Spawn::Drop { at, motion, fluid });
        } else if self.random() < IDLE_CHANCE {
            // `FluidFX.spawnRimParticles`.
            let v = self.jitter(1.0);
            let len = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt().max(1.0e-9);
            let near = |c: f64| (c / len).clamp(-RIM_RADIUS, RIM_RADIUS);
            let far = 0.45 + f64::from(self.random()) / 16.0;
            let v = across(v3(near(v.x), near(v.y), near(v.z))) + out * far;
            let at = (center + v).add(0.0, -1.0 / 16.0, 0.0);
            let motion = v * 0.05;
            self.spawns.push(Spawn::Drip { at, motion, fluid });
        }
    }

    // Fluid handlers.

    /// Where the tank of the block at `p` is kept.
    pub fn tank_controller(&self, p: Pos) -> Pos {
        match self.entity(p).map(|e| &e.machine) {
            Some(Machine::Tank(Vat {
                controller: Some(c),
                ..
            })) => p.offset(c[0], c[1], c[2]),
            _ => p,
        }
    }

    /// Runs `f` on the hose at `p` over the world without it. A virtual hose changes no block.
    fn with_hose<R>(
        &mut self,
        p: Pos,
        f: impl FnOnce(&mut Pulley, &mut Around<'_>, i64) -> R,
    ) -> Option<R> {
        let Some(Machine::Hose(h)) = self.machine(p) else {
            return None;
        };
        let mut h = std::mem::take(h);
        let now = self.plumbing.clock;
        let r = f(&mut h, &mut Around(self), now);
        if let Some(slot) = self.machine(p) {
            *slot = Machine::Hose(h);
        }
        Some(r)
    }

    /// `IFluidHandler.drain` of the block at `p`.
    pub(super) fn drain_fluid(
        &mut self,
        p: Pos,
        amount: u32,
        only: Option<Fluid>,
        execute: bool,
    ) -> Option<(Fluid, u32)> {
        let p = self.tank_controller(p);
        let wanted = |f: Option<Fluid>| f.is_some_and(|f| only.is_none_or(|o| o == f));
        let take = |t: &mut Tank| {
            if !wanted(t.fluid) {
                return None;
            }
            let mut copy = *t;
            let out = copy.drain_amount(amount);
            if execute {
                *t = copy;
            }
            out
        };
        match self.machine(p)? {
            Machine::Tank(v) if v.creative => {
                let fluid = v.multi.tank.fluid.filter(|f| wanted(Some(*f)))?;
                Some((fluid, amount))
            }
            Machine::Tank(v) => take(&mut v.multi.tank),
            Machine::Spout(s) => take(&mut s.tank.tank),
            Machine::Drain(d) => take(&mut d.cistern.tank),
            // `CombinedTankWrapper(outputs, inputs)`.
            Machine::Basin(b) => [2, 3, 0, 1]
                .into_iter()
                .find_map(|i| take(&mut b.fluids[i].tank)),
            Machine::Hose(_) => self.with_hose(p, |h, around, now| {
                h.hose
                    .drain_of(around, p.array(), amount, only, !execute, now)
            })?,
            _ => None,
        }
    }

    /// `IFluidHandler.fill` of the block at `p`: how much it took. A drain only takes what the
    /// scene pours (`allowInsertion`).
    pub(super) fn fill_fluid(
        &mut self,
        p: Pos,
        fluid: Fluid,
        amount: u32,
        execute: bool,
        poured: bool,
    ) -> u32 {
        let p = self.tank_controller(p);
        let put = |t: &mut Tank, capacity: u32| {
            let mut copy = *t;
            let took = copy.fill_amount(fluid, amount, capacity);
            if execute {
                *t = copy;
            }
            took
        };
        match self.machine(p) {
            Some(Machine::Tank(v)) if v.creative => amount,
            Some(Machine::Tank(v)) => {
                let capacity = v.multi.capacity();
                put(&mut v.multi.tank, capacity)
            }
            Some(Machine::Spout(s)) => put(&mut s.tank.tank, spout::CAPACITY),
            Some(Machine::Drain(d)) if poured => put(&mut d.cistern.tank, drain::CAPACITY),
            Some(Machine::Basin(b)) => {
                // `enforceVariety`: beside the same fluid, else in the first empty tank.
                let inputs = &mut b.fluids[..2];
                let slot = (inputs.iter().position(|c| c.tank.fluid == Some(fluid)))
                    .or_else(|| inputs.iter().position(|c| c.tank.fluid.is_none()));
                slot.map_or(0, |i| put(&mut inputs[i].tank, BASIN_CAPACITY))
            }
            Some(Machine::Hose(_)) => self
                .with_hose(p, |h, around, now| {
                    h.hose
                        .fill_action(around, p.array(), fluid, amount, false, now, !execute)
                })
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// `CreativeSmartFluidTank.setContainedFluid`.
    pub(super) fn set_contained(&mut self, p: Pos, fluid: Fluid) {
        let p = self.tank_controller(p);
        if let Some(Machine::Tank(v)) = self.machine(p) {
            v.multi.tank = Tank {
                fluid: Some(fluid),
                amount: v.multi.capacity(),
            };
        }
    }

    // Ticks.

    /// The fluid machine at `p` goes on by a tick; false when it is none.
    pub(super) fn tick_fluids(&mut self, p: Pos) -> bool {
        let speed = self.speed(p);
        let open = self.state(p).and_then(|s| s.get("enabled")) == Some("true");
        match self.machine(p) {
            Some(Machine::Tank(v)) => {
                v.level[0] = v.level[1];
                let full = v.fill_state();
                chase(&mut v.level[1], full, 0.5);
            }
            Some(Machine::Spout(s)) => {
                s.tank.tick(spout::CAPACITY);
                if s.ticks >= 0 {
                    s.ticks -= 1;
                }
            }
            Some(Machine::Valve(v)) => {
                v.prev = v.pointer.value;
                // The block itself is switched by the scene: `level.isClientSide` returns first.
                v.pointer.tick(open);
            }
            Some(Machine::Drain(_)) => self.tick_drain(p),
            Some(Machine::Hose(_)) => {
                self.with_hose(p, |h, around, now| h.tick(around, p, speed, now));
            }
            _ => return false,
        }
        true
    }

    /// `ItemDrainBlockEntity.tick`.
    fn tick_drain(&mut self, p: Pos) {
        let Some(Machine::Drain(d)) = self.machine(p) else {
            return;
        };
        d.cistern.tick(drain::CAPACITY);
        let t = d.cistern.tank;
        d.work.fluid = t.fluid.map(|f| (f, t.amount));
        let out = drain::tick(&mut d.work, &[]);
        d.cistern.tank = match d.work.fluid {
            Some((f, amount)) => Tank {
                fluid: Some(f),
                amount,
            },
            None => Tank::default(),
        };
        let drain::Tick::Out(side) = out else { return };
        let Some(held) = d.work.held.clone() else {
            return;
        };
        let item = self.new_item(&held.item, held.count);
        let next = beside(p, side);
        let left = match self.hand_to(next, &item, side, false) {
            Some(left) => left,
            None => {
                let solid = self
                    .state(next)
                    .is_some_and(|s| !super::machines::collision(s).is_empty());
                if solid {
                    return;
                }
                let [x, y, z] = side.offset().map(f64::from);
                let out = v3(x, y, z);
                let from = (p.center() + out * 0.75).add(0.0, 6.0 / 16.0, 0.0);
                let motion = (out * f64::from(drain::SPEED)).add(0.0, 1.0 / 8.0, 0.0);
                self.throw(None, &held.item, from, motion);
                0
            }
        };
        if let Some(Machine::Drain(d)) = self.machine(p) {
            match &mut d.work.held {
                Some(h) if left > 0 => h.count = left,
                held => *held = None,
            }
        }
    }

    // What scenes do.

    /// `FluidValveBlockEntity.onSpeedChanged`.
    pub(super) fn turn_valve(&mut self, p: Pos) {
        let speed = self.speed(p);
        if let Some(Machine::Valve(v)) = self.machine(p) {
            v.pointer.speed_changed(speed);
        }
    }
    /// The spout's `ProcessingTicks` at the start of a filling.
    pub(super) fn start_spout(&mut self, p: Pos) {
        if let Some(Machine::Spout(s)) = self.machine(p) {
            s.ticks = FILLING_TIME;
        }
    }
    /// `setFilterData`.
    pub(super) fn set_filter(&mut self, s: &Selection, item: &str) {
        for p in s.positions() {
            if let Some(e) = self.entity_mut(p).filter(|e| e.ty == "smart_fluid_pipe") {
                e.put_item("Filter", item);
            }
        }
    }
}

impl Pulley {
    /// `HosePulleyBlockEntity.tick`. A speed the scene sets tells it of no change, so it only
    /// counts as moving until it first stood still; its lazy tick is a server's.
    fn tick(&mut self, around: &mut Around<'_>, p: Pos, speed: f32, now: i64) {
        use hose::Level as _;
        let h = &mut self.hose;
        h.speed = speed;
        let mut next = h.offset + h.movement();
        if next < 0.0 {
            next = 0.0;
            h.moving = false;
        }
        if !around.passable(p.offset(0, -(next.ceil() as i32), 0).array()) {
            next = next.trunc();
            h.moving = false;
        }
        if speed == 0.0 {
            h.moving = false;
        }
        self.prev = h.offset;
        h.offset = next;
        h.drainer.tick(around, now);
        h.filler.tick(around, now);
    }
}

/// The scene's blocks as a hose finds them.
struct Around<'a>(&'a World);

impl hose::Level for Around<'_> {
    fn loaded(&self, _: Cube) -> bool {
        true
    }
    fn space(&self, p: Cube) -> hose::Space {
        let Some(s) = self.0.state(pos(p)) else {
            return hose::Space::Replaceable;
        };
        match liquid(s) {
            Some((f, level)) => hose::Space::Liquid(f, level == 0),
            None if waterloggable(s) => {
                hose::Space::Waterloggable(s.get("waterlogged") == Some("true"))
            }
            None => hose::Space::Solid,
        }
    }
    fn passable(&self, p: Cube) -> bool {
        // The pulley itself, where its hose is drawn in, is in the way too.
        self.0.state(pos(p)).is_none_or(|s| liquid(s).is_some())
    }
    fn empty(&mut self, _: Cube) {}
    fn fill(&mut self, _: Cube, _: Fluid) {}
    fn effect(&mut self, _: Cube, _: Fluid, _: bool, _: bool) {}
}

/// The block in front of an open pipe.
struct Front<'a> {
    world: &'a mut World,
    pos: Pos,
}

impl Front<'_> {
    fn state(&self) -> Option<&State> {
        self.world.state(self.pos)
    }
}

impl open_end::Space for Front<'_> {
    fn drain_block(&mut self, simulate: bool) -> Option<(Fluid, u32)> {
        let s = self.state()?.clone();
        let (left, out) = match s.name.as_str() {
            "minecraft:lava_cauldron" => (State::of("minecraft:cauldron"), (Fluid::Lava, 1000)),
            "minecraft:water_cauldron" if s.get("level") == Some("3") => {
                (State::of("minecraft:cauldron"), (Fluid::Water, 1000))
            }
            _ if s.get("honey_level") == Some("5") => {
                (s.with("honey_level", "0"), (Fluid::Honey, 250))
            }
            _ => return None,
        };
        if !simulate {
            self.world.put(self.pos, left);
        }
        Some(out)
    }
    fn waterloggable(&self) -> bool {
        self.state().is_some_and(waterloggable)
    }
    fn replaceable(&self) -> bool {
        self.state().is_none_or(|s| liquid(s).is_some())
    }
    fn fluid(&self) -> Option<(Option<Fluid>, bool)> {
        let s = self.state()?;
        if s.get("waterlogged") == Some("true") {
            return Some((Some(Fluid::Water), true));
        }
        liquid(s).map(|(f, level)| (Some(f), level == 0))
    }
    fn evaporates(&self) -> bool {
        false
    }
    fn spill(&mut self, pipe: Fluid, world: Option<Fluid>, source: bool) {
        if let Some(b) = world.and_then(|w| open_end::spill(pipe, w, source)) {
            self.world.put(self.pos, State::of(b));
        }
    }
    fn set_waterlogged(&mut self, on: bool) {
        if let Some(s) = self.state().cloned() {
            self.world.put(self.pos, s.with("waterlogged", on));
        }
    }
    fn place_source(&mut self, fluid: Fluid) {
        self.world.put(self.pos, State::of(fluid.id()));
    }
    fn take_source(&mut self) {
        let Some(s) = self.state().cloned() else {
            return;
        };
        // `getNewLiquid`: water between two sources over something solid stays one.
        let source = |p: Pos| {
            self.world
                .state(p)
                .is_some_and(|s| liquid(s) == Some((Fluid::Water, 0)))
        };
        let beside_it = Dir::ALL
            .into_iter()
            .filter(|d| d.axis() != Axis::Y && source(beside(self.pos, *d)))
            .count();
        let below = self.pos.below();
        let solid = self.world.state(below).is_some_and(|s| liquid(s).is_none());
        if s.name == "minecraft:water" && beside_it >= 2 && (solid || source(below)) {
            return;
        }
        self.world.put(self.pos, s.with("level", 14));
    }
    fn fizz(&mut self) {}
    fn effect(&mut self, _: Fluid) {}
}

impl Host for World {
    fn cell(&mut self, p: Cube, _: Dir) -> Cell {
        self.cell_at(pos(p))
    }
    fn speed(&self, p: Cube) -> f32 {
        World::speed(self, pos(p))
    }
    fn time(&self) -> i64 {
        self.plumbing.clock
    }
    fn tank_fluids(&mut self, face: Face) -> Vec<Fluid> {
        let p = self.tank_controller(pos(face.connected()));
        match self.machine(p) {
            Some(Machine::Tank(v)) => v.multi.tank.fluid.into_iter().collect(),
            Some(Machine::Spout(s)) => s.tank.tank.fluid.into_iter().collect(),
            Some(Machine::Drain(d)) => d.cistern.tank.fluid.into_iter().collect(),
            Some(Machine::Hose(h)) => h.hose.tank.fluid.into_iter().collect(),
            Some(Machine::Basin(b)) => [2, 3, 0, 1]
                .into_iter()
                .filter_map(|i| b.fluids[i].tank.fluid)
                .collect(),
            _ => Vec::new(),
        }
    }
    fn offer(
        &mut self,
        face: Face,
        source: &mut Source,
        amount: u32,
        fluid: Option<Fluid>,
    ) -> Option<(Fluid, u32)> {
        let p = pos(face.connected());
        match source {
            Source::Open(end) => end.drain(
                &mut Front {
                    world: self,
                    pos: p,
                },
                amount,
                fluid,
                false,
            ),
            Source::Handler(_) => self.drain_fluid(p, amount, fluid, false),
            _ => None,
        }
    }
    fn drain(&mut self, face: Face, source: &mut Source, fluid: Fluid, amount: u32) -> u32 {
        let p = pos(face.connected());
        let out = match source {
            Source::Open(end) => end.drain(
                &mut Front {
                    world: self,
                    pos: p,
                },
                amount,
                Some(fluid),
                true,
            ),
            Source::Handler(_) => self.drain_fluid(p, amount, Some(fluid), true),
            _ => None,
        };
        out.map_or(0, |(_, n)| n)
    }
    fn fill(
        &mut self,
        face: Face,
        source: &mut Source,
        fluid: Fluid,
        amount: u32,
        execute: bool,
    ) -> u32 {
        let p = pos(face.connected());
        match source {
            Source::Open(end) => end.fill(
                &mut Front {
                    world: self,
                    pos: p,
                },
                fluid,
                amount,
                execute,
            ),
            Source::Handler(_) => self.fill_fluid(p, fluid, amount, execute, false),
            _ => 0,
        }
    }
    fn identity(&self, face: Face) -> Cube {
        self.tank_controller(pos(face.connected())).array()
    }
    fn keep_alive(&mut self, _: Face) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::Structure;

    fn world(blocks: &[(Cube, State)]) -> World {
        let mut w = World::new(&Structure::default());
        for (p, s) in blocks {
            w.put(pos(*p), s.clone());
        }
        w
    }
    fn pump(facing: &str) -> State {
        State::of("create:mechanical_pump").with("facing", facing)
    }
    fn turn(w: &mut World, p: Cube, speed: f32) {
        w.entity_mut(pos(p)).unwrap().put_float("Speed", speed);
    }
    fn run(w: &mut World, ticks: u32) {
        let all = Selection::corners(at(-1, 0, -1), at(6, 6, 6));
        for _ in 0..ticks {
            w.advance_clock();
            w.tick_entities(&all, &mut || 0.5);
        }
    }
    fn tank(w: &World, p: Cube) -> Tank {
        match &w.entity(pos(p)).unwrap().machine {
            Machine::Tank(t) => t.multi.tank,
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn a_tank_is_read_as_old_and_new_structures_save_it() {
        let string = |s: &str| Nbt::String(s.into());
        let old = Nbt::compound([
            ("FluidName", string("create:honey")),
            ("Amount", Nbt::Int(700)),
        ]);
        let new = Nbt::compound([("id", string("create:honey")), ("amount", Nbt::Int(700))]);
        let new = Nbt::compound([("Fluid", new)]);
        let honey = Tank {
            fluid: Some(Fluid::Honey),
            amount: 700,
        };
        assert_eq!([contents(&old), contents(&new)], [honey; 2]);
        let empty = Nbt::compound([
            ("FluidName", string("minecraft:empty")),
            ("Amount", Nbt::Int(0)),
        ]);
        assert_eq!(contents(&empty), Tank::default());
    }

    #[test]
    fn a_member_of_a_tank_finds_its_controller_from_where_it_was_saved() {
        let at_ =
            |x, y, z| Nbt::compound([("X", Nbt::Int(x)), ("Y", Nbt::Int(y)), ("Z", Nbt::Int(z))]);
        let nbt = Data::from([
            ("LastKnownPos".to_owned(), at_(175, 59, -32)),
            ("Controller".to_owned(), Nbt::IntArray(vec![175, 58, -32])),
        ]);
        let Some(Machine::Tank(v)) = machine("fluid_tank", &nbt) else {
            panic!("a tank")
        };
        assert_eq!(v.controller, Some([0, -1, 0]));
    }

    #[test]
    fn a_pump_moves_a_tank_s_fluid_only_once_the_scene_tells_it_of_its_speed() {
        let mut w = world(&[
            ([0, 0, 0], State::of("create:fluid_tank")),
            ([1, 0, 0], pump("east")),
            ([2, 0, 0], State::of("create:fluid_tank")),
        ]);
        w.fill_fluid(pos([0, 0, 0]), Fluid::Water, 2000, true, true);
        turn(&mut w, [1, 0, 0], 64.0);
        w.pipe_change(pos([1, 0, 0]));
        run(&mut w, 60);
        let (from, to) = (tank(&w, [0, 0, 0]), tank(&w, [2, 0, 0]));
        assert_eq!(from.amount + to.amount, 2000);
        assert!(to.amount > 500, "{to:?}");
        assert!(!w.streams(pos([1, 0, 0])).is_empty());
        // The level drawn follows what the tank holds.
        let Machine::Tank(t) = &w.entity(pos([2, 0, 0])).unwrap().machine else {
            panic!("a tank")
        };
        assert!((t.level[1] - t.fill_state()).abs() < 0.05, "{t:?}");
        // A replay starts dry.
        w.restore();
        assert!(w.streams(pos([1, 0, 0])).is_empty());
    }

    #[test]
    fn an_open_end_takes_a_source_and_pours_another_out() {
        let water = State::of("minecraft:water");
        let mut w = world(&[
            ([0, 0, 0], water.clone()),
            ([1, 0, 0], pump("east")),
            ([0, 1, 1], State::of("minecraft:stone")),
        ]);
        turn(&mut w, [1, 0, 0], 256.0);
        w.pipe_change(pos([1, 0, 0]));
        run(&mut w, 60);
        assert_eq!(w.state(pos([0, 0, 0])).unwrap().get("level"), Some("14"));
        assert_eq!(w.state(pos([2, 0, 0])), Some(&water));
        let poured = |s: &Spawn| {
            matches!(
                s,
                Spawn::Drop {
                    fluid: Fluid::Water,
                    ..
                }
            )
        };
        assert!(w.spawns.iter().any(poured));
    }

    #[test]
    fn a_drain_empties_a_bucket_that_crosses_it_and_throws_it_out() {
        let mut w = world(&[([0, 0, 0], State::of("create:item_drain"))]);
        w.item_on_belt_like(pos([0, 0, 0]), Dir::West, "minecraft:lava_bucket");
        run(&mut w, 40);
        let Machine::Drain(d) = &w.entity(pos([0, 0, 0])).unwrap().machine else {
            panic!("a drain")
        };
        assert_eq!(d.cistern.tank.amount, 1000);
        assert_eq!(d.work.held, None);
        let thrown: Vec<_> = w.things.iter().map(|t| t.item.as_str()).collect();
        assert_eq!(thrown, ["minecraft:bucket"]);
    }

    #[test]
    fn a_hose_goes_down_to_the_floor_and_drains_without_changing_a_block() {
        let water = State::of("minecraft:water");
        let mut w = world(&[
            (
                [0, 5, 0],
                State::of("create:hose_pulley").with("facing", "east"),
            ),
            ([0, 0, 0], State::of("minecraft:stone")),
            ([0, 1, 0], water.clone()),
        ]);
        turn(&mut w, [0, 5, 0], 32.0);
        run(&mut w, 100);
        let Machine::Hose(h) = &w.entity(pos([0, 5, 0])).unwrap().machine else {
            panic!("a pulley")
        };
        assert_eq!((h.hose.offset, h.hose.moving), (4.0, false));
        w.drain_fluid(pos([0, 5, 0]), 100, None, true);
        assert_eq!(w.state(pos([0, 1, 0])), Some(&water));
    }

    #[test]
    fn a_smart_pipe_lets_by_only_what_its_filter_names() {
        let smart = State::of("create:smart_fluid_pipe")
            .with("face", "floor")
            .with("facing", "east");
        let mut w = world(&[([0, 0, 0], smart)]);
        let gate = |w: &World| match w.cell_at(pos([0, 0, 0])) {
            Cell::Axis(_, gate) => gate,
            c => panic!("{c:?}"),
        };
        assert_eq!(gate(&w), Gate::Open);
        let all = Selection::corners(at(0, 0, 0), at(0, 0, 0));
        w.set_filter(&all, "minecraft:milk_bucket");
        assert_eq!(gate(&w), Gate::Only(Fluid::Milk));
    }
}
