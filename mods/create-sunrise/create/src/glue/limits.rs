//! Server placement limits (`create_engine::limits`): a player placing one of Create's
//! mechanisms over a rule is refused, with a message naming the rule and its number.
//!
//! The rules are read from `limits.cfg` in the mod's data folder (`sunrise-mod-data/create/`
//! under the instance) when the world opens, written there with the defaults when missing,
//! and read again by `/create_limits reload`. The counts follow every committed block change
//! (`block_changed`), each kept block entity's load (a column coming in, [`Loaded`]) and each
//! column's unload, so a placement only asks the columns its rules reach.
//!
//! Only placements through `Hooks::entity_place` are checked (a player's or a mob's). Commands,
//! schematics, deployers, contraptions and the belt connector place without it; what they
//! place is still counted. See `docs/fronts/gameplay.md`.

use super::data_dir::{DataDir, Leaf};
use super::states;
use super::subsystem::{CommandCall, Placed, Subsystem};
use super::world::{level_index, with_world};
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockPart, Command, Flow, Registrar,
    RegistrationContext, ServerHost, Text,
};
use create_engine::Block;
use create_engine::limits::{Counts, DEFAULT_FILE, Rules};
use std::cell::RefCell;
use std::io::Read as _;

/// The rules file in the mod's data folder.
const FILE: &str = "limits.cfg";
/// A rules file longer than this is not read (the defaults apply).
const MAX_FILE: u64 = 64 * 1024;

struct State {
    rules: Rules,
    /// Whether the counts have followed every change since the world opened: false when it
    /// opened with the limits off, until the next open.
    counting: bool,
    counts: Counts,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

fn read_rules(host: &dyn ServerHost) -> (Rules, Vec<String>) {
    rules_in(&host.instance_dir())
}

/// The rules in the data folder of `instance`, with a line per problem; the file is written with
/// the defaults when there is none.
fn rules_in(instance: &std::path::Path) -> (Rules, Vec<String>) {
    let text = (|| -> std::io::Result<Option<String>> {
        let dir = DataDir::open(instance, true)?;
        let leaf = Leaf::new(FILE)?;
        if dir.existing_name(leaf)?.is_none() {
            dir.write_new(leaf, DEFAULT_FILE.as_bytes())?;
            return Ok(None);
        }
        let (file, meta) = dir.read_file(leaf)?;
        if meta.len() > MAX_FILE {
            return Err(std::io::Error::other("larger than 64 KiB"));
        }
        let mut text = String::new();
        file.take(MAX_FILE).read_to_string(&mut text)?;
        Ok(Some(text))
    })();
    match text {
        Ok(None) => (Rules::default(), Vec::new()),
        Ok(Some(text)) => {
            let (rules, bad) = Rules::parse(&text);
            let lines = bad
                .iter()
                .map(|b| format!("{FILE} line {}: {} (skipped)", b.line, b.why))
                .collect();
            (rules, lines)
        }
        Err(e) => (
            Rules::default(),
            vec![format!("{FILE} not read ({e}): the defaults apply")],
        ),
    }
}

/// The Create block of engine state `id`, if the limits count it at all.
fn counted(id: u32) -> Option<Block> {
    if id == 0 {
        return None;
    }
    with_world(|w| w.table.get(id).map(|(b, _)| b))
        .flatten()
        .filter(|&b| create_engine::world::keeps_state(b))
}

/// The placement gate and the counts. First in `SUBSYSTEMS`, so a refused placement reaches
/// no other subsystem's `entity_place`.
pub struct Limits;

impl Subsystem for Limits {
    fn world_opened(&self, host: &mut dyn ServerHost) {
        let (rules, problems) = read_rules(&*host);
        for p in &problems {
            log::warn!("create: {p}");
        }
        let counting = rules.enabled;
        STATE.with_borrow_mut(|s| {
            *s = Some(State {
                rules,
                counting,
                counts: Counts::default(),
            })
        });
    }

    fn world_closed(&self) {
        STATE.with_borrow_mut(|s| *s = None);
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        _old: u32,
        new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        let block = counted(new);
        with_state(|s| {
            if s.counting {
                s.counts.set(dim, pos, block);
            }
        });
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        with_state(|s| s.counts.unload(dim, chunk));
    }

    fn entity_place(&self, host: &mut dyn ServerHost, event: &mut Placed) -> Flow {
        if event.cancelled {
            return Flow::Continue;
        }
        let Some(placer) = event.placer else {
            return Flow::Continue;
        };
        let Some(block) = states::id(event.state).and_then(counted) else {
            return Flow::Continue;
        };
        let Some(dim) = placer
            .level(&*host)
            .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
            .and_then(|d| level_index(&d))
        else {
            return Flow::Continue;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let hit = super::probe::time("limits.check", || {
            with_state(|s| {
                s.counting
                    .then(|| s.counts.check(&s.rules, dim, pos, block))
                    .flatten()
            })
            .flatten()
        });
        let Some(rule) = hit else {
            return Flow::Continue;
        };
        event.cancelled = true;
        if let Some(player) = placer.uuid(host).and_then(|u| host.player(u)) {
            let line = format!("Placement refused: this server allows {rule}");
            let _ = player.action_bar(host, Text::literal(line));
        }
        Flow::Cancel
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        commands.push(Command::op("create_limits reload", 2));
        commands.push(Command::op("create_limits info", 2));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, call: &mut CommandCall<'_>) -> Flow {
        let lines = match call.command.literals.as_slice() {
            [root, sub] if root == "create_limits" && sub == "reload" => reload(&*host),
            [root, sub] if root == "create_limits" && sub == "info" => info(),
            _ => return Flow::Continue,
        };
        for line in lines {
            let _ = host.commands().feedback(Text::literal(line), false);
        }
        Flow::Cancel
    }
}

/// `/create_limits reload`: the rules file again. Counting can't start mid-world: limits that
/// were off when the world opened stay off until it opens again.
fn reload(host: &dyn ServerHost) -> Vec<String> {
    let (rules, mut lines) = read_rules(host);
    let n = rules.rules.len();
    let enabled = rules.enabled;
    let Some(counting) = with_state(|s| {
        s.rules = rules;
        s.counting
    }) else {
        return vec!["Create's world is not open".to_owned()];
    };
    lines.push(match (enabled, counting) {
        (false, _) => format!("{FILE} read: limits off"),
        (true, true) => format!("{FILE} read: {n} rules"),
        (true, false) => format!(
            "{FILE} read: {n} rules, applied from the next restart (the world opened with \
             limits off, so nothing was counted)"
        ),
    });
    lines
}

/// `/create_limits info`: the rules, how many blocks are counted, and the busiest columns.
fn info() -> Vec<String> {
    with_state(|s| {
        let mut lines = vec![format!(
            "Create limits {}, {} blocks counted",
            if s.rules.enabled && s.counting {
                "on"
            } else {
                "off"
            },
            s.counts.total()
        )];
        lines.extend(s.rules.rules.iter().map(|r| format!("  {r}")));
        for (dim, chunk, n) in s.counts.busiest(3) {
            lines.push(format!(
                "  level {dim} chunk {} {}: {n} mechanisms",
                chunk[0], chunk[1]
            ));
        }
        lines
    })
    .unwrap_or_else(|| vec!["Create's world is not open".to_owned()])
}

/// Counts each kept block entity as it loads, so a column coming in is counted without a scan.
/// After `kinetics::Kinetics` in `SUBSYSTEMS`: its block entity type must be registered first.
pub struct Loaded;

impl Subsystem for Loaded {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let Some(kind) = super::kinetics::kind() else {
            crate::create_log!("[create] limits: the kinetic block entity type is not registered");
            return;
        };
        if let Err(e) = r.block_entity_part(&kind, CountOnLoad) {
            crate::create_log!("[create] the limits' counting part was refused: {e:?}");
        }
    }
}

struct CountOnLoad;

#[crate::platform::sunrise_part]
impl BlockPart for CountOnLoad {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for CountOnLoad {
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if !with_state(|s| s.counting).unwrap_or(false) {
            return;
        }
        let Some((entity, host)) = super::loaded_entity(&mut event.subject) else {
            return;
        };
        let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
            return;
        };
        let Some(dim) = level.dimension().id(&*host).and_then(level_index) else {
            return;
        };
        let block = level
            .block_state(&*host, pos)
            .and_then(states::id)
            .and_then(counted);
        with_state(|s| s.counts.set(dim, pos, block));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_written_with_the_defaults() {
        let instance = super::super::temp_dir::TempDir::new("create-limits");
        let (rules, problems) = rules_in(instance.path());
        assert_eq!(rules, Rules::default());
        assert!(problems.is_empty(), "{problems:?}");
        let written = instance.path().join("sunrise-mod-data/create").join(FILE);
        assert_eq!(std::fs::read_to_string(&written).unwrap(), DEFAULT_FILE);
        // Read back, it is the same rules.
        assert_eq!(rules_in(instance.path()), (Rules::default(), Vec::new()));
    }

    #[test]
    fn an_edited_file_is_read_and_its_bad_lines_reported() {
        let instance = super::super::temp_dir::TempDir::new("create-limits");
        let _ = rules_in(instance.path());
        let file = instance.path().join("sunrise-mod-data/create").join(FILE);
        std::fs::write(
            &file,
            "enabled = false\nchunk.gears = 2\nchunk.gizmos = 3\n",
        )
        .unwrap();
        let (rules, problems) = rules_in(instance.path());
        assert!(!rules.enabled);
        assert_eq!(rules.rules.len(), 1);
        assert_eq!(
            problems,
            ["limits.cfg line 3: unknown category or block (skipped)"]
        );
    }

    #[test]
    fn an_oversized_file_falls_back_to_the_defaults() {
        let instance = super::super::temp_dir::TempDir::new("create-limits");
        let _ = rules_in(instance.path());
        let file = instance.path().join("sunrise-mod-data/create").join(FILE);
        std::fs::write(&file, "#".repeat(MAX_FILE as usize + 1)).unwrap();
        let (rules, problems) = rules_in(instance.path());
        assert_eq!(rules, Rules::default());
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("the defaults apply"), "{problems:?}");
    }
}
