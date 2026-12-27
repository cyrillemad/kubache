//! A bogey standing in the world (`StandardBogeyBlockEntity`, `BogeyBlockEntityRenderer`): its
//! block's model is only the plate on top (`track/bogey/top`), and its block entity draws the
//! rest, the frame and the wheels, as an assembled train draws its bogeys
//! (`structure_renderer::bogey_parts`). A bogey that never ran has its wheels at rest
//! (`getVirtualAngle` 0).

use crate::platform::{
    BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart, ClientHost, Registrar,
};
use create_engine::Block;
use create_engine::kinetics::Axis;
use create_engine::trains::BogeySize;

/// `AllBlockEntityTypes.BOGEY`: the standard bogeys' block entity type.
pub const TYPE: &str = "create:bogey";

pub(super) fn register(r: &mut dyn Registrar) {
    let kind = r
        .block_entity_type(TYPE)
        .blocks(&["create:small_bogey", "create:large_bogey"])
        .build();
    if let Err(e) = r.block_entity_part(&kind, BogeyDraw) {
        crate::create_log!("[create] the bogey block entity's part was refused: {e:?}");
    }
}

struct BogeyDraw;

#[crate::platform::sunrise_part]
impl BlockPart for BogeyDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for BogeyDraw {
    /// The frame and wheels reach a block and more out along the track and down to it: a large
    /// bogey's drive is two blocks long.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        *event.bounds = [-2.0, -2.0, -2.0, 3.0, 2.0, 3.0];
    }

    /// `BogeyBlockEntityRenderer.renderSafe`: about the block's centre, turned a quarter when
    /// its axis is x, then `BogeyStyle.render`'s step down to the parts' origin (1.5 blocks and
    /// 1/128 under the centre).
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let event = &mut crate::glue::Submit::of(event);
        let Some((block, info)) = super::super::client_state(host, event.state) else {
            return;
        };
        let size = match block {
            Block::SmallBogey => BogeySize::Small,
            Block::LargeBogey => BogeySize::Large,
            _ => return,
        };
        let draw = &mut *event.draw;
        draw.push();
        draw.translate([0.5; 3]);
        if info.axis == Some(Axis::X) {
            draw.rotate_about([0.0, 1.0, 0.0], 90.0, [0.0; 3]);
        }
        draw.translate([0.0, -1.5 - 1.0 / 128.0, 0.0]);
        super::structure_renderer::bogey_parts(
            &mut super::super::contraptions::actor_draw::Drawing(draw),
            size,
            0.0,
        );
        draw.pop();
    }
}
