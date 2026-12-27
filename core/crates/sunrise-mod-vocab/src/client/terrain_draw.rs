//! Standalone models drawn with the terrain's own materials by block entity, mob and player
//! submit hooks ([`BlockEntityDrawContext::terrain_model`](crate::BlockEntityDrawContext::terrain_model)).

/// Which terrain material a [`TerrainModelOptions`] draw uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[derive(sunrise_mod_api_macros::Wire)]
pub enum TerrainMaterial {
    /// Each quad's own: solid, `cutout` or `cutout_mipped` as its model's `render_type` names
    /// it, and a translucent quad in the sorted translucent material (vanilla's
    /// `translucent_moving_block`). Quads with a render type the game doesn't know are skipped
    /// individually.
    #[default]
    Model,
    /// Opaque, with no alpha test.
    Solid,
    /// Texels under alpha 0.1 discarded.
    Cutout,
    /// Texels under alpha 0.5 discarded.
    CutoutMipped,
}

/// How a [`TerrainModelOptions`] draw shades faces by their direction. Light never changes it:
/// a full-bright model stays shaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[derive(sunrise_mod_api_macros::Wire)]
pub enum TerrainShade {
    /// Each quad's own `shade` flag, as its model bakes it.
    #[default]
    Model,
    /// No directional shading.
    Off,
    /// Every quad shaded by the level's two entity light directions.
    Entity,
}

// no wire: borrowed call-scoped view; transport uses owned snapshots rather than serializing references.
/// Faces textured by `source_sprite` drawn with `target_sprite` instead, their unit UVs
/// multiplied by `scale` then moved by `offset`: a belt's or a scrolling screen's texture.
/// Only faces of that exact sprite change.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainUvShift<'a> {
    /// The sprite the model's faces name (`mymod:block/belt`).
    pub source_sprite: &'a str,
    /// The sprite drawn in its place (`mymod:block/belt_scroll`).
    pub target_sprite: &'a str,
    /// Multiplies each UV, in sprite units (1 is the whole sprite).
    pub scale: [f32; 2],
    /// Added to each UV after `scale`, in sprite units.
    pub offset: [f32; 2],
}

impl<'a> TerrainUvShift<'a> {
    /// Faces of `source_sprite` drawn with `target_sprite`, UVs times `scale` plus `offset`.
    #[inline]
    pub fn new(
        source_sprite: &'a str,
        target_sprite: &'a str,
        scale: [f32; 2],
        offset: [f32; 2],
    ) -> Self {
        Self {
            source_sprite,
            target_sprite,
            scale,
            offset,
        }
    }
}

/// A [`TerrainUvShift`] whose offset keeps moving: the faces drawn with the shift's
/// `target_sprite` have `fract(per_tick * t + phase) * span` added to their UVs (sprite units, on
/// top of the shift's own `offset`), where `t` is the drawing's animation time in ticks with the
/// partial tick, as [`spin`](crate::BlockEntityDrawContext::spin) turns by it. A kept drawing
/// ([`keep`](crate::BlockEntityDrawContext::keep)) keeps scrolling without being submitted again:
/// a turning belt's texture (`SuperByteBuffer.shiftUVScrolling`). Without a shift it does nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainUvScroll {
    /// Scroll cycles per tick, along u and v: one cycle moves the UVs by `span`.
    pub per_tick: [f32; 2],
    /// The cycle at time zero, along u and v.
    pub phase: [f32; 2],
    /// How far one cycle moves the UVs, in sprite units, along u and v.
    pub span: [f32; 2],
}

impl TerrainUvScroll {
    /// A scroll of `per_tick` cycles a tick from `phase`, one cycle moving the UVs by `span`.
    #[inline]
    pub fn new(per_tick: [f32; 2], phase: [f32; 2], span: [f32; 2]) -> Self {
        Self {
            per_tick,
            phase,
            span,
        }
    }
    /// The UV offset at animation time `time` (ticks with the partial tick), counted in f64 as a
    /// spin's angle is: a long session has more ticks than an f32 holds exactly.
    pub fn offset_at(&self, time: f64) -> [f32; 2] {
        std::array::from_fn(|k| {
            let cycle =
                (time * f64::from(self.per_tick[k]) + f64::from(self.phase[k])).rem_euclid(1.0);
            cycle as f32 * self.span[k]
        })
    }
}

// no wire: borrowed call-scoped view; transport uses owned snapshots rather than serializing references.
/// How [`BlockEntityDrawContext::terrain_model`](crate::BlockEntityDrawContext::terrain_model)
/// draws a model. The default is the model's own materials and shading, its baked UVs and no
/// tint.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TerrainModelOptions<'a> {
    /// The material every quad uses, or each quad's own.
    pub material: TerrainMaterial,
    /// Directional shading.
    pub shade: TerrainShade,
    /// One sprite drawn as another, with its UVs moved.
    pub uv_shift: Option<TerrainUvShift<'a>>,
    /// The shift's offset moving with time, a kept drawing scrolling on its own.
    pub uv_scroll: Option<TerrainUvScroll>,
    /// How far each face's UVs pull in towards their centre before the shift:
    /// `0.0` keeps the baked UVs. A model baked by an older `FaceBakery` passes the atlas shrink
    /// ratio it was made with; a loader that doesn't shrink keeps `0.0`.
    pub uv_shrink_ratio: f32,
    /// `0xRRGGBB` multiplied into quads with a tint index; other quads keep their colour.
    pub tint: u32,
    /// The draw colour: `0xAARRGGBB`, white (`0xFFFFFFFF`) by default. Its red, green and blue
    /// multiply every quad's vertex colour, tinted or not, after the quad's own baked colour and,
    /// on a quad with a tint index, after `tint`; its alpha multiplies every quad's alpha. White
    /// changes nothing. An alpha below `0xFF` draws the model in the translucent material, as
    /// does a translucent quad under [`TerrainMaterial::Model`].
    pub color: u32,
}

impl Default for TerrainModelOptions<'_> {
    fn default() -> Self {
        Self {
            material: TerrainMaterial::Model,
            shade: TerrainShade::Model,
            uv_shift: None,
            uv_scroll: None,
            uv_shrink_ratio: 0.0,
            tint: 0xFF_FFFF,
            color: u32::MAX,
        }
    }
}

impl<'a> TerrainModelOptions<'a> {
    /// The same options with every quad in `material`.
    #[inline]
    pub fn with_material(self, material: TerrainMaterial) -> Self {
        Self { material, ..self }
    }
    /// The same options shaded by `shade`.
    #[inline]
    pub fn with_shade(self, shade: TerrainShade) -> Self {
        Self { shade, ..self }
    }
    /// The same options with `shift` applied.
    #[inline]
    pub fn with_uv_shift(self, shift: TerrainUvShift<'a>) -> Self {
        Self {
            uv_shift: Some(shift),
            ..self
        }
    }
    /// The same options with the shift's faces scrolling by `scroll` ([`TerrainUvScroll`]).
    #[inline]
    pub fn with_uv_scroll(self, scroll: TerrainUvScroll) -> Self {
        Self {
            uv_scroll: Some(scroll),
            ..self
        }
    }
    /// The same options with UVs shrunk by `ratio`.
    #[inline]
    pub fn with_uv_shrink_ratio(self, ratio: f32) -> Self {
        Self {
            uv_shrink_ratio: ratio,
            ..self
        }
    }
    /// The same options with tinted quads multiplied by `0xRRGGBB` `tint`.
    #[inline]
    pub fn with_tint(self, tint: u32) -> Self {
        Self { tint, ..self }
    }
    /// The same options drawn in the `0xAARRGGBB` draw `color` ([`TerrainModelOptions::color`]).
    #[inline]
    pub fn with_color(self, color: u32) -> Self {
        Self { color, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::TerrainUvScroll;

    /// The offset is the fraction of cycles run, times the span: it wraps at a whole cycle, a
    /// negative speed runs it back from the top, and the phase moves its start.
    #[test]
    fn scroll_offset_wraps_by_cycle() {
        let s = TerrainUvScroll::new([0.0, 0.1], [0.0, 0.5], [1.0, 0.5]);
        let at = |t: f64| s.offset_at(t);
        assert_eq!(at(0.0), [0.0, 0.25]);
        assert!((at(2.5)[1] - 0.375).abs() < 1e-6);
        assert!((at(5.0)[1]).abs() < 1e-6, "a full cycle wraps to zero");
        let back = TerrainUvScroll::new([0.0, -0.1], [0.0; 2], [0.0, 0.5]);
        assert!((back.offset_at(2.5)[1] - 0.375).abs() < 1e-6);
        // A long session: a tick count past f32's exact integers still scrolls smoothly.
        let late = 20_000_000.0;
        assert!((s.offset_at(late + 2.5)[1] - s.offset_at(late)[1] - 0.125).abs() < 1e-4);
    }
}
