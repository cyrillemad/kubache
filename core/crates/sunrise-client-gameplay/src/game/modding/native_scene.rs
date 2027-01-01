//! A few blocks drawn in a screen as a small scene seen from an angle: what
//! Create's Ponder shows its machines in (docs/native-mods.md, "Scenes in
//! screens"). The blocks' models and their mod block entities' drawing are
//! projected into the GUI with their own depth, as the smithing screen draws
//! its armour stand.
use super::native_block_entity_draw::BlockEntityDraw;
use crate::game::ClientGame;
use glam::{Mat4, Vec3};
use mod_api::{BlockEntityDataView, SceneView};
use sunrise_client::{block_entity_render::diffuse_lights, gfx, hud::HudBatch, mesher::Vertex};
use sunrise_items::blocks::RenderShape;
use sunrise_world::level::data::state_flags;
/// Prepared scene data. Entity fields remain borrowed for the duration of the draw.
pub struct SceneBlock<'a> {
    pub pos: [i32; 3],
    pub state: sunrise_world::registry::BlockStateId,
    pub entity: Option<&'a mod_api::SceneBlockEntity>,
}

/// A prepared [`mod_api::SceneSection`].
pub struct SceneSection<'a> {
    pub blocks: Vec<SceneBlock<'a>>,
    transform: Mat4,
    brightness: f32,
}

impl<'a> SceneSection<'a> {
    /// `blocks` placed by the row-major 3x4 `t`.
    pub fn new(blocks: Vec<SceneBlock<'a>>, t: [[f32; 4]; 3], brightness: f32) -> Self {
        Self {
            blocks,
            transform: section_matrix(t),
            brightness: brightness.max(0.0),
        }
    }
}

/// What a scene draws beside its entities and particles.
#[derive(Clone, Copy)]
pub struct SceneParts<'a> {
    pub blocks: &'a [SceneBlock<'a>],
    pub sections: &'a [SceneSection<'a>],
    pub faces: &'a [mod_api::SceneFace],
}

/// The matrix of a row-major 3x4 transform.
fn section_matrix(t: [[f32; 4]; 3]) -> Mat4 {
    Mat4::from_cols_array_2d(&[t[0], t[1], t[2], [0.0, 0.0, 0.0, 1.0]]).transpose()
}

/// Places a section's `quads` by `m` and darkens them by `brightness`. They keep the shade of
/// the side they had in the section, as a baked structure's blocks do.
fn place_section(quads: &mut [SceneQuad], m: Mat4, brightness: f32) {
    for q in quads {
        q.corners = q.corners.map(|c| m.transform_point3(c));
        q.normal = m.transform_vector3(q.normal).normalize_or_zero();
        q.color = q.color.map(|c| shaded(c, brightness));
    }
}

/// Where the solid ones of `blocks` stand. Only these are asked: a section culls
/// against its own blocks, never against another section that may move away from it.
fn solid_among(
    blocks: &[SceneBlock<'_>],
    is_solid: impl Fn(sunrise_world::registry::BlockStateId) -> bool,
) -> std::collections::HashSet<[i32; 3]> {
    blocks
        .iter()
        .filter(|b| is_solid(b.state))
        .map(|b| b.pos)
        .collect()
}

/// `face` as a quad, its sprite found as u0, v0, u1, v1; None when it has no such sprite or
/// does not stay finite.
fn face_quad(
    face: &mod_api::SceneFace,
    white: [f32; 2],
    sprite: impl Fn(&str) -> Option<[f32; 4]>,
) -> Option<SceneQuad> {
    let mut numbers = face
        .corners
        .iter()
        .flatten()
        .chain(face.uv.iter().flatten());
    if !numbers.all(|v| v.is_finite()) {
        return None;
    }
    let uv = match &face.sprite {
        None => [white; 4],
        Some(name) => {
            let [u0, v0, u1, v1] = sprite(name)?;
            face.uv
                .map(|[u, v]| [u0 + u * (u1 - u0), v0 + v * (v1 - v0)])
        }
    };
    Some(SceneQuad {
        corners: face.corners.map(Vec3::from_array),
        uv,
        color: face.colors.map(abgr),
        normal: Vec3::ZERO,
        cull: false,
    })
}

/// ARGB as the batch takes colours (ABGR).
fn abgr(argb: u32) -> u32 {
    (argb & 0xFF00_FF00) | (argb >> 16 & 0xFF) | (argb & 0xFF) << 16
}

/// A quad in the scene's blocks, before it is seen: its corners, UVs in the
/// atlas, each corner's ABGR colour, and its outward normal.
pub(in crate::game) struct ProjectedQuad {
    depth: f32,
    pub(in crate::game) corners: [[f32; 3]; 4],
    pub(in crate::game) uv: [[f32; 2]; 4],
    pub(in crate::game) color: [u32; 4],
}

pub(in crate::game) struct SceneQuad {
    pub(in crate::game) corners: [Vec3; 4],
    pub(in crate::game) uv: [[f32; 2]; 4],
    pub(in crate::game) color: [u32; 4],
    pub(in crate::game) normal: Vec3,
    /// Dropped when it faces away: block model faces, and the quads a block
    /// entity marks for culling as `entity.wgsl` does (`CULL_BACK`,
    /// `SHADED_CULL_W`). Other quads draw both sides, as in the world.
    pub(in crate::game) cull: bool,
}

/// The GUI transform of `view` in the box `rect` (x0, y0, x1, y1): the view's
/// centre at the box's middle, a block `scale` pixels across. Unturned, the
/// scene is seen from the north looking south, as a player at yaw 0 sees it,
/// up the screen's up; `yaw` turns it counterclockwise seen from above, and
/// `pitch` tilts its top towards the viewer. The GUI's y runs down and its z
/// towards the viewer, so the point reflection keeps the picture unmirrored.
pub fn scene_matrix(rect: [f32; 4], view: SceneView) -> Mat4 {
    let middle = Vec3::new((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0, 0.0);
    Mat4::from_translation(middle)
        * Mat4::from_scale(Vec3::splat(-view.scale))
        * Mat4::from_rotation_x(-view.pitch.to_radians())
        * Mat4::from_rotation_y(view.yaw.to_radians())
        * Mat4::from_translation(-Vec3::from_array(view.center))
}

/// The step a model face's direction points: the model's `Direction` lists
/// its sides in the order the game's does.
fn step(direction: sunrise_assets::model::Direction) -> [i32; 3] {
    sunrise_core::geometry::Direction::ALL[direction as usize].normal()
}

/// Whether a scene block is drawn with its model: not one that its block entity draws whole, as
/// the chunk mesh leaves it out too. A turning cogwheel would stand still in the same place.
fn draws_model(shape: RenderShape, has_entity: bool) -> bool {
    shape == RenderShape::Model || !has_entity
}

/// Whether a face of the scene block at `pos` that culls toward `toward` is hidden: its
/// neighbour that way is a solid block of the scene. A neighbour past the edge of the `i32`
/// positions does not exist and is not solid, so the face is kept; the mod-supplied position
/// never overflows (#6416).
fn face_culled(pos: [i32; 3], toward: [i32; 3], solid: impl Fn([i32; 3]) -> bool) -> bool {
    let [x, y, z] = [0, 1, 2].map(|i| pos[i].checked_add(toward[i]));
    match (x, y, z) {
        (Some(x), Some(y), Some(z)) => solid([x, y, z]),
        _ => false,
    }
}

/// How bright a face is with `normal` (world space, unit), as blocks are
/// shaded: 1 for the top, 0.5 underneath, 0.8 north and south, 0.6 east and
/// west, in between for a slanted face.
pub(in crate::game::client_side) fn face_shade(normal: Vec3) -> f32 {
    let up = if normal.y > 0.0 { 1.0 } else { 0.5 };
    (normal.x * normal.x * 0.6 + normal.y * normal.y * up + normal.z * normal.z * 0.8).min(1.0)
}

/// `color` (ABGR) with its red, green and blue times `shade`.
pub(in crate::game::client_side) fn shaded(color: u32, shade: f32) -> u32 {
    let ch = |s: u32| (((color >> s & 255) as f32 * shade) as u32).min(255) << s;
    (color & 0xFF00_0000) | ch(0) | ch(8) | ch(16)
}

/// Build the read-only camera snapshot for a screen scene view (`DrawContext::draw_scene`).
pub(in crate::game::client_side) fn scene_camera(view: SceneView, partial: f32) -> mod_api::Camera {
    mod_api::Camera {
        position: view.center.map(f64::from),
        eye_height: 0.0,
        partial_tick: partial,
        yaw: view.yaw,
        pitch: view.pitch,
        roll: 0.0,
        fov_degrees: 0.0,
        near: 0.0,
        far: 0.0,
        view: sunrise_client::camera::view_matrix(view.yaw, view.pitch).to_cols_array(),
        projection: Mat4::IDENTITY.to_cols_array(),
        dimension: String::new(),
    }
}

/// Whether `scale` (GUI pixels per block) is drawable: finite and positive.
pub(in crate::game::client_side) fn valid_scale(scale: f32) -> bool {
    scale.is_finite() && scale > 0.0
}

impl ClientGame<'_> {
    /// Draws `parts`, a scene of block states at positions of its own (not
    /// the world's), into the box `rect` (x0, y0, x1, y1, GUI pixels) of a
    /// screen's `batch`, seen as `view` says: Create's Ponder scenes. Each
    /// block is drawn with its model, full bright and shaded by face, a face
    /// against a solid neighbour in the scene left out; a block with an
    /// `entity` (a mod's) is drawn by `native_block_entity_submit` as in the
    /// world too, its `spin` parts turning with the game time. What lies
    /// outside the box is cut off, and the scene has a depth of its own, so
    /// it never covers the screen's other drawing or is covered by it but in
    /// the order drawn. `extra` adds quads in the scene's coordinates before
    /// the scene is seen and sorted (a living scene's entities and particles,
    /// `native_scene_live`); a scene of blocks alone passes none. Nothing is
    /// drawn when `view.scale` isn't finite and positive or a quad seen
    /// through the view isn't finite. API 422.
    pub(in crate::game::client_side) fn draw_scene_quads(
        &self,
        batch: &mut HudBatch,
        rect: [f32; 4],
        parts: SceneParts<'_>,
        view: SceneView,
        clock: Option<(i64, f32, f64)>,
        extra: impl FnOnce(&mut Vec<SceneQuad>, &mod_api::WorldRenderView<'_>),
    ) -> Result<(), mod_api::SceneError> {
        if !self.common.native_window() {
            return Err(mod_api::SceneError::Unavailable);
        }
        if !valid_scale(view.scale) {
            return Err(mod_api::SceneError::BadView);
        }
        let (game_time, partial, animation_time) = clock.unwrap_or_else(|| {
            (
                self.common.world.game_time,
                self.common.clock.fraction() as f32,
                self.animation_time(),
            )
        });
        let camera = scene_camera(view, partial);
        let render_view = mod_api::WorldRenderView::new(
            &camera,
            None,
            partial,
            game_time,
            animation_time,
            false,
            &[],
        );
        // The Game boundary prepared every state before any drawing began.
        let mut quads = Vec::new();
        self.block_quads(batch, parts.blocks, render_view, &mut quads);
        for section in parts.sections {
            let start = quads.len();
            self.block_quads(batch, &section.blocks, render_view, &mut quads);
            place_section(&mut quads[start..], section.transform, section.brightness);
        }
        self.face_quads(parts.faces, &mut quads)?;
        extra(&mut quads, &render_view);
        let seen =
            project_quads(quads, scene_matrix(rect, view)).ok_or(mod_api::SceneError::BadView)?;
        let start = batch.vertices.len();
        for face in seen {
            batch.quad_3d_colors(face.corners, face.uv, face.color);
        }
        batch.depth_since(start, rect);
        Ok(())
    }

    /// The quads of `blocks` and of their block entities, a face against a solid one of `blocks`
    /// left out.
    fn block_quads(
        &self,
        batch: &mut HudBatch,
        blocks: &[SceneBlock<'_>],
        render_view: mod_api::WorldRenderView<'_>,
        quads: &mut Vec<SceneQuad>,
    ) {
        let solid = solid_among(blocks, |state| {
            self.common.res.behaviours().facts(state).flags & state_flags::SOLID_RENDER != 0
        });
        let grass = self.client.client_pack.item_renderer.grass_color(0.5, 1.0) as u32;
        let tables = &self.client.client_pack.context.mesh.tables;
        for block in blocks {
            let shape = self.common.res.facts().get(block.state).render_shape;
            let has_model = draws_model(shape, block.entity.is_some());
            let at = Vec3::new(
                block.pos[0] as f32,
                block.pos[1] as f32,
                block.pos[2] as f32,
            );
            let Ok(models) = self
                .client
                .client_pack
                .render
                .model_catalog
                .collect_seeded(block.state, 42)
            else {
                continue;
            };
            let models = models.iter().filter(|_| has_model);
            for face in models.flat_map(|(_, model)| &model.faces) {
                if let Some(cull) = face.quad.cull
                    && face_culled(block.pos, step(cull), |p| solid.contains(&p))
                {
                    continue;
                }
                let Some(sprite) = self
                    .client
                    .client_pack
                    .layer_names
                    .get(&face.layer)
                    .and_then(|name| self.client.gui.atlas.sprites.get(name))
                else {
                    continue;
                };
                let [nx, ny, nz] = step(face.quad.facing);
                let normal = Vec3::new(nx as f32, ny as f32, nz as f32);
                let mut color = shaded(0xFFFF_FFFF, face_shade(normal));
                if let Some(t) = tables.default_tint(block.state, face.quad.tint_index, grass) {
                    color = sunrise_client::hud_layout::multiply(
                        color,
                        sunrise_client::mobs::render::abgr(t),
                    );
                }
                quads.push(SceneQuad {
                    corners: face.quad.positions.map(|p| at + Vec3::from_array(p)),
                    uv: face.quad.uv.map(|uv| {
                        [
                            sprite.u0 + uv[0] * (sprite.u1 - sprite.u0),
                            sprite.v0 + uv[1] * (sprite.v1 - sprite.v0),
                        ]
                    }),
                    color: [color; 4],
                    normal,
                    cull: true,
                });
            }
            if let Some(entity) = block.entity {
                let entity = BlockEntityDataView::new(entity);
                let name = &*self.common.res.facts().get(block.state).name;
                let mut draw = BlockEntityDraw::posed_with_view(
                    render_view,
                    240 | 240 << 8,
                    block.pos,
                    Mat4::IDENTITY,
                    diffuse_lights(false),
                    Vec::new(),
                )
                .with_quad_budget(self.entity_quad_capacity(), 0);
                self.native_block_entity_submit(block.pos, name, block.state, entity, &mut draw);
                // Its text's new glyphs upload with this screen's batch.
                batch
                    .patches
                    .append(&mut self.client.text_patches.borrow_mut());
                let placed = draw.into_placed(at);
                let sprite = |layer: u32| {
                    let name = self.client.client_pack.layer_names.get(&layer)?;
                    let r = self.client.gui.atlas.sprites.get(name)?;
                    Some([r.u0, r.v0, r.u1, r.v1])
                };
                let placed = placed.as_chunks::<4>().0;
                quads.extend(placed.iter().filter_map(|q| entity_quad(q, sprite)));
            }
        }
    }

    /// The quads of a scene's own `faces`, refused by index when one cannot be drawn.
    fn face_quads(
        &self,
        faces: &[mod_api::SceneFace],
        quads: &mut Vec<SceneQuad>,
    ) -> Result<(), mod_api::SceneError> {
        if faces.len() > mod_api::SCENE_MAX_FACES {
            return Err(mod_api::SceneError::TooManyFaces);
        }
        let atlas = &self.client.gui.atlas;
        for (index, face) in (0u32..).zip(faces) {
            let quad = face_quad(face, atlas.white_uv(), |name| {
                let r = atlas.sprites.get(name)?;
                Some([r.u0, r.v0, r.u1, r.v1])
            });
            quads.push(quad.ok_or(mod_api::SceneError::BadFace { index })?);
        }
        Ok(())
    }
}

/// A block entity's quad `q` in a scene, or None when it cannot be drawn in a screen.
fn entity_quad(q: &[Vertex; 4], sprite: impl Fn(u32) -> Option<[f32; 4]>) -> Option<SceneQuad> {
    let corners = q.each_ref().map(|v| Vec3::from_array(v.pos));
    let [nx, ny, nz, w] = q[0].normal;
    let mut normal = (corners[1] - corners[0])
        .cross(corners[2] - corners[0])
        .normalize_or_zero();
    if normal == Vec3::ZERO {
        normal = Vec3::new(f32::from(nx), f32::from(ny), f32::from(nz)).normalize_or_zero();
    }
    if q[0].layer & 0xFFFF == gfx::FLUID_OVERLAY {
        // `fluid_box`: the texture array's layer beside the glint's, UVs within that sprite,
        // and no shade.
        let [u0, v0, u1, v1] = sprite(q[0].glint_uv[0] as u32)?;
        return Some(SceneQuad {
            corners,
            uv: q
                .each_ref()
                .map(|v| [u0 + v.uv[0] * (u1 - u0), v0 + v.uv[1] * (v1 - v0)]),
            color: [q[0].color; 4],
            normal,
            cull: false,
        });
    }
    if gfx::is_native_terrain(q[0].layer) {
        // `terrain_model`: the texture array's layer above the overlay, UVs within that sprite,
        // and a float normal, z in the bytes and x, y beside the glint's, zero when unshaded.
        let [u0, v0, u1, v1] = sprite(q[0].layer >> 16)?;
        let z = f32::from_ne_bytes(q[0].normal.map(|b| b as u8));
        let [x, y] = q[0].glint_uv;
        let color = if [x, y, z] == [0.0; 3] {
            q[0].color
        } else {
            shaded(q[0].color, face_shade(normal))
        };
        return Some(SceneQuad {
            corners,
            uv: q
                .each_ref()
                .map(|v| [u0 + v.uv[0] * (u1 - u0), v0 + v.uv[1] * (v1 - v0)]),
            color: [color; 4],
            normal,
            cull: true,
        });
    }
    // `entity.wgsl`: |w| >= 0.5 is shaded by the normal; smaller
    // keeps the colour baked in (quads, cubes, items, text).
    let unbaked = w.unsigned_abs() >= 64;
    Some(SceneQuad {
        corners,
        uv: q.each_ref().map(|v| v.uv),
        color: [if unbaked {
            shaded(q[0].color, face_shade(normal))
        } else {
            q[0].color
        }; 4],
        normal,
        cull: sunrise_client_render::mesher::culls_back_faces(w),
    })
}

/// `quads` seen through `m`: the faces turned away dropped (those that cull), the opaque of the
/// rest before those whose colour lets others show through, each far to near. None when a quad does not stay finite:
/// a mod's view or position may overflow, and nothing may be drawn then.
pub(in crate::game::client_side) fn project_quads(
    quads: Vec<SceneQuad>,
    m: Mat4,
) -> Option<Vec<ProjectedQuad>> {
    let mut seen: Vec<ProjectedQuad> = quads
        .into_iter()
        .filter(|q| !q.cull || m.transform_vector3(q.normal).z > 0.0)
        .map(|q| {
            let p = q.corners.map(|c| m.transform_point3(c));
            let depth = p.iter().map(|v| v.z).sum::<f32>() / 4.0;
            ProjectedQuad {
                depth,
                corners: p.map(|v| v.to_array()),
                uv: q.uv,
                color: q.color,
            }
        })
        .collect();
    let finite = |q: &ProjectedQuad| {
        q.depth.is_finite() && q.corners.iter().flatten().all(|v| v.is_finite())
    };
    if !seen.iter().all(finite) {
        return None;
    }
    let shows_through = |q: &ProjectedQuad| q.color.iter().any(|c| c >> 24 != 0xFF);
    seen.sort_by(|a, b| {
        let opaque_first = shows_through(a).cmp(&shows_through(b));
        opaque_first.then(a.depth.total_cmp(&b.depth))
    });
    Some(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_block_entity_draws_whole_has_no_still_model_beside_it() {
        assert!(!draws_model(RenderShape::Animated, true));
        assert!(draws_model(RenderShape::Model, true), "a clutch's casing");
        assert!(
            draws_model(RenderShape::Animated, false),
            "nothing else draws it"
        );
    }

    /// Two sections whose blocks touch both keep the faces between them: one may move away.
    #[test]
    fn sections_cull_only_against_their_own_blocks() {
        let block = |x| SceneBlock {
            pos: [x, 0, 0],
            state: sunrise_world::registry::BlockStateId(0),
            entity: None,
        };
        let hidden = |blocks: &[SceneBlock<'_>]| {
            let solid = solid_among(blocks, |_| true);
            face_culled([0, 0, 0], [1, 0, 0], |p| solid.contains(&p))
        };
        assert!(hidden(&[block(0), block(1)]), "one section");
        assert!(!hidden(&[block(0)]), "its neighbour is another section's");
        assert!(solid_among(&[block(1)], |_| false).is_empty());
    }

    #[test]
    fn a_face_keeps_a_colour_per_corner() {
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        let colors = [0x6600_0000, 0xFF11_2233, 0, 0xFFFF_FFFF];
        let none = |_: &str| None;
        let flat = mod_api::SceneFace::flat(corners, colors);
        let quad = face_quad(&flat, [0.5, 0.25], none).unwrap();
        assert_eq!(quad.color, [0x6600_0000, 0xFF33_2211, 0, 0xFFFF_FFFF]);
        assert_eq!(quad.uv, [[0.5, 0.25]; 4]);

        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.5]];
        let mut water = mod_api::SceneFace::textured(corners, colors, "block/w".into(), uv);
        assert!(
            face_quad(&water, [0.0; 2], none).is_none(),
            "no such sprite"
        );
        let quad = face_quad(&water, [0.0; 2], |_| Some([0.2, 0.4, 0.6, 0.8])).unwrap();
        for (got, want) in quad
            .uv
            .iter()
            .flatten()
            .zip([0.2, 0.4, 0.6, 0.4, 0.6, 0.8, 0.2, 0.6])
        {
            assert!((got - want).abs() < 1e-6, "{got} is not {want}");
        }
        water.corners[0][0] = f32::NAN;
        assert!(face_quad(&water, [0.0; 2], |_| Some([0.0; 4])).is_none());
    }

    /// #6416: a block at either `i32` edge keeps the face that culls past the edge, with no
    /// overflow, though every position there would be solid; inside, a solid neighbour hides it.
    #[test]
    fn a_face_culled_past_the_i32_edge_is_kept() {
        let all_solid = |_: [i32; 3]| true;
        for (pos, toward) in [
            ([i32::MAX, 0, 0], [1, 0, 0]),
            ([0, i32::MIN, 0], [0, -1, 0]),
            ([0, 0, i32::MAX], [0, 0, 1]),
        ] {
            assert!(
                !face_culled(pos, toward, all_solid),
                "{pos:?} toward {toward:?}"
            );
        }
        assert!(face_culled([i32::MAX, 0, 0], [-1, 0, 0], all_solid));
        let only = |at: [i32; 3]| at == [1, 2, 3];
        assert!(face_culled([0, 2, 3], [1, 0, 0], only));
        assert!(!face_culled([0, 2, 3], [-1, 0, 0], only));
    }

    fn view(yaw: f32, pitch: f32) -> SceneView {
        SceneView::new([0.5, 0.5, 0.5], yaw, pitch, 20.0)
    }

    /// Unturned, the scene is seen from the north as a player at yaw 0 sees
    /// it: the centre in the box's middle, up up the screen, east to the
    /// viewer's left, south away and its north face towards the viewer.
    #[test]
    fn an_unturned_scene_is_seen_from_the_north() {
        let m = scene_matrix([0.0, 0.0, 100.0, 60.0], view(0.0, 0.0));
        let at = |p: [f32; 3]| m.transform_point3(Vec3::from_array(p));
        assert_eq!(at([0.5, 0.5, 0.5]), Vec3::new(50.0, 30.0, 0.0));
        assert!(at([0.5, 1.5, 0.5]).y < 30.0, "up is up the screen");
        assert!(at([1.5, 0.5, 0.5]).x < 50.0, "east is on the left");
        assert!(at([0.5, 0.5, 1.5]).z < 0.0, "south is away");
        assert!(
            m.transform_vector3(Vec3::NEG_Z).z > 0.0,
            "the north face is seen"
        );
        assert!(
            m.transform_vector3(Vec3::Y).z.abs() < 1e-5,
            "the top is edge on"
        );
    }

    /// A tilt shows the top and hides the bottom; a quarter turn brings the
    /// east face round to the viewer (counterclockwise seen from above: east
    /// goes to the north, the side the viewer is on).
    #[test]
    fn pitch_shows_the_top_and_yaw_turns_the_scene() {
        let tilted = scene_matrix([0.0, 0.0, 100.0, 100.0], view(0.0, 30.0));
        assert!(tilted.transform_vector3(Vec3::Y).z > 0.0);
        assert!(tilted.transform_vector3(Vec3::NEG_Y).z < 0.0);
        let turned = scene_matrix([0.0, 0.0, 100.0, 100.0], view(90.0, 0.0));
        assert!(turned.transform_vector3(Vec3::X).z > 0.99);
    }

    fn quad(z: f32, color: u32, normal: Vec3, cull: bool) -> SceneQuad {
        SceneQuad {
            corners: [Vec3::new(0.0, 0.0, z); 4],
            uv: [[0.0; 2]; 4],
            color: [color; 4],
            normal,
            cull,
        }
    }

    /// Faces turned away are dropped when they cull, the rest come far to near, and quads at one
    /// depth keep the order they came in.
    #[test]
    fn project_quads_drops_back_faces_and_sorts_far_to_near_stably() {
        let towards = Vec3::Z; // faces the viewer under the identity
        let away = Vec3::NEG_Z;
        let quads = vec![
            quad(5.0, 1, towards, true),
            quad(9.0, 2, towards, true),
            quad(5.0, 3, towards, true),
            quad(1.0, 4, away, true),
            quad(2.0, 5, away, false),
        ];
        let seen = project_quads(quads, Mat4::IDENTITY).unwrap();
        // Depth is z: the smaller z is farther. Culled quad 4 is gone; 5 does not cull.
        let colors: Vec<_> = seen.iter().map(|q| q.color[0]).collect();
        assert_eq!(colors, [5, 1, 3, 2]);
    }

    /// A wide glow just before a wall of blocks has its middle farther than the near ones: drawn
    /// before them its depth would cut them out.
    #[test]
    fn project_quads_draws_what_shows_through_over_the_opaque() {
        let quads = vec![
            quad(5.0, 0x1000_0001, Vec3::Z, false),
            quad(3.0, 0x1000_0002, Vec3::Z, false),
            quad(9.0, 0xFF00_0003, Vec3::Z, false),
            quad(1.0, 0xFF00_0004, Vec3::Z, false),
        ];
        let seen = project_quads(quads, Mat4::IDENTITY).unwrap();
        let order: Vec<_> = seen.iter().map(|q| q.color[0] & 0xFF).collect();
        assert_eq!(order, [4, 3, 2, 1]);
    }

    #[test]
    fn project_quads_refuses_a_quad_that_does_not_stay_finite() {
        let mut turned = Mat4::IDENTITY;
        turned.x_axis.x = f32::MAX;
        let quads = vec![quad(0.0, 1, Vec3::Z, false), {
            let mut far = quad(0.0, 2, Vec3::Z, false);
            far.corners[0].x = f32::MAX;
            far
        }];
        assert!(project_quads(quads, turned).is_none());
    }

    /// A section's quads go where its transform puts them, their normals turn with them and
    /// their colour darkens without touching the alpha.
    #[test]
    fn a_section_moves_turns_and_darkens_its_quads() {
        // A quarter turn about y (x to -z), then half a block up.
        let t = [
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 0.5],
            [-1.0, 0.0, 0.0, 0.0],
        ];
        let mut quads = vec![quad(0.0, 0x80FF_8040, Vec3::X, true)];
        quads[0].corners[1] = Vec3::new(1.0, 0.0, 0.0);
        place_section(&mut quads, section_matrix(t), 0.5);
        assert_eq!(quads[0].corners[0], Vec3::new(0.0, 0.5, 0.0));
        assert_eq!(quads[0].corners[1], Vec3::new(0.0, 0.5, -1.0));
        assert_eq!(quads[0].normal, Vec3::NEG_Z);
        assert_eq!(quads[0].color, [0x807F_4020; 4]);
    }

    /// A face of `terrain_model` names a block sprite and a place in it; the screen draws from
    /// one atlas: a belt's texture came out of any part of it.
    #[test]
    fn a_terrain_model_s_face_takes_its_sprite_s_place_in_the_atlas() {
        let face = |overlay: u32, x: f32| {
            let at = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
            at.map(|[z, y]| Vertex {
                pos: [0.0, y, z],
                uv: [z, y * 0.5],
                layer: overlay | 7 << 16,
                color: 0xFFFF_FFFF,
                light: 0,
                // Terrain's float normal: x and y beside the glint's, z in the normal's bytes.
                normal: [0; 4],
                glint_uv: [x, 0.0],
            })
        };
        let atlas = |layer| (layer == 7).then_some([0.25, 0.5, 0.5, 0.75]);
        let q = entity_quad(&face(gfx::TERRAIN_MODEL_SOLID_OVERLAY, -1.0), atlas).unwrap();
        assert_eq!(q.uv, [[0.25, 0.5], [0.25, 0.625], [0.5, 0.625], [0.5, 0.5]]);
        assert_eq!(q.color[0], shaded(0xFFFF_FFFF, 0.6), "shaded as a side is");
        assert!(q.cull);
        // An unshaded face, and a translucent one, have their colour as it is.
        for (overlay, x) in [
            (gfx::TERRAIN_MODEL_CUTOUT_OVERLAY, 0.0),
            (gfx::TERRAIN_MODEL_TRANSLUCENT_OVERLAY, 0.0),
        ] {
            let q = entity_quad(&face(overlay, x), atlas).unwrap();
            assert_eq!(q.color[0], 0xFFFF_FFFF);
        }
        let gone = |_| None;
        assert!(entity_quad(&face(gfx::TERRAIN_MODEL_SOLID_OVERLAY, -1.0), gone).is_none());
    }

    /// A `fluid_box` names its still sprite beside the glint's: a tank's lava in a scene showed
    /// whatever lay at the atlas's start.
    #[test]
    fn a_fluid_s_face_takes_its_sprite_s_place_in_the_atlas() {
        let at = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        let face = at.map(|[z, y]| Vertex {
            pos: [0.0, y, z],
            uv: [z, y * 0.5],
            layer: gfx::FLUID_OVERLAY,
            color: 0xFFE4_763F,
            light: 0,
            normal: [0; 4],
            glint_uv: [7.0, 0.0],
        });
        let atlas = |layer| (layer == 7).then_some([0.25, 0.5, 0.5, 0.75]);
        let q = entity_quad(&face, atlas).unwrap();
        assert_eq!(q.uv, [[0.25, 0.5], [0.25, 0.625], [0.5, 0.625], [0.5, 0.5]]);
        assert_eq!(q.color, [0xFFE4_763F; 4], "its tint, unshaded");
        assert!(entity_quad(&face, |_| None).is_none());
    }

    #[test]
    fn argb_becomes_the_batch_s_abgr() {
        assert_eq!(abgr(0x8011_2233), 0x8033_2211);
    }

    #[test]
    fn faces_are_shaded_as_blocks_are() {
        assert_eq!(face_shade(Vec3::Y), 1.0);
        assert_eq!(face_shade(Vec3::NEG_Y), 0.5);
        assert!((face_shade(Vec3::Z) - 0.8).abs() < 1e-6);
        assert!((face_shade(Vec3::X) - 0.6).abs() < 1e-6);
        assert_eq!(shaded(0xFF80_4020, 0.5), 0xFF40_2010);
    }

    #[test]
    fn valid_scale_accepts_only_finite_positive_values() {
        for ok in [f32::MIN_POSITIVE, 0.5, 20.0, f32::MAX] {
            assert!(valid_scale(ok), "expected valid scale: {ok}");
        }
        for bad in [0.0, -0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(!valid_scale(bad), "expected invalid scale: {bad}");
        }
    }
}
