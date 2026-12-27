//! Which sides redstone dust joins Create's redstone blocks from (`canConnectRedstone`). Dust
//! asks the block beside it with `side` pointing from the dust toward the block (vanilla's
//! `RedStoneWireBlock.shouldConnectTo` direction), or no side for the block above or below.
//! Blocks without an override answer as vanilla does (a signal source, from a side), and are
//! not listed here.

use crate::Block;
use crate::kinetics::Dir;
use crate::parts::StateInfo;

/// Whether `block` overrides `canConnectRedstone` (its answer is `connects`).
pub fn overrides(block: Block) -> bool {
    matches!(
        block,
        Block::PoweredLatch
            | Block::PoweredToggleLatch
            | Block::RedstoneLink
            | Block::RedstoneContact
            | Block::ElevatorContact
            | Block::ContentObserver
            | Block::StockpileSwitch
    ) || crate::display::is_nixie(block)
}

/// `canConnectRedstone` of `block` in state `info`, toward dust on `side`; None for a block
/// that keeps vanilla's answer.
pub fn connects(block: Block, info: &StateInfo, side: Option<Dir>) -> Option<bool> {
    let facing = info.facing;
    Some(match block {
        // ToggleLatchBlock: only along its axis.
        Block::PoweredToggleLatch => {
            side.is_some_and(|s| facing.is_some_and(|f| s.axis() == f.axis()))
        }
        // PoweredLatchBlock: its back, front and both sides.
        Block::PoweredLatch => side.is_some_and(|s| s != Dir::Up && s != Dir::Down),
        // RedstoneLinkBlock, NixieTubeBlock: from any side, powered or not.
        Block::RedstoneLink => side.is_some(),
        b if crate::display::is_nixie(b) => side.is_some(),
        // RedstoneContactBlock: not from the contact it faces.
        Block::RedstoneContact => side.is_some_and(|s| Some(s.opposite()) != facing),
        // ElevatorContactBlock: from above and below too.
        Block::ElevatorContact => side.is_none_or(|s| Some(s.opposite()) != facing),
        // SmartObserverBlock: `side != FACING.getOpposite()` (a null side passes).
        Block::ContentObserver => side.is_none() || side.map(Dir::opposite) != facing,
        // ThresholdSwitchBlock: not from the block it watches.
        Block::StockpileSwitch => side.is_some_and(|s| {
            let target = info
                .target
                .zip(facing)
                .map(|(t, f)| crate::observe::target_direction(t, f));
            Some(s.opposite()) != target
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facing(d: Dir) -> StateInfo {
        StateInfo {
            facing: Some(d),
            ..StateInfo::default()
        }
    }

    #[test]
    fn latches_join_dust_as_create_says() {
        let north = facing(Dir::North);
        // Toggle latch: front and back only.
        for (side, ok) in [
            (Some(Dir::North), true),
            (Some(Dir::South), true),
            (Some(Dir::East), false),
            (None, false),
        ] {
            assert_eq!(connects(Block::PoweredToggleLatch, &north, side), Some(ok));
        }
        // Powered latch: every horizontal side (its sides reset it).
        assert_eq!(
            connects(Block::PoweredLatch, &north, Some(Dir::East)),
            Some(true)
        );
        assert_eq!(connects(Block::PoweredLatch, &north, None), Some(false));
        assert_eq!(
            connects(Block::PoweredLatch, &north, Some(Dir::Up)),
            Some(false)
        );
    }

    #[test]
    fn links_tubes_and_contacts_join_dust() {
        let info = facing(Dir::Up);
        assert_eq!(
            connects(Block::RedstoneLink, &info, Some(Dir::West)),
            Some(true)
        );
        assert_eq!(connects(Block::RedstoneLink, &info, None), Some(false));
        assert!(overrides(Block::BlackNixieTube));
        assert_eq!(
            connects(Block::BlackNixieTube, &info, Some(Dir::West)),
            Some(true)
        );
        // A contact facing east: dust in front of it (east of it, so the dust looks west) does
        // not join; dust behind it does.
        let east = facing(Dir::East);
        assert_eq!(
            connects(Block::RedstoneContact, &east, Some(Dir::West)),
            Some(false)
        );
        assert_eq!(
            connects(Block::RedstoneContact, &east, Some(Dir::East)),
            Some(true)
        );
        assert_eq!(connects(Block::RedstoneContact, &east, None), Some(false));
        assert_eq!(connects(Block::ElevatorContact, &east, None), Some(true));
        assert_eq!(
            connects(Block::ElevatorContact, &east, Some(Dir::West)),
            Some(false)
        );
    }

    #[test]
    fn detectors_refuse_dust_on_the_side_they_watch() {
        // A threshold switch on a wall facing north watches north: dust north of it (looking
        // south) does not join, dust south of it does.
        let switch = StateInfo {
            facing: Some(Dir::North),
            target: Some(crate::steam::Face::Wall),
            ..StateInfo::default()
        };
        assert_eq!(
            connects(Block::StockpileSwitch, &switch, Some(Dir::South)),
            Some(false)
        );
        assert_eq!(
            connects(Block::StockpileSwitch, &switch, Some(Dir::North)),
            Some(true)
        );
        assert_eq!(connects(Block::StockpileSwitch, &switch, None), Some(false));
        let observer = facing(Dir::North);
        assert_eq!(
            connects(Block::ContentObserver, &observer, Some(Dir::South)),
            Some(false)
        );
        assert_eq!(
            connects(Block::ContentObserver, &observer, None),
            Some(true)
        );
        assert_eq!(connects(Block::Shaft, &observer, Some(Dir::South)), None);
        assert!(!overrides(Block::PulseRepeater));
    }
}
