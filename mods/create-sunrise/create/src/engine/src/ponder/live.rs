//! Scenes of other mods. Such a scene may have a living part: rules of that mod which change the
//! scene's blocks each tick and draw those that the game cannot draw here.

use super::builder::{Storyboard, compile};
use super::geom::{Aabb, Pos, V3};
use super::scene::Scene;
use super::world::{State, World};

/// A rectangle in the scene's blocks, where its section stands before it moves.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveFace {
    pub corners: [V3; 4],
    /// Shaded already; the fade of its section comes over it.
    pub rgb: u32,
    /// The sprite's name, or None for a flat colour.
    pub sprite: Option<String>,
    /// Each corner's place in the sprite, 0 to 1.
    pub uv: [[f32; 2]; 4],
}

/// What goes on in a scene by itself. It is told all from the start again when the scene is
/// rewound, so it must do the same each time.
pub trait Live {
    /// The scene begins anew; its world is as it was built.
    fn begin(&mut self, world: &mut World);
    /// One tick, after the storyboard's instructions in it.
    fn tick(&mut self, world: &mut World);
    /// Whether it draws such a block itself: the game is not given it.
    fn draws(&self, state: &State) -> bool;
    /// What is seen of the block at `at`, one of those that it draws.
    fn faces(&self, world: &World, at: Pos) -> Vec<LiveFace>;
    /// The boxes of that block, 0 to 1.
    fn boxes(&self, world: &World, at: Pos) -> Vec<Aabb>;
    /// The item that block is known by.
    fn item(&self, world: &World, at: Pos) -> Option<String>;
}

/// A scene of another mod.
#[derive(Clone, Copy)]
pub struct Foreign {
    /// The ids of the items it is about.
    pub items: &'static [&'static str],
    /// Its texts are `<namespace>.ponder.<scene>.header` and `.text_<n>`.
    pub namespace: &'static str,
    pub build: fn(&mut World),
    pub board: Storyboard,
    pub live: fn() -> Box<dyn Live>,
}

impl Foreign {
    /// The scene, ready for its first tick.
    pub fn scene(&self) -> Scene {
        let mut scene = compile(World::built(self.build), self.board);
        scene.namespace = self.namespace;
        scene.live = Some((self.live)());
        scene.begin();
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ponder::geom::{at, v3};

    /// Counts the ticks in a block of its own, and notes when it first saw a stone.
    #[derive(Default)]
    struct Counter {
        ticks: u32,
        saw: Option<u32>,
    }

    const OWN: Pos = at(0, 1, 0);

    impl Live for Counter {
        fn begin(&mut self, _: &mut World) {
            *self = Counter::default();
        }
        fn tick(&mut self, world: &mut World) {
            self.ticks += 1;
            if world.state(at(1, 1, 0)).is_some() {
                self.saw.get_or_insert(self.ticks);
            }
            let saw = self.saw.unwrap_or(0);
            let state = State::of("test:own").with("n", self.ticks);
            world.put(OWN, state.with("saw", saw));
        }
        fn draws(&self, state: &State) -> bool {
            state.name == "test:own"
        }
        fn faces(&self, _: &World, _: Pos) -> Vec<LiveFace> {
            Vec::new()
        }
        fn boxes(&self, _: &World, _: Pos) -> Vec<Aabb> {
            vec![Aabb::new(v3(0.0, 0.0, 0.0), v3(1.0, 0.5, 1.0))]
        }
        fn item(&self, _: &World, _: Pos) -> Option<String> {
            None
        }
    }

    const FOREIGN: Foreign = Foreign {
        items: &["test:thing"],
        namespace: "test",
        build: |w| {
            w.put(at(0, 0, 0), State::of("minecraft:stone"));
            w.put(OWN, State::of("test:own"));
            // Room for the stone: nothing can be set outside the world.
            w.put(at(1, 1, 0), State::air());
        },
        board: |scene, util| {
            let all = util.select().everywhere();
            scene
                .world()
                .show_section(all, crate::ponder::geom::Face::Up);
            scene.idle(5);
            let stone = State::of("minecraft:stone");
            scene.world().set_block(at(1, 1, 0), stone, false);
            scene.idle(60);
        },
        live: || Box::<Counter>::default(),
    };

    fn own(s: &Scene, key: &str) -> Option<String> {
        s.world.state(OWN)?.get(key).map(str::to_owned)
    }

    #[test]
    fn a_rewound_scene_is_as_it_was() {
        let mut s = FOREIGN.scene();
        (0..50).for_each(|_| s.tick());
        assert_eq!(own(&s, "n").as_deref(), Some("50"));
        s.seek_to(30);
        assert_eq!(own(&s, "n").as_deref(), Some("30"));
    }

    #[test]
    fn the_living_part_sees_what_the_storyboard_did_in_the_same_tick() {
        let mut s = FOREIGN.scene();
        let stands = |s: &Scene| s.world.state(at(1, 1, 0)).is_some();
        for _ in 0..60 {
            if stands(&s) {
                break;
            }
            s.tick();
        }
        assert!(stands(&s));
        let n = own(&s, "n").expect("it was ticked");
        assert_eq!(own(&s, "saw"), Some(n));
    }

    #[test]
    fn what_was_built_comes_back() {
        let mut w = World::built(FOREIGN.build);
        w.put(at(0, 0, 0), State::air());
        w.put(at(3, 3, 3), State::of("minecraft:stone"));
        w.restore();
        assert_eq!(w.size(), [2, 2, 1]);
        assert_eq!(w.state(at(0, 0, 0)).unwrap().name, "minecraft:stone");
    }

    #[test]
    fn a_ray_finds_a_living_block_by_its_own_boxes() {
        let mut s = FOREIGN.scene();
        s.plate_size = 0;
        (0..30).for_each(|_| s.tick());
        let ray = |y| s.block_at(v3(0.5, y, -3.0), v3(0.5, y, 3.0), 1.0, &|_| Vec::new());
        assert_eq!(ray(1.25), Some(OWN));
        assert_eq!(ray(1.75), None, "over its box");
    }
}
