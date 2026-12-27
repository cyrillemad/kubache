//! Player interaction only. No block entity, inventory cache or simulation tick.
use crate::glue::{items, processing::stacks, server::update_all};
use crate::platform::*;
use create_engine::feast;

pub(super) fn register(r: &mut dyn Registrar) {
    for name in feast::FEASTS {
        let block = r.block_key(&format!("farmersdelight:{name}_block"));
        r.block_part(block, Platter(name, block));
    }
}

struct Platter(&'static str, BlockKey);

#[crate::platform::sunrise_part]
impl BlockPart for Platter {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        self.interact(host, event.click)
    }
    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        self.interact(host, event.click)
    }
}

impl Platter {
    fn interact(&self, host: HostSide<'_>, click: &BlockClick<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(click.player)?;
        if player.is_spectator(&*host)?
            || !player.may_build(&*host)?
            || !player.may_interact_at(&*host, click.pos)?
        {
            return Some(InteractionResult::Fail);
        }
        let level = player.level(&*host)?;
        let state = level.block_state(&*host, click.pos)?;
        if state.block() != self.1 {
            return Some(InteractionResult::Fail);
        }
        let facts = host.block_states();
        let left = state.property(&facts, "servings").ok()??.parse().ok()?;
        let serving = feast::serve(self.0, left)?;
        if serving.needs_bowl {
            let bowl = stacks::key(&*host, "minecraft:bowl")?;
            if !items::held(&*host, player, click.hand).is_some_and(|s| s.item() == bowl) {
                items::action_bar(host, player, "kubache.feast.bowl");
                return Some(InteractionResult::Fail);
            }
        }
        let next = match serving.remaining {
            Some(n) => Some(state.with(&facts, "servings", &n.to_string()).ok()?),
            None => None,
        };
        let id = if serving.item.contains(':') {
            serving.item.to_owned()
        } else {
            format!("farmersdelight:{}", serving.item)
        };
        let output = stacks::stack(&*host, &id, 1)?;
        let ok = host
            .transaction(|h, _| {
                if level.block_state(&*h, click.pos) != Some(state) {
                    return Err(());
                }
                if serving.needs_bowl && !items::use_one(h, player, click.hand) {
                    return Err(());
                }
                let changed = match next {
                    Some(s) => level
                        .set_block(h, click.pos, s, update_all())
                        .map_err(|_| ())?,
                    None => level.remove_block(h, click.pos, false),
                };
                if !changed || player.give_stack(h, output).map_err(|_| ())?.is_some() {
                    return Err(());
                }
                Ok(())
            })
            .is_ok();
        Some(if ok {
            InteractionResult::Success
        } else {
            InteractionResult::Fail
        })
    }
}
