//! `AllCreatePonderScenes`: which storyboards an item has, in the order they are registered.

use super::builder::Storyboard;
use super::scenes::{belts as b, fluids as f, kinetics as k, logic as l, processing as p};

/// `PonderStoryBoardEntry`.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// The items it is about, without `create:`.
    pub items: &'static [&'static str],
    /// The structure it plays on, `assets/create/ponder/<schematic>.nbt`.
    pub schematic: &'static str,
    pub board: Storyboard,
}

const fn e(items: &'static [&'static str], schematic: &'static str, board: Storyboard) -> Entry {
    Entry {
        items,
        schematic,
        board,
    }
}

const CASED: &[&str] = &[
    "shaft",
    "andesite_encased_shaft",
    "brass_encased_shaft",
    "andesite_casing",
    "brass_casing",
];
const HANDLES: &[&str] = &[
    "copper_valve_handle",
    "white_valve_handle",
    "orange_valve_handle",
    "magenta_valve_handle",
    "light_blue_valve_handle",
    "yellow_valve_handle",
    "lime_valve_handle",
    "pink_valve_handle",
    "gray_valve_handle",
    "light_gray_valve_handle",
    "cyan_valve_handle",
    "purple_valve_handle",
    "blue_valve_handle",
    "brown_valve_handle",
    "green_valve_handle",
    "red_valve_handle",
    "black_valve_handle",
];

/// The scenes ported so far, in navigation order.
pub const ENTRIES: &[Entry] = &[
    e(&["shaft"], "shaft/relay", k::shaft_as_relay),
    e(CASED, "shaft/encasing", k::shafts_can_be_encased),
    e(&["belt_connector"], "belt/connect", b::belt_connector),
    e(&["belt_connector"], "belt/directions", b::directions),
    e(&["belt_connector"], "belt/transport", b::transport),
    e(
        &["belt_connector", "andesite_casing", "brass_casing"],
        "belt/encasing",
        b::belts_can_be_encased,
    ),
    e(&["cogwheel"], "cog/small", k::cog_as_relay),
    e(
        &["cogwheel", "large_cogwheel"],
        "cog/speedup",
        k::cogs_speed_up,
    ),
    e(&["large_cogwheel"], "cog/large", k::large_cog_as_relay),
    e(
        &["cogwheel", "large_cogwheel"],
        "cog/encasing",
        k::cogwheels_can_be_encased,
    ),
    e(&["gearbox", "vertical_gearbox"], "gearbox", k::gearbox),
    e(&["clutch"], "clutch", k::clutch),
    e(&["gearshift"], "gearshift", k::gearshift),
    e(
        &["sequenced_gearshift"],
        "sequenced_gearshift",
        k::sequenced_gearshift,
    ),
    e(&["creative_motor"], "creative_motor", k::creative_motor),
    e(
        &["creative_motor"],
        "creative_motor_mojang",
        k::creative_motor_mojang,
    ),
    e(&["water_wheel"], "water_wheel", k::water_wheel),
    e(
        &["large_water_wheel"],
        "large_water_wheel",
        k::large_water_wheel,
    ),
    e(&["hand_crank"], "hand_crank", k::hand_crank),
    e(HANDLES, "valve_handle", k::valve_handle),
    e(
        &["rotation_speed_controller"],
        "speed_controller",
        k::speed_controller,
    ),
    e(&["speedometer"], "gauges", k::speedometer),
    e(&["stressometer"], "gauges", k::stressometer),
    e(&["millstone"], "millstone", p::millstone),
    e(&["crushing_wheel"], "crushing_wheel", p::crushing_wheels),
    e(&["basin"], "basin", p::basin),
    e(
        &["mechanical_mixer", "basin"],
        "mechanical_mixer/mixing",
        p::mixing,
    ),
    e(
        &["mechanical_press"],
        "mechanical_press/pressing",
        p::pressing,
    ),
    e(
        &["mechanical_press", "basin"],
        "mechanical_press/compacting",
        p::compacting,
    ),
    e(
        &["empty_blaze_burner"],
        "empty_blaze_burner",
        p::empty_blaze_burner,
    ),
    e(&["blaze_burner"], "blaze_burner", p::blaze_burner),
    e(&["depot"], "depot", b::depot),
    e(&["fluid_pipe"], "fluid_pipe/flow", f::pipe_flow),
    e(
        &["fluid_pipe"],
        "fluid_pipe/interaction",
        f::pipe_interaction,
    ),
    e(
        &["fluid_pipe", "copper_casing"],
        "fluid_pipe/encasing",
        f::pipe_encasing,
    ),
    e(&["mechanical_pump"], "mechanical_pump/flow", f::pump_flow),
    e(&["mechanical_pump"], "mechanical_pump/speed", f::pump_speed),
    e(&["fluid_valve"], "fluid_valve", f::valve),
    e(&["smart_fluid_pipe"], "smart_pipe", f::smart_pipe),
    e(&["fluid_tank"], "fluid_tank/storage", f::tank_storage),
    e(&["fluid_tank"], "fluid_tank/sizes", f::tank_sizes),
    e(
        &["creative_fluid_tank"],
        "fluid_tank/storage_creative",
        f::creative_tank,
    ),
    e(
        &["creative_fluid_tank"],
        "fluid_tank/sizes_creative",
        f::tank_sizes,
    ),
    e(&["hose_pulley"], "hose_pulley/intro", f::hose_intro),
    e(&["hose_pulley"], "hose_pulley/level", f::hose_level),
    e(&["hose_pulley"], "hose_pulley/infinite", f::hose_infinite),
    e(&["spout"], "spout", f::spout),
    e(&["item_drain"], "item_drain", f::item_drain),
    e(&["display_link"], "display_link", l::link),
    e(&["display_link"], "display_link_redstone", l::control),
    e(&["display_board"], "display_board", l::board),
    // The clipboard lesson shares the board's workbench, not its timeline.
    e(&["clipboard"], "display_board", l::clipboard),
    e(&["nixie_tube"], "nixie_tube", l::nixie),
    e(&["content_observer"], "smart_observer", l::observer),
    e(&["stockpile_switch"], "threshold_switch", l::threshold),
    e(&["redstone_link"], "redstone_link", l::wireless),
];

/// The storyboards of `item` (`create:shaft`).
pub fn scenes_for(item: &str) -> impl Iterator<Item = &'static Entry> {
    let name = item.strip_prefix("create:");
    ENTRIES
        .iter()
        .filter(move |e| name.is_some_and(|n| e.items.contains(&n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logic_subjects_use_registry_ids_and_share_only_the_intended_scenes() {
        let of = |item: &str| scenes_for(item).map(|s| s.schematic).collect::<Vec<_>>();
        assert_eq!(
            of("create:display_link"),
            ["display_link", "display_link_redstone"]
        );
        assert_eq!(of("create:content_observer"), ["smart_observer"]);
        assert_eq!(of("create:stockpile_switch"), ["threshold_switch"]);
        assert_eq!(of("create:redstone_link"), ["redstone_link"]);
        assert_eq!(of("create:nixie_tube"), ["nixie_tube"]);
        assert_eq!(of("create:clipboard"), ["display_board"]);
        assert_eq!(of("create:display_board"), ["display_board"]);
        assert!(of("create:fake_nixie_tube").is_empty());
        assert!(of("other:nixie_tube").is_empty());
    }

    #[test]
    fn an_item_has_its_scenes_in_java_s_order() {
        let of = |item| scenes_for(item).map(|e| e.schematic).collect::<Vec<_>>();
        assert_eq!(of("create:shaft"), ["shaft/relay", "shaft/encasing"]);
        assert_eq!(
            of("create:cogwheel"),
            ["cog/small", "cog/speedup", "cog/encasing"]
        );
        assert_eq!(
            of("create:large_cogwheel"),
            ["cog/speedup", "cog/large", "cog/encasing"]
        );
        assert_eq!(of("create:red_valve_handle"), ["valve_handle"]);
        assert_eq!(
            of("create:andesite_casing"),
            ["shaft/encasing", "belt/encasing"]
        );
        assert_eq!(
            of("create:belt_connector"),
            [
                "belt/connect",
                "belt/directions",
                "belt/transport",
                "belt/encasing"
            ]
        );
        assert_eq!(
            of("create:basin"),
            [
                "basin",
                "mechanical_mixer/mixing",
                "mechanical_press/compacting"
            ]
        );
        assert_eq!(
            of("create:fluid_pipe"),
            [
                "fluid_pipe/flow",
                "fluid_pipe/interaction",
                "fluid_pipe/encasing"
            ]
        );
        assert_eq!(of("create:copper_casing"), ["fluid_pipe/encasing"]);
        assert_eq!(
            of("create:hose_pulley"),
            [
                "hose_pulley/intro",
                "hose_pulley/level",
                "hose_pulley/infinite"
            ]
        );
        assert!(of("minecraft:shaft").is_empty());
        assert!(of("create:mechanical_arm").is_empty());
    }
}
