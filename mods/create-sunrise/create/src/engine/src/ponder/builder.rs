//! `SceneBuilder` and `CreateSceneBuilder`: what a scene's code writes its schedule with. The
//! names are Java's, so a scene reads line by line beside the one it was ported from.

use super::geom::{Aabb, Face, Pos, Selection, V3, at, v3};
use super::machines::dir;
use super::outline::Slot;
use super::scene::{
    BASE, BirdPose, Creature, Emitter, Icon, Input, Instruction, Link, Palette, Pointing, Scene,
    Text, Words,
};
use super::world::{Entity, Prop, State, props};
use crate::arm::Phase;
use crate::kinetics::Axis;
use crate::press::Mode;
use crate::tank::Fluid;
use std::sync::Arc;

/// `SceneBuildingUtil`: positions, vectors and selections of a scene of `size`.
#[derive(Clone, Copy, Debug)]
pub struct Util {
    size: [i32; 3],
}

impl Util {
    pub fn new(size: [i32; 3]) -> Util {
        Util { size }
    }
    pub fn select(&self) -> Select {
        Select { size: self.size }
    }
    pub fn vector(&self) -> Vectors {
        Vectors
    }
    pub fn grid(&self) -> Grid {
        Grid
    }
}

/// `PositionUtil`.
#[derive(Clone, Copy, Debug)]
pub struct Grid;

impl Grid {
    pub fn at(&self, x: i32, y: i32, z: i32) -> Pos {
        at(x, y, z)
    }
    pub fn zero(&self) -> Pos {
        at(0, 0, 0)
    }
}

/// `VectorUtil`.
#[derive(Clone, Copy, Debug)]
pub struct Vectors;

impl Vectors {
    pub fn of(&self, x: f64, y: f64, z: f64) -> V3 {
        v3(x, y, z)
    }
    pub fn center_of(&self, p: Pos) -> V3 {
        p.center()
    }
    pub fn top_of(&self, p: Pos) -> V3 {
        self.block_surface(p, Face::Up)
    }
    pub fn block_surface(&self, p: Pos, face: Face) -> V3 {
        p.center() + face.vector() * 0.5
    }
}

/// `SelectionUtil`.
#[derive(Clone, Copy, Debug)]
pub struct Select {
    size: [i32; 3],
}

impl Select {
    pub fn everywhere(&self) -> Selection {
        let [x, y, z] = self.size;
        Selection::corners(at(0, 0, 0), at(x - 1, y - 1, z - 1))
    }
    pub fn position(&self, p: Pos) -> Selection {
        Selection::corners(p, p)
    }
    pub fn from_to(&self, a: Pos, b: Pos) -> Selection {
        Selection::corners(a, b)
    }
    /// `cuboid`: `size` is how far the far corner lies from `origin`.
    pub fn cuboid(&self, origin: Pos, size: Pos) -> Selection {
        Selection::corners(origin, origin.offset(size.x, size.y, size.z))
    }
    pub fn column(&self, x: i32, z: i32) -> Selection {
        self.cuboid(at(x, 1, z), at(0, self.size[1], 0))
    }
    pub fn layer(&self, y: i32) -> Selection {
        self.layers(y, 1)
    }
    pub fn layers_from(&self, y: i32) -> Selection {
        self.layers(y, self.size[1] - y)
    }
    pub fn layers(&self, y: i32, height: i32) -> Selection {
        let [w, h, d] = self.size;
        self.cuboid(at(0, y, 0), at(w - 1, (h - y).min(height) - 1, d - 1))
    }
}

/// `SceneBuilder`.
pub struct SceneBuilder<'a> {
    pub(super) scene: &'a mut Scene,
}

impl SceneBuilder<'_> {
    pub fn title(&mut self, id: &str, title: &str) {
        self.scene.id = id.to_owned();
        self.scene.title = title.to_owned();
    }
    pub fn configure_base_plate(&mut self, x: i32, z: i32, size: i32) {
        self.scene.plate = [x, z];
        self.scene.plate_size = size;
    }
    pub fn scale_scene_view(&mut self, factor: f32) {
        self.scene.scale = factor;
    }
    pub fn remove_shadow(&mut self) {
        self.scene.hide_shadow = true;
    }
    pub fn set_scene_offset_y(&mut self, y: f32) {
        self.scene.offset_y = y;
    }
    pub fn show_base_plate(&mut self) {
        let ([x, z], size) = (self.scene.plate, self.scene.plate_size - 1);
        let plate = Selection::corners(at(x, 0, z), at(x + size, 0, z + size));
        self.world().show_section(plate, Face::Up);
    }
    pub fn idle(&mut self, ticks: u32) {
        self.scene.push(Instruction::Idle(ticks));
    }
    pub fn idle_seconds(&mut self, seconds: u32) {
        self.idle(seconds * 20);
    }
    pub fn mark_as_finished(&mut self) {
        self.scene.push(Instruction::Finish);
    }
    pub fn set_next_up_enabled(&mut self, enabled: bool) {
        self.edit(move |s| s.next_up = enabled);
    }
    pub fn rotate_camera_y(&mut self, degrees: f32) {
        self.edit(move |s| s.turn_camera(0.0, degrees));
    }
    pub fn add_keyframe(&mut self) {
        self.scene.push(Instruction::Keyframe { delayed: false });
    }
    pub fn add_lazy_keyframe(&mut self) {
        self.scene.push(Instruction::Keyframe { delayed: true });
    }
    /// A `new Object()` to keep an outline under.
    pub fn slot(&mut self) -> Slot {
        self.scene.slots += 1;
        Slot::Unique(self.scene.slots)
    }
    fn edit(&mut self, f: impl Fn(&mut Scene) + Send + Sync + 'static) {
        self.scene.push(Instruction::Simple(Arc::new(f)));
    }
    pub fn world(&mut self) -> WorldInstructions<'_> {
        WorldInstructions(SceneBuilder { scene: self.scene })
    }
    pub fn overlay(&mut self) -> Overlay<'_> {
        Overlay(self.scene)
    }
    pub fn special(&mut self) -> Special<'_> {
        Special(SceneBuilder { scene: self.scene })
    }
    pub fn effects(&mut self) -> Effects<'_> {
        Effects(SceneBuilder { scene: self.scene })
    }
}

/// `WorldInstructions`.
pub struct WorldInstructions<'a>(SceneBuilder<'a>);

impl WorldInstructions<'_> {
    fn show(&mut self, s: Selection, from: Face, ticks: u32, onto: Option<usize>) -> Link {
        let section = self.0.scene.add_section(Some(s));
        self.0.scene.push(Instruction::Show {
            section,
            from,
            ticks,
            onto,
        });
        Link(section)
    }
    pub fn show_section(&mut self, s: Selection, from: Face) {
        self.show(s, from, 15, Some(BASE));
    }
    pub fn show_section_and_merge(&mut self, s: Selection, from: Face, onto: Link) {
        self.show(s, from, 15, Some(onto.0));
    }
    pub fn glue_block_onto(&mut self, p: Pos, from: Face, onto: Link) {
        self.show(Selection::corners(p, p), from, 15, Some(onto.0));
    }
    pub fn show_independent_section(&mut self, s: Selection, from: Face) -> Link {
        self.show(s, from, 15, None)
    }
    pub fn show_independent_section_immediately(&mut self, s: Selection) -> Link {
        self.show(s, Face::Down, 0, None)
    }
    pub fn hide_section(&mut self, s: Selection, to: Face) {
        let link = self.make_section_independent(s);
        self.hide_independent_section(link, to);
    }
    pub fn hide_independent_section(&mut self, link: Link, to: Face) {
        self.0.scene.push(Instruction::Hide {
            section: link.0,
            to,
        });
    }
    pub fn make_section_independent(&mut self, s: Selection) -> Link {
        let section = self.0.scene.add_section(Some(s.clone()));
        self.0.edit(move |scene| {
            scene.erase(&s);
            scene.enter(section);
        });
        Link(section)
    }
    pub fn rotate_section(&mut self, link: Link, x: f64, y: f64, z: f64, ticks: u32) {
        let by = v3(x, y, z);
        self.0.scene.push(Instruction::Rotate {
            section: link.0,
            by,
            ticks,
        });
    }
    pub fn move_section(&mut self, link: Link, by: V3, ticks: u32) {
        self.0.scene.push(Instruction::Move {
            section: link.0,
            by,
            ticks,
        });
    }
    pub fn configure_center_of_rotation(&mut self, link: Link, at: V3) {
        self.0.edit(move |s| s.set_center(link.0, at));
    }
    pub fn configure_stabilization(&mut self, link: Link, at: V3) {
        self.0.edit(move |s| s.stabilize(link.0, at));
    }
    pub fn restore_blocks(&mut self, s: Selection) {
        self.0.edit(move |scene| scene.world.restore_blocks(&s));
    }
    fn replace(
        &mut self,
        s: Selection,
        f: impl Fn(State) -> State + Send + Sync + 'static,
        air: bool,
        particles: bool,
    ) {
        let f: super::scene::Modify = Arc::new(f);
        self.0
            .edit(move |scene| scene.replace(&s, &f, air, particles));
    }
    pub fn set_blocks(&mut self, s: Selection, state: State, particles: bool) {
        self.replace(s, move |_| state.clone(), true, particles);
    }
    pub fn set_block(&mut self, p: Pos, state: State, particles: bool) {
        self.set_blocks(Selection::corners(p, p), state, particles);
    }
    pub fn destroy_block(&mut self, p: Pos) {
        self.set_block(p, State::air(), true);
    }
    pub fn replace_blocks(&mut self, s: Selection, state: State, particles: bool) {
        self.modify_blocks(s, move |_| state.clone(), particles);
    }
    pub fn modify_blocks(
        &mut self,
        s: Selection,
        f: impl Fn(State) -> State + Send + Sync + 'static,
        particles: bool,
    ) {
        self.replace(s, f, false, particles);
    }
    pub fn modify_block(
        &mut self,
        p: Pos,
        f: impl Fn(State) -> State + Send + Sync + 'static,
        particles: bool,
    ) {
        self.modify_blocks(Selection::corners(p, p), f, particles);
    }
    pub fn cycle_block_property(&mut self, p: Pos, prop: Prop) {
        self.modify_block(p, move |s| s.cycle(prop), false);
    }
    pub fn toggle_redstone_power(&mut self, s: Selection) {
        self.modify_blocks(
            s,
            |mut s| {
                if let Some(power) = s.get("power") {
                    let on = if power == "0" { "15" } else { "0" };
                    s = s.with("power", on);
                }
                for prop in [props::POWERED, props::LIT] {
                    if s.get(prop.name).is_some() {
                        s = s.cycle(prop);
                    }
                }
                s
            },
            false,
        );
    }
    /// `modifyBlockEntityNBT` and `modifyBlockEntity`, for entities of type `ty`.
    pub fn modify_block_entity(
        &mut self,
        s: Selection,
        ty: &'static str,
        f: impl Fn(&mut Entity) + Send + Sync + 'static,
    ) {
        self.0.edit(move |scene| {
            for p in s.positions() {
                if let Some(e) = scene.world.entity_mut(p).filter(|e| e.ty == ty) {
                    f(e);
                }
            }
        });
    }
    pub fn modify_kinetic_speed(
        &mut self,
        s: Selection,
        f: impl Fn(f32) -> f32 + Send + Sync + 'static,
    ) {
        self.0.edit(move |scene| scene.change_speed(&s, &f));
    }
    pub fn set_kinetic_speed(&mut self, s: Selection, speed: f32) {
        self.modify_kinetic_speed(s, move |_| speed);
    }
    pub fn multiply_kinetic_speed(&mut self, s: Selection, by: f32) {
        self.modify_kinetic_speed(s, move |v| v * by);
    }
    pub fn rotate_bearing(&mut self, pos: Pos, by: f32, ticks: u32) {
        self.0.scene.push(Instruction::Bearing { pos, by, ticks });
    }
    /// `FluidTankBlockEntity.getTankInventory().fill` and the like of the block at `p`.
    pub fn fill_tank(&mut self, p: Pos, fluid: Fluid, amount: u32) {
        self.0.edit(move |scene| {
            scene.world.fill_fluid(p, fluid, amount, true, true);
        });
    }
    pub fn drain_tank(&mut self, p: Pos, amount: u32) {
        self.0.edit(move |scene| {
            scene.world.drain_fluid(p, amount, None, true);
        });
    }
    /// `CreativeSmartFluidTank.setContainedFluid`.
    pub fn set_creative_fluid(&mut self, p: Pos, fluid: Fluid) {
        self.0
            .edit(move |scene| scene.world.set_contained(p, fluid));
    }
    /// `propagatePipeChange`.
    pub fn propagate_pipe_change(&mut self, p: Pos) {
        self.0.edit(move |scene| scene.world.pipe_change(p));
    }
    /// `setFilterData` of smart pipes.
    pub fn set_filter_data(&mut self, s: Selection, item: &'static str) {
        self.0.edit(move |scene| scene.world.set_filter(&s, item));
    }
    /// The spout's `ProcessingTicks` set to a whole filling.
    pub fn start_spout(&mut self, p: Pos) {
        self.0.edit(move |scene| scene.world.start_spout(p));
    }
    /// `FluidValveBlockEntity.onSpeedChanged(0)`.
    pub fn valve_speed_changed(&mut self, p: Pos) {
        self.0.edit(move |scene| scene.world.turn_valve(p));
    }
    /// `WaterWheelBlockEntity.applyMaterialIfValid`: the wheel wears `block`.
    pub fn set_wheel_material(&mut self, p: Pos, block: &'static str) {
        self.0.edit(move |scene| {
            if let Some(e) = scene.world.entity_mut(p) {
                let name = crate::schematic::Nbt::String(block.to_owned());
                let state = crate::schematic::Nbt::compound([("Name", name)]);
                e.nbt.insert("Material".into(), state);
            }
        });
    }
}

/// `ElementLink<EntityElement>` or `ElementLink<BeltItemElement>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThingLink(usize);

/// `ElementLink<ParrotElement>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BirdLink(usize);

/// What `CreateSceneBuilder` does to items and machines.
impl WorldInstructions<'_> {
    fn thing(&mut self) -> usize {
        self.0.scene.things += 1;
        self.0.scene.things
    }
    pub fn create_item_entity(&mut self, at: V3, motion: V3, item: &'static str) -> ThingLink {
        let link = self.thing();
        self.0
            .edit(move |s| s.world.throw(Some(link), item, at, motion));
        ThingLink(link)
    }
    /// `modifyEntity(link, Entity::discard)`.
    pub fn discard_entity(&mut self, link: ThingLink) {
        self.0
            .edit(move |s| s.world.things.retain(|t| t.link != Some(link.0)));
    }
    /// `modifyEntities(ItemEntity.class, Entity::discard)`.
    pub fn discard_item_entities(&mut self) {
        self.0.edit(|s| s.world.things.clear());
    }
    /// `createEntity` of a creature that stands still.
    pub fn create_entity(&mut self, kind: &'static str, at: V3, yaw: f32) {
        self.0
            .edit(move |s| s.creatures.push(Creature { kind, at, yaw }));
    }
    /// `modifyEntities(<kind>.class, Entity::discard)`.
    pub fn discard_entities(&mut self, kind: &'static str) {
        self.0.edit(move |s| s.creatures.retain(|c| c.kind != kind));
    }
    /// `createItemOnBelt`.
    pub fn create_item_on_belt(&mut self, p: Pos, from: Face, item: &'static str) -> ThingLink {
        let link = self.thing();
        self.0
            .edit(move |s| s.world.item_on_belt(p, dir(from), item, link));
        self.flap_funnel(p.above(), true);
        ThingLink(link)
    }
    /// `createItemOnBeltLike`.
    pub fn create_item_on_belt_like(&mut self, p: Pos, from: Face, item: &'static str) {
        self.0
            .edit(move |s| s.world.item_on_belt_like(p, dir(from), item));
        self.flap_funnel(p.above(), true);
    }
    pub fn remove_items_from_belt(&mut self, p: Pos) {
        self.0.edit(move |s| s.world.clear_belt(p));
    }
    pub fn stall_belt_item(&mut self, link: ThingLink, stalled: bool) {
        self.0.edit(move |s| {
            if let Some(i) = s.world.linked(link.0) {
                i.locked = stalled;
            }
        });
    }
    pub fn change_belt_item_to(&mut self, link: ThingLink, item: &'static str) {
        self.0.edit(move |s| {
            if let Some(i) = s.world.linked(link.0) {
                // An empty stack: the belt drops it on its next tick.
                if item == "minecraft:air" {
                    i.count = 0;
                }
                i.item = item.to_owned();
            }
        });
    }
    pub fn flap_funnel(&mut self, p: Pos, outward: bool) {
        self.0.edit(move |s| s.world.flap(p, outward));
    }
    pub fn instruct_arm(&mut self, p: Pos, phase: Phase, held: Option<&'static str>, target: i32) {
        self.0
            .edit(move |s| s.world.instruct_arm(p, phase, held, target));
    }
    /// `getPressingBehaviour().start(mode)`.
    pub fn start_press(&mut self, p: Pos, mode: Mode) {
        self.0.edit(move |s| s.world.press(p, mode));
    }
    /// `getPressingBehaviour().makePressingParticleEffect(at, item)`.
    pub fn pressing_particles(&mut self, at: V3, item: &'static str) {
        self.0.edit(move |s| s.world.pressing_crumbs(at, item));
    }
    /// `getPressingBehaviour().makeCompactingParticleEffect(at, item)`.
    pub fn compacting_particles(&mut self, at: V3, item: &'static str) {
        self.0.edit(move |s| s.world.compacting_crumbs(at, item));
    }
    /// `startProcessingBasin` of a mixer.
    pub fn start_mixer(&mut self, p: Pos) {
        self.0.edit(move |s| s.world.mix(p));
    }
    /// The basin's `VisualizedItems` NBT.
    pub fn show_basin_output(&mut self, p: Pos, item: &'static str) {
        self.0.edit(move |s| s.world.show_output(p, item));
    }
    /// A millstone's `inputInv.setStackInSlot(0, item)`.
    pub fn set_grinding(&mut self, p: Pos, item: Option<&'static str>) {
        self.0.edit(move |s| s.world.grind(p, item));
    }
}

/// `SpecialInstructions`.
pub struct Special<'a>(SceneBuilder<'a>);

impl Special<'_> {
    pub fn create_birb(&mut self, at: V3, pose: BirdPose) -> BirdLink {
        let bird = self.0.scene.add_bird(at, pose);
        self.0.scene.push(Instruction::ShowBird { bird });
        BirdLink(bird)
    }
    pub fn change_birb_pose(&mut self, bird: BirdLink, pose: BirdPose) {
        self.0.edit(move |s| s.pose_bird(bird.0, pose));
    }
    pub fn move_parrot(&mut self, bird: BirdLink, by: V3, ticks: u32) {
        let bird = bird.0;
        self.0.scene.push(Instruction::MoveBird { bird, by, ticks });
    }
    /// `movePointOfInterest(BlockPos)`.
    pub fn move_point_of_interest(&mut self, p: Pos) {
        self.0.edit(move |s| s.watch(p.center()));
    }
}

/// `EffectInstructions`.
pub struct Effects<'a>(SceneBuilder<'a>);

impl Effects<'_> {
    fn dust(&mut self, pos: Pos, color: u32) {
        let (amount, ticks) = (10, 2);
        self.0.scene.push(Instruction::Dust {
            pos,
            color,
            amount,
            ticks,
        });
    }
    /// `emitParticles`.
    pub fn emit_particles(&mut self, at: V3, what: Emitter, amount: f32, ticks: u32) {
        self.0.scene.push(Instruction::Emit {
            at,
            what,
            amount,
            ticks,
        });
    }
    pub fn indicate_redstone(&mut self, pos: Pos) {
        self.dust(pos, 0xFF0000);
    }
    pub fn indicate_success(&mut self, pos: Pos) {
        self.dust(pos, 0x80FFAA);
    }
    pub fn rotation_speed_indicator(&mut self, pos: Pos) {
        self.0.edit(move |s| s.indicate_rotation(pos, false));
    }
    pub fn rotation_direction_indicator(&mut self, pos: Pos) {
        self.0.edit(move |s| s.indicate_rotation(pos, true));
    }
}

/// `OverlayInstructions`.
pub struct Overlay<'a>(&'a mut Scene);

impl<'a> Overlay<'a> {
    fn text(self, ticks: u32, target: Option<V3>, outline: Option<Selection>) -> TextBuilder<'a> {
        let text = self.0.add_text(Text {
            words: Words::Scene(0, "(?) No text was provided".into()),
            y: 0,
            target,
            near: false,
            palette: Palette::White,
        });
        self.0.push(Instruction::Text {
            text,
            ticks,
            outline,
        });
        TextBuilder {
            scene: self.0,
            text,
        }
    }
    pub fn show_text(self, ticks: u32) -> TextBuilder<'a> {
        self.text(ticks, None, None)
    }
    pub fn show_outline_with_text(self, s: Selection, ticks: u32) -> TextBuilder<'a> {
        self.text(ticks, Some(s.center()), Some(s))
    }
    pub fn show_controls(self, target: V3, pointing: Pointing, ticks: u32) -> InputBuilder<'a> {
        let input = self.0.add_input(Input {
            target,
            pointing,
            icon: None,
            item: None,
            key: None,
        });
        self.0.push(Instruction::Input { input, ticks });
        InputBuilder {
            scene: self.0,
            input,
        }
    }
    pub fn chase_bounding_box_outline(
        self,
        palette: Palette,
        slot: impl Into<Slot>,
        bb: Aabb,
        ticks: u32,
    ) {
        let slot = slot.into();
        self.0.push(Instruction::Chase {
            slot,
            bb,
            palette,
            ticks,
        });
    }
    pub fn show_outline(self, palette: Palette, slot: impl Into<Slot>, s: Selection, ticks: u32) {
        let (slot, selection) = (slot.into(), s);
        self.0.push(Instruction::Outline {
            slot,
            selection,
            palette,
            ticks,
        });
    }
    pub fn show_line(self, palette: Palette, from: V3, to: V3, ticks: u32) {
        self.0.push(Instruction::Line {
            from,
            to,
            big: false,
            palette,
            ticks,
        });
    }
    pub fn show_big_line(self, palette: Palette, from: V3, to: V3, ticks: u32) {
        self.0.push(Instruction::Line {
            from,
            to,
            big: true,
            palette,
            ticks,
        });
    }
    /// `showFilterSlotInput(location, side, duration)`.
    pub fn show_filter_slot_input(self, at: V3, side: Face, ticks: u32) {
        let q = 11.0 / 128.0;
        // `VecHelper.axisAlingedPlaneOf`.
        let expand = match side.axis() {
            Axis::X => v3(0.0, q, q),
            Axis::Y => v3(q, 0.0, q),
            Axis::Z => v3(q, q, 0.0),
        };
        let at = at + side.vector() * (-3.0 / 128.0);
        self.0.push(Instruction::ValueBox { at, expand, ticks });
    }
    /// `showScrollInput`.
    pub fn show_scroll_input(self, at: V3, side: Face, ticks: u32) {
        let (s, q) = (1.0 / 16.0, 1.0 / 4.0);
        let pick = |a| if side.axis() == a { s } else { q };
        let expand = v3(pick(Axis::X), pick(Axis::Y), pick(Axis::Z));
        self.0.push(Instruction::ValueBox { at, expand, ticks });
    }
}

/// `TextElementBuilder`.
pub struct TextBuilder<'a> {
    scene: &'a mut Scene,
    text: usize,
}

impl TextBuilder<'_> {
    fn set(self, f: impl FnOnce(&mut Text)) -> Self {
        f(self.scene.text_mut(self.text));
        self
    }
    pub fn text(self, english: &str) -> Self {
        let words = Words::Scene(self.scene.text_index, english.to_owned());
        self.scene.text_index += 1;
        self.set(|t| t.words = words)
    }
    pub fn shared_text(self, key: &str) -> Self {
        self.set(|t| t.words = Words::Shared(key.to_owned()))
    }
    pub fn colored(self, palette: Palette) -> Self {
        self.set(|t| t.palette = palette)
    }
    pub fn point_at(self, at: V3) -> Self {
        self.set(|t| t.target = Some(at))
    }
    pub fn independent(self, y: i32) -> Self {
        self.set(|t| t.y = y)
    }
    pub fn place_near_target(self) -> Self {
        self.set(|t| t.near = true)
    }
    pub fn attach_key_frame(self) -> Self {
        self.scene.push(Instruction::Keyframe { delayed: true });
        self
    }
}

/// `InputElementBuilder`.
pub struct InputBuilder<'a> {
    scene: &'a mut Scene,
    input: usize,
}

impl InputBuilder<'_> {
    fn set(self, f: impl FnOnce(&mut Input)) -> Self {
        f(self.scene.input_mut(self.input));
        self
    }
    pub fn right_click(self) -> Self {
        self.set(|i| i.icon = Some(Icon::RightClick))
    }
    pub fn left_click(self) -> Self {
        self.set(|i| i.icon = Some(Icon::LeftClick))
    }
    pub fn showing_close(self) -> Self {
        self.set(|i| i.icon = Some(Icon::Close))
    }
    pub fn scroll(self) -> Self {
        self.set(|i| i.icon = Some(Icon::Scroll))
    }
    pub fn with_item(self, item: &str) -> Self {
        self.set(|i| i.item = Some(item.to_owned()))
    }
    pub fn while_sneaking(self) -> Self {
        self.set(|i| i.key = Some("sneak_and"))
    }
    pub fn while_ctrl(self) -> Self {
        self.set(|i| i.key = Some("ctrl_and"))
    }
}

/// A scene over `world` with the schedule `storyboard` writes, ready for its first tick.
pub fn compile(world: super::world::World, storyboard: Storyboard) -> Scene {
    let util = Util::new(world.size());
    let mut scene = Scene::new(world);
    storyboard(&mut SceneBuilder { scene: &mut scene }, util);
    scene.begin();
    scene
}

/// `PonderStoryBoard`.
pub type Storyboard = fn(&mut SceneBuilder<'_>, Util);
