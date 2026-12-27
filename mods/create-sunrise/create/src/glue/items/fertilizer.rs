//! `TreeFertilizerItem.useOn` on a sapling (not a hanging propagule): its tree grows now. Create
//! grows it in a simulated world at stage 1; here the sapling is set to stage 1 and bone meal is
//! applied as a dispenser applies it (vanilla's 45% rolls) until it grows, so the tree needs
//! vanilla's room to grow. Where bone meal does nothing at all (a mod may refuse it), neither the
//! sapling nor the item changes.

use super::super::server::{ServerLevel, UPDATE_CLIENTS};
use super::use_one;
use crate::platform::{
    BlockState, Host, HostSide, InteractionResult, ItemPart, LevelRef, ServerHost, UseOnEvent,
};

pub(super) struct Fertilizer;

#[crate::platform::sunrise_part]
impl ItemPart for Fertilizer {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => grow(host, event),
            HostSide::Client(host) => {
                let level = host.level(host.dimension())?;
                sapling(&*host, level, event.pos)?;
                Some(InteractionResult::Success)
            }
        }
    }
}

/// The sapling at `pos` (`instanceof SaplingBlock`: the `minecraft:saplings` tag, a hanging
/// propagule aside).
fn sapling(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<BlockState> {
    let state = level.block_state(host, pos)?;
    let hanging = level.block_property(host, pos, "hanging") == Some("true");
    (crate::glue::block_in_tag(host.tags(), state.block(), "minecraft:saplings") == Some(true)
        && !hanging)
        .then_some(state)
}

fn grow(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let player = host.player(event.player)?;
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    sapling(&*lv.host, lv.level, event.pos)?;
    let grew = grow_tree(&mut lv, event.pos);
    if !grew || !use_one(lv.host, player, event.hand) {
        return Some(InteractionResult::Fail);
    }
    Some(InteractionResult::Success)
}

/// Whether bone meal did anything to the sapling at `pos`; it stays as it was if not.
fn grow_tree(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let Some(before) = lv.block_state(pos) else {
        return false;
    };
    lv.set_property(pos, "stage", "1", UPDATE_CLIENTS);
    let staged = lv.block_state(pos);
    let mut works = false;
    for _ in 0..64 {
        // Not a valid target (no room to grow), or grown.
        if !lv.level.bone_meal(&mut *lv.host, pos) {
            break;
        }
        works = true;
        if lv.block_state(pos) != staged {
            break;
        }
    }
    if !works {
        lv.set_state(pos, before, UPDATE_CLIENTS);
    }
    works
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{
        SAPLING, SAPLING_READY, STONE, TestServer, isolated_assembly,
    };

    #[test]
    fn a_sapling_that_bone_meal_does_not_grow_stays_as_it_was() {
        isolated_assembly(
            "glue::items::fertilizer::tests::a_sapling_that_bone_meal_does_not_grow_stays_as_it_was",
            || {
                let pos = [10, 64, 20];
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.place(pos, SAPLING);
                assert!(!grow_tree(&mut s.level(), pos));
                assert_eq!(s.blocks[&pos], s.state(SAPLING));
                // Bone meal that takes three tries.
                s.bone_meal = vec![
                    s.state(STONE),
                    s.state(SAPLING_READY),
                    s.state(SAPLING_READY),
                ];
                assert!(grow_tree(&mut s.level(), pos));
                assert_eq!(s.blocks[&pos], s.state(STONE));
            },
        );
    }
}
