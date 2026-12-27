//! Machines that process items, ported from Create 6.0.10's `ProcessingScenes` (MIT, the Create Team).

use super::super::builder::{SceneBuilder, Util};
use super::super::geom::{Face, at, v3};
use super::super::scene::{Emitter, Palette, Pointing};
use super::super::world::State;
use crate::press::Mode;

pub fn millstone(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("millstone", "Processing Items in the Millstone");
    scene.configure_base_plate(0, 0, 5);
    let belt = util
        .select()
        .from_to(at(1, 1, 5), at(0, 1, 2))
        .add(util.select().position(at(1, 2, 2)));
    let belt_cog = util.select().position(at(2, 0, 5));
    scene
        .world()
        .show_section(util.select().layer(0).subtract(belt_cog.clone()), Face::Up);
    let millstone = at(2, 2, 2);
    let millstone_select = util.select().position(at(2, 2, 2));
    let cogs = util.select().from_to(at(3, 1, 2), at(3, 2, 2));
    scene
        .world()
        .set_kinetic_speed(millstone_select.clone(), 0.0);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(4, 1, 3)), Face::Down);
    scene
        .world()
        .show_section(util.select().position(at(2, 1, 2)), Face::Down);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().position(millstone), Face::Down);
    scene.idle(10);
    let millstone_top = util.vector().top_of(millstone);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .text("Millstones process items by grinding them")
        .point_at(millstone_top)
        .place_near_target();
    scene.idle(70);
    scene.world().show_section(cogs.clone(), Face::Down);
    scene.idle(10);
    scene
        .world()
        .set_kinetic_speed(millstone_select.clone(), 32.0);
    scene.effects().indicate_success(millstone);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .colored(Palette::Green)
        .text("They can be powered from the side using cogwheels")
        .point_at(util.vector().top_of(millstone.east()))
        .place_near_target();
    scene.idle(70);
    let item_stack = "minecraft:wheat";
    let entity_spawn = util.vector().top_of(millstone.above_by(3));
    let entity1 = scene
        .world()
        .create_item_entity(entity_spawn, v3(0.0, 0.2, 0.0), item_stack);
    scene.idle(18);
    scene.world().discard_entity(entity1);
    scene.world().set_grinding(millstone, Some(item_stack));
    scene.idle(10);
    scene
        .overlay()
        .show_controls(millstone_top, Pointing::Down, 30)
        .with_item(item_stack);
    scene.idle(7);
    scene
        .overlay()
        .show_text(40)
        .attach_key_frame()
        .text("Throw or Insert items at the top")
        .point_at(millstone_top)
        .place_near_target();
    scene.idle(60);
    scene.world().set_grinding(millstone, None);
    scene
        .overlay()
        .show_text(50)
        .text("After some time, the result can be obtained via Right-click")
        .point_at(util.vector().block_surface(millstone, Face::West))
        .place_near_target();
    scene.idle(60);
    let flour = "create:wheat_flour";
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(millstone, Face::North),
            Pointing::Right,
            40,
        )
        .right_click()
        .with_item(flour);
    scene.idle(50);
    scene.add_keyframe();
    scene.world().show_section(belt_cog.clone(), Face::Up);
    scene.world().show_section(belt.clone(), Face::East);
    scene.idle(15);
    let belt_pos = at(1, 1, 2);
    scene
        .world()
        .create_item_on_belt(belt_pos, Face::East, flour);
    scene.idle(15);
    scene
        .world()
        .create_item_on_belt(belt_pos, Face::East, "minecraft:wheat_seeds");
    scene.idle(20);
    scene
        .overlay()
        .show_text(50)
        .text("The outputs can also be extracted by automation")
        .point_at(
            util.vector()
                .block_surface(millstone, Face::West)
                .add(-0.5, 0.4, 0.0),
        )
        .place_near_target();
    scene.idle(60);
}

pub fn crushing_wheels(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("crushing_wheels", "Processing Items with Crushing Wheels");
    scene.configure_base_plate(0, 0, 5);
    scene.scale_scene_view(0.9);
    let wheels = util.select().from_to(at(3, 2, 2), at(1, 2, 2));
    let kinetics = util.select().from_to(at(0, 1, 5), at(4, 1, 3));
    let kinetics2 = util.select().from_to(at(0, 2, 5), at(4, 2, 3));
    let belt_cog = util.select().position(at(5, 0, 1));
    scene.world().set_kinetic_speed(wheels.clone(), 0.0);
    scene.world().set_block(at(2, 3, 2), State::air(), false);
    scene
        .world()
        .show_section(util.select().layer(0).subtract(belt_cog.clone()), Face::Up);
    scene.idle(5);
    let belt = util
        .select()
        .from_to(at(4, 1, 2), at(4, 4, 2))
        .add(util.select().from_to(at(4, 3, 3), at(4, 4, 3)))
        .add(util.select().position(at(3, 3, 2)))
        .add(util.select().position(at(2, 3, 2)));
    let bottom_belt = util
        .select()
        .from_to(at(5, 1, 0), at(2, 1, 0))
        .add(util.select().from_to(at(2, 1, 2), at(2, 1, 1)));
    let center = at(2, 2, 2);
    let w_wheel = util.select().position(center.west());
    let e_wheel = util.select().position(center.east());
    scene.world().show_section(w_wheel.clone(), Face::South);
    scene.idle(3);
    scene.world().show_section(e_wheel.clone(), Face::South);
    scene.idle(10);
    let center_top = util.vector().top_of(center);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .text("A pair of Crushing Wheels can grind items very effectively")
        .point_at(center_top)
        .place_near_target();
    scene.idle(70);
    scene.world().show_section(kinetics.clone(), Face::Down);
    scene.idle(3);
    scene.world().show_section(kinetics2.clone(), Face::Down);
    scene.world().set_kinetic_speed(w_wheel.clone(), -16.0);
    scene.world().set_kinetic_speed(e_wheel.clone(), 16.0);
    scene.idle(5);
    scene.effects().rotation_direction_indicator(center.west());
    scene.effects().rotation_direction_indicator(center.east());
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .text("Their Rotational Input has to make them spin into each other")
        .point_at(util.vector().block_surface(center.west(), Face::North))
        .place_near_target();
    scene.idle(40);
    scene.effects().rotation_direction_indicator(center.west());
    scene.effects().rotation_direction_indicator(center.east());
    scene.idle(30);
    let input = "minecraft:gold_ore";
    let output = "minecraft:raw_gold";
    let entity_spawn = util.vector().top_of(center.above_by(2));
    let entity1 = scene
        .world()
        .create_item_entity(entity_spawn, v3(0.0, 0.2, 0.0), input);
    scene.idle(18);
    scene.world().discard_entity(entity1);
    let block_space = Emitter::CrumbsWithin(input.to_owned(), v3(0.0, 0.0, 0.0));
    scene.effects().emit_particles(
        util.vector().center_of(center).add(0.0, -0.2, 0.0),
        block_space.clone(),
        3.0,
        40,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_controls(center_top, Pointing::Down, 30)
        .with_item(input);
    scene.idle(7);
    scene
        .overlay()
        .show_text(50)
        .attach_key_frame()
        .text("Items thrown or inserted into the top will get processed")
        .point_at(center_top)
        .place_near_target();
    scene.idle(60);
    scene
        .world()
        .create_item_entity(center_top.add(0.0, -1.4, 0.0), v3(0.0, 0.0, 0.0), output);
    scene.idle(10);
    scene
        .world()
        .create_item_entity(center_top.add(0.0, -1.4, 0.0), v3(0.0, 0.0, 0.0), output);
    scene
        .overlay()
        .show_controls(center_top.add(0.0, -2.0, 0.0), Pointing::Up, 30)
        .with_item(output);
    scene.idle(40);
    scene
        .world()
        .restore_blocks(util.select().position(at(2, 3, 2)));
    scene.world().show_section(belt.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(belt_cog.clone(), Face::Up);
    scene.idle(5);
    scene.world().discard_item_entities();
    scene.world().show_section(bottom_belt.clone(), Face::South);
    scene.idle(5);
    scene
        .overlay()
        .show_text(50)
        .attach_key_frame()
        .text("Items can be inserted and picked up through automated means as well")
        .point_at(center_top.add(0.0, 0.5, 0.0))
        .place_near_target();
    scene.idle(40);
    for i in 0..5 {
        if i < 4 {
            scene
                .world()
                .create_item_on_belt(at(4, 4, 2), Face::East, input);
        }
        scene.idle(15);
        if i < 3 {
            scene
                .world()
                .create_item_on_belt(at(4, 4, 2), Face::East, input);
        }
        scene.idle(15);
        if i > 0 {
            scene
                .world()
                .create_item_on_belt(center.below(), Face::Up, output);
            scene.idle(15);
            scene
                .world()
                .create_item_on_belt(center.below(), Face::Up, output);
        }
        scene.world().remove_items_from_belt(at(3, 3, 2));
        if i < 4 {
            scene.effects().emit_particles(
                util.vector().center_of(center).add(0.0, -0.2, 0.0),
                block_space.clone(),
                3.0,
                28,
            );
        }
        if i == 0 {
            scene.mark_as_finished();
        }
    }
}

pub fn pressing(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "mechanical_press",
        "Processing Items with the Mechanical Press",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    let depot = scene
        .world()
        .show_independent_section(util.select().position(at(2, 1, 1)), Face::Down);
    scene.world().move_section(depot, v3(0.0, 0.0, 1.0), 0);
    scene.idle(10);
    let press_s = util.select().position(at(2, 3, 2));
    let press_pos = at(2, 3, 2);
    let depot_pos = at(2, 1, 1);
    scene.world().set_kinetic_speed(press_s.clone(), 0.0);
    scene.world().show_section(press_s.clone(), Face::Down);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().from_to(at(2, 1, 3), at(2, 1, 5)), Face::North);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(2, 2, 3)), Face::South);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(2, 3, 3)), Face::North);
    scene.world().set_kinetic_speed(press_s.clone(), -32.0);
    scene.effects().indicate_success(press_pos);
    scene.idle(10);
    let press_side = util.vector().block_surface(press_pos, Face::West);
    scene
        .overlay()
        .show_text(60)
        .point_at(press_side)
        .place_near_target()
        .attach_key_frame()
        .text("The Mechanical Press can process items provided beneath it");
    scene.idle(70);
    scene
        .overlay()
        .show_text(60)
        .point_at(press_side.add(0.0, -2.0, 0.0))
        .place_near_target()
        .text("The Input items can be dropped or placed on a Depot under the Press");
    scene.idle(50);
    let copper = "minecraft:copper_ingot";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::North, copper);
    let depot_center = util.vector().center_of(depot_pos.south());
    scene
        .overlay()
        .show_controls(depot_center, Pointing::Up, 30)
        .with_item(copper);
    scene.idle(10);
    scene.world().start_press(press_pos, Mode::Belt);
    scene.idle(30);
    scene
        .world()
        .pressing_particles(depot_center.add(0.0, 8.0 / 16.0, 0.0), copper);
    scene.world().remove_items_from_belt(depot_pos);
    let sheet = "create:copper_sheet";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::Up, sheet);
    scene.idle(10);
    scene
        .overlay()
        .show_controls(depot_center, Pointing::Up, 50)
        .with_item(sheet);
    scene.idle(60);
    scene.world().hide_independent_section(depot, Face::North);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(0, 1, 3), at(0, 2, 3)), Face::Down);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().from_to(at(4, 1, 2), at(0, 2, 2)), Face::South);
    scene.idle(20);
    let belt_pos = at(0, 1, 2);
    scene
        .overlay()
        .show_text(40)
        .point_at(util.vector().block_surface(belt_pos, Face::West))
        .place_near_target()
        .attach_key_frame()
        .text("When items are provided on a belt...");
    scene.idle(30);
    let mut ingot = scene
        .world()
        .create_item_on_belt(belt_pos, Face::South, copper);
    scene.idle(15);
    let mut ingot2 = scene
        .world()
        .create_item_on_belt(belt_pos, Face::South, copper);
    scene.idle(15);
    scene.world().stall_belt_item(ingot, true);
    scene.world().start_press(press_pos, Mode::Belt);
    scene
        .overlay()
        .show_text(50)
        .point_at(press_side)
        .place_near_target()
        .attach_key_frame()
        .text("The Press will hold and process them automatically");
    scene.idle(30);
    scene
        .world()
        .pressing_particles(depot_center.add(0.0, 8.0 / 16.0, 0.0), copper);
    scene.world().remove_items_from_belt(press_pos.below_by(2));
    ingot = scene
        .world()
        .create_item_on_belt(press_pos.below_by(2), Face::Up, sheet);
    scene.world().stall_belt_item(ingot, true);
    scene.idle(15);
    scene.world().stall_belt_item(ingot, false);
    scene.idle(15);
    scene.world().stall_belt_item(ingot2, true);
    scene.world().start_press(press_pos, Mode::Belt);
    scene.idle(30);
    scene
        .world()
        .pressing_particles(depot_center.add(0.0, 8.0 / 16.0, 0.0), copper);
    scene.world().remove_items_from_belt(press_pos.below_by(2));
    ingot2 = scene
        .world()
        .create_item_on_belt(press_pos.below_by(2), Face::Up, sheet);
    scene.world().stall_belt_item(ingot2, true);
    scene.idle(15);
    scene.world().stall_belt_item(ingot2, false);
}

pub fn mixing(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "mechanical_mixer",
        "Processing Items with the Mechanical Mixer",
    );
    scene.configure_base_plate(0, 0, 5);
    scene
        .world()
        .set_block(at(1, 1, 2), State::of("create:andesite_casing"), false);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 4, 3), at(1, 1, 5)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 1, 2)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 2, 2)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 4, 2)), Face::South);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 1), at(1, 1, 1)), Face::South);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 5), at(3, 1, 2)), Face::South);
    scene.idle(20);
    let basin = at(1, 2, 2);
    let press_pos = at(1, 4, 2);
    let basin_side = util.vector().block_surface(basin, Face::West);
    let blue = "minecraft:blue_dye";
    let red = "minecraft:red_dye";
    let purple = "minecraft:purple_dye";
    scene
        .overlay()
        .show_text(60)
        .point_at(basin_side)
        .place_near_target()
        .attach_key_frame()
        .text("With a Mixer and Basin, some Crafting Recipes can be automated");
    scene.idle(40);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin), Pointing::Left, 30)
        .with_item(blue);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin), Pointing::Right, 30)
        .with_item(red);
    scene.idle(30);
    scene.world().start_mixer(press_pos);
    scene.world().create_item_on_belt_like(basin, Face::Up, red);
    scene
        .world()
        .create_item_on_belt_like(basin, Face::Up, blue);
    scene.idle(80);
    scene.world().show_basin_output(basin, purple);
    scene.idle(4);
    scene
        .world()
        .create_item_on_belt(at(1, 1, 1), Face::Up, purple);
    scene.idle(30);
    scene
        .overlay()
        .show_text(80)
        .point_at(basin_side)
        .place_near_target()
        .attach_key_frame()
        .text("Available recipes include any Shapeless Crafting Recipe, plus a couple extra ones");
    scene.idle(80);
    scene.rotate_camera_y(-30.0);
    scene.idle(10);
    scene.world().set_block(
        at(1, 1, 2),
        State::of("create:blaze_burner").with("blaze", "kindled"),
        true,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(80)
        .point_at(basin_side.add(0.0, -1.0, 0.0))
        .place_near_target()
        .text("Some of those recipes may require the heat of a Blaze Burner");
    scene.idle(40);
    scene.rotate_camera_y(30.0);
    scene.idle(60);
    let filter_pos = v3(1.0, 2.75, 2.5);
    scene
        .overlay()
        .show_filter_slot_input(filter_pos, Face::West, 100);
    scene
        .overlay()
        .show_text(100)
        .point_at(filter_pos)
        .place_near_target()
        .attach_key_frame()
        .text("The filter slot can be used in case two recipes are conflicting.");
    scene.idle(80);
}

pub fn compacting(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "mechanical_press_compacting",
        "Compacting items with the Mechanical Press",
    );
    scene.configure_base_plate(0, 0, 5);
    scene
        .world()
        .set_block(at(1, 1, 2), State::of("create:andesite_casing"), false);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 4, 3), at(1, 1, 5)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 1, 2)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 2, 2)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 4, 2)), Face::South);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 1), at(1, 1, 1)), Face::South);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 5), at(3, 1, 2)), Face::South);
    scene.idle(20);
    let basin = at(1, 2, 2);
    let press_pos = at(1, 4, 2);
    let basin_side = util.vector().block_surface(basin, Face::West);
    let copper = "minecraft:copper_ingot";
    let copper_block = "minecraft:copper_block";
    scene
        .overlay()
        .show_text(60)
        .point_at(basin_side)
        .place_near_target()
        .attach_key_frame()
        .text("Pressing items held in a Basin will cause them to be Compacted");
    scene.idle(40);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin), Pointing::Down, 30)
        .with_item(copper);
    scene.idle(30);
    scene.world().start_press(press_pos, Mode::Basin);
    scene.idle(30);
    scene
        .world()
        .compacting_particles(util.vector().center_of(basin), copper);
    scene.world().show_basin_output(basin, copper_block);
    scene.idle(4);
    scene
        .world()
        .create_item_on_belt(at(1, 1, 1), Face::Up, copper_block);
    scene.idle(30);
    scene
        .overlay()
        .show_text(80)
        .point_at(basin_side)
        .place_near_target()
        .attach_key_frame()
        .text(
            "Compacting includes any filled 2x2 or 3x3 Crafting Recipe, plus a couple extra ones",
        );
    scene.idle(30);
    let log = "minecraft:oak_log";
    let bark = "minecraft:oak_wood";
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin), Pointing::Down, 30)
        .with_item(log);
    scene.idle(30);
    scene.world().start_press(press_pos, Mode::Basin);
    scene.idle(30);
    scene
        .world()
        .compacting_particles(util.vector().center_of(basin), log);
    scene.world().show_basin_output(basin, bark);
    scene.idle(4);
    scene
        .world()
        .create_item_on_belt(at(1, 1, 1), Face::Up, bark);
    scene.idle(30);
    scene.rotate_camera_y(-30.0);
    scene.idle(10);
    scene.world().set_block(
        at(1, 1, 2),
        State::of("create:blaze_burner").with("blaze", "kindled"),
        true,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(80)
        .point_at(basin_side.add(0.0, -1.0, 0.0))
        .place_near_target()
        .text("Some of those recipes may require the heat of a Blaze Burner");
    scene.idle(40);
    scene.rotate_camera_y(30.0);
    scene.idle(60);
    let filter_pos = v3(1.0, 2.75, 2.5);
    scene
        .overlay()
        .show_filter_slot_input(filter_pos, Face::West, 100);
    scene
        .overlay()
        .show_text(100)
        .point_at(filter_pos)
        .place_near_target()
        .attach_key_frame()
        .text("The filter slot can be used in case two recipes are conflicting.");
    scene.idle(80);
}

pub fn empty_blaze_burner(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("empty_blaze_burner", "Using Empty Blaze Burners");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(10);
    let center = at(2, 0, 2);
    scene
        .world()
        .create_entity("minecraft:blaze", util.vector().top_of(center), 180.0);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(
            util.vector().center_of(center.above_by(2)),
            Pointing::Down,
            40,
        )
        .right_click()
        .with_item("create:empty_blaze_burner");
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .text("Right-click a Blaze with the empty burner to capture it")
        .attach_key_frame()
        .point_at(util.vector().block_surface(center.above_by(2), Face::West))
        .place_near_target();
    scene.idle(50);
    scene.world().discard_entities("minecraft:blaze");
    scene.idle(20);
    scene
        .world()
        .show_section(util.select().position(at(2, 1, 2)), Face::Down);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(util.vector().top_of(center.above()), Pointing::Down, 40)
        .right_click()
        .with_item("create:empty_blaze_burner");
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .text("Alternatively, Blazes can be collected from their Spawners directly")
        .attach_key_frame()
        .point_at(util.vector().block_surface(center.above(), Face::West))
        .place_near_target();
    scene.idle(50);
    scene
        .world()
        .hide_section(util.select().position(at(2, 1, 2)), Face::Up);
    scene.idle(20);
    scene
        .world()
        .show_section(util.select().position(at(1, 1, 2)), Face::Down);
    scene.idle(20);
    scene
        .world()
        .modify_block(at(1, 1, 2), |s| s.with("blaze", "kindled"), false);
    scene
        .overlay()
        .show_text(70)
        .text("You now have an ideal heat source for various machines")
        .attach_key_frame()
        .point_at(
            util.vector()
                .block_surface(center.west().above(), Face::West),
        )
        .place_near_target();
    scene.idle(80);
    scene
        .world()
        .show_section(util.select().position(at(3, 1, 2)), Face::Down);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(
            util.vector().top_of(center.east().above()),
            Pointing::Down,
            40,
        )
        .right_click()
        .with_item("minecraft:flint_and_steel");
    scene.idle(7);
    scene
        .world()
        .set_block(at(3, 1, 2), State::of("create:lit_blaze_burner"), false);
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .text("For Aesthetic purposes, Empty Blaze Burners can also be lit using Flint and Steel")
        .attach_key_frame()
        .point_at(util.vector().block_surface(center.east().above(), Face::Up))
        .place_near_target();
    scene.idle(80);
    scene
        .overlay()
        .show_controls(
            util.vector().top_of(center.east().above()),
            Pointing::Down,
            40,
        )
        .right_click()
        .with_item("minecraft:soul_sand");
    scene.idle(7);
    scene
        .world()
        .modify_block(at(3, 1, 2), |s| s.with("flame_type", "soul"), false);
    scene
        .overlay()
        .show_text(60)
        .text("The flame can be transformed using a soul-infused item")
        .point_at(util.vector().block_surface(center.east().above(), Face::Up))
        .place_near_target();
    scene.idle(80);
    scene
        .overlay()
        .show_text(90)
        .colored(Palette::Red)
        .text("However, without a blaze they are not suitable for industrial heating")
        .point_at(util.vector().block_surface(center.east().above(), Face::Up))
        .place_near_target();
    scene.idle(70);
}

pub fn blaze_burner(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("blaze_burner", "Feeding Blaze Burners");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(10);
    let burner = at(2, 1, 2);
    scene
        .world()
        .show_section(util.select().position(burner), Face::Down);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().position(burner.above()), Face::Down);
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("Blaze Burners can provide Heat to Items processed in a Basin")
        .point_at(util.vector().block_surface(burner, Face::West))
        .place_near_target();
    scene.idle(80);
    scene
        .world()
        .hide_section(util.select().position(burner.above()), Face::Up);
    scene.idle(20);
    scene.world().set_block(burner.above(), State::air(), false);
    scene
        .overlay()
        .show_controls(util.vector().top_of(burner), Pointing::Down, 15)
        .right_click()
        .with_item("minecraft:oak_planks");
    scene.idle(7);
    scene
        .world()
        .modify_block(burner, |s| s.with("blaze", "kindled"), false);
    scene.idle(20);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("For this, the Blaze has to be fed with flammable items")
        .point_at(util.vector().block_surface(burner, Face::West))
        .place_near_target();
    scene.idle(80);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(util.vector().top_of(burner), Pointing::Down, 30)
        .right_click()
        .with_item("create:blaze_cake");
    scene.idle(7);
    scene
        .world()
        .modify_block(burner, |s| s.with("blaze", "seething"), false);
    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .colored(Palette::Medium)
        .text("With a Blaze Cake, the Burner can reach an even stronger level of heat")
        .point_at(util.vector().block_surface(burner, Face::West))
        .place_near_target();
    scene.idle(90);
    scene
        .world()
        .modify_block_entity(util.select().position(at(4, 1, 2)), "deployer", |e| {
            e.put_item("HeldItem", "create:blaze_cake")
        });
    scene
        .world()
        .show_section(util.select().from_to(at(3, 0, 5), at(2, 0, 5)), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(4, 1, 2), at(4, 1, 5)), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(2, 1, 4), at(2, 1, 5)), Face::Down);
    scene.idle(10);
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .text("The feeding process can be automated using Deployers or Mechanical Arms")
        .point_at(util.vector().block_surface(burner.east_by(2), Face::Up));
    scene.idle(90);
}

pub fn basin(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("basin", "Processing Items in the Basin");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 1, 2)), Face::Down);
    scene.idle(10);
    let basin_pos = at(1, 2, 2);
    scene
        .world()
        .modify_block(basin_pos, |s| s.with("facing", "down"), false);
    scene
        .world()
        .show_section(util.select().position(basin_pos), Face::Down);
    scene.idle(10);
    let basin_side = util.vector().block_surface(basin_pos, Face::West);
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .text("A Basin can hold Items and Fluids for Processing")
        .point_at(basin_side)
        .place_near_target();
    scene.idle(10);
    let stack = "minecraft:brick";
    for _ in 0..4 {
        scene.world().create_item_entity(
            util.vector().center_of(basin_pos.above_by(3)),
            v3(0.0, 0.0, 0.0),
            stack,
        );
        scene.idle(10);
    }
    scene.idle(10);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin_pos), Pointing::Down, 30)
        .with_item(stack);
    scene.idle(30);
    for d in [Face::South, Face::West, Face::North, Face::East] {
        let slot = scene.slot();
        scene.overlay().show_outline(
            Palette::Green,
            slot,
            util.select().position(basin_pos.below().relative(d, 1)),
            60,
        );
        scene.idle(4);
    }
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .colored(Palette::Green)
        .text("After a processing step, basins try to output below to the side of them")
        .point_at(basin_side)
        .place_near_target();
    scene.idle(90);
    let mut depot = scene
        .world()
        .show_independent_section(util.select().position(at(3, 1, 1)), Face::East);
    scene.world().move_section(depot, v3(-2.0, 0.0, 0.0), 0);
    scene.idle(10);
    scene
        .world()
        .modify_block(basin_pos, |s| s.with("facing", "north"), false);
    scene.idle(10);
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .colored(Palette::Green)
        .text("When a valid component is present, the Basin will show an output faucet")
        .point_at(basin_side.add(0.15, 0.0, -0.5))
        .place_near_target();
    scene.idle(90);
    scene.world().hide_independent_section(depot, Face::East);
    scene.idle(15);
    depot = scene
        .world()
        .show_independent_section(util.select().position(at(0, 1, 1)), Face::East);
    scene.world().move_section(depot, v3(1.0, 0.0, 0.0), 0);
    scene.idle(20);
    scene.world().hide_independent_section(depot, Face::East);
    scene
        .overlay()
        .show_text(80)
        .text("A number of options are applicable here")
        .point_at(util.vector().center_of(at(1, 1, 1)))
        .place_near_target();
    scene.idle(15);
    depot = scene
        .world()
        .show_independent_section(util.select().position(at(1, 1, 0)), Face::East);
    scene.world().move_section(depot, v3(0.0, 0.0, 1.0), 0);
    scene.idle(20);
    scene.world().hide_independent_section(depot, Face::East);
    scene.idle(15);
    depot = scene
        .world()
        .show_independent_section(util.select().position(at(1, 1, 1)), Face::East);
    scene.idle(20);
    scene.world().hide_independent_section(depot, Face::East);
    scene.idle(15);
    depot = scene
        .world()
        .show_independent_section(util.select().from_to(at(3, 1, 0), at(2, 1, 0)), Face::East);
    scene.world().move_section(depot, v3(-2.0, 0.0, 1.0), 0);
    scene.idle(20);
    scene.world().hide_independent_section(depot, Face::East);
    scene.idle(15);
    depot = scene
        .world()
        .show_independent_section(util.select().position(at(2, 1, 1)), Face::East);
    scene.world().move_section(depot, v3(-1.0, 0.0, 0.0), 0);
    scene.idle(25);
    let press_pos = at(1, 4, 2);
    scene
        .world()
        .show_section(util.select().position(press_pos), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 4, 3), at(1, 1, 5)), Face::North);
    scene.idle(10);
    scene.world().start_press(press_pos, Mode::Basin);
    scene.idle(30);
    scene
        .world()
        .compacting_particles(util.vector().center_of(basin_pos), stack);
    scene
        .world()
        .show_basin_output(basin_pos, "minecraft:bricks");
    scene.idle(4);
    scene
        .overlay()
        .show_controls(
            util.vector().top_of(basin_pos.below().north()),
            Pointing::Right,
            30,
        )
        .with_item("minecraft:bricks");
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .colored(Palette::Green)
        .text("Outputs will be caught by the inventory below")
        .point_at(basin_side.add(0.0, -1.0, -1.0))
        .place_near_target();
    scene.idle(70);
    scene.world().hide_independent_section(depot, Face::North);
    scene.idle(10);
    scene
        .world()
        .modify_block(basin_pos, |s| s.with("facing", "down"), false);
    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .attach_key_frame()
        .text("Without output faucet, the Basin will retain items created in its processing")
        .point_at(basin_side)
        .place_near_target();
    scene.idle(50);
    let nugget = "create:copper_nugget";
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin_pos), Pointing::Right, 30)
        .with_item(nugget);
    scene.idle(30);
    scene.world().start_press(press_pos, Mode::Basin);
    scene.idle(30);
    scene
        .world()
        .compacting_particles(util.vector().center_of(basin_pos), nugget);
    let ingot = "minecraft:copper_ingot";
    scene.idle(30);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin_pos), Pointing::Right, 30)
        .with_item(ingot);
    scene.idle(30);
    scene.world().start_press(press_pos, Mode::Basin);
    scene.idle(30);
    scene
        .world()
        .compacting_particles(util.vector().center_of(basin_pos), ingot);
    let block = "minecraft:copper_block";
    scene.idle(30);
    scene
        .overlay()
        .show_controls(util.vector().top_of(basin_pos), Pointing::Right, 30)
        .with_item(block);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .colored(Palette::Green)
        .text("This can be useful if outputs should be re-used as ingredients")
        .point_at(basin_side)
        .place_near_target();
    scene.idle(80);
    scene
        .world()
        .show_section(util.select().from_to(at(2, 2, 5), at(4, 1, 2)), Face::Down);
    scene.rotate_camera_y(70.0);
    scene
        .world()
        .create_item_on_belt(at(2, 1, 2), Face::West, block);
    scene.idle(40);
    scene
        .overlay()
        .show_text(70)
        .text("Desired outputs will then have to be extracted from the basin")
        .point_at(
            util.vector()
                .top_of(at(3, 1, 2))
                .add(0.0, -(3.0 / 16.0), 0.0),
        )
        .place_near_target();
    scene.idle(80);
    let filter = v3(2.5, 2.825, 2.5);
    scene
        .overlay()
        .show_filter_slot_input(filter, Face::East, 80);
    scene
        .overlay()
        .show_text(70)
        .text("A Filter might be necessary to avoid pulling out un-processed items")
        .point_at(filter)
        .place_near_target();
    scene.idle(40);
    scene.mark_as_finished();
}
