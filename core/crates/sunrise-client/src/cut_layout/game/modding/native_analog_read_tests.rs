//! `level_analog_output` and `level_item_frame_analog_output` on a server: what a comparator reads
//! of a block or a frame, a mod's answer included.
use super::native_entity_refs::tests::with_resident_game;
use mod_api::{
    AnalogOutputEvent, BlockPart, HasAnalogOutputEvent, Hooks, LevelHost, LevelRandomHost,
    LevelReadError, LevelRef, Registrar, RegistrationContext, WorldEpoch,
};
use sunrise_core::geometry::Direction::{East, North, South};
use sunrise_gameplay::game::ServerGame;
use sunrise_gameplay_common::game::chat_common::ChatCommonGameExt1 as _;
use sunrise_gameplay_common::game::native_entity_refs_common::NativeEntityRefsCommonGameExt1 as _;
use sunrise_sim::entities::ItemFrame;

fn set(game: &mut ServerGame<'_>, pos: [i32; 3], block: &str) {
    let registry = &game.common.pack.assets.registry;
    let state = registry.default_state(block).unwrap();
    game.common
        .world
        .set(pos[0], pos[1], pos[2], state)
        .unwrap();
}

#[test]
fn a_mod_reads_what_a_comparator_reads() {
    with_resident_game(|game| {
        let level = game.level(game.dim.id()).unwrap();
        game.build_registries();
        game.set_allow_commands(true);
        let at = [4, 70, 4];
        let read = |game: &mut ServerGame<'_>, command: &str| {
            assert!(game.run_command(command), "{command}");
            level.analog_output(game, at, East)
        };
        assert_eq!(read(game, "setblock 4 70 4 minecraft:stone"), Ok(None));
        assert_eq!(read(game, "setblock 4 70 4 minecraft:cake"), Ok(Some(14)));
        assert_eq!(
            read(game, "setblock 4 70 4 minecraft:cake[bites=1]"),
            Ok(Some(12))
        );
        assert_eq!(read(game, "setblock 4 70 4 minecraft:barrel"), Ok(Some(0)));
        for slot in 0..27 {
            let item = format!("item replace block 4 70 4 container.{slot} with minecraft:dirt 64");
            assert!(game.run_command(&item));
        }
        assert_eq!(level.analog_output(game, at, East), Ok(Some(15)));
    });
}

#[test]
fn what_is_out_of_reach_is_refused() {
    with_resident_game(|game| {
        let level = game.level(game.dim.id()).unwrap();
        let stale = LevelRef::new(WorldEpoch::new(level.epoch().get() + 1), level.dimension());
        let nether = LevelRef::new(level.epoch(), mod_api::DimensionKey::NETHER);
        let far = [1_000_000, 70, 4];
        let gone = Err(LevelReadError::Unavailable);
        assert_eq!(level.analog_output(game, far, East), gone);
        assert_eq!(level.analog_output(game, [4, 3_000, 4], East), gone);
        let here = [4, 70, 4];
        assert_eq!(
            stale.analog_output(game, here, East),
            Err(LevelReadError::Stale)
        );
        assert!(nether.analog_output(game, here, East).is_err());
        assert_eq!(stale.item_frame_analog_output(game, here, South), None);
    });
}

#[test]
fn a_frame_gives_its_turn() {
    with_resident_game(|game| {
        let level = game.level(game.dim.id()).unwrap();
        let at = [4, 70, 4];
        let frame = |id: u32, item: Option<&str>| ItemFrame {
            attachment_lifetime: Default::default(),
            join: Default::default(),
            id,
            pos: at,
            facing: 3,
            glow: false,
            item: item.map(|item| sunrise_sim::items::ItemStack::new(item, 1)),
            rotation: 3,
            drop_chance: 1.0,
            fixed: false,
            invisible: false,
            custom_name: None,
            random: sunrise_core::random::LegacyRandom::new(0),
            check_interval: 0,
            ticks: 0,
        };
        assert_eq!(level.item_frame_analog_output(game, at, South), None);
        game.entities.item_frames.push(frame(900, None));
        assert_eq!(level.item_frame_analog_output(game, at, South), Some(0));
        game.entities.item_frames[0] = frame(900, Some("minecraft:dirt"));
        assert_eq!(level.item_frame_analog_output(game, at, South), Some(4));
        assert_eq!(level.item_frame_analog_output(game, at, North), None);
        game.entities.item_frames.push(frame(901, None));
        assert_eq!(level.item_frame_analog_output(game, at, South), None);
    });
}

/// Stone that shows a comparator to the east of it 7.
struct Dial;

#[mod_api::sunrise_part]
impl BlockPart for Dial {
    fn has_analog_output(&self, _: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        event.output = true;
    }

    fn analog_output(&self, _: &mut dyn LevelRandomHost, event: &mut AnalogOutputEvent) {
        event.output = if event.face == West { 7 } else { 1 };
    }
}

use sunrise_core::geometry::Direction::West;

struct DialMod;

#[mod_api::__subscriptions]
impl Hooks for DialMod {
    fn register(&self, registrar: &mut dyn Registrar, _: &RegistrationContext) {
        let stone = registrar.block_key("minecraft:stone");
        registrar.block_part(stone, Dial);
    }
}

#[test]
fn a_mod_block_answers_through_its_part() {
    let mods: mod_api::Mods = vec![mod_api::ModEntry::new("dial", Box::new(DialMod))].into();
    sunrise_gameplay_common::game::api_values::install_parts(&mods).unwrap();
    mod_platform::__private::install(mods);
    with_resident_game(|game| {
        let level = game.level(game.dim.id()).unwrap();
        set(game, [4, 70, 4], "minecraft:stone");
        // `East` leads from the one who asks to the block: it reads its west side.
        assert_eq!(level.analog_output(game, [4, 70, 4], East), Ok(Some(7)));
        assert_eq!(level.analog_output(game, [4, 70, 4], North), Ok(Some(1)));
    });
}
