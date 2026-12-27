//! Writing Create's data into the level it belongs to.
//!
//! An attachment's `Holder::Level` and `Holder::Chunk` name no level: they mean the level the
//! game has in place. The game keeps in place the level it ticks, and after a tick the first
//! that ticked. With nobody in the Overworld that is the Nether or the End, for the world's
//! save too. So what a save has to write in a level that is parked is written by [`COMMAND`],
//! run `in` that level: the mod API has no call that puts a level in place, a command does,
//! before it returns.
//!
//! The railway, the logistics networks, the cart couplings and the station ports are the
//! Overworld's (`SavedData` on its storage). It reads them in its first tick; where another
//! level ticks without it, the same command has them read before anything there changes them.

use super::SUBSYSTEMS;
use super::logistics;
use super::server::ServerLevel;
use super::world;
use crate::platform::{Command, ServerHost};
use std::cell::Cell;

pub const OVERWORLD: &str = "minecraft:overworld";
const COMMAND: &str = "create_level_data save";

thread_local! {
    /// The last try to reach a parked level did not work, and that was logged.
    static FAILED: Cell<bool> = const { Cell::new(false) };
}

/// The command, for the mod itself: level 4, as the server's console.
pub fn command() -> Command {
    Command::op(COMMAND, 4)
}

/// The world closed.
pub fn clear() {
    FAILED.set(false);
}

/// `Hooks::world_save_start`: everything not written yet, each in its own level.
pub fn save(host: &mut dyn ServerHost) {
    if !world::is_open() {
        return;
    }
    if SUBSYSTEMS.iter().any(|s| s.overworld_unsaved()) {
        in_level(host, OVERWORLD);
        if SUBSYSTEMS.iter().any(|s| s.overworld_unsaved()) {
            failed("the Overworld's data was not written, the next save tries again");
        }
    }
    for dim in logistics::deferred_levels() {
        if let Some(id) = world::level_id(dim)
            && host.level(&id).is_some()
        {
            in_level(host, &id);
        }
    }
}

/// Before `dimension` ticks Create: the Overworld's data is read, if the Overworld did not tick
/// first and read it itself. Tried every second after a failure.
pub fn open_overworld(host: &mut dyn ServerHost, dimension: &str, time: i64) {
    let waits = FAILED.get() && time % 20 != 0;
    if dimension == OVERWORLD || waits || !world::is_open() || overworld_open() {
        return;
    }
    in_level(host, OVERWORLD);
    if !overworld_open() {
        failed("the Overworld's data was not read, trying again");
    }
}

fn overworld_open() -> bool {
    SUBSYSTEMS.iter().all(|s| s.overworld_open())
}

/// [`write`] with `dimension` in place.
fn in_level(host: &mut dyn ServerHost, dimension: &str) {
    if let Some(mut lv) = ServerLevel::new(&mut *host, dimension)
        && lv.in_place()
    {
        write(&mut lv);
        return;
    }
    let line = format!("execute in {dimension} run {COMMAND}");
    if host.commands().run_command(&line) {
        FAILED.set(false);
    } else {
        failed(&format!("\"{line}\" did not work"));
    }
}

/// What `lv` has to keep and does not yet. Nothing for a level that is not in place, and nothing
/// of the Overworld's over what could not be read.
pub fn write(lv: &mut ServerLevel<'_>) {
    if !lv.in_place() {
        return;
    }
    if lv.dimension == OVERWORLD {
        for s in SUBSYSTEMS {
            if !s.overworld_open() {
                s.open_overworld(lv);
            }
        }
        for s in SUBSYSTEMS {
            if s.overworld_open() && s.overworld_unsaved() {
                s.save_overworld(lv);
            }
        }
    }
    logistics::save_deferred_now(lv);
}

fn failed(what: &str) {
    if !FAILED.replace(true) {
        crate::create_log!("[create] {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::Registrar;
    use crate::platform::testing::{FakeHost, FakeLevel};

    const IN_OVERWORLD: &str = "execute in minecraft:overworld run create_level_data save";

    fn register(r: &mut dyn Registrar) {
        crate::glue::trains::register_overworld_data(r);
        crate::glue::stock::register_overworld_data(r);
        crate::glue::packages::register_overworld_data(r);
    }

    fn change_everything() {
        crate::glue::trains::mark_railway_unsaved();
        crate::glue::trains::set_assembler_mode(0, [1, 64, 1], 1);
        crate::glue::stock::mark_dirty();
        crate::glue::packages::mark_ports_unsaved();
    }

    fn unsaved() -> usize {
        SUBSYSTEMS.iter().filter(|s| s.overworld_unsaved()).count()
    }

    fn nether() -> FakeHost {
        let mut host = FakeHost::new();
        host.level = FakeLevel::new("minecraft:the_nether");
        host
    }

    #[test]
    fn changes_wait_for_the_overworld_and_are_written_in_it() {
        isolated_assembly(
            "glue::level_data::tests::changes_wait_for_the_overworld_and_are_written_in_it",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    write(&mut s.level());
                    assert!(overworld_open());
                    change_everything();
                    assert_eq!(unsaved(), 4);

                    // The Nether in place: nothing is written there, the changes stay.
                    let mut other = nether();
                    save(&mut other);
                    assert_eq!(other.commands.ran, [IN_OVERWORLD]);
                    assert_eq!(unsaved(), 4);

                    save(&mut s);
                    assert_eq!(unsaved(), 0);
                    save(&mut other);
                    assert_eq!(other.commands.ran.len(), 1, "nothing left to write");
                });
            },
        );
    }

    #[test]
    fn another_level_has_the_overworld_read_before_it_ticks() {
        isolated_assembly(
            "glue::level_data::tests::another_level_has_the_overworld_read_before_it_ticks",
            || {
                let (mut s, world) = TestServer::with_carts(&[], register);
                with_test_world(world, || {
                    let mut other = nether();
                    open_overworld(&mut other, OVERWORLD, 1);
                    assert!(other.commands.ran.is_empty(), "it reads its own");
                    open_overworld(&mut other, "minecraft:the_nether", 1);
                    assert_eq!(other.commands.ran, [IN_OVERWORLD]);
                    // The fake ran nothing: again in a second, not every tick.
                    open_overworld(&mut other, "minecraft:the_nether", 2);
                    assert_eq!(other.commands.ran.len(), 1);
                    open_overworld(&mut other, "minecraft:the_nether", 20);
                    assert_eq!(other.commands.ran.len(), 2);

                    write(&mut s.level());
                    open_overworld(&mut other, "minecraft:the_nether", 40);
                    assert_eq!(other.commands.ran.len(), 2);
                });
            },
        );
    }

    #[test]
    fn nothing_is_written_over_data_that_could_not_be_read() {
        isolated_assembly(
            "glue::level_data::tests::nothing_is_written_over_data_that_could_not_be_read",
            || {
                // No attachment type is registered, so reading is refused.
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    change_everything();
                    write(&mut s.level());
                    assert!(SUBSYSTEMS.iter().filter(|s| !s.overworld_open()).count() == 4);
                    assert_eq!(unsaved(), 4);
                });
            },
        );
    }
}
