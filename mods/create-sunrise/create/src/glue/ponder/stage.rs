//! What the renderers of moving parts read while a Ponder scene is drawn. In a world a dial, a
//! crank, a belt's items or a press's head are kept on the client by their position there; a scene
//! has positions and a clock of its own, so it lends what its blocks show for the length of its
//! draw and the world's are neither read nor changed.

use create_engine::ponder::machines::Machine;
use create_engine::{arm, belt, deployer, depot};
use std::cell::RefCell;
use std::collections::HashMap;

/// The moving part of a scene's block.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pose {
    /// A gauge's needle (`GaugeBlockEntity.dialState`).
    pub dial: f32,
    /// A hand crank's or a bearing's angle, in degrees.
    pub turn: f32,
}

/// What a scene's block holds, as its renderer takes it.
#[derive(Clone, Debug)]
pub(crate) enum Held {
    /// A belt's items, by its controller, and where each was a tick ago.
    Belt(belt::Contents, Vec<f32>),
    Depot(depot::Contents, depot::Held),
    /// An arm, its progress a tick ago and now.
    Arm(arm::Shown, [f32; 2]),
    Deployer(deployer::Shown),
    /// One whose state is drawn as the scene keeps it.
    Machine(Machine),
}

/// An item entity of the scene this frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Thing {
    pub item: String,
    pub at: [f32; 3],
    /// `ItemEntity.getSpin`'s age, the partial tick in it, and `bobOffs`.
    pub age: f32,
    pub bob: f32,
}

/// All a scene lends.
#[derive(Default)]
pub(super) struct Stage {
    pub poses: HashMap<[i32; 3], Pose>,
    pub held: HashMap<[i32; 3], Held>,
    pub things: Vec<Thing>,
}

thread_local! {
    static STAGE: RefCell<Option<Stage>> = const { RefCell::new(None) };
}

/// The scene's block at `pos`; None when the block drawn now is one of the world's.
pub(crate) fn pose(pos: [i32; 3]) -> Option<Pose> {
    STAGE.with_borrow(|s| Some(s.as_ref()?.poses.get(&pos).copied().unwrap_or_default()))
}

/// What the scene's block at `pos` holds, None within for one that holds nothing; None when the
/// block drawn now is one of the world's.
pub(crate) fn held(pos: [i32; 3]) -> Option<Option<Held>> {
    STAGE.with_borrow(|s| Some(s.as_ref()?.held.get(&pos).cloned()))
}

/// The scene's item entities; none outside of one.
pub(super) fn things() -> Vec<Thing> {
    STAGE.with_borrow(|s| s.as_ref().map(|s| s.things.clone()).unwrap_or_default())
}

/// Draws a scene whose blocks stand as `stage` says.
pub(super) fn with<R>(stage: Stage, draw: impl FnOnce() -> R) -> R {
    struct Restore(Option<Stage>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STAGE.set(self.0.take());
        }
    }
    let _restore = Restore(STAGE.replace(Some(stage)));
    draw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_lends_its_angles_only_while_it_draws() {
        let one = Pose {
            dial: 0.5,
            turn: 90.0,
        };
        assert_eq!(pose([1, 2, 3]), None);
        let lent = Stage {
            poses: HashMap::from([([1, 2, 3], one)]),
            held: HashMap::from([([1, 2, 3], Held::Machine(Machine::Grinder(None)))]),
            ..Stage::default()
        };
        assert!(held([1, 2, 3]).is_none());
        let seen = with(lent, || {
            assert!(held([1, 2, 3]).unwrap().is_some());
            assert!(held([0, 0, 0]).unwrap().is_none());
            (pose([1, 2, 3]), pose([0, 0, 0]))
        });
        assert_eq!(seen, (Some(one), Some(Pose::default())));
        assert_eq!(pose([1, 2, 3]), None);
    }

    #[test]
    fn a_draw_that_panics_gives_the_stage_back() {
        let r = std::panic::catch_unwind(|| with(Stage::default(), || panic!("a renderer")));
        assert!(r.is_err());
        assert_eq!(pose([0, 0, 0]), None);
    }
}
