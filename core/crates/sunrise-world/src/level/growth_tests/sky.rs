//! Snow, ice and thaw by a policy of the embedding game.
use super::*;

const COLUMN: BlockPos = BlockPos::new(0, 64, 0);
const GROUND: BlockPos = BlockPos::new(0, 63, 0);

const MILD: SkyAnswer = SkyAnswer {
    snows: false,
    freezes: false,
    thaws: false,
    layers: 1,
};
const COLD: SkyAnswer = SkyAnswer {
    snows: true,
    ..MILD
};
const FROST: SkyAnswer = SkyAnswer {
    freezes: true,
    ..COLD
};
const SPRING: SkyAnswer = SkyAnswer {
    thaws: true,
    ..MILD
};

/// Grass in the rain under this policy.
fn plains(sky: Option<SkyAnswer>) -> World {
    let mut w = World::new(fixture(), 1);
    w.floor("grass_block", 2);
    w.level.raining = true;
    w.level.sky = sky;
    w
}

impl World {
    /// The weather visits the column at 0, 0 so many times.
    fn visit(&mut self, times: usize) {
        for _ in 0..times {
            let pos = BlockPos::new(0, 70, 0);
            let b = &self.f.behaviours;
            b.tick_precipitation(&mut self.level, &mut self.ticks, pos);
        }
    }

    fn layers(&self) -> i32 {
        let state = self.level.block_state(COLUMN);
        let state = self.f.registry.state(state).unwrap();
        match state.properties.get("layers") {
            Some(layers) => layers.parse().unwrap(),
            None => 0,
        }
    }

    fn lay(&mut self, layers: &str) {
        let snow = self.id("snow", &[("layers", layers)]);
        self.put(COLUMN, snow);
    }

    fn precipitation(&self) -> PrecipitationKind {
        let info = self.level.precipitation(BlockPos::new(0, 70, 0));
        info.unwrap().kind
    }
}

#[test]
#[ignore = "daily"]
fn without_a_policy_a_column_is_as_before() {
    let mut w = plains(None);
    w.visit(5);
    assert_eq!(w.layers(), 0);
    assert_eq!(w.precipitation(), PrecipitationKind::Rain);
    w.level.biome = "minecraft:snowy_plains";
    w.visit(5);
    assert_eq!(w.layers(), 1);
    w.level.biome = "minecraft:plains";
    w.visit(5);
    assert_eq!(w.layers(), 1, "nothing thaws by itself");
    assert!(w.level.notes.is_empty());
}

#[test]
#[ignore = "daily"]
fn a_policy_turns_rain_into_snow() {
    let mut w = plains(Some(COLD));
    assert_eq!(w.precipitation(), PrecipitationKind::Snow);
    let b = &w.f.behaviours;
    assert!(!b.is_raining_at(&w.level, COLUMN));
    w.visit(3);
    assert_eq!(w.layers(), 1);
    let asked = w.level.sky_asked.borrow().clone();
    assert!(asked.contains(&("minecraft:plains".to_owned(), COLUMN)));

    let mut w = plains(Some(MILD));
    w.level.biome = "minecraft:snowy_plains";
    assert_eq!(w.precipitation(), PrecipitationKind::Rain);
    let b = &w.f.behaviours;
    assert!(b.is_raining_at(&w.level, COLUMN));
    w.visit(3);
    assert_eq!(w.layers(), 0);
}

#[test]
#[ignore = "daily"]
fn a_dry_biome_stays_dry() {
    let mut w = plains(Some(COLD));
    w.level.biome = "minecraft:desert";
    assert_eq!(w.precipitation(), PrecipitationKind::None);
    w.visit(3);
    assert_eq!(w.layers(), 0);
}

#[test]
#[ignore = "daily"]
fn drifts_grow_to_the_layers_of_the_policy() {
    let storm = SkyAnswer { layers: 4, ..COLD };
    for (rule, want) in [(0, 0), (1, 4), (6, 6), (8, 8)] {
        let mut w = plains(Some(storm));
        w.level.max_snow = rule;
        w.visit(12);
        assert_eq!(w.layers(), want, "rule {rule}");
    }
}

#[test]
#[ignore = "daily"]
fn a_thaw_takes_one_layer_a_draw() {
    let mut w = plains(Some(SPRING));
    w.level.raining = false;
    w.lay("3");
    for want in [2, 1, 0, 0] {
        w.visit(1);
        assert_eq!(w.layers(), want);
    }
    assert_eq!(w.name(COLUMN), "minecraft:air");
    assert_eq!(w.name(GROUND), "minecraft:grass_block");
    let dropped = |e: &LevelEvent| {
        matches!(
            e,
            LevelEvent::BlockEvent {
                kind: "pop_block_item" | "drop_resources",
                ..
            }
        )
    };
    assert!(!w.level.events.iter().any(dropped));
}

#[test]
#[ignore = "daily"]
fn a_snow_block_never_melts() {
    let mut w = plains(Some(SPRING));
    let block = w.id("snow_block", &[]);
    w.put(COLUMN, block);
    w.visit(5);
    assert_eq!(w.name(COLUMN), "minecraft:snow_block");
}

#[test]
#[ignore = "daily"]
fn only_noted_ice_melts() {
    let mut w = plains(Some(SPRING));
    let ice = w.id("ice", &[]);
    w.put(GROUND, ice);
    w.visit(3);
    assert_eq!(w.name(GROUND), "minecraft:ice");
    w.level.melts = true;
    w.visit(3);
    assert_eq!(w.level.block_state(GROUND), w.id("water", &[]));
    assert_eq!(w.level.notes, [(GROUND, IceNote::Gone)]);
}

#[test]
#[ignore = "daily"]
fn freezing_is_noted_once() {
    let mut w = plains(Some(FROST));
    w.level.raining = false;
    let water = w.id("water", &[]);
    w.put(GROUND, water);
    w.visit(3);
    assert_eq!(w.name(GROUND), "minecraft:ice");
    assert_eq!(w.level.notes, [(GROUND, IceNote::Froze)]);

    // The ice of the game's own rule is nobody's.
    let mut w = plains(None);
    w.level.biome = "minecraft:snowy_plains";
    w.put(GROUND, water);
    w.visit(1);
    assert_eq!(w.name(GROUND), "minecraft:ice");
    assert!(w.level.notes.is_empty());
}

#[test]
#[ignore = "daily"]
fn a_policy_without_frost_keeps_water_open_in_a_snowy_biome() {
    let mut w = plains(Some(COLD));
    w.level.biome = "minecraft:snowy_plains";
    let water = w.id("water", &[]);
    w.put(GROUND, water);
    w.visit(3);
    assert_eq!(w.name(GROUND), "minecraft:water");
}

#[test]
#[ignore = "daily"]
fn rails_farmland_and_crops_stay_clear() {
    let storm = SkyAnswer { layers: 4, ..COLD };
    for (ground, on_it) in [
        ("stone", Some("rail")),
        ("farmland", None),
        ("farmland", Some("wheat")),
        ("oak_slab", None),
        ("grass_block", Some("dandelion")),
    ] {
        let mut w = plains(Some(storm));
        let ground = w.id(ground, &[]);
        w.put(GROUND, ground);
        let above = on_it.map(|name| w.id(name, &[]));
        if let Some(state) = above {
            w.put(COLUMN, state);
        }
        w.visit(5);
        assert_eq!(w.level.block_state(GROUND), ground);
        assert_eq!(w.level.blocks.get(&COLUMN).copied(), above, "{on_it:?}");
    }
}

impl World {
    fn settle(&mut self, is_snowy: bool) -> bool {
        let pos = BlockPos::new(0, 70, 0);
        let b = &self.f.behaviours;
        b.settle_snow(&mut self.level, &mut self.ticks, pos, is_snowy)
    }
}

#[test]
#[ignore = "daily"]
fn a_column_nobody_saw_gets_one_layer() {
    let mut w = plains(Some(COLD));
    w.level.raining = false;
    assert!(w.settle(true));
    assert_eq!(w.layers(), 1);
    let grass = w.f.registry.state(w.level.block_state(GROUND)).unwrap();
    assert_eq!(grass.properties["snowy"], "true");
    assert!(!w.settle(true), "it has its snow");
    w.lay("3");
    assert!(!w.settle(true));
    assert_eq!(w.layers(), 3);
}

#[test]
#[ignore = "daily"]
fn a_layer_is_only_laid_where_it_may_fall() {
    for ground in ["ice", "farmland", "oak_slab"] {
        let mut w = plains(Some(COLD));
        let state = w.id(ground, &[]);
        w.put(GROUND, state);
        assert!(!w.settle(true), "{ground}");
    }
    let mut w = plains(Some(COLD));
    w.level.max_snow = 0;
    assert!(!w.settle(true));
    let mut w = plains(Some(COLD));
    w.level.biome = "minecraft:desert";
    assert!(!w.settle(true));
}

#[test]
#[ignore = "daily"]
fn a_column_nobody_saw_loses_all_its_snow_and_noted_ice() {
    let mut w = plains(Some(SPRING));
    w.lay("4");
    assert!(w.settle(false));
    assert_eq!(w.layers(), 0);
    let ice = w.id("ice", &[]);
    w.put(GROUND, ice);
    assert!(!w.settle(false));
    w.level.melts = true;
    assert!(w.settle(false));
    assert_eq!(w.name(GROUND), "minecraft:water");
    assert_eq!(w.level.notes, [(GROUND, IceNote::Gone)]);
    let block = w.id("snow_block", &[]);
    w.put(COLUMN, block);
    assert!(!w.settle(false));
}
