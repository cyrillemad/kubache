//! Kinetic scenes, ported from Create 6.0.10's `KineticsScenes` (MIT, the Create Team).

use super::super::builder::{SceneBuilder, Util};
use super::super::geom::{Aabb, Face, at, v3};
use super::super::scene::{Palette, Pointing};
use super::super::world::{State, props};
use crate::kinetics::Axis;

pub fn shaft_as_relay(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("shaft", "Relaying rotational force using Shafts");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);

    let gauge_pos = at(0, 1, 2);
    let gauge = util.select().position(gauge_pos);
    scene.world().show_section(gauge.clone(), Face::Up);
    scene.world().set_kinetic_speed(gauge.clone(), 0.0);

    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(5, 1, 2)), Face::Down);
    scene.idle(10);

    for i in (1..=4).rev() {
        if i == 2 {
            scene.rotate_camera_y(70.0);
        }
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(i, 1, 2)), Face::Down);
    }

    scene.world().set_kinetic_speed(gauge.clone(), 64.0);
    scene.effects().indicate_success(gauge_pos);
    scene.idle(10);
    scene
        .overlay()
        .show_text(1000)
        .place_near_target()
        .text("Shafts will relay rotation in a straight line.")
        .point_at(v3(3.0, 1.5, 2.5));

    scene.idle(20);
    scene.mark_as_finished();
}

pub fn shafts_can_be_encased(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("shaft_casing", "Encasing Shafts");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);

    let shaft = util.select().cuboid(at(0, 1, 2), at(5, 0, 2));
    let andesite = util.select().position(at(3, 1, 2));
    let brass = util.select().position(at(1, 1, 2));

    scene.world().show_section(shaft.clone(), Face::Down);
    scene.idle(20);

    scene
        .overlay()
        .show_controls(util.vector().top_of(at(3, 1, 2)), Pointing::Down, 60)
        .right_click()
        .with_item("create:andesite_casing");
    scene.idle(7);
    scene.world().set_blocks(
        andesite.clone(),
        State::of("create:andesite_encased_shaft").axis(Axis::X),
        true,
    );
    scene.world().set_kinetic_speed(shaft.clone(), 32.0);
    scene.idle(10);

    scene
        .overlay()
        .show_controls(util.vector().top_of(at(1, 0, 2)), Pointing::Up, 60)
        .right_click()
        .with_item("create:brass_casing");
    scene.idle(7);
    scene.world().set_blocks(
        brass.clone(),
        State::of("create:brass_encased_shaft").axis(Axis::X),
        true,
    );
    scene.world().set_kinetic_speed(shaft.clone(), 32.0);

    scene.idle(10);
    scene
        .overlay()
        .show_text(100)
        .place_near_target()
        .text("Brass or Andesite Casing can be used to decorate Shafts")
        .point_at(util.vector().top_of(at(1, 1, 2)));
    scene.idle(70);
}

pub fn cog_as_relay(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("cogwheel", "Relaying rotational force using Cogwheels");
    scene.configure_base_plate(0, 0, 5);
    let gauge = at(4, 1, 1);
    let gauge_select = util.select().position(gauge);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.world().show_section(gauge_select.clone(), Face::Up);
    scene.world().set_kinetic_speed(gauge_select.clone(), 0.0);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 1, 3), at(1, 1, 5)), Face::Down);
    scene.idle(10);

    for i in 1..=4 {
        scene.idle(5);
        if i == 2 {
            scene
                .world()
                .show_section(util.select().position(at(0, 1, 2)), Face::Down);
        }
        scene
            .world()
            .show_section(util.select().position(at(i, 1, 2)), Face::Down);
    }

    scene.world().set_kinetic_speed(gauge_select.clone(), 64.0);
    scene.effects().indicate_success(gauge);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .text("Cogwheels will relay rotation to other adjacent cogwheels")
        .point_at(util.vector().block_surface(at(0, 1, 2), Face::East));

    scene.idle(60);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 1, 1), at(2, 1, 1)), Face::South);
    scene.idle(10);
    scene.effects().rotation_direction_indicator(at(1, 1, 1));
    scene.effects().rotation_direction_indicator(at(2, 1, 1));
    scene.idle(20);
    scene
        .overlay()
        .show_text(100)
        .text("Neighbouring shafts connected like this will rotate in opposite directions")
        .place_near_target()
        .attach_key_frame()
        .point_at(util.vector().block_surface(at(1, 1, 2), Face::North));
    scene.idle(70);
}

pub fn large_cog_as_relay(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "large_cogwheel",
        "Relaying rotational force using Large Cogwheels",
    );
    scene.configure_base_plate(1, 1, 5);
    scene.world().set_block(
        at(4, 2, 3),
        State::of("create:large_cogwheel").axis(Axis::X),
        false,
    );

    scene.show_base_plate();
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().layer(1), Face::Down);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(3, 2, 4)), Face::North);

    for i in (1..=3).rev() {
        scene.idle(5);
        if i == 3 {
            scene
                .world()
                .show_section(util.select().position(at(3, 2, 5)), Face::Down);
        }
        scene
            .world()
            .show_section(util.select().position(at(3, 2, i)), Face::Down);
    }

    scene
        .overlay()
        .show_text(70)
        .text("Large cogwheels can connect to each other at right angles")
        .place_near_target()
        .point_at(util.vector().center_of(at(3, 1, 4)));
    scene.idle(70);
    scene
        .world()
        .hide_section(util.select().from_to(at(3, 2, 1), at(3, 2, 5)), Face::South);

    scene.idle(15);
    scene
        .world()
        .modify_block(at(3, 2, 3), |s| s.axis(Axis::X), false);
    scene
        .world()
        .set_kinetic_speed(util.select().from_to(at(1, 2, 3), at(5, 2, 3)), 16.0);
    scene
        .world()
        .show_section(util.select().position(at(4, 2, 3)), Face::West);

    for i in (1..=3).rev() {
        scene.idle(5);
        if i == 3 {
            scene
                .world()
                .show_section(util.select().position(at(5, 2, 3)), Face::Down);
        }
        scene
            .world()
            .show_section(util.select().position(at(i, 2, 3)), Face::Down);
    }

    scene.idle(5);
    scene
        .overlay()
        .show_text(90)
        .text("It will help relaying conveyed speed to other axes of rotation")
        .place_near_target()
        .point_at(util.vector().block_surface(at(1, 2, 3), Face::West));
    scene.effects().rotation_speed_indicator(at(3, 1, 3));
    scene.effects().rotation_speed_indicator(at(4, 2, 3));
    scene.idle(60);
}

pub fn cogs_speed_up(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("cog_speedup", "Gearshifting with Cogs");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(5, 1, 2), at(4, 1, 2)), Face::Down);
    scene.idle(10);

    let lower_cog = at(3, 1, 2);
    let upper_cog = at(3, 2, 3);
    let large_cog_state = State::of("create:large_cogwheel").axis(Axis::X);
    let small_cog_state = State::of("create:cogwheel").axis(Axis::X);

    scene
        .world()
        .set_block(lower_cog, large_cog_state.clone(), false);
    scene
        .world()
        .set_block(upper_cog, small_cog_state.clone(), false);
    let upper_shaft_end = upper_cog.west_by(3);
    let lower_shaft_end = lower_cog.west_by(3);

    scene
        .world()
        .set_kinetic_speed(util.select().from_to(upper_cog, upper_shaft_end), -64.0);
    scene
        .world()
        .show_section(util.select().from_to(lower_cog, upper_cog), Face::East);
    scene
        .overlay()
        .show_text(60)
        .text("Large and Small cogs can be connected diagonally")
        .place_near_target()
        .point_at(util.vector().block_surface(upper_cog, Face::West));
    scene.idle(80);

    let gauges_select = util.select().from_to(at(0, 1, 2), at(2, 2, 3));
    scene
        .world()
        .show_section(gauges_select.clone(), Face::Down);
    scene
        .overlay()
        .show_text(80)
        .text("Shifting from large to small cogs, the conveyed speed will be doubled")
        .colored(Palette::Green)
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(1, 2, 3), Face::North));
    scene.idle(30);
    scene.effects().rotation_speed_indicator(upper_cog);
    scene.idle(60);

    scene
        .overlay()
        .show_text(30)
        .shared_text("rpm32")
        .colored(Palette::Fast)
        .place_near_target()
        .point_at(util.vector().block_surface(upper_shaft_end, Face::West));
    scene.idle(5);
    scene
        .overlay()
        .show_text(30)
        .shared_text("rpm16")
        .colored(Palette::Medium)
        .place_near_target()
        .point_at(util.vector().block_surface(lower_shaft_end, Face::West));
    scene.idle(45);

    scene
        .world()
        .set_kinetic_speed(util.select().from_to(lower_cog, upper_shaft_end), 0.0);
    let cogs = scene
        .world()
        .make_section_independent(util.select().from_to(lower_cog, upper_cog));
    scene.world().move_section(cogs, v3(0.0, 1.0, 0.0), 5);
    scene.idle(5);
    scene.world().rotate_section(cogs, 180.0, 0.0, 0.0, 10);
    scene.idle(10);
    scene
        .world()
        .set_block(lower_cog, small_cog_state.clone(), false);
    scene
        .world()
        .set_block(upper_cog, large_cog_state.clone(), false);
    scene.world().rotate_section(cogs, 180.0, 0.0, 0.0, 0);
    scene.world().move_section(cogs, v3(0.0, -1.0, 0.0), 5);
    scene.idle(5);

    scene
        .world()
        .set_kinetic_speed(util.select().from_to(lower_cog, lower_shaft_end), 32.0);
    scene
        .world()
        .set_kinetic_speed(util.select().from_to(upper_cog, upper_shaft_end), -16.0);

    scene
        .overlay()
        .show_text(80)
        .text("Shifting the opposite way, the conveyed speed will be halved")
        .colored(Palette::Red)
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(1, 2, 3), Face::North));
    scene.idle(10);
    scene.effects().rotation_speed_indicator(upper_cog);
    scene.idle(80);

    scene
        .overlay()
        .show_text(60)
        .shared_text("rpm8")
        .colored(Palette::Slow)
        .place_near_target()
        .point_at(util.vector().block_surface(upper_shaft_end, Face::West));
    scene.idle(5);
    scene
        .overlay()
        .show_text(60)
        .shared_text("rpm16")
        .colored(Palette::Medium)
        .place_near_target()
        .point_at(util.vector().block_surface(lower_shaft_end, Face::West));
    scene.idle(40);
}

pub fn cogwheels_can_be_encased(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("cogwheel_casing", "Encasing Cogwheels");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);

    let large1 = util.select().position(at(4, 1, 3));
    let small1 = util.select().from_to(at(3, 1, 2), at(3, 2, 2));
    let small2 = util.select().position(at(2, 1, 2));
    let large2 = util.select().from_to(at(1, 1, 3), at(1, 1, 4));
    let shaft2 = util.select().position(at(2, 2, 2));

    scene.world().set_kinetic_speed(shaft2.clone(), 0.0);
    scene.idle(10);

    scene.world().show_section(large1.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(small1.clone(), Face::Down);
    scene.world().show_section(small2.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(large2.clone(), Face::East);
    scene.idle(20);

    scene
        .overlay()
        .show_controls(util.vector().top_of(at(3, 0, 2)), Pointing::Up, 100)
        .right_click()
        .with_item("create:andesite_casing");
    scene.idle(7);
    scene.world().set_blocks(
        util.select().position(at(3, 1, 2)),
        State::of("create:andesite_encased_cogwheel")
            .axis(Axis::Y)
            .with("top_shaft", true),
        true,
    );
    scene
        .world()
        .set_kinetic_speed(util.select().position(at(3, 1, 2)), -32.0);
    scene.idle(15);

    scene
        .overlay()
        .show_controls(util.vector().top_of(at(2, 1, 2)), Pointing::Down, 30)
        .right_click()
        .with_item("create:andesite_casing");
    scene.idle(7);
    scene.world().set_blocks(
        small2.clone(),
        State::of("create:andesite_encased_cogwheel").axis(Axis::Y),
        true,
    );
    scene.world().set_kinetic_speed(small2.clone(), 32.0);
    scene.idle(15);

    scene
        .overlay()
        .show_controls(util.vector().top_of(at(1, 0, 3)), Pointing::Up, 60)
        .right_click()
        .with_item("create:brass_casing");
    scene.idle(7);
    scene.world().set_blocks(
        util.select().position(at(1, 1, 3)),
        State::of("create:brass_encased_large_cogwheel").axis(Axis::Y),
        true,
    );
    scene
        .world()
        .set_kinetic_speed(util.select().position(at(1, 1, 3)), -16.0);

    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .place_near_target()
        .attach_key_frame()
        .text("Brass or Andesite Casing can be used to decorate Cogwheels")
        .point_at(util.vector().top_of(at(1, 1, 3)));
    scene.idle(80);

    let shaft_link = scene
        .world()
        .show_independent_section(shaft2.clone(), Face::Down);
    scene.idle(15);
    scene
        .overlay()
        .show_text(90)
        .place_near_target()
        .colored(Palette::Red)
        .attach_key_frame()
        .text("Components added after encasing will not connect to the shaft outputs")
        .point_at(util.vector().center_of(at(2, 2, 2)));
    scene.idle(90);

    scene
        .world()
        .move_section(shaft_link, v3(0.0, 0.5, 0.0), 10);
    scene.idle(10);

    scene.add_keyframe();
    let wrench_here = util.vector().top_of(at(2, 1, 2)).add(0.25, 0.0, -0.25);
    scene
        .overlay()
        .show_controls(wrench_here, Pointing::Right, 25)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .cycle_block_property(at(2, 1, 2), props::TOP_SHAFT);
    scene.idle(15);
    scene
        .world()
        .move_section(shaft_link, v3(0.0, -0.5, 0.0), 10);
    scene.idle(10);
    scene.world().set_kinetic_speed(shaft2.clone(), 32.0);
    scene.effects().rotation_direction_indicator(at(2, 2, 2));
    scene.idle(20);

    scene
        .overlay()
        .show_text(90)
        .place_near_target()
        .colored(Palette::Green)
        .text("The Wrench can be used to toggle connections")
        .point_at(wrench_here.add(-0.5, 0.0, 0.5));
    scene.idle(40);

    scene
        .overlay()
        .show_controls(wrench_here, Pointing::Right, 25)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .cycle_block_property(at(2, 1, 2), props::TOP_SHAFT);
    scene.world().set_kinetic_speed(shaft2.clone(), 0.0);
}

pub fn gearbox(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("gearbox", "Relaying rotational force using Gearboxes");
    scene.configure_base_plate(1, 1, 5);
    scene.set_scene_offset_y(-1.0);

    scene.world().show_section(util.select().layer(0), Face::Up);
    scene
        .world()
        .show_section(util.select().from_to(at(4, 1, 6), at(3, 2, 5)), Face::Up);
    scene.idle(10);

    let large_cog_back = at(3, 2, 4);
    let large_cog_left = at(4, 2, 3);
    let large_cog_front = at(3, 2, 2);
    let large_cog_right = at(2, 2, 3);

    scene
        .world()
        .show_section(util.select().position(large_cog_back), Face::South);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(large_cog_left), Face::West);
    scene
        .world()
        .show_section(util.select().position(large_cog_left.east()), Face::West);
    scene
        .world()
        .show_section(util.select().position(large_cog_right), Face::East);
    scene
        .world()
        .show_section(util.select().position(large_cog_right.west()), Face::East);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(large_cog_front), Face::South);
    scene
        .world()
        .show_section(util.select().position(large_cog_front.north()), Face::South);

    scene.idle(10);

    scene
        .overlay()
        .show_text(80)
        .colored(Palette::Red)
        .point_at(
            util.vector()
                .block_surface(large_cog_right.west(), Face::West),
        )
        .place_near_target()
        .text("Jumping between axes of rotation can get bulky quickly");
    scene.idle(80);
    let gearbox = util.select().position(at(3, 2, 3));
    scene.world().hide_section(
        util.select()
            .from_to(at(4, 2, 2), at(2, 2, 4))
            .subtract(gearbox.clone()),
        Face::Up,
    );
    scene.idle(20);

    let default_state = State::of("create:shaft");
    let cog_state = State::of("create:cogwheel");
    scene
        .world()
        .set_block(large_cog_back, default_state.clone().axis(Axis::Z), false);
    scene
        .world()
        .set_block(large_cog_front, default_state.clone().axis(Axis::Z), false);
    scene
        .world()
        .set_block(large_cog_right, default_state.clone().axis(Axis::X), false);
    scene
        .world()
        .set_block(large_cog_left, default_state.clone().axis(Axis::X), false);
    scene
        .world()
        .show_section(util.select().from_to(at(4, 2, 2), at(2, 2, 4)), Face::Down);

    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .colored(Palette::Green)
        .point_at(util.vector().top_of(at(3, 2, 3)))
        .place_near_target()
        .attach_key_frame()
        .text("A gearbox is the more compact equivalent of this setup");

    scene.idle(90);
    scene.world().set_block(
        large_cog_front.north(),
        cog_state.clone().axis(Axis::Z),
        true,
    );
    scene.world().set_block(
        large_cog_right.west(),
        cog_state.clone().axis(Axis::X),
        true,
    );
    scene.idle(10);
    scene
        .effects()
        .rotation_direction_indicator(large_cog_front.north());
    scene
        .effects()
        .rotation_direction_indicator(large_cog_right.west());
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .point_at(v3(3.0, 2.5, 3.0))
        .place_near_target()
        .text("Shafts around corners rotate in mirrored directions");

    scene.idle(70);

    scene
        .world()
        .hide_section(util.select().from_to(at(1, 2, 3), at(2, 2, 3)), Face::West);
    scene
        .world()
        .hide_section(util.select().from_to(at(4, 2, 3), at(5, 2, 3)), Face::East);
    scene.world().set_block(
        large_cog_back.south(),
        cog_state.clone().axis(Axis::Z),
        true,
    );
    scene.idle(10);

    scene
        .effects()
        .rotation_direction_indicator(large_cog_front.north());
    scene
        .effects()
        .rotation_direction_indicator(large_cog_back.south());
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .point_at(util.vector().center_of(at(3, 2, 5)))
        .place_near_target()
        .text("Straight connections will be reversed");
}

pub fn clutch(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("clutch", "Controlling rotational force using a Clutch");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    let lever_pos = at(3, 1, 0);
    scene.world().show_section(
        util.select().from_to(lever_pos, lever_pos.south()),
        Face::Up,
    );

    let gauge_pos = at(0, 1, 2);
    let gauge = util.select().position(gauge_pos);
    scene.world().show_section(gauge.clone(), Face::Up);
    scene.world().set_kinetic_speed(gauge.clone(), 0.0);

    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(5, 1, 2)), Face::Down);
    scene.idle(10);

    for i in (1..=4).rev() {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(i, 1, 2)), Face::Down);
    }

    let clutch = at(3, 1, 2);

    scene.world().set_kinetic_speed(gauge.clone(), 32.0);
    scene.effects().indicate_success(gauge_pos);
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Clutches will relay rotation in a straight line")
        .place_near_target()
        .point_at(util.vector().top_of(clutch));

    scene.idle(60);
    scene
        .world()
        .toggle_redstone_power(util.select().from_to(lever_pos, lever_pos.south_by(2)));
    scene.effects().indicate_redstone(lever_pos);
    scene
        .world()
        .set_kinetic_speed(util.select().from_to(at(0, 1, 2), at(2, 1, 2)), 0.0);
    scene.idle(10);

    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .colored(Palette::Red)
        .text("When powered by Redstone, it breaks the connection")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(clutch));

    scene.idle(70);
    scene
        .world()
        .toggle_redstone_power(util.select().from_to(lever_pos, lever_pos.south_by(2)));
    scene.effects().indicate_redstone(lever_pos);
    scene
        .world()
        .set_kinetic_speed(util.select().from_to(at(0, 1, 2), at(2, 1, 2)), 32.0);
    scene.effects().indicate_success(gauge_pos);
}

pub fn gearshift(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "gearshift",
        "Controlling rotational force using a Gearshift",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    let lever_pos = at(3, 1, 0);
    scene.world().show_section(
        util.select().from_to(lever_pos, lever_pos.south()),
        Face::Up,
    );

    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(5, 1, 2)), Face::Down);
    scene.idle(10);

    for i in (1..=4).rev() {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(i, 1, 2)), Face::Down);
    }

    let gearshift = at(3, 1, 2);
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .place_near_target()
        .text("Gearshifts will relay rotation in a straight line")
        .point_at(util.vector().top_of(gearshift));

    scene.idle(60);
    scene
        .world()
        .toggle_redstone_power(util.select().from_to(lever_pos, lever_pos.south_by(2)));
    scene.effects().indicate_redstone(lever_pos);
    scene
        .world()
        .modify_kinetic_speed(util.select().from_to(at(0, 1, 2), at(2, 2, 2)), |f| -f);
    scene
        .effects()
        .rotation_direction_indicator(gearshift.east_by(2));
    scene
        .effects()
        .rotation_direction_indicator(gearshift.west_by(2));
    scene.idle(30);

    scene
        .overlay()
        .show_text(50)
        .colored(Palette::Red)
        .place_near_target()
        .text("When powered by Redstone, it reverses the transmission")
        .attach_key_frame()
        .point_at(util.vector().top_of(gearshift));

    for _ in 0..3 {
        scene.idle(60);
        scene
            .world()
            .toggle_redstone_power(util.select().from_to(lever_pos, lever_pos.south_by(2)));
        scene.effects().indicate_redstone(lever_pos);
        scene
            .world()
            .modify_kinetic_speed(util.select().from_to(at(0, 1, 2), at(2, 2, 2)), |f| -f);
        scene
            .effects()
            .rotation_direction_indicator(gearshift.east_by(2));
        scene
            .effects()
            .rotation_direction_indicator(gearshift.west_by(2));
    }
}

pub fn creative_motor(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "creative_motor",
        "Generating Rotational Force using Creative Motors",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);

    let motor = at(3, 1, 2);

    for i in 0..3 {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(1 + i, 1, 2)), Face::Down);
    }

    scene.idle(10);
    scene.effects().rotation_speed_indicator(motor);
    scene
        .overlay()
        .show_text(50)
        .text("Creative motors are a compact and configurable source of Rotational Force")
        .place_near_target()
        .point_at(util.vector().top_of(motor));
    scene.idle(70);

    let block_surface =
        util.vector()
            .block_surface(motor, Face::North)
            .add(1.0 / 16.0, 0.0, 3.0 / 16.0);
    scene
        .overlay()
        .show_filter_slot_input(block_surface, Face::North, 80);
    scene
        .overlay()
        .show_controls(block_surface, Pointing::Down, 60)
        .right_click();
    scene.idle(20);

    scene
        .overlay()
        .show_text(60)
        .text("The generated speed can be configured on its input panels")
        .attach_key_frame()
        .place_near_target()
        .point_at(block_surface);
    scene.idle(10);
    scene.idle(50);
    scene
        .world()
        .modify_kinetic_speed(util.select().from_to(at(1, 1, 2), at(3, 1, 2)), |f| 4.0 * f);
    scene.idle(10);

    scene.effects().rotation_speed_indicator(motor);
}

pub fn water_wheel(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "water_wheel",
        "Generating Rotational Force using Water Wheels",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 3), at(3, 2, 3)), Face::Down);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);

    let gauge_pos = at(1, 2, 2);

    for i in 0..4 {
        scene.idle(5);
        scene.world().show_section(
            util.select()
                .from_to(gauge_pos.east_by(i).below(), gauge_pos.east_by(i)),
            Face::Down,
        );
    }

    scene.idle(10);

    for i in 0..2 {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(3, 3, 3 - i)), Face::Down);
    }
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -8.0);
    scene.effects().indicate_success(gauge_pos);

    let wheel = at(3, 2, 2);
    scene.effects().rotation_speed_indicator(wheel);
    scene
        .overlay()
        .show_text(60)
        .text("Water Wheels draw force from adjacent Water Currents")
        .place_near_target()
        .point_at(util.vector().top_of(wheel));
    scene.idle(10);

    let bb = Aabb::of(wheel).inflate(1.0 / 16.0, 0.0, 0.0);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 1.0, 0.0).contract(0.0, 0.75, 0.0),
        80,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 0.0, -1.0).contract(0.0, 0.0, -0.75),
        75,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, -1.0, 0.0).contract(0.0, -0.75, 0.0),
        70,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 0.0, 1.0).contract(0.0, 0.0, 0.75),
        65,
    );
    scene.idle(75);

    scene.add_keyframe();
    scene
        .world()
        .show_section(util.select().position(at(3, 3, 1)), Face::Down);
    for i in 0..2 {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(3, 2 - i, 1)), Face::Down);
    }

    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Covering additional sides will not improve its kinetic output further")
        .colored(Palette::Red)
        .place_near_target()
        .point_at(util.vector().block_surface(wheel, Face::North));

    scene.idle(80);

    scene.add_keyframe();

    let water = scene.world().make_section_independent(
        util.select()
            .from_to(at(3, 1, 1), at(3, 3, 1))
            .add(util.select().from_to(at(3, 3, 2), at(3, 3, 3))),
    );
    scene.world().move_section(water, v3(1.0, 0.5, -0.5), 15);
    scene.idle(5);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);

    scene.idle(5);
    scene
        .overlay()
        .show_controls(util.vector().top_of(wheel), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:crimson_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:crimson_planks");
    scene
        .overlay()
        .show_text(50)
        .text("Use wood planks on the wheel to change its appearance")
        .colored(Palette::Blue)
        .place_near_target()
        .point_at(util.vector().block_surface(wheel, Face::West));
    scene.idle(40);

    scene
        .overlay()
        .show_controls(util.vector().top_of(wheel), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:birch_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:birch_planks");
    scene.idle(40);

    scene
        .overlay()
        .show_controls(util.vector().top_of(wheel), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:jungle_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:jungle_planks");
    scene.idle(20);

    scene.world().move_section(water, v3(-1.0, -0.5, 0.5), 15);
    scene.idle(10);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -8.0);
    scene.effects().indicate_success(gauge_pos);
}

pub fn large_water_wheel(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "large_water_wheel",
        "Generating Rotational Force using Large Water Wheels",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(
        util.select()
            .layer(0)
            .subtract(util.select().position(at(3, 0, 0))),
        Face::Up,
    );
    let strip = scene
        .world()
        .show_independent_section(util.select().from_to(at(1, 0, 0), at(1, 0, 4)), Face::Up);
    scene.world().move_section(strip, v3(2.0, 0.0, 0.0), 0);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().from_to(at(3, 1, 3), at(3, 2, 3)), Face::Down);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);

    let gauge_pos = at(1, 1, 2);

    for i in 0..4 {
        scene.idle(5);
        if i == 0 {
            scene.world().hide_independent_section(strip, Face::Down);
        }
        scene
            .world()
            .show_section(util.select().position(gauge_pos.east_by(i)), Face::Down);
    }

    scene.idle(10);

    for i in 0..3 {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(3, 3, 3 - i)), Face::Down);
    }
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -4.0);
    scene.effects().indicate_success(gauge_pos);

    let wheel = at(3, 1, 2);
    scene.effects().rotation_speed_indicator(wheel);
    scene
        .overlay()
        .show_text(60)
        .text("Large Water Wheels draw force from adjacent Water Currents")
        .place_near_target()
        .point_at(util.vector().top_of(wheel));
    scene.idle(10);

    let bb = Aabb::of(wheel).inflate(0.125, 1.0, 1.0);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 3.0, 0.0).contract(0.0, 2.75, 0.0),
        80,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 0.0, -3.0).contract(0.0, 0.0, -2.75),
        75,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, -3.0, 0.0).contract(0.0, -2.75, 0.0),
        70,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        slot,
        bb.moved(0.0, 0.0, 3.0).contract(0.0, 0.0, 2.75),
        65,
    );
    scene.idle(75);

    scene.add_keyframe();
    scene
        .world()
        .show_section(util.select().position(at(3, 3, 0)), Face::Down);
    for i in 0..3 {
        scene.idle(5);
        scene
            .world()
            .show_section(util.select().position(at(3, 2 - i, 0)), Face::Down);
    }

    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Covering additional sides will not improve its kinetic output further")
        .colored(Palette::Red)
        .place_near_target()
        .point_at(util.vector().block_surface(wheel, Face::North));

    scene.idle(80);

    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("These rotate only at half the speed of regular water wheels...")
        .colored(Palette::White)
        .place_near_target()
        .point_at(util.vector().block_surface(gauge_pos, Face::North));

    scene.idle(78);
    scene
        .overlay()
        .show_text(60)
        .text("...but provide a substantially higher stress capacity")
        .colored(Palette::White)
        .place_near_target()
        .point_at(util.vector().block_surface(gauge_pos, Face::West));

    scene.idle(80);

    scene.add_keyframe();

    let water = scene.world().make_section_independent(
        util.select()
            .from_to(at(3, 0, 0), at(3, 3, 0))
            .add(util.select().from_to(at(3, 3, 1), at(3, 3, 3))),
    );
    scene.world().move_section(water, v3(1.0, 0.5, -0.5), 15);
    scene.idle(5);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);

    let target = wheel.south().above();

    scene.idle(5);
    scene
        .overlay()
        .show_controls(util.vector().top_of(target), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:crimson_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:crimson_planks");
    scene
        .overlay()
        .show_text(50)
        .text("Use wood planks on the wheel to change its appearance")
        .colored(Palette::Blue)
        .place_near_target()
        .point_at(util.vector().block_surface(target, Face::West));
    scene.idle(40);

    scene
        .overlay()
        .show_controls(util.vector().top_of(target), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:birch_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:birch_planks");
    scene.idle(40);

    scene
        .overlay()
        .show_controls(util.vector().top_of(target), Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:jungle_planks");
    scene.idle(7);
    scene
        .world()
        .set_wheel_material(wheel, "minecraft:jungle_planks");
    scene.idle(20);

    scene.world().move_section(water, v3(-1.0, -0.5, 0.5), 15);
    scene.idle(10);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -4.0);
    scene.effects().indicate_success(gauge_pos);
}

pub fn hand_crank(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "hand_crank",
        "Generating Rotational Force using Hand Cranks",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);

    let gauge_pos = at(1, 3, 3);
    let handle_pos = at(2, 2, 2);
    let handle_select = util.select().position(handle_pos);

    scene.world().show_section(
        util.select().layers_from(1).subtract(handle_select.clone()),
        Face::Down,
    );
    scene.idle(10);
    scene
        .world()
        .show_section(handle_select.clone(), Face::Down);
    scene.idle(20);

    let center_of = util.vector().center_of(handle_pos);
    let side_of = center_of.add(-0.5, 0.0, 0.0);

    scene
        .overlay()
        .show_text(70)
        .text("Hand Cranks can be used by players to apply rotational force manually")
        .place_near_target()
        .point_at(side_of);
    scene.idle(80);

    scene
        .overlay()
        .show_controls(center_of, Pointing::Down, 40)
        .right_click();
    scene.idle(7);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 32.0);
    scene
        .world()
        .modify_kinetic_speed(util.select().column(1, 3), |f| f * -2.0);
    scene.effects().rotation_direction_indicator(handle_pos);
    scene.effects().indicate_success(gauge_pos);
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Hold Right-Click to rotate it Counter-Clockwise")
        .attach_key_frame()
        .place_near_target()
        .point_at(side_of);

    scene.idle(35);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(15);

    scene
        .overlay()
        .show_controls(center_of, Pointing::Down, 40)
        .right_click()
        .while_sneaking();
    scene.idle(7);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -32.0);
    scene
        .world()
        .modify_kinetic_speed(util.select().column(1, 3), |f| f * -2.0);
    scene.effects().rotation_direction_indicator(handle_pos);
    scene.effects().indicate_success(gauge_pos);
    scene.idle(10);
    scene
        .overlay()
        .show_text(90)
        .text("Sneak and Hold Right-Click to rotate it Clockwise")
        .attach_key_frame()
        .place_near_target()
        .point_at(side_of);

    scene.idle(35);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(45);
}

pub fn valve_handle(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("valve_handle", "Precise rotation using Valve Handles");
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);

    let arm_s = util.select().from_to(at(3, 2, 3), at(1, 2, 3));
    let bearing = at(2, 2, 2);
    let valve_pos = at(2, 2, 1);
    let center_of = util.vector().center_of(valve_pos);
    let side_of = center_of.add(-0.5, 0.0, 0.0);
    let top_of = center_of.add(0.0, 0.5, 0.0);

    scene
        .world()
        .show_section(util.select().from_to(bearing, bearing.below()), Face::Down);
    scene.idle(3);
    let contraption = scene
        .world()
        .show_independent_section(arm_s.clone(), Face::North);
    scene.idle(3);
    let valve = scene
        .world()
        .show_independent_section(util.select().position(valve_pos), Face::South);
    scene.world().rotate_section(valve, 0.0, 0.0, 45.0, 0);
    scene.idle(20);

    scene
        .overlay()
        .show_text(70)
        .text("Valve handles can be used to rotate components by a precise angle")
        .place_near_target()
        .point_at(side_of);

    scene.idle(20);
    scene.world().rotate_section(valve, 0.0, 0.0, 45.0, 15);
    scene
        .world()
        .rotate_section(contraption, 0.0, 0.0, 45.0, 15);
    scene.world().rotate_bearing(bearing, 45.0, 15);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 16.0);
    scene.idle(15);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(60);

    let mut block_surface = util.vector().center_of(valve_pos).add(0.0, 0.0, 4.0 / 16.0);
    let mut point = Aabb::new(block_surface, block_surface);
    let mut expanded = point.inflate(1.0 / 8.0, 1.0 / 8.0, 1.0 / 16.0);

    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, block_surface, point, 1);
    scene.idle(1);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, block_surface, expanded, 80);
    scene
        .overlay()
        .show_controls(block_surface, Pointing::Down, 60)
        .right_click();
    scene.idle(10);

    scene
        .overlay()
        .show_text(60)
        .text("The angle can be configured on the input panel")
        .attach_key_frame()
        .place_near_target()
        .point_at(block_surface);

    scene.idle(70);
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 40)
        .right_click();
    scene.idle(7);
    scene.world().rotate_section(valve, 0.0, 0.0, 90.0, 30);
    scene
        .world()
        .rotate_section(contraption, 0.0, 0.0, 90.0, 30);
    scene.world().rotate_bearing(bearing, 90.0, 30);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 16.0);

    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .text("Right-Click to activate one rotation")
        .attach_key_frame()
        .place_near_target()
        .point_at(side_of);

    scene.idle(20);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);

    scene.idle(25);
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 40)
        .right_click()
        .while_sneaking();
    scene.idle(7);
    scene.world().rotate_section(valve, 0.0, 0.0, -90.0, 30);
    scene
        .world()
        .rotate_section(contraption, 0.0, 0.0, -90.0, 30);
    scene.world().rotate_bearing(bearing, -90.0, 30);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -16.0);

    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Sneak-Right-Click to activate it in the opposite direction")
        .place_near_target()
        .point_at(side_of);

    scene.idle(15);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(40);

    block_surface = util.vector().top_of(bearing).add(0.0, 0.0, -1.0 / 8.0);
    point = Aabb::new(block_surface, block_surface);
    expanded = point.inflate(1.0 / 8.0, 0.0, 1.0 / 8.0);

    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, block_surface, point, 1);
    scene.idle(1);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, block_surface, expanded, 80);
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .text("Mind that Bearings have to be specifically told not to disassemble")
        .place_near_target()
        .point_at(block_surface);

    scene.idle(90);

    scene.add_keyframe();
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 40)
        .right_click()
        .with_item("minecraft:blue_dye");
    scene.idle(7);
    scene.world().modify_block(
        valve_pos,
        |_| State::of("create:blue_valve_handle").facing(Face::North),
        true,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .text("Valve handles can be dyed for aesthetic purposes")
        .place_near_target()
        .colored(Palette::Blue)
        .point_at(side_of);
    scene.idle(60);
}

pub fn sequenced_gearshift(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "sequenced_gearshift",
        "Controlling Rotational Speed using Sequenced Gearshifts",
    );
    scene.configure_base_plate(1, 0, 5);
    scene.show_base_plate();

    let redstone = util.select().from_to(at(3, 1, 0), at(3, 1, 1));

    scene.world().show_section(
        util.select().position(at(6, 0, 3)).add(redstone.clone()),
        Face::Up,
    );
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(6, 1, 2), at(4, 1, 2)), Face::Down);

    let gearshift_pos = at(3, 1, 2);
    let gearshift_selection = util.select().position(gearshift_pos);
    let bearing_pos = at(1, 1, 2);
    let button_pos = at(3, 1, 0);
    let output_kinetics = util.select().from_to(at(3, 1, 2), at(1, 1, 2));

    scene
        .world()
        .set_kinetic_speed(gearshift_selection.clone(), 0.0);
    scene.idle(10);

    scene
        .world()
        .show_section(gearshift_selection.clone(), Face::Down);
    scene.idle(10);

    scene
        .world()
        .show_section(util.select().from_to(at(2, 1, 2), at(1, 1, 2)), Face::East);
    scene.idle(10);

    let top = util.vector().top_of(gearshift_pos);
    scene
        .overlay()
        .show_text(60)
        .text("Seq. Gearshifts relay rotation by following a timed list of instructions")
        .attach_key_frame()
        .point_at(top)
        .place_near_target();
    scene.idle(80);

    scene
        .overlay()
        .show_controls(top, Pointing::Down, 40)
        .right_click();
    scene.idle(7);
    scene
        .overlay()
        .show_outline_with_text(gearshift_selection.clone(), 50)
        .colored(Palette::Blue)
        .text("Right-click it to open the Configuration UI")
        .point_at(top)
        .place_near_target();
    scene.idle(60);

    let contraption = scene
        .world()
        .show_independent_section(util.select().from_to(at(0, 3, 2), at(0, 0, 2)), Face::East);
    scene
        .world()
        .configure_center_of_rotation(contraption, util.vector().center_of(bearing_pos));

    scene.idle(20);
    scene.world().toggle_redstone_power(redstone.clone());
    scene.effects().indicate_redstone(button_pos);
    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 16.0);
    scene.world().rotate_bearing(bearing_pos, 90.0, 40);
    scene
        .world()
        .rotate_section(contraption, 90.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.idle(20);
    scene.world().toggle_redstone_power(redstone.clone());
    scene.idle(20);

    scene
        .overlay()
        .show_text(80)
        .text("Upon receiving a Redstone Signal, it will start running its configured sequence")
        .attach_key_frame()
        .point_at(top);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), -32.0);
    scene.world().rotate_bearing(bearing_pos, -180.0, 40);
    scene
        .world()
        .rotate_section(contraption, -180.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.idle(40);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 0.0);
    scene.idle(20);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 16.0);
    scene.world().rotate_bearing(bearing_pos, 90.0, 40);
    scene
        .world()
        .rotate_section(contraption, 90.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.idle(40);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 0.0);

    scene.idle(20);
    scene
        .overlay()
        .show_text(70)
        .text("Once finished, it waits for the next Redstone Signal and starts over")
        .point_at(util.vector().top_of(at(3, 0, 1)));
    scene.idle(80);

    scene.idle(20);
    scene.world().toggle_redstone_power(redstone.clone());
    scene.effects().indicate_redstone(button_pos);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 16.0);
    scene.world().rotate_bearing(bearing_pos, 90.0, 40);
    scene
        .world()
        .rotate_section(contraption, 90.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.idle(20);

    scene
        .overlay()
        .show_text(60)
        .text("A redstone comparator can be used to read the current progress")
        .attach_key_frame()
        .point_at(util.vector().top_of(at(3, 0, 1)));

    scene.world().hide_section(redstone.clone(), Face::North);
    scene.idle(15);

    let wire = at(5, 1, 0);
    let nixie = util.select().position(at(4, 1, 0));
    scene
        .world()
        .cycle_block_property(at(4, 1, 0), props::HORIZONTAL_FACING);
    scene
        .world()
        .cycle_block_property(at(4, 1, 0), props::HORIZONTAL_FACING);

    let comparator = scene
        .world()
        .show_independent_section(util.select().from_to(at(5, 1, 1), at(4, 1, 0)), Face::South);
    scene
        .world()
        .move_section(comparator, v3(-2.0, 0.0, 0.0), 0);
    scene
        .world()
        .toggle_redstone_power(util.select().position(at(5, 1, 1)));
    scene.world().cycle_block_property(wire, props::POWER);
    scene
        .world()
        .modify_block_entity(nixie.clone(), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 1)
        });

    scene.idle(5);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), -32.0);
    scene.world().rotate_bearing(bearing_pos, -180.0, 40);
    scene
        .world()
        .rotate_section(contraption, -180.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.world().cycle_block_property(wire, props::POWER);
    scene
        .world()
        .modify_block_entity(nixie.clone(), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 2)
        });
    scene.idle(40);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 0.0);
    scene.world().cycle_block_property(wire, props::POWER);
    scene
        .world()
        .modify_block_entity(nixie.clone(), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 3)
        });
    scene.idle(20);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 16.0);
    scene.world().rotate_bearing(bearing_pos, 90.0, 40);
    scene
        .world()
        .rotate_section(contraption, 90.0, 0.0, 0.0, 40);
    scene
        .effects()
        .rotation_direction_indicator(gearshift_pos.west());
    scene.world().cycle_block_property(wire, props::POWER);
    scene
        .world()
        .modify_block_entity(nixie.clone(), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 4)
        });
    scene.idle(40);

    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .cycle_block_property(gearshift_pos, props::SEQUENCE);
    scene
        .world()
        .modify_block(wire, |s| s.with("power", 0), false);
    scene
        .world()
        .toggle_redstone_power(util.select().position(at(5, 1, 1)));
    scene
        .world()
        .modify_block_entity(nixie.clone(), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 0)
        });
    scene
        .world()
        .set_kinetic_speed(output_kinetics.clone(), 0.0);
}

pub fn speed_controller(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "rotation_speed_controller",
        "Using the Rotational Speed Controller",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);

    let cog_pos = at(1, 2, 1);
    let gauge_select = util.select().position(at(1, 2, 3));

    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 0.5);
    scene.world().set_kinetic_speed(gauge_select.clone(), 0.0);
    scene
        .world()
        .show_section(util.select().from_to(at(5, 1, 1), at(2, 1, 1)), Face::Down);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 1, 3), at(1, 2, 3)), Face::Down);
    scene.idle(10);
    let rsc = scene
        .world()
        .show_independent_section(util.select().position(at(0, 1, 1)), Face::Down);
    scene.world().move_section(rsc, v3(1.0, 0.0, 0.0), 0);
    let rsc2 = scene
        .world()
        .show_independent_section(util.select().position(at(1, 1, 1)), Face::Down);
    scene.world().move_section(rsc2, v3(0.0, -100.0, 0.0), 0);
    scene.idle(10);
    scene
        .world()
        .show_section(util.select().position(at(1, 2, 1)), Face::Down);
    scene.idle(15);
    scene.effects().indicate_success(cog_pos);
    scene.world().move_section(rsc2, v3(0.0, 100.0, 0.0), 0);
    scene.world().move_section(rsc, v3(0.0, -100.0, 0.0), 0);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(1, 2, 2)), Face::Down);
    scene.idle(10);
    scene.world().set_kinetic_speed(gauge_select.clone(), 8.0);
    scene.effects().indicate_success(at(1, 2, 3));

    scene
        .overlay()
        .show_text(90)
        .place_near_target()
        .attach_key_frame()
        .point_at(util.vector().block_surface(cog_pos, Face::North))
        .text(
            "Rot. Speed Controllers relay rotation from their axis to a Large Cogwheel above them",
        );
    scene.idle(100);

    let input_vec = v3(1.5, 1.75 - 1.0 / 16.0, 1.0);
    scene
        .overlay()
        .show_filter_slot_input(input_vec, Face::North, 60);

    scene
        .overlay()
        .show_text(70)
        .place_near_target()
        .attach_key_frame()
        .point_at(input_vec)
        .text("Using the value panel on its side, the conveyed speed can be configured");
    scene.idle(80);

    scene
        .overlay()
        .show_controls(input_vec, Pointing::Up, 40)
        .right_click();
    scene.idle(15);
    scene
        .world()
        .multiply_kinetic_speed(util.select().from_to(at(1, 2, 1), at(1, 2, 3)), 4.0);
    scene.effects().rotation_speed_indicator(cog_pos);
    scene.idle(55);
    scene.mark_as_finished();

    scene
        .overlay()
        .show_controls(input_vec, Pointing::Up, 30)
        .right_click();
    scene.idle(15);
    scene
        .world()
        .multiply_kinetic_speed(util.select().from_to(at(1, 2, 1), at(1, 2, 3)), 4.0);
    scene.effects().rotation_speed_indicator(cog_pos);
    scene.idle(55);

    scene
        .overlay()
        .show_controls(input_vec, Pointing::Up, 30)
        .right_click();
    scene.idle(15);
    scene
        .world()
        .multiply_kinetic_speed(util.select().from_to(at(1, 2, 1), at(1, 2, 3)), -0.05);
    scene.effects().rotation_speed_indicator(cog_pos);
    scene.idle(35);
}

pub fn speedometer(scene: &mut SceneBuilder<'_>, util: Util) {
    gauge(scene, util, true);
}

pub fn stressometer(scene: &mut SceneBuilder<'_>, util: Util) {
    gauge(scene, util, false);
}

fn gauge(scene: &mut SceneBuilder<'_>, util: Util, speed: bool) {
    let component = if speed { "Speedometer" } else { "Stressometer" };
    let title = format!("Monitoring Kinetic information using the {component}");
    let id = if speed { "speedometer" } else { "stressometer" };
    scene.title(id, &title);
    scene.configure_base_plate(1, 0, 5);

    let gauge_pos = at(2, 1, 3);

    scene.world().show_section(util.select().layer(0), Face::Up);
    scene.idle(5);

    for x in (0..=6).rev() {
        scene.idle(2);
        scene
            .world()
            .show_section(util.select().position(at(x, 1, 3)), Face::Down);
    }
    scene.idle(10);

    scene.world().set_block(
        gauge_pos,
        State::of(&format!("create:{id}")).facing(Face::Up),
        true,
    );
    scene
        .world()
        .set_kinetic_speed(util.select().position(gauge_pos), 32.0);
    scene.idle(10);

    scene
        .overlay()
        .show_text(80)
        .text(&format!(
            "The {component} displays the current {}",
            if speed {
                "Speed of attached components"
            } else {
                "Stress Capacity of the attached kinetic network"
            }
        ))
        .attach_key_frame()
        .point_at(util.vector().top_of(gauge_pos))
        .place_near_target();
    scene.idle(90);

    if speed {
        scene
            .world()
            .multiply_kinetic_speed(util.select().everywhere(), 4.0);
        scene.effects().rotation_speed_indicator(at(6, 1, 3));
        scene.idle(5);
        scene.effects().indicate_success(gauge_pos);
    } else {
        let state = State::of("create:crushing_wheel").axis(Axis::X);
        scene.world().set_block(at(5, 1, 3), state.clone(), true);
        scene
            .world()
            .set_kinetic_speed(util.select().position(at(5, 1, 3)), 32.0);
        scene
            .world()
            .modify_block_entity(util.select().position(gauge_pos), "stressometer", |e| {
                e.put_float("Value", 0.5)
            });
        scene.effects().indicate_redstone(gauge_pos);
        scene.idle(20);
        scene.world().set_block(at(4, 1, 3), state.clone(), true);
        scene
            .world()
            .set_kinetic_speed(util.select().position(at(4, 1, 3)), 32.0);
        scene
            .world()
            .modify_block_entity(util.select().position(gauge_pos), "stressometer", |e| {
                e.put_float("Value", 0.9)
            });
        scene.effects().indicate_redstone(gauge_pos);
        scene.idle(10);
    }

    scene.idle(30);

    let block_surface = util.vector().block_surface(gauge_pos, Face::North);
    scene
        .overlay()
        .show_controls(block_surface, Pointing::Right, 80)
        .with_item("create:goggles");
    scene.idle(7);
    scene.overlay().show_text(80).text("When wearing Engineers' Goggles, the player can get more detailed information from the Gauge").attach_key_frame().colored(Palette::Medium).point_at(block_surface).place_near_target();
    scene.idle(100);

    let comparator = util.select().from_to(at(2, 1, 1), at(2, 1, 2));
    scene.world().show_section(comparator.clone(), Face::South);
    scene.idle(10);
    scene.world().toggle_redstone_power(comparator.clone());
    scene.effects().indicate_redstone(at(2, 1, 2));
    scene.idle(20);

    scene.overlay().show_text(120).text(&format!("Comparators can emit analog Redstone Signals relative to the {component}'s measurements")).attach_key_frame().colored(Palette::Red).point_at(util.vector().center_of(at(2, 1, 2)).add(0.0, -0.35, 0.0)).place_near_target();
    scene.idle(130);
    scene.mark_as_finished();
}

pub fn creative_motor_mojang(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("creative_motor_mojang", "Mojang's Enigma");
    scene.set_next_up_enabled(false);
    scene.configure_base_plate(0, 0, 15);
    scene.scale_scene_view(0.55);
    scene.show_base_plate();
    scene.idle(15);
    scene.world().show_section(
        util.select().from_to(at(12, 1, 7), at(12, 1, 2)),
        Face::West,
    );
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(5, 1, 2), at(7, 2, 1)), Face::East);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(7, 1, 3), at(7, 1, 8)), Face::North);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(7, 2, 8)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(4, 1, 4)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(4, 1, 6)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(3, 1, 10)), Face::South);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(1, 1, 11)), Face::East);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(11, 1, 3)), Face::Down);
    scene.idle(3);
    scene.world().show_section(
        util.select().from_to(at(11, 2, 3), at(11, 2, 7)),
        Face::North,
    );
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(8, 1, 2), at(10, 1, 2)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(11, 1, 2)), Face::South);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(6, 1, 8), at(5, 1, 8)), Face::East);
    scene.rotate_camera_y(-90.0);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(12, 1, 10)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().position(at(11, 1, 12)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(8, 1, 8), at(11, 1, 8)), Face::West);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(5, 2, 8), at(5, 3, 8)), Face::Down);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(8, 1, 5), at(8, 2, 7)), Face::West);
    scene.idle(3);
    scene
        .world()
        .show_section(util.select().from_to(at(7, 3, 9), at(8, 3, 8)), Face::Up);
    scene.idle(3);
    scene.world().show_section(
        util.select()
            .from_to(at(6, 3, 7), at(9, 3, 7))
            .add(util.select().from_to(at(6, 3, 8), at(6, 3, 10)))
            .add(util.select().from_to(at(7, 3, 10), at(9, 3, 10)))
            .add(util.select().from_to(at(9, 3, 7), at(9, 3, 9))),
        Face::Down,
    );
    scene.idle(3);
    scene.world().show_section(
        util.select().from_to(at(10, 4, 7), at(6, 4, 10)),
        Face::Down,
    );
    scene.idle(3);
    scene.world().show_section(
        util.select().from_to(at(8, 1, 13), at(8, 2, 11)),
        Face::North,
    );
    scene.idle(3);
    scene.idle(20);
}
