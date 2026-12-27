//! What the Ponder screen draws flat, gathered in order before it goes to the canvas: measuring
//! text needs the draw context the canvas borrows.

use crate::platform::client::hud_layout::PoseOp;
use crate::platform::{
    DrawContext, GuiBlitRegion, GuiCanvas, GuiDrawError, GuiVertex, Identifier, ItemStack, Text,
};
use create_engine::ponder::gui::{Speech, Triangle};

/// Ponder's icon sheet (`PonderGuiTextures`).
const WIDGETS: &str = "create:textures/gui/ponder_widgets.png";
/// Create's (`AllIcons`).
const ICONS: &str = "create:textures/gui/icons.png";

enum Part {
    Shapes(Vec<Triangle>),
    Text(Text, [f32; 2], u32, bool),
    Item(ItemStack),
    /// A piece of an icon sheet at `dst`.
    Sheet(&'static str, [i32; 4], [f32; 4], u32),
}

#[derive(Default)]
pub(super) struct Paint {
    parts: Vec<(Vec<PoseOp>, Part)>,
    pose: Vec<PoseOp>,
}

impl Paint {
    fn push(&mut self, part: Part) {
        self.parts.push((self.pose.clone(), part));
    }
    /// Draws what `f` adds under `ops`.
    pub(super) fn posed(&mut self, ops: &[PoseOp], f: impl FnOnce(&mut Paint)) {
        let n = self.pose.len();
        self.pose.extend_from_slice(ops);
        f(self);
        self.pose.truncate(n);
    }
    pub(super) fn shapes(&mut self, t: Vec<Triangle>) {
        if !t.is_empty() {
            self.push(Part::Shapes(t));
        }
    }
    pub(super) fn text(&mut self, text: &Text, at: [f32; 2], argb: u32, shadow: bool) {
        // `Font.adjustColor`: a text all but clear would be drawn opaque.
        if argb >> 24 > 3 {
            self.push(Part::Text(text.clone(), at, argb, shadow));
        }
    }
    /// `stack` with its corner at `at`, `scale` times its size.
    pub(super) fn item(&mut self, stack: &ItemStack, at: [f32; 2], scale: f32) {
        let ops = [PoseOp::Translate(at[0], at[1]), PoseOp::Scale(scale, scale)];
        self.posed(&ops, |p| p.push(Part::Item(stack.clone())));
    }
    /// The 16-pixel icon in `cell` of the sheet.
    pub(super) fn icon(&mut self, cell: [i32; 2], at: [f32; 2], scale: f32) {
        self.cell(WIDGETS, cell, at, scale);
    }
    /// The one in `cell` of Create's.
    pub(super) fn create_icon(&mut self, cell: [i32; 2], at: [f32; 2], scale: f32) {
        self.cell(ICONS, cell, at, scale);
    }
    fn cell(&mut self, sheet: &'static str, cell: [i32; 2], at: [f32; 2], scale: f32) {
        let [u, v] = cell.map(|c| c * 16);
        let size = 16.0 * scale;
        let dst = [at[0], at[1], size, size];
        self.push(Part::Sheet(sheet, [u, v, 16, 16], dst, u32::MAX));
    }
    /// A speech box pointing at the origin; `inside` is drawn from the box's corner.
    pub(super) fn speech(&mut self, s: &Speech, inside: impl FnOnce(&mut Paint)) {
        use create_engine::ponder::gui::{FLAT, boxed};
        self.shapes(boxed(s.inner, FLAT, s.border, 1.0));
        let ops = [
            PoseOp::Translate(s.divot[0], s.divot[1]),
            PoseOp::Rotate(s.turn.to_radians()),
        ];
        self.posed(&ops, |p| {
            let dst = [-4.0, -4.0, 8.0, 8.0];
            p.push(Part::Sheet(WIDGETS, [0, 24, 8, 8], dst, u32::MAX));
            p.push(Part::Sheet(WIDGETS, [8, 24, 8, 8], dst, s.color));
        });
        self.posed(&[PoseOp::Translate(s.inner[0], s.inner[1])], inside);
    }

    /// Draws it all under `pose`. A part the canvas refuses is left out, the first one said.
    pub(super) fn show(self, draw: &mut dyn DrawContext, pose: &[PoseOp]) {
        let mut refused = None;
        let drawn = draw.draw_gui(&mut |c| {
            for (own, part) in &self.parts {
                let ops: Vec<PoseOp> = pose.iter().chain(own).copied().collect();
                if let Err(e) = c.scope(&ops, None, &mut |c| part.draw(c)) {
                    refused.get_or_insert(e);
                }
            }
            Ok(())
        });
        if let Some(e) = refused.or(drawn.err()) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                crate::create_log!("[create] part of the Ponder screen was not drawn: {e:?}")
            });
        }
    }
}

impl Part {
    fn draw(&self, c: &mut dyn GuiCanvas) -> Result<(), GuiDrawError> {
        match self {
            Part::Shapes(t) => {
                let t: Vec<[GuiVertex; 3]> = t
                    .iter()
                    .map(|t| t.map(|(pos, argb)| GuiVertex { pos, argb }))
                    .collect();
                c.triangles(&t)
            }
            Part::Text(text, at, argb, shadow) => c.text(text, *at, *argb, *shadow),
            Part::Item(stack) => c.item(stack, [0.0, 0.0], 0),
            Part::Sheet(sheet, [u, v, w, h], dst, argb) => {
                let Ok(sheet) = Identifier::parse(sheet) else {
                    return Ok(());
                };
                let uv = [*u as f32, *v as f32];
                let region = GuiBlitRegion::new(uv, [*w, *h], [256, 256]);
                c.texture(&sheet, *dst, region, *argb)
            }
        }
    }
}
