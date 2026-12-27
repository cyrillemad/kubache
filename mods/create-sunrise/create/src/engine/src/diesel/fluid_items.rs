//! Items of the mod that hold a fluid tank (`FueledToolItem.getFluidHandler`, registered as
//! `Capabilities.FluidHandler.ITEM` in `ModEvents.registerCapabilities`): one tank kept in the
//! `createdieselgenerators:fluid_contents` component, as NeoForge's `FluidHandlerItemStack`
//! fills and drains it. Create's spout fills such an item (`GenericItemFilling`) and its item
//! drain empties it a bucket at a time (`GenericItemEmptying`). D6.
//!
//! [`TANK_ITEMS`] is the one list: an item with a tank is a line there (D3 adds the canister).
//! Only the rules live here; the glue (`glue::diesel::tools`) reads and writes the component.

use crate::tank::{BUCKET, Fluid};

/// The component the tank is kept in (`CDGDataComponents.FLUID_CONTENTS`,
/// `SimpleFluidContent`: a fluid stack's `id` and `amount`, absent when empty).
pub const COMPONENT: &str = "createdieselgenerators:fluid_contents";

/// An item with a tank: its id and `FueledToolItem.getCapacity`'s two terms, the base and how
/// much each level of Create's Capacity enchantment adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TankItem {
    pub id: &'static str,
    pub base: u32,
    pub per_level: u32,
}

impl TankItem {
    /// `FueledToolItem.getCapacity` at `capacity_level` of Create's Capacity.
    pub fn capacity(&self, capacity_level: u32) -> u32 {
        self.base
            .saturating_add(self.per_level.saturating_mul(capacity_level))
    }
}

/// `CDGConfig.TOOL_CAPACITY` and `TOOL_CAPACITY_ENCHANTMENT`, the hand tools' tank.
const TOOL: (u32, u32) = (
    super::tools::BASE_CAPACITY,
    super::tools::CAPACITY_PER_LEVEL,
);

/// Every item with a tank (`ModEvents.registerCapabilities`'s `FueledToolItem`s).
pub const TANK_ITEMS: &[TankItem] = &[
    TankItem {
        id: super::tools::LIGHTER,
        base: TOOL.0,
        per_level: TOOL.1,
    },
    TankItem {
        id: super::tools::SPRAYER,
        base: TOOL.0,
        per_level: TOOL.1,
    },
    TankItem {
        id: super::tools::SPRAYER_LIGHTER,
        base: TOOL.0,
        per_level: TOOL.1,
    },
    // `CanisterBlockItem` (D3): 4 000 mB, 1 000 more a level of Capacity.
    TankItem {
        id: "createdieselgenerators:canister",
        base: super::canister::CAPACITY,
        per_level: super::canister::ENCHANT_ADDITION,
    },
];

/// The tank item `id` is, if it is one.
pub fn tank_item(id: &str) -> Option<&'static TankItem> {
    TANK_ITEMS.iter().find(|t| t.id == id)
}

/// One item's tank as the spout and drain see it: what it holds, how much it can, and whether
/// the stack is a single item (`FluidHandlerItemStack` neither fills nor drains a stack of more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tank {
    pub fluid: Option<(Fluid, u32)>,
    pub capacity: u32,
    pub single: bool,
}

/// `GenericItemFilling.canItemBeFilled`: the tank has room (any count; a stack of more then
/// waits under a spout and passes once it has fluid).
pub fn fillable(t: &Tank) -> bool {
    t.fluid.map_or(0, |(_, n)| n) < t.capacity
}

/// `GenericItemEmptying.canItemBeEmptied`: the tank holds anything.
pub fn emptiable(t: &Tank) -> bool {
    t.fluid.is_some_and(|(_, n)| n > 0)
}

/// `FluidHandlerItemStack.fill`: how much of `amount` of `fluid` the tank takes, an empty tank
/// any fluid, else only its own, up to its capacity; 0 for a stack of more than one.
pub fn fill_amount(t: &Tank, fluid: Fluid, amount: u32) -> u32 {
    if !t.single || amount == 0 {
        return 0;
    }
    match t.fluid {
        None => amount.min(t.capacity),
        Some((f, n)) if f == fluid => amount.min(t.capacity.saturating_sub(n)),
        Some(_) => 0,
    }
}

/// [`fill_amount`] carried out: what the tank took.
pub fn fill(t: &mut Tank, fluid: Fluid, amount: u32) -> u32 {
    let took = fill_amount(t, fluid, amount);
    if took > 0 {
        let have = t.fluid.map_or(0, |(_, n)| n);
        t.fluid = Some((fluid, have + took));
    }
    took
}

/// `FluidHandlerItemStack.drain(maxDrain)`: up to `max` of what the tank holds; a tank drained
/// dry is left empty (`setContainerToEmpty`, the component removed).
pub fn drain(t: &mut Tank, max: u32) -> Option<(Fluid, u32)> {
    if !t.single || max == 0 {
        return None;
    }
    let (fluid, have) = t.fluid?;
    let out = have.min(max);
    if out == 0 {
        return None;
    }
    t.fluid = (have > out).then_some((fluid, have - out));
    Some((fluid, out))
}

/// `GenericItemEmptying.emptyItem`: the drain takes at most a bucket from an item's tank.
pub const DRAIN_STEP: u32 = BUCKET;

#[cfg(test)]
mod tests {
    use super::*;

    fn tank(fluid: Option<(Fluid, u32)>) -> Tank {
        Tank {
            fluid,
            capacity: 200,
            single: true,
        }
    }

    #[test]
    fn the_three_tools_hold_200_and_100_a_capacity_level() {
        for id in [
            super::super::tools::LIGHTER,
            super::super::tools::SPRAYER,
            super::super::tools::SPRAYER_LIGHTER,
        ] {
            let t = tank_item(id).unwrap();
            assert_eq!((t.capacity(0), t.capacity(3)), (200, 500));
        }
        assert!(tank_item(super::super::tools::HAMMER).is_none());
        assert!(tank_item("minecraft:bucket").is_none());
    }

    #[test]
    fn filling_takes_its_own_fluid_up_to_capacity() {
        let mut t = tank(None);
        assert!(fillable(&t) && !emptiable(&t));
        assert_eq!(fill(&mut t, Fluid::Water, 1000), 200);
        assert_eq!(t.fluid, Some((Fluid::Water, 200)));
        assert!(!fillable(&t));
        let mut half = tank(Some((Fluid::Lava, 150)));
        assert_eq!(fill_amount(&half, Fluid::Water, 1000), 0);
        assert_eq!(fill(&mut half, Fluid::Lava, 20), 20);
        assert_eq!(half.fluid, Some((Fluid::Lava, 170)));
    }

    #[test]
    fn draining_empties_and_a_stack_of_more_is_left_alone() {
        let mut t = tank(Some((Fluid::Water, 300)));
        assert_eq!(drain(&mut t, DRAIN_STEP), Some((Fluid::Water, 300)));
        assert_eq!(t.fluid, None);
        assert_eq!(drain(&mut t, DRAIN_STEP), None);
        let mut many = Tank {
            single: false,
            ..tank(Some((Fluid::Water, 100)))
        };
        assert!(emptiable(&many) && fillable(&many));
        assert_eq!(fill_amount(&many, Fluid::Water, 50), 0);
        assert_eq!(drain(&mut many, DRAIN_STEP), None);
    }
}
