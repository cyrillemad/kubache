//! Pipes, pumps, tanks and what else moves fluids, ported from Create 6.0.10's `PipeScenes`,
//! `PumpScenes`, `FluidTankScenes`, `HosePulleyScenes`, `SpoutScenes` and `DrainScenes` (MIT, the
//! Create Team).

use super::super::builder::{SceneBuilder, Util};
use super::super::geom::{Aabb, Face, V3, at, v3};
use super::super::scene::{Emitter, Palette, Pointing};
use super::super::world::State;
use crate::tank::Fluid;

/// `FluidPipeBlock.getAxisState(Axis.X)`.
fn straight_pipe() -> State {
    Face::ALL
        .into_iter()
        .fold(State::of("create:fluid_pipe"), |s, f| {
            s.with(f.name(), matches!(f, Face::East | Face::West))
        })
}

/// A pump turned about.
fn reversed(s: State) -> State {
    let facing = Face::ALL
        .into_iter()
        .find(|f| s.get("facing") == Some(f.name()));
    match facing {
        Some(f) => s.with("facing", f.opposite().name()),
        None => s,
    }
}

/// `AABB.move(Vec3)`.
fn about(bb: Aabb, at: V3) -> Aabb {
    bb.moved(at.x, at.y, at.z)
}

/// `VecHelper.offsetRandomly(Vec3.ZERO, random, .1f)`, the same `i`th throw at each start.
fn scatter(i: u32) -> V3 {
    let part = |k: u32| {
        let hash = (i * 3 + k + 1).wrapping_mul(0x9E37_79B1);
        (f64::from(hash) / f64::from(u32::MAX) - 0.5) * 0.2
    };
    v3(part(0), part(1), part(2))
}

pub fn pipe_flow(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("fluid_pipe_flow", "Moving Fluids using Copper Pipes");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let pipe_state = State::of("create:fluid_pipe")
        .with("up", "false")
        .with("down", "false");
    scene.world().set_block(
        at(2, 1, 1),
        pipe_state
            .clone()
            .with("north", "false")
            .with("south", "false"),
        false,
    );
    scene.world().set_block(
        at(1, 1, 2),
        pipe_state
            .clone()
            .with("west", "false")
            .with("east", "false"),
        false,
    );
    let large_cog = util.select().position(at(5, 0, 1));
    let kinetics = util.select().from_to(at(5, 1, 0), at(3, 1, 0));
    let tank = util.select().from_to(at(4, 1, 2), at(4, 2, 2));
    let tank2 = util.select().from_to(at(0, 1, 3), at(0, 2, 3));
    let stray_pipes = util
        .select()
        .from_to(at(2, 1, 2), at(2, 2, 2))
        .add(util.select().from_to(at(1, 2, 2), at(1, 3, 2)));
    scene.world().show_section(tank.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(tank2.clone(), Face::Down);
    scene.world().fill_tank(at(4, 1, 2), Fluid::Lava, 10000);
    scene.idle(10);
    for i in (1..=4).rev() {
        scene.world().show_section(
            util.select().position(at(i, 1, 1)),
            if i == 4 { Face::South } else { Face::East },
        );
        scene.idle(3);
    }
    scene
        .overlay()
        .show_text(60)
        .text("Fluid Pipes can connect two or more fluid sources and targets")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(1, 1, 1)));
    for i in 2..=3 {
        scene
            .world()
            .show_section(util.select().position(at(1, 1, i)), Face::North);
        scene.idle(3);
    }
    scene.idle(60);
    scene
        .overlay()
        .show_controls(util.vector().center_of(at(2, 1, 1)), Pointing::Down, 40)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .restore_blocks(util.select().position(at(2, 1, 1)));
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .point_at(util.vector().center_of(at(2, 1, 1)))
        .place_near_target()
        .text("Using a wrench, a straight pipe segment can be given a window");
    scene.idle(40);
    scene
        .overlay()
        .show_controls(util.vector().center_of(at(1, 1, 2)), Pointing::Down, 10)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .restore_blocks(util.select().position(at(1, 1, 2)));
    scene.idle(40);
    let center = util.vector().center_of(at(2, 1, 2));
    let bb = Aabb::new(center, center).inflate(1.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0);
    let bb1 = bb.moved(-0.5, 0.0, 0.0);
    let bb2 = bb.moved(0.0, 0.0, -0.5);
    scene.world().show_section(stray_pipes.clone(), Face::Down);
    scene.idle(10);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Red, bb1, bb, 1);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Red, bb2, bb, 1);
    scene.idle(1);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Red, bb1, bb1, 50);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Red, bb2, bb2, 50);
    scene.idle(10);
    scene
        .overlay()
        .show_text(55)
        .attach_key_frame()
        .point_at(util.vector().center_of(at(2, 1, 2)))
        .place_near_target()
        .colored(Palette::Red)
        .text("Windowed pipes will not connect to any other adjacent pipe segments");
    scene.idle(60);
    scene.world().hide_section(stray_pipes.clone(), Face::Up);
    scene.idle(10);
    let pump_pos = at(3, 1, 1);
    scene.world().set_block(
        pump_pos,
        State::of("create:mechanical_pump").with("facing", "west"),
        true,
    );
    scene.idle(10);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.world().show_section(kinetics.clone(), Face::South);
    scene.idle(10);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 0.25);
    scene
        .world()
        .set_kinetic_speed(util.select().position(pump_pos), 8.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .point_at(util.vector().top_of(pump_pos))
        .place_near_target()
        .text("Powered by Mechanical Pumps, the Pipes can transport Fluids");
    scene.idle(85);
    scene
        .overlay()
        .show_outline_with_text(tank.clone(), 40)
        .colored(Palette::Red)
        .place_near_target()
        .text("No fluid is being extracted at first");
    scene.idle(70);
    let slot = scene.slot();
    scene
        .overlay()
        .show_outline(Palette::Green, slot, tank.clone(), 100);
    scene.idle(5);
    let slot = scene.slot();
    scene
        .overlay()
        .show_outline(Palette::Green, slot, tank2.clone(), 100);
    scene.idle(5);
    scene
        .overlay()
        .show_text(100)
        .attach_key_frame()
        .independent(0)
        .text("Once the flow connects them, the endpoints gradually transfer their contents");
    scene.overlay().show_line(
        Palette::Green,
        util.vector().block_surface(at(4, 2, 2), Face::West),
        util.vector().block_surface(at(0, 2, 3), Face::East),
        80,
    );
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 2.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.idle(120);
    scene
        .overlay()
        .show_text(60)
        .text("Thus, the Pipe blocks themselves never 'physically' contain any fluid")
        .place_near_target()
        .point_at(util.vector().top_of(at(1, 1, 1)));
    scene.idle(50);
}

pub fn pipe_interaction(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "fluid_pipe_interaction",
        "Draining and Filling fluid containers",
    );
    scene.configure_base_plate(0, 1, 5);
    scene.show_base_plate();
    scene.idle(5);
    let pump_pos = at(2, 1, 4);
    let large_cog = util.select().position(at(5, 0, 4));
    let kinetics = util.select().from_to(at(5, 1, 5), at(2, 1, 5));
    let pipes = util
        .select()
        .from_to(at(1, 1, 4), at(3, 1, 3))
        .add(util.select().position(at(3, 1, 2)));
    let tank = util.select().from_to(at(4, 1, 3), at(4, 2, 3));
    let drain = util.select().position(at(1, 1, 2));
    let basin = util.select().position(at(3, 1, 1));
    let water_source_s = util.select().position(at(1, 1, 1));
    let water_target_s = util.select().position(at(4, 1, 1));
    let water_target2_s = util.select().from_to(at(4, 0, 0), at(4, 1, 0));
    scene
        .world()
        .set_kinetic_speed(util.select().position(pump_pos), 0.0);
    scene.world().show_section(pipes.clone(), Face::Down);
    scene.idle(10);
    scene.world().show_section(basin.clone(), Face::South);
    scene.idle(5);
    scene.world().show_section(drain.clone(), Face::South);
    scene.idle(5);
    scene.world().show_section(tank.clone(), Face::West);
    scene
        .overlay()
        .show_text(60)
        .text("Endpoints of a pipe network can interact with a variety of blocks")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(1, 1, 3), Face::North));
    scene.idle(60);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.idle(5);
    scene.world().show_section(kinetics.clone(), Face::North);
    scene.idle(10);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 0.5);
    scene
        .world()
        .set_kinetic_speed(util.select().position(pump_pos), 32.0);
    let drain_pos = at(1, 1, 2);
    scene.world().fill_tank(drain_pos, Fluid::Water, 1500);
    scene.idle(50);
    let slot = scene.slot();
    scene
        .overlay()
        .show_outline(Palette::Medium, slot, drain.clone(), 40);
    scene.idle(5);
    let slot = scene.slot();
    scene
        .overlay()
        .show_outline(Palette::Medium, slot, tank.clone(), 40);
    scene.idle(5);
    let slot = scene.slot();
    scene
        .overlay()
        .show_outline(Palette::Medium, slot, basin.clone(), 40);
    scene.idle(5);
    scene
        .overlay()
        .show_text(60)
        .text("Any block with fluid storage capabilities can be filled or drained")
        .attach_key_frame()
        .colored(Palette::Medium)
        .place_near_target()
        .point_at(util.vector().block_surface(drain_pos, Face::Up));
    scene.idle(100);
    scene.world().hide_section(drain.clone(), Face::North);
    scene.idle(5);
    scene.world().hide_section(tank.clone(), Face::East);
    scene.idle(5);
    scene.world().set_block(drain_pos, State::air(), false);
    scene.world().propagate_pipe_change(pump_pos);
    scene.world().hide_section(basin.clone(), Face::North);
    scene.idle(5);
    scene.world().set_block(at(3, 1, 1), State::air(), false);
    scene.idle(5);
    scene.world().set_block(
        at(3, 1, 3),
        State::of("create:glass_fluid_pipe").with("axis", "z"),
        false,
    );
    scene.idle(10);
    scene.world().propagate_pipe_change(pump_pos);
    let water = scene
        .world()
        .show_independent_section(water_source_s.clone(), Face::Down);
    scene.world().move_section(water, v3(0.0, 0.0, 1.0), 0);
    scene.idle(10);
    scene
        .world()
        .set_block(drain_pos, State::of("minecraft:water"), false);
    scene.idle(20);
    scene
        .overlay()
        .show_text(60)
        .text("Source blocks right in front of an open end can be picked up...")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(drain_pos, Face::South));
    scene.idle(40);
    scene
        .world()
        .set_block(drain_pos.north(), State::air(), false);
    scene.idle(40);
    let target = scene
        .world()
        .show_independent_section(water_target_s.clone(), Face::Up);
    scene.world().move_section(target, v3(-1.0, 0.0, 0.0), 0);
    scene.idle(5);
    scene
        .world()
        .show_section_and_merge(water_target2_s.clone(), Face::Up, target);
    scene
        .overlay()
        .show_text(60)
        .text("...while spilling into empty spaces can create fluid sources")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(3, 1, 2), Face::North));
    scene.idle(80);
    scene.world().hide_independent_section(target, Face::Down);
    scene.idle(5);
    scene.world().set_block(
        drain_pos,
        State::of("minecraft:bee_nest").with("honey_level", "5"),
        false,
    );
    scene.world().show_section(drain.clone(), Face::Down);
    scene
        .world()
        .set_block(at(3, 1, 2), State::of("create:fluid_tank"), false);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .text("Pipes can also extract fluids from a handful of other blocks directly")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(drain_pos));
    scene.idle(60);
    scene.world().set_block(
        drain_pos,
        State::of("minecraft:bee_nest").with("honey_level", "0"),
        false,
    );
}

pub fn pipe_encasing(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("encased_fluid_pipe", "Encasing Fluid Pipes");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().position(at(2, 0, 5)), Face::Up);
    scene.idle(5);
    scene
        .world()
        .show_section(util.select().layer(1), Face::Down);
    scene.idle(15);
    let copper_encased = State::of("create:encased_fluid_pipe")
        .with("south", "true")
        .with("west", "true");
    let casing_item = "create:copper_casing";
    scene
        .overlay()
        .show_controls(util.vector().top_of(at(3, 1, 1)), Pointing::Down, 60)
        .right_click()
        .with_item(casing_item);
    scene.idle(7);
    scene.world().set_block(at(3, 1, 1), copper_encased, true);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .text("Copper Casing can be used to decorate Fluid Pipes")
        .attach_key_frame()
        .point_at(util.vector().top_of(at(3, 1, 1)));
    scene.idle(70);
    scene.world().destroy_block(at(2, 1, 1));
    scene.world().modify_block(
        at(1, 1, 1),
        |s| s.with("east", "false").with("north", "true"),
        false,
    );
    scene.idle(5);
    scene
        .overlay()
        .show_line(Palette::Red, v3(1.5, 1.75, 1.0), v3(1.5, 1.75, 2.0), 80);
    scene.idle(5);
    scene.add_keyframe();
    scene
        .overlay()
        .show_line(Palette::Green, v3(3.5, 2.0, 1.5), v3(3.5, 2.0, 2.0), 80);
    scene
        .overlay()
        .show_line(Palette::Green, v3(3.0, 2.0, 1.5), v3(3.5, 2.0, 1.5), 80);
    scene.idle(25);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .text("Aside from being concealed, Encased Pipes are locked into their connectivity state")
        .point_at(util.vector().block_surface(at(3, 1, 1), Face::West));
    scene.idle(70);
    let default_state = Face::ALL
        .into_iter()
        .fold(State::of("create:fluid_pipe"), |s, f| {
            s.with(f.name(), "false")
        });
    scene.world().set_block(
        at(3, 2, 1),
        default_state
            .clone()
            .with("east", "true")
            .with("west", "true"),
        false,
    );
    scene.world().set_block(
        at(1, 2, 1),
        default_state
            .clone()
            .with("up", "true")
            .with("down", "true"),
        false,
    );
    scene
        .world()
        .show_section(util.select().layer(2), Face::Down);
    scene.idle(10);
    scene.world().modify_block(
        at(1, 1, 1),
        |s| s.with("up", "true").with("north", "false"),
        false,
    );
    scene.idle(20);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .colored(Palette::Red)
        .text("It will no longer react to any neighbouring blocks being added or removed")
        .attach_key_frame()
        .point_at(util.vector().center_of(at(3, 2, 1)));
    scene.idle(20);
}

pub fn valve(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("valve_pipe", "Controlling Fluid flow using Valves");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    let cogs = util.select().from_to(at(5, 0, 2), at(5, 1, 2));
    let tank1 = util.select().from_to(at(3, 1, 3), at(3, 2, 3));
    let tank2 = util.select().from_to(at(1, 1, 3), at(1, 2, 3));
    let valve_pos = at(2, 1, 1);
    let handle_pos = at(2, 2, 1);
    let pump_pos = at(4, 1, 2);
    let pipes1 = util.select().from_to(at(4, 1, 3), at(4, 1, 1));
    let pipes2 = util.select().from_to(at(3, 1, 1), at(1, 1, 1));
    let pipes3 = util.select().from_to(at(0, 1, 1), at(0, 1, 3));
    scene.world().set_kinetic_speed(pipes1.clone(), 0.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene.world().set_block(valve_pos, straight_pipe(), false);
    scene.world().set_block(at(3, 1, 1), State::air(), false);
    scene.world().set_block(
        at(3, 1, 1),
        State::of("create:glass_fluid_pipe").with("axis", "x"),
        false,
    );
    scene.idle(5);
    scene.world().show_section(tank1.clone(), Face::North);
    scene.idle(5);
    scene.world().show_section(tank2.clone(), Face::North);
    scene.idle(10);
    scene.world().show_section(pipes1.clone(), Face::West);
    scene.idle(5);
    scene.world().show_section(pipes2.clone(), Face::South);
    scene.idle(5);
    scene.world().show_section(pipes3.clone(), Face::East);
    scene.idle(15);
    scene.world().destroy_block(valve_pos);
    scene
        .world()
        .restore_blocks(util.select().position(valve_pos));
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .text("Valve pipes help control fluids propagating through pipe networks")
        .attach_key_frame()
        .point_at(util.vector().block_surface(valve_pos, Face::West));
    scene.idle(75);
    scene.world().show_section(cogs.clone(), Face::West);
    scene.idle(10);
    scene
        .world()
        .set_kinetic_speed(util.select().position(pump_pos), 64.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .text("Their shaft input controls whether fluid is currently allowed through")
        .attach_key_frame()
        .point_at(util.vector().top_of(valve_pos));
    scene.idle(60);
    let handle_link = scene
        .world()
        .show_independent_section(util.select().position(handle_pos), Face::Down);
    scene.idle(15);
    let valve_kinetics = util.select().from_to(at(2, 1, 1), at(2, 2, 1));
    scene
        .world()
        .set_kinetic_speed(valve_kinetics.clone(), 16.0);
    scene
        .world()
        .rotate_section(handle_link, 0.0, 90.0, 0.0, 22);
    scene.effects().rotation_speed_indicator(handle_pos);
    scene.world().valve_speed_changed(valve_pos);
    scene.idle(22);
    scene
        .world()
        .modify_block(valve_pos, |s| s.with("enabled", "true"), false);
    scene.effects().indicate_success(valve_pos);
    scene.idle(5);
    scene.world().set_kinetic_speed(valve_kinetics.clone(), 0.0);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .text("Given Rotational Force in the opening direction, the valve will open up")
        .attach_key_frame()
        .point_at(util.vector().block_surface(valve_pos, Face::North));
    scene.idle(90);
    scene
        .overlay()
        .show_text(50)
        .place_near_target()
        .text("It can be closed again by reversing the input rotation")
        .attach_key_frame()
        .point_at(util.vector().block_surface(valve_pos, Face::North));
    scene.idle(40);
    scene
        .world()
        .set_kinetic_speed(valve_kinetics.clone(), -16.0);
    scene
        .world()
        .rotate_section(handle_link, 0.0, -90.0, 0.0, 22);
    scene.effects().rotation_speed_indicator(handle_pos);
    scene.world().valve_speed_changed(valve_pos);
    scene.idle(22);
    scene
        .world()
        .modify_block(valve_pos, |s| s.with("enabled", "false"), false);
    scene.effects().indicate_redstone(valve_pos);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(5);
    scene.world().set_kinetic_speed(valve_kinetics.clone(), 0.0);
}

pub fn smart_pipe(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("smart_pipe", "Controlling Fluid flow using Smart Pipes");
    scene.configure_base_plate(1, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let tank1 = util.select().from_to(at(4, 1, 3), at(4, 2, 3));
    let tank2 = util.select().from_to(at(4, 1, 4), at(4, 2, 4));
    let additional_pipes = util.select().from_to(at(3, 1, 4), at(1, 1, 4));
    let main_pipes = util.select().from_to(at(3, 1, 3), at(1, 1, 1));
    let kinetics1 = util.select().from_to(at(0, 0, 2), at(0, 0, 5));
    let kinetics2 = util.select().position(at(1, 0, 5));
    let basin_pos = at(4, 1, 1);
    let pump_pos = at(1, 1, 2);
    let pump = util.select().position(at(1, 1, 2));
    let basin = util.select().position(basin_pos);
    let smart_pos = at(3, 1, 1);
    scene.world().fill_tank(basin_pos, Fluid::Milk, 1000);
    scene.world().set_block(at(3, 1, 3), straight_pipe(), false);
    scene.world().set_block(smart_pos, straight_pipe(), false);
    scene.world().set_block(
        at(2, 1, 3),
        State::of("create:glass_fluid_pipe").with("axis", "x"),
        false,
    );
    scene.world().set_block(
        at(1, 1, 3),
        straight_pipe().with("north", "true").with("west", "false"),
        false,
    );
    scene.world().show_section(basin.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(tank1.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(main_pipes.clone(), Face::East);
    scene.idle(15);
    scene.world().destroy_block(smart_pos);
    scene
        .world()
        .restore_blocks(util.select().position(smart_pos));
    let filter_vec = util.vector().top_of(smart_pos).add(-0.25, 0.0, 0.0);
    scene
        .overlay()
        .show_text(50)
        .place_near_target()
        .text("Smart pipes can help control flows by fluid type")
        .point_at(filter_vec);
    scene.idle(60);
    scene
        .overlay()
        .show_outline_with_text(util.select().position(basin_pos), 80)
        .place_near_target()
        .colored(Palette::Green)
        .text("When placed directly at the source, they can specify the type of fluid to extract")
        .attach_key_frame()
        .point_at(filter_vec);
    scene.idle(90);
    let bucket = "create:chocolate_bucket";
    let milk_bucket = "minecraft:milk_bucket";
    scene
        .overlay()
        .show_controls(filter_vec, Pointing::Down, 80)
        .right_click()
        .with_item(bucket);
    scene.idle(7);
    scene
        .world()
        .set_filter_data(util.select().position(at(3, 1, 1)), bucket);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .place_near_target()
        .attach_key_frame()
        .text("Simply Right-Click their filter slot with any item containing the desired fluid")
        .point_at(filter_vec);
    scene.idle(50);
    scene.world().show_section(kinetics2.clone(), Face::West);
    scene.world().set_kinetic_speed(kinetics2.clone(), 24.0);
    scene.idle(5);
    scene.world().show_section(kinetics1.clone(), Face::East);
    scene.world().set_kinetic_speed(kinetics1.clone(), -24.0);
    scene.idle(10);
    scene.world().set_kinetic_speed(pump.clone(), 48.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(100);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(15);
    scene.world().show_section(tank2.clone(), Face::Down);
    scene
        .world()
        .show_section(additional_pipes.clone(), Face::North);
    scene.world().set_block(at(3, 1, 1), straight_pipe(), true);
    scene.idle(10);
    for i in 0..3 {
        let pos = at(1 + i, 1, 3);
        scene.world().destroy_block(pos);
        scene.world().restore_blocks(util.select().position(pos));
        scene.idle(2);
    }
    scene.idle(15);
    scene.world().fill_tank(basin_pos, Fluid::Chocolate, 1000);
    scene.idle(10);
    scene.overlay().show_text(80).place_near_target().colored(Palette::Green).text("When placed further down a pipe network, smart pipes will only let matching fluids continue").attach_key_frame().point_at(filter_vec.add(-1.0, 0.0, 2.0));
    scene.idle(90);
    scene
        .overlay()
        .show_controls(filter_vec.add(-1.0, 0.0, 3.0), Pointing::Down, 30)
        .right_click()
        .with_item(milk_bucket);
    scene.idle(7);
    scene
        .world()
        .set_filter_data(util.select().position(at(2, 1, 4)), milk_bucket);
    scene.idle(30);
    scene
        .overlay()
        .show_controls(filter_vec.add(-1.0, 0.0, 2.0), Pointing::Down, 30)
        .right_click()
        .with_item(bucket);
    scene.idle(7);
    scene
        .world()
        .set_filter_data(util.select().position(at(2, 1, 3)), bucket);
    scene.idle(30);
    scene.world().set_kinetic_speed(kinetics2.clone(), 24.0);
    scene.world().set_kinetic_speed(kinetics1.clone(), -24.0);
    scene.world().set_kinetic_speed(pump.clone(), 48.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.idle(40);
}

pub fn pump_flow(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "mechanical_pump_flow",
        "Fluid Transportation using Mechanical Pumps",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), -1.0);
    scene.idle(5);
    let pump_pos = at(2, 1, 1);
    let tank1 = util.select().from_to(at(0, 2, 3), at(0, 1, 3));
    let tank2 = util.select().from_to(at(4, 2, 3), at(4, 1, 3));
    let pipes = util.select().from_to(at(3, 1, 3), at(1, 1, 1));
    let large_cog = util.select().position(at(5, 0, 1));
    let kinetics = util.select().from_to(at(5, 1, 0), at(2, 1, 0));
    let lever_pos = at(4, 2, 0);
    let pump = util.select().position(pump_pos);
    scene.world().set_block(pump_pos, straight_pipe(), false);
    scene.world().show_section(tank1.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(tank2.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(pipes.clone(), Face::North);
    scene.idle(15);
    scene.world().destroy_block(pump_pos);
    scene.world().restore_blocks(pump.clone());
    scene.world().modify_block(pump_pos, reversed, false);
    scene.world().set_kinetic_speed(pump.clone(), 0.0);
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .text("Mechanical Pumps govern the flow of their attached pipe networks")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(pump_pos));
    scene.idle(70);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.idle(5);
    scene.world().show_section(kinetics.clone(), Face::South);
    scene
        .world()
        .show_section(util.select().position(lever_pos), Face::South);
    scene.idle(10);
    scene.world().set_kinetic_speed(pump.clone(), 64.0);
    scene.world().propagate_pipe_change(pump_pos);
    scene
        .effects()
        .rotation_direction_indicator(pump_pos.north());
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .text("Their arrow indicates the direction of flow")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(pump_pos).add(-0.5, -0.125, 0.0));
    let bb1 = Aabb::new(V3::ZERO, V3::ZERO)
        .inflate(0.25, 0.25, 0.0)
        .moved(0.0, 0.0, 0.25);
    let bb2 = Aabb::new(V3::ZERO, V3::ZERO).inflate(0.25, 0.25, 1.25);
    scene.idle(65);
    let pulls = scene.slot();
    let out = scene.slot();
    scene.overlay().chase_bounding_box_outline(
        Palette::Input,
        pulls.clone(),
        about(bb1, util.vector().center_of(at(3, 1, 3))),
        3,
    );
    scene.idle(2);
    scene.overlay().chase_bounding_box_outline(
        Palette::Input,
        pulls.clone(),
        about(bb2, util.vector().center_of(at(3, 1, 2))),
        50,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("The network behind is now pulling fluids...")
        .attach_key_frame()
        .place_near_target()
        .colored(Palette::Input)
        .point_at(util.vector().center_of(at(3, 1, 2)));
    scene.idle(60);
    scene.overlay().chase_bounding_box_outline(
        Palette::Output,
        out.clone(),
        about(
            bb1,
            util.vector().center_of(at(1, 1, 1)).add(0.0, 0.0, -0.5),
        ),
        3,
    );
    scene.idle(2);
    scene.overlay().chase_bounding_box_outline(
        Palette::Output,
        out.clone(),
        about(bb2, util.vector().center_of(at(1, 1, 2))),
        50,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("...while the network in front is transferring it outward")
        .place_near_target()
        .colored(Palette::Output)
        .point_at(util.vector().center_of(at(1, 1, 2)));
    scene.idle(70);
    scene
        .world()
        .toggle_redstone_power(util.select().from_to(at(4, 2, 0), at(4, 1, 0)));
    scene.effects().indicate_redstone(lever_pos);
    scene
        .world()
        .multiply_kinetic_speed(util.select().from_to(at(3, 1, 0), at(2, 1, 1)), -1.0);
    scene
        .effects()
        .rotation_direction_indicator(pump_pos.north());
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(15);
    scene
        .overlay()
        .show_text(60)
        .text("The pumps direction is unaffected by the input rotation")
        .colored(Palette::Red)
        .place_near_target()
        .attach_key_frame()
        .point_at(util.vector().top_of(pump_pos).add(-0.5, -0.125, 0.0));
    scene.idle(25);
    scene.overlay().chase_bounding_box_outline(
        Palette::Red,
        pulls.clone(),
        Aabb::of(lever_pos.below()),
        30,
    );
    scene.idle(45);
    scene
        .overlay()
        .show_controls(util.vector().top_of(pump_pos), Pointing::Down, 40)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "east"), true);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .point_at(util.vector().center_of(at(2, 1, 1)))
        .place_near_target()
        .text("Instead, a Wrench can be used to reverse the direction");
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(40);
    scene.overlay().chase_bounding_box_outline(
        Palette::Input,
        pulls.clone(),
        about(bb1, util.vector().center_of(at(3, 1, 3))),
        3,
    );
    scene.idle(2);
    scene.overlay().chase_bounding_box_outline(
        Palette::Input,
        pulls.clone(),
        about(bb2, util.vector().center_of(at(3, 1, 2))),
        30,
    );
    scene.idle(15);
    scene.overlay().chase_bounding_box_outline(
        Palette::Output,
        out.clone(),
        about(
            bb1,
            util.vector().center_of(at(1, 1, 1)).add(0.0, 0.0, -0.5),
        ),
        3,
    );
    scene.idle(2);
    scene.overlay().chase_bounding_box_outline(
        Palette::Output,
        out.clone(),
        about(bb2, util.vector().center_of(at(1, 1, 2))),
        30,
    );
    scene.idle(25);
}

pub fn pump_speed(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("mechanical_pump_speed", "Throughput of Mechanical Pumps");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let large_cog = util.select().position(at(5, 0, 3));
    let cogs = util
        .select()
        .from_to(at(5, 1, 4), at(2, 1, 4))
        .add(util.select().position(at(2, 1, 3)));
    let pump_pos = at(2, 1, 2);
    let pump = util.select().position(pump_pos);
    let tank1 = util.select().from_to(at(4, 1, 2), at(4, 2, 2));
    let tank2 = util.select().from_to(at(0, 1, 2), at(0, 2, 2));
    let megapipe1 = util.select().from_to(at(0, 3, 5), at(1, 4, 2));
    let megapipe2 = util.select().from_to(at(3, 3, 1), at(5, 6, 2));
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "west"), false);
    scene.world().drain_tank(at(0, 1, 2), 3000);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 0.125);
    let east = pump_pos.east();
    scene.world().set_block(east, State::air(), false);
    scene.world().set_block(
        east,
        State::of("create:glass_fluid_pipe").with("axis", "x"),
        false,
    );
    scene.world().set_block(
        pump_pos.south(),
        State::of("create:cogwheel").with("axis", "x"),
        false,
    );
    let south_pump = util.select().position(pump_pos.south());
    scene.world().set_kinetic_speed(south_pump.clone(), 4.0);
    scene.world().set_kinetic_speed(pump.clone(), 0.0);
    scene.world().show_section(pump.clone(), Face::Down);
    scene.idle(10);
    let mp1 = scene
        .world()
        .show_independent_section(megapipe1.clone(), Face::East);
    scene.world().move_section(mp1, v3(0.0, -3.0, 0.0), 0);
    scene.idle(5);
    let mp2 = scene
        .world()
        .show_independent_section(megapipe2.clone(), Face::West);
    scene.world().move_section(mp2, v3(0.0, -3.0, 0.0), 0);
    scene.idle(15);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .point_at(util.vector().top_of(pump_pos))
        .place_near_target()
        .text("Regardless of speed, Mechanical Pumps affect pipes connected up to 16 blocks away");
    scene.idle(75);
    scene.world().hide_independent_section(mp1, Face::West);
    scene.idle(5);
    scene.world().hide_independent_section(mp2, Face::East);
    scene.idle(15);
    scene.world().show_section(tank1.clone(), Face::Down);
    scene.idle(2);
    scene
        .world()
        .show_section(util.select().position(east), Face::Down);
    scene.idle(5);
    let west = pump_pos.west();
    scene
        .world()
        .show_section(util.select().position(west), Face::Down);
    scene.idle(2);
    scene.world().show_section(tank2.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.world().show_section(cogs.clone(), Face::South);
    scene.idle(10);
    scene
        .world()
        .set_kinetic_speed(util.select().position(pump_pos), -4.0);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(40);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 8.0);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(20);
    scene
        .overlay()
        .show_text(60)
        .attach_key_frame()
        .point_at(util.vector().top_of(pump_pos))
        .place_near_target()
        .text("Speeding up the input rotation changes the speed of flow propagation...");
    scene.idle(70);
    scene
        .overlay()
        .show_text(50)
        .point_at(util.vector().block_surface(at(0, 1, 2), Face::West))
        .place_near_target()
        .text("...and the speed at which fluids are transferred");
    scene.idle(60);
    let pipe_state = State::of("create:fluid_pipe")
        .with("down", "false")
        .with("up", "false");
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.idle(10);
    scene.world().set_block(east, pipe_state.clone(), true);
    scene.world().set_block(west, pipe_state.clone(), true);
    scene.world().set_block(
        east.north(),
        pipe_state
            .clone()
            .with("north", "false")
            .with("east", "false"),
        false,
    );
    scene.world().set_block(
        east.south(),
        pipe_state
            .clone()
            .with("south", "false")
            .with("east", "false"),
        false,
    );
    scene
        .world()
        .show_section(util.select().position(east.north()), Face::Down);
    scene
        .world()
        .show_section(util.select().position(east.south()), Face::Down);
    let north_pump = util.select().position(pump_pos.north());
    scene.world().set_block(
        west.north(),
        pipe_state
            .clone()
            .with("north", "false")
            .with("west", "false"),
        false,
    );
    scene.world().set_block(
        west.south(),
        pipe_state
            .clone()
            .with("south", "false")
            .with("west", "false"),
        false,
    );
    scene
        .world()
        .show_section(util.select().position(west.north()), Face::Down);
    scene
        .world()
        .show_section(util.select().position(west.south()), Face::Down);
    scene.world().restore_blocks(south_pump.clone());
    scene
        .world()
        .modify_block(pump_pos.south(), |s| s.with("facing", "west"), true);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), 0.0);
    scene.world().show_section(north_pump.clone(), Face::Down);
    scene
        .world()
        .modify_block(pump_pos.north(), |s| s.with("facing", "east"), false);
    scene.idle(4);
    scene
        .world()
        .set_kinetic_speed(util.select().everywhere(), -16.0);
    scene.world().set_kinetic_speed(north_pump.clone(), 16.0);
    scene.world().set_kinetic_speed(south_pump.clone(), 16.0);
    scene.world().set_kinetic_speed(large_cog.clone(), 8.0);
    scene.idle(20);
    scene
        .overlay()
        .show_outline_with_text(util.select().from_to(at(2, 1, 1), at(2, 1, 3)), 60)
        .attach_key_frame()
        .colored(Palette::Green)
        .point_at(util.vector().top_of(pump_pos))
        .place_near_target()
        .text("Pumps can combine their throughputs within shared pipe networks");
    scene.idle(70);
    scene.idle(30);
    scene
        .overlay()
        .show_controls(util.vector().top_of(pump_pos.north()), Pointing::Down, 30)
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .modify_block(pump_pos.north(), |s| s.with("facing", "west"), true);
    scene.idle(30);
    scene
        .overlay()
        .show_text(70)
        .attach_key_frame()
        .point_at(
            util.vector()
                .top_of(pump_pos.north())
                .add(-0.5, -0.125, 0.0),
        )
        .place_near_target()
        .text("Ensure that all of them are facing in the same direction");
    scene.idle(40);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), 4.0);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.effects().rotation_speed_indicator(pump_pos.north());
    scene.effects().rotation_speed_indicator(pump_pos.south());
    scene.world().propagate_pipe_change(pump_pos);
    scene.world().propagate_pipe_change(pump_pos.north());
    scene.world().propagate_pipe_change(pump_pos.south());
    scene.idle(100);
    scene
        .world()
        .multiply_kinetic_speed(util.select().everywhere(), -1.0);
    scene.effects().rotation_speed_indicator(pump_pos);
    scene.effects().rotation_speed_indicator(pump_pos.north());
    scene.effects().rotation_speed_indicator(pump_pos.south());
    scene.world().propagate_pipe_change(pump_pos);
    scene.world().propagate_pipe_change(pump_pos.north());
    scene.world().propagate_pipe_change(pump_pos.south());
}

pub fn tank_storage(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("fluid_tank_storage", "Storing Fluids in Fluid Tanks");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let tank_pos = at(3, 1, 2);
    let chocolate = util.select().from_to(at(1, 5, 0), at(0, 8, 1));
    let tank = util.select().from_to(at(3, 1, 2), at(3, 2, 2));
    let large_cog1 = util.select().position(at(3, 0, 5));
    let kinetics1 = util
        .select()
        .from_to(at(2, 1, 5), at(2, 1, 3))
        .add(util.select().position(at(2, 2, 4)));
    let large_cog2 = util.select().position(at(6, 0, 1));
    let comparator_stuff = util.select().from_to(at(2, 1, 1), at(2, 1, 0));
    let pump = util.select().position(at(1, 1, 3));
    let pump_pos = at(1, 1, 3);
    let spoutstuff = util
        .select()
        .from_to(at(3, 1, 0), at(5, 3, 2))
        .subtract(tank.clone());
    let pipe = util
        .select()
        .from_to(at(1, 1, 2), at(1, 1, 5))
        .add(util.select().position(at(1, 0, 5)))
        .add(util.select().position(at(2, 1, 2)));
    let tank_link = scene
        .world()
        .show_independent_section(tank.clone(), Face::North);
    scene.world().move_section(tank_link, v3(0.0, 0.0, -1.0), 0);
    scene.idle(5);
    let choc_link = scene
        .world()
        .show_independent_section(chocolate.clone(), Face::North);
    scene.world().move_section(choc_link, v3(2.0, -4.0, 3.0), 0);
    scene.idle(10);
    let slot = scene.slot();
    scene.overlay().show_outline(
        Palette::Green,
        slot,
        util.select().from_to(at(3, 1, 3), at(2, 4, 4)),
        40,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_line(Palette::Green, v3(3.0, 1.0, 2.0), v3(2.0, 1.0, 3.0), 30);
    scene
        .overlay()
        .show_line(Palette::Green, v3(3.0, 3.0, 2.0), v3(2.0, 5.0, 3.0), 30);
    scene
        .overlay()
        .show_line(Palette::Green, v3(4.0, 3.0, 2.0), v3(4.0, 5.0, 3.0), 30);
    let slot = scene.slot();
    scene.overlay().show_outline(
        Palette::Green,
        slot,
        util.select().from_to(at(3, 1, 1), at(3, 2, 1)),
        40,
    );
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .text("Fluid Tanks can be used to store large amounts of fluid")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(3, 2, 1), Face::West));
    scene.idle(50);
    scene
        .world()
        .hide_independent_section(choc_link, Face::Down);
    scene.idle(5);
    scene.world().fill_tank(tank_pos, Fluid::Chocolate, 16000);
    scene.idle(25);
    scene.world().move_section(tank_link, v3(0.0, 0.0, 1.0), 10);
    scene.idle(5);
    scene.world().set_kinetic_speed(pump.clone(), 0.0);
    scene.world().show_section(pipe.clone(), Face::East);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "south"), false);
    scene.idle(10);
    scene.world().show_section(large_cog1.clone(), Face::Up);
    scene.world().show_section(kinetics1.clone(), Face::West);
    scene.idle(10);
    scene
        .world()
        .set_block(at(1, -1, 5), State::of("create:fluid_tank"), false);
    scene.world().set_kinetic_speed(pump.clone(), -32.0);
    scene.idle(5);
    scene.world().propagate_pipe_change(pump_pos);
    scene
        .world()
        .fill_tank(at(2, 0, 5), Fluid::Chocolate, 16000);
    scene.idle(20);
    for _ in 0..4 {
        scene.world().drain_tank(tank_pos, 2000);
        scene.idle(5);
    }
    scene
        .overlay()
        .show_text(60)
        .text("Pipe networks can push and pull fluids from any side")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().center_of(at(1, 1, 2)));
    scene.idle(40);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "north"), true);
    scene.world().propagate_pipe_change(pump_pos);
    for _ in 0..4 {
        scene.world().fill_tank(tank_pos, Fluid::Chocolate, 2000);
        scene.idle(5);
    }
    scene.idle(40);
    scene.world().hide_section(large_cog1.clone(), Face::Down);
    scene.world().hide_section(kinetics1.clone(), Face::South);
    scene.world().hide_section(pipe.clone(), Face::West);
    scene.idle(10);
    scene
        .world()
        .show_section(comparator_stuff.clone(), Face::South);
    scene.idle(5);
    scene
        .world()
        .move_section(tank_link, v3(-1.0, 0.0, 0.0), 10);
    scene.idle(10);
    scene
        .world()
        .toggle_redstone_power(comparator_stuff.clone());
    scene
        .world()
        .modify_block_entity(util.select().position(at(2, 1, 0)), "nixie_tube", |e| {
            e.put_int("RedstoneStrength", 15)
        });
    scene
        .overlay()
        .show_text(50)
        .text("The contained fluid can be measured by a Comparator")
        .attach_key_frame()
        .place_near_target()
        .point_at(
            util.vector()
                .block_surface(at(2, 1, 1), Face::Down)
                .add(0.0, 1.0 / 8.0, 0.0),
        );
    scene.idle(50);
    scene
        .world()
        .hide_section(comparator_stuff.clone(), Face::East);
    scene.idle(20);
    let bucket = "minecraft:bucket";
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(at(2, 2, 2), Face::North),
            Pointing::Right,
            40,
        )
        .showing_close()
        .with_item(bucket);
    scene.idle(7);
    scene
        .overlay()
        .show_outline_with_text(util.select().from_to(at(2, 1, 2), at(2, 2, 2)), 70)
        .text("However, in Survival Mode Fluids cannot be added or taken manually")
        .attach_key_frame()
        .colored(Palette::Red)
        .place_near_target()
        .point_at(util.vector().block_surface(at(2, 2, 2), Face::West));
    scene.idle(80);
    scene
        .world()
        .fill_tank(at(4, 3, 0), Fluid::Chocolate, 16000);
    scene.world().move_section(tank_link, v3(0.0, 0.0, 1.0), 7);
    scene
        .world()
        .multiply_kinetic_speed(spoutstuff.clone(), -1.0);
    scene
        .world()
        .multiply_kinetic_speed(large_cog2.clone(), -1.0);
    scene.idle(7);
    let spout_link = scene
        .world()
        .show_independent_section(spoutstuff.clone(), Face::South);
    let large_cog_link = scene
        .world()
        .show_independent_section(large_cog2.clone(), Face::Up);
    scene
        .world()
        .move_section(spout_link, v3(-1.0, 0.0, 1.0), 0);
    scene
        .world()
        .move_section(large_cog_link, v3(-1.0, 0.0, 1.0), 0);
    scene.idle(20);
    let slot = scene.slot();
    scene.overlay().show_outline(
        Palette::Green,
        slot,
        util.select().position(at(2, 1, 1)),
        50,
    );
    scene.idle(5);
    let slot = scene.slot();
    scene.overlay().show_outline(
        Palette::Green,
        slot,
        util.select().position(at(3, 3, 1)),
        50,
    );
    scene.idle(5);
    scene
        .overlay()
        .show_text(80)
        .text("You can use Basins, Item Drains and Spouts to drain or fill fluid containing items")
        .attach_key_frame()
        .colored(Palette::Green)
        .place_near_target()
        .point_at(util.vector().top_of(at(2, 1, 1)));
    scene.idle(90);
    let bucket = "create:chocolate_bucket";
    scene
        .world()
        .create_item_on_belt_like(at(3, 1, 0), Face::West, bucket);
    scene.idle(40);
    scene.world().start_spout(at(4, 3, 0));
    scene.idle(20);
    scene.world().remove_items_from_belt(at(4, 1, 0));
    scene
        .world()
        .create_item_on_belt_like(at(4, 1, 0), Face::Up, bucket);
    for i in 0..10 {
        scene.effects().emit_particles(
            util.vector().top_of(at(3, 1, 1)).add(0.0, 1.0 / 16.0, 0.0),
            Emitter::Drops(Fluid::Chocolate, scatter(i)),
            1.0,
            1,
        );
    }
}

pub fn tank_sizes(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("fluid_tank_sizes", "Dimensions of a Fluid tank");
    scene.configure_base_plate(0, 0, 6);
    scene.scale_scene_view(0.9);
    scene.show_base_plate();
    scene.idle(5);
    let single = util.select().position(at(0, 3, 0));
    let single2 = util.select().from_to(at(1, 2, 1), at(0, 2, 0));
    let single3 = util.select().from_to(at(2, 1, 0), at(0, 1, 2));
    let mut s1 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s1, v3(2.0, -2.0, 2.0), 0);
    scene.idle(10);
    scene
        .overlay()
        .show_text(60)
        .text("Fluid Tanks can be combined to increase the total capacity")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(2, 1, 2)));
    scene.idle(40);
    let mut s2 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s2, v3(2.0, -2.0, 3.0), 0);
    scene.idle(5);
    let mut s3 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s3, v3(3.0, -2.0, 3.0), 0);
    scene.idle(5);
    let mut s4 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s4, v3(3.0, -2.0, 2.0), 0);
    scene.idle(10);
    scene.world().move_section(s1, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s2, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s3, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s4, v3(0.0, -100.0, 0.0), 0);
    let d = scene
        .world()
        .show_independent_section_immediately(single2.clone());
    scene.world().move_section(d, v3(2.0, -1.0, 2.0), 0);
    scene.effects().indicate_success(at(2, 1, 2));
    scene.effects().indicate_success(at(3, 1, 2));
    scene.effects().indicate_success(at(2, 1, 3));
    scene.effects().indicate_success(at(3, 1, 3));
    scene.world().hide_independent_section(s1, Face::Down);
    scene.world().hide_independent_section(s2, Face::Down);
    scene.world().hide_independent_section(s3, Face::Down);
    scene.world().hide_independent_section(s4, Face::Down);
    scene.idle(25);
    scene
        .overlay()
        .show_text(60)
        .text("Their base square can be up to 3 blocks wide...")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(2, 1, 2)));
    scene.idle(40);
    s1 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s1, v3(2.0, -2.0, 4.0), 0);
    scene.idle(3);
    s2 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s2, v3(3.0, -2.0, 4.0), 0);
    scene.idle(3);
    s3 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s3, v3(4.0, -2.0, 4.0), 0);
    scene.idle(3);
    s4 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s4, v3(4.0, -2.0, 3.0), 0);
    scene.idle(3);
    let s5 = scene
        .world()
        .show_independent_section(single.clone(), Face::Down);
    scene.world().move_section(s5, v3(4.0, -2.0, 2.0), 0);
    scene.idle(10);
    scene.world().move_section(d, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s1, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s2, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s3, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s4, v3(0.0, -100.0, 0.0), 0);
    scene.world().move_section(s5, v3(0.0, -100.0, 0.0), 0);
    let t = scene
        .world()
        .show_independent_section_immediately(single3.clone());
    scene.world().move_section(t, v3(2.0, 0.0, 2.0), 0);
    for i in 2..5 {
        for j in 2..5 {
            scene.effects().indicate_success(at(i, 1, j));
        }
    }
    scene.world().hide_independent_section(d, Face::Down);
    scene.world().hide_independent_section(s1, Face::Down);
    scene.world().hide_independent_section(s2, Face::Down);
    scene.world().hide_independent_section(s3, Face::Down);
    scene.world().hide_independent_section(s4, Face::Down);
    scene.world().hide_independent_section(s5, Face::Down);
    scene.idle(25);
    scene.world().hide_independent_section(t, Face::Down);
    scene.idle(10);
    let full1 = util.select().from_to(at(5, 1, 0), at(5, 6, 0));
    let full2 = util.select().from_to(at(4, 1, 1), at(3, 6, 2));
    let full3 = util.select().from_to(at(0, 6, 5), at(2, 1, 3));
    scene.world().show_section(full1.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(full2.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(full3.clone(), Face::Down);
    scene.idle(10);
    let block_surface = util.vector().block_surface(at(3, 3, 1), Face::West);
    scene
        .overlay()
        .show_text(60)
        .text("...and grow in height by more than 30 additional layers")
        .attach_key_frame()
        .place_near_target()
        .point_at(block_surface);
    scene.idle(70);
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(at(3, 3, 1), Face::North),
            Pointing::Right,
            60,
        )
        .right_click()
        .with_item("create:wrench");
    scene.idle(7);
    scene
        .world()
        .modify_blocks(full2.clone(), |s| s.with("shape", "plain"), false);
    scene.idle(30);
    scene
        .overlay()
        .show_text(60)
        .text("Using a Wrench, a tanks' window can be toggled")
        .attach_key_frame()
        .place_near_target()
        .point_at(block_surface);
    scene.idle(50);
}

pub fn creative_tank(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("creative_fluid_tank", "Creative Fluid Tanks");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let large_cog = util.select().position(at(5, 0, 2));
    let c_tank = util.select().from_to(at(3, 1, 1), at(3, 2, 1));
    let tank = util.select().from_to(at(1, 1, 3), at(1, 3, 3));
    let pipes = util.select().from_to(at(3, 1, 2), at(2, 1, 3));
    let cog = util.select().position(at(4, 1, 2));
    let c_tank_pos = at(3, 1, 1);
    let pump_pos = at(3, 1, 2);
    let c_tank_link = scene
        .world()
        .show_independent_section(c_tank.clone(), Face::Down);
    scene
        .world()
        .move_section(c_tank_link, v3(-1.0, 0.0, 1.0), 0);
    scene
        .overlay()
        .show_text(70)
        .text("Creative Fluid Tanks can be used to provide a bottomless supply of fluid")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(2, 2, 2), Face::West));
    scene.idle(80);
    let bucket = "minecraft:lava_bucket";
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(at(2, 2, 2), Face::North),
            Pointing::Right,
            40,
        )
        .right_click()
        .with_item(bucket);
    scene.idle(7);
    scene.world().set_creative_fluid(c_tank_pos, Fluid::Lava);
    scene.idle(5);
    scene
        .overlay()
        .show_text(50)
        .text("Right-Click with a fluid containing item to configure it")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(2, 2, 2), Face::West));
    scene.idle(60);
    scene
        .world()
        .move_section(c_tank_link, v3(1.0, 0.0, -1.0), 6);
    scene.idle(7);
    scene.world().show_section(tank.clone(), Face::Down);
    scene.idle(5);
    scene.rotate_camera_y(-30.0);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.world().show_section(cog.clone(), Face::North);
    scene.world().show_section(pipes.clone(), Face::North);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "south"), false);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(40);
    scene
        .overlay()
        .show_text(70)
        .text("Pipe Networks can now endlessly draw the assigned fluid from the tank")
        .attach_key_frame()
        .point_at(util.vector().block_surface(at(3, 1, 2), Face::West));
    scene.idle(120);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "north"), true);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(40);
    scene
        .overlay()
        .show_text(70)
        .text("Any Fluids pushed back into a Creative Fluid Tank will be voided")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(3, 1, 2), Face::West));
    scene.idle(40);
}

pub fn hose_intro(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "hose_pulley",
        "Source Filling and Draining using Hose Pulleys",
    );
    scene.configure_base_plate(0, 0, 3);
    scene.set_scene_offset_y(-1.0);
    scene.scale_scene_view(0.9);
    scene.show_base_plate();
    scene.idle(5);
    let cogs = util.select().from_to(at(3, 1, 2), at(3, 2, 2));
    let pipes = util
        .select()
        .from_to(at(3, 1, 1), at(3, 5, 1))
        .add(util.select().position(at(2, 5, 1)));
    let hose_pos = at(1, 5, 1);
    let hose = util.select().position(at(1, 5, 1));
    let crank = util.select().position(at(0, 5, 1));
    let hoselink = scene
        .world()
        .show_independent_section(hose.clone(), Face::Up);
    scene.world().move_section(hoselink, v3(0.0, -1.0, 0.0), 0);
    scene.idle(10);
    let shaft_input = util.vector().block_surface(hose_pos.below(), Face::West);
    scene
        .overlay()
        .show_text(70)
        .text("Hose Pulleys can be used to fill or drain large bodies of Fluid")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(hose_pos.below()));
    scene.idle(80);
    scene
        .overlay()
        .show_text(80)
        .text("With the Kinetic Input, the height of the pulleys' hose can be controlled")
        .attach_key_frame()
        .place_near_target()
        .point_at(shaft_input);
    scene.idle(40);
    scene
        .world()
        .show_section_and_merge(crank.clone(), Face::East, hoselink);
    scene.idle(20);
    let kinetics = util.select().from_to(at(1, 5, 1), at(0, 5, 1));
    scene.world().set_kinetic_speed(kinetics.clone(), 32.0);
    scene.idle(50);
    scene.world().set_kinetic_speed(kinetics.clone(), 0.0);
    scene
        .overlay()
        .show_text(80)
        .text("The Pulley retracts while the input rotation is inverted")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().center_of(hose_pos.below_by(3)));
    scene.idle(30);
    scene.world().set_kinetic_speed(kinetics.clone(), -32.0);
    scene.idle(16);
    scene.world().set_kinetic_speed(kinetics.clone(), 0.0);
    scene.idle(10);
    scene.rotate_camera_y(70.0);
    scene.idle(40);
    scene
        .overlay()
        .show_text(60)
        .text("On the opposite side, pipes can be connected")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(hose_pos.below(), Face::East));
    scene.idle(70);
    scene.rotate_camera_y(-70.0);
    scene.idle(10);
    scene
        .world()
        .show_section_and_merge(cogs.clone(), Face::North, hoselink);
    scene
        .world()
        .show_section_and_merge(pipes.clone(), Face::West, hoselink);
    scene
        .world()
        .show_section(util.select().from_to(at(0, 1, 0), at(2, 2, 2)), Face::Up);
    scene.idle(10);
    scene
        .overlay()
        .show_text(70)
        .text("Attached pipe networks can either provide fluid to the hose...")
        .attach_key_frame()
        .point_at(util.vector().center_of(at(3, 1, 1)));
    scene.idle(40);
    let mut blocks = Vec::new();
    for y in 1..3 {
        blocks.push(at(1, y, 1));
        blocks.push(at(0, y, 1));
        blocks.push(at(1, y, 0));
        blocks.push(at(2, y, 1));
        blocks.push(at(1, y, 2));
        blocks.push(at(0, y, 0));
        blocks.push(at(2, y, 0));
        blocks.push(at(2, y, 2));
        blocks.push(at(0, y, 2));
    }
    for &block_pos in &blocks {
        scene
            .world()
            .set_block(block_pos, State::of("minecraft:water"), false);
        scene.idle(3);
    }
    scene.world().fill_tank(at(1, 5, 1), Fluid::Water, 100);
    scene.idle(20);
    scene
        .world()
        .modify_block(at(3, 2, 1), |s| s.with("facing", "down"), true);
    scene.world().propagate_pipe_change(at(3, 2, 1));
    scene.idle(20);
    scene.world().set_kinetic_speed(kinetics.clone(), 32.0);
    scene.idle(16);
    scene.world().set_kinetic_speed(kinetics.clone(), 0.0);
    scene.idle(5);
    scene
        .overlay()
        .show_text(70)
        .text("...or pull from it, draining the pool instead")
        .attach_key_frame()
        .point_at(util.vector().center_of(at(3, 1, 1)));
    scene.idle(40);
    blocks.reverse();
    for &block_pos in &blocks {
        scene.world().destroy_block(block_pos);
        scene.idle(3);
    }
    scene.idle(20);
    scene
        .overlay()
        .show_text(120)
        .text(
            "Fill and Drain speed of the pulley depends entirely on the fluid networks' throughput",
        )
        .place_near_target()
        .colored(Palette::Medium)
        .attach_key_frame()
        .point_at(util.vector().center_of(at(3, 1, 1)));
    scene.idle(40);
    scene.mark_as_finished();
}

pub fn hose_level(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("hose_pulley_level", "Fill and Drain level of Hose Pulleys");
    scene.configure_base_plate(0, 0, 3);
    scene.set_scene_offset_y(-1.5);
    scene.scale_scene_view(0.9);
    scene.show_base_plate();
    let mut blocks = Vec::new();
    for y in 1..4 {
        blocks.push(at(1, y, 1));
        blocks.push(at(0, y, 1));
        blocks.push(at(1, y, 0));
        blocks.push(at(2, y, 1));
        blocks.push(at(1, y, 2));
        blocks.push(at(0, y, 0));
        blocks.push(at(2, y, 0));
        blocks.push(at(2, y, 2));
        blocks.push(at(0, y, 2));
    }
    for &block_pos in &blocks {
        scene
            .world()
            .set_block(block_pos, State::of("minecraft:water"), false);
    }
    scene.idle(5);
    let water = util.select().from_to(at(2, 1, 0), at(0, 4, 2));
    scene.world().show_section(water.clone(), Face::Up);
    scene.idle(10);
    let cogs = util.select().from_to(at(3, 1, 2), at(3, 2, 2));
    let pipes = util
        .select()
        .from_to(at(3, 1, 1), at(3, 6, 1))
        .add(util.select().position(at(2, 6, 1)));
    let hose_pos = at(1, 6, 1);
    let hose = util.select().position(at(1, 6, 1));
    let crank = util.select().position(at(0, 6, 1));
    let hoselink = scene
        .world()
        .show_independent_section(hose.clone(), Face::Down);
    scene.world().move_section(hoselink, v3(0.0, -1.0, 0.0), 0);
    scene.idle(10);
    scene
        .world()
        .show_section_and_merge(crank.clone(), Face::East, hoselink);
    scene.idle(20);
    scene
        .overlay()
        .show_outline_with_text(util.select().position(hose_pos.below()), 50)
        .text("While fully retracted, the Hose Pulley cannot operate")
        .place_near_target()
        .colored(Palette::Red)
        .attach_key_frame()
        .point_at(util.vector().block_surface(hose_pos.below(), Face::Up));
    scene.idle(55);
    scene
        .world()
        .modify_block(at(3, 2, 1), |s| s.with("facing", "down"), false);
    let kinetics = util.select().from_to(at(1, 6, 1), at(0, 6, 1));
    scene.world().set_kinetic_speed(kinetics.clone(), 32.0);
    scene.idle(50);
    scene.world().set_kinetic_speed(kinetics.clone(), 0.0);
    scene
        .overlay()
        .show_text(40)
        .text("Draining runs from top to bottom")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().center_of(hose_pos.below_by(3)));
    scene.idle(10);
    scene
        .world()
        .show_section_and_merge(cogs.clone(), Face::North, hoselink);
    scene
        .world()
        .show_section_and_merge(pipes.clone(), Face::West, hoselink);
    scene.world().fill_tank(at(1, 6, 1), Fluid::Water, 100);
    scene.world().propagate_pipe_change(at(3, 2, 1));
    let surface = util
        .vector()
        .top_of(at(1, 3, 1))
        .add(0.0, -(2.0 / 8.0), 0.0);
    let bb = Aabb::new(surface, surface).inflate(1.5, 0.0, 1.5);
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::Medium, bb, bb, 3);
    scene.idle(3);
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        bb,
        bb.expand_towards(0.0, -2.0, 0.0),
        70,
    );
    scene.idle(20);
    blocks.reverse();
    for &block_pos in blocks.iter().take(18) {
        scene.world().destroy_block(block_pos);
        scene.idle(3);
    }
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, bb, bb.moved(0.0, -2.0, 0.0), 60);
    scene
        .overlay()
        .show_text(60)
        .text("The surface level will end up just below where the hose ends")
        .attach_key_frame()
        .place_near_target()
        .point_at(v3(0.0, 2.0 - 1.0 / 8.0, 1.5));
    scene.idle(30);
    scene.idle(30);
    scene.world().hide_section(water.clone(), Face::South);
    scene.idle(15);
    for &block_pos in &blocks {
        scene.world().destroy_block(block_pos);
    }
    scene.world().show_section(water.clone(), Face::Up);
    scene.idle(15);
    scene.world().set_kinetic_speed(kinetics.clone(), -32.0);
    scene
        .world()
        .modify_block(at(3, 2, 1), |s| s.with("facing", "up"), true);
    scene.world().propagate_pipe_change(at(3, 2, 1));
    scene.idle(16);
    scene.world().set_kinetic_speed(kinetics.clone(), 0.0);
    scene
        .overlay()
        .show_text(40)
        .text("Filling runs from bottom to top")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().center_of(hose_pos.below_by(3)));
    scene.idle(10);
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        bb,
        bb.moved(0.0, -3.0 + 2.0 / 8.0, 0.0),
        3,
    );
    scene.idle(3);
    scene.overlay().chase_bounding_box_outline(
        Palette::Medium,
        bb,
        bb.expand_towards(0.0, -3.0 + 2.0 / 8.0, 0.0),
        120,
    );
    scene.idle(20);
    scene
        .world()
        .set_block(at(1, 3, 1), State::of("minecraft:water"), false);
    scene.idle(3);
    scene
        .world()
        .set_block(at(1, 2, 1), State::of("minecraft:water"), false);
    scene.idle(3);
    blocks.reverse();
    for &block_pos in &blocks {
        scene
            .world()
            .set_block(block_pos, State::of("minecraft:water"), false);
        scene.idle(3);
    }
    scene
        .overlay()
        .chase_bounding_box_outline(Palette::White, bb, bb, 100);
    scene
        .overlay()
        .show_text(100)
        .text("The filled pool will not grow beyond the layer above the hose end")
        .attach_key_frame()
        .place_near_target()
        .point_at(v3(0.0, 4.0 - 1.0 / 8.0, 1.5));
    scene.idle(80);
}

pub fn hose_infinite(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title(
        "hose_pulley_infinite",
        "Passively Filling and Draining large bodies of Fluid",
    );
    scene.configure_base_plate(0, 0, 5);
    scene.set_scene_offset_y(-0.5);
    scene.scale_scene_view(0.9);
    scene.show_base_plate();
    scene.idle(5);
    let tank = util.select().from_to(at(4, 1, 1), at(4, 3, 1));
    let pipes = util.select().from_to(at(3, 1, 1), at(2, 3, 2));
    let kinetics = util
        .select()
        .from_to(at(5, 1, 2), at(4, 2, 2))
        .add(util.select().position(at(5, 0, 2)));
    let hose = util.select().from_to(at(1, 3, 2), at(0, 3, 2));
    let pump_pos = at(3, 2, 2);
    scene.world().multiply_kinetic_speed(kinetics.clone(), 0.25);
    scene
        .world()
        .multiply_kinetic_speed(util.select().position(pump_pos), 0.25);
    scene.world().show_section(hose.clone(), Face::Up);
    scene.idle(5);
    scene.world().show_section(tank.clone(), Face::Down);
    scene.idle(10);
    scene.world().show_section(pipes.clone(), Face::North);
    scene.idle(5);
    scene.world().show_section(kinetics.clone(), Face::Down);
    scene.idle(10);
    scene.world().set_kinetic_speed(hose.clone(), 32.0);
    scene.idle(10);
    let entry_point = util.vector().top_of(at(1, 0, 2));
    scene
        .overlay()
        .show_text(60)
        .text("When deploying the Hose Pulley into a large enough ocean...")
        .attach_key_frame()
        .place_near_target()
        .point_at(entry_point);
    scene.idle(40);
    scene.world().fill_tank(at(1, 3, 2), Fluid::Water, 1000);
    scene.world().set_kinetic_speed(hose.clone(), 0.0);
    scene
        .world()
        .modify_block(pump_pos, |s| s.with("facing", "down"), true);
    scene.world().propagate_pipe_change(pump_pos);
    scene.idle(30);
    let pulley_pos = util.select().position(at(1, 3, 2));
    scene
        .overlay()
        .show_outline_with_text(pulley_pos.clone(), 60)
        .text("It will provide/dispose fluids without affecting the source")
        .attach_key_frame()
        .colored(Palette::Blue)
        .place_near_target()
        .point_at(util.vector().top_of(at(1, 3, 2)));
    scene.idle(60);
    scene.world().fill_tank(at(4, 1, 1), Fluid::Water, 24000);
    scene.idle(20);
    scene
        .overlay()
        .show_text(60)
        .text("Pipe networks can limitlessly take fluids from/to such pulleys")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(at(3, 2, 2), Face::West));
    scene.idle(40);
}

pub fn spout(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("spout_filling", "Filling Items using a Spout");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let depot = scene
        .world()
        .show_independent_section(util.select().position(at(2, 1, 1)), Face::Down);
    scene.world().move_section(depot, v3(0.0, 0.0, 1.0), 0);
    scene.idle(10);
    scene
        .world()
        .modify_block(at(2, 3, 3), |s| s.with("facing", "north"), false);
    let large_cog = util.select().position(at(3, 0, 5));
    let kinetics = util.select().from_to(at(2, 1, 5), at(2, 2, 3));
    let tank = util.select().from_to(at(1, 1, 4), at(1, 2, 4));
    let pipes = util.select().from_to(at(1, 3, 4), at(2, 3, 3));
    let spout_s = util.select().position(at(2, 3, 2));
    let spout_pos = at(2, 3, 2);
    let depot_pos = at(2, 1, 1);
    scene.world().show_section(spout_s.clone(), Face::Down);
    scene.idle(10);
    let spout_side = util.vector().block_surface(spout_pos, Face::West);
    scene
        .overlay()
        .show_text(60)
        .point_at(spout_side)
        .place_near_target()
        .attach_key_frame()
        .text("The Spout can fill fluid holding items provided beneath it");
    scene.idle(50);
    scene.world().show_section(tank.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.world().show_section(kinetics.clone(), Face::North);
    scene.world().show_section(pipes.clone(), Face::North);
    scene.idle(20);
    let bucket = "create:honey_bucket";
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(at(2, 3, 2), Face::North),
            Pointing::Right,
            40,
        )
        .showing_close()
        .with_item(bucket);
    scene.idle(7);
    scene
        .overlay()
        .show_outline_with_text(util.select().position(at(2, 3, 2)), 50)
        .point_at(util.vector().block_surface(at(2, 3, 2), Face::West))
        .attach_key_frame()
        .colored(Palette::Red)
        .place_near_target()
        .text("The content of a Spout cannot be accessed manually");
    scene.idle(60);
    scene
        .overlay()
        .show_text(70)
        .point_at(util.vector().block_surface(at(2, 3, 3), Face::West))
        .colored(Palette::Green)
        .place_near_target()
        .text("Instead, Pipes can be used to supply it with fluids");
    scene.idle(90);
    scene
        .overlay()
        .show_text(60)
        .point_at(spout_side.add(0.0, -2.0, 0.0))
        .attach_key_frame()
        .place_near_target()
        .text("The Input items can be placed on a Depot under the Spout");
    scene.idle(50);
    let bottle = "minecraft:glass_bottle";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::North, bottle);
    let depot_center = util.vector().center_of(depot_pos.south());
    scene
        .overlay()
        .show_controls(depot_center, Pointing::Up, 30)
        .with_item(bottle);
    scene.idle(10);
    scene.idle(20);
    scene.world().start_spout(spout_pos);
    scene.idle(20);
    scene.world().remove_items_from_belt(depot_pos);
    let potion = "minecraft:honey_bottle";
    scene
        .world()
        .create_item_on_belt_like(depot_pos, Face::Up, potion);
    for i in 0..10 {
        scene.effects().emit_particles(
            util.vector()
                .top_of(depot_pos.south())
                .add(0.0, 1.0 / 16.0, 0.0),
            Emitter::Drops(Fluid::Honey, scatter(i)),
            1.0,
            1,
        );
    }
    scene.idle(10);
    scene
        .overlay()
        .show_controls(depot_center, Pointing::Up, 50)
        .with_item(potion);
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
        .create_item_on_belt(belt_pos, Face::South, bottle);
    scene.idle(15);
    let mut ingot2 = scene
        .world()
        .create_item_on_belt(belt_pos, Face::South, bottle);
    scene.idle(15);
    scene.world().stall_belt_item(ingot, true);
    scene.world().start_spout(spout_pos);
    scene
        .overlay()
        .show_text(50)
        .point_at(spout_side)
        .place_near_target()
        .attach_key_frame()
        .text("The Spout will hold and process them automatically");
    scene.idle(20);
    for i in 0..10 {
        scene.effects().emit_particles(
            util.vector()
                .top_of(depot_pos.south())
                .add(0.0, 1.0 / 16.0, 0.0),
            Emitter::Drops(Fluid::Honey, scatter(i)),
            1.0,
            1,
        );
    }
    scene.world().remove_items_from_belt(spout_pos.below_by(2));
    ingot = scene
        .world()
        .create_item_on_belt(spout_pos.below_by(2), Face::Up, potion);
    scene.world().stall_belt_item(ingot, true);
    scene.idle(5);
    scene.world().stall_belt_item(ingot, false);
    scene.idle(15);
    scene.world().stall_belt_item(ingot2, true);
    scene.world().start_spout(spout_pos);
    scene.idle(20);
    for i in 0..10 {
        scene.effects().emit_particles(
            util.vector()
                .top_of(depot_pos.south())
                .add(0.0, 1.0 / 16.0, 0.0),
            Emitter::Drops(Fluid::Honey, scatter(i)),
            1.0,
            1,
        );
    }
    scene.world().remove_items_from_belt(spout_pos.below_by(2));
    ingot2 = scene
        .world()
        .create_item_on_belt(spout_pos.below_by(2), Face::Up, potion);
    scene.world().stall_belt_item(ingot2, true);
    scene.idle(5);
    scene.world().stall_belt_item(ingot2, false);
}

pub fn item_drain(scene: &mut SceneBuilder<'_>, util: Util) {
    scene.title("item_drain", "Emptying Fluid Containers using Item Drains");
    scene.configure_base_plate(0, 0, 5);
    scene.show_base_plate();
    scene.idle(5);
    let drain = util.select().position(at(3, 1, 2));
    let drain_pos = at(3, 1, 2);
    let pipes = util
        .select()
        .from_to(at(3, 1, 3), at(3, 1, 4))
        .add(util.select().from_to(at(3, 2, 4), at(2, 2, 4)));
    let tank = util.select().from_to(at(1, 1, 4), at(1, 3, 4));
    let large_cog = util.select().position(at(1, 0, 5));
    let kinetics = util.select().from_to(at(2, 1, 3), at(2, 1, 5));
    let belt = util.select().from_to(at(2, 1, 2), at(1, 1, 2));
    let belt_pos = at(1, 1, 2);
    let drain_link = scene
        .world()
        .show_independent_section(drain.clone(), Face::Down);
    scene
        .world()
        .move_section(drain_link, v3(-1.0, 0.0, 0.0), 0);
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .text("Item Drains can extract fluids from items")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(drain_pos.west(), Face::Up));
    scene.idle(50);
    let lava_bucket = "minecraft:lava_bucket";
    scene
        .overlay()
        .show_controls(
            util.vector().block_surface(drain_pos.west(), Face::Up),
            Pointing::Down,
            40,
        )
        .right_click()
        .with_item(lava_bucket);
    scene.idle(7);
    scene.world().fill_tank(drain_pos, Fluid::Lava, 1000);
    scene.idle(10);
    scene
        .overlay()
        .show_text(50)
        .text("Right-click it to pour fluids from your held item into it")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().block_surface(drain_pos.west(), Face::West));
    scene.idle(60);
    scene.world().drain_tank(drain_pos, 500);
    scene.world().move_section(drain_link, v3(1.0, 0.0, 0.0), 7);
    scene.world().show_section(large_cog.clone(), Face::Up);
    scene.idle(3);
    scene.world().show_section(kinetics.clone(), Face::North);
    scene.idle(4);
    scene.world().show_section(belt.clone(), Face::South);
    scene.idle(10);
    scene
        .overlay()
        .show_text(40)
        .text("When items are inserted from the side...")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(2, 1, 2)));
    scene.idle(40);
    scene
        .overlay()
        .show_controls(util.vector().top_of(belt_pos), Pointing::Down, 20)
        .with_item(lava_bucket);
    scene.idle(7);
    scene
        .world()
        .create_item_on_belt(belt_pos, Face::North, lava_bucket);
    scene.idle(30);
    scene
        .overlay()
        .show_text(60)
        .text("...they roll across, emptying out their contained fluid")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(drain_pos));
    scene.idle(40);
    scene.world().show_section(tank.clone(), Face::Down);
    scene.idle(5);
    scene.world().show_section(pipes.clone(), Face::North);
    scene.idle(20);
    scene
        .overlay()
        .show_text(90)
        .text("Pipe Networks can now pull the fluid from the drains' internal buffer")
        .attach_key_frame()
        .place_near_target()
        .point_at(util.vector().top_of(at(3, 1, 3)));
    scene.idle(50);
    scene.mark_as_finished();
    scene.idle(50);
    for _ in 0..5 {
        scene
            .world()
            .create_item_on_belt(belt_pos, Face::North, lava_bucket);
        scene.idle(30);
    }
}
