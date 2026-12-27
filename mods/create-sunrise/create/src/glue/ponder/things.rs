//! The item entities of a Ponder scene, drawn as `ItemEntityRenderer` draws them.

use super::stage;
use crate::platform::{
    BlockEntityPart, BlockEntitySubmitEvent, BlockPart, ClientHost, ItemDisplayContext, Registrar,
};

/// The data key of the block entity that carries a scene's item entities.
pub(super) const KEY: &str = "PonderThings";

struct Things;

#[crate::platform::sunrise_part]
impl BlockPart for Things {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Things {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        if event.entity.nbt().get(&KEY.into()).is_none() {
            return;
        }
        for t in stage::things() {
            let Some(stack) = crate::glue::processing::stacks::stack(host, &t.item, 1) else {
                continue;
            };
            // `ItemTransforms.ground.scale.y`: a block's quarter, a flat item's half.
            let solid = crate::glue::logistics::client::block_item(host, &t.item);
            let scale = if solid { 0.25 } else { 0.5 };
            let bob = (t.age / 10.0 + t.bob).sin() * 0.1 + 0.1;
            let draw = &mut *event.draw;
            draw.push();
            draw.translate([t.at[0], t.at[1] + bob + 0.25 * scale, t.at[2]]);
            let spin = (t.age / 20.0 + t.bob).to_degrees();
            draw.rotate_about([0.0, 1.0, 0.0], spin, [0.0; 3]);
            draw.item(&stack, ItemDisplayContext::Ground, None, 0);
            draw.pop();
        }
    }
}

pub(super) fn register(r: &mut dyn Registrar) {
    let kind = r.block_entity_type_key(crate::glue::kinetics::TYPE);
    if let Err(e) = r.block_entity_part(&kind, Things) {
        crate::create_log!("[create] the Ponder items' drawing part was refused: {e:?}");
    }
}
