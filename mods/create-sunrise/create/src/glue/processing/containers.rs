//! The item slots of the processing machines' inventories and the toolboxes', as hoppers,
//! comparators and breaking the block see them (`ModContainer`): the millstone, basin,
//! mechanical crafter and toolboxes; and what a change of their contents sets off
//! (`contents_changed`). A toolbox's `ITEMS` handler is `toolbelt`'s; the depot's, weighted
//! ejector's, item vault's and chutes' are logistics', with their `ITEMS` handlers.
//!
//! The slots are on the blocks' block entities: the `create:kinetic` type for all but the
//! toolboxes, whose own `create:toolbox` payload also keeps the compartment kinds and UUID.

use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::glue::world::with_world;
use crate::platform::{BlockPart, ContentsChangedEvent, ModContainer, Registrar, ServerHost};
use create_engine::{Block, basin, toolbox};

/// The toolboxes' block entity type.
pub const TOOLBOX_TYPE: &str = "create:toolbox";

fn toolboxes() -> impl Iterator<Item = Block> {
    crate::glue::states::active_blocks()
        .iter()
        .copied()
        .filter(|&b| create_engine::dye::is_toolbox(b))
}

/// Declares the slots of each block with an inventory, the toolboxes' type (their menu's screen
/// is `blocks`'), and the contents-changed part of each.
pub fn register(r: &mut dyn Registrar) {
    for (block, container) in containers() {
        r.block_container(&states::key(block), container);
        r.block_part(states::key(block), ContentsChanged);
    }
    let names: Vec<&str> = toolboxes().map(Block::id).collect();
    let kind = r.block_entity_type(TOOLBOX_TYPE).blocks(&names).build();
    r.block_entity_capability_before_game(
        &crate::platform::ITEMS,
        &kind,
        super::toolbelt::provide_items,
    );
    super::super::entity_data::attach(r, &kind);
    if let Err(e) = r.block_entity_part(&kind, ToolboxDraw) {
        crate::create_log!("[create] the toolboxes' drawing part was refused: {e:?}");
    }
}

/// `ToolboxRenderer`: a toolbox's lid in its colour and its two drawers, turned to its back, shut
/// (the lid and drawers stay closed: the port keeps no count of players looking in).
struct ToolboxDraw;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for ToolboxDraw {}

#[crate::platform::sunrise_part]
impl crate::platform::BlockEntityPart for ToolboxDraw {
    fn block_entity_update_tag(
        &self,
        event: &mut crate::platform::BlockEntityUpdateTagEvent<'_>,
    ) -> Option<crate::platform::Compound> {
        let kinds = event.entity.nbt().get(&"Compartments".into())?.clone();
        Some(crate::platform::Compound::from([(
            "Compartments".into(),
            kinds,
        )]))
    }

    fn can_place_item(&self, event: &mut crate::platform::CanPlaceItemEvent<'_>) -> Option<bool> {
        Some(super::toolbelt::can_place_item(
            event.entity,
            event.slot,
            event.stack,
        ))
    }

    fn block_entity_on_load(&self, event: &mut crate::platform::BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = crate::glue::loaded_entity(&mut event.subject) {
            super::toolbelt::loaded(host, entity);
        }
    }

    fn pre_remove_side_effects(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::PreRemoveSideEffectsEvent<'_>,
    ) {
        // `ToolboxBlock.onRemove` does not spill. Its loot table carries the contents instead.
        event.effects.set_keep_contents(true);
    }

    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let event = &mut crate::glue::Submit::of(event);
        let Some(text) = host.block_state_string(event.state) else {
            return;
        };
        let (name, props) = states::split(&text);
        let Some(colour) = name
            .strip_prefix("create:")
            .and_then(|n| n.strip_suffix("_toolbox"))
        else {
            return;
        };
        let Some(facing) = props.iter().find(|(k, _)| *k == "facing").map(|(_, v)| *v) else {
            return;
        };
        // `-facing.getOpposite().toYRot()`.
        let turn = match facing {
            "north" => 0.0,
            "east" => 270.0,
            "south" => 180.0,
            _ => 90.0,
        };
        let draw = &mut *event.draw;
        let part = |draw: &mut dyn crate::platform::BlockEntityDrawContext, name: &str, up: f32| {
            if let Some(key) = states::partial(name) {
                draw.push();
                draw.rotate_about([0.0, 1.0, 0.0], turn, [0.5; 3]);
                draw.translate([0.0, up, 0.0]);
                crate::glue::states::draw_block(&mut *draw, key, &[("facing", "up")]);
                draw.pop();
            }
        };
        part(draw, &format!("part_toolbox_lid_{colour}"), 0.0);
        for offset in [0.0, 1.0] {
            part(draw, "part_toolbox_drawer", offset / 8.0);
        }
        draw.keep();
    }
}

/// Every block's container.
fn containers() -> Vec<(Block, ModContainer)> {
    let every = |slots: &[usize]| std::array::from_fn(|_| slots.to_vec());
    let mut out = Vec::new();
    // ToolboxInventory: 32 slots (8 compartments of 4 stacks), in and out through any face;
    // a four-row grid menu, whose last four slots are hidden.
    let stored: Vec<usize> = (0..toolbox::STORED).collect();
    for b in toolboxes() {
        out.push((
            b,
            ModContainer {
                insert_rules: Vec::new(),
                slots: toolbox::SLOTS,
                faces: every(&stored),
                inputs: stored.clone(),
                outputs: stored.clone(),
                menu: Some(toolbox::MENU.into()),
            },
        ));
    }
    // MechanicalCrafterBlockEntity.Inventory: one item.
    out.push((
        Block::MechanicalCrafter,
        ModContainer {
            insert_rules: Vec::new(),
            slots: 1,
            faces: every(&[0]),
            inputs: vec![0],
            outputs: vec![],
            menu: None,
        },
    ));
    // The deployer's overflow (`overflowItems`), kept in its block entity; `DeployerItems` offers
    // it with the hand.
    let overflow: Vec<usize> = (0..super::deployer::OVERFLOW_SLOTS).collect();
    out.push((
        Block::Deployer,
        ModContainer {
            insert_rules: Vec::new(),
            slots: super::deployer::OVERFLOW_SLOTS,
            faces: every(&overflow),
            inputs: vec![],
            outputs: overflow.clone(),
            menu: None,
        },
    ));
    // The basin's inventories: hoppers put into the nine inputs only, and take from the inputs and
    // the outputs alike (`CombinedInvWrapper(inputInventory, outputInventory)`).
    let all: Vec<usize> = (0..basin::SLOTS).collect();
    out.push((
        Block::Basin,
        ModContainer {
            insert_rules: Vec::new(),
            slots: basin::SLOTS,
            faces: every(&all),
            inputs: basin::INPUTS.collect(),
            outputs: all.clone(),
            menu: None,
        },
    ));
    #[cfg(feature = "addons")]
    {
        // Create Ore Excavation's drill (`QueueInventory`, `isItemValid` false): hoppers and
        // funnels take from the queue, through any face; the head's slot is the player's only.
        let queue: Vec<usize> = (0..create_engine::ore_drill::QUEUE).collect();
        out.push((
            Block::CreateoreexcavationDrillingMachine,
            ModContainer {
                insert_rules: Vec::new(),
                slots: create_engine::ore_drill::SLOTS,
                faces: every(&queue),
                inputs: Vec::new(),
                outputs: queue.clone(),
                menu: None,
            },
        ));
    }
    // MillstoneInventoryHandler: hoppers put into the input (0) and take from the nine
    // outputs, through any face; no menu.
    let all: Vec<usize> = (0..10).collect();
    out.push((
        Block::Millstone,
        ModContainer {
            insert_rules: Vec::new(),
            slots: 10,
            faces: every(&all),
            inputs: vec![0],
            outputs: (1..10).collect(),
            menu: None,
        },
    ));
    out
}

/// The part of every block with a container: a hopper (or anything moving items through the
/// container) put into or took from its slots.
struct ContentsChanged;

#[crate::platform::sunrise_part]
impl BlockPart for ContentsChanged {
    fn contents_changed(&self, host: &mut dyn ServerHost, event: &mut ContentsChangedEvent) {
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        contents_changed(&mut lv, pos);
    }
}

/// `contents_changed`: chutes asleep under this container look into it again, arms
/// using it as a point look again, and so do smart observers and threshold switches looking at
/// it; then each block's own: an item put into a crafter may start its chain, a basin's mixer
/// looks again.
fn contents_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some((block, _)) = lv.info(pos) else {
        return;
    };
    let dim = lv.dim;
    with_world(|w| {
        w.container_changed(dim, pos);
        w.detectors_contents_changed(dim, pos);
        w.dims[dim].arms.touched(pos);
    });
    match block {
        // `insertItem` -> `checkCompletedRecipe`.
        Block::MechanicalCrafter => {
            with_world(|w| w.dims[dim].crafter_checks.push(pos));
        }
        Block::Basin => {
            with_world(|w| w.dims[dim].notify_basin_contents(pos));
            super::basin::basin_changed(dim, pos);
        }
        Block::Millstone if lv.slot(pos, 0).is_none() => {
            super::basin::set_shown(lv, pos, &[(super::effects::MILL_INPUT, None)]);
        }
        b if create_engine::dye::is_toolbox(b) => super::toolbelt::contents_changed(lv, pos),
        _ => {}
    }
}

#[test]
fn containers_only_reference_registered_blocks() {
    let registered = crate::glue::states::active_blocks();
    let declared = containers();
    assert!(declared.iter().all(|(block, _)| registered.contains(block)));
    assert_eq!(
        declared.iter().any(|(b, _)| *b == Block::CreateoreexcavationDrillingMachine),
        cfg!(feature = "addons")
    );
}
