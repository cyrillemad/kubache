//! Belts and depots, ported from Create 6.0.10's `BeltScenes` (MIT, the Create Team).

use super::super::builder::{SceneBuilder, Util};
use super::super::geom::{Aabb, Face, Pos, at, v3};
use super::super::scene::{BirdPose, Palette, Pointing};
use super::super::world::State;
use crate::arm::Phase;
use crate::press::Mode;

pub fn belt_connector(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("belt_connector", "Using Mechanical Belts");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene
        .world()
        .show_section(util.select().position(at(3, 0, 5)), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(4, 1, 3), at(4, 1, 5)), Face::Down);
    let shafts = scene
        .world()
        .show_independent_section(util.select().from_to(at(0, 1, 3), at(4, 1, 3)), Face::Down);
    scene.world().move_section(shafts, v3(0.0, 0.0, -1.0), 0);
    scene
        .world()
        .set_kinetic_speed(util.select().position(at(0, 1, 3)), 0.0);
    scene.idle(20);
    let back_end = at(4, 1, 2);
    let front_end = at(0, 1, 2);
    let belt_item = "create:belt_connector";
    let back_end_center = util.vector().center_of(back_end);
    let connect_bb = Aabb::new(back_end_center, back_end_center);
    // The shape of a shaft along z.
    let shaft_bb = Aabb::new(v3(0.3125, 0.3125, 0.0), v3(0.6875, 0.6875, 1.0));
    let around = |p: Pos| {
        let c = p.corner();
        shaft_bb.moved(c.x, c.y, c.z)
    };
    scene
        .overlay()
        .show_controls(util.vector().top_of(back_end), Pointing::Down, 57)
        .right_click()
        .with_item(belt_item);
    scene.idle(7);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Green, back_end, around(back_end), 42);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Black, back_end_center, connect_bb, 50);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(util.vector().top_of(front_end), Pointing::Down, 37)
        .right_click()
        .with_item(belt_item);
    scene.idle(7);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Green, front_end, around(front_end), 17);
    scene.overlay().chase_bounding_box_outline(
        Palette::Black,
        back_end_center,
        connect_bb.expand_towards(-4.0, 0.0, 0.0),
        20,
    );
    scene.idle(20);
    scene.world().move_section(shafts, v3(0.0, -2.0, 0.0), 0);
    scene
        .world()
        .show_section(util.select().from_to(at(0, 1, 2), at(4, 1, 2)), Face::South);
    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .text("Right-Clicking two shafts with a belt item will connect them together")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(2, 1, 2)));
    scene.idle(90);
    let false_selection = util.vector().top_of(back_end.south_by(1));
    scene
        .overlay()
        .show_controls(false_selection, Pointing::Down, 37)
        .right_click()
        .with_item(belt_item);
    scene.idle(7);
    scene.overlay().chase_bounding_box_outline(
        Palette::Red,
        back_end,
        around(back_end.south_by(1)),
        50,
    );
    scene
        .overlay()
        .show_text(80)
        .colored(Palette::Red)
        .text("Accidental selections can be canceled with Right-Click while Sneaking")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().center_of(back_end.south_by(1)));
    scene.idle(43);
    scene
        .overlay()
        .show_controls(false_selection, Pointing::Down, 20)
        .right_click()
        .with_item(belt_item)
        .while_sneaking();
    scene.idle(60);
    let shaft_location = front_end.east();
    scene
        .overlay()
        .show_controls(util.vector().top_of(shaft_location), Pointing::Down, 50)
        .right_click()
        .with_item("create:shaft");
    scene.idle(7);
    scene
        .world()
        .modify_block(shaft_location, |s| s.with("part", "pulley"), true);
    scene.idle(10);
    scene
        .overlay()
        .show_text(43)
        .text("Additional Shafts can be added throughout the Belt")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(shaft_location, Face::North));
    scene.idle(50);
    let attached_shafts = util.select().from_to(at(0, 1, 1), at(1, 1, 1));
    scene
        .world()
        .show_section(attached_shafts.clone(), Face::South);
    scene
        .world()
        .set_kinetic_speed(attached_shafts.clone(), 32.0);
    scene.idle(10);
    scene.effects().rotation_direction_indicator(at(0, 1, 1));
    scene.effects().rotation_direction_indicator(at(1, 1, 1));
    scene.idle(20);
    scene
        .overlay()
        .show_text(50)
        .text("Shafts connected via Belts will rotate with Identical Speed and Direction")
        .place_near_target()
        .point_at(util.vector().block_surface(at(0, 1, 1), Face::North));
    scene.idle(60);
    scene
        .world()
        .hide_section(attached_shafts.clone(), Face::North);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(util.vector().top_of(shaft_location), Pointing::Down, 50)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .modify_block(shaft_location, |s| s.with("part", "middle"), true);
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Added shafts can be removed using the wrench")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(shaft_location, Face::North));
    scene.idle(70);
    scene
        .overlay()
        .show_controls(
            util.vector().top_of(shaft_location.east()),
            Pointing::Down,
            50,
        )
        .right_click()
        .with_item("minecraft:blue_dye");
    scene.idle(7);
    scene.world().modify_block_entity(
        util.select().from_to(at(0, 1, 2), at(4, 1, 2)),
        "belt",
        |e| e.put_string("Dye", "BLUE"),
    );
    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .colored(Palette::Blue)
        .text("Mechanical Belts can be dyed for aesthetic purposes")
        .place_near_target()
        .point_at(util.vector().top_of(shaft_location.east()));
    scene.idle(50);
}

pub fn directions(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("belt_directions", "Valid Orientations for Mechanical Belts");
    scene.configure_base_plate(0, 0, 5);
    scene.set_scene_offset_y(-1.0);
    scene.show_base_plate();
    scene.idle(5);
    let left_shaft = scene
        .world()
        .show_independent_section(util.select().position(at(4, 1, 0)), Face::Down);
    let right_shaft = scene
        .world()
        .show_independent_section(util.select().position(at(0, 1, 0)), Face::Down);
    scene.world().move_section(left_shaft, v3(0.0, 0.0, 2.0), 0);
    scene
        .world()
        .move_section(right_shaft, v3(0.0, 0.0, 2.0), 0);
    scene.idle(1);
    scene
        .world()
        .move_section(left_shaft, v3(-1.0, 0.0, 0.0), 10);
    scene
        .world()
        .move_section(right_shaft, v3(1.0, 1.0, 0.0), 10);
    scene.idle(20);
    let mut from = util.vector().center_of(at(3, 1, 2));
    let mut to = util.vector().center_of(at(1, 2, 2));
    scene.overlay().show_line(Palette::Red, from, to, 70);
    scene.idle(10);
    scene
        .overlay()
        .show_line(Palette::Green, to.add(-1.0, -1.0, 0.0), from, 60);
    scene
        .overlay()
        .show_line(Palette::Green, from.add(0.0, 3.0, 0.0), from, 60);
    scene.idle(20);
    scene
        .overlay()
        .show_text(60)
        .colored(Palette::Red)
        .place_near_target()
        .point_at(to)
        .text("Belts cannot connect in arbitrary directions");
    scene.idle(70);
    from = util.vector().center_of(at(4, 1, 2));
    to = util.vector().center_of(at(0, 1, 2));
    scene
        .world()
        .move_section(left_shaft, v3(1.0, 0.0, 0.0), 10);
    scene
        .world()
        .move_section(right_shaft, v3(-1.0, -1.0, 0.0), 10);
    scene.idle(10);
    scene.overlay().show_line(Palette::Green, from, to, 40);
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .colored(Palette::Green)
        .place_near_target()
        .point_at(to)
        .attach_key_frame()
        .text("1. They can connect horizontally");
    scene.idle(20);
    let first_belt = util.select().from_to(at(4, 1, 1), at(0, 1, 1));
    let mut belt = scene
        .world()
        .show_independent_section(first_belt.clone(), Face::South);
    scene.world().move_section(belt, v3(0.0, 0.0, 1.0), 0);
    scene.idle(20);
    scene.world().hide_independent_section(belt, Face::South);
    scene.idle(15);
    from = util.vector().center_of(at(3, 3, 2));
    to = util.vector().center_of(at(1, 1, 2));
    scene
        .world()
        .move_section(left_shaft, v3(-1.0, 2.0, 0.0), 10);
    scene
        .world()
        .move_section(right_shaft, v3(1.0, 0.0, 0.0), 10);
    scene.idle(10);
    scene.world().rotate_section(left_shaft, 0.0, 0.0, 25.0, 5);
    scene.world().rotate_section(right_shaft, 0.0, 0.0, 25.0, 5);
    scene.overlay().show_line(Palette::Green, from, to, 40);
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .colored(Palette::Green)
        .place_near_target()
        .point_at(to)
        .attach_key_frame()
        .text("2. They can connect diagonally");
    scene.idle(20);
    let second_belt = util.select().from_to(at(3, 3, 2), at(1, 1, 2));
    belt = scene
        .world()
        .show_independent_section(second_belt.clone(), Face::South);
    scene.idle(20);
    scene.world().hide_independent_section(belt, Face::South);
    scene.idle(15);
    from = util.vector().center_of(at(2, 4, 2));
    to = util.vector().center_of(at(2, 1, 2));
    scene
        .world()
        .move_section(left_shaft, v3(-1.0, 1.0, 0.0), 10);
    scene
        .world()
        .move_section(right_shaft, v3(1.0, 0.0, 0.0), 10);
    scene.idle(10);
    scene
        .world()
        .rotate_section(right_shaft, 0.0, 0.0, -25.0, 5);
    scene.overlay().show_line(Palette::Green, from, to, 40);
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .colored(Palette::Green)
        .place_near_target()
        .point_at(to)
        .attach_key_frame()
        .text("3. They can connect vertically");
    scene.idle(20);
    let third_belt = util.select().from_to(at(2, 1, 3), at(2, 4, 3));
    belt = scene
        .world()
        .show_independent_section(third_belt.clone(), Face::South);
    scene.world().move_section(belt, v3(0.0, 0.0, -1.0), 0);
    scene.idle(20);
    scene.world().hide_independent_section(belt, Face::South);
    scene.idle(15);
    from = util.vector().center_of(at(4, 1, 2));
    to = util.vector().center_of(at(0, 1, 2));
    scene
        .world()
        .move_section(left_shaft, v3(2.0, -3.0, 0.0), 10);
    scene
        .world()
        .move_section(right_shaft, v3(-2.0, 0.0, 0.0), 10);
    scene.idle(10);
    scene
        .world()
        .rotate_section(right_shaft, 90.0, 0.0, -25.0, 5);
    scene
        .world()
        .rotate_section(left_shaft, 90.0, 0.0, -50.0, 5);
    scene.overlay().show_line(Palette::Green, from, to, 60);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .colored(Palette::Green)
        .place_near_target()
        .point_at(to)
        .attach_key_frame()
        .text("4. And they can connect vertical shafts horizontally");
    scene.idle(20);
    let fourth_belt = util.select().from_to(at(4, 1, 4), at(0, 1, 4));
    belt = scene
        .world()
        .show_independent_section(fourth_belt.clone(), Face::Down);
    scene
        .world()
        .move_section(belt, v3(0.0, 1.0 / 512.0, -2.0), 0);
    scene.idle(40);
    scene.world().hide_independent_section(belt, Face::Up);
    scene.idle(15);
    scene.world().hide_independent_section(left_shaft, Face::Up);
    scene
        .world()
        .hide_independent_section(right_shaft, Face::Up);
    scene.idle(15);
    scene.world().show_section(first_belt.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(second_belt.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(third_belt.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(fourth_belt.clone(), Face::Down);
    scene.idle(10);
    scene.overlay().show_text(160).text(
        "These are all possible directions. Belts can span any Length between 2 and 20 blocks",
    );
    scene.mark_as_finished();
}

pub fn transport(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("belt_transport", "Using Mechanical Belts for Logistics");
    scene.configure_base_plate(0, 0, 5);
    scene.set_scene_offset_y(-1.0);
    scene
        .world()
        .modify_kinetic_speed(util.select().everywhere(), |f| -0.6 * f);
    scene.show_base_plate();
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 1, 3), at(2, 1, 5)), Face::Down);
    scene.idle(20);
    scene
        .world()
        .show_section(util.select().from_to(at(2, 1, 2), at(4, 3, 2)), Face::South);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().from_to(at(1, 1, 2), at(0, 1, 2)), Face::South);
    scene.idle(10);
    scene.special().move_point_of_interest(at(2, 2, 0));
    let stack = "minecraft:copper_block";
    let mut item = scene.world().create_item_entity(
        util.vector().center_of(at(0, 4, 2)),
        v3(0.0, 0.0, 0.0),
        stack,
    );
    scene.idle(13);
    scene.world().discard_entity(item);
    let belt_end = at(0, 1, 2);
    scene
        .world()
        .create_item_on_belt(belt_end, Face::Down, stack);
    scene.idle(20);
    let parrot = scene.special().create_birb(
        util.vector().top_of(at(0, 1, 2)).add(0.0, -3.0 / 16.0, 0.0),
        BirdPose::PointOfInterest,
    );
    scene.special().move_parrot(parrot, v3(1.78, 0.0, 0.0), 40);
    scene.special().move_point_of_interest(at(1, 1, 3));
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .point_at(util.vector().top_of(belt_end))
        .text("Moving belts will transport Items and other Entities");
    scene.idle(20);
    item = scene.world().create_item_entity(
        util.vector().center_of(at(0, 4, 2)),
        v3(0.0, 0.0, 0.0),
        stack,
    );
    scene.special().move_point_of_interest(at(0, 3, 2));
    scene.idle(10);
    scene.special().move_point_of_interest(belt_end);
    scene.idle(3);
    scene.world().discard_entity(item);
    scene
        .world()
        .create_item_on_belt(belt_end, Face::Down, stack);
    scene.idle(8);
    scene.special().move_point_of_interest(at(3, 2, 1));
    scene.special().move_parrot(parrot, v3(2.1, 2.1, 0.0), 60);
    scene.idle(20);
    scene.special().move_point_of_interest(at(5, 5, 2));
    scene.idle(30);
    scene.special().move_point_of_interest(at(2, 1, 5));
    scene.idle(10);
    scene.special().move_parrot(parrot, v3(0.23, 0.0, 0.0), 5);
    scene.idle(5);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(10);
    scene.world().discard_item_entities();
    scene.special().move_point_of_interest(at(2, 5, 4));
    let top_of = util.vector().top_of(at(3, 2, 2)).add(-0.1, 0.3, 0.0);
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 60)
        .right_click();
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .point_at(top_of.add(0.0, -0.1, 0.0))
        .attach_key_frame()
        .text("Right-Click with an empty hand to take items off a belt");
    scene.idle(20);
    scene.world().remove_items_from_belt(at(3, 2, 2));
    scene.effects().indicate_success(at(3, 2, 2));
    scene.idle(20);
    scene.special().change_birb_pose(parrot, BirdPose::Cursor);
}

pub fn belts_can_be_encased(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("belt_casing", "Encasing Belts");
    scene.configure_base_plate(0, 0, 5);
    scene.set_scene_offset_y(-1.0);
    scene.show_base_plate();
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().layers_from(1), Face::Down);
    scene.idle(20);
    let brass_casing_item = "create:brass_casing";
    let andesite_casing_item = "create:andesite_casing";
    let belt_pos = at(3, 1, 0);
    let belt_pos2 = at(0, 2, 3);
    let belt_pos3 = at(1, 4, 4);
    scene
        .overlay()
        .show_controls(util.vector().top_of(belt_pos), Pointing::Down, 20)
        .right_click()
        .with_item(brass_casing_item);
    scene.idle(7);
    scene
        .world()
        .modify_block(belt_pos, |s| s.with("casing", "true"), true);
    scene.idle(20);
    scene
        .overlay()
        .show_controls(util.vector().top_of(belt_pos2), Pointing::Down, 20)
        .right_click()
        .with_item(andesite_casing_item);
    scene.idle(7);
    scene
        .world()
        .modify_block(belt_pos2, |s| s.with("casing", "true"), true);
    scene
        .world()
        .modify_block_entity(util.select().position(belt_pos2), "belt", |e| {
            e.put_string("Casing", "ANDESITE")
        });
    scene.idle(20);
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(belt_pos3, Face::East),
            Pointing::Right,
            20,
        )
        .right_click()
        .with_item(brass_casing_item);
    scene.idle(7);
    scene
        .world()
        .modify_block(belt_pos3, |s| s.with("casing", "true"), true);
    scene.idle(20);
    scene
        .overlay()
        .show_text(80)
        .text("Brass or Andesite Casing can be used to decorate Mechanical Belts")
        .attach_key_frame()
        .point_at(util.vector().center_of(belt_pos2));
    scene.idle(40);
    // `Collections.shuffle`: one of its orders.
    let andesite_belts = [2, 1, 3].map(|x| belt_pos2.relative(Face::East, x));
    let down = |x| belt_pos3.offset(x, -x, 0);
    let brass_belts = [
        down(2),
        belt_pos.south_by(1),
        down(1),
        belt_pos.south_by(3),
        down(3),
        belt_pos.south_by(2),
    ];
    for pos in andesite_belts {
        scene.idle(4);
        scene
            .world()
            .modify_block(pos, |s| s.with("casing", "true"), true);
        scene
            .world()
            .modify_block_entity(util.select().position(pos), "belt", |e| {
                e.put_string("Casing", "ANDESITE")
            });
    }
    for pos in brass_belts {
        scene.idle(4);
        scene
            .world()
            .modify_block(pos, |s| s.with("casing", "true"), true);
    }
    scene.idle(30);
    scene.add_keyframe();
    scene
        .overlay()
        .show_controls(util.vector().top_of(belt_pos.south()), Pointing::Down, 40)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .modify_block(belt_pos.south(), |s| s.with("casing", "false"), true);
    scene
        .overlay()
        .show_text(80)
        .text("A wrench can be used to remove the casing")
        .place_near_target()
        .point_at(util.vector().block_surface(belt_pos.south(), Face::West));
}

pub fn depot(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("depot", "Using Depots");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    scene
        .world()
        .set_block(at(3, 2, 2), State::of("minecraft:water"), false);
    let depot_pos = at(2, 1, 2);
    scene
        .world()
        .show_section(util.select().position(at(2, 1, 2)), Face::Down);
    let top_of = util.vector().top_of(depot_pos);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .text("Depots can serve as 'stationary' belt elements")
        .place_near_target()
        .point_at(top_of);
    scene.idle(70);
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 20)
        .right_click()
        .with_item("minecraft:copper_block");
    scene.idle(7);
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::North, "minecraft:copper_block");
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("Right-Click to manually place or remove Items from it")
        .place_near_target()
        .point_at(top_of);
    scene.idle(80);
    scene
        .overlay()
        .show_controls(top_of, Pointing::Down, 20)
        .right_click();
    scene.idle(7);
    scene.world().remove_items_from_belt(depot_pos);
    scene.effects().indicate_success(depot_pos);
    scene.idle(20);
    scene
        .world()
        .show_section(util.select().position(depot_pos.above_by(2)), Face::South);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("Just like Mechanical Belts, it can provide items to processing")
        .place_near_target()
        .point_at(
            util.vector()
                .block_surface(depot_pos.above_by(2), Face::West),
        );
    let bottle = "minecraft:bucket";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::North, bottle);
    scene.idle(20);
    scene.world().modify_block_entity(
        util.select().position(depot_pos.above_by(2)),
        "spout",
        |e| e.put_int("ProcessingTicks", 20),
    );
    scene.idle(20);
    scene.world().remove_items_from_belt(depot_pos);
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::Up, "minecraft:water_bucket");
    // `Splash`: a virtual spout splashes nothing.
    scene.idle(30);
    scene.world().remove_items_from_belt(depot_pos);
    scene
        .world()
        .hide_section(util.select().position(depot_pos.above_by(2)), Face::South);
    scene.idle(20);
    let spout = scene.world().show_independent_section(
        util.select().position(depot_pos.above_by(2).west()),
        Face::South,
    );
    scene.world().move_section(spout, v3(1.0, 0.0, 0.0), 0);
    let press_pos = depot_pos.above_by(2).west();
    let copper = "minecraft:copper_ingot";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::North, copper);
    let depot_center = util.vector().center_of(depot_pos);
    scene.idle(10);
    scene.world().start_press(press_pos, Mode::Belt);
    scene.idle(15);
    scene
        .world()
        .pressing_particles(depot_center.add(0.0, 8.0 / 16.0, 0.0), copper);
    scene.world().remove_items_from_belt(depot_pos);
    let sheet = "create:copper_sheet";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::Up, sheet);
    scene.idle(20);
    scene.world().hide_independent_section(spout, Face::South);
    scene.idle(10);
    let fan_select = util
        .select()
        .from_to(at(4, 1, 3), at(5, 2, 2))
        .add(util.select().position(at(3, 1, 2)))
        .add(util.select().position(at(5, 0, 2)));
    scene.world().show_section(fan_select.clone(), Face::South);
    let water = scene
        .world()
        .show_independent_section(util.select().position(at(3, 1, 0)), Face::South);
    scene.world().move_section(water, v3(0.0, 1.0, 2.0), 0);
    scene.idle(30);
    scene.world().hide_section(fan_select.clone(), Face::South);
    scene.world().hide_independent_section(water, Face::South);
    scene.idle(30);
    scene.world().show_section(
        util.select()
            .from_to(at(2, 1, 4), at(2, 1, 5))
            .add(util.select().position(at(2, 0, 5))),
        Face::Down,
    );
    let arm_pos = at(2, 1, 4);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .text("...as well as provide Items to Mechanical Arms")
        .place_near_target()
        .point_at(util.vector().block_surface(arm_pos, Face::West));
    scene.idle(20);
    scene
        .world()
        .instruct_arm(arm_pos, Phase::MoveToInput, None, 0);
    scene.idle(37);
    scene.world().remove_items_from_belt(depot_pos);
    scene
        .world()
        .instruct_arm(arm_pos, Phase::SearchOutputs, Some(sheet), -1);
}
