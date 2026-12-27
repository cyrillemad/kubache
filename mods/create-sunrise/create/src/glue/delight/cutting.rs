//! Farmer's Delight cutting board. The one native slot owns the ingredient,
//! including its components. Only an item id is synchronized for rendering.
use crate::glue::{items, packages::body, processing::stacks};
use crate::platform::*;

const BOARD: &str = "farmersdelight:cutting_board";
const CUTTING: &str = "farmersdelight:cutting";
const SHOWN: &str = "farmersdelight:shown";

pub(super) fn register(r: &mut dyn Registrar) {
    r.register_recipe_type(CUTTING);
    r.register_raw_recipe_serializer(CUTTING, CUTTING);
    let block = r.block_key(BOARD);
    let kind = r.block_entity_type(BOARD).blocks(&[BOARD]).build();
    r.block_container(
        &block,
        ModContainer {
            slots: 1,
            // Manual insertion only. The native slot still saves and spills on break.
            faces: std::array::from_fn(|_| Vec::new()),
            inputs: Vec::new(),
            outputs: Vec::new(),
            insert_rules: Vec::new(),
            menu: None,
        },
    );
    r.block_part(block, Board);
    if let Err(e) = r.block_entity_part(&kind, Display) {
        crate::create_log!("[create] cutting board display refused: {e:?}");
    }
}

struct Board;
struct Display;

#[crate::platform::sunrise_part]
impl BlockPart for Board {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        Some(interact(host, event.click))
    }

    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        Some(interact(host, event.click))
    }
}

#[crate::platform::sunrise_part]
impl BlockPart for Display {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Display {
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        // Explicitly clear the display when empty: the receiver merges the tag.
        let name = event
            .entity
            .item_slot(0)
            .and_then(|s| s.item())
            .and_then(stacks::known_id)
            .unwrap_or_default();
        Some(Compound::from([(
            SHOWN.into(),
            Tag::String(name.as_str().into()),
        )]))
    }

    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(Tag::String(id)) = event.entity.nbt().get(&SHOWN.into()) else {
            return;
        };
        let Some(stack) = stacks::stack(host, &id.to_string_lossy(), 1) else {
            return;
        };
        let block = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
        let draw = &mut *event.draw;
        draw.translate([0.5, if block { 0.21 } else { 0.09 }, 0.5]);
        if !block {
            draw.rotate_about([1.0, 0.0, 0.0], 90.0, [0.0; 3]);
        }
        draw.scale([if block { 0.55 } else { 0.7 }; 3]);
        draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
        draw.keep();
    }
}

/// Resolve every output before claiming the ingredient. A removed or malformed
/// recipe leaves the original item available to pick up with an empty hand.
fn outputs(host: &dyn ServerHost, input: &ItemStack) -> Option<Vec<ItemStack>> {
    let source = stacks::id(host, input);
    let recipes = host.recipes_of_type(CUTTING);
    let recipe = recipes.iter().find(|r| {
        let Some(args) = r.json["ingredients"].as_array() else {
            return false;
        };
        args.len() == 1 && args[0].as_str() == Some(source.as_str())
    })?;
    resolve_results(host, &recipe.json["results"])
}

fn resolve_results(host: &dyn Host, results: &serde_json::Value) -> Option<Vec<ItemStack>> {
    let rows = results.as_array()?;
    if rows.is_empty() {
        return None;
    }
    rows.iter()
        .map(|row| {
            let id = row["id"].as_str()?;
            let n = u32::try_from(row["count"].as_u64()?).ok()?;
            if n == 0 || n > u32::from(stacks::limit(host, id)) {
                return None;
            }
            stacks::stack(host, id, n)
        })
        .collect()
}

fn interact(host: HostSide<'_>, click: &BlockClick<'_>) -> InteractionResult {
    match host {
        HostSide::Client(_) => InteractionResult::Success,
        HostSide::Server(host) => use_board(host, click).unwrap_or(InteractionResult::Fail),
    }
}

fn use_board(host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    let level = player.level(&*host)?;
    if player.is_spectator(&*host)?
        || !player.may_build(&*host)?
        || !player.may_interact_at(&*host, click.pos)?
    {
        return None;
    }
    let entity = host.block_entity(level, click.pos)?;
    let slot = entity.item_slot(&*host, 0).ok()?;
    let held = items::held(&*host, player, click.hand);
    let cutting = slot.is_some() && held.is_some();
    let (next, drops, sound) = match (slot, held) {
        (None, Some(food)) => {
            outputs(&*host, &food)?;
            (
                Some(body::with_count(&food, 1)?),
                Vec::new(),
                "farmersdelight:block.cutting_board.place_item",
            )
        }
        (Some(food), None) => (
            None,
            vec![food],
            "farmersdelight:block.cutting_board.remove_item",
        ),
        (Some(food), Some(tool)) => {
            if !stacks::item_tagged(host, &stacks::id(host, &tool), "farmersdelight:knives") {
                return None;
            }
            let products = outputs(&*host, &food)?;
            (
                food.shrink(1),
                products,
                "farmersdelight:block.cutting_board.knife_cut",
            )
        }
        (None, None) => return None,
    };
    let living = host.living(player.entity())?;
    host.transaction(|h, tx| {
        if !entity.set_item_slot(h, tx, 0, next).map_err(|_| ())? {
            return Err(());
        }
        if drops.is_empty() && !items::use_one(h, player, click.hand) {
            return Err(());
        }
        Ok(())
    })
    .ok()?;
    let _ = entity.set_changed(host);
    let _ = entity.sync(host);
    if cutting && !items::creative(host, player) {
        let hand = match click.hand {
            Hand::Main => EquipmentSlot::MainHand,
            Hand::Off => EquipmentSlot::OffHand,
        };
        living.hurt_and_break(host, hand, 1);
    }
    for drop in drops {
        items::give_back(host, player, drop);
    }
    let at = click.pos.map(|x| f64::from(x) + 0.5);
    let _ = level.play_sound(host, sound, at, SoundSource::Blocks, 0.8, 1.0, None);
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{serde_json::json, testing::FakeHost};

    #[test]
    fn a_cut_requires_every_product_to_fit_before_the_input_can_be_claimed() {
        let mut host = FakeHost::new();
        let rice = "farmersdelight:rice";
        let straw = "farmersdelight:straw";
        host.registries
            .resolve_items(
                [rice, straw]
                    .into_iter()
                    .map(|s| Identifier::parse(s).unwrap()),
            )
            .unwrap();
        let good = json!([{"id":rice, "count":1}, {"id":straw, "count":1}]);
        let result = resolve_results(&host, &good).unwrap();
        assert_eq!(result.len(), 2);
        for (stack, id) in result.iter().zip([rice, straw]) {
            assert_eq!(stack.item(), stacks::key(&host, id).unwrap());
            assert_eq!(stack.count(), 1);
        }
        assert!(resolve_results(&host, &json!([])).is_none());
        for invalid in [
            json!({"id": "test:missing_straw", "count": 1}),
            json!({"id": straw, "count": 0}),
            json!({"id": straw, "count": 65}),
            json!({"id": straw, "count": -1}),
            json!({"id": straw}),
        ] {
            let mut recipe = good.clone();
            recipe[1] = invalid;
            assert!(resolve_results(&host, &recipe).is_none());
        }
    }
}
