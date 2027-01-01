//! `PonderScene`: a scene's schedule, its elements and its clock.

use super::anim::{Chaser, Lerped};
use super::geom::{Aabb, Face, Mat, Pos, Selection, V3, v3};
use super::live::Live;
use super::outline::{Outliner, Quad, Slot};
use super::world::{State, World, circle, particle_radii};
use crate::gauge::{SpeedLevel, mix_colors};
use crate::kinetics::Axis;
use crate::tank::Fluid;
use std::sync::Arc;

/// `PonderPalette`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    White,
    Black,
    Red,
    Green,
    Blue,
    Slow,
    Medium,
    Fast,
    Input,
    Output,
}

impl Palette {
    /// `getColor`, without its alpha.
    pub fn rgb(self) -> u32 {
        match self {
            Palette::White => 0xEEEEEE,
            Palette::Black => 0x221111,
            Palette::Red => 0xFF5D6C,
            Palette::Green => 0x8CBA51,
            Palette::Blue => 0x5F6CAF,
            Palette::Slow => 0x22FF22,
            Palette::Medium => 0x0084FF,
            Palette::Fast => 0xFF55FF,
            Palette::Input => 0x7FCDE0,
            Palette::Output => 0xDDC166,
        }
    }
}

/// `Pointing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointing {
    Up,
    Left,
    Down,
    Right,
}

/// A text window's words: the scene's `text_<n>` with Java's English beside it, or a shared one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Words {
    Scene(u32, String),
    Shared(String),
}

/// `TextWindowElement`.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub words: Words,
    /// `independent`: its height when it points at nothing.
    pub y: i32,
    pub target: Option<V3>,
    pub near: bool,
    pub palette: Palette,
}

/// The mouse icon of an input window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    LeftClick,
    Scroll,
    RightClick,
    /// `AllIcons.I_MTD_CLOSE`.
    Close,
}

/// `InputWindowElement`.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub target: V3,
    pub pointing: Pointing,
    pub icon: Option<Icon>,
    pub item: Option<String>,
    /// `sneak_and` or `ctrl_and`.
    pub key: Option<&'static str>,
}

/// `WorldSectionElementImpl` with its `AnimatedSceneElementBase`.
#[derive(Clone, Debug, PartialEq)]
struct Section {
    /// What it holds when it enters the scene; None for the base section.
    initial: Option<Selection>,
    selection: Option<Selection>,
    /// Whether it is in `elements`.
    present: bool,
    visible: bool,
    fade: Lerped,
    fade_vec: V3,
    offset: [V3; 2],
    rotation: [V3; 2],
    center: V3,
    stabilization: Option<V3>,
}

impl Section {
    fn new(initial: Option<Selection>) -> Section {
        Section {
            center: initial.as_ref().map_or(V3::ZERO, Selection::center),
            selection: initial.clone(),
            initial,
            present: false,
            visible: true,
            fade: Lerped::new(0.0),
            fade_vec: V3::ZERO,
            offset: [V3::ZERO; 2],
            rotation: [V3::ZERO; 2],
            stabilization: None,
        }
    }
    fn drawn(&self) -> bool {
        self.present && self.visible && self.selection.is_some()
    }
    /// `applyFade` and `transformMS`.
    fn transform(&self, pt: f32) -> Mat {
        let t = f64::from(pt);
        let at = |[was, now]: [V3; 2]| was.lerp(now, t);
        let faded = self.fade_vec * f64::from(self.fade.value(pt) - 1.0);
        let mut m = Mat::IDENTITY.translate(faded).translate(at(self.offset));
        if self.rotation != [V3::ZERO; 2] {
            let r = at(self.rotation);
            let turn = |m: Mat, about: V3, r: V3| {
                m.translate(about)
                    .rotate(Axis::X, r.x)
                    .rotate(Axis::Y, r.y)
                    .rotate(Axis::Z, r.z)
                    .translate(about * -1.0)
            };
            m = turn(m, self.center, r);
            if let Some(anchor) = self.stabilization {
                m = turn(m, anchor, r * -1.0);
            }
        }
        m
    }
}

/// A window over the scene, faded in and out.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    present: bool,
    visible: bool,
    fade: Lerped,
}

impl Window {
    const HIDDEN: Window = Window {
        present: false,
        visible: true,
        fade: Lerped::ZERO,
    };
}

/// `ElementLink<WorldSectionElement>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link(pub(super) usize);

pub(super) type Modify = Arc<dyn Fn(State) -> State + Send + Sync>;
pub(super) type Edit = Arc<dyn Fn(&mut Scene) + Send + Sync>;

/// How long a fade in or out of a window takes (`FadeInOutInstruction.fadeTime`).
const FADE_TIME: u32 = 5;

/// A `PonderInstruction`.
#[derive(Clone)]
pub(super) enum Instruction {
    Idle(u32),
    Simple(Edit),
    Keyframe {
        delayed: bool,
    },
    Finish,
    /// `DisplayWorldSectionInstruction`, merged onto a section at its end.
    Show {
        section: usize,
        from: Face,
        ticks: u32,
        onto: Option<usize>,
    },
    /// `FadeOutOfSceneInstruction`.
    Hide {
        section: usize,
        to: Face,
    },
    Move {
        section: usize,
        by: V3,
        ticks: u32,
    },
    Rotate {
        section: usize,
        by: V3,
        ticks: u32,
    },
    /// `AnimateBlockEntityInstruction.bearing`.
    Bearing {
        pos: Pos,
        by: f32,
        ticks: u32,
    },
    Text {
        text: usize,
        ticks: u32,
        outline: Option<Selection>,
    },
    Input {
        input: usize,
        ticks: u32,
    },
    Chase {
        slot: Slot,
        bb: Aabb,
        palette: Palette,
        ticks: u32,
    },
    ValueBox {
        at: V3,
        expand: V3,
        ticks: u32,
    },
    Line {
        from: V3,
        to: V3,
        big: bool,
        palette: Palette,
        ticks: u32,
    },
    Outline {
        slot: Slot,
        selection: Selection,
        palette: Palette,
        ticks: u32,
    },
    /// `indicateRedstone` and `indicateSuccess`: dust within a block.
    Dust {
        pos: Pos,
        color: u32,
        amount: u32,
        ticks: u32,
    },
    HideAll {
        ticks: u32,
    },
    /// `EmitParticlesInstruction`.
    Emit {
        at: V3,
        what: Emitter,
        /// `runsPerTick`.
        amount: f32,
        ticks: u32,
    },
    /// `CreateParrotInstruction(10, DOWN, ..)`.
    ShowBird {
        bird: usize,
    },
    /// `AnimateParrotInstruction.move`.
    MoveBird {
        bird: usize,
        by: V3,
        ticks: u32,
    },
}

/// `ParticleEmitter`.
#[derive(Clone, Debug, PartialEq)]
pub enum Emitter {
    /// `simpleParticleEmitter` of a fluid's particle: where it is asked for.
    Drops(Fluid, V3),
    /// `particleEmitterWithinBlockSpace` of an item's crumbs.
    CrumbsWithin(String, V3),
}

/// `ParrotPose`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BirdPose {
    /// `FacePointOfInterestPose`.
    #[default]
    PointOfInterest,
    /// `FaceCursorPose`.
    Cursor,
    /// `DancePose`.
    Dance,
}

/// `ParrotElementImpl`.
#[derive(Clone, Debug, PartialEq)]
struct Bird {
    home: V3,
    initial: BirdPose,
    pose: BirdPose,
    present: bool,
    fade: Lerped,
    offset: [V3; 2],
    /// `yRot` and `xRot`, the tick before and now.
    turn: [[f32; 2]; 2],
    variant: i32,
    age: u32,
}

/// A parrot to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BirdDraw {
    pub at: V3,
    /// Yaw and pitch, in degrees.
    pub yaw: f32,
    pub pitch: f32,
    pub variant: i32,
    pub age: u32,
    pub dances: bool,
    pub brightness: f32,
}

/// A blaze or another creature that only stands in the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Creature {
    pub kind: &'static str,
    pub at: V3,
    pub yaw: f32,
}

impl Instruction {
    fn total(&self) -> u32 {
        match self {
            Instruction::Idle(t)
            | Instruction::Show { ticks: t, .. }
            | Instruction::Move { ticks: t, .. }
            | Instruction::Rotate { ticks: t, .. }
            | Instruction::Bearing { ticks: t, .. }
            | Instruction::Chase { ticks: t, .. }
            | Instruction::ValueBox { ticks: t, .. }
            | Instruction::Line { ticks: t, .. }
            | Instruction::Outline { ticks: t, .. }
            | Instruction::Dust { ticks: t, .. }
            | Instruction::HideAll { ticks: t }
            | Instruction::Emit { ticks: t, .. }
            | Instruction::MoveBird { ticks: t, .. } => *t,
            Instruction::ShowBird { .. } => 10,
            Instruction::Hide { .. } => 15,
            Instruction::Text { ticks: t, .. } | Instruction::Input { ticks: t, .. } => {
                t + 2 * FADE_TIME
            }
            Instruction::Simple(_) | Instruction::Keyframe { .. } | Instruction::Finish => 0,
        }
    }
}

/// An instruction under way.
#[derive(Clone)]
struct Active {
    what: Arc<Instruction>,
    remaining: u32,
    /// `AnimateElementInstruction.target`, set on its first tick.
    target: V3,
}

/// A particle for the game to spawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Spawn {
    /// `DustParticleOptions(color, 1)`, standing still.
    Dust { at: V3, color: u32 },
    /// `addBlockDestroyEffects`.
    Break { pos: Pos, state: State },
    /// `ItemParticleOption(ITEM, item)`.
    Crumb { at: V3, motion: V3, item: String },
    /// `FluidFX.getFluidParticle`.
    Drop { at: V3, motion: V3, fluid: Fluid },
    /// `FluidFX.getDrippingParticle`.
    Drip { at: V3, motion: V3, fluid: Fluid },
}

/// `RotationIndicatorParticle`.
#[derive(Clone, Debug, PartialEq)]
struct Spark {
    origin: V3,
    color: u32,
    shown: [f32; 3],
    alpha: f32,
    speed: f32,
    axis: Axis,
    radius: f32,
    target: f32,
    age: u32,
    lifetime: u32,
    size: f32,
    at: [V3; 2],
}

/// A spark to draw: a square facing the viewer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SparkDraw {
    pub at: V3,
    /// Half its side, in blocks.
    pub size: f32,
    /// Which of the eight `glitter` sprites.
    pub sprite: usize,
    pub argb: u32,
}

/// A section to draw: its positions, where it stands and how bright it is.
#[derive(Clone, Debug, PartialEq)]
pub struct SectionDraw {
    pub selection: Selection,
    pub transform: Mat,
    pub brightness: f32,
}

/// `PonderScene`.
pub struct Scene {
    /// The scene's id, `create.ponder.<id>` in the language file.
    pub id: String,
    /// Java's English title.
    pub title: String,
    /// What its texts' keys begin with.
    pub namespace: &'static str,
    /// The rules of another mod that go on in it.
    pub live: Option<Box<dyn Live>>,
    pub world: World,
    pub(super) schedule: Arc<Vec<Arc<Instruction>>>,
    active: Vec<Active>,
    sections: Vec<Section>,
    texts: Vec<(Text, Window)>,
    inputs: Vec<(Input, Window)>,
    outliner: Outliner,
    spawns: Vec<Spawn>,
    sparks: Vec<Spark>,
    birds: Vec<Bird>,
    /// `createEntity`'s, by the scene.
    pub creatures: Vec<Creature>,
    /// `pointOfInterest` and what it chases.
    interest: (V3, Option<V3>),
    /// Where the mouse points in the scene, for `FaceCursorPose`.
    pub cursor: V3,
    /// The links given out to item entities and belt items.
    pub(super) things: usize,
    pub camera: [Lerped; 2],
    pub plate: [i32; 2],
    pub plate_size: i32,
    pub scale: f32,
    pub offset_y: f32,
    pub hide_shadow: bool,
    pub next_up: bool,
    pub(super) text_index: u32,
    pub(super) slots: u32,
    keyframes: Vec<u32>,
    total: u32,
    time: u32,
    ticks: u64,
    counting: bool,
    finished: bool,
    random: u64,
}

/// The base section's index.
pub(super) const BASE: usize = 0;

impl Scene {
    /// A scene over `world` whose schedule is still empty.
    pub fn new(world: World) -> Scene {
        let mut base = Section::new(None);
        base.fade = Lerped::new(1.0);
        Scene {
            id: "missing_title".into(),
            title: String::new(),
            namespace: "create",
            live: None,
            plate_size: world.size()[0],
            world,
            schedule: Arc::default(),
            active: Vec::new(),
            sections: vec![base],
            texts: Vec::new(),
            inputs: Vec::new(),
            outliner: Outliner::default(),
            spawns: Vec::new(),
            sparks: Vec::new(),
            birds: Vec::new(),
            creatures: Vec::new(),
            interest: (V3::ZERO, None),
            cursor: V3::ZERO,
            things: 0,
            camera: START_CAMERA,
            plate: [0; 2],
            scale: 1.0,
            offset_y: 0.0,
            hide_shadow: false,
            next_up: true,
            text_index: 1,
            slots: 0,
            keyframes: Vec::new(),
            total: 0,
            time: 0,
            ticks: 0,
            counting: true,
            finished: false,
            random: 0,
        }
    }

    pub(super) fn push(&mut self, i: Instruction) {
        Arc::make_mut(&mut self.schedule).push(Arc::new(i));
    }
    pub(super) fn add_section(&mut self, s: Option<Selection>) -> usize {
        self.sections.push(Section::new(s));
        self.sections.len() - 1
    }
    pub(super) fn add_text(&mut self, t: Text) -> usize {
        self.texts.push((t, Window::HIDDEN));
        self.texts.len() - 1
    }
    pub(super) fn text_mut(&mut self, i: usize) -> &mut Text {
        &mut self.texts[i].0
    }
    pub(super) fn add_input(&mut self, t: Input) -> usize {
        self.inputs.push((t, Window::HIDDEN));
        self.inputs.len() - 1
    }
    pub(super) fn input_mut(&mut self, i: usize) -> &mut Input {
        &mut self.inputs[i].0
    }

    /// `begin`: everything as before the first tick, with the length counted again.
    pub fn begin(&mut self) {
        self.world.restore();
        for (i, s) in self.sections.iter_mut().enumerate() {
            *s = Section::new(s.initial.take());
            if i == BASE {
                s.present = true;
                s.fade = Lerped::new(1.0);
            }
        }
        self.texts.iter_mut().for_each(|t| t.1 = Window::HIDDEN);
        self.inputs.iter_mut().for_each(|t| t.1 = Window::HIDDEN);
        self.outliner = Outliner::default();
        self.spawns.clear();
        self.sparks.clear();
        self.creatures.clear();
        self.interest = (V3::ZERO, None);
        for b in &mut self.birds {
            *b = Bird::new(b.home, b.initial);
        }
        self.camera = START_CAMERA;
        self.keyframes.clear();
        (self.total, self.time, self.ticks) = (0, 0, 0);
        (self.counting, self.finished) = (true, false);
        self.random = 0x9E37_79B9_7F4A_7C15;
        self.active.clear();
        for what in self.schedule.clone().iter() {
            match &**what {
                Instruction::Idle(t) if self.counting => self.total += t,
                Instruction::Keyframe { delayed } if self.counting => {
                    self.keyframes
                        .push(self.total + if *delayed { 6 } else { 0 });
                }
                Instruction::Finish => self.counting = false,
                _ => {}
            }
            self.active.push(Active::new(what.clone()));
        }
        if let Some(live) = &mut self.live {
            live.begin(&mut self.world);
        }
    }

    /// `fadeOut`: the rest of the schedule is dropped and everything shown fades.
    pub fn fade_out(&mut self) {
        self.time = 0;
        self.active = vec![Active::new(Arc::new(Instruction::HideAll { ticks: 10 }))];
    }

    fn random(&mut self) -> f32 {
        next(&mut self.random)
    }

    /// `tick`.
    pub fn tick(&mut self) {
        self.ticks += 1;
        self.outliner.tick();
        self.world.advance_clock();
        self.tick_sparks();
        self.camera.iter_mut().for_each(Lerped::tick);
        for s in &mut self.sections {
            s.offset[0] = s.offset[1];
            s.rotation[0] = s.rotation[1];
            if let (true, Some(selection)) = (s.drawn(), &s.selection) {
                let random = &mut self.random;
                self.world.tick_entities(selection, &mut || next(random));
            }
        }
        self.world.tick_things();
        self.tick_birds();
        if self.time < self.total {
            self.time += 1;
        }
        let mut active = std::mem::take(&mut self.active);
        let mut at = 0;
        while at < active.len() {
            let blocking = matches!(*active[at].what, Instruction::Idle(_));
            if self.run(&mut active[at]) {
                active.remove(at);
            } else {
                at += 1;
            }
            if blocking {
                break;
            }
        }
        if let Some(live) = &mut self.live {
            live.tick(&mut self.world);
        }
        self.spawns.append(&mut self.world.spawns);
        self.finished |= active.is_empty();
        self.active = active;
    }

    /// Runs one tick of `a`; true once it is complete.
    fn run(&mut self, a: &mut Active) -> bool {
        let what = a.what.clone();
        let total = what.total();
        let first = a.remaining == total;
        a.remaining = a.remaining.saturating_sub(1);
        let remaining = a.remaining;
        let last = remaining == 0;
        match &*what {
            Instruction::Idle(_) | Instruction::Keyframe { .. } => {}
            Instruction::Simple(edit) => edit(self),
            Instruction::Finish => self.finished = true,
            Instruction::Show {
                section,
                from,
                onto,
                ..
            } => {
                if first {
                    let offset = onto.map(|o| self.sections[o].offset[1]);
                    let s = &mut self.sections[*section];
                    (s.present, s.visible) = (true, true);
                    s.fade.set(0.0);
                    s.fade_vec = from.vector() * 0.5;
                    if let Some(offset) = offset {
                        s.offset = [offset; 2];
                    }
                    s.selection = s.initial.clone();
                }
                let s = &mut self.sections[*section];
                let left = if total == 0 {
                    1.0
                } else {
                    remaining as f32 / total as f32
                };
                s.fade.set(1.0 - left * left);
                if last {
                    if total == 0 {
                        s.fade.set(1.0);
                    }
                    s.fade.set(1.0);
                    if let Some(onto) = onto {
                        s.visible = false;
                        let merged = s.selection.clone();
                        let o = &mut self.sections[*onto];
                        o.selection = match (o.selection.take(), merged) {
                            (Some(a), Some(b)) => Some(a.add(b)),
                            (a, b) => a.or(b),
                        };
                    }
                }
            }
            Instruction::Hide { section, to } => {
                let s = &mut self.sections[*section];
                if first {
                    s.visible = true;
                    s.fade.set(1.0);
                    s.fade_vec = to.opposite().vector() * 0.5;
                }
                let gone = 1.0 - remaining as f32 / total as f32;
                s.fade.set(1.0 - gone * gone);
                if last {
                    s.visible = false;
                    s.fade.set(0.0);
                }
            }
            Instruction::Move { section, by, ticks } => {
                let s = &mut self.sections[*section];
                animate(&mut s.offset, a, *by, *ticks, first);
            }
            Instruction::Rotate { section, by, ticks } => {
                let s = &mut self.sections[*section];
                animate(&mut s.rotation, a, *by, *ticks, first);
            }
            Instruction::Bearing { pos, by, ticks } => {
                if let Some(e) = self.world.entity_mut(*pos) {
                    if first {
                        a.target.x = f64::from(e.angle[1] + by);
                    }
                    let now = e.angle[1];
                    e.angle = if last {
                        [a.target.x as f32; 2]
                    } else {
                        [now, now + by / *ticks as f32]
                    };
                }
            }
            Instruction::Text { text, outline, .. } => {
                let (t, w) = &mut self.texts[*text];
                window(w, first, total, remaining);
                if let (Some(s), false) = (outline, last) {
                    // `OutlinerElement` shows itself the tick after its fade is set.
                    if !first {
                        self.outliner.show_selection(
                            Slot::Text(*text),
                            s,
                            1.0 / 16.0,
                            t.palette.rgb(),
                        );
                    }
                }
            }
            Instruction::Input { input, .. } => {
                window(&mut self.inputs[*input].1, first, total, remaining);
            }
            Instruction::Chase {
                slot, bb, palette, ..
            } => {
                self.outliner
                    .chase_box(slot.clone(), *bb, 1.0 / 16.0, palette.rgb());
            }
            Instruction::ValueBox { at, expand, .. } => {
                let point = Aabb::new(*at, *at);
                let bb = if remaining + 1 >= total {
                    point
                } else {
                    point.inflate(expand.x, expand.y, expand.z)
                };
                self.outliner
                    .chase_box((*at).into(), bb, 1.0 / 15.0, Palette::White.rgb());
            }
            Instruction::Line {
                from,
                to,
                big,
                palette,
                ..
            } => {
                let width = if *big { 1.0 / 8.0 } else { 1.0 / 16.0 };
                self.outliner
                    .show_line((*from).into(), *from, *to, width, palette.rgb());
            }
            Instruction::Outline {
                slot,
                selection,
                palette,
                ..
            } => {
                self.outliner
                    .show_selection(slot.clone(), selection, 1.0 / 16.0, palette.rgb());
            }
            Instruction::Dust {
                pos, color, amount, ..
            } => {
                for _ in 0..*amount {
                    let [x, y, z] = [(); 3].map(|()| f64::from(self.random()));
                    self.spawns.push(Spawn::Dust {
                        at: pos.corner().add(x, y, z),
                        color: *color,
                    });
                }
            }
            Instruction::Emit {
                at, what, amount, ..
            } => {
                let more = self.random() < amount.fract();
                for _ in 0..*amount as u32 + u32::from(more) {
                    self.emit(*at, what);
                }
            }
            Instruction::ShowBird { bird } => {
                if first {
                    let variant = (self.random() * 4.0) as i32;
                    let b = &mut self.birds[*bird];
                    (b.present, b.variant) = (true, variant);
                    b.fade.set(0.0);
                }
                let left = remaining as f32 / total as f32;
                self.birds[*bird].fade.set(1.0 - left * left);
            }
            Instruction::MoveBird { bird, by, ticks } => {
                animate(&mut self.birds[*bird].offset, a, *by, *ticks, first);
            }
            Instruction::HideAll { .. } => {
                let fade = remaining as f32 / total as f32;
                let sections = self.sections.iter_mut().filter(|s| s.present).map(|s| {
                    if first {
                        s.fade_vec = V3::ZERO;
                    }
                    &mut s.fade
                });
                let texts = self.texts.iter_mut().map(|t| &mut t.1);
                let inputs = self.inputs.iter_mut().map(|t| &mut t.1);
                let windows = texts
                    .chain(inputs)
                    .filter(|w| w.present)
                    .map(|w| &mut w.fade);
                for f in sections.chain(windows) {
                    if first {
                        f.set(1.0);
                    }
                    f.set(fade * fade);
                    if last {
                        f.set(0.0);
                    }
                }
            }
        }
        last
    }

    /// `seekToTime`: ticks forward to `time`. Seeking back begins anew first (`PonderUI`).
    pub fn seek_to(&mut self, time: u32) {
        if time < self.time {
            self.begin();
        }
        while self.time < time && !self.finished {
            self.tick();
        }
        self.spawns.clear();
    }

    /// `ParticleEmitter.create` at `at`.
    fn emit(&mut self, at: V3, what: &Emitter) {
        let within = |scene: &mut Scene| {
            let [x, y, z] = [(); 3].map(|()| f64::from(scene.random()));
            v3(at.x.floor() + x, at.y.floor() + y, at.z.floor() + z)
        };
        let spawn = match what {
            Emitter::Drops(fluid, motion) => Spawn::Drop {
                at,
                motion: *motion,
                fluid: *fluid,
            },
            Emitter::CrumbsWithin(item, motion) => Spawn::Crumb {
                at: within(self),
                motion: *motion,
                item: item.clone(),
            },
        };
        self.spawns.push(spawn);
    }

    pub(super) fn add_bird(&mut self, at: V3, pose: BirdPose) -> usize {
        self.birds.push(Bird::new(at, pose));
        self.birds.len() - 1
    }
    pub(super) fn pose_bird(&mut self, bird: usize, pose: BirdPose) {
        self.birds[bird].pose = pose;
    }
    pub(super) fn watch(&mut self, at: V3) {
        // `setPointOfInterest`: the first is looked at right away.
        if self.interest.1.is_none() {
            self.interest.0 = at;
        }
        self.interest.1 = Some(at);
    }
    fn tick_birds(&mut self) {
        if let Some(to) = self.interest.1 {
            self.interest.0 = self.interest.0.lerp(to, 0.25);
        }
        let (interest, cursor) = (self.interest.0, self.cursor);
        for b in self.birds.iter_mut().filter(|b| b.present) {
            b.tick(interest, cursor);
        }
    }
    /// The parrots shown.
    pub fn birds(&self, pt: f32) -> impl Iterator<Item = BirdDraw> + '_ {
        self.birds.iter().filter(|b| b.present).map(move |b| {
            let fade = b.fade.value(pt);
            let at = b.home + b.offset[0].lerp(b.offset[1], f64::from(pt));
            let [was, now] = b.turn;
            BirdDraw {
                // `FadeIntoSceneInstruction(.., DOWN, ..)`.
                at: at.add(0.0, f64::from(fade - 1.0) * -0.5, 0.0),
                yaw: crate::arm::angle_lerp(pt, was[0], now[0]),
                pitch: was[1] + (now[1] - was[1]) * pt,
                variant: b.variant,
                age: b.age,
                dances: b.pose == BirdPose::Dance,
                brightness: brightness(fade),
            }
        })
    }

    // Edits the builder schedules.

    pub(super) fn erase(&mut self, selection: &Selection) {
        let base = &mut self.sections[BASE];
        base.selection = base.selection.as_ref().map(|s| s.subtract(selection));
    }
    /// A section taken out of the base one, shown as it stood.
    pub(super) fn enter(&mut self, section: usize) {
        let s = &mut self.sections[section];
        (s.present, s.visible) = (true, true);
        s.fade = Lerped::new(1.0);
    }
    pub(super) fn set_center(&mut self, section: usize, at: V3) {
        self.sections[section].center = at;
    }
    pub(super) fn stabilize(&mut self, section: usize, at: V3) {
        self.sections[section].stabilization = Some(at);
    }
    pub(super) fn turn_camera(&mut self, x: f32, y: f32) {
        for (c, by) in self.camera.iter_mut().zip([x, y]) {
            c.chase(c.target() + by, 0.1, Chaser::Exp);
        }
    }
    /// `ReplaceBlocksInstruction`.
    pub(super) fn replace(
        &mut self,
        s: &Selection,
        to: &Modify,
        replace_air: bool,
        particles: bool,
    ) {
        for p in s.positions() {
            let was = self.world.state(p).cloned().unwrap_or_else(State::air);
            if !self.world.in_bounds(p) || (!replace_air && was.is_air()) {
                continue;
            }
            if particles && !was.is_air() {
                self.spawns.push(Spawn::Break {
                    pos: p,
                    state: was.clone(),
                });
            }
            self.world.put(p, to(was));
        }
    }
    /// `modifyKineticSpeed`: the speed of each kinetic block, and the dial of each speedometer.
    pub(super) fn change_speed(&mut self, s: &Selection, f: &dyn Fn(f32) -> f32) {
        for p in s.positions() {
            let Some(e) = self.world.entity_mut(p).filter(|e| e.kinetic) else {
                continue;
            };
            let speed = f(e.speed());
            if e.ty == "speedometer" {
                e.put_float("Value", crate::gauge::speed_dial(speed));
            }
            e.put_float("Speed", speed);
        }
    }
    /// `rotationIndicator`.
    pub(super) fn indicate_rotation(&mut self, pos: Pos, direction: bool) {
        let Some(speed) = self
            .world
            .entity(pos)
            .filter(|e| e.kinetic)
            .map(|e| e.speed())
        else {
            return;
        };
        let Some(state) = self.world.state(pos) else {
            return;
        };
        let Some(axis) = state.rotation_axis() else {
            return;
        };
        let (radius, target) = particle_radii(&state.name);
        let level = SpeedLevel::of(speed);
        let color = match direction {
            true if speed > 0.0 => 0xEB5E0B,
            true => 0x1687A7,
            false => level.color(),
        };
        let sign = if speed == 0.0 { 0.0 } else { speed.signum() };
        let mixed = mix_colors(color, 0xFF_FFFF, 0.5);
        for _ in 0..20 {
            // `Particle`'s quad size, then `lifeSpan + random.nextInt(32)`.
            let size = 0.1 * (self.random() * 0.5 + 0.5) * 2.0 * 0.75;
            let lifetime = 20 + (self.random() * 32.0) as u32;
            let mut spark = Spark {
                origin: pos.center(),
                color,
                shown: [16, 8, 0].map(|sh| (mixed >> sh & 0xFF) as f32 / 255.0),
                alpha: 1.0,
                speed: level.particle_speed() as f32 * sign,
                axis,
                radius,
                target,
                age: 0,
                lifetime,
                size,
                at: [V3::ZERO; 2],
            };
            spark.at = [spark.place(self.ticks); 2];
            self.sparks.push(spark);
        }
    }
    fn tick_sparks(&mut self) {
        let ticks = self.ticks;
        self.sparks.retain_mut(|s| {
            s.at[0] = s.at[1];
            s.age += 1;
            if s.age >= s.lifetime {
                return false;
            }
            s.at[1] = s.place(ticks);
            // `SimpleAnimatedParticle.tick`.
            let half = s.lifetime / 2;
            if s.age > half {
                s.alpha = 1.0 - (s.age - half) as f32 / s.lifetime as f32;
                for (c, sh) in s.shown.iter_mut().zip([16, 8, 0]) {
                    *c += ((s.color >> sh & 0xFF) as f32 / 255.0 - *c) * 0.2;
                }
            }
            s.radius += (s.target - s.radius) * 0.1;
            true
        });
    }

    // What there is to draw.

    pub fn sections(&self, pt: f32) -> Vec<SectionDraw> {
        let drawn = self.sections.iter().filter(|s| s.drawn());
        drawn
            .filter_map(|s| {
                Some(SectionDraw {
                    selection: s.selection.clone()?,
                    transform: s.transform(pt),
                    brightness: brightness(s.fade.value(pt)),
                })
            })
            .collect()
    }
    /// The text windows shown, with their fade.
    pub fn texts(&self, pt: f32) -> impl Iterator<Item = (&Text, f32)> {
        shown(&self.texts, pt)
    }
    /// Every text of the scene, shown or not.
    pub fn all_texts(&self) -> impl Iterator<Item = &Text> {
        self.texts.iter().map(|(t, _)| t)
    }
    /// The input windows shown, with their fade.
    pub fn inputs(&self, pt: f32) -> impl Iterator<Item = (&Input, f32)> {
        shown(&self.inputs, pt)
    }
    pub fn outlines(&self, pt: f32) -> Vec<Quad> {
        self.outliner.quads(pt)
    }
    pub fn sparks(&self, pt: f32) -> impl Iterator<Item = SparkDraw> + '_ {
        self.sparks.iter().map(move |s| {
            let [r, g, b] = s.shown.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u32);
            SparkDraw {
                at: s.at[0].lerp(s.at[1], f64::from(pt)),
                size: s.size,
                sprite: (s.age * 7 / s.lifetime).min(7) as usize,
                argb: ((s.alpha.clamp(0.0, 1.0) * 255.0) as u32) << 24 | r << 16 | g << 8 | b,
            }
        })
    }
    /// The particles asked for since this was last called.
    pub fn take_spawns(&mut self) -> Vec<Spawn> {
        std::mem::take(&mut self.spawns)
    }

    /// `rayTraceScene`: the first block from `from` to `to`, by the boxes `shape` gives it. The
    /// base plate and what lies outside of the structure answer None.
    pub fn block_at(
        &self,
        from: V3,
        to: V3,
        pt: f32,
        shape: &dyn Fn(&State) -> Vec<Aabb>,
    ) -> Option<Pos> {
        let mut nearest: Option<(f64, Pos)> = None;
        for s in self.sections(pt) {
            let back = s.transform.inverse();
            let (a, b) = (back.point(from), back.point(to));
            for p in s.selection.positions() {
                let Some(state) = self.world.state(p).filter(|s| !s.is_air()) else {
                    continue;
                };
                let boxes = match &self.live {
                    Some(live) if live.draws(state) => live.boxes(&self.world, p),
                    _ => shape(state),
                };
                let hits = boxes.into_iter();
                let hits = hits.filter_map(|bb| {
                    bb.moved(p.corner().x, p.corner().y, p.corner().z)
                        .clip(a, b)
                });
                for t in hits {
                    if nearest.is_none_or(|(best, _)| t < best) {
                        nearest = Some((t, p));
                    }
                }
            }
        }
        let (_, p) = nearest?;
        let on_plate = |v: i32, from: i32| (from..from + self.plate_size).contains(&v);
        let plate = p.y == 0 && on_plate(p.x, self.plate[0]) && on_plate(p.z, self.plate[1]);
        (!plate && self.world.in_bounds(p)).then_some(p)
    }

    // The clock.

    pub fn finished(&self) -> bool {
        self.finished
    }
    pub fn set_finished(&mut self, finished: bool) {
        self.finished = finished;
    }
    pub fn time(&self) -> u32 {
        self.time
    }
    pub fn total_time(&self) -> u32 {
        self.total
    }
    pub fn keyframes(&self) -> &[u32] {
        &self.keyframes
    }
    /// `getSceneProgress`.
    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.time as f32 / self.total as f32
        }
    }

    /// `SceneTransform.apply` on a screen of `size`, slid aside by `slide`: scene space to the
    /// screen, x right, y down and z towards the viewer.
    pub fn transform(&self, size: [f32; 2], slide: f64, pt: f32) -> Mat {
        let [w, h] = size.map(|v| f64::from((v / 2.0).floor()));
        let [x, y] = [&self.camera[0], &self.camera[1]].map(|c| f64::from(c.value(pt)));
        let f = f64::from(30.0 * self.scale);
        Mat::IDENTITY
            .translate(v3(w, h, 200.0 + slide))
            .rotate(Axis::X, -35.0)
            .rotate(Axis::Y, 55.0)
            .translate(v3(slide, 0.0, 0.0))
            .rotate(Axis::Y, -55.0)
            .rotate(Axis::X, 35.0)
            .rotate(Axis::X, x)
            .rotate(Axis::Y, y)
            .scale(f, -f, f)
            .translate(self.pivot() * -1.0)
    }
    /// Whether the camera stands still: the texts then stand on whole pixels.
    pub fn settled(&self) -> bool {
        self.camera.iter().all(Lerped::settled)
    }
    /// The scene point its camera turns about.
    pub fn pivot(&self) -> V3 {
        let half = f64::from(self.plate_size) / 2.0;
        v3(
            half + f64::from(self.plate[0]),
            1.0 - f64::from(self.offset_y),
            half + f64::from(self.plate[1]),
        )
    }
    /// The camera as an engine scene takes it: yaw, pitch and pixels a block.
    pub fn view(&self, pt: f32) -> [f32; 3] {
        let [x, y] = [&self.camera[0], &self.camera[1]].map(|c| c.value(pt));
        [y - 180.0, -x, 30.0 * self.scale]
    }
}

/// `SceneTransform`'s start: `-35` and `55 + 90`.
const START_CAMERA: [Lerped; 2] = [Lerped::at(-35.0), Lerped::at(145.0)];

impl Active {
    fn new(what: Arc<Instruction>) -> Active {
        Active {
            remaining: what.total(),
            what,
            target: V3::ZERO,
        }
    }
}

impl Bird {
    fn new(home: V3, pose: BirdPose) -> Bird {
        Bird {
            home,
            initial: pose,
            pose,
            present: false,
            fade: Lerped::new(0.0),
            offset: [V3::ZERO; 2],
            turn: [[180.0, 0.0]; 2],
            variant: 0,
            age: 0,
        }
    }
    /// `ParrotElementImpl.tick` with its pose's.
    fn tick(&mut self, interest: V3, cursor: V3) {
        self.age += 1;
        self.offset[0] = self.offset[1];
        self.turn[0] = self.turn[1];
        let to = match self.pose {
            BirdPose::PointOfInterest => interest,
            BirdPose::Cursor => cursor,
            BirdPose::Dance => {
                self.turn[1][0] += 2.0;
                return;
            }
        };
        // `FaceVecPose`.
        let d = to - (self.home + self.offset[1]).add(0.0, 0.54, 0.0);
        let level = (d.x * d.x + d.z * d.z).sqrt();
        let pitch = (-d.y.atan2(level)).to_degrees() as f32;
        // Vanilla's yaw runs the other way than the turn Ponder makes.
        let yaw = d.z.atan2(d.x).to_degrees() as f32 - 90.0;
        let [y, p] = &mut self.turn[1];
        *p = crate::arm::angle_lerp(0.4, *p, pitch);
        *y = crate::arm::angle_lerp(0.4, *y, yaw);
    }
}

impl Spark {
    /// `RotationIndicatorParticle.move`.
    fn place(&self, time: u64) -> V3 {
        let age = self.age as f32;
        let mut angle = (time as f32 * self.speed) % 360.0
            - self.speed / 2.0 * age * (age / self.lifetime as f32);
        if self.speed < 0.0 && self.axis == Axis::Y {
            angle += 180.0;
        }
        self.origin + circle(self.axis, f64::from(self.radius), f64::from(angle))
    }
}

fn shown<T>(all: &[(T, Window)], pt: f32) -> impl Iterator<Item = (&T, f32)> {
    all.iter()
        .filter(|(_, w)| w.present && w.visible)
        .map(move |(t, w)| (t, w.fade.value(pt)))
}

/// `AnimateElementInstruction.tick`.
fn animate(v: &mut [V3; 2], a: &mut Active, by: V3, ticks: u32, first: bool) {
    if first {
        a.target = v[1] + by;
    }
    if a.remaining == 0 {
        // Set twice: `setAnimatedOffset` keeps the tick before, so only an instant move jumps.
        v[1] = a.target;
        if ticks == 0 {
            v[0] = a.target;
        }
    } else {
        v[1] = v[1] + by * (1.0 / f64::from(ticks));
    }
}

/// `FadeInOutInstruction.tick`.
fn window(w: &mut Window, first: bool, total: u32, remaining: u32) {
    if first {
        (w.present, w.visible) = (true, true);
        w.fade.set(0.0);
    }
    let edge = (total - remaining).min(remaining).min(FADE_TIME) as f32 / FADE_TIME as f32;
    w.fade.set(edge * edge);
    if remaining == 0 {
        w.fade.set(0.0);
        w.visible = false;
    }
}

/// `lightCoordsFromFade` through the game's light texture at noon and default gamma.
pub fn brightness(fade: f32) -> f32 {
    if fade == 1.0 {
        return 1.0;
    }
    let level = (5.0 + fade.clamp(0.0, 1.0) * 10.0).floor() / 15.0;
    let curve = level / (4.0 - 3.0 * level);
    // The sky's light and a torch's half as strong again, a little grey, half of the gamma.
    let lit = (curve * 2.5).min(1.0);
    let lit = lit + (0.75 - lit) * 0.04;
    (lit + 1.0 - (1.0 - lit).powi(4)) / 2.0
}

/// A xorshift step as a float below 1.
pub(super) fn next(state: &mut u64) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 40) as f32 / (1u64 << 24) as f32
}
