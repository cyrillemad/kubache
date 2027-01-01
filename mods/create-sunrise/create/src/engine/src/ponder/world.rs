//! `PonderLevel`: a scene's own blocks and block entities, with the structure they came from.

use super::geom::{Face, Pos, Selection, V3, at};
use super::machines::{Machine, Thing};
use super::plumbing::Plumbing;
use super::scene::Spawn;
use crate::kinetics::Axis;
use crate::schematic::{AIR, Nbt, Structure};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// `BlockState` as text: a block's id and the properties the scene names. A property left out
/// is the block's default one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub name: String,
    pub props: BTreeMap<String, String>,
}

/// A block state property a scene cycles: its name and its values in Java's order.
#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub name: &'static str,
    pub values: &'static [&'static str],
}

/// Properties scenes cycle by name.
pub mod props {
    use super::Prop;
    const BOOL: &[&str] = &["true", "false"];
    pub const TOP_SHAFT: Prop = Prop {
        name: "top_shaft",
        values: BOOL,
    };
    pub const BOTTOM_SHAFT: Prop = Prop {
        name: "bottom_shaft",
        values: BOOL,
    };
    pub const POWERED: Prop = Prop {
        name: "powered",
        values: BOOL,
    };
    pub const LIT: Prop = Prop {
        name: "lit",
        values: BOOL,
    };
    pub const HORIZONTAL_FACING: Prop = Prop {
        name: "facing",
        values: &["north", "south", "west", "east"],
    };
    /// `SequencedGearshiftBlock.STATE`.
    pub const SEQUENCE: Prop = Prop {
        name: "state",
        values: &["0", "1", "2", "3", "4", "5"],
    };
    /// `BlockStateProperties.POWER`.
    pub const POWER: Prop = Prop {
        name: "power",
        values: &[
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
        ],
    };
}

/// An axis as a block state names it.
pub fn axis_name(axis: Axis) -> &'static str {
    match axis {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

impl State {
    /// `getDefaultState()` of `name`.
    pub fn of(name: &str) -> State {
        State {
            name: name.to_owned(),
            props: BTreeMap::new(),
        }
    }
    pub fn air() -> State {
        State::of(AIR)
    }
    pub fn is_air(&self) -> bool {
        self.name == AIR
    }
    /// `setValue`.
    pub fn with(mut self, key: &str, value: impl fmt::Display) -> State {
        self.props.insert(key.to_owned(), value.to_string());
        self
    }
    /// `setValue(AXIS, axis)`.
    pub fn axis(self, axis: Axis) -> State {
        self.with("axis", axis_name(axis))
    }
    /// `setValue(FACING, face)`.
    pub fn facing(self, face: Face) -> State {
        self.with("facing", face.name())
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.props.get(key).map(String::as_str)
    }
    /// `cycle`: the property's next value. One the scene has not named counts as the last of its
    /// values: `false`, which is what a block's booleans default to.
    pub fn cycle(self, prop: Prop) -> State {
        let last = prop.values.len() - 1;
        let now = self
            .get(prop.name)
            .and_then(|v| prop.values.iter().position(|x| *x == v))
            .unwrap_or(last);
        self.with(prop.name, prop.values[(now + 1) % prop.values.len()])
    }
    /// `IRotate.getRotationAxis`, for the blocks scenes show turning.
    pub fn rotation_axis(&self) -> Option<Axis> {
        let axis = |v: &str| match v {
            "x" => Some(Axis::X),
            "y" => Some(Axis::Y),
            "z" => Some(Axis::Z),
            _ => None,
        };
        if let Some(a) = self.get("axis") {
            return axis(a);
        }
        let facing = Face::ALL
            .into_iter()
            .find(|f| Some(f.name()) == self.get("facing"))?
            .axis();
        // `DirectionalAxisKineticBlock`: the shaft lies across the way it faces.
        Some(match (self.get("axis_along_first"), facing) {
            (None, facing) => facing,
            (Some("true"), Axis::X) => Axis::Y,
            (Some("true"), Axis::Y | Axis::Z) => Axis::X,
            (Some(_), Axis::X | Axis::Y) => Axis::Z,
            (Some(_), Axis::Z) => Axis::Y,
        })
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        for (i, (k, v)) in self.props.iter().enumerate() {
            write!(f, "{}{k}={v}", if i == 0 { '[' } else { ',' })?;
        }
        f.write_str(if self.props.is_empty() { "" } else { "]" })
    }
}

/// `AllBlockEntityTypes`: each type scenes meet, whether it is a `KineticBlockEntity`, and its
/// valid blocks. A block keeps its entity while the new block is valid for the same type.
const TYPES: &[(&str, bool, &[&str])] = &[
    (
        "simple_kinetic",
        true,
        &["shaft", "cogwheel", "large_cogwheel"],
    ),
    ("motor", true, &["creative_motor"]),
    ("gearbox", true, &["gearbox"]),
    (
        "encased_shaft",
        true,
        &[
            "andesite_encased_shaft",
            "brass_encased_shaft",
            "encased_chain_drive",
            "metal_girder_encased_shaft",
        ],
    ),
    (
        "encased_cogwheel",
        true,
        &["andesite_encased_cogwheel", "brass_encased_cogwheel"],
    ),
    (
        "encased_large_cogwheel",
        true,
        &[
            "andesite_encased_large_cogwheel",
            "brass_encased_large_cogwheel",
        ],
    ),
    (
        "adjustable_chain_gearshift",
        true,
        &["adjustable_chain_gearshift"],
    ),
    ("encased_fan", true, &["encased_fan"]),
    ("clutch", true, &["clutch"]),
    ("gearshift", true, &["gearshift"]),
    ("turntable", true, &["turntable"]),
    ("hand_crank", true, &["hand_crank"]),
    ("gantry_shaft", true, &["gantry_shaft"]),
    ("gantry_pinion", true, &["gantry_carriage"]),
    ("chain_conveyor", true, &["chain_conveyor"]),
    ("mechanical_pump", true, &["mechanical_pump"]),
    ("fluid_valve", true, &["fluid_valve"]),
    ("hose_pulley", true, &["hose_pulley"]),
    ("belt", true, &["belt"]),
    ("mechanical_arm", true, &["mechanical_arm"]),
    (
        "mechanical_piston",
        true,
        &["mechanical_piston", "sticky_mechanical_piston"],
    ),
    ("windmill_bearing", true, &["windmill_bearing"]),
    ("mechanical_bearing", true, &["mechanical_bearing"]),
    ("clockwork_bearing", true, &["clockwork_bearing"]),
    ("rope_pulley", true, &["rope_pulley"]),
    ("elevator_pulley", true, &["elevator_pulley"]),
    ("drill", true, &["mechanical_drill"]),
    ("saw", true, &["mechanical_saw"]),
    ("powered_shaft", true, &["powered_shaft"]),
    ("flywheel", true, &["flywheel"]),
    ("millstone", true, &["millstone"]),
    ("crushing_wheel", true, &["crushing_wheel"]),
    ("water_wheel", true, &["water_wheel"]),
    ("large_water_wheel", true, &["large_water_wheel"]),
    ("mechanical_press", true, &["mechanical_press"]),
    ("mechanical_mixer", true, &["mechanical_mixer"]),
    ("deployer", true, &["deployer"]),
    ("mechanical_crafter", true, &["mechanical_crafter"]),
    ("sequenced_gearshift", true, &["sequenced_gearshift"]),
    (
        "rotation_speed_controller",
        true,
        &["rotation_speed_controller"],
    ),
    ("speedometer", true, &["speedometer"]),
    ("stressometer", true, &["stressometer"]),
    ("weighted_ejector", true, &["weighted_ejector"]),
    ("flap_display", true, &["display_board"]),
    ("depot", false, &["depot"]),
    ("basin", false, &["basin"]),
    ("blaze_burner", false, &["blaze_burner"]),
    ("spout", false, &["spout"]),
    ("item_drain", false, &["item_drain"]),
    ("fluid_tank", false, &["fluid_tank"]),
    ("creative_fluid_tank", false, &["creative_fluid_tank"]),
    ("fluid_pipe", false, &["fluid_pipe"]),
    ("encased_fluid_pipe", false, &["encased_fluid_pipe"]),
    ("glass_fluid_pipe", false, &["glass_fluid_pipe"]),
    ("smart_fluid_pipe", false, &["smart_fluid_pipe"]),
    (
        "funnel",
        false,
        &[
            "andesite_funnel",
            "brass_funnel",
            "andesite_belt_funnel",
            "brass_belt_funnel",
        ],
    ),
    ("chute", false, &["chute"]),
    (
        "crushing_wheel_controller",
        false,
        &["crushing_wheel_controller"],
    ),
    ("nixie_tube", false, &["nixie_tube"]),
    ("analog_lever", false, &["analog_lever"]),
    ("redstone_link", false, &["redstone_link"]),
    ("cuckoo_clock", true, &["cuckoo_clock"]),
];

/// The type of `name`'s block entity and whether it is kinetic. Valve handles and nixie tubes
/// come in every colour.
fn entity_type(name: &str) -> Option<(&'static str, bool)> {
    let name = name.strip_prefix("create:")?;
    if name.ends_with("valve_handle") {
        return Some(("valve_handle", true));
    }
    if name.ends_with("nixie_tube") {
        return Some(("nixie_tube", false));
    }
    TYPES
        .iter()
        .find(|(_, _, blocks)| blocks.contains(&name))
        .map(|(ty, kinetic, _)| (*ty, *kinetic))
}

/// A block entity of a scene: its saved data and the state that lives between ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    /// What it carries or how far its work is, for those that do any.
    pub machine: Machine,
    /// Its type's id without the namespace.
    pub ty: String,
    pub kinetic: bool,
    pub nbt: BTreeMap<String, Nbt>,
    /// `GaugeBlockEntity.dialState`, the tick before and now.
    pub dial: [f32; 2],
    /// `IBearingBlockEntity` angle, the tick before and now, in degrees; a hand crank's
    /// (`independentAngle`) now and a tick on.
    pub angle: [f32; 2],
    /// `HandCrankBlockEntity.chasingAngularVelocity`, in degrees a tick.
    chase: f32,
}

impl Entity {
    fn new(ty: &str, kinetic: bool, nbt: BTreeMap<String, Nbt>) -> Entity {
        Entity {
            machine: Machine::None,
            ty: ty.to_owned(),
            kinetic,
            nbt,
            dial: [0.0; 2],
            angle: [0.0; 2],
            chase: 0.0,
        }
    }
    /// The angle the block's turning part is drawn at.
    pub fn turn(&self, pt: f32) -> f32 {
        // `getInterpolatedAngle` of a virtual bearing: half a tick ahead.
        let t = if self.is_crank() { pt } else { pt + 0.5 };
        self.angle[0] + (self.angle[1] - self.angle[0]) * t
    }
    /// `DirectionalShaftHalvesBlockEntity.getSourceFacing` at `pos`: the nearest direction to
    /// the saved source, which a structure keeps as it was in the world it was built in.
    pub fn source_facing(&self, pos: Pos) -> Option<Face> {
        let Some(Nbt::Compound(source)) = self.nbt.get("Source") else {
            return None;
        };
        let at = |k: &str| match source.get(k) {
            Some(Nbt::Int(v)) => i64::from(*v),
            _ => 0,
        };
        let to = [
            at("X") - i64::from(pos.x),
            at("Y") - i64::from(pos.y),
            at("Z") - i64::from(pos.z),
        ];
        // `Direction.getNearest`: the first best in the order down, up, north, south, west, east.
        let along = |f: Face| {
            (0..3)
                .map(|i| to[i] * i64::from(f.normal()[i]))
                .sum::<i64>()
        };
        Face::ALL.into_iter().rev().max_by_key(|&f| along(f))
    }
    /// `getFloat`: 0 when missing.
    pub fn float(&self, key: &str) -> f32 {
        match self.nbt.get(key) {
            Some(Nbt::Float(bits)) => f32::from_bits(*bits),
            _ => 0.0,
        }
    }
    pub fn put_float(&mut self, key: &str, v: f32) {
        self.nbt.insert(key.to_owned(), Nbt::Float(v.to_bits()));
    }
    /// `NBTHelper.writeEnum` and `putString`.
    pub fn put_string(&mut self, key: &str, v: &str) {
        self.nbt.insert(key.to_owned(), Nbt::String(v.to_owned()));
    }
    /// `ItemStack.saveOptional` of one item.
    pub fn put_item(&mut self, key: &str, id: &str) {
        let stack = Nbt::compound([("id", Nbt::String(id.to_owned())), ("count", Nbt::Int(1))]);
        self.nbt.insert(key.to_owned(), stack);
    }
    pub fn put_int(&mut self, key: &str, v: i32) {
        self.nbt.insert(key.to_owned(), Nbt::Int(v));
    }
    /// `KineticBlockEntity.getSpeed`.
    pub fn speed(&self) -> f32 {
        if self.kinetic {
            self.float("Speed")
        } else {
            0.0
        }
    }
    fn is_crank(&self) -> bool {
        self.ty == "hand_crank"
    }
    fn is_gauge(&self) -> bool {
        self.ty == "speedometer" || self.ty == "stressometer"
    }
}

/// Where a scene's random numbers start.
const SEED: u64 = 0x2545_F491_4F6C_DD1D;

/// `PonderLevel`.
#[derive(Clone, Debug, Default)]
pub struct World {
    blocks: HashMap<Pos, State>,
    entities: HashMap<Pos, Entity>,
    original_blocks: HashMap<Pos, State>,
    original_entities: HashMap<Pos, Entity>,
    /// `getBounds()`: the lowest and highest positions.
    bounds: (Pos, Pos),
    original_bounds: (Pos, Pos),
    /// `blockBreakingProgressions`.
    pub breaking: HashMap<Pos, u8>,
    /// Its item entities.
    pub things: Vec<Thing>,
    /// The particles its machines threw up since they were last taken.
    pub(super) spawns: Vec<Spawn>,
    /// Its pipes and what flows in them.
    pub(super) plumbing: Plumbing,
    /// `RandomSource`, the same at each start.
    pub(super) seed: u64,
}

impl World {
    /// A world holding `structure` with its corner at the origin, backed up as `createBackup`
    /// does.
    pub fn new(structure: &Structure) -> World {
        let mut w = World::default();
        for info in &structure.blocks {
            let Some(state) = structure.palette.get(info.state) else {
                continue;
            };
            let (name, props) = state.clone().into_parts();
            if name == crate::schematic::STRUCTURE_VOID {
                continue;
            }
            let [x, y, z] = info.pos;
            let pos = at(x, y, z);
            w.put(pos, State { name, props });
            if let (Some(Nbt::Compound(nbt)), Some(e)) = (&info.nbt, w.entities.get_mut(&pos)) {
                e.nbt = nbt.clone();
                e.machine = Machine::of(&e.ty, pos, &w.blocks[&pos], &e.nbt);
            }
        }
        w.back_up();
        w
    }
    /// A world that `build` fills, backed up like one of a structure.
    pub fn built(build: impl FnOnce(&mut World)) -> World {
        let mut w = World::default();
        build(&mut w);
        w.back_up();
        w
    }
    fn back_up(&mut self) {
        self.seed = SEED;
        self.original_blocks = self.blocks.clone();
        self.original_entities = self.entities.clone();
        self.original_bounds = self.bounds;
        self.lay_pipes();
    }
    /// `restore`.
    pub fn restore(&mut self) {
        self.blocks = self.original_blocks.clone();
        self.entities = self.original_entities.clone();
        self.bounds = self.original_bounds;
        self.breaking.clear();
        self.things.clear();
        self.spawns.clear();
        self.seed = SEED;
        self.lay_pipes();
    }
    /// `restoreBlocks`.
    pub fn restore_blocks(&mut self, selection: &Selection) {
        for p in selection.positions() {
            if let Some(s) = self.original_blocks.get(&p) {
                self.blocks.insert(p, s.clone());
            }
            if let Some(e) = self.original_entities.get(&p) {
                self.entities.insert(p, e.clone());
            }
            self.lay_pipe(p);
        }
    }
    /// `getBounds().getXSpan()` and so on.
    pub fn size(&self) -> [i32; 3] {
        let (a, b) = self.bounds;
        [b.x - a.x + 1, b.y - a.y + 1, b.z - a.z + 1]
    }
    pub fn in_bounds(&self, p: Pos) -> bool {
        Selection::Simple(self.bounds.0, self.bounds.1).contains(p)
    }
    pub fn state(&self, p: Pos) -> Option<&State> {
        self.blocks.get(&p).filter(|s| !s.is_air())
    }
    pub fn entity(&self, p: Pos) -> Option<&Entity> {
        self.entities.get(&p)
    }
    pub(super) fn entity_positions(&self) -> Vec<Pos> {
        self.entities.keys().copied().collect()
    }
    pub(super) fn entities_mut(&mut self) -> impl Iterator<Item = &mut Entity> {
        self.entities.values_mut()
    }
    pub fn entity_mut(&mut self, p: Pos) -> Option<&mut Entity> {
        self.entities.get_mut(&p)
    }
    /// `setBlock`: the bounds grow to hold it, and the block entity stays only while its type
    /// still fits.
    pub fn put(&mut self, p: Pos, state: State) {
        let (a, b) = self.bounds;
        self.bounds = (
            at(a.x.min(p.x), a.y.min(p.y), a.z.min(p.z)),
            at(b.x.max(p.x), b.y.max(p.y), b.z.max(p.z)),
        );
        let was = self.entities.get(&p).map(|e| e.ty.clone());
        match entity_type(&state.name) {
            None => {
                self.entities.remove(&p);
            }
            Some((ty, kinetic)) => {
                if self.entities.get(&p).is_none_or(|e| e.ty != ty) {
                    let mut e = Entity::new(ty, kinetic, BTreeMap::new());
                    e.machine = Machine::of(ty, p, &state, &e.nbt);
                    self.entities.insert(p, e);
                }
            }
        }
        self.blocks.insert(p, state);
        if was != self.entities.get(&p).map(|e| e.ty.clone()) {
            self.lay_pipe(p);
        }
    }
    /// The block entities' own ticks, for those of a shown section.
    pub fn tick_entities(&mut self, selection: &Selection, random: &mut impl FnMut() -> f32) {
        // In a fixed order, so a replay draws the same random numbers.
        for p in selection.positions() {
            let Some(e) = self.entities.get_mut(&p) else {
                continue;
            };
            if e.is_crank() {
                // `HandCrankBlockEntity.tick`: `convertToAngular` is 0.3 degrees a tick an RPM.
                e.chase += (e.speed() * 3.0 / 10.0 - e.chase) / 4.0;
                let now = e.angle[0] + e.chase;
                e.angle = [now, now + e.chase];
                continue;
            }
            if !e.is_gauge() {
                self.tick_machine(p);
                continue;
            }
            let target = e.float("Value");
            let was = e.dial[1];
            let mut now = was + (target - was) * 0.125;
            if now > 1.0 && random() < 0.5 {
                now -= (now - 1.0) * random();
            }
            e.dial = [was, now];
        }
    }
}

/// A block's `getParticleInitialRadius` and `getParticleTargetRadius`.
pub fn particle_radii(name: &str) -> (f32, f32) {
    match name.strip_prefix("create:").unwrap_or(name) {
        "shaft" | "powered_shaft" => (0.125, 0.35),
        "gantry_shaft" => (0.25, 0.35),
        "large_cogwheel" | "water_wheel" | "crushing_wheel" => (1.0, 1.125),
        "mechanical_mixer" | "mechanical_crafter" => (0.75, 0.85),
        "large_water_wheel" => (2.25, 2.5),
        "flywheel" => (1.75, 2.0),
        _ => (0.75, 0.65),
    }
}

/// Where a circling particle stands: `offset` turned `degrees` about `axis`.
pub fn circle(axis: Axis, radius: f64, degrees: f64) -> V3 {
    let offset = if axis == Axis::Y {
        super::geom::v3(radius, 0.0, 0.0)
    } else {
        super::geom::v3(0.0, radius, 0.0)
    };
    super::geom::Mat::IDENTITY
        .rotate(axis, degrees)
        .point(offset)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::schematic::{BlockInfo, PaletteState};

    /// A structure of `(pos, block, Speed)`.
    pub fn structure(blocks: &[([i32; 3], &str, Option<f32>)]) -> Structure {
        let mut s = Structure {
            data_version: None,
            size: [0; 3],
            palette: Vec::new(),
            blocks: Vec::new(),
            entities: Vec::new(),
        };
        for (pos, name, speed) in blocks {
            s.blocks.push(BlockInfo {
                pos: *pos,
                state: s.palette.len(),
                nbt: speed.map(|v| Nbt::compound([("Speed", Nbt::Float(v.to_bits()))])),
            });
            let state = PaletteState::new((*name).to_owned(), BTreeMap::new());
            s.palette.push(state.unwrap());
        }
        s
    }

    #[test]
    fn a_state_writes_itself_as_a_command_does() {
        let s = State::of("create:shaft")
            .axis(Axis::X)
            .with("waterlogged", false);
        assert_eq!(s.to_string(), "create:shaft[axis=x,waterlogged=false]");
        assert_eq!(State::air().to_string(), "minecraft:air");
    }

    #[test]
    fn cycling_an_unnamed_boolean_turns_it_on() {
        let s = State::of("create:andesite_encased_cogwheel").cycle(props::TOP_SHAFT);
        assert_eq!(s.get("top_shaft"), Some("true"));
        assert_eq!(s.cycle(props::TOP_SHAFT).get("top_shaft"), Some("false"));
    }

    #[test]
    fn a_shaft_keeps_the_cogwheels_speed_and_a_casing_does_not() {
        let mut w = World::new(&structure(&[([0, 0, 0], "create:cogwheel", Some(32.0))]));
        w.put(at(0, 0, 0), State::of("create:shaft"));
        assert_eq!(w.entity(at(0, 0, 0)).unwrap().speed(), 32.0);
        w.put(at(0, 0, 0), State::of("create:brass_encased_shaft"));
        assert_eq!(w.entity(at(0, 0, 0)).unwrap().speed(), 0.0);
    }

    #[test]
    fn restoring_undoes_every_edit() {
        let mut w = World::new(&structure(&[([0, 0, 0], "create:shaft", Some(8.0))]));
        w.put(at(4, 2, 0), State::of("minecraft:stone"));
        w.put(at(0, 0, 0), State::air());
        assert_eq!(w.size(), [5, 3, 1]);
        w.restore();
        assert_eq!(w.size(), [1, 1, 1]);
        assert_eq!(w.entity(at(0, 0, 0)).unwrap().speed(), 8.0);
        assert!(w.state(at(4, 2, 0)).is_none());
    }

    #[test]
    fn a_dial_covers_an_eighth_of_the_way_each_tick() {
        let mut w = World::new(&structure(&[([0, 0, 0], "create:speedometer", None)]));
        let p = at(0, 0, 0);
        w.entity_mut(p).unwrap().put_float("Value", 0.8);
        w.tick_entities(&Selection::corners(p, p), &mut || 0.0);
        w.tick_entities(&Selection::corners(p, p), &mut || 0.0);
        let [was, now] = w.entity(p).unwrap().dial;
        assert!((was - 0.1).abs() < 1e-6 && (now - 0.1875).abs() < 1e-6);
    }

    #[test]
    fn a_crank_speeds_up_by_a_quarter_of_the_way_each_tick() {
        let mut w = World::new(&structure(&[([0, 0, 0], "create:hand_crank", Some(32.0))]));
        let p = at(0, 0, 0);
        let all = Selection::corners(p, p);
        // 32 RPM is 9.6 degrees a tick: 2.4, then 1.8 more.
        w.tick_entities(&all, &mut || 0.0);
        w.tick_entities(&all, &mut || 0.0);
        let e = w.entity(p).unwrap();
        assert!((e.turn(0.0) - 6.6).abs() < 1e-4, "{}", e.turn(0.0));
        assert!((e.turn(0.5) - 8.7).abs() < 1e-4, "{}", e.turn(0.5));
    }

    #[test]
    fn a_bearing_is_drawn_half_a_tick_ahead() {
        let mut w = World::new(&structure(&[(
            [0, 0, 0],
            "create:mechanical_bearing",
            None,
        )]));
        let p = at(0, 0, 0);
        w.entity_mut(p).unwrap().angle = [10.0, 20.0];
        assert_eq!(w.entity(p).unwrap().turn(0.0), 15.0);
        assert_eq!(w.entity(p).unwrap().turn(1.0), 25.0);
    }

    #[test]
    fn a_source_saved_elsewhere_faces_as_java_reads_it() {
        let mut w = World::new(&structure(&[([3, 1, 2], "create:clutch", Some(32.0))]));
        let p = at(3, 1, 2);
        assert_eq!(w.entity(p).unwrap().source_facing(p), None);
        let source = Nbt::compound([
            ("X", Nbt::Int(40)),
            ("Y", Nbt::Int(58)),
            ("Z", Nbt::Int(84)),
        ]);
        let e = w.entity_mut(p).unwrap();
        e.nbt.insert("Source".to_owned(), source);
        // Structures keep the position it had in the world they were built in.
        assert_eq!(e.source_facing(p), Some(Face::South));
        assert_eq!(e.source_facing(at(39, 58, 84)), Some(Face::East));
        // As far one way as another: the first of `Direction`.
        assert_eq!(e.source_facing(at(39, 58, 83)), Some(Face::South));
    }
}
