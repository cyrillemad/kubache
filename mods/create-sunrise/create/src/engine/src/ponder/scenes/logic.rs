//! Lessons for Create's information and redstone components. The stock structures and
//! caption order follow DisplayScenes, DetectorScenes and RedstoneScenes (Create 6, MIT).
//! The clipboard has its own lesson on the same display workbench.
use super::super::builder::{SceneBuilder, Util};
use super::super::geom::{Face, Pos, at, v3};
use super::super::scene::{Palette, Pointing};
use super::super::world::State;

fn start(s: &mut SceneBuilder<'_>, id: &str, title: &str) {
    s.title(id, title);
    s.configure_base_plate(0, 0, 5);
    s.show_base_plate();
    s.idle(8);
}

fn note(s: &mut SceneBuilder<'_>, p: Pos, text: &str) {
    s.overlay()
        .show_text(68)
        .text(text)
        .point_at(p.center())
        .place_near_target()
        .attach_key_frame();
}

fn click(s: &mut SceneBuilder<'_>, p: Pos, item: &str) {
    s.overlay()
        .show_controls(p.center().add(0., 0.55, 0.), Pointing::Down, 36)
        .right_click()
        .with_item(item);
    s.idle(40);
}

fn show(s: &mut SceneBuilder<'_>, u: Util, p: Pos) {
    s.world().show_section(u.select().position(p), Face::Down);
    s.idle(12);
}

fn power(s: &mut SceneBuilder<'_>, u: Util, p: Pos) {
    s.world().toggle_redstone_power(u.select().position(p));
    s.effects().indicate_redstone(p);
}

fn drive(s: &mut SceneBuilder<'_>, u: Util) {
    let board = u.select().from_to(at(1, 1, 3), at(3, 2, 3));
    s.world().show_section(board.clone(), Face::Down);
    s.world().set_kinetic_speed(board, 32.);
    s.world()
        .show_section(u.select().from_to(at(4, 1, 3), at(4, 1, 5)), Face::West);
    s.world()
        .show_section(u.select().position(at(3, 0, 5)), Face::Up);
    s.idle(20);
}

// The three-wide board faces north. Its top right block owns all four lines.
fn write(s: &mut SceneBuilder<'_>, u: Util, line: usize, text: &'static str, dye: i32) {
    s.world()
        .modify_block_entity(u.select().position(at(3, 2, 3)), "flap_display", move |e| {
            e.put_string(&format!("PonderLine{line}"), text);
            e.put_int(&format!("PonderDye{line}"), dye);
        });
}

fn send(s: &mut SceneBuilder<'_>) {
    s.overlay()
        .show_line(Palette::Green, at(2, 1, 1).center(), v3(2.5, 2.7, 3.15), 25);
    s.effects().indicate_success(at(2, 1, 1));
}

fn item(s: &mut SceneBuilder<'_>, id: &'static str) {
    let depot = at(3, 1, 1);
    s.world().remove_items_from_belt(depot);
    s.world().create_item_on_belt_like(depot, Face::Down, id);
}

pub fn link(s: &mut SceneBuilder<'_>, u: Util) {
    start(s, "display_link", "Setting up Display Links");
    let link = at(2, 1, 1);
    let source = at(3, 1, 1);
    let target = at(3, 2, 3);
    show(s, u, at(2, 1, 2));
    note(
        s,
        at(2, 1, 2),
        "Display Links can be used to visualise dynamic information",
    );
    s.idle(74);
    s.world()
        .hide_section(u.select().position(at(2, 1, 2)), Face::Up);
    drive(s, u);
    click(s, target, "create:display_link");
    note(s, target, "First, right-click the target display...");
    s.idle(74);
    show(s, u, source);
    click(s, source, "create:display_link");
    show(s, u, link);
    note(s, link, "...then attach it to the block to read from");
    s.idle(74);
    s.overlay()
        .show_controls(u.vector().top_of(link), Pointing::Down, 40)
        .right_click();
    s.idle(44);
    note(
        s,
        link,
        "Open the Interface to select and configure what is sent",
    );
    s.idle(74);
    item(s, "minecraft:apple");
    send(s);
    write(s, u, 0, "APPLE", -1);
    note(
        s,
        target,
        "The display will now receive information from the link",
    );
    s.idle(34);
    item(s, "minecraft:carrot");
    send(s);
    write(s, u, 0, "CARROT", -1);
    s.idle(42);
    s.world().remove_items_from_belt(source);
    s.world()
        .set_block(source, State::of("minecraft:dirt"), true);
    s.overlay()
        .show_outline_with_text(u.select().position(source), 68)
        .text("Not every block can act as a source")
        .colored(Palette::Red)
        .attach_key_frame();
    s.idle(75);
    s.world().set_block(
        source,
        State::of("create:cuckoo_clock").with("facing", "north"),
        true,
    );
    send(s);
    write(s, u, 0, "12:00", -1);
    note(
        s,
        source,
        "Each compatible block provides unique information",
    );
    s.idle(74);
    s.world()
        .hide_section(u.select().from_to(at(1, 1, 3), at(4, 2, 5)), Face::Up);
    s.idle(17);
    for x in 1..=3 {
        s.world()
            .set_block(at(x, 1, 3), tube("create:nixie_tube"), false);
    }
    s.world()
        .show_section(u.select().from_to(at(1, 1, 3), at(3, 1, 3)), Face::Down);
    tubes(s, u, "12:00");
    s.idle(18);
    note(
        s,
        at(2, 1, 3),
        "The Display Link can work with several different displays",
    );
    s.idle(75);
    s.mark_as_finished();
}

pub fn control(s: &mut SceneBuilder<'_>, u: Util) {
    start(s, "display_link_redstone", "Redstone Control");
    drive(s, u);
    s.world()
        .show_section(u.select().from_to(at(0, 1, 1), at(3, 1, 1)), Face::Down);
    let link = at(2, 1, 1);
    item(s, "minecraft:apple");
    send(s);
    write(s, u, 0, "APPLE", -1);
    s.idle(40);
    for on in [true, false] {
        s.overlay()
            .show_controls(v3(0.5, 1.5, 1.5), Pointing::Down, 20)
            .right_click();
        s.idle(22);
        for x in 0..=2 {
            power(s, u, at(x, 1, 1));
        }
        if on {
            item(s, "minecraft:carrot");
            note(
                s,
                link,
                "When powered by Redstone, Display Links stop sending updates",
            );
        } else {
            send(s);
            write(s, u, 0, "CARROT", -1);
            note(
                s,
                link,
                "Once unpowered, the Timer is reset and new info is sent immediately",
            );
        }
        s.idle(76);
    }
    s.world().remove_items_from_belt(at(3, 1, 1));
    s.world().set_block(
        at(3, 1, 1),
        State::of("minecraft:target").with("power", 15),
        true,
    );
    s.effects().indicate_redstone(at(3, 1, 1));
    send(s);
    write(s, u, 0, "15", -1);
    note(
        s,
        at(3, 1, 1),
        "Signals emitted from the source do not affect the Link",
    );
    s.idle(78);
    s.mark_as_finished();
}

fn assemble(s: &mut SceneBuilder<'_>, u: Util) {
    s.world()
        .set_kinetic_speed(u.select().from_to(at(1, 1, 3), at(3, 2, 3)), 0.);
    for y in 1..=2 {
        for x in 1..=3 {
            s.world()
                .show_section(u.select().position(at(x, y, 3)), Face::Down);
            s.idle(5);
        }
    }
    s.idle(15);
}

fn motor(s: &mut SceneBuilder<'_>, u: Util) {
    s.world()
        .show_section(u.select().from_to(at(4, 1, 1), at(4, 1, 3)), Face::West);
    s.world()
        .show_section(u.select().from_to(at(5, 0, 1), at(5, 0, 2)), Face::Up);
    s.world()
        .set_kinetic_speed(u.select().from_to(at(1, 1, 3), at(3, 2, 3)), 32.);
    s.idle(18);
}

pub fn board(s: &mut SceneBuilder<'_>, u: Util) {
    start(s, "display_board", "Using Display Boards");
    let target = at(3, 2, 3);
    assemble(s, u);
    note(
        s,
        target,
        "Display Boards are a scalable alternative to the sign",
    );
    s.idle(75);
    motor(s, u);
    note(s, at(4, 1, 3), "They require Rotational Force to operate");
    s.idle(75);
    click(s, target, "create:clipboard");
    write(s, u, 0, "DEPOT", -1);
    note(
        s,
        target,
        "Static text can be applied using written Clipboards",
    );
    s.idle(75);
    show(s, u, at(3, 1, 1));
    show(s, u, at(2, 1, 1));
    item(s, "minecraft:apple");
    send(s);
    write(s, u, 1, "APPLE", -1);
    note(
        s,
        at(2, 1, 1),
        "And dynamic text through the use of Display Links",
    );
    s.idle(36);
    item(s, "minecraft:carrot");
    write(s, u, 1, "CARROT", -1);
    send(s);
    s.idle(40);
    click(s, target, "minecraft:pink_dye");
    write(s, u, 0, "DEPOT", 6);
    note(
        s,
        target,
        "Dyes can be applied to individual lines of the board",
    );
    s.idle(74);
    s.overlay()
        .show_controls(v3(3.5, 2.75, 3.2), Pointing::Right, 32)
        .right_click();
    s.idle(36);
    write(s, u, 0, "", -1);
    note(
        s,
        target,
        "Lines can be reset by clicking them with an empty hand",
    );
    s.idle(76);
    s.mark_as_finished();
}

pub fn clipboard(s: &mut SceneBuilder<'_>, u: Util) {
    start(
        s,
        "kubache_clipboard",
        "Writing and displaying clipboard notes",
    );
    let p = at(2, 1, 1);
    let target = at(3, 2, 3);
    s.world().set_block(
        p,
        State::of("create:clipboard")
            .with("face", "floor")
            .with("written", false),
        false,
    );
    show(s, u, p);
    click(s, p, "create:clipboard");
    note(
        s,
        p,
        "Right-click with a clipboard to edit your notes. Enter adds another entry.",
    );
    s.idle(72);
    s.world()
        .modify_block(p, |b| b.with("written", true), false);
    s.effects().indicate_success(p);
    note(
        s,
        p,
        "Close the editor to save the page. A check mark tracks a finished task.",
    );
    s.idle(76);
    assemble(s, u);
    motor(s, u);
    click(s, target, "create:clipboard");
    write(s, u, 0, "DEPOT", -1);
    write(s, u, 1, "16 IRON", -1);
    note(
        s,
        target,
        "Right-click a powered board with the clipboard to copy the open page from that line.",
    );
    s.idle(78);
    s.world().hide_section(u.select().position(p), Face::Up);
    s.idle(18);
    s.overlay()
        .show_controls(p.center(), Pointing::Down, 40)
        .right_click()
        .while_sneaking()
        .with_item("create:clipboard");
    s.idle(43);
    show(s, u, p);
    note(
        s,
        p,
        "Sneak and right-click a surface to place the clipboard for others to read.",
    );
    s.idle(78);
    s.mark_as_finished();
}
fn tube(id: &str) -> State {
    State::of(id)
        .with("facing", "west")
        .with("double_face", "floor")
}

fn tubes(s: &mut SceneBuilder<'_>, u: Util, text: &'static str) {
    for x in 1..=3 {
        s.world()
            .modify_block_entity(u.select().position(at(x, 1, 3)), "nixie_tube", move |e| {
                e.put_string("PonderText", text);
                e.put_int("PonderIndex", 3 - x);
            });
    }
}

pub fn nixie(s: &mut SceneBuilder<'_>, u: Util) {
    start(s, "nixie_tube", "Using Nixie Tubes");
    let row = u.select().from_to(at(1, 1, 3), at(3, 1, 3));
    // The old structure still uses ceiling instead of double_face.
    s.world()
        .set_blocks(row.clone(), tube("create:nixie_tube"), false);
    let p = at(2, 1, 3);
    show(s, u, p);
    s.world()
        .show_section(u.select().from_to(at(2, 1, 1), at(2, 1, 2)), Face::Down);
    s.idle(20);
    s.overlay()
        .show_controls(v3(2.5, 1.7, 1.5), Pointing::Down, 36)
        .right_click();
    for strength in [3, 7, 12, 15] {
        s.world()
            .modify_block_entity(u.select().position(at(2, 1, 1)), "analog_lever", move |e| {
                e.put_int("PonderPower", strength)
            });
        s.world()
            .modify_block(at(2, 1, 2), move |b| b.with("power", strength), false);
        s.world()
            .modify_block_entity(u.select().position(p), "nixie_tube", move |e| {
                e.put_int("RedstoneStrength", strength)
            });
        s.idle(12);
    }
    note(
        s,
        p,
        "When powered by Redstone, Nixie Tubes will display the signal strength",
    );
    s.idle(74);
    show(s, u, at(1, 1, 3));
    show(s, u, at(3, 1, 3));
    click(s, p, "create:clipboard");
    tubes(s, u, "CREATE");
    note(
        s,
        p,
        "Using written Clipboards, custom text can be displayed",
    );
    s.idle(76);
    click(s, p, "minecraft:lime_dye");
    s.world()
        .set_blocks(row, tube("create:lime_nixie_tube"), false);
    tubes(s, u, "CREATE");
    note(s, p, "Right-Click with Dye to change their display colour");
    s.idle(76);
    s.mark_as_finished();
}

pub fn observer(s: &mut SceneBuilder<'_>, u: Util) {
    start(
        s,
        "smart_observer",
        "Advanced detection with Smart Observers",
    );
    let p = at(2, 1, 2);
    let source = at(2, 1, 1);
    let output = u.select().from_to(at(0, 1, 2), p);
    s.world().show_section(output.clone(), Face::Down);
    s.idle(20);
    note(
        s,
        p,
        "Smart Observers can be used to detect a variety of events",
    );
    s.idle(74);
    s.world().set_block(
        source,
        State::of("minecraft:chest").with("facing", "north"),
        false,
    );
    show(s, u, source);
    click(s, source, "minecraft:apple");
    s.world().toggle_redstone_power(output.clone());
    s.effects().indicate_redstone(p);
    note(
        s,
        source,
        "It can detect items or fluids inside of generic containers",
    );
    s.idle(74);
    click(s, p, "minecraft:iron_ingot");
    s.world().toggle_redstone_power(output.clone());
    note(
        s,
        p,
        "The filter slot can be used to look for specific contents only",
    );
    s.idle(74);
    click(s, p, "minecraft:amethyst_block");
    s.world()
        .set_block(source, State::of("minecraft:amethyst_block"), true);
    s.world().toggle_redstone_power(output.clone());
    s.effects().indicate_success(p);
    note(
        s,
        source,
        "It also activates when the block itself matches the filter",
    );
    s.idle(74);
    s.world().toggle_redstone_power(output.clone());
    s.world()
        .hide_section(u.select().position(source), Face::Up);
    s.idle(18);
    s.world().restore_blocks(u.select().position(source));
    s.world()
        .show_section(u.select().from_to(at(1, 1, 1), at(3, 1, 1)), Face::Down);
    s.world()
        .show_section(u.select().from_to(at(3, 1, 2), at(4, 1, 2)), Face::Down);
    s.world()
        .show_section(u.select().from_to(at(5, 0, 1), at(5, 0, 2)), Face::West);
    s.idle(20);
    s.world()
        .create_item_on_belt(at(3, 1, 1), Face::East, "minecraft:amethyst_block");
    note(
        s,
        source,
        "Additionally, smart observers can monitor belts, chutes and pipes",
    );
    s.idle(20);
    s.world().toggle_redstone_power(output.clone());
    s.effects().indicate_redstone(p);
    s.idle(15);
    s.world().toggle_redstone_power(output);
    s.idle(39);
    s.world()
        .show_section(u.select().from_to(at(0, 1, 4), at(4, 3, 4)), Face::Down);
    s.idle(18);
    s.world()
        .create_item_entity(v3(1.5, 4.4, 4.5), v3(0., -0.1, 0.), "minecraft:iron_ingot");
    s.idle(7);
    s.world().discard_item_entities();
    power(s, u, at(0, 2, 4));
    s.idle(12);
    power(s, u, at(0, 2, 4));
    s.world()
        .hide_section(u.select().from_to(at(0, 1, 4), at(4, 3, 4)), Face::Up);
    s.world()
        .hide_section(u.select().from_to(at(0, 1, 2), p), Face::Up);
    s.idle(18);
    let sensor = at(3, 2, 2);
    s.world()
        .show_section(u.select().position(at(4, 2, 1)), Face::West);
    show(s, u, at(3, 2, 1));
    show(s, u, sensor);
    note(
        s,
        sensor,
        "...and will emit a pulse, if an item enters or exits a funnel",
    );
    for _ in 0..3 {
        s.world().flap_funnel(at(3, 2, 1), true);
        s.world()
            .create_item_on_belt(at(3, 1, 1), Face::East, "minecraft:amethyst_block");
        power(s, u, sensor);
        s.idle(8);
        power(s, u, sensor);
        s.idle(18);
    }
    s.mark_as_finished();
}

pub fn threshold(s: &mut SceneBuilder<'_>, u: Util) {
    s.title("threshold_switch", "Monitoring with the Threshold Switch");
    s.configure_base_plate(0, 1, 5);
    s.show_base_plate();
    s.idle(8);
    let p = at(1, 1, 3);
    let chest = at(2, 1, 3);
    let wire = u.select().from_to(at(1, 1, 1), at(1, 1, 2));
    s.world().show_section(wire.clone(), Face::Down);
    show(s, u, chest);
    show(s, u, p);
    note(
        s,
        p,
        "Threshold Switches monitor the fill level of containers",
    );
    s.idle(74);
    note(
        s,
        chest,
        "When the inventory content exceeds the upper threshold...",
    );
    for level in 1..=5 {
        s.world()
            .create_item_entity(v3(2.5, 2.7, 3.5), v3(0., -0.1, 0.), "minecraft:iron_ingot");
        s.idle(7);
        s.world().discard_item_entities();
        s.world()
            .modify_block(p, move |b| b.with("level", level), false);
        s.idle(8);
    }
    s.world().toggle_redstone_power(wire.clone());
    s.effects().indicate_redstone(p);
    note(s, p, "...the switch will change its redstone output");
    s.idle(74);
    note(
        s,
        p,
        "The signal stays until the lower threshold is reached",
    );
    for level in (0..5).rev() {
        s.world()
            .modify_block(p, move |b| b.with("level", level), false);
        s.idle(13);
    }
    s.world().toggle_redstone_power(wire);
    s.effects().indicate_redstone(p);
    s.idle(12);
    s.world()
        .show_section(u.select().from_to(at(3, 1, 2), at(3, 1, 4)), Face::Down);
    s.idle(20);
    note(
        s,
        chest,
        "The redstone output can now be used to control item supply, keeping the buffer filled",
    );
    for _ in 0..3 {
        s.world()
            .create_item_on_belt(at(3, 0, 1), Face::North, "minecraft:iron_ingot");
        s.idle(24);
        s.world().remove_items_from_belt(at(3, 0, 2));
        s.world().flap_funnel(at(3, 1, 2), false);
    }
    s.idle(6);
    s.overlay()
        .show_controls(u.vector().top_of(p), Pointing::Down, 32)
        .right_click();
    s.idle(36);
    note(s, p, "The specific thresholds can be changed in the UI");
    s.idle(74);
    click(s, p, "minecraft:iron_ingot");
    note(
        s,
        p,
        "A filter can help to only count specific contents toward the total",
    );
    s.idle(74);
    s.world().hide_section(
        u.select()
            .from_to(chest, at(3, 1, 4))
            .add(u.select().position(at(3, 1, 2))),
        Face::Up,
    );
    s.idle(18);
    let tank = u.select().from_to(at(1, 1, 5), at(1, 3, 5));
    let tank_section = s.world().show_independent_section(tank, Face::South);
    s.world().move_section(tank_section, v3(1., 0., -2.), 18);
    s.idle(22);
    s.world()
        .fill_tank(at(1, 1, 5), crate::tank::Fluid::Water, 18000);
    s.world().modify_block(p, |b| b.with("level", 4), false);
    note(
        s,
        chest,
        "Fluid buffers can be monitored in a similar fashion",
    );
    s.idle(74);
    s.world()
        .hide_independent_section(tank_section, Face::South);
    s.world()
        .hide_section(u.select().from_to(at(1, 1, 1), at(1, 1, 2)), Face::North);
    s.idle(18);
    let switch = s.world().make_section_independent(u.select().position(p));
    s.world().move_section(switch, v3(0., 1., 0.), 15);
    s.world().modify_block(p, |b| b.with("level", 0), false);
    s.world()
        .show_section(u.select().from_to(at(2, 2, 3), at(3, 2, 3)), Face::Down);
    s.idle(20);
    s.world()
        .set_block(chest, State::of("create:pulley_magnet"), false);
    show(s, u, chest);
    note(
        s,
        at(2, 2, 3),
        "...as well as, curiously, the length of an extended rope pulley",
    );
    s.idle(76);
    s.mark_as_finished();
}

pub fn wireless(s: &mut SceneBuilder<'_>, u: Util) {
    start(s, "redstone_link", "Using Redstone Links");
    let tx = at(1, 1, 1);
    let rx = at(1, 2, 2);
    let other = at(3, 2, 2);
    let input = u.select().from_to(tx, at(3, 1, 1));
    s.world().show_section(input.clone(), Face::Down);
    s.world()
        .show_section(u.select().from_to(at(0, 1, 3), at(4, 2, 3)), Face::Down);
    show(s, u, rx);
    show(s, u, other);
    note(
        s,
        tx,
        "Redstone Links can transmit redstone signals wirelessly",
    );
    s.idle(74);
    s.overlay()
        .show_controls(u.vector().top_of(rx), Pointing::Down, 36)
        .right_click()
        .while_sneaking();
    s.idle(40);
    s.world()
        .modify_block(rx, |b| b.with("receiver", true), false);
    note(s, rx, "Right-click while Sneaking to toggle receive mode");
    s.idle(74);
    click(s, other, "create:wrench");
    s.world()
        .modify_block(other, |b| b.with("receiver", true), false);
    note(
        s,
        other,
        "A simple Right-click with a Wrench can do the same",
    );
    s.idle(74);
    s.world().toggle_redstone_power(input.clone());
    for x in [1, 3] {
        let r = at(x, 2, 2);
        s.overlay()
            .show_line(Palette::Green, tx.center(), r.center(), 52);
        power(s, u, r);
        power(s, u, at(x, 2, 3));
    }
    note(
        s,
        rx,
        "Receivers emit the redstone power of transmitters within 256 blocks",
    );
    s.idle(74);
    s.world().toggle_redstone_power(input.clone());
    s.world()
        .toggle_redstone_power(u.select().from_to(rx, at(3, 2, 3)));
    note(
        s,
        tx,
        "Placing items in the two slots can specify a Frequency",
    );
    s.idle(74);
    for p in [tx, rx] {
        for (dy, slot, id) in [
            (0.8, "PonderFirst", "minecraft:iron_ingot"),
            (0.35, "PonderLast", "minecraft:apple"),
        ] {
            s.overlay()
                .show_controls(p.center().add(0., dy, 0.), Pointing::Down, 22)
                .right_click()
                .with_item(id);
            s.world()
                .modify_block_entity(u.select().position(p), "redstone_link", move |e| {
                    e.put_string(slot, id)
                });
            s.idle(25);
        }
    }
    s.world().toggle_redstone_power(input);
    power(s, u, rx);
    power(s, u, at(1, 2, 3));
    s.overlay()
        .show_line(Palette::Green, tx.center(), rx.center(), 68);
    note(
        s,
        rx,
        "Only the links with matching Frequencies will communicate",
    );
    s.idle(76);
    s.mark_as_finished();
}
