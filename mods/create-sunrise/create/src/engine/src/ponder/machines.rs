//! What Create's machines do inside of a scene: `PonderLevel` is a client level whose block
//! entities are `isVirtual`, so belts carry and hand on their items there while presses and
//! mixers only go through the motions and the scene swaps the items itself.

use super::geom::{Aabb, Pos, Selection, V3, at, v3};
use super::plumbing::{BASIN_CAPACITY, Cistern, Drain, Pulley, Spout, Valve, Vat};
use super::scene::Spawn;
use super::world::{Entity, State, World};
use crate::arm;
use crate::belt::{self, Ending, HANDOFF_EXTRA, Inventory, Item, Process, Segment, Surroundings};
use crate::depot::{Held, Side};
use crate::funnel::{BeltShape, OnBelt};
use crate::kinetics::{Axis, Dir};
use crate::press::{CYCLE, Mode, Press, tick_speed};
use crate::schematic::Nbt;

/// `BasinBlockEntity.OUTPUT_ANIMATION_TIME`.
const OUTPUT_ANIMATION_TIME: i32 = 10;
/// Most items a basin's slot holds here: `SmartInventory(9, .., 64, true)`.
const BASIN_SLOTS: usize = 9;

/// What a block entity keeps between ticks beside its saved data.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Machine {
    #[default]
    None,
    Belt(Line),
    Depot(Depot),
    Press(Press),
    Mixer(Mixer),
    Basin(Basin),
    /// `BlazeBurnerBlockEntity.headAngle`, the tick before and now.
    Burner([f32; 2]),
    Arm(Arm),
    /// `MillstoneBlockEntity.inputInv` and `CrushingWheelControllerBlockEntity.inventory`: the
    /// item that crumbles there.
    Grinder(Option<String>),
    /// `FunnelBlockEntity.flap`, the tick before and now.
    Funnel([f32; 2]),
    Tank(Vat),
    Spout(Spout),
    Drain(Drain),
    Hose(Pulley),
    Valve(Valve),
}

/// A belt's items, kept by its controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub items: Inventory,
    /// Where each item was a tick ago.
    pub prev: Vec<f32>,
}

impl Default for Line {
    fn default() -> Line {
        Line {
            items: Inventory::from_saved(Vec::new(), true),
            prev: Vec::new(),
        }
    }
}

/// `DepotBehaviour`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Depot {
    pub held: Option<(Held, String, u8)>,
    pub prev: Option<Held>,
    /// `processingOutputBuffer`.
    pub outputs: Vec<(String, u8)>,
}

/// `MechanicalMixerBlockEntity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mixer {
    pub running: bool,
    pub ticks: i32,
    processing: i32,
}

/// `BasinBlockEntity`'s items and what only its client side keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Basin {
    pub items: Vec<(String, u8)>,
    /// Its two input tanks, then its two output tanks.
    pub fluids: [Cistern; 4],
    /// `visualizedOutputItems`: each with the ticks it has left.
    pub shown: Vec<(String, i32)>,
    /// `ingredientRotation`, the tick before and now, and its speed.
    pub turn: [f32; 2],
    speed: f32,
    moving: bool,
    lazy: u32,
}

/// `ArmBlockEntity` as its client side sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arm {
    inputs: Vec<arm::Point>,
    outputs: Vec<arm::Point>,
    index: i32,
    pub phase: arm::Phase,
    pub progress: [f32; 2],
    pub from: Option<arm::Angles>,
    pub from_base: f32,
    pub to: Option<arm::Angles>,
    pub held: Option<String>,
}

/// An `ItemEntity` of the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    /// The link the scene keeps it by; one a belt threw off has none.
    pub link: Option<usize>,
    pub item: String,
    /// Where it was a tick ago and where it is.
    pub at: [V3; 2],
    pub motion: V3,
    pub age: u32,
    /// `bobOffs`.
    pub bob: f32,
    grounded: bool,
}

/// Half an item entity's width.
const THING_HALF: f64 = 0.125;

/// A face as the engine's rules name it.
pub fn dir(face: super::geom::Face) -> Dir {
    let n = face.normal();
    Dir::ALL
        .into_iter()
        .find(|d| d.offset() == n)
        .unwrap_or(Dir::Down)
}

fn pos(p: [i32; 3]) -> Pos {
    at(p[0], p[1], p[2])
}

pub(super) fn beside(p: Pos, d: Dir) -> Pos {
    let [x, y, z] = d.offset();
    p.offset(x, y, z)
}

pub(super) fn direction(state: &State, key: &str) -> Option<Dir> {
    let name = state.get(key)?;
    let face = super::geom::Face::ALL
        .into_iter()
        .find(|f| f.name() == name)?;
    Some(dir(face))
}

/// `BeltHelper.isItemUpright` for the items scenes put on belts: those that hold a fluid.
fn upright(item: &str) -> bool {
    crate::tank::Fluid::of_bucket(item).is_some()
}

/// `PressingRecipe`s for what scenes carry under a press.
fn pressable(item: &str) -> bool {
    matches!(
        item,
        "minecraft:copper_ingot"
            | "minecraft:iron_ingot"
            | "minecraft:gold_ingot"
            | "create:brass_ingot"
    )
}

/// An item of `NbtOps` as structures save it.
pub(super) fn stack(nbt: &Nbt) -> Option<(String, u8)> {
    let Nbt::Compound(c) = nbt else { return None };
    let Some(Nbt::String(id)) = c.get("id") else {
        return None;
    };
    let count = match c.get("Count").or_else(|| c.get("count")) {
        Some(Nbt::Byte(n)) => u8::try_from(*n).unwrap_or(0),
        Some(Nbt::Int(n)) => u8::try_from(*n).unwrap_or(0),
        _ => 1,
    };
    (id != "minecraft:air" && count > 0).then(|| (id.clone(), count))
}

impl Machine {
    /// What a block entity of type `ty` starts with, read from its saved data.
    pub(super) fn of(
        ty: &str,
        at: Pos,
        state: &State,
        nbt: &std::collections::BTreeMap<String, Nbt>,
    ) -> Machine {
        match ty {
            "belt" => Machine::Belt(Line::default()),
            "depot" => Machine::Depot(Depot {
                held: match nbt.get("HeldItem") {
                    Some(Nbt::Compound(c)) => c
                        .get("Item")
                        .and_then(stack)
                        .map(|(i, n)| (Held::new(0, upright(&i)), i, n)),
                    _ => None,
                },
                ..Depot::default()
            }),
            "mechanical_press" => Machine::Press(Press::default()),
            "mechanical_mixer" => Machine::Mixer(Mixer {
                running: false,
                ticks: 0,
                processing: -1,
            }),
            // `(horizontalAngle(facing) + 180) % 360`.
            "blaze_burner" => Machine::Burner(
                [match state.get("facing") {
                    Some("west") => 90.0,
                    Some("east") => 270.0,
                    Some("north") => 0.0,
                    _ => 180.0,
                }; 2],
            ),
            "mechanical_arm" => Machine::Arm(Arm::read(at, nbt)),
            "millstone" | "crushing_wheel_controller" => Machine::Grinder(None),
            "funnel" => Machine::Funnel([0.0; 2]),
            _ => super::plumbing::machine(ty, nbt).unwrap_or_default(),
        }
    }
}

impl Arm {
    fn read(at: Pos, nbt: &std::collections::BTreeMap<String, Nbt>) -> Arm {
        let mut arm = Arm::default();
        if let Some(Nbt::List(points)) = nbt.get("InteractionPoints") {
            for p in points {
                let Nbt::Compound(p) = p else { continue };
                let kind = match p.get("Type") {
                    Some(Nbt::String(t)) => match t.as_str() {
                        "create:basin" => arm::Kind::Basin,
                        "create:belt" => arm::Kind::Belt,
                        "create:blaze_burner" => arm::Kind::BlazeBurner,
                        "create:millstone" => arm::Kind::Millstone,
                        _ => arm::Kind::Depot,
                    },
                    _ => continue,
                };
                let to = match p.get("Pos") {
                    Some(Nbt::Compound(c)) => ["X", "Y", "Z"].map(|k| match c.get(k) {
                        Some(Nbt::Int(v)) => *v,
                        _ => 0,
                    }),
                    Some(Nbt::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
                    _ => continue,
                };
                let point = arm::Point {
                    pos: at.offset(to[0], to[1], to[2]).array(),
                    kind,
                    facing: None,
                };
                let takes = matches!(p.get("Mode"), Some(Nbt::String(m)) if m == "TAKE");
                if takes {
                    &mut arm.inputs
                } else {
                    &mut arm.outputs
                }
                .push(point);
            }
        }
        arm.held = nbt.get("HeldItem").and_then(stack).map(|(i, _)| i);
        arm
    }
    fn target(&self) -> Option<arm::Point> {
        let points = match self.phase {
            arm::Phase::MoveToInput => &self.inputs,
            arm::Phase::MoveToOutput => &self.outputs,
            _ => return None,
        };
        points.get(usize::try_from(self.index).ok()?).copied()
    }
    /// `ArmBlockEntity.read` of what `instructArm` wrote.
    fn instruct(&mut self, at: Pos, phase: arm::Phase, held: Option<String>, index: i32) {
        let changed = self.phase != phase || self.index != index;
        if changed {
            self.from = self
                .target()
                .map(|p| arm::Angles::of(at.array(), &p, false));
            if let Some(from) = self.from {
                self.from_base = from.base;
            }
        }
        (self.phase, self.index, self.held) = (phase, index, held);
        self.progress = [0.0; 2];
        self.to = self
            .target()
            .map(|p| arm::Angles::of(at.array(), &p, false));
    }
}

impl World {
    /// The belt segment at `p`.
    pub fn segment(&self, p: Pos) -> Option<Segment> {
        let state = self.state(p).filter(|s| s.name == "create:belt")?;
        Segment::read(state.props.iter().map(|(k, v)| (k.as_str(), v.as_str())))
    }
    /// The controller of the belt at `p`, its first segment and its length.
    pub fn belt_line(&self, p: Pos) -> Option<(Pos, Segment, i32)> {
        let at = |p: [i32; 3]| self.segment(pos(p));
        let controller = belt::controller_of(p.array(), at)?;
        let length = belt::chain(controller, at).len() as i32;
        Some((pos(controller), at(controller)?, length))
    }
    pub(super) fn speed(&self, p: Pos) -> f32 {
        self.entity(p).map_or(0.0, Entity::speed)
    }
    pub(super) fn machine(&mut self, p: Pos) -> Option<&mut Machine> {
        self.entity_mut(p).map(|e| &mut e.machine)
    }
    /// A random float below 1.
    pub(super) fn random(&mut self) -> f32 {
        super::scene::next(&mut self.seed)
    }
    /// `VecHelper.offsetRandomly(ZERO, random, radius)`.
    pub(super) fn jitter(&mut self, radius: f64) -> V3 {
        let [x, y, z] = [(); 3].map(|()| (f64::from(self.random()) - 0.5) * 2.0 * radius);
        v3(x, y, z)
    }
    pub(super) fn new_item(&mut self, item: &str, count: u8) -> Item {
        let angle = (self.random() * 360.0) as i32;
        Item::new(item, count, angle, upright(item))
    }

    /// Whether `DirectBeltInputBehaviour` takes items at `p`.
    fn takes_items(&self, p: Pos) -> bool {
        let Some(state) = self.state(p) else {
            return false;
        };
        match self.entity(p).map(|e| e.ty.as_str()) {
            Some("belt" | "depot" | "basin" | "item_drain") => true,
            // `supportsDirectBeltInput`: an inserting funnel facing up.
            Some("funnel") => {
                state.get("facing") == Some("up")
                    && state.get("extracting") != Some("true")
                    && !state.name.ends_with("belt_funnel")
            }
            _ => false,
        }
    }

    /// `DirectBeltInputBehaviour.handleInsertion` of `item` travelling to `side`: what is left
    /// of it, None when nothing there takes items. `handed` when it comes off another belt.
    pub fn hand_to(&mut self, p: Pos, item: &Item, side: Dir, handed: bool) -> Option<u8> {
        if !self.takes_items(p) {
            return None;
        }
        let ty = self.entity(p)?.ty.clone();
        match ty.as_str() {
            "belt" => Some(self.onto_belt(p, item, side, handed)),
            "funnel" => {
                // The inventory behind it: the crushing wheels' below.
                match self.machine(p.offset(0, -1, 0)) {
                    Some(Machine::Grinder(slot @ None)) => {
                        *slot = Some(item.item.clone());
                        Some(0)
                    }
                    _ => Some(item.count),
                }
            }
            _ => match self.machine(p) {
                Some(Machine::Depot(d)) if d.held.is_none() => {
                    let horizontal = side.axis() != Axis::Y;
                    let held = Held {
                        position: if horizontal { 0.0 } else { 0.5 },
                        from: Side::from_dir(side),
                        angle: item.angle,
                        side_offset: item.side_offset,
                        locked: false,
                        fan: Default::default(),
                    };
                    d.held = Some((held, item.item.clone(), item.count));
                    d.prev = Some(held);
                    Some(0)
                }
                Some(Machine::Basin(b)) => Some(b.insert(&item.item, item.count)),
                Some(Machine::Drain(d)) => {
                    let took = crate::drain::insert(&mut d.work, &item.item, item.count, side, &[]);
                    Some(item.count - took)
                }
                _ => Some(item.count),
            },
        }
    }

    /// `BeltBlockEntity.tryInsertingFromSide`.
    fn onto_belt(&mut self, p: Pos, item: &Item, side: Dir, handed: bool) -> u8 {
        let (Some(here), Some((controller, first, length))) = (self.segment(p), self.belt_line(p))
        else {
            return item.count;
        };
        let rpm = self.speed(controller);
        if !here.transports() || rpm == 0.0 {
            return item.count;
        }
        let index = (0..length)
            .find(|&i| {
                belt::position_for_offset(controller.array(), &first, length, i) == p.array()
            })
            .unwrap_or(0);
        let speed = belt::direction_aware_speed(rpm, first.facing);
        let movement = belt::movement_facing(rpm, first.facing);
        let Some(Machine::Belt(line)) = self.machine(controller) else {
            return item.count;
        };
        if !line.items.can_insert_at_from_side(index, side, movement) {
            return item.count;
        }
        let mut item = item.clone();
        let start = index as f32;
        item.position = start + 0.5 - speed.signum() / 16.0;
        if side.axis() != Axis::Y {
            if movement != side {
                let sign = if side.positive() == (side.axis() == Axis::X) {
                    -1.0
                } else {
                    1.0
                };
                item.side_offset = sign * 0.675;
            } else {
                let extra = if handed { HANDOFF_EXTRA } else { 0.0 };
                item.position = if speed > 0.0 {
                    start - extra
                } else {
                    start + 1.0 + extra
                };
            }
        }
        item.inserted_at = index;
        item.inserted_from = Some(side);
        item.locked = false;
        line.items.add(item);
        0
    }

    // What scenes do to the items.

    /// `createItemOnBelt`: on the belt at `p` from its `side`, the belt's tick at once, and the
    /// last item on that segment kept under `link`.
    pub(super) fn item_on_belt(&mut self, p: Pos, side: Dir, item: &str, link: usize) {
        if self.segment(p).is_none() {
            return;
        }
        let item = self.new_item(item, 1);
        self.hand_to(p, &item, side.opposite(), false);
        let Some((controller, first, length)) = self.belt_line(p) else {
            return;
        };
        self.tick_belt(controller);
        let index = (0..length).find(|&i| {
            belt::position_for_offset(controller.array(), &first, length, i) == p.array()
        });
        let middle = index.unwrap_or(0) as f32 + 0.5;
        if let Some(Machine::Belt(line)) = self.machine(controller) {
            let on = |i: &&mut Item| !i.removing && (i.position - middle).abs() < 0.51;
            if let Some(i) = line.items.items.iter_mut().filter(on).last() {
                tag(i, link);
            }
        }
    }
    /// `createItemOnBeltLike`.
    pub(super) fn item_on_belt_like(&mut self, p: Pos, side: Dir, item: &str) {
        let item = self.new_item(item, 1);
        self.hand_to(p, &item, side.opposite(), false);
    }
    /// `removeItemsFromBelt`: those within .52 of the middle of `p`.
    pub(super) fn clear_belt(&mut self, p: Pos) {
        if let Some((controller, first, length)) = self.belt_line(p) {
            let index = (0..length).find(|&i| {
                belt::position_for_offset(controller.array(), &first, length, i) == p.array()
            });
            if let Some(Machine::Belt(line)) = self.machine(controller) {
                line.items
                    .take_within(index.unwrap_or(0) as f32 + 0.5, 0.52);
            }
        } else if let Some(Machine::Depot(d)) = self.machine(p)
            && d.held
                .as_ref()
                .is_some_and(|(h, ..)| 0.5 - h.position <= 0.52)
        {
            (d.held, d.prev) = (None, None);
        }
    }
    /// The belt item kept under `link`.
    pub(super) fn linked(&mut self, link: usize) -> Option<&mut Item> {
        self.entities_mut().find_map(|e| match &mut e.machine {
            Machine::Belt(line) => line
                .items
                .items
                .iter_mut()
                .find(|i| i.fan.by.is_none() && i.fan.time == link as i32 + 1),
            _ => None,
        })
    }
    /// `flapFunnel`.
    pub(super) fn flap(&mut self, p: Pos, outward: bool) {
        if let Some(Machine::Funnel(f)) = self.machine(p) {
            f[1] = if outward { 1.0 } else { -1.0 };
        }
    }
    /// `PressingBehaviour.start`.
    pub(super) fn press(&mut self, p: Pos, mode: Mode) {
        if let Some(Machine::Press(press)) = self.machine(p) {
            press.start(mode);
        }
    }
    /// `MechanicalMixerBlockEntity.startProcessingBasin`.
    pub(super) fn mix(&mut self, p: Pos) {
        if let Some(Machine::Mixer(m)) = self.machine(p)
            && !(m.running && m.ticks <= 20)
        {
            (m.running, m.ticks) = (true, 0);
        }
    }
    /// The basin's `VisualizedItems`.
    pub(super) fn show_output(&mut self, p: Pos, item: &str) {
        if let Some(Machine::Basin(b)) = self.machine(p) {
            b.shown.push((item.to_owned(), OUTPUT_ANIMATION_TIME));
        }
    }
    /// `inputInv.setStackInSlot(0, ..)`.
    pub(super) fn grind(&mut self, p: Pos, item: Option<&str>) {
        if let Some(Machine::Grinder(slot)) = self.machine(p) {
            *slot = item.map(str::to_owned);
        }
    }
    /// `instructArm`.
    pub(super) fn instruct_arm(
        &mut self,
        p: Pos,
        phase: arm::Phase,
        held: Option<&str>,
        index: i32,
    ) {
        if let Some(Machine::Arm(a)) = self.machine(p) {
            a.instruct(p, phase, held.map(str::to_owned), index);
        }
    }

    /// `createItemEntity`.
    pub(super) fn throw(&mut self, link: Option<usize>, item: &str, at: V3, motion: V3) {
        let bob = self.random() * std::f32::consts::TAU;
        self.things.push(Thing {
            link,
            item: item.to_owned(),
            at: [at; 2],
            motion,
            age: 0,
            bob,
            grounded: false,
        });
    }

    // Ticks.

    /// The machine at `p` goes on by a tick.
    pub(super) fn tick_machine(&mut self, p: Pos) {
        self.tick_pipe(p);
        if self.tick_fluids(p) {
            return;
        }
        let Some(e) = self.entity(p) else { return };
        let speed = e.speed();
        match &e.machine {
            Machine::None => {}
            // `isController`: the belt's first block.
            Machine::Belt(_) => {
                if self
                    .segment(p)
                    .is_some_and(|s| s.next(p.array(), false).is_none())
                {
                    self.tick_belt(p);
                }
            }
            Machine::Grinder(item) => {
                let Some(item) = item.clone() else { return };
                if self.entity(p).is_some_and(|e| e.ty == "millstone") {
                    if speed != 0.0 {
                        self.mill_crumbs(p, speed, item);
                    }
                } else {
                    for _ in 0..4 {
                        let [x, y, z] = [(); 3].map(|()| f64::from(self.random()));
                        let at = p.corner().add(x, y, z);
                        self.crumb(at, V3::ZERO, item.clone());
                    }
                }
            }
            Machine::Mixer(_) => self.tick_mixer(p, speed),
            Machine::Basin(_) => {
                let above = p.offset(0, 2, 0);
                let mixing = match self.entity(above).map(|e| &e.machine) {
                    Some(Machine::Mixer(m)) => m.running && m.ticks <= 20,
                    _ => false,
                };
                if let Some(Machine::Basin(b)) = self.machine(p) {
                    b.tick(mixing);
                }
            }
            Machine::Burner(_) => self.tick_burner(p),
            _ => match self.machine(p) {
                Some(Machine::Depot(d)) => {
                    d.prev = d.held.as_ref().map(|h| h.0);
                    if let Some((h, item, _)) = &mut d.held {
                        h.slide(upright(item));
                    }
                }
                // `PressingBehaviour.tick`, whose cycle a client never ends.
                Some(Machine::Press(m)) if m.running => {
                    let was = m.ticks;
                    m.ticks += tick_speed(speed);
                    if was < CYCLE / 2 && m.ticks >= CYCLE / 2 {
                        m.ticks = CYCLE / 2;
                    }
                }
                Some(Machine::Arm(a)) => {
                    a.progress[0] = a.progress[1];
                    a.progress[1] = (a.progress[1] + arm::step(speed)).min(1.0);
                }
                // `flap.chase(0, .05f, EXP)`.
                Some(Machine::Funnel(f)) => {
                    f[0] = f[1];
                    f[1] = if f[1].abs() < 1.0e-5 {
                        0.0
                    } else {
                        f[1] * 0.95
                    };
                }
                _ => {}
            },
        }
    }

    /// `BeltInventory.tick` of the belt whose controller is at `c`.
    fn tick_belt(&mut self, c: Pos) {
        let Some((_, first, length)) = self.belt_line(c) else {
            return;
        };
        let rpm = self.speed(c);
        let Some(Machine::Belt(line)) = self.machine(c) else {
            return;
        };
        let mut items = std::mem::replace(&mut line.items, Line::default().items);
        let mut around = Around {
            world: self,
            controller: c,
            first,
            length,
            rpm,
        };
        let speed = belt::direction_aware_speed(rpm, first.facing);
        let was: Vec<Item> = items.items.clone();
        let ticked = items.tick(
            length,
            speed,
            first.slope == belt::Slope::Horizontal,
            &mut around,
        );
        for i in ticked.ejected {
            let (at, motion) = belt::eject(c.array(), &first, length, rpm, i.position);
            let v = |[x, y, z]: [f64; 3]| v3(x, y, z);
            self.throw(None, &i.item, v(at), v(motion));
        }
        // An item that has just come stands where it is; the others are told apart by order,
        // since they never pass each other and only the foremost leave.
        let mut old = was.iter().filter(|i| i.count > 0 && !i.removing).rev();
        let mut prev: Vec<f32> = items.items.iter().map(|i| i.position).collect();
        for (i, now) in items.items.iter().enumerate().rev() {
            let mut rest = old.clone();
            if let Some(o) = rest.find(|o| {
                o.item == now.item && o.angle == now.angle && o.inserted_at == now.inserted_at
            }) {
                prev[i] = o.position;
                old = rest;
            }
        }
        if let Some(Machine::Belt(line)) = self.machine(c) {
            *line = Line { items, prev };
        }
    }

    fn tick_mixer(&mut self, p: Pos, speed: f32) {
        let Some(Machine::Mixer(m)) = self.machine(p) else {
            return;
        };
        if m.ticks >= 40 {
            (m.running, m.ticks) = (false, 0);
            return;
        }
        if !m.running {
            return;
        }
        let spill = m.ticks == 20;
        let speed_abs = speed.abs();
        if speed_abs < crate::gauge::MEDIUM_SPEED {
            if m.ticks < 20 {
                m.ticks = 40 - m.ticks;
            } else if m.ticks == 20 {
                m.ticks += 1;
            }
        }
        if m.ticks == 20 {
            if m.processing < 0 {
                let octaves = ((512.0 / speed_abs) as i32).max(1).ilog2() as i32;
                m.processing = (octaves * 15 + 1).max(1);
            } else {
                m.processing -= 1;
                if m.processing == 0 {
                    m.ticks += 1;
                    m.processing = -1;
                }
            }
        }
        if m.ticks != 20 {
            m.ticks += 1;
        }
        if spill {
            self.mixer_crumbs(p, speed);
        }
    }

    /// `BlazeBurnerBlockEntity.tickAnimation`: a virtual one never heats what is above it
    /// (`isValidBlockAbove`) and looks at `(-4, .., -10)`.
    fn tick_burner(&mut self, p: Pos) {
        let (dx, dz) = (
            -4.0 - (f64::from(p.x) + 0.5),
            -10.0 - (f64::from(p.z) + 0.5),
        );
        let target = (-dz.atan2(dx)).to_degrees() as f32 - 90.0;
        if let Some(Machine::Burner(angle)) = self.machine(p) {
            angle[0] = angle[1];
            let step = arm::shortest_angle_diff(angle[1], target) * 0.25;
            angle[1] += step.clamp(-5.0, 5.0);
        }
    }

    // Particles.

    fn crumb(&mut self, at: V3, motion: V3, item: String) {
        self.spawns.push(Spawn::Crumb { at, motion, item });
    }
    /// The motion of a crumb flung from `out` blocks off the middle, and where it starts.
    fn fling(&mut self, out: f64, speed: f32, up: f64) -> (V3, V3) {
        let turn =
            |v: V3, degrees: f64| super::geom::Mat::IDENTITY.rotate(Axis::Y, degrees).point(v);
        let start = turn(v3(0.0, 0.0, out), f64::from(self.random()) * 360.0);
        let target = turn(start, if speed > 0.0 { 25.0 } else { -25.0 }).add(0.0, up, 0.0);
        (start, target - start + self.jitter(1.0 / 128.0))
    }
    /// `MillstoneBlockEntity.spawnParticles`.
    fn mill_crumbs(&mut self, p: Pos, speed: f32, item: String) {
        let (start, motion) = self.fling(0.5, speed, 0.0);
        self.crumb(p.center() + start, motion, item);
    }
    /// `MechanicalMixerBlockEntity.renderParticles`.
    fn mixer_crumbs(&mut self, p: Pos, speed: f32) {
        let items = match self.entity(p.offset(0, -2, 0)).map(|e| &e.machine) {
            Some(Machine::Basin(b)) => b.items.clone(),
            _ => return,
        };
        for (item, _) in items {
            let (start, motion) = self.fling(0.25, speed, 0.25);
            self.crumb((p.center() + start).add(0.0, -1.75, 0.0), motion, item);
        }
    }
    /// `makePressingParticleEffect`.
    pub(super) fn pressing_crumbs(&mut self, at: V3, item: &str) {
        for _ in 0..15 {
            let m = self.jitter(0.125);
            self.crumb(
                at.add(0.0, -0.25, 0.0),
                v3(m.x, 0.125, m.z),
                item.to_owned(),
            );
        }
    }
    /// `makeCompactingParticleEffect`.
    pub(super) fn compacting_crumbs(&mut self, at: V3, item: &str) {
        for _ in 0..20 {
            let m = self.jitter(0.175);
            self.crumb(at, v3(m.x, 0.25, m.z), item.to_owned());
        }
    }

    // Item entities.

    /// `ItemEntity.tick` for each, then those that fell out of the scene go.
    pub(super) fn tick_things(&mut self) {
        let mut things = std::mem::take(&mut self.things);
        things.retain_mut(|t| {
            self.move_thing(t);
            t.at[1].y > -0.5 && !self.lands_in_basin(t)
        });
        // Those thrown meanwhile come after.
        things.append(&mut self.things);
        self.things = things;
    }
    fn move_thing(&mut self, t: &mut Thing) {
        t.age += 1;
        t.at[0] = t.at[1];
        t.motion.y -= 0.04;
        let level = t.motion.x * t.motion.x + t.motion.z * t.motion.z;
        if t.grounded && level <= 1.0e-5 && t.age % 4 != 0 {
            return;
        }
        let wanted = t.motion;
        let from = t.at[1];
        let body = Aabb::new(
            from.add(-THING_HALF, 0.0, -THING_HALF),
            from.add(THING_HALF, 0.25, THING_HALF),
        );
        let boxes = self.boxes_near(body.expand_towards(wanted.x, wanted.y, wanted.z));
        let moved = collide(body, wanted, &boxes);
        t.at[1] = from + moved;
        t.grounded = moved.y != wanted.y && wanted.y < 0.0;
        if moved.x != wanted.x {
            t.motion.x = 0.0;
        }
        if moved.z != wanted.z {
            t.motion.z = 0.0;
        }
        if moved.y != wanted.y {
            t.motion.y = 0.0;
        }
        let drag = if t.grounded { 0.6 * 0.98 } else { 0.98 };
        t.motion = v3(t.motion.x * drag, t.motion.y * 0.98, t.motion.z * drag);
    }
    /// `BasinBlock.updateEntityAfterFallOn`, which a client runs too.
    fn lands_in_basin(&mut self, t: &Thing) -> bool {
        if !t.grounded {
            return false;
        }
        let p = t.at[1];
        let here = at(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
        match self.machine(here) {
            Some(Machine::Basin(b)) => b.insert(&t.item, 1) == 0,
            _ => false,
        }
    }
    fn boxes_near(&self, around: Aabb) -> Vec<Aabb> {
        let floor = |v: f64| v.floor() as i32;
        let (a, b) = (around.min, around.max);
        let cells = Selection::corners(
            at(floor(a.x), floor(a.y) - 1, floor(a.z)),
            at(floor(b.x), floor(b.y), floor(b.z)),
        );
        let mut out = Vec::new();
        for p in cells.positions() {
            if let Some(s) = self.state(p) {
                let c = p.corner();
                out.extend(collision(s).into_iter().map(|bb| bb.moved(c.x, c.y, c.z)));
            }
        }
        out
    }
}

/// `Shapes.collide`: how far `body` gets on its way `by`, up or down first.
fn collide(body: Aabb, by: V3, boxes: &[Aabb]) -> V3 {
    const NEAR: f64 = 1.0e-7;
    let apart = |a: [f64; 2], b: [f64; 2]| a[1] <= b[0] + NEAR || b[1] <= a[0] + NEAR;
    let mut body = body;
    let mut out = V3::ZERO;
    let span = |b: &Aabb| [[b.min.x, b.max.x], [b.min.y, b.max.y], [b.min.z, b.max.z]];
    let order = if by.x.abs() < by.z.abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    for axis in order {
        let mut d = [by.x, by.y, by.z][axis];
        let me = span(&body);
        for b in boxes {
            let it = span(b);
            if (0..3).any(|a| a != axis && apart(me[a], it[a])) {
                continue;
            }
            // One it already stands in does not stop it.
            if d > 0.0 && it[axis][0] >= me[axis][1] - NEAR {
                d = d.min((it[axis][0] - me[axis][1]).max(0.0));
            } else if d < 0.0 && it[axis][1] <= me[axis][0] + NEAR {
                d = d.max((it[axis][1] - me[axis][0]).min(0.0));
            }
        }
        let step = match axis {
            0 => v3(d, 0.0, 0.0),
            1 => v3(0.0, d, 0.0),
            _ => v3(0.0, 0.0, d),
        };
        body = body.moved(step.x, step.y, step.z);
        out = out + step;
    }
    out
}

/// The boxes of `getCollisionShape`, for the blocks an item lies on in a scene.
pub(super) fn collision(state: &State) -> Vec<Aabb> {
    let px = |a: [f64; 3], b: [f64; 3]| {
        let v = |[x, y, z]: [f64; 3]| v3(x, y, z) * (1.0 / 16.0);
        Aabb::new(v(a), v(b))
    };
    let whole = || vec![px([0.0; 3], [16.0; 3])];
    let Some(name) = state.name.strip_prefix("create:") else {
        let empty = ["water", "lava", "air", "lever", "comparator", "fire"];
        let id = state.name.strip_prefix("minecraft:").unwrap_or(&state.name);
        return if empty.contains(&id) {
            Vec::new()
        } else {
            whole()
        };
    };
    match name {
        "belt" | "depot" | "crushing_wheel_controller" => vec![px([0.0; 3], [16.0, 13.0, 16.0])],
        "basin" => vec![
            px([0.0, 2.0, 0.0], [16.0, 13.0, 2.0]),
            px([0.0, 2.0, 14.0], [16.0, 13.0, 16.0]),
            px([0.0, 2.0, 2.0], [2.0, 13.0, 14.0]),
            px([14.0, 2.0, 2.0], [16.0, 13.0, 14.0]),
            px([2.0, 2.0, 2.0], [14.0, 5.0, 14.0]),
        ],
        // `MECHANICAL_PROCESSOR_SHAPE`: open through the middle, items fall into the basin.
        "mechanical_press" | "mechanical_mixer" => vec![
            px([0.0; 3], [16.0, 16.0, 4.0]),
            px([0.0, 0.0, 12.0], [16.0; 3]),
            px([0.0, 0.0, 4.0], [4.0, 16.0, 12.0]),
            px([12.0, 0.0, 4.0], [16.0, 16.0, 12.0]),
        ],
        "blaze_burner" => vec![px([1.0, 0.0, 1.0], [15.0, 14.0, 15.0])],
        "millstone" => vec![
            px([0.0; 3], [16.0, 6.0, 16.0]),
            px([2.0, 6.0, 2.0], [14.0, 16.0, 14.0]),
        ],
        n if [
            "shaft",
            "cogwheel",
            "pipe",
            "pump",
            "funnel",
            "valve",
            "honey",
            "chocolate",
        ]
        .iter()
        .any(|open| n.contains(open)) =>
        {
            Vec::new()
        }
        _ => whole(),
    }
}

impl Basin {
    /// `ItemHandlerHelper.insertItemStacked` into the inputs: how many are left.
    fn insert(&mut self, item: &str, count: u8) -> u8 {
        if let Some((_, n)) = self.items.iter_mut().find(|(i, n)| i == item && *n < 64) {
            let room = (64 - *n).min(count);
            *n += room;
            return count - room;
        }
        if self.items.len() == BASIN_SLOTS {
            return count;
        }
        self.items.push((item.to_owned(), count));
        0
    }
    /// `tickVisualizedOutputs` and the ingredients' turning, faster while `mixing` as
    /// `lazyTick` sees it.
    fn tick(&mut self, mixing: bool) {
        for c in &mut self.fluids {
            c.tick(BASIN_CAPACITY);
        }
        self.lazy += 1;
        if self.lazy.is_multiple_of(10) {
            self.moving = mixing;
        }
        self.shown.retain_mut(|(_, left)| {
            *left -= 1;
            *left > 0
        });
        let target = if self.moving { 20.0 } else { 0.0 };
        self.speed += (target - self.speed) * 0.1;
        self.turn = [self.turn[1], self.turn[1] + self.speed];
    }
}

/// No fan blows in a scene: the item's unused fan progress keeps the scene's link to it.
fn tag(item: &mut Item, link: usize) {
    item.fan.time = link as i32 + 1;
}

/// What lies around a belt.
struct Around<'a> {
    world: &'a mut World,
    controller: Pos,
    first: Segment,
    length: i32,
    rpm: f32,
}

impl Around<'_> {
    fn at(&self, offset: i32) -> Pos {
        let c = self.controller.array();
        pos(belt::position_for_offset(
            c,
            &self.first,
            self.length,
            offset,
        ))
    }
    fn movement(&self) -> Dir {
        belt::movement_facing(self.rpm, self.first.facing)
    }
    fn past_end(&self) -> Pos {
        let forward = belt::direction_aware_speed(self.rpm, self.first.facing) > 0.0;
        self.at(if forward { self.length } else { -1 })
    }
}

impl Surroundings for Around<'_> {
    fn ending(&mut self) -> Ending {
        let next = self.past_end();
        if self.world.takes_items(next) {
            return Ending::Insert;
        }
        let whole = |s: &State| collision(s) == [Aabb::of(at(0, 0, 0))];
        if self.world.state(next).is_some_and(whole) {
            return Ending::Blocked;
        }
        Ending::Eject
    }
    fn insert(&mut self, item: &Item) -> Option<u8> {
        let (next, side) = (self.past_end(), self.movement());
        // `lazyClientItem`: the link does not follow an item to another belt.
        self.world.hand_to(next, item, side, true)
    }
    fn process(&mut self, segment: i32, item: &mut Item, locked: bool) -> Option<Process> {
        // A client leaves a held item where it is.
        if locked {
            return Some(Process::Hold);
        }
        let above = self.at(segment).offset(0, 2, 0);
        let speed = self.world.speed(above);
        let Some(Machine::Press(press)) = self.world.machine(above) else {
            return None;
        };
        // `BeltPressingCallbacks.onItemReceived`.
        Some(if speed == 0.0 {
            Process::Pass
        } else if press.running {
            Process::Hold
        } else if pressable(&item.item) {
            press.start(Mode::Belt);
            Process::Hold
        } else {
            Process::Pass
        })
    }
    fn funnel(&mut self, segment: i32) -> Option<(OnBelt, Dir)> {
        let p = beside(self.at(segment), Dir::Up);
        let state = self.world.state(p)?;
        if !state.name.ends_with("belt_funnel") {
            return None;
        }
        let on = OnBelt {
            facing: direction(state, "facing")?,
            shape: BeltShape::read(state.get("shape").unwrap_or("retracted"))?,
            powered: state.get("powered") == Some("true"),
        };
        Some((on, self.movement()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::Structure;

    fn level(blocks: &[([i32; 3], State)]) -> World {
        let mut w = World::new(&Structure::default());
        for (p, s) in blocks {
            w.put(pos(*p), s.clone());
        }
        w
    }
    /// A belt of `n` blocks towards +x that carries at 32 rpm.
    fn belt(n: i32) -> Vec<([i32; 3], State)> {
        let part = |x| match x {
            0 => "start",
            x if x == n - 1 => "end",
            _ => "middle",
        };
        let s = |x| {
            State::of("create:belt")
                .with("facing", "east")
                .with("slope", "horizontal")
                .with("part", part(x))
        };
        (0..n).map(|x| ([x, 0, 0], s(x))).collect()
    }
    fn run(w: &mut World, n: i32) {
        for x in 0..n {
            w.entity_mut(at(x, 0, 0)).unwrap().put_float("Speed", -32.0);
        }
    }
    fn on_belt(w: &World) -> Vec<(String, f32, bool)> {
        let Some(Machine::Belt(line)) = w.entity(at(0, 0, 0)).map(|e| &e.machine) else {
            panic!("a belt")
        };
        let of = |i: &Item| (i.item.clone(), i.position, i.locked);
        line.items.items.iter().map(of).collect()
    }
    fn tick(w: &mut World, n: u32) {
        for _ in 0..n {
            for x in 0..4 {
                w.tick_machine(at(x, 0, 0));
                w.tick_machine(at(x, 2, 0));
            }
            w.tick_things();
        }
    }

    #[test]
    fn an_item_rides_the_belt_and_falls_off_its_end() {
        let mut w = level(&belt(3));
        run(&mut w, 3);
        w.item_on_belt(at(0, 0, 0), Dir::West, "minecraft:stone", 1);
        assert_eq!(on_belt(&w).len(), 1);
        tick(&mut w, 10);
        let [(_, x, _)] = &on_belt(&w)[..] else {
            panic!("one item")
        };
        assert!((0.5..1.5).contains(x), "{x}");
        tick(&mut w, 40);
        assert!(on_belt(&w).is_empty());
        let [t] = &w.things[..] else {
            panic!("thrown off: {:?}", w.things)
        };
        assert!(t.at[1].x > 3.0 && t.link.is_none());
        tick(&mut w, 60);
        assert!(w.things.is_empty(), "it fell out of the scene");
    }

    #[test]
    fn a_linked_item_is_stalled_changed_and_let_go() {
        let mut w = level(&belt(4));
        run(&mut w, 4);
        w.item_on_belt(at(0, 0, 0), Dir::West, "minecraft:stone", 1);
        // Past the entrance: until then the belt takes no other from there.
        tick(&mut w, 20);
        w.item_on_belt(at(0, 0, 0), Dir::West, "minecraft:dirt", 2);
        w.linked(1).unwrap().locked = true;
        let held = on_belt(&w)[0].1;
        tick(&mut w, 5);
        assert_eq!(on_belt(&w)[0], ("minecraft:stone".to_owned(), held, true));
        w.linked(2).unwrap().item = "minecraft:clay".to_owned();
        w.linked(1).unwrap().locked = false;
        tick(&mut w, 1);
        let now = on_belt(&w);
        assert!(now[0].1 > held);
        assert_eq!(now[1].0, "minecraft:clay");
    }

    #[test]
    fn a_press_over_the_belt_stops_what_it_can_press_and_lets_the_rest_by() {
        let mut blocks = belt(4);
        blocks.push(([1, 2, 0], State::of("create:mechanical_press")));
        for (item, stops) in [
            ("minecraft:copper_ingot", true),
            ("create:copper_sheet", false),
        ] {
            let mut w = level(&blocks);
            run(&mut w, 4);
            w.entity_mut(at(1, 2, 0)).unwrap().put_float("Speed", 32.0);
            w.item_on_belt(at(0, 0, 0), Dir::West, item, 1);
            tick(&mut w, 25);
            assert_eq!(on_belt(&w)[0].2, stops, "{item}");
            let Machine::Press(p) = w.entity(at(1, 2, 0)).unwrap().machine else {
                panic!("a press")
            };
            assert_eq!(p.running, stops);
        }
    }

    #[test]
    fn a_belt_hands_its_items_to_the_depot_past_its_end() {
        let mut blocks = belt(2);
        blocks.push(([2, 0, 0], State::of("create:depot")));
        let mut w = level(&blocks);
        run(&mut w, 2);
        w.item_on_belt(at(0, 0, 0), Dir::West, "minecraft:stone", 1);
        tick(&mut w, 60);
        assert!(on_belt(&w).is_empty());
        let Machine::Depot(d) = &w.entity(at(2, 0, 0)).unwrap().machine else {
            panic!("a depot")
        };
        let (held, item, n) = d.held.as_ref().unwrap();
        // `DepotBehaviour.tick` stops it within 1/512 of the middle.
        assert!((0.5 - held.position).abs() <= 1.0 / 512.0);
        assert_eq!((&**item, *n), ("minecraft:stone", 1));
        w.clear_belt(at(2, 0, 0));
        assert!(
            matches!(&w.entity(at(2, 0, 0)).unwrap().machine, Machine::Depot(d) if d.held.is_none())
        );
    }

    #[test]
    fn what_falls_through_a_press_lands_in_the_basin() {
        let mut w = level(&[
            ([0, 0, 0], State::of("create:basin")),
            ([0, 2, 0], State::of("create:mechanical_press")),
        ]);
        w.throw(Some(1), "minecraft:brick", v3(0.5, 3.5, 0.5), V3::ZERO);
        for _ in 0..40 {
            w.tick_things();
        }
        assert!(w.things.is_empty());
        let Machine::Basin(b) = &w.entity(at(0, 0, 0)).unwrap().machine else {
            panic!("a basin")
        };
        assert_eq!(b.items, [("minecraft:brick".to_owned(), 1)]);
    }

    #[test]
    fn a_thing_lies_on_the_ground_it_falls_on() {
        let mut w = level(&[([0, 0, 0], State::of("minecraft:stone"))]);
        w.throw(Some(1), "minecraft:brick", v3(0.5, 2.0, 0.5), V3::ZERO);
        for _ in 0..40 {
            w.tick_things();
        }
        assert_eq!(w.things[0].at[1].y, 1.0);
    }

    #[test]
    fn a_mixer_stirs_at_the_bottom_and_comes_back() {
        let mut w = level(&[
            ([0, 0, 0], State::of("create:basin")),
            ([0, 2, 0], State::of("create:mechanical_mixer")),
        ]);
        w.entity_mut(at(0, 2, 0)).unwrap().put_float("Speed", 32.0);
        w.item_on_belt_like(at(0, 0, 0), Dir::Up, "minecraft:red_dye");
        w.mix(at(0, 2, 0));
        let (mut stirred, mut ticks) = (0, 0);
        while matches!(w.entity(at(0, 2, 0)).unwrap().machine, Machine::Mixer(m) if m.running) {
            tick(&mut w, 1);
            stirred += w.spawns.len();
            w.spawns.clear();
            ticks += 1;
            assert!(ticks < 400, "it never ends");
        }
        // log2(512 / 32) * 15 ticks at the bottom, a crumb each.
        assert!((60..=62).contains(&stirred), "{stirred}");
        let Machine::Basin(b) = &w.entity(at(0, 0, 0)).unwrap().machine else {
            panic!("a basin")
        };
        assert!(b.turn[1] > 200.0, "the ingredients turn: {:?}", b.turn);
    }

    #[test]
    fn a_replay_starts_with_empty_machines() {
        let mut w = level(&[([0, 0, 0], State::of("create:depot"))]);
        w.item_on_belt_like(at(0, 0, 0), Dir::West, "minecraft:stone");
        w.throw(None, "minecraft:stone", V3::ZERO, V3::ZERO);
        w.restore();
        assert!(w.things.is_empty() && w.entity(at(0, 0, 0)).is_none());
    }
}
