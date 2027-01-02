//! Chunk loading modes (`docs/create-port/chunkload.md`): which chunks keep working with no
//! player near, as the server's admin chose. The rules are `create_engine::chunkload`'s; here
//! are the chunk tickets that hold the chunks, the files and the `/create_chunkload` commands.
//!
//! - The mode and the cap are read from `chunkload.cfg` in the mod's data folder
//!   (`sunrise-mod-data/create/` under the instance) when the world opens, written there with
//!   the defaults when missing; `/create_chunkload mode` rewrites it, `reload` reads it again.
//! - The admin's selection is the world's: `<world>/create/chunkload.txt`, written at once.
//! - Two ticket controllers: `create:chunkload_admin` holds the selection in mode `admin`,
//!   `create:chunkload_machines` the chunks with a Create machine in mode `create`. The game
//!   saves their tickets and forces their chunks again when the world loads, after the
//!   validators below kept only those the mode wants. Each level syncs what it holds at its
//!   first tick and then follows the mode: a sweep every second in mode `create`.
//! - Clients get held chunks as any other: by the game's own streaming when a player comes near.

pub(crate) mod worksites;
use super::data_dir::{DataDir, Leaf};
use super::server::ServerLevel;
use super::subsystem::{CommandCall, Subsystem};
use super::world::{level_index, with_world};
use crate::platform::{
    Command, CommandArgumentValue, Flow, LevelRef, LoadingValidationCallback, ParticleKey,
    ParticleOptions, Registrar, RegistrationContext, ServerHost, Text, TicketController,
    TicketOwner, TicketValidation,
};
use create_engine::chunkload::{self as rules, Config, Keeper, Mode, Plan, Selection, Spot};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::io::Read as _;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

/// A line for the server's console (stderr: the dedicated server's log and journal) and
/// Create's debug log. The game installs no `log` logger, so `log::` lines would be lost.
macro_rules! note {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        eprintln!("[create] {line}");
        crate::create_log!("[create] {line}");
    }};
}

/// The config file in the mod's data folder.
const FILE: &str = "chunkload.cfg";
/// A config file longer than this is not read (the defaults apply).
const MAX_FILE: u64 = 16 * 1024;
/// The world's folder of Create's data, and the selection's file in it.
const WORLD_DIR: &str = "create";
const SEED_FILE: &str = "always-active.txt";
const SELECTION_FILE: &str = "chunkload.txt";
/// A selection file longer than this is not read.
const MAX_SELECTION_FILE: u64 = 4 * 1024 * 1024;
/// Ticks between two sweeps of a level in mode `create`.
const SWEEP_EVERY: u64 = 20;
/// How long `show` draws, and how often, in the level's ticks; how far, in chunks.
const SHOW_TICKS: u64 = 200;
const SHOW_EVERY: u64 = 10;
const SHOW_RADIUS: i32 = 2;
/// `list` prints at most this many chunks.
const LIST_MAX: usize = 40;

static ADMIN: OnceLock<TicketController> = OnceLock::new();
static MACHINES: OnceLock<TicketController> = OnceLock::new();
static SHOW_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();

/// The config and selection for the validators, which run as each level loads.
static SNAPSHOT: RwLock<Option<(Config, Selection)>> = RwLock::new(None);

#[derive(Default)]
struct LevelState {
    /// What this level holds was read from the game at its first tick.
    synced: bool,
    seeded: bool,
    admin_held: BTreeSet<[i32; 2]>,
    machines: Keeper,
    /// This level's ticks since the world opened.
    ticks: u64,
    /// Machine chunks over the cap at the last sweep.
    waiting: usize,
    /// Mode `active`: the tick (of `ticks`) each chunk's saved state last changed ([`note_work`]).
    work: HashMap<[i32; 2], u64>,
}

struct Show {
    dim: usize,
    center: [i32; 2],
    y: f64,
    until: u64,
}

struct State {
    config: Config,
    selection: Selection,
    seeds: Selection,
    world_dir: Option<PathBuf>,
    levels: Vec<LevelState>,
    shows: Vec<Show>,
    /// (held, waiting) last written to the log in mode `create`.
    reported: (usize, usize),
}

impl State {
    fn level(&mut self, dim: usize) -> &mut LevelState {
        if self.levels.len() <= dim {
            self.levels.resize_with(dim + 1, LevelState::default);
        }
        &mut self.levels[dim]
    }

    fn held_total(&self) -> usize {
        self.levels
            .iter()
            .map(|l| l.admin_held.len() + l.machines.held.len())
            .sum()
    }

    fn waiting_total(&self) -> usize {
        self.levels.iter().map(|l| l.waiting).sum()
    }

    fn publish(&self) {
        if let Ok(mut s) = SNAPSHOT.write() {
            *s = Some((self.config, self.selection.clone()));
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

/// Mode `active`: chunk `chunk` of level `dim` did work this tick (its saved state changed and
/// is written, `persist::flush`). Machines that only turn, or wait for input, write nothing.
pub fn note_work(dim: usize, chunk: [i32; 2]) {
    STATE.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else {
            return;
        };
        let Some(s) = s.as_mut() else {
            return;
        };
        if s.config.mode == Mode::Active {
            let l = s.level(dim);
            let now = l.ticks;
            l.work.insert(chunk, now);
        }
    });
}

fn chunk_of(pos: [i32; 3]) -> [i32; 2] {
    [pos[0] >> 4, pos[2] >> 4]
}

/// The one owner of a chunk's ticket: its corner block.
fn owner(chunk: [i32; 2]) -> TicketOwner {
    TicketOwner::Block([chunk[0] * 16, 0, chunk[1] * 16])
}

// ---- files ----

/// The config in the data folder of `instance` and its text, with a line per problem; the
/// file is written with the defaults when there is none.
fn read_config(instance: &Path) -> (Config, String, Vec<String>) {
    let text = (|| -> std::io::Result<Option<String>> {
        let dir = DataDir::open(instance, true)?;
        let leaf = Leaf::new(FILE)?;
        if dir.existing_name(leaf)?.is_none() {
            dir.write_new(leaf, rules::DEFAULT_FILE.as_bytes())?;
            return Ok(None);
        }
        let (file, meta) = dir.read_file(leaf)?;
        if meta.len() > MAX_FILE {
            return Err(std::io::Error::other("larger than 16 KiB"));
        }
        let mut text = String::new();
        file.take(MAX_FILE).read_to_string(&mut text)?;
        Ok(Some(text))
    })();
    match text {
        Ok(None) => (
            Config::default(),
            rules::DEFAULT_FILE.to_owned(),
            Vec::new(),
        ),
        Ok(Some(text)) => {
            let (config, bad) = Config::parse(&text);
            let lines = bad
                .iter()
                .map(|b| format!("{FILE} line {}: {} (skipped)", b.line, b.why))
                .collect();
            (config, text, lines)
        }
        Err(e) => (
            Config::default(),
            rules::DEFAULT_FILE.to_owned(),
            vec![format!("{FILE} not read ({e}): the defaults apply")],
        ),
    }
}

/// Writes `config` into the data folder's file, keeping its comments.
fn write_config(instance: &Path, config: Config) -> std::io::Result<()> {
    let (_, text, _) = read_config(instance);
    let dir = DataDir::open(instance, true)?;
    dir.replace(Leaf::new(FILE)?, config.rewrite(&text).as_bytes())
}

/// The selection kept in `world`, with a line per problem.
fn read_selection(world: &Path) -> (Selection, Vec<String>) {
    read_list(world, SELECTION_FILE)
}

fn read_list(world: &Path, file_name: &str) -> (Selection, Vec<String>) {
    let path = world.join(WORLD_DIR).join(file_name);
    let text = (|| -> std::io::Result<Option<String>> {
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if file.metadata()?.len() > MAX_SELECTION_FILE {
            return Err(std::io::Error::other("larger than 4 MiB"));
        }
        let mut text = String::new();
        file.take(MAX_SELECTION_FILE).read_to_string(&mut text)?;
        Ok(Some(text))
    })();
    match text {
        Ok(None) => (Selection::default(), Vec::new()),
        Ok(Some(text)) => {
            let (sel, bad) = Selection::parse(&text);
            let lines = bad
                .iter()
                .map(|b| format!("{file_name} line {}: {} (skipped)", b.line, b.why))
                .collect();
            (sel, lines)
        }
        Err(e) => (
            Selection::default(),
            vec![format!("{file_name} not read ({e}): nothing is selected")],
        ),
    }
}

/// Writes the selection into `world`, through a temporary file.
fn write_selection(world: &Path, selection: &Selection) -> std::io::Result<()> {
    let dir = world.join(WORLD_DIR);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{SELECTION_FILE}.tmp"));
    std::fs::write(&tmp, selection.to_text())?;
    std::fs::rename(&tmp, dir.join(SELECTION_FILE))
}

// ---- tickets ----

fn apply(host: &mut dyn ServerHost, level: LevelRef, controller: TicketController, plan: &Plan) {
    for (chunks, on) in [(&plan.hold, true), (&plan.release, false)] {
        for &c in chunks {
            if let Some(chunk) = level.chunk_ref(&*host, c) {
                chunk.set_mod_forced(host, controller, owner(c), on, false);
            }
        }
    }
}

/// The chunks `controller` holds in `level`, as the game keeps them.
fn tickets(
    host: &dyn ServerHost,
    level: LevelRef,
    controller: TicketController,
) -> BTreeSet<[i32; 2]> {
    let mut held = BTreeSet::new();
    let _ = level.visit_mod_forced_chunks(host, controller, &mut |_, pos, _| {
        held.insert(pos);
        ControlFlow::Continue(())
    });
    held
}

/// Brings level `dim`'s tickets in line with the mode: its first call reads what the game
/// holds. `sweep` runs mode `create`'s look at the machines.
fn reconcile(host: &mut dyn ServerHost, level: LevelRef, dimension: &str, dim: usize, sweep: bool) {
    let (Some(&admin), Some(&machines)) = (ADMIN.get(), MACHINES.get()) else {
        return;
    };
    if !with_state(|s| s.level(dim).synced).unwrap_or(true) {
        let a = tickets(&*host, level, admin);
        let m = tickets(&*host, level, machines);
        with_state(|s| {
            let l = s.level(dim);
            l.synced = true;
            l.admin_held = a;
            l.machines.held = m;
        });
    }
    let mut edges = BTreeSet::new();
    let mut machine_columns = if sweep {
        let production = with_state(|s| s.config.mode == Mode::AlwaysActive).unwrap_or(false);
        with_world(|w| {
            w.dims.get(dim).map(|d| {
                if production {
                    edges = worksites::dependencies(w, dim, d);
                    d.production_columns(&w.table)
                } else {
                    d.machine_columns()
                }
            })
        })
        .flatten()
        .unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    let loaded = |c: [i32; 2]| {
        level
            .chunk_ref(&*host, c)
            .is_some_and(|chunk| chunk.loaded(&*host))
    };
    // Never force generation to discover a possible neighbour. Only the
    // actual machine index and explicit startup list can request cold loads.
    worksites::retain_loaded(&mut machine_columns, edges, loaded);
    let plans = with_state(|s| {
        let config = s.config;
        let mut admin_plan = Plan::default();
        let mut machine_plan = Plan::default();
        // Mode admin: this level's part of the selection under the cap.
        let want: BTreeSet<[i32; 2]> = if config.mode == Mode::Admin {
            s.selection
                .held_under(config.max_chunks)
                .into_iter()
                .filter(|spot| spot.dim == dimension)
                .map(|spot| spot.chunk)
                .collect()
        } else {
            BTreeSet::new()
        };
        {
            let l = s.level(dim);
            if want != l.admin_held {
                admin_plan = rules::admin_plan(&want, &mut l.admin_held);
            }
        }
        if sweep && config.mode == Mode::AlwaysActive && !s.level(dim).seeded {
            machine_columns.extend(
                s.seeds
                    .in_dim(dimension)
                    .filter(|c| c.iter().all(|v| (-1875000..1875000).contains(v))),
            );
            s.level(dim).seeded = true;
        }
        let room = config.machine_room(s.held_total(), machine_columns.len());
        let l = s.level(dim);
        if !config.mode.holds_machines() {
            machine_plan.release = l.machines.drain();
            l.waiting = 0;
            l.work.clear();
        } else if sweep && matches!(config.mode, Mode::Create | Mode::AlwaysActive) {
            machine_plan = l.machines.sweep(&machine_columns, loaded, room);
            l.waiting = machine_plan.waiting;
        } else if sweep {
            let (now, idle) = (l.ticks, config.idle_minutes * 60 * 20);
            l.machines.age_work(&mut l.work, now, idle);
            machine_plan =
                l.machines
                    .active_sweep(&machine_columns, &l.work, now, idle, loaded, room);
            l.waiting = machine_plan.waiting;
        }
        // Over the cap (it was lowered): let go of this level's last machine chunks.
        let over = config.excess(s.held_total());
        if over > 0 {
            let l = s.level(dim);
            let extra: Vec<[i32; 2]> = l.machines.held.iter().rev().take(over).copied().collect();
            for c in &extra {
                l.machines.held.remove(c);
            }
            machine_plan.hold.retain(|c| !extra.contains(c));
            machine_plan.release.extend(extra);
        }
        (admin_plan, machine_plan)
    });
    let Some((admin_plan, machine_plan)) = plans else {
        return;
    };
    // Holds first, so a chunk passing from one controller to the other is never let go.
    let holds = |p: &Plan| Plan {
        hold: p.hold.clone(),
        ..Plan::default()
    };
    let releases = |p: &Plan| Plan {
        release: p.release.clone(),
        ..Plan::default()
    };
    apply(host, level, machines, &holds(&machine_plan));
    apply(host, level, admin, &holds(&admin_plan));
    apply(host, level, admin, &releases(&admin_plan));
    apply(host, level, machines, &releases(&machine_plan));
    if sweep {
        report();
    }
}

/// Mode `create`: the held and waiting chunks to the log when they changed.
fn report() {
    let line = with_state(|s| {
        if !s.config.mode.holds_machines() {
            return None;
        }
        let now = (s.held_total(), s.waiting_total());
        if now == s.reported {
            return None;
        }
        s.reported = now;
        let factories: usize = s.levels.iter().map(|l| l.machines.factories).sum();
        Some(if s.config.mode == Mode::AlwaysActive {
            format!("chunkload holds {} machine chunks (uncapped)", now.0)
        } else if s.config.mode == Mode::Active {
            format!(
                "chunkload holds {} of max {} chunks of {factories} working factories, {} wait",
                now.0, s.config.max_chunks, now.1
            )
        } else {
            format!(
                "chunkload holds {} of max {} machine chunks, {} wait",
                now.0, s.config.max_chunks, now.1
            )
        })
    })
    .flatten();
    if let Some(line) = line {
        note!("{line}");
    }
}

/// Every open level's tickets in line with the mode (a mode or the selection changed).
fn reconcile_all(host: &mut dyn ServerHost) {
    let dims: Vec<(usize, String)> = (0..with_world(|w| w.dims.len()).unwrap_or(0))
        .filter_map(|d| super::world::level_id(d).map(|id| (d, id)))
        .collect();
    for (dim, dimension) in dims {
        if let Some(level) = host.level(&dimension) {
            reconcile(host, level, &dimension, dim, true);
        }
    }
}

// ---- validators ----

fn validate_admin(host: &mut dyn ServerHost, level: LevelRef, tickets: &mut dyn TicketValidation) {
    let dimension = level.dimension().id(&*host).map(str::to_owned);
    let keep: BTreeSet<[i32; 2]> = match (SNAPSHOT.read().ok().as_deref(), dimension) {
        (Some(Some((config, selection))), Some(dimension)) if config.mode == Mode::Admin => {
            selection
                .held_under(config.max_chunks)
                .into_iter()
                .filter(|spot| spot.dim == dimension)
                .map(|spot| spot.chunk)
                .collect()
        }
        _ => BTreeSet::new(),
    };
    keep_only(tickets, |c| keep.contains(&c));
}

fn validate_machines(_: &mut dyn ServerHost, _: LevelRef, tickets: &mut dyn TicketValidation) {
    let on = matches!(
        SNAPSHOT.read().ok().as_deref(),
        Some(Some((config, _))) if config.mode.holds_machines()
    );
    keep_only(tickets, |_| on);
}

fn keep_only(tickets: &mut dyn TicketValidation, keep: impl Fn([i32; 2]) -> bool) {
    let blocks: Vec<[i32; 3]> = tickets.block_tickets().keys().copied().collect();
    for pos in blocks {
        if !keep(chunk_of(pos)) {
            tickets.remove_block_tickets(pos);
        }
    }
    let entities: Vec<u128> = tickets.entity_tickets().keys().copied().collect();
    for uuid in entities {
        tickets.remove_entity_tickets(uuid);
    }
}

// ---- the subsystem ----

pub struct ChunkLoad;

impl Subsystem for ChunkLoad {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let admin: Arc<LoadingValidationCallback> = Arc::new(validate_admin);
        let machines: Arc<LoadingValidationCallback> = Arc::new(validate_machines);
        let _ = ADMIN.set(r.register_ticket_controller("chunkload_admin", Some(admin)));
        let _ = MACHINES.set(r.register_ticket_controller("chunkload_machines", Some(machines)));
        let _ = SHOW_PARTICLE.set(r.particle_key("minecraft:happy_villager"));
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        let (config, _, problems) = read_config(&host.instance_dir());
        for p in &problems {
            note!("{p}");
        }
        let world_dir = host.world_dir();
        let (selection, problems) = world_dir.as_deref().map(read_selection).unwrap_or_default();
        for p in &problems {
            note!("{p}");
        }
        note!(
            "chunkload mode {}, configured max {} (ignored in always-active), {} selected",
            config.mode.name(),
            config.max_chunks,
            selection.len()
        );
        let (seeds, problems) = world_dir
            .as_deref()
            .map(|world| read_list(world, SEED_FILE))
            .unwrap_or_default();
        for p in &problems {
            note!("{p}");
        }
        let state = State {
            seeds,
            config,
            selection,
            world_dir,
            levels: Vec::new(),
            shows: Vec::new(),
            reported: (0, 0),
        };
        state.publish();
        STATE.with_borrow_mut(|s| *s = Some(state));
    }

    fn world_closed(&self) {
        STATE.with_borrow_mut(|s| *s = None);
        if let Ok(mut s) = SNAPSHOT.write() {
            *s = None;
        }
    }

    fn probe_name(&self) -> &'static str {
        "chunkload"
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        let dim = lv.dim;
        let Some((ticks, first)) = with_state(|s| {
            let l = s.level(dim);
            l.ticks += 1;
            (l.ticks, !l.synced)
        }) else {
            return;
        };
        let sweep = ticks % SWEEP_EVERY == 0
            || (first && with_state(|s| s.config.mode == Mode::AlwaysActive).unwrap_or(false));
        if first || sweep {
            let dimension = lv.dimension.to_owned();
            reconcile(&mut *lv.host, lv.level, &dimension, dim, sweep);
        }
        if ticks % SHOW_EVERY == 0 {
            draw_shows(lv, ticks);
        }
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        for usage in [
            "create_chunkload info",
            "create_chunkload mode <mode:word>",
            "create_chunkload reload",
            "create_chunkload add",
            "create_chunkload add <from:column_pos>",
            "create_chunkload add <from:column_pos> <to:column_pos>",
            "create_chunkload remove",
            "create_chunkload remove <from:column_pos>",
            "create_chunkload remove <from:column_pos> <to:column_pos>",
            "create_chunkload remove_all",
            "create_chunkload list",
            "create_chunkload show",
        ] {
            commands.push(Command::op(usage, 2));
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, call: &mut CommandCall<'_>) -> Flow {
        let cmd = call.command;
        let sub = match cmd.literals.as_slice() {
            [root, sub] if root == "create_chunkload" => sub.as_str(),
            _ => return Flow::Continue,
        };
        let column = |name: &str| match cmd.argument(name) {
            Some(CommandArgumentValue::ColumnPos(p)) => Some(*p),
            _ => None,
        };
        let dimension = cmd.dimension.id(&*host).map(str::to_owned);
        let here = [
            cmd.position[0].floor() as i32,
            cmd.position[2].floor() as i32,
        ];
        let area = match (column("from"), column("to")) {
            (Some(a), Some(b)) => rules::rect(a, b),
            (Some(a), None) => rules::rect(a, a),
            _ => rules::rect(here, here),
        };
        let lines = if with_state(|_| ()).is_none() {
            vec!["Create's world is not open".to_owned()]
        } else {
            match (sub, dimension) {
                ("info", _) => info(),
                ("mode", _) => match cmd.argument("mode") {
                    Some(CommandArgumentValue::String(m)) => set_mode(host, m),
                    _ => vec![
                        "usage: create_chunkload mode <standard|admin|create|active|always-active>"
                            .into(),
                    ],
                },
                ("reload", _) => reload(host),
                ("add" | "remove", Some(dimension)) => match area {
                    Some(chunks) => change(host, &dimension, &chunks, sub == "add"),
                    None => vec![format!("At most {} chunks at a time", rules::MAX_RECT)],
                },
                ("remove_all", Some(dimension)) => remove_all(host, &dimension),
                ("list", Some(dimension)) => list(&dimension),
                ("show", Some(dimension)) => show(&dimension, here, cmd.position[1]),
                _ => vec!["The command's level is not open".to_owned()],
            }
        };
        for line in lines {
            let _ = host.commands().feedback(Text::literal(line), false);
        }
        Flow::Cancel
    }
}

// ---- commands ----

#[cfg(feature = "test-lab")]
pub(crate) fn lab_held() -> usize {
    with_state(|s| s.held_total()).unwrap_or(0)
}

fn info() -> Vec<String> {
    with_state(|s| {
        let mut lines = if s.config.mode==Mode::AlwaysActive {vec![format!("Chunk loading: mode always-active, holding {} chunks (uncapped), {} startup entries",s.held_total(),s.seeds.len())]}else{vec![format!(
            "Chunk loading: mode {}, holding {} of max {} chunks",
            s.config.mode.name(),
            s.held_total(),
            s.config.max_chunks
        )]};
        for (dim, l) in s.levels.iter().enumerate() {
            let held = l.admin_held.len() + l.machines.held.len();
            if held > 0 || l.waiting > 0 {
                let name = super::world::level_id(dim).unwrap_or_else(|| format!("level {dim}"));
                lines.push(format!("  {name}: {held} held, {} wait", l.waiting));
            }
        }
        if s.config.mode == Mode::Active {
            let factories: usize = s.levels.iter().map(|l| l.machines.factories).sum();
            lines.push(format!(
                "  {factories} working factories, let go after {} minutes without work",
                s.config.idle_minutes
            ));
        }
        if s.config.mode.holds_machines() && s.waiting_total() > 0 {
            lines.push(format!(
                "  {} machine chunks are over the cap (max_chunks in {FILE})",
                s.waiting_total()
            ));
        }
        lines.push(format!("  {} chunks selected", s.selection.len()));
        lines
    })
    .unwrap_or_default()
}

fn set_mode(host: &mut dyn ServerHost, name: &str) -> Vec<String> {
    let Some(mode) = Mode::parse(name) else {
        return vec!["Modes: standard, admin, create, active, always-active".into()];
    };
    let Some(config) = with_state(|s| {
        if mode != s.config.mode {
            for l in &mut s.levels {
                l.seeded = false;
            }
        }
        s.config.mode = mode;
        s.reported = (usize::MAX, usize::MAX);
        s.publish();
        s.config
    }) else {
        return Vec::new();
    };
    let mut lines = vec![format!("Chunk loading mode {}", mode.name())];
    if let Err(e) = write_config(&host.instance_dir(), config) {
        lines.push(format!(
            "{FILE} not written ({e}): the mode lasts until the restart"
        ));
    }
    note!("chunkload mode {} (command)", mode.name());
    reconcile_all(host);
    lines
}

fn reload(host: &mut dyn ServerHost) -> Vec<String> {
    let (config, _, mut lines) = read_config(&host.instance_dir());
    with_state(|s| {
        if config.mode == Mode::AlwaysActive {
            if let Some(world) = &s.world_dir {
                let (seeds, problems) = read_list(world, SEED_FILE);
                s.seeds = seeds;
                lines.extend(problems);
            }
        }
        for l in &mut s.levels {
            l.seeded = false;
        }
        s.config = config;
        s.publish();
    });
    reconcile_all(host);
    lines.push(format!(
        "{FILE} read: mode {}, configured max {} (ignored in always-active)",
        config.mode.name(),
        config.max_chunks
    ));
    lines
}

/// `add` or `remove` of `chunks` in `dimension`: the selection, its file, and the tickets.
fn change(
    host: &mut dyn ServerHost,
    dimension: &str,
    chunks: &[[i32; 2]],
    add: bool,
) -> Vec<String> {
    let Some((done, total, max, mode, world)) = with_state(|s| {
        let max = s.config.max_chunks;
        let mut done = 0;
        for &chunk in chunks {
            let spot = Spot {
                dim: dimension.to_owned(),
                chunk,
            };
            if add {
                if s.selection.contains(&spot) {
                    continue;
                }
                if s.selection.len() >= max {
                    break;
                }
                s.selection.insert(spot);
                done += 1;
            } else if s.selection.remove(&spot) {
                done += 1;
            }
        }
        s.publish();
        (
            done,
            s.selection.len(),
            max,
            s.config.mode,
            s.world_dir.clone(),
        )
    }) else {
        return Vec::new();
    };
    let mut lines = vec![if add {
        format!("Selected {done} chunk(s); {total} selected of max {max}")
    } else {
        format!("Unselected {done} chunk(s); {total} selected")
    }];
    if add && done < chunks.len() && total >= max {
        lines.push(format!("The cap is reached (max_chunks = {max} in {FILE})"));
    }
    if done > 0 {
        save(world.as_deref(), &mut lines);
    }
    if mode != Mode::Admin {
        lines.push(format!(
            "The selection is held only in mode admin; the mode is {}",
            mode.name()
        ));
    }
    reconcile_level(host, dimension);
    lines
}

fn remove_all(host: &mut dyn ServerHost, dimension: &str) -> Vec<String> {
    let Some((n, world)) = with_state(|s| {
        let n = s.selection.clear_dim(dimension);
        s.publish();
        (n, s.world_dir.clone())
    }) else {
        return Vec::new();
    };
    let mut lines = vec![format!("Unselected {n} chunk(s) of {dimension}")];
    if n > 0 {
        save(world.as_deref(), &mut lines);
    }
    reconcile_level(host, dimension);
    lines
}

fn save(world: Option<&Path>, lines: &mut Vec<String>) {
    let Some(world) = world else {
        lines.push("No world folder: the selection lasts until the restart".into());
        return;
    };
    let selection = with_state(|s| s.selection.clone()).unwrap_or_default();
    if let Err(e) = write_selection(world, &selection) {
        lines.push(format!(
            "{SELECTION_FILE} not written ({e}): the change lasts until the restart"
        ));
    }
}

fn reconcile_level(host: &mut dyn ServerHost, dimension: &str) {
    if let (Some(dim), Some(level)) = (level_index(dimension), host.level(dimension)) {
        reconcile(host, level, dimension, dim, false);
    }
}

fn list(dimension: &str) -> Vec<String> {
    with_state(|s| {
        let chunks: Vec<[i32; 2]> = s.selection.in_dim(dimension).collect();
        let held = level_index(dimension)
            .and_then(|d| s.levels.get(d))
            .map(|l| l.admin_held.clone())
            .unwrap_or_default();
        let mut lines = vec![format!("{} chunk(s) selected in {dimension}", chunks.len())];
        for c in chunks.iter().take(LIST_MAX) {
            lines.push(format!(
                "  chunk {} {} (blocks {}..{}, {}..{}){}",
                c[0],
                c[1],
                c[0] * 16,
                c[0] * 16 + 15,
                c[1] * 16,
                c[1] * 16 + 15,
                if held.contains(c) { "" } else { ", not held" }
            ));
        }
        if chunks.len() > LIST_MAX {
            lines.push(format!("  ... and {} more", chunks.len() - LIST_MAX));
        }
        lines
    })
    .unwrap_or_default()
}

fn show(dimension: &str, at: [i32; 2], y: f64) -> Vec<String> {
    let Some(dim) = level_index(dimension) else {
        return vec!["The command's level is not open".into()];
    };
    let center = [at[0] >> 4, at[1] >> 4];
    let n = with_state(|s| {
        let until = s.level(dim).ticks + SHOW_TICKS;
        s.shows.push(Show {
            dim,
            center,
            y,
            until,
        });
        shown_chunks(s, dim, dimension, center).len()
    })
    .unwrap_or(0);
    vec![format!(
        "Showing for {} s the borders of {n} selected or held chunk(s) within {SHOW_RADIUS} chunks",
        SHOW_TICKS / 20
    )]
}

/// The chunks `show` draws around `center`: selected or held in level `dim`.
fn shown_chunks(s: &State, dim: usize, dimension: &str, center: [i32; 2]) -> BTreeSet<[i32; 2]> {
    let near = |c: &[i32; 2]| {
        (c[0] - center[0]).abs() <= SHOW_RADIUS && (c[1] - center[1]).abs() <= SHOW_RADIUS
    };
    let mut out: BTreeSet<[i32; 2]> = s.selection.in_dim(dimension).filter(near).collect();
    if let Some(l) = s.levels.get(dim) {
        out.extend(
            l.admin_held
                .iter()
                .chain(&l.machines.held)
                .filter(|c| near(c)),
        );
    }
    out
}

fn draw_shows(lv: &mut ServerLevel<'_>, ticks: u64) {
    let dim = lv.dim;
    let dimension = lv.dimension.to_owned();
    let Some(points) = with_state(|s| {
        s.shows.retain(|sh| sh.dim != dim || sh.until > ticks);
        let mut points = Vec::new();
        for sh in s.shows.iter().filter(|sh| sh.dim == dim) {
            for c in shown_chunks(s, dim, &dimension, sh.center) {
                border_points(c, sh.y, &mut points);
            }
        }
        points
    }) else {
        return;
    };
    let Some(&key) = SHOW_PARTICLE.get() else {
        return;
    };
    if !points.is_empty() {
        let options = ParticleOptions::simple(key);
        let _ =
            lv.level
                .send_particles_batch(&mut *lv.host, &options, None, &points, [0.0; 3], 0.0, 1);
    }
}

/// Points along the four edges of chunk `c`, every two blocks, at two heights from `y`.
fn border_points(c: [i32; 2], y: f64, out: &mut Vec<[f64; 3]>) {
    let (x0, z0) = (f64::from(c[0] * 16), f64::from(c[1] * 16));
    for h in [0.2, 1.7] {
        for i in 0..8 {
            let t = f64::from(i * 2);
            out.push([x0 + t, y + h, z0]);
            out.push([x0 + 16.0, y + h, z0 + t]);
            out.push([x0 + 16.0 - t, y + h, z0 + 16.0]);
            out.push([x0, y + h, z0 + 16.0 - t]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_config_is_written_with_the_defaults_and_a_mode_rewrites_it() {
        let instance = super::super::temp_dir::TempDir::new("create-chunkload");
        let (config, text, problems) = read_config(instance.path());
        assert_eq!(config, Config::default());
        assert_eq!(text, rules::DEFAULT_FILE);
        assert!(problems.is_empty(), "{problems:?}");
        let file = instance.path().join("sunrise-mod-data/create").join(FILE);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), rules::DEFAULT_FILE);
        let changed = Config {
            mode: Mode::Create,
            max_chunks: 9,
            ..Config::default()
        };
        write_config(instance.path(), changed).unwrap();
        let (back, text, problems) = read_config(instance.path());
        assert_eq!(back, changed);
        assert!(problems.is_empty());
        assert!(text.contains("pause-when-empty-seconds"), "comments kept");
    }

    #[test]
    fn the_selection_survives_a_restart_through_its_file() {
        let world = super::super::temp_dir::TempDir::new("create-chunkload-world");
        assert_eq!(
            read_selection(world.path()),
            (Selection::default(), Vec::new())
        );
        let mut sel = Selection::default();
        sel.insert(Spot {
            dim: "minecraft:overworld".into(),
            chunk: [-7, 12],
        });
        write_selection(world.path(), &sel).unwrap();
        // Written again over the old one.
        sel.insert(Spot {
            dim: "minecraft:the_end".into(),
            chunk: [0, 1],
        });
        write_selection(world.path(), &sel).unwrap();
        assert_eq!(read_selection(world.path()), (sel, Vec::new()));
        assert!(!world.path().join("create/chunkload.txt.tmp").exists());
    }

    #[test]
    fn a_chunk_border_is_drawn_around_the_chunk() {
        let mut pts = Vec::new();
        border_points([1, -1], 64.0, &mut pts);
        assert_eq!(pts.len(), 64);
        assert!(
            pts.iter()
                .all(|p| (16.0..=32.0).contains(&p[0]) && (-16.0..=0.0).contains(&p[2]))
        );
        assert!(
            pts.iter()
                .all(|p| p[0] == 16.0 || p[0] == 32.0 || p[2] == -16.0 || p[2] == 0.0)
        );
    }

    #[test]
    fn a_ticket_owner_is_the_chunks_corner() {
        assert_eq!(owner([-2, 3]), TicketOwner::Block([-32, 0, 48]));
        assert_eq!(chunk_of([-32, 0, 48]), [-2, 3]);
        assert_eq!(chunk_of([-1, 70, 15]), [-1, 0]);
    }
}
