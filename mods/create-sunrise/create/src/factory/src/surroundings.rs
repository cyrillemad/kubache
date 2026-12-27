//! The call back into the old world (design 4.6): what lies around a line, asked only when an
//! item crosses a point of interest. Mirrors the engine's belt `Surroundings` (`E/belt.rs:1182`).

use crate::ids::{Dir, LineId};
use crate::lines::{ItemView, NewItem};

/// What the end of a line does with an item reaching it (`resolveEnding`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Throws it into the world.
    Eject,
    /// Hands it to what lies past the end (`insert_at_end`).
    Insert,
    /// Takes nothing: the item stops there.
    Blocked,
}

/// What a tunnel does to an item entering its segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelStep {
    Pass,
    Stuck,
    Hold,
}

/// A belt funnel over a segment. A pushing funnel (`BeltShape::Pushing`) never takes from the
/// belt: `Surroundings::funnel` gives None for it. The core works out the way the belt moves from
/// the line's facing and the sign of its speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunnelOnBelt {
    pub facing: Dir,
    pub powered: bool,
    /// `BeltShape::Extended`: its entry is 0.499 before the segment's centre.
    pub extended: bool,
}

/// The points of interest of a line (design 4.3): bit `s` set when segment `s` has something
/// the tick must ask the world about. The core asks only for set bits and keeps the answer until
/// `Lines::wake` (a block changed around the line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Points {
    /// A processing machine two above (press, deployer, spout).
    pub machines: u32,
    /// A belt funnel above.
    pub funnels: u32,
    /// A belt tunnel above.
    pub tunnels: u32,
}

impl Points {
    /// Every segment may have everything: the core asks the world at each one.
    pub const ALL: Points = Points {
        machines: u32::MAX,
        funnels: u32::MAX,
        tunnels: u32::MAX,
    };
}

/// What a machine above a segment does with an item.
#[derive(Clone, Debug, PartialEq)]
pub enum Process {
    Pass,
    Hold,
    Remove,
    Convert {
        held: Option<NewItem>,
        outputs: Vec<NewItem>,
    },
}

/// The line's surroundings as its tick asks them. `segment` counts from the controller.
pub trait Surroundings {
    /// What the end of `line` does with items.
    fn ending(&mut self, line: LineId) -> Ending;
    /// Hands `item` to what lies past the end: how much of it was taken.
    fn insert_at_end(&mut self, line: LineId, item: &ItemView) -> u8;
    /// Whether a machine above `segment` acts on `item`, and what it does (`handleReceivedItem`,
    /// or `handleHeldItem` when `locked`). None when no machine there acts.
    fn process(
        &mut self,
        line: LineId,
        segment: u8,
        item: &ItemView,
        locked: bool,
    ) -> Option<Process>;
    /// Throws `item`, which reached an `Ending::Eject` end, into the world. It has left the line.
    fn eject(&mut self, line: LineId, item: &ItemView);
    /// `item` enters `segment`; a tunnel over it may take some of it (a brass tunnel the whole
    /// stack, an andesite one some to its side outputs), stop it or hold it: the step, and how
    /// much it took. Never asked for a segment outside the line.
    fn tunnel(&mut self, line: LineId, segment: u8, item: &ItemView) -> (TunnelStep, u8);
    /// The belt funnel over `segment`, if any.
    fn funnel(&mut self, line: LineId, segment: u8) -> Option<FunnelOnBelt>;
    /// The funnel over `segment` inserts `item` into the inventory behind it: how much was taken.
    fn funnel_insert(&mut self, line: LineId, segment: u8, item: &ItemView) -> u8;
    /// Which segments of `line` have machines, funnels or tunnels. Asked again after
    /// `Lines::wake`. Without it the core asks the world at every segment an item crosses.
    fn points(&mut self, line: LineId) -> Points {
        let _ = line;
        Points::ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bare;

    impl Surroundings for Bare {
        fn ending(&mut self, _: LineId) -> Ending {
            Ending::Blocked
        }
        fn insert_at_end(&mut self, _: LineId, _: &ItemView) -> u8 {
            0
        }
        fn process(&mut self, _: LineId, _: u8, _: &ItemView, _: bool) -> Option<Process> {
            None
        }
        fn eject(&mut self, _: LineId, _: &ItemView) {}
        fn tunnel(&mut self, _: LineId, _: u8, _: &ItemView) -> (TunnelStep, u8) {
            (TunnelStep::Pass, 0)
        }
        fn funnel(&mut self, _: LineId, _: u8) -> Option<FunnelOnBelt> {
            None
        }
        fn funnel_insert(&mut self, _: LineId, _: u8, _: &ItemView) -> u8 {
            0
        }
    }

    #[test]
    fn points_default_is_everything() {
        let line = LineId {
            index: 0,
            generation: 0,
        };
        assert_eq!(Bare.points(line), Points::ALL);
        assert_eq!(Points::ALL.machines, u32::MAX);
    }
}
