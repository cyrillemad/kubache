//! A Ponder scene as the game's screen scene: its sections with their block entities, and as
//! faces its water, outlines, sparks and the platform's shadow.

use super::stage::{self, Held, Pose, Stage};
use crate::glue::kinetics;
use crate::glue::logistics::{BELT_CASING, BELT_COLOR};
use crate::glue::processing::basin::{ITEMS_KEY, MIXER_KEY};
use crate::glue::processing::spoutput::{OUTPUT_ANIMATION_TIME, VISUALIZED_KEY};
use crate::glue::schematics::body::to_game;
use crate::platform::HostBlockStates as _;
use crate::platform::item::containers::ModBlockEntityFields;
use crate::platform::{
    BlockState, ClientHost, Compound, DrawContext, GuiEntity, Identifier, ParticleKey,
    ParticleOptions, SceneBlock, SceneBlockEntity, SceneClock, SceneEntity, SceneFace,
    SceneParticle, SceneSection, SceneView, Tag,
};
use create_engine::ponder::effects::{self, Shade};
use create_engine::ponder::fluid::{self, Sprite};
use create_engine::ponder::geom::{Aabb, Face, Mat, Pos, V3, v3};
use create_engine::ponder::machines::Machine;
use create_engine::ponder::machines::dir;
use create_engine::ponder::outline::{Quad, box_outline};
use create_engine::ponder::scene::{BirdDraw, Creature, Scene, SectionDraw, Spawn};
use create_engine::ponder::world::{Entity, State, World};
use create_engine::schematic::Nbt;
use create_engine::tank::Fluid;
use create_engine::{arm, belt, deployer, depot};
use std::sync::OnceLock;

/// `minecraft:dust` and `minecraft:block`.
pub(super) static PARTICLES: OnceLock<[ParticleKey; 2]> = OnceLock::new();

/// `BiomeColors` of the plains water in a Ponder level.
const WATER: u32 = 0x3F_76E4;
/// `WorldSectionElementImpl.renderLast`'s colour.
const SELECTED: u32 = 0xFFEF_EFEF;

/// How a scene is drawn this frame.
pub(super) struct Frame<'a> {
    /// Its live particles' name; another one starts with none.
    pub id: u32,
    /// The screen's clock (`PonderUI.ponderTicks`).
    pub tick: u64,
    pub pt: f32,
    pub slide: f64,
    /// How large it is drawn, about the screen's middle.
    pub zoom: f32,
    /// `finishingFlash`.
    pub flash: f32,
    /// The block being identified.
    pub selected: Option<Pos>,
    pub spawns: &'a [Spawn],
}

/// `BlockState` of a scene's state; None for one the game does not have.
pub(super) fn state(host: &dyn ClientHost, s: &State) -> Option<BlockState> {
    host.block_state_id(&s.to_string())
}

/// The boxes of `s` (`BlockState.getShape`).
pub(super) fn shape(host: &dyn ClientHost, s: &State) -> Vec<Aabb> {
    let boxes = state(host, s)
        .and_then(|s| s.outline(&host.block_states()))
        .unwrap_or_default();
    boxes
        .iter()
        .map(|b| Aabb::new(v3(b[0], b[1], b[2]), v3(b[3], b[4], b[5])))
        .collect()
}

/// What the renderers read of the block entity `e` at `pos`: what the structure saved, and for a
/// kinetic one what the server would send of its network.
fn data(world: &World, pos: Pos, e: &Entity, tick: i64, pt: f32) -> Compound {
    let mut out: Compound = e
        .nbt
        .iter()
        .map(|(k, v)| (k.as_str().into(), to_game(v)))
        .collect();
    machine_data(&e.machine, tick, &mut out);
    crate::glue::fluids::staged::data(world, pos, e, tick, pt, &mut out);
    if let Some(Nbt::String(dye)) = e.nbt.get("Dye") {
        let color = Tag::String(dye.to_lowercase().as_str().into());
        out.insert(BELT_COLOR.into(), color);
    }
    if let Some(Nbt::String(casing)) = e.nbt.get("Casing").filter(|_| e.ty == "belt") {
        // Create's own `Casing`, copied above, says `NONE` where the server says nothing.
        out.remove(&BELT_CASING.into());
        if casing != "NONE" {
            let casing = Tag::String(casing.to_lowercase().as_str().into());
            out.insert(BELT_CASING.into(), casing);
        }
    }
    if !e.kinetic {
        return out;
    }
    // A sequenced gearshift's output turns with its input: a level without a server has no
    // sequence running (`getModifier` is 1).
    let speed = Tag::Float(e.speed().to_bits());
    out.insert(
        kinetics::SPEEDS.into(),
        Tag::List([speed.clone(), speed].into()),
    );
    let source = e.source_facing(pos).map_or(-1, |f| f as i32);
    out.insert(kinetics::SOURCE_FACE.into(), Tag::Int(source));
    if e.ty == "rotation_speed_controller" {
        // `hasBracket`: a large cogwheel lies on it.
        let above = world.state(pos.above());
        let large = above.is_some_and(|s| s.name.ends_with("large_cogwheel"));
        out.insert(kinetics::BRACKET.into(), Tag::Byte(i8::from(large)));
    }
    out
}

/// What the server would tell of a machine by its block entity's data, at the scene's `tick`.
fn machine_data(m: &Machine, tick: i64, out: &mut Compound) {
    let string = |s: &str| Tag::String(s.into());
    match m {
        Machine::Mixer(m) if m.running => {
            let mut c = Compound::default();
            c.insert("T".into(), Tag::Int(m.ticks));
            c.insert("S".into(), Tag::Long(tick));
            out.insert(MIXER_KEY.into(), Tag::Compound(c));
        }
        Machine::Basin(b) => {
            let items = b.items.iter().map(|(id, n)| {
                let mut c = Compound::default();
                c.insert("id".into(), string(id));
                c.insert("count".into(), Tag::Int(i32::from(*n)));
                Tag::Compound(c)
            });
            out.insert(ITEMS_KEY.into(), Tag::List(items.collect()));
            let shown = b.shown.iter().map(|(id, left)| {
                let mut c = Compound::default();
                c.insert("id".into(), string(id));
                let past = OUTPUT_ANIMATION_TIME - i64::from(*left);
                c.insert("S".into(), Tag::Long(tick - past));
                Tag::Compound(c)
            });
            out.insert(VISUALIZED_KEY.into(), Tag::List(shown.collect()));
        }
        _ => {}
    }
}

/// What the renderer of the block at `pos` is lent of its machine.
fn held(world: &World, pos: Pos, e: &Entity) -> Option<Held> {
    Some(match &e.machine {
        Machine::None if e.ty == "deployer" => {
            let held = match e.nbt.get("HeldItem") {
                Some(Nbt::Compound(c)) => match c.get("id") {
                    Some(Nbt::String(id)) => Some((id.clone(), 1)),
                    _ => None,
                },
                _ => None,
            };
            let state = world.state(pos)?;
            Held::Deployer(deployer::Shown {
                pos: pos.array(),
                facing: Face::ALL
                    .into_iter()
                    .find(|f| state.get("facing") == Some(f.name()))
                    .map(dir)?,
                deployer: Some(deployer::Deployer {
                    held,
                    ..Default::default()
                }),
            })
        }
        Machine::None => return None,
        Machine::Belt(line) => {
            let (controller, segment, length) = world.belt_line(pos)?;
            if controller != pos || line.items.is_empty() {
                return None;
            }
            // An emptied stack is gone on the belt's next tick.
            let mut items = line.items.clone();
            for i in items.items.iter_mut().filter(|i| i.item == "minecraft:air") {
                i.count = 0;
            }
            let contents = belt::Contents {
                controller: pos.array(),
                segment,
                length: length as u16,
                ending: belt::Ending::Eject,
                items,
            };
            Held::Belt(contents, line.prev.clone())
        }
        Machine::Depot(d) => {
            let outputs = d.outputs.iter().zip(1u8..);
            let (at, item, n) = d.held.clone()?;
            let stacks = std::iter::once((0, item, n))
                .chain(outputs.map(|((i, n), slot)| (slot, i.clone(), *n)))
                .collect();
            let contents = depot::Contents {
                pos: pos.array(),
                held: at,
                stacks,
            };
            Held::Depot(contents, d.prev.unwrap_or(at))
        }
        Machine::Arm(a) => Held::Arm(
            arm::Shown {
                pos: pos.array(),
                gone: false,
                ceiling: world.state(pos)?.get("ceiling") == Some("true"),
                goggles: false,
                phase: a.phase,
                progress: a.progress[1],
                from: a.from,
                to: a.to,
                from_base: a.from_base,
                held: a.held.clone(),
                points: Vec::new(),
            },
            a.progress,
        ),
        m => Held::Machine(m.clone()),
    })
}

/// The type the game draws the block entity of `s` by: the mod keeps its own under one.
fn entity_type(s: &State, e: &Entity) -> String {
    if s.name.starts_with("create:") {
        kinetics::TYPE.to_owned()
    } else {
        format!("minecraft:{}", e.ty)
    }
}

fn block(host: &dyn ClientHost, world: &World, pos: Pos, tick: i64, pt: f32) -> Option<SceneBlock> {
    let s = world.state(pos).filter(|s| !s.is_air())?;
    // A fluid has no model: its faces are drawn beside the blocks.
    if fluid::is_liquid(s) {
        return None;
    }
    let found = state(host, s)?;
    let entity = world.entity(pos).and_then(|e| {
        let id = Identifier::parse(&entity_type(s, e)).ok()?;
        let fields = ModBlockEntityFields {
            nbt: data(world, pos, e, tick, pt),
            ..Default::default()
        };
        Some(SceneBlockEntity::new(id, found, fields))
    });
    Some(SceneBlock::new(pos.array(), found, entity))
}

fn dimmed(rgb: u32, by: f32) -> u32 {
    let ch = |s: u32| (((rgb >> s & 255) as f32 * by) as u32).min(255) << s;
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

fn flat(q: &Quad) -> SceneFace {
    SceneFace::flat(q.corners.map(V3::array), [q.color; 4])
}

fn shade(s: &Shade) -> SceneFace {
    SceneFace::flat(s.corners.map(V3::array), s.colors)
}

fn water(host: &dyn ClientHost, world: &World, s: &SectionDraw, out: &mut Vec<SceneFace>) {
    let solid = |b: &State| {
        state(host, b)
            .and_then(|b| host.block_states().is_solid_render(b))
            .unwrap_or(false)
    };
    out.extend(fluid::faces(world, &s.selection, &solid).iter().map(|f| {
        let name = match (f.fluid, f.sprite) {
            (Fluid::Lava, Sprite::Still) => "block/lava_still",
            (Fluid::Lava, Sprite::Flow) => "block/lava_flow",
            (Fluid::Honey, Sprite::Still) => "create:fluid/honey_still",
            (Fluid::Honey, Sprite::Flow) => "create:fluid/honey_flow",
            (Fluid::Chocolate, Sprite::Still) => "create:fluid/chocolate_still",
            (Fluid::Chocolate, Sprite::Flow) => "create:fluid/chocolate_flow",
            (_, Sprite::Still) => "block/water_still",
            (_, Sprite::Flow) => "block/water_flow",
        };
        let tint = if f.fluid == Fluid::Water {
            WATER
        } else {
            0xFF_FFFF
        };
        SceneFace::textured(
            f.corners.map(|c| s.transform.point(c).array()),
            [dimmed(tint, f.shade * s.brightness); 4],
            name.to_owned(),
            f.uv,
        )
    }));
}

/// Whether the scene's living part draws the block at `p`.
fn is_living(scene: &Scene, p: Pos) -> bool {
    let draws = |s| scene.live.as_ref().is_some_and(|live| live.draws(s));
    scene.world.state(p).is_some_and(draws)
}

/// What the scene's living part draws of a section.
fn living(scene: &Scene, s: &SectionDraw, out: &mut Vec<SceneFace>) {
    let Some(live) = &scene.live else {
        return;
    };
    let positions = s.selection.positions().into_iter();
    for p in positions.filter(|&p| is_living(scene, p)) {
        out.extend(live.faces(&scene.world, p).into_iter().map(|f| {
            let corners = f.corners.map(|c| s.transform.point(c).array());
            let colors = [dimmed(f.rgb, s.brightness); 4];
            match f.sprite {
                Some(sprite) => SceneFace::textured(corners, colors, sprite, f.uv),
                None => SceneFace::flat(corners, colors),
            }
        }));
    }
}

/// The scene directions that lie to the right of, up from and towards whoever looks along
/// `view` (`SceneTransform.apply`).
fn towards(view: &Mat) -> [V3; 3] {
    let back = view.inverse();
    let zero = back.point(V3::ZERO);
    [v3(1.0, 0.0, 0.0), v3(0.0, -1.0, 0.0), v3(0.0, 0.0, 1.0)].map(|d| {
        let d = back.point(d) - zero;
        d * (1.0 / (d.x * d.x + d.y * d.y + d.z * d.z).sqrt())
    })
}

/// The sprite of the particles a broken `name` throws.
fn break_sprite(name: &str) -> String {
    match name {
        "create:shaft" => "create:block/axis".to_owned(),
        _ => match name.split_once(':') {
            Some(("minecraft", path)) => format!("block/{path}"),
            Some((ns, path)) => format!("{ns}:block/{path}"),
            None => format!("block/{name}"),
        },
    }
}

fn particles(host: &dyn ClientHost, spawns: &[Spawn]) -> Vec<SceneParticle> {
    let Some([dust, block]) = PARTICLES.get() else {
        return Vec::new();
    };
    // A scene is only kept from frame to frame while it is given something living, and these
    // particles are to outlive their tick: one far out of sight each tick keeps it.
    let mut out = vec![SceneParticle::new(
        ParticleOptions::dust(*dust, [0.0; 3], 0.01),
        [0.0, -100_000.0, 0.0],
        [0.0; 3],
    )];
    for s in spawns {
        let mut flying = |options: Option<ParticleOptions>, at: &V3, v: &V3| {
            out.extend(options.map(|o| SceneParticle::new(o, exact(*at), exact(*v))));
        };
        match s {
            Spawn::Crumb { at, motion, item } => {
                flying(crate::glue::processing::crumb(host, item), at, motion);
            }
            Spawn::Drop { at, motion, fluid } => {
                flying(crate::glue::fluids::splash(*fluid), at, motion);
            }
            Spawn::Drip { at, motion, fluid } => {
                flying(crate::glue::fluids::drip(*fluid), at, motion);
            }
            Spawn::Dust { at, color } => {
                let rgb = [16, 8, 0].map(|s| (color >> s & 255) as f32 / 255.0);
                out.push(SceneParticle::new(
                    ParticleOptions::dust(*dust, rgb, 1.0),
                    [at.x, at.y, at.z],
                    [0.0; 3],
                ));
            }
            Spawn::Break { pos, state } => {
                let options = ParticleOptions::block(*block, break_sprite(&state.name), 0xFF_FFFF);
                let from = pos.corner();
                for (at, v) in shape(host, state)
                    .into_iter()
                    .flat_map(effects::break_points)
                {
                    let at = from + at;
                    out.push(SceneParticle::new(
                        options.clone(),
                        [at.x, at.y, at.z],
                        [v.x, v.y, v.z],
                    ));
                }
            }
        }
    }
    out.truncate(crate::platform::SCENE_MAX_PARTICLES);
    out
}

/// The block entity that draws a scene's item entities (`PonderLevel.renderEntities`): the game's
/// scenes take living entities only.
fn things_block(host: &dyn ClientHost) -> Option<SceneBlock> {
    let air = host.block_state_id("minecraft:air")?;
    let mut nbt = Compound::default();
    nbt.insert(super::things::KEY.into(), Tag::Byte(1));
    let fields = ModBlockEntityFields {
        nbt,
        ..Default::default()
    };
    let id = Identifier::parse(kinetics::TYPE).ok()?;
    let entity = SceneBlockEntity::new(id, air, fields);
    Some(SceneBlock::new([0; 3], air, Some(entity)))
}

fn exact(v: V3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// A parrot and the creatures that stand in the scene.
fn entities(scene: &Scene, pt: f32) -> Vec<SceneEntity> {
    let bird = |b: BirdDraw| {
        let mut nbt = Compound::default();
        nbt.insert("Variant".into(), Tag::Int(b.variant));
        // It stands: `setOnGround(true)`.
        nbt.insert("OnGround".into(), Tag::Byte(1));
        let entity = GuiEntity::with_data("minecraft:parrot", nbt);
        SceneEntity::new(entity, exact(b.at)).turned(b.yaw, b.yaw, b.pitch)
    };
    let creature = |c: &Creature| {
        SceneEntity::new(GuiEntity::kind(c.kind), exact(c.at)).turned(c.yaw, c.yaw, 0.0)
    };
    let creatures = scene.creatures.iter().map(creature);
    scene.birds(pt).map(bird).chain(creatures).collect()
}

/// `PonderUI.renderScene`.
pub(super) fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, scene: &Scene, f: &Frame) {
    let size = draw.size();
    let world = &scene.world;
    let mut faces = Vec::new();
    let mut stage = Stage::default();
    let mut sections = Vec::new();
    for s in scene.sections(f.pt) {
        let positions = s.selection.positions();
        for &p in &positions {
            if let Some(e) = world.entity(p) {
                let pose = Pose {
                    dial: e.dial[0] + (e.dial[1] - e.dial[0]) * f.pt,
                    turn: e.turn(f.pt),
                };
                stage.poses.insert(p.array(), pose);
                if let Some(h) = held(world, p, e) {
                    stage.held.insert(p.array(), h);
                }
            }
        }
        water(host, world, &s, &mut faces);
        living(scene, &s, &mut faces);
        if let Some(p) = f.selected.filter(|&p| s.selection.contains(p))
            && let Some(bb) = world.state(p).and_then(|b| match &scene.live {
                Some(live) if live.draws(b) => bounds(&live.boxes(world, p)),
                _ => bounds(&shape(host, b)),
            })
        {
            let c = p.corner();
            let bb = bb.moved(c.x, c.y, c.z);
            let lines = box_outline(bb, s.transform, 1.0 / 64.0, SELECTED);
            faces.extend(lines.iter().map(flat));
        }
        let blocks = positions
            .iter()
            .filter(|&&p| !is_living(scene, p))
            .filter_map(|&p| block(host, world, p, f.tick as i64, f.pt))
            .collect();
        sections.push(SceneSection::new(
            blocks,
            s.transform.floats(),
            s.brightness,
        ));
    }
    stage.things = (world.things.iter())
        .map(|t| stage::Thing {
            item: t.item.clone(),
            at: t.at[0].lerp(t.at[1], f64::from(f.pt)).array(),
            age: t.age as f32 + f.pt,
            bob: t.bob,
        })
        .collect();
    if !stage.things.is_empty() {
        let blocks = things_block(host).into_iter().collect();
        sections.push(SceneSection::new(blocks, Mat::IDENTITY.floats(), 1.0));
    }
    faces.extend(scene.outlines(f.pt).iter().map(flat));
    let view = scene.transform(size, 0.0, f.pt);
    let [right, up, viewer] = towards(&view);
    faces.extend(scene.sparks(f.pt).map(|s| {
        let at = |x: f64, y: f64| {
            let r = f64::from(s.size);
            (s.at + right * (x * r) + up * (y * r)).array()
        };
        SceneFace::textured(
            [at(-1.0, 1.0), at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0)],
            [s.argb; 4],
            format!("particle/glitter_{}", 7 - s.sprite.min(7)),
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
        )
    }));
    if !scene.hide_shadow {
        let sides = effects::platform(scene.plate, scene.plate_size, viewer, f.flash);
        faces.extend(sides.iter().map(shade));
    }

    // The game centres a scene in its rectangle, so what slides aside is the rectangle.
    let pivot = scene.pivot();
    let middle = view.point(pivot);
    let aside = scene.transform(size, f.slide, f.pt).point(pivot) - middle;
    let from = |at: f64, len: f32| {
        let half = (len / 2.0).trunc();
        half + (at as f32 - half) * f.zoom
    };
    let (cx, cy) = (
        from(middle.x + aside.x, size[0]),
        from(middle.y + aside.y, size[1]),
    );
    let rect = [cx - size[0], cy - size[1], cx + size[0], cy + size[1]];
    let [yaw, pitch, scale] = scene.view(f.pt);
    let shown = crate::platform::Scene::new(Vec::new())
        .with_sections(sections)
        .with_faces(faces)
        .with_entities(entities(scene, f.pt))
        .with_particles(particles(host, f.spawns))
        .with_clock(SceneClock::new(f.id, f.tick, f.pt).animate_blocks(false));
    let view = SceneView::new(pivot.array(), yaw, pitch, scale * f.zoom);
    if let Err(e) = stage::with(stage, || draw.draw_scene(rect, &shown, view)) {
        crate::create_log!(
            "[create] the Ponder scene {} was not drawn: {e:?}",
            scene.id
        );
    }
}

/// `VoxelShape.bounds`.
fn bounds(boxes: &[Aabb]) -> Option<Aabb> {
    boxes.iter().copied().reduce(|a, b| Aabb {
        min: v3(
            a.min.x.min(b.min.x),
            a.min.y.min(b.min.y),
            a.min.z.min(b.min.z),
        ),
        max: v3(
            a.max.x.max(b.max.x),
            a.max.y.max(b.max.y),
            a.max.z.max(b.max.z),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::ponder::geom::at;
    use create_engine::ponder::machines::Basin;
    use create_engine::ponder::world::World;
    use create_engine::schematic::Structure;

    fn world(blocks: &[([i32; 3], &str)]) -> World {
        let mut w = World::new(&Structure::default());
        for (p, name) in blocks {
            w.put(at(p[0], p[1], p[2]), State::of(name));
        }
        w
    }

    #[test]
    fn speeds_reach_the_drawn_block_entity() {
        let mut w = world(&[([1, 1, 1], "create:shaft")]);
        let p = at(1, 1, 1);
        w.entity_mut(p).unwrap().put_float("Speed", -32.0);
        let d = data(&w, p, w.entity(p).unwrap(), 0, 1.0);
        assert_eq!(kinetics::displayed_speeds(&d, false), [-32.0, -32.0]);
    }

    #[test]
    fn a_speed_controller_has_its_bracket_under_a_large_cogwheel() {
        let bracket = |above: &str| {
            let w = world(&[
                ([0, 0, 0], "create:rotation_speed_controller"),
                ([0, 1, 0], above),
            ]);
            let d = data(&w, at(0, 0, 0), w.entity(at(0, 0, 0)).unwrap(), 0, 1.0);
            d.get(&kinetics::BRACKET.into()).cloned()
        };
        assert_eq!(bracket("create:large_cogwheel"), Some(Tag::Byte(1)));
        assert_eq!(bracket("create:cogwheel"), Some(Tag::Byte(0)));
    }

    #[test]
    fn what_a_basin_holds_and_puts_out_reaches_its_renderer() {
        let mut w = world(&[([0, 0, 0], "create:basin")]);
        let p = at(0, 0, 0);
        let mut basin = Basin::default();
        basin.items = vec![("minecraft:brick".to_owned(), 4)];
        basin.shown = vec![("minecraft:clay".to_owned(), 7)];
        w.entity_mut(p).unwrap().machine = Machine::Basin(basin);
        let d = data(&w, p, w.entity(p).unwrap(), 100, 1.0);
        assert!(matches!(d.get(&ITEMS_KEY.into()), Some(Tag::List(l)) if l.len() == 1));
        // Three of its ten ticks are past.
        assert_eq!(
            crate::glue::processing::spoutput::visualized(&d),
            [("minecraft:clay".to_owned(), 97)]
        );
    }

    #[test]
    fn a_dyed_belt_is_told_as_the_server_tells_it() {
        let mut w = world(&[([0, 0, 0], "create:belt")]);
        let p = at(0, 0, 0);
        let e = w.entity_mut(p).unwrap();
        e.put_string("Dye", "BLUE");
        e.put_string("Casing", "NONE");
        let d = data(&w, p, w.entity(p).unwrap(), 0, 1.0);
        assert_eq!(d.get(&BELT_COLOR.into()), Some(&Tag::String("blue".into())));
        assert_eq!(d.get(&BELT_CASING.into()), None);
    }

    #[test]
    fn a_vanilla_block_keeps_its_own_block_entity_type() {
        let w = world(&[([0, 0, 0], "create:shaft")]);
        let e = w.entity(at(0, 0, 0)).unwrap();
        assert_eq!(entity_type(&State::of("create:shaft"), e), "create:kinetic");
        let mut chest = e.clone();
        chest.ty = "chest".to_owned();
        let s = State::of("minecraft:chest");
        assert_eq!(entity_type(&s, &chest), "minecraft:chest");
    }

    #[test]
    fn a_camera_turned_half_way_sees_its_right_to_the_west() {
        // Screen x right, y down: scene y up is up on the screen.
        let view = Mat([
            [-30.0, 0.0, 0.0, 400.0],
            [0.0, -30.0, 0.0, 200.0],
            [0.0, 0.0, 30.0, 0.0],
        ]);
        let [right, up, _] = towards(&view);
        assert_eq!(right.array(), [-1.0, 0.0, 0.0]);
        assert_eq!(up.array(), [0.0, 1.0, 0.0]);
    }
}
