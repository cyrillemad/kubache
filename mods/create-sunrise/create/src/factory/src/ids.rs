//! Small value types of the core (design 4.2, 4.3).

/// A block position, `[x, y, z]`.
pub type Pos = [i32; 3];

/// An item key interned per world (`Interner`): the same string as `Item.item` in the engine,
/// the item name plus `#` and the hex of all stack components.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u32);

/// A line: its index in the dense arrays of `Lines`, with the generation of that slot, so a stale
/// id of a removed line never names the line that reuses the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineId {
    pub index: u32,
    pub generation: u32,
}

/// An item stack on a line, unique while it lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Uid(pub u32);

impl Uid {
    /// Stable counterpart of TransportedItemStack.angle for both the line and its renderer.
    pub fn belt_angle(self) -> i32 {
        (self.0.wrapping_mul(0x9E37_79B1) >> 16) as i32 % 360
    }
}

/// A direction, in the same order as `create_engine::kinetics::Dir`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

/// A belt's slope, as `create_engine::belt::Slope` (`BeltSlope`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slope {
    Horizontal,
    Upward,
    Downward,
    Vertical,
    Sideways,
}
