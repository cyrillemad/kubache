//! The canister (`CanisterBlockEntity`, Copyright (c) 2023 George VI, MIT): a one-block tank of
//! 4 000 mB, 1 000 more for each level of Create's Capacity enchantment, that keeps its fluid and
//! the rest of its item's components when broken and placed again (the glue's part). It has no
//! tick: it never takes a turn. The oil barrel is [`super::barrel`].

use crate::tank::Fluid;

/// `CDGConfig.CANISTER_CAPACITY`.
pub const CAPACITY: u32 = 4000;
/// `CDGConfig.CANISTER_CAPACITY_ENCHANTMENT`: added for each level of Capacity.
pub const ENCHANT_ADDITION: u32 = 1000;

/// One canister's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Canister {
    /// The tank: its fluid and amount.
    pub tank: Option<(Fluid, u32)>,
    /// `capacityEnchantLevel`: the Capacity level of the item it was placed from.
    pub enchant: u32,
    /// `componentPatch`: the item's other components, as the glue keeps them (network NBT bytes),
    /// given back to the item it drops.
    pub components: Vec<u8>,
}

impl Canister {
    /// `baseCapacity + capacityAddition × capacityEnchantLevel`.
    pub fn capacity(&self) -> u32 {
        capacity(self.enchant)
    }

    /// Whether its turn has anything to do this tick: never, it has no tick.
    pub fn busy(&mut self) -> bool {
        false
    }
}

/// The capacity of a canister of Capacity level `enchant`.
pub fn capacity(enchant: u32) -> u32 {
    CAPACITY.saturating_add(ENCHANT_ADDITION.saturating_mul(enchant))
}

/// `SpoutCanisterFilling.fillBlock`: how much of `amount` of `fluid` a spout puts into a canister
/// holding `tank` of `capacity` (its own fluid or an empty tank only).
pub fn spout_fill(tank: Option<(Fluid, u32)>, capacity: u32, fluid: Fluid, amount: u32) -> u32 {
    match tank {
        None => amount.min(capacity),
        Some((f, held)) if f == fluid => amount.min(capacity.saturating_sub(held)),
        Some(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_grows_a_bucket_for_each_level() {
        assert_eq!(capacity(0), 4000);
        assert_eq!(capacity(1), 5000);
        assert_eq!(capacity(3), 7000);
        assert_eq!(
            Canister {
                enchant: 2,
                ..Canister::default()
            }
            .capacity(),
            6000
        );
    }

    #[test]
    fn a_spout_fills_its_own_fluid_or_an_empty_tank() {
        let water = Fluid::Water;
        let lava = Fluid::Lava;
        assert_eq!(spout_fill(None, 4000, water, 250), 250);
        assert_eq!(spout_fill(Some((water, 3900)), 4000, water, 250), 100);
        assert_eq!(spout_fill(Some((water, 4000)), 4000, water, 250), 0);
        assert_eq!(spout_fill(Some((lava, 10)), 4000, water, 250), 0);
    }
}
