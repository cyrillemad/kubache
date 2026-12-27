//! Static GUI items baked once into a picture of their slot.
//!
//! A static item ([`DrawnKey`]: no glint, no special model, no animation) draws the same HUD
//! triangles wherever it stands, moved by its position. A 3D block model is thousands of them
//! (faces split by the depth sort, clipped to the slot), and the drawn-vertex cache still copies,
//! uploads and draws them all every frame. Here they are rasterized once, as the HUD pipeline
//! would draw them, into a `16 * gui_scale` square picture (vanilla's `GuiItemAtlas` draws each
//! item into a slot of a texture the same way); the slot then draws one textured quad.
//!
//! Exactness: the triangles are drawn far to near with `BlendState::ALPHA_BLENDING`, and "over"
//! is associative, so one picture of their premultiplied sum drawn over the background gives the
//! same colour as the triangles drawn one by one, to the rounding of translucent texels. The
//! raster follows the GPU's: vertices snapped to 1/256 pixel, samples at pixel centres, the
//! top-left rule, nearest texels at level 0 (the HUD sampler), `fs_main`'s cutoffs.
//!
//! Not baked (drawn as before): items off the pixel grid (a carried stack under the mouse), a
//! fractional GUI scale, oversized items, items sampling an animated sprite (the CPU copy of the
//! atlas holds one frame of it), and anything that needs the lightmap or another texture.
//! `SUNRISE_GUI_ITEM_BAKE=off` turns baking off.
use super::*;
use crate::hud::{HudAtlas, HudVertex, pictures::Picture};

/// Baked pictures kept before the cache starts over.
const BAKED_LIMIT: usize = 4096;
/// GUI frames without a bake after which the atlas's CPU copy is let go.
const ATLAS_IDLE_FRAMES: u32 = 600;

pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("SUNRISE_GUI_ITEM_BAKE").is_ok_and(|v| v.eq_ignore_ascii_case("off"))
    })
}

/// The atlas as the baker samples it: its pixels and the rects of its animated sprites.
struct AtlasCopy {
    revision: u64,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    animated: Vec<[f32; 4]>,
}

#[derive(Default)]
pub(crate) struct GuiBakes {
    /// By the item's drawn key at the origin and the atlas revision: its picture, or none for an
    /// item that cannot be baked.
    icons: FxHashMap<(DrawnKey, u64), Option<Arc<Picture>>>,
    atlas: Option<AtlasCopy>,
    idle_frames: u32,
    baked_this_frame: bool,
}

impl GuiBakes {
    pub(crate) fn end_frame(&mut self) {
        if std::mem::take(&mut self.baked_this_frame) {
            self.idle_frames = 0;
        } else if self.atlas.is_some() {
            self.idle_frames += 1;
            if self.idle_frames > ATLAS_IDLE_FRAMES {
                self.atlas = None;
            }
        }
    }

    fn atlas(&mut self, atlas: &HudAtlas) -> &AtlasCopy {
        if self.atlas.as_ref().is_none_or(|a| a.revision != atlas.revision) {
            if self
                .atlas
                .as_ref()
                .is_some_and(|a| a.revision != atlas.revision)
            {
                self.icons.clear();
            }
            self.atlas = Some(AtlasCopy {
                revision: atlas.revision,
                width: atlas.width,
                height: atlas.height,
                pixels: atlas.pixels().into_owned(),
                animated: atlas
                    .sprite_animations
                    .iter()
                    .map(|(r, _)| [r.u0, r.v0, r.u1, r.v1])
                    .collect(),
            });
        }
        self.atlas.as_ref().expect("set above")
    }
}

/// Draw `state` at `x, y` as its baked picture, baking it first if need be. False when it is
/// not baked: the caller draws it as before.
pub(super) fn draw(
    state: &ItemRenderState,
    env: &GuiItemEnv<'_>,
    batch: &mut HudBatch,
    [x, y]: [f32; 2],
    frame: GlintFrame,
    slot: Option<(u32, u32)>,
) -> bool {
    let Some(atlas) = env.atlas else {
        return false;
    };
    if state.oversized_in_gui || !enabled() {
        return false;
    }
    let scale = batch.scale.max(1.0);
    let on_grid = |v: f32| (v * scale).fract() == 0.0;
    if scale.fract() != 0.0 || !on_grid(x) || !on_grid(y) || scale > 16.0 {
        return false;
    }
    let Some(key) = DrawnKey::of(state, env.renderer, env.sprites, 0.0, 0.0, None, scale) else {
        return false;
    };
    let key = (key, atlas.revision);
    let mut bakes = env
        .renderer
        .gui_bakes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let picture = match bakes.icons.get(&key) {
        Some(picture) => picture.clone(),
        None => {
            let mut scratch = HudBatch::scratch([1, 1]);
            scratch.scale = scale;
            draw_now(
                state,
                env.renderer,
                env.sprites,
                env.host,
                &mut scratch,
                0.0,
                0.0,
                frame,
                None,
                slot,
            );
            let side = 16 * scale as u32;
            let picture = (scratch.blends.is_empty() && scratch.pictures.is_empty())
                .then(|| rasterize(&scratch.vertices, scale, side, bakes.atlas(atlas)))
                .flatten()
                .map(|pixels| Picture::from_rgba(side, side, pixels));
            if bakes.icons.len() >= BAKED_LIMIT {
                bakes.icons.clear();
            }
            bakes.icons.insert(key, picture.clone());
            bakes.baked_this_frame = true;
            picture
        }
    };
    drop(bakes);
    let Some(picture) = picture else {
        return false;
    };
    batch.picture_of(&picture, [x, y, 16.0, 16.0], u32::MAX);
    true
}

/// `vertices` (a triangle list in GUI pixels, the slot at the origin) drawn as `fs_main` and
/// `ALPHA_BLENDING` would draw them into a transparent `side` square at `scale` pixels per GUI
/// pixel, as straight-alpha RGBA8. None when a vertex needs what a picture cannot hold.
fn rasterize(vertices: &[HudVertex], scale: f32, side: u32, atlas: &AtlasCopy) -> Option<Vec<u8>> {
    const SNAP: f64 = 256.0;
    if vertices.len() % 3 != 0 || atlas.pixels.len() != (atlas.width * atlas.height * 4) as usize
    {
        return None;
    }
    // Premultiplied RGBA.
    let mut canvas = vec![[0.0f32; 4]; (side * side) as usize];
    for tri in vertices.chunks_exact(3) {
        // The lightmap and the glint read textures a picture does not hold.
        if tri
            .iter()
            .any(|v| v.light & 0x0100_0000 != 0 || v.uv[0] >= 2.0 || v.text != 0)
        {
            return None;
        }
        let (u_lo, u_hi) = min_max(tri.iter().map(|v| v.uv[0]));
        let (v_lo, v_hi) = min_max(tri.iter().map(|v| v.uv[1]));
        if atlas
            .animated
            .iter()
            .any(|r| u_lo < r[2] && u_hi > r[0] && v_lo < r[3] && v_hi > r[1])
        {
            return None;
        }
        let snap = |v: &HudVertex| {
            [
                (f64::from(v.pos[0]) * f64::from(scale) * SNAP).round() as i64,
                (f64::from(v.pos[1]) * f64::from(scale) * SNAP).round() as i64,
            ]
        };
        let mut p = [snap(&tri[0]), snap(&tri[1]), snap(&tri[2])];
        let mut t = [&tri[0], &tri[1], &tri[2]];
        let edge = |a: [i64; 2], b: [i64; 2], q: [i64; 2]| {
            (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])
        };
        let mut area = edge(p[0], p[1], p[2]);
        if area == 0 {
            continue;
        }
        if area < 0 {
            p.swap(1, 2);
            t.swap(1, 2);
            area = -area;
        }
        // An edge a -> b with the inside where `edge` is positive (y down) is a top edge when
        // flat with the inside below, a left edge when it goes up.
        let top_left = |a: [i64; 2], b: [i64; 2]| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            (dy == 0 && dx > 0) || dy < 0
        };
        let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
        let bias = edges.map(|(a, b)| i64::from(!top_left(a, b)));
        let s = SNAP as i64;
        let lo = |axis: usize| {
            let m = p.iter().map(|q| q[axis]).min().unwrap_or(0);
            ((m - s / 2).div_euclid(s)).max(0)
        };
        let hi = |axis: usize| {
            let m = p.iter().map(|q| q[axis]).max().unwrap_or(0);
            ((m - s / 2).div_euclid(s) + 1).min(i64::from(side) - 1)
        };
        let colors = t.map(|v| v.color.to_le_bytes().map(|c| f32::from(c) / 255.0));
        let cutoff = if tri[0].light & 0x0200_0000 != 0 {
            0.1
        } else {
            0.004
        };
        for py in lo(1)..=hi(1) {
            for px in lo(0)..=hi(0) {
                let q = [px * s + s / 2, py * s + s / 2];
                let w = edges.map(|(a, b)| edge(a, b, q));
                if (0..3).any(|i| w[i] < bias[i]) {
                    continue;
                }
                let l = w.map(|w| w as f64 / area as f64);
                let uv = |k: usize| l[0] * f64::from(t[0].uv[k]) + l[1] * f64::from(t[1].uv[k])
                    + l[2] * f64::from(t[2].uv[k]);
                let texel = |coord: f64, size: u32| {
                    ((coord * f64::from(size)).floor() as i64).rem_euclid(i64::from(size)) as usize
                };
                let (tx, ty) = (texel(uv(0), atlas.width), texel(uv(1), atlas.height));
                let at = (ty * atlas.width as usize + tx) * 4;
                let tex = &atlas.pixels[at..at + 4];
                let src: [f32; 4] = std::array::from_fn(|c| {
                    let vc = l[0] as f32 * colors[0][c]
                        + l[1] as f32 * colors[1][c]
                        + l[2] as f32 * colors[2][c];
                    f32::from(tex[c]) / 255.0 * vc
                });
                if src[3] < cutoff {
                    continue;
                }
                let dst = &mut canvas[(py as u32 * side + px as u32) as usize];
                for c in 0..3 {
                    dst[c] = src[c] * src[3] + dst[c] * (1.0 - src[3]);
                }
                dst[3] = src[3] + dst[3] * (1.0 - src[3]);
            }
        }
    }
    let mut out = Vec::with_capacity(canvas.len() * 4);
    for [r, g, b, a] in canvas {
        if a <= 0.0 {
            out.extend_from_slice(&[0; 4]);
            continue;
        }
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        out.extend_from_slice(&[byte(r / a), byte(g / a), byte(b / a), byte(a)]);
    }
    Some(out)
}

fn min_max(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas(width: u32, height: u32, pixels: Vec<u8>) -> AtlasCopy {
        AtlasCopy {
            revision: 1,
            width,
            height,
            pixels,
            animated: Vec::new(),
        }
    }

    fn quad(batch: &mut HudBatch, rect: [f32; 4], uv: [f32; 4], color: u32) {
        let [x0, y0, x1, y1] = rect;
        let [u0, v0, u1, v1] = uv;
        batch.quad(
            [[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            color,
        );
    }

    #[test]
    fn a_slot_wide_quad_samples_each_texel_once_per_pixel_block() {
        // A 2x2 atlas: red, green / blue, white; the quad covers the slot at scale 2.
        let tex = vec![
            255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let mut batch = HudBatch::scratch([64, 64]);
        quad(&mut batch, [0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 1.0, 1.0], u32::MAX);
        let out = rasterize(&batch.vertices, 2.0, 32, &atlas(2, 2, tex)).unwrap();
        let px = |x: usize, y: usize| &out[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(px(0, 0), [255, 0, 0, 255]);
        assert_eq!(px(15, 15), [255, 0, 0, 255]);
        assert_eq!(px(16, 0), [0, 255, 0, 255]);
        assert_eq!(px(0, 16), [0, 0, 255, 255]);
        assert_eq!(px(31, 31), [255, 255, 255, 255]);
    }

    #[test]
    fn shared_edges_cover_every_pixel_exactly_once() {
        // Two half-alpha triangles of one quad: a pixel drawn twice would come out darker.
        let tex = vec![255, 255, 255, 128];
        let mut batch = HudBatch::scratch([64, 64]);
        quad(&mut batch, [0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 1.0, 1.0], u32::MAX);
        let out = rasterize(&batch.vertices, 3.0, 48, &atlas(1, 1, tex)).unwrap();
        assert!(out.chunks_exact(4).all(|p| p == [255, 255, 255, 128]));
    }

    #[test]
    fn later_triangles_go_over_earlier_ones_and_tint() {
        let tex = vec![255, 255, 255, 255];
        let mut batch = HudBatch::scratch([64, 64]);
        quad(&mut batch, [0.0, 0.0, 16.0, 16.0], [0.0; 4], crate::hud::rgba(255, 0, 0, 255));
        quad(&mut batch, [4.0, 4.0, 8.0, 8.0], [0.0; 4], crate::hud::rgba(0, 0, 255, 128));
        let out = rasterize(&batch.vertices, 1.0, 16, &atlas(1, 1, tex)).unwrap();
        let px = |x: usize, y: usize| &out[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4];
        assert_eq!(px(0, 0), [255, 0, 0, 255]);
        // 128/255 blue over red.
        assert_eq!(px(5, 5), [127, 0, 128, 255]);
        assert_eq!(px(8, 8), [255, 0, 0, 255], "the right and bottom edges are left out");
    }

    #[test]
    fn texels_under_the_cutoff_are_discarded() {
        let tex = vec![255, 0, 0, 0];
        let mut batch = HudBatch::scratch([64, 64]);
        quad(&mut batch, [0.0, 0.0, 16.0, 16.0], [0.0; 4], u32::MAX);
        let out = rasterize(&batch.vertices, 1.0, 16, &atlas(1, 1, tex)).unwrap();
        assert!(out.iter().all(|&b| b == 0));
    }

    #[test]
    fn animated_sprites_and_the_lightmap_are_not_baked() {
        let tex = vec![255; 16];
        let mut batch = HudBatch::scratch([64, 64]);
        quad(&mut batch, [0.0, 0.0, 16.0, 16.0], [0.5, 0.5, 1.0, 1.0], u32::MAX);
        let mut animated = atlas(2, 2, tex.clone());
        animated.animated.push([0.5, 0.5, 1.0, 1.0]);
        assert!(rasterize(&batch.vertices, 1.0, 16, &animated).is_none());
        let mut other = animated;
        other.animated = vec![[0.0, 0.0, 0.5, 0.5]];
        assert!(rasterize(&batch.vertices, 1.0, 16, &other).is_some());

        let mut lit = HudBatch::scratch([64, 64]);
        lit.quad_lit(
            [[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]],
            [[0.0, 0.0]; 4],
            u32::MAX,
            0x0100_0000,
        );
        assert!(rasterize(&lit.vertices, 1.0, 16, &atlas(2, 2, tex)).is_none());
    }
}
