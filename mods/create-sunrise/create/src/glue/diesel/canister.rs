//! The canister's glue (`create_engine::diesel::canister`; `CanisterBlock`, `CanisterBlockEntity`,
//! `CanisterBlockItem`, Copyright (c) 2023 George VI, MIT).
//!
//! - **The item.** Its fluid is the `createdieselgenerators:fluid_contents` component, as the
//!   hand tools keep theirs (`tools::tank`, `fluid_items::TANK_ITEMS`), its capacity 4 000 mB and
//!   1 000 more for each level of Create's Capacity (`FueledToolItem.getCapacity`). A bar shows
//!   how full it is and the tooltip what it holds.
//! - **Placed** (`setPlacedBy`), the block takes the stack's fluid, Capacity level and other
//!   components, and turns `enchanted` with a Capacity level. **Broken** (`getDrops`), its item
//!   takes them back.
//! - **Spouts** fill it in the engine (`Diesel::spout`).
//! - The oil barrel keeps no state for now (owner decision 18).

use crate::glue::server::ServerLevel;
use crate::glue::world::{level_index, with_world};
use crate::platform::{
    BlockDropsEvent, BlockPart, BreakBlockEvent, ClientHost, Compound, ItemKey, ItemPart,
    ItemStack, Registrar, ServerHost, SetPlacedByEvent, StackError, Tag, Text,
};
use create_engine::Block;
use create_engine::diesel::canister::{self, Canister};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

// The saved fields (`CanisterBlockEntity.write`; the tank as the port saves tanks).
const TANK: &str = "TankContent";
const ENCHANT: &str = "CapacityEnchantment";
const COMPONENTS: &str = "Components";

/// The keys the canister saves.
pub(crate) const KEYS: &[&str] = &[TANK, ENCHANT, COMPONENTS];

/// `CDGDataComponents.FLUID_CONTENTS` (D6's component, `tools::FLUID`).
pub const FLUID_CONTENTS: &str = super::tools::FLUID;

/// The canister's item.
const ITEM: &str = "createdieselgenerators:canister";

/// `CanisterBlockItem.getBarColor`.
const BAR_COLOR: u32 = 0xEFEFEF;

static ITEM_KEY: OnceLock<ItemKey> = OnceLock::new();

thread_local! {
    /// Canisters a player is breaking, by level and place, for their drop.
    static BREAKING: RefCell<HashMap<(usize, [i32; 3]), Canister>> = RefCell::new(HashMap::new());
}

/// A store's turn: the canister never takes one.
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let _ = (lv, pos);
}

/// The stack's components as NBT.
fn components_of(stack: &ItemStack) -> Compound {
    stack
        .components()
        .map(|c| c.as_nbt().clone())
        .unwrap_or_default()
}

/// The stack's Capacity level (`getEnchantmentLevel(CAPACITY)`).
pub(crate) fn stack_enchant(stack: &ItemStack) -> u32 {
    match components_of(stack).get(&"minecraft:enchantments".into()) {
        Some(Tag::Compound(c)) => match c.get(&create_engine::equipment::CAPACITY.into()) {
            Some(Tag::Int(v)) => (*v).max(0) as u32,
            _ => 0,
        },
        _ => 0,
    }
}

/// `setPlacedBy` of the canister block.
struct CanisterBlock;

#[crate::platform::sunrise_part]
impl BlockPart for CanisterBlock {
    /// The block takes the stack's fluid, Capacity level and other components; with a Capacity
    /// level it turns `enchanted` (flag 2).
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let Some(stack) = event.stack else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(dim) = level_index(&dimension) else {
            return;
        };
        let pos = event.pos;
        let fluid = super::tools::tank(stack);
        let enchant = stack_enchant(stack);
        // Its other components, the fluid left out.
        let mut rest = components_of(stack);
        rest.remove(&FLUID_CONTENTS.into());
        let components = if rest.is_empty() {
            Vec::new()
        } else {
            Tag::Compound(rest).to_network_bytes().unwrap_or_default()
        };
        let placed = with_world(|w| {
            let c = w.dims[dim].diesel.canisters.get_mut(&pos)?;
            c.enchant = enchant;
            c.components = components;
            let capacity = c.capacity();
            c.tank = fluid.map(|(f, n)| (f, n.min(capacity)));
            w.mark_unsaved(dim, pos);
            Some(())
        })
        .flatten();
        if placed.is_some()
            && enchant != 0
            && let Some(mut lv) = ServerLevel::new(host, &dimension)
        {
            lv.set_property(
                pos,
                "enchanted",
                "true",
                crate::glue::server::UPDATE_CLIENTS,
            );
        }
    }
}

/// The canister keeps fluid in the item (`CanisterBlockItem`): a bar of how full it is.
struct CanisterItem;

#[crate::platform::sunrise_part]
impl ItemPart for CanisterItem {
    /// `isBarVisible`, `getBarWidth`, `getBarColor`.
    fn item_bar(&self, _host: &dyn ClientHost, event: &mut crate::platform::ItemBarEvent<'_>) {
        let held = super::tools::tank(event.stack).map_or(0, |f| f.1);
        if held == 0 {
            return;
        }
        let capacity = canister::capacity(stack_enchant(event.stack));
        let width = (13.0 * held as f32 / capacity as f32).round() as i32;
        *event.bar = Some((width.clamp(0, 13), BAR_COLOR));
    }

    /// `FueledToolItem.createTooltip`: what it holds of its capacity, or empty.
    fn tooltip(&self, host: &dyn ClientHost, event: &mut crate::platform::TooltipEvent<'_, '_>) {
        const GRAY: u32 = 0xFFAA_AAAA;
        let tr = |key: &str| host.translate(key).unwrap_or_else(|| key.to_owned());
        let Some((fluid, amount)) = super::tools::tank(event.stack) else {
            let _ = event.lines.push((
                Text::literal(tr("createdieselgenerators.tooltip.empty")),
                GRAY,
            ));
            return;
        };
        let unit = tr("create.generic.unit.millibuckets");
        let capacity = canister::capacity(stack_enchant(event.stack));
        let name = host.fluid_name(fluid.id());
        let _ = event.lines.push((
            Text::literal(format!("{name} {amount}{unit} / {capacity}{unit}")),
            GRAY,
        ));
    }
}

/// Registers the canister's block and item parts.
pub(crate) fn register(r: &mut dyn Registrar) {
    r.block_part(
        crate::glue::states::key(Block::CreatedieselgeneratorsCanister),
        CanisterBlock,
    );
    let key = r.item_key(ITEM);
    r.item_part(key, CanisterItem);
    let _ = ITEM_KEY.set(key);
    for block in [
        Block::CreatedieselgeneratorsDieselEngine,
        Block::CreatedieselgeneratorsLargeDieselEngine,
        Block::CreatedieselgeneratorsHugeDieselEngine,
    ] {
        r.block_part(crate::glue::states::key(block), EngineClicks);
    }
}

/// `CDGConfig.ENGINES_FILLED_WITH_ITEMS`: off, as the mod's default (owner, 17.12): an engine
/// takes no fluid from a bucket or a canister in hand.
const ENGINES_FILLED_WITH_ITEMS: bool = false;

/// Whether item `id` is one an engine is filled with by hand: a bucket or a canister.
fn fills_engines(id: &str) -> bool {
    id == ITEM || id.ends_with("_bucket") || id == "minecraft:bucket"
}

/// `DieselEngineBlock.useItemOn` (and the large and huge engines'), with
/// [`ENGINES_FILLED_WITH_ITEMS`].
struct EngineClicks;

#[crate::platform::sunrise_part]
impl BlockPart for EngineClicks {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseItemOnEvent<'_>,
    ) -> Option<crate::platform::InteractionResult> {
        use crate::glue::names::Named as _;
        use crate::platform::{HostSide, InteractionResult};
        if !ENGINES_FILLED_WITH_ITEMS {
            return None;
        }
        let click = event.click;
        let held = click.stack.filter(|s| s.count() > 0)?.clone();
        let host = match host {
            HostSide::Server(host) => host,
            // The client answers the click as the server will, so the item is not also used on
            // the world.
            HostSide::Client(host) => {
                return fills_engines(&held.item().name(&*host))
                    .then_some(InteractionResult::Success);
            }
        };
        let player = host.player(click.player)?;
        let dimension = click.dimension.key().id().to_owned();
        let lv = ServerLevel::new(host, &dimension)?;
        let (dim, pos) = (lv.dim, click.pos);
        let name = held.item().name(&*lv.host);
        if !fills_engines(&name) {
            return None;
        }
        let (_, fluid, _) = with_world(|w| w.dims[dim].diesel.tank(pos)).flatten()?;
        if name != ITEM {
            // A bucket: a whole one into an empty engine, the bucket back outside creative.
            if fluid.is_some() {
                return Some(InteractionResult::Fail);
            }
            if let Some(e) = crate::glue::fluids::clicks::emptying(&name)
                && e.amount == create_engine::tank::BUCKET
            {
                with_world(|w| w.fill_fluids(dim, pos, e.fluid, e.amount, true));
                with_world(|w| w.mark_unsaved(dim, pos));
            }
            if !crate::glue::items::creative(&*lv.host, player)
                && let Some(bucket) = crate::platform::Identifier::parse("minecraft:bucket")
                    .ok()
                    .and_then(|id| lv.host.item_key(&id))
                    .and_then(|key| ItemStack::new(key, 1))
            {
                let _ =
                    crate::glue::items::set_held(&mut *lv.host, player, click.hand, Some(bucket));
            }
            return Some(InteractionResult::Success);
        }
        // A canister: what the engine takes of its fluid (`itemTank.drain(tank.fill(...))`).
        if let Some((f, n)) = super::tools::tank(&held) {
            let took = with_world(|w| w.fill_fluids(dim, pos, f, n, true))
                .flatten()
                .unwrap_or(0);
            if took > 0 {
                with_world(|w| w.mark_unsaved(dim, pos));
                let mut stack = held;
                super::tools::set_tank(&mut stack, (n > took).then_some((f, n - took)));
                let _ =
                    crate::glue::items::set_held(&mut *lv.host, player, click.hand, Some(stack));
            }
        }
        Some(InteractionResult::Success)
    }
}

/// Whether `state` is a canister's.
fn is_canister(state: crate::platform::BlockState) -> bool {
    let Some(id) = crate::glue::states::id(state) else {
        return false;
    };
    with_world(|w| {
        w.table
            .get(id)
            .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsCanister)
    }) == Some(true)
}

/// A player breaks a canister: what it holds is kept for its drop.
pub(crate) fn break_block(host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) {
    if event.cancelled || !is_canister(event.state) {
        return;
    }
    let Some(player) = host.players().acting_player() else {
        return;
    };
    let Some(dim) = player
        .dimension(&*host)
        .and_then(|d| level_index(&d.to_string()))
    else {
        return;
    };
    let pos = event.pos;
    if let Some(c) = with_world(|w| w.dims[dim].diesel.canisters.get(&pos).cloned()).flatten() {
        BREAKING.with_borrow_mut(|b| b.insert((dim, pos), c));
    }
}

/// `getDrops`: the canister's item takes its other components and its fluid, when it has any.
pub(crate) fn block_drops(event: &mut BlockDropsEvent<'_>) {
    if !is_canister(event.state) {
        return;
    }
    let Some(dim) = level_index(event.dimension.key().id()) else {
        return;
    };
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    // A player's break kept it; an explosion's drops come while it is still there.
    let Some(c) = BREAKING
        .with_borrow_mut(|b| b.remove(&(dim, pos)))
        .or_else(|| with_world(|w| w.dims[dim].diesel.canisters.get(&pos).cloned()).flatten())
    else {
        return;
    };
    let item = ITEM_KEY.get().copied();
    let found = event
        .drops
        .iter()
        .position(|d| d.stack().map(|s| s.item()) == item);
    let Some(mut drop) = found.and_then(|i| event.drops.get_mut(i)) else {
        return;
    };
    let Some(mut stack) = drop.stack().and_then(|s| s.project()) else {
        return;
    };
    if let Err(e) = set_stack_canister(&mut stack, &c) {
        crate::create_log!("[create] a dropped canister's components could not be written: {e:?}");
        return;
    }
    if let Err(e) = drop.set_stack(stack) {
        crate::create_log!("[create] the dropped canister could not be written: {e:?}");
    }
}

/// Both mining and wrench pickup use the current tank, never the contents at placement.
pub(crate) fn set_stack_canister(stack: &mut ItemStack, c: &Canister) -> Result<(), StackError> {
    let mut patch = match Tag::from_network_bytes(&c.components, None) {
        Ok((Tag::Compound(patch), _)) => patch,
        _ => Compound::new(),
    };
    crate::glue::equipment::patch_capacity(&mut patch, stack, c.enchant as i32);
    if let Some(fluid) = super::tools::tank_tag(c.tank) {
        patch.insert(FLUID_CONTENTS.into(), fluid);
    } else {
        patch.remove(&FLUID_CONTENTS.into());
        stack.remove(&super::tools::FluidContents);
    }
    stack.apply_components(&patch)
}

/// `write`: the canister's tank, Capacity level and other components.
fn write(
    w: &create_engine::world::CreateWorld,
    dim: usize,
    pos: [i32; 3],
    c: &Canister,
) -> Compound {
    let held = w.committed_fluid(
        dim,
        create_engine::journal::Store::Diesel(create_engine::diesel::Machine::Canister),
        pos,
        c.tank,
    );
    let mut out = Compound::new();
    out.insert(
        TANK.into(),
        Tag::Compound(crate::glue::fluids::fluid_tank_tag(held)),
    );
    out.insert(ENCHANT.into(), Tag::Int(c.enchant as i32));
    if let Ok((Tag::Compound(patch), _)) = Tag::from_network_bytes(&c.components, None) {
        out.insert(COMPONENTS.into(), Tag::Compound(patch));
    }
    out
}

/// The live fields of the canister at `pos`.
pub(crate) fn live_fields(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(c) = w.dims[dim].diesel.canisters.get(&pos) {
            for (k, v) in write(w, dim, pos, c) {
                fields.insert(k, v);
            }
        }
    });
}

/// The canisters of column `chunk`, into its save.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    with_world(|w| {
        for (p, c) in w.dims[dim].diesel.canisters.iter() {
            if [p[0] >> 4, p[2] >> 4] == chunk {
                let entry = out.entry(*p).or_default();
                for (k, v) in write(w, dim, *p, c) {
                    entry.insert(k, v);
                }
            }
        }
    });
}

/// `read`: what [`write`] wrote.
pub(crate) fn load_entity(dim: usize, pos: [i32; 3], tag: &Compound) {
    let Some(c) = read(tag) else {
        return;
    };
    with_world(|w| {
        w.dims[dim].diesel.canisters.insert(pos, c);
    });
}

/// The canister [`write`] wrote into `tag`; None when it holds none of its keys.
fn read(tag: &Compound) -> Option<Canister> {
    if !KEYS.iter().any(|k| tag.get(&(*k).into()).is_some()) {
        return None;
    }
    let mut c = Canister::default();
    if let Some(Tag::Int(v)) = tag.get(&ENCHANT.into()) {
        c.enchant = (*v).max(0) as u32;
    }
    if let Some(Tag::Compound(t)) = tag.get(&TANK.into()) {
        c.tank = crate::glue::fluids::fluid_tank_of_tag(t);
    }
    if let Some(Tag::Compound(p)) = tag.get(&COMPONENTS.into())
        && !p.is_empty()
    {
        c.components = Tag::Compound(p.clone())
            .to_network_bytes()
            .unwrap_or_default();
    }
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::tank::Fluid;

    #[test]
    fn recovered_canisters_keep_live_contents_and_capacity() {
        use crate::platform::{Identifier, prelude::ItemsHost, testing::FakeHost};

        let mut host = FakeHost::new();
        let id = Identifier::parse(ITEM).unwrap();
        host.registries.resolve_items([id.clone()]).unwrap();
        let key = host.item_key(&id).unwrap();
        let diesel = Fluid::of_key("createdieselgenerators:diesel").unwrap();
        let gasoline = Fluid::of_key("createdieselgenerators:gasoline").unwrap();
        for (tank, enchant) in [
            (None, 0),
            (None, 2),
            (Some((diesel, 737)), 0),
            (Some((diesel, 4931)), 2),
            (Some((gasoline, 6000)), 2),
        ] {
            let mut stack = ItemStack::new(key, 1).unwrap();
            super::super::tools::set_tank(&mut stack, Some((Fluid::Water, 123)));
            let c = Canister {
                tank,
                enchant,
                ..Default::default()
            };
            set_stack_canister(&mut stack, &c).unwrap();
            assert_eq!(super::super::tools::tank(&stack), tank);
            assert_eq!(stack_enchant(&stack), enchant);
        }
    }

    #[test]
    fn a_saved_canister_reads_back_as_it_was() {
        let patch = Compound::from([("minecraft:custom_name".into(), Tag::String("Fuel".into()))]);
        let c = Canister {
            tank: Some((Fluid::Water, 3200)),
            enchant: 2,
            components: Tag::Compound(patch).to_network_bytes().unwrap(),
        };
        let mut tag = Compound::new();
        tag.insert(
            TANK.into(),
            Tag::Compound(crate::glue::fluids::fluid_tank_tag(c.tank)),
        );
        tag.insert(ENCHANT.into(), Tag::Int(2));
        let Ok((Tag::Compound(p), _)) = Tag::from_network_bytes(&c.components, None) else {
            panic!("patch");
        };
        tag.insert(COMPONENTS.into(), Tag::Compound(p));
        assert_eq!(read(&tag), Some(c));
        assert_eq!(read(&Compound::new()), None);
    }
}
