//! Standalone block models. The model pivot is its back centre [8,8,8],
//! with +Z pointing towards the viewer. Textures and geometry live in Kubache.
use super::*;
use crate::glue::{block_shape, pipelines::Pose, states};
use create_engine::{
    door::{FoldStep, fold_pose, slide_offset},
    kinetics::Dir,
};
use std::collections::HashMap;

pub(super) const CHANNEL: &str = "create:kubache_lock_models_v1";
const SLEEVE: usize = 4;
pub(super) const FILES: [&str; SLEEVE + 1] = [
    "kubache_locks:block/lock_key",
    "kubache_locks:block/lock_combo",
    "kubache_locks:block/lock_keypad",
    "kubache_locks:block/lock_card",
    "kubache_locks:block/lock_sleeve",
];
type Pos = [i32; 3];
type Chunk = [i32; 2];
const NORTH: Pos = [0, 0, -1];
pub(super) const FACES: [Pos; 7] = [
    [0; 3],
    NORTH,
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
    [0, -1, 0],
    [0, 1, 0],
];
pub(super) fn face_index(face: Pos) -> u8 {
    FACES.iter().position(|&f| f == face).unwrap_or(0) as u8
}
struct Mount {
    pos: Pos,
    kind: Kind,
    face: Pos,
    cached: Option<(BlockState, Vec<Placement>)>,
}
thread_local! {
    static COLUMNS: RefCell<HashMap<Chunk,Vec<Mount>>> = RefCell::new(HashMap::new());
    static MODELS: std::cell::Cell<[Option<ModelRef>;FILES.len()]> = const {std::cell::Cell::new([None;FILES.len()])};
}
pub(super) fn bake(h: &dyn ClientHost) {
    MODELS.set(FILES.map(|file| {
        let id = Identifier::parse(file).ok()?;
        h.render_assets().model(&id).ok()
    }));
}
pub(super) fn reset() {
    COLUMNS.with_borrow_mut(HashMap::clear);
}
pub(super) fn unload(chunk: Chunk) {
    COLUMNS.with_borrow_mut(|c| {
        c.remove(&chunk);
    });
}
pub(super) fn encode([cx, cz]: Chunk, mounts: impl Iterator<Item = (Pos, Kind, Pos)>) -> Vec<u8> {
    let mut out = cx.to_le_bytes().to_vec();
    out.extend(cz.to_le_bytes());
    for ([x, y, z], kind, face) in mounts {
        out.push(((x & 15) << 4 | (z & 15)) as u8);
        out.extend(y.to_le_bytes());
        out.push((kind as u8) << 4 | face_index(face));
    }
    out
}
fn decode(data: &[u8]) -> Option<(Chunk, Vec<Mount>)> {
    let (head, body) = data.split_at_checked(8)?;
    if !body.len().is_multiple_of(6) {
        return None;
    }
    let cx = i32::from_le_bytes(head[..4].try_into().ok()?);
    let cz = i32::from_le_bytes(head[4..].try_into().ok()?);
    let mut mounts = Vec::new();
    for record in body.chunks_exact(6) {
        let x = cx.checked_mul(16)? + i32::from(record[0] >> 4);
        let y = i32::from_le_bytes(record[1..5].try_into().ok()?);
        let z = cz.checked_mul(16)? + i32::from(record[0] & 15);
        mounts.push(Mount {
            pos: [x, y, z],
            kind: Kind::from_byte(record[5] >> 4)?,
            face: *FACES.get((record[5] & 15) as usize)?,
            cached: None,
        });
    }
    Some(([cx, cz], mounts))
}
fn mounted([x, y, z]: Pos) -> bool {
    COLUMNS.with_borrow(|cols| {
        cols.get(&[x.div_euclid(16), z.div_euclid(16)])
            .is_some_and(|mounts| mounts.iter().any(|m| m.pos == [x, y, z]))
    })
}

/// Only public mount positions are needed. Never infer authorization from a key's appearance.
pub(super) fn locked_target(h: &dyn ClientHost, clicked: Pos) -> bool {
    if COLUMNS.with_borrow(HashMap::is_empty) {
        return false;
    }
    if mounted(clicked) {
        return true;
    }
    let Some(level) = h.level(h.dimension()) else {
        return false;
    };
    let read = |pos| level.block_state(h, pos);
    let Some(text) = read(clicked).and_then(|state| h.block_state_string(state)) else {
        return false;
    };
    let sliding = |p| {
        let (block, info) = crate::glue::client_state(h, read(p)?)?;
        if !create_engine::dye::is_sliding_door(block) {
            return None;
        }
        Some((block, create_engine::door::Door::of(&info)?))
    };
    linked_mount(clicked, &text, sliding)
}

fn linked_mount(
    clicked: Pos,
    text: &str,
    sliding: impl Fn(Pos) -> Option<(create_engine::Block, create_engine::door::Door)>,
) -> bool {
    let (id, props) = states::split(text);
    let prop = |k| props.iter().find(|(name, _)| *name == k).map(|(_, v)| *v);
    if locks::paired_chest(id) {
        return server::chest_mate(clicked, prop("facing"), prop("type")).is_some_and(mounted);
    }
    if !id.ends_with("_door") {
        return false;
    }
    let [x, y, z] = clicked;
    let base = [x, y - i32::from(prop("half") == Some("upper")), z];
    if mounted(base) {
        return true;
    }
    if id.starts_with("create:")
        && let Some((block, door)) = sliding(base)
    {
        let q = door.partner(base);
        return mounted(q)
            && sliding(q).is_some_and(|(b, mate)| {
                b == block && mate.partner(q) == base && mate.facing == door.facing && !mate.upper
            });
    }
    false
}

pub(super) fn receive(data: &[u8]) {
    if let Some((chunk, mounts)) = decode(data) {
        if mounts.is_empty() {
            unload(chunk);
        } else {
            COLUMNS.with_borrow_mut(|c| {
                c.insert(chunk, mounts);
            });
        }
    }
}

#[derive(Clone, Copy)]
struct Placement {
    face: Pos,
    centre: [f64; 3],
    scale: f64,
    // Direction of the top of a lock lying flat on a closed trapdoor.
    flat_up: Option<Pos>,
    sleeve: bool,
    panel: Option<MovingPanel>,
}
#[derive(Clone, Copy)]
struct MovingPanel {
    facing: Dir,
    hinge_right: bool,
    fold: bool,
    open: bool,
}
impl MovingPanel {
    fn pose(self, value: f32) -> Pose {
        if !self.fold {
            return Pose::at(slide_offset(self.facing, self.hinge_right, value).map(f64::from));
        }
        // The lock is next to the handle on the second leaf. Convert from
        // closed block coordinates into the leaf's local coordinates first.
        let steps = |v| fold_pose(self.facing, self.hinge_right, false, v).1;
        let mut pose = Pose::at([0.; 3]);
        for (steps, sign) in [
            (steps(value), 1.),
            (
                {
                    let mut v = steps(0.);
                    v.reverse();
                    v
                },
                -1.,
            ),
        ] {
            for step in steps {
                pose = match step {
                    FoldStep::Translate(by) => pose.translate(by.map(|v| sign * f64::from(v))),
                    FoldStep::TurnY { degrees, pivot } => pose.rotate(
                        [0., 1., 0.],
                        sign * f64::from(degrees),
                        pivot.map(f64::from),
                    ),
                }
            }
        }
        pose
    }
}
impl Placement {
    // Sample just outside the supporting surface. For an open door this
    // can still be inside its own voxel; the next voxel may be solid stone.
    fn light_at(self, pos: Pos) -> Pos {
        let a = axis(self.face);
        let mut sample = pos;
        let delta = (self.centre[a] + f64::from(self.face[a]) / 128.).floor() as i32;
        sample[a] = sample[a].saturating_add(delta);
        sample
    }
    fn transform(self, parent: Pose) -> [f32; 12] {
        let mut pose = parent.translate(self.centre);
        if let Some(up) = self.flat_up {
            // After the X turn the top of an underside model points south.
            let toward = if self.face[1] > 0 { up } else { opposite(up) };
            let yaw = match toward {
                NORTH => 0.,
                [1, 0, 0] => -90.,
                [-1, 0, 0] => 90.,
                _ => 180.,
            };
            pose = pose.rotate([0., 1., 0.], yaw, [0.; 3]);
        }
        let pose = match self.face {
            [0, 1, 0] => pose.rotate([1., 0., 0.], -90., [0.; 3]),
            [0, -1, 0] => pose.rotate([1., 0., 0.], 90., [0.; 3]),
            [1, 0, 0] => pose.rotate([0., 1., 0.], 90., [0.; 3]),
            [-1, 0, 0] => pose.rotate([0., 1., 0.], -90., [0.; 3]),
            NORTH => pose.rotate([0., 1., 0.], 180., [0.; 3]),
            _ => pose,
        };
        pose.scale([self.scale; 3]).translate([-0.5; 3]).affine()
    }
}
fn axis(v: Pos) -> usize {
    v.iter().position(|&k| k != 0).unwrap_or(2)
}
fn right([x, _, z]: Pos) -> Pos {
    [-z, 0, x]
}
fn opposite(face: Pos) -> Pos {
    face.map(|v| -v)
}

// Fit hardware to the fixed parts of machines. A selection box can extend
// through the centre of a moving wheel, a drill head or an open rail tunnel.
// Coordinates are offsets from the face centre in blocks, in local axes.
fn machine_mount<'a>(
    name: &str,
    face: Pos,
    facing: Pos,
    get: impl Fn(&str) -> Option<&'a str>,
) -> Option<([f64; 3], f64)> {
    let shaft = match get("axis") {
        Some("x") => 0,
        Some("z") => 2,
        _ => 1,
    };
    let side = face[1] == 0;
    let mount = |across: f64, up: f64, out: f64, scale| {
        let offset = std::array::from_fn(|i| {
            f64::from(right(face)[i]) * across
                + f64::from(face[i]) * out
                + if i == 1 { up } else { 0. }
        });
        Some((offset, scale))
    };
    if side && name == "createdieselgenerators:distillation_tank" {
        return mount(0.31, 0.31, 0.025, 0.65);
    }
    match name.strip_prefix("create:")? {
        // Leave the gauge dial readable and sit on the frame, away from
        // the connector, tunnel curtain or the pulse indicator on top.
        "speedometer" | "stressometer" if side => mount(0.29, -0.29, 0.015, 0.55),
        "stockpile_switch" if side => mount(0.31, 0.31, 0., 0.65),
        "brass_tunnel" | "andesite_tunnel" if side => mount(0., 0.31, 0., 0.66),
        "mechanical_arm" if side => {
            let foot = if get("ceiling") == Some("true") {
                0.32
            } else {
                -0.32
            };
            mount(0., foot, 0., 0.8)
        }
        "cart_assembler" if side => {
            let across_track = match get("shape") {
                Some("east_west") => face[2] != 0,
                Some("north_south") => face[0] != 0,
                _ => false,
            };
            if across_track {
                mount(0., 0.25, 0.13, 0.75)
            } else {
                mount(0., 0.37, 0., 0.78)
            }
        }
        "crushing_wheel" if axis(face) != shaft => mount(0., 0., 0.52, 0.85),
        "small_bogey" if side => mount(0., 0.25, 0., 0.78),
        "large_bogey" if side => mount(0., 0.35, 0., 0.7),
        "wooden_bracket" | "metal_bracket" if face == facing => mount(0., 0., -0.17, 0.55),
        id if id.ends_with("cogwheel") => {
            let mut offset = [0.; 3];
            if axis(face) != shaft {
                if id.contains("_encased_") {
                    offset[shaft] = 0.31;
                } else {
                    let rim = if id == "large_cogwheel" { 0.48 } else { 0.04 };
                    offset = face.map(|d| rim * f64::from(d));
                }
            }
            Some((offset, 0.65))
        }
        "chain_conveyor" if side => mount(0., 0., 0.49, 0.85),
        "flywheel" if axis(face) != shaft => mount(0., 0., 0.88, 0.85),
        "deployer"
        | "mechanical_drill"
        | "mechanical_saw"
        | "creative_motor"
        | "portable_storage_interface"
        | "portable_fluid_interface"
            if side && face == facing =>
        {
            mount(-0.33, -0.32, 0., 0.64)
        }
        "mechanical_roller" if side && face == facing => mount(0.405, 0.36, 0., 0.52),
        "millstone" if side => mount(0., -0.29, 0., 0.76),
        "item_hatch" if side && face == opposite(facing) => mount(0., 0., -0.8, 0.7),
        "smart_fluid_pipe" if side && (face == facing || face == opposite(facing)) => {
            mount(0., 0., 0., 0.68)
        }
        "fluid_pipe" | "smart_fluid_pipe" if side => {
            let connection = match face {
                NORTH => "north",
                [1, 0, 0] => "east",
                [-1, 0, 0] => "west",
                _ => "south",
            };
            let end = get(connection) == Some("true") || axis(face) == shaft;
            mount(0., 0., if end { 0. } else { -0.23 }, 0.68)
        }
        id if id.ends_with("_scaffolding") => {
            if side {
                mount(0., 0.41, 0., 0.56)
            } else {
                None
            }
        }
        _ => None,
    }
}

// A swinging leaf is three pixels thick and rests against the side
// opposite its inward normal. The selection box can be absent or a full cube.
fn leaf_bounds(normal: Pos) -> [f64; 6] {
    let a = axis(normal);
    let mut bounds = [0., 0., 0., 1., 1., 1.];
    if normal[a] < 0 {
        bounds[a] = 13. / 16.;
    } else {
        bounds[a + 3] = 3. / 16.;
    }
    bounds
}

// Place the back of the lock on the outline, not necessarily on a full cube.
// Both sides of a door share the same attachment on the lower block.
fn placements(text: &str, clicked: Pos, boxes: &[[f64; 6]]) -> Vec<Placement> {
    let (name, props) = states::split(text);
    if matches!(
        name,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    ) {
        return vec![];
    }
    let get = |k: &str| props.iter().find(|(a, _)| *a == k).map(|(_, v)| *v);
    let facing = match get("facing") {
        Some("south") => [0, 0, 1],
        Some("east") => [1, 0, 0],
        Some("west") => [-1, 0, 0],
        Some("up") => [0, 1, 0],
        Some("down") => [0, -1, 0],
        _ => NORTH,
    };
    let mut face = if clicked == [0; 3] { facing } else { clicked };
    let scale;
    let mut offset = [0.; 3];
    let mut both = false;
    let mut panel = None;
    let mut flat_up = None;
    let mut bounds = [0., 0., 0., 1., 1., 1.];
    if name.ends_with("_door") {
        let sliding = name.starts_with("create:");
        let open = !sliding && get("open") == Some("true");
        // The animated leaf uses its closed model, even while open.
        if sliding && get("visible") == Some("false") {
            panel = Some(MovingPanel {
                facing: match facing {
                    [1, 0, 0] => Dir::East,
                    [-1, 0, 0] => Dir::West,
                    [0, 0, 1] => Dir::South,
                    _ => Dir::North,
                },
                hinge_right: get("hinge") == Some("right"),
                fold: matches!(name, "create:andesite_door" | "create:copper_door"),
                open: get("open") == Some("true"),
            });
        }
        let across = if get("hinge") == Some("right") {
            opposite(right(facing))
        } else {
            right(facing)
        };
        face = if open { across } else { facing };
        bounds = leaf_bounds(face);
        let towards_handle = if open { facing } else { across };
        // The narrow frame is the only opaque support on a glass door.
        let glass = name == "create:framed_glass_door";
        let reach = if glass { 7. / 16. } else { 0.275 };
        offset = towards_handle.map(|d| f64::from(d) * reach);
        offset[1] = 0.405;
        scale = if glass { 0.46 } else { 0.76 };
        both = true;
    } else if name.ends_with("_trapdoor") {
        // Mount both locks on the solid rim opposite the hinge. The
        // free edge swings up on bottom hatches and down on top hatches.
        let top = get("half") == Some("top");
        let vertical = if top { [0, -1, 0] } else { [0, 1, 0] };
        let open = get("open") == Some("true");
        face = if open { facing } else { vertical };
        bounds = leaf_bounds(face);
        let edge = if open { vertical } else { facing };
        let narrow = matches!(
            name,
            "create:framed_glass_trapdoor" | "create:train_trapdoor"
        );
        let reach = if narrow { 7. / 16. } else { 6. / 16. };
        offset = edge.map(|v| f64::from(v) * reach);
        if !open {
            flat_up = Some(if top { opposite(facing) } else { facing });
        }
        scale = if narrow { 0.46 } else { 0.75 };
        both = true;
    } else if name.ends_with("_fence_gate") {
        // The post stays put even when the gate swings open.
        face = facing;
        offset = right(face).map(|d| f64::from(d) * 7. / 16.);
        offset[1] = if get("in_wall") == Some("true") {
            0.
        } else {
            3. / 16.
        };
        bounds = [0., 0., 0., 1., 1., 1.];
        let a = axis(face);
        bounds[a] = 7. / 16.;
        bounds[a + 3] = 9. / 16.;
        both = true;
        scale = 0.46;
    } else if locks::paired_chest(name) || name == "minecraft:ender_chest" {
        face = facing;
        let side = match get("type") {
            Some("left") => 1.,
            Some("right") => -1.,
            _ => 0.,
        };
        offset = right(face).map(|d| f64::from(d) * 0.5 * side);
        offset[1] = 1. / 16.;
        bounds = [0., 0., 0., 1., 1., 1.];
        scale = 0.87;
    } else if let Some((delta, size)) = machine_mount(name, face, facing, get) {
        bounds = [0., 0., 0., 1., 1., 1.];
        offset = delta;
        scale = size;
    } else if face[1] > 0
        && matches!(
            name,
            "create:powered_latch"
                | "create:powered_toggle_latch"
                | "create:pulse_timer"
                | "create:pulse_extender"
                | "create:pulse_repeater"
        )
    {
        offset = right(facing).map(|d| 0.32 * f64::from(d));
        scale = 0.72;
    } else if name == "minecraft:hopper" && face[1] == 0 {
        // Centre on the rim, clear of the tapered outlet.
        bounds = [0., 10. / 16., 0., 1., 1., 1.];
        scale = 0.8;
    } else if face == facing
        && matches!(
            name,
            "minecraft:furnace"
                | "minecraft:smoker"
                | "minecraft:blast_furnace"
                | "minecraft:dispenser"
                | "minecraft:dropper"
        )
        && face[1] == 0
    {
        bounds = [0., 0., 0., 1., 1., 1.];
        offset = right(face).map(|d| f64::from(d) * 5. / 16.);
        offset[1] = 4. / 16.;
        scale = 0.75;
    } else {
        // Irregular blocks use the outermost part
        // crossing the centre of the face, or the largest visible patch.
        let a = axis(face);
        let u = (a + 1) % 3;
        let v = (a + 2) % 3;
        let score = |b: &&[f64; 6]| {
            let centre = [u, v].iter().all(|&i| b[i] <= 0.5 && b[i + 3] >= 0.5);
            let area = (b[u + 3] - b[u]) * (b[v + 3] - b[v]);
            if centre {
                2. + if face[a] > 0 { b[a + 3] } else { 1. - b[a] }
            } else {
                area
            }
        };
        if let Some(b) = boxes.iter().max_by(|x, y| score(x).total_cmp(&score(y))) {
            bounds = *b;
        }
        let span = (bounds[u + 3] - bounds[u]).min(bounds[v + 3] - bounds[v]);
        scale = (span * 1.9).clamp(0.45, 1.);
    }
    let place = |dir: Pos| {
        let centre = [0, 1, 2].map(|i| {
            offset[i]
                + match dir[i] {
                    1 => bounds[i + 3],
                    -1 => bounds[i],
                    _ => (bounds[i] + bounds[i + 3]) * 0.5,
                }
        });
        Placement {
            face: dir,
            centre,
            scale,
            flat_up,
            sleeve: name == "create:framed_glass_door" && dir == face,
            panel,
        }
    };
    let mut poses = vec![place(face)];
    if both {
        poses.push(place(opposite(face)));
    }
    poses
}

pub(super) fn draw(h: &dyn ClientHost, e: &mut SubmitCustomGeometryEvent<'_>) {
    let models = MODELS.get();
    let camera = e.view.camera_position();
    let Some(level) = h.level(h.dimension()) else {
        return;
    };
    let mut batches: [Vec<ModelInstance>; FILES.len()] = std::array::from_fn(|_| Vec::new());
    COLUMNS.with_borrow_mut(|columns| {
        if columns.is_empty() {
            return;
        }
        let [cx, _, cz] = camera.map(|v| (v.floor() as i32) >> 4);
        // At most 25 column lookups per view. No scan of blocks or server ticks.
        for x in cx - 2..=cx + 2 {
            for z in cz - 2..=cz + 2 {
                let Some(mounts) = columns.get_mut(&[x, z]) else {
                    continue;
                };
                for mount in mounts {
                    let pos = mount.pos;
                    let origin = pos.map(f64::from);
                    let distance_sq: f64 =
                        (0..3).map(|i| (origin[i] + 0.5 - camera[i]).powi(2)).sum();
                    if distance_sq > 32. * 32. {
                        continue;
                    }
                    let Some(state) = level.block_state(h, pos) else {
                        continue;
                    };
                    if !mount.cached.as_ref().is_some_and(|(s, _)| *s == state) {
                        let Some(text) = h.block_state_string(state) else {
                            continue;
                        };
                        let shape = block_shape(level, h, state, pos, BlockShapeKind::Outline)
                            .unwrap_or_default();
                        mount.cached = Some((state, placements(&text, mount.face, &shape)));
                    }
                    let Some((_, poses)) = &mount.cached else {
                        continue;
                    };
                    let parent = poses.first().and_then(|p| p.panel).map_or_else(
                        || Pose::at([0.; 3]),
                        |panel| {
                            let time = e.view.game_time as f64 + f64::from(e.view.partial_tick);
                            panel.pose(crate::glue::decor::panel_value(pos, time, panel.open))
                        },
                    );
                    for &pose in poses {
                        let at = pose.light_at(pos);
                        let brightness = |layer, default| {
                            level
                                .brightness(h, layer, at)
                                .unwrap_or(default)
                                .clamp(0, 15) as u8
                        };
                        let light = LightCoords::new(
                            brightness(LightLayer::Block, 0),
                            brightness(LightLayer::Sky, 15),
                        )
                        .unwrap_or(LightCoords::FULL_BRIGHT);
                        // One solid sleeve joins both faces through the transparent
                        // sliding leaf. Its depth is the door thickness, independent
                        // of the size and kind of the two outer locks.
                        if pose.sleeve {
                            let sleeve = Placement { scale: 1., ..pose };
                            batches[SLEEVE].push(ModelInstance::new(
                                origin,
                                sleeve.transform(parent),
                                u32::MAX,
                                light,
                                Overlay::NONE,
                            ));
                        }
                        batches[mount.kind as usize].push(ModelInstance::new(
                            origin,
                            pose.transform(parent),
                            u32::MAX,
                            light,
                            Overlay::NONE,
                        ));
                    }
                }
            }
        }
    });
    for (model, batch) in models.into_iter().zip(&batches) {
        if let Some(model) = model
            && !batch.is_empty()
        {
            let _ = e.draw.draw_model_instances(model, batch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_waits_for_the_lock_on_the_other_half() {
        reset();
        receive(&encode(
            [1, 0],
            [([16, 64, 0], Kind::Reader, NORTH)].into_iter(),
        ));
        let linked = |pos, text| linked_mount(pos, text, |_| None);
        assert!(linked([16, 65, 0], "minecraft:oak_door[half=upper]"));
        assert!(!linked([16, 65, 0], "minecraft:oak_door[half=lower]"));
        assert!(!linked([16, 65, 0], "minecraft:stone"));
        assert!(linked(
            [15, 64, 0],
            "minecraft:chest[facing=north,type=left]"
        ));
        unload([1, 0]);
        assert!(!linked([16, 65, 0], "minecraft:oak_door[half=upper]"));
    }

    #[test]
    fn snapshot_round_trip_replacement_and_unload() {
        reset();
        let c = [-2, 4];
        let mounts = [
            ([-31, -42, 70], Kind::Reader, [1, 0, 0]),
            ([-17, 131, 79], Kind::Pin, NORTH),
        ];
        let packet = encode(c, mounts.into_iter());
        assert_eq!(packet.len(), 20);
        let (chunk, items) = decode(&packet).unwrap();
        assert_eq!(c, chunk);
        for (item, want) in items.iter().zip(mounts) {
            assert_eq!((item.pos, item.kind, item.face), want);
        }
        receive(&packet);
        assert!(mounted([-31, -42, 70]));
        assert!(!mounted([-31, -41, 70]));
        receive(&packet[..19]);
        COLUMNS.with_borrow(|cols| assert_eq!(cols[&c].len(), 2));
        receive(&packet[..8]);
        COLUMNS.with_borrow(|cols| assert!(cols.is_empty()));
        receive(&packet);
        unload(c);
        assert!(!mounted([-31, -42, 70]));
        COLUMNS.with_borrow(|cols| assert!(cols.is_empty()));
    }
    #[test]
    fn pivot_and_front_follow_all_six_surfaces() {
        for face in FACES[1..].iter().copied() {
            let p = placements("minecraft:barrel", face, &[])[0];
            let t = p.transform(Pose::at([0.; 3]));
            assert_eq!(p.light_at([0; 3]), face);
            for i in 0..3 {
                let row = &t[i * 4..i * 4 + 4];
                let pivot = row[..3].iter().sum::<f32>() * 0.5 + row[3];
                assert!((pivot - (0.5 + 0.5 * face[i] as f32)).abs() < 0.0001);
                assert!((row[2] - face[i] as f32).abs() < 0.0001);
            }
        }
    }
    #[test]
    fn gate_stays_on_post_and_hopper_clears_outlet() {
        for open in [true, false] {
            let text = format!("minecraft:oak_fence_gate[facing=north,open={open}]");
            let poses = placements(&text, NORTH, &[]);
            assert_eq!(poses.len(), 2);
            assert_eq!(poses[0].centre, [15. / 16., 11. / 16., 7. / 16.]);
            assert_eq!(poses[1].centre[2], 9. / 16.);
        }
        let hopper = placements("minecraft:hopper", NORTH, &[])[0];
        assert_eq!(hopper.centre, [0.5, 13. / 16., 0.]);
        let chest = placements(
            "minecraft:waxed_copper_chest[facing=west,type=left]",
            NORTH,
            &[],
        )[0];
        assert_eq!(chest.centre, [0., 9. / 16., 0.]);
    }

    #[test]
    fn machine_mounts_stay_on_the_fixed_surface() {
        for face in [NORTH, opposite(NORTH), [1, 0, 0], [-1, 0, 0]] {
            let mount = |s| placements(s, face, &[])[0].centre;
            assert!(mount("create:mechanical_arm[ceiling=false]")[1] < 0.3);
            assert!(mount("create:mechanical_arm[ceiling=true]")[1] > 0.7);
            assert!(mount("create:cart_assembler")[1] > 0.8);
            let edge = axis(face);
            for name in [
                "create:flywheel[axis=y]",
                "create:chain_conveyor",
                "create:large_cogwheel[axis=y]",
            ] {
                assert!((mount(name)[edge] - 0.5) * f64::from(face[edge]) > 0.9);
            }
            assert!(mount("create:brass_encased_large_cogwheel[axis=y]")[1] > 0.75);
        }
        for id in [
            "create:speedometer",
            "create:stressometer",
            "create:stockpile_switch",
        ] {
            let mount = placements(id, NORTH, &[])[0];
            assert!((mount.centre[0] - 0.5).abs() > 0.25);
            assert!((mount.centre[1] - 0.5).abs() > 0.25);
            assert!(mount.centre[2] <= 0.);
        }
        let shaft = placements("create:flywheel[axis=z]", NORTH, &[])[0];
        assert_eq!(shaft.centre, [0.5, 0.5, 0.]);
    }

    #[test]
    fn create_lock_follows_the_moving_leaf() {
        for door in ["brass", "andesite"] {
            for hinge in ["left", "right"] {
                let text = format!(
                    "create:{door}_door[facing=north,hinge={hinge},open=true,visible=false]"
                );
                let poses = placements(&text, NORTH, &[]);
                let p = poses[0];
                assert_eq!(p.face, NORTH);
                let panel = p.panel.unwrap();
                assert_eq!(panel.fold, door == "andesite");
                let centre = panel.pose(0.).apply(p.centre);
                assert!(
                    centre
                        .into_iter()
                        .zip(p.centre)
                        .all(|(a, b)| (a - b).abs() < 1e-6)
                );
                for value in [0.5, 1.] {
                    let transform = panel.pose(value);
                    let a = transform.apply(p.centre);
                    let b = transform.apply(poses[1].centre);
                    // A folding door first swings out in Z, then moves sideways.
                    assert!((a[0] - centre[0]).hypot(a[2] - centre[2]) > 0.05);
                    if value == 1. {
                        assert_eq!(a[0] < 0.5, hinge == "left");
                    }
                    assert!(((a[0] - b[0]).hypot(a[2] - b[2]) - 3. / 16.).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn hatch_hardware_stays_on_the_free_rim_and_rotates_with_it() {
        for (dir, facing) in [
            ("north", NORTH),
            ("east", [1, 0, 0]),
            ("south", [0, 0, 1]),
            ("west", [-1, 0, 0]),
        ] {
            for (half, sign) in [("bottom", 1), ("top", -1)] {
                for block in [
                    "minecraft:oak_trapdoor",
                    "create:train_trapdoor",
                    "create:framed_glass_trapdoor",
                ] {
                    let reach = if block.starts_with("create:") {
                        7. / 16.
                    } else {
                        6. / 16.
                    };
                    for open in [false, true] {
                        let text = format!("{block}[facing={dir},half={half},open={open}]");
                        let poses = placements(&text, [0, -1, 0], &[]);
                        assert_eq!(poses.len(), 2);
                        let a = axis(facing);
                        for (i, p) in poses.iter().enumerate() {
                            let side = if i == 0 { 1 } else { -1 };
                            let depth = if i == 0 { 5. / 16. } else { 0.5 };
                            let transform = p.transform(Pose::at([0.; 3]));
                            if open {
                                assert_eq!(p.centre[1], 0.5 + f64::from(sign) * reach);
                                assert_eq!(p.centre[a], 0.5 - f64::from(facing[a]) * depth);
                                assert_eq!(p.face[a], facing[a] * side);
                                assert!((transform[5] - p.scale as f32).abs() < 1e-6);
                            } else {
                                assert_eq!(p.centre[a], 0.5 + f64::from(facing[a]) * reach);
                                assert_eq!(p.centre[1], 0.5 - f64::from(sign) * depth);
                                assert_eq!(p.face[1], sign * side);
                                let up = (sign * facing[a]) as f32 * p.scale as f32;
                                assert!((transform[4 * a + 1] - up).abs() < 1e-6);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn glass_hardware_fits_inside_the_frame() {
        for hinge in ["left", "right"] {
            let text = format!(
                "create:framed_glass_door[facing=north,hinge={hinge},visible=false,open=true]"
            );
            let poses = placements(&text, NORTH, &[]);
            assert!(poses[0].sleeve && !poses[1].sleeve);
            let front = Placement {
                scale: 1.,
                ..poses[0]
            };
            let panel = front.panel.unwrap();
            for value in [0., 0.5, 1.] {
                let parent = panel.pose(value);
                let t = front.transform(parent);
                let back = parent.apply(poses[1].centre);
                for i in 0..3 {
                    let row = &t[i * 4..i * 4 + 4];
                    let end = (row[0] + row[1]) * 0.5 + row[2] * 5. / 16. + row[3];
                    assert!((f64::from(end) - back[i]).abs() < 1e-6);
                }
            }
            for p in poses {
                let x = p.centre[0];
                assert_eq!(x, if hinge == "left" { 15. / 16. } else { 1. / 16. });
                assert!(p.scale * 0.125 < 1. / 16.);
                assert!(p.panel.is_some());
            }
        }
    }

    #[test]
    fn door_handle_follows_both_hinges_even_without_a_selection_box() {
        for (dir, facing) in [
            ("north", NORTH),
            ("east", [1, 0, 0]),
            ("south", [0, 0, 1]),
            ("west", [-1, 0, 0]),
        ] {
            for (hinge, sign) in [("left", 1), ("right", -1)] {
                let handle = right(facing).map(|k| sign * k);
                for open in [true, false] {
                    let text =
                        format!("minecraft:oak_door[facing={dir},hinge={hinge},open={open}]");
                    let poses = placements(&text, NORTH, &[]);
                    let (normal, edge) = if open {
                        (handle, facing)
                    } else {
                        (facing, handle)
                    };
                    let a = axis(normal);
                    let b = axis(edge);
                    assert_eq!(poses[0].face, normal);
                    assert_eq!(poses[1].face, opposite(normal));
                    assert_eq!(poses[0].centre[a], 0.5 - f64::from(normal[a]) * 5. / 16.);
                    assert_eq!(poses[1].centre[a], 0.5 - f64::from(normal[a]) * 0.5);
                    for p in poses {
                        assert_eq!(p.centre[b], 0.5 + f64::from(edge[b]) * 0.275);
                        assert_eq!(p.centre[1], 0.905);
                    }
                }
            }
        }
    }

    #[test]
    fn hinges_and_chest_seams() {
        let closed = placements(
            "minecraft:oak_door[facing=north,hinge=left,open=false]",
            NORTH,
            &[[0., 0., 0.8125, 1., 1., 1.]],
        );
        assert_eq!(closed.len(), 2);
        assert!(closed[0].centre[0] > 0.7);
        assert_eq!(closed[0].centre[2], 0.8125);
        assert_eq!(closed[1].centre[2], 1.);
        let open = placements(
            "minecraft:oak_door[facing=north,hinge=left,open=true]",
            NORTH,
            &[[0., 0., 0., 0.1875, 1., 1.]],
        );
        assert!(open[0].centre[2] < 0.3);
        assert_eq!(open[0].centre[0], 0.1875);
        assert_eq!(open[0].light_at([0; 3]), [0; 3]);
        assert_eq!(open[1].light_at([0; 3]), [-1, 0, 0]);
        let left = placements("minecraft:chest[facing=north,type=left]", [0; 3], &[]);
        let right = placements("minecraft:chest[facing=north,type=right]", [0; 3], &[]);
        assert_eq!(left[0].centre[0], 1.);
        assert_eq!(right[0].centre[0], 0.);
    }
}
