//! Chunk loading modes (`docs/create-port/chunkload.md`): which chunks the server keeps working
//! with no player near. The rules only: the config and selection files' text, the cap, and what
//! a level's sweep holds and lets go. The glue holds the chunk tickets and writes the files.

use std::collections::{BTreeSet, HashMap};

/// Which chunks are kept working without players.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Only chunks near players work (the game's own streaming).
    #[default]
    Standard,
    /// The chunks the admin selected work always.
    Admin,
    /// Every chunk holding a Create machine works always.
    Create,
    /// All discovered machine chunks, including startup seeds, without a cap or idle timeout.
    AlwaysActive,
    /// SIM-S3 (CHUNKLOAD-02): a factory works while it works. A group of touching machine chunks is
    /// held whole while any of its chunks did work in the last `idle_minutes`, and let go after.
    Active,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "standard" => Some(Mode::Standard),
            "admin" => Some(Mode::Admin),
            "create" => Some(Mode::Create),
            "always-active" => Some(Mode::AlwaysActive),
            "active" => Some(Mode::Active),
            _ => None,
        }
    }

    pub fn holds_machines(self) -> bool {
        matches!(self, Self::Create | Self::Active | Self::AlwaysActive)
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Standard => "standard",
            Mode::Admin => "admin",
            Mode::Create => "create",
            Mode::AlwaysActive => "always-active",
            Mode::Active => "active",
        }
    }
}

/// The cap when the file names none: chunks held at once over the whole world.
pub const DEFAULT_MAX_CHUNKS: usize = 64;
/// The largest cap a file may set.
pub const MAX_MAX_CHUNKS: usize = 4096;
/// Mode `active`: minutes without work after which a factory is let go, when the file names none.
pub const DEFAULT_IDLE_MINUTES: u64 = 10;
/// The longest idle time a file may set: a day.
pub const MAX_IDLE_MINUTES: u64 = 1440;
/// Chunks one `add` or `remove` of a rectangle may name.
pub const MAX_RECT: usize = 256;

/// `chunkload.cfg` as written when there is none.
pub const DEFAULT_FILE: &str = "\
# Create: which chunks keep working with no player near (docs/create-port/chunkload.md).
# mode: standard (only near players), admin (chunks selected with /create_chunkload add),
#       create (every chunk with a Create machine, capped),
#       always-active (uncapped, optional world/create/always-active.txt startup list),
#       active (every factory that works: held whole while it works, let go after idle_minutes).
# A dedicated server with an older core also needs pause-when-empty-seconds=0 in server.properties.
mode = standard
# Chunks held at once over the whole world, all dimensions together.
max_chunks = 64
# Mode active: minutes a factory may stand without work before it is let go.
idle_minutes = 10
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub mode: Mode,
    pub max_chunks: usize,
    pub idle_minutes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Standard,
            max_chunks: DEFAULT_MAX_CHUNKS,
            idle_minutes: DEFAULT_IDLE_MINUTES,
        }
    }
}

/// A line of a file that was skipped, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub line: usize,
    pub why: &'static str,
}

/// The text before a `#`, trimmed.
fn content(line: &str) -> &str {
    line.split('#').next().unwrap_or("").trim()
}

impl Config {
    pub fn machine_room(self, held: usize, candidates: usize) -> usize {
        if self.mode == Mode::AlwaysActive {
            candidates
        } else {
            self.max_chunks.saturating_sub(held)
        }
    }

    pub fn excess(self, held: usize) -> usize {
        if self.mode == Mode::AlwaysActive {
            0
        } else {
            held.saturating_sub(self.max_chunks)
        }
    }

    /// The config in `text`; a bad line is skipped and keeps the default.
    pub fn parse(text: &str) -> (Config, Vec<Bad>) {
        let mut config = Config::default();
        let mut bad = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line_no = i + 1;
            let line = content(line);
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bad.push(Bad {
                    line: line_no,
                    why: "not key = value",
                });
                continue;
            };
            match key.trim() {
                "mode" => match Mode::parse(value) {
                    Some(m) => config.mode = m,
                    None => bad.push(Bad {
                        line: line_no,
                        why: "mode is standard, admin, create, always-active or active",
                    }),
                },
                "max_chunks" => match value.trim().parse::<usize>() {
                    Ok(n) if n <= MAX_MAX_CHUNKS => config.max_chunks = n,
                    _ => bad.push(Bad {
                        line: line_no,
                        why: "max_chunks is a number from 0 to 4096",
                    }),
                },
                "idle_minutes" => match value.trim().parse::<u64>() {
                    Ok(n) if (1..=MAX_IDLE_MINUTES).contains(&n) => config.idle_minutes = n,
                    _ => bad.push(Bad {
                        line: line_no,
                        why: "idle_minutes is a number from 1 to 1440",
                    }),
                },
                _ => bad.push(Bad {
                    line: line_no,
                    why: "unknown key",
                }),
            }
        }
        (config, bad)
    }

    /// `text` with its `mode` and `max_chunks` lines set to this config's, comments and other
    /// lines kept; a key the text lacks is appended.
    pub fn rewrite(&self, text: &str) -> String {
        let mut out = String::new();
        let (mut mode_done, mut max_done) = (false, false);
        for line in text.lines() {
            let key = content(line).split_once('=').map(|(k, _)| k.trim());
            match key {
                Some("mode") if !mode_done => {
                    out.push_str(&format!("mode = {}\n", self.mode.name()));
                    mode_done = true;
                }
                Some("max_chunks") if !max_done => {
                    out.push_str(&format!("max_chunks = {}\n", self.max_chunks));
                    max_done = true;
                }
                Some("mode") | Some("max_chunks") => {}
                _ => {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        if !mode_done {
            out.push_str(&format!("mode = {}\n", self.mode.name()));
        }
        if !max_done {
            out.push_str(&format!("max_chunks = {}\n", self.max_chunks));
        }
        out
    }
}

/// A chunk of a level: the level's id and the chunk's position.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Spot {
    pub dim: String,
    pub chunk: [i32; 2],
}

/// The chunks the admin selected, in every level. Kept in every mode; held only in `admin`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    spots: BTreeSet<Spot>,
}

impl Selection {
    /// `chunkload.txt`: a line per chunk, `<level id> <x> <z>`.
    pub fn parse(text: &str) -> (Selection, Vec<Bad>) {
        let mut sel = Selection::default();
        let mut bad = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = content(line);
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            let spot = match parts.as_slice() {
                [dim, x, z] if dim.contains(':') => match (x.parse(), z.parse()) {
                    (Ok(x), Ok(z)) => Some(Spot {
                        dim: (*dim).to_owned(),
                        chunk: [x, z],
                    }),
                    _ => None,
                },
                _ => None,
            };
            match spot {
                Some(s) => {
                    sel.spots.insert(s);
                }
                None => bad.push(Bad {
                    line: i + 1,
                    why: "not <level id> <chunk x> <chunk z>",
                }),
            }
        }
        (sel, bad)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# Create: chunks kept working in mode admin (<level> <chunk x> <chunk z>)\n",
        );
        for s in &self.spots {
            out.push_str(&format!("{} {} {}\n", s.dim, s.chunk[0], s.chunk[1]));
        }
        out
    }

    pub fn contains(&self, spot: &Spot) -> bool {
        self.spots.contains(spot)
    }

    pub fn insert(&mut self, spot: Spot) -> bool {
        self.spots.insert(spot)
    }

    pub fn remove(&mut self, spot: &Spot) -> bool {
        self.spots.remove(spot)
    }

    pub fn len(&self) -> usize {
        self.spots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spots.is_empty()
    }

    /// The selected chunks of level `dim`, in order.
    pub fn in_dim<'a>(&'a self, dim: &'a str) -> impl Iterator<Item = [i32; 2]> + 'a {
        self.spots
            .iter()
            .filter(move |s| s.dim == dim)
            .map(|s| s.chunk)
    }

    /// Takes level `dim`'s chunks out; how many there were.
    pub fn clear_dim(&mut self, dim: &str) -> usize {
        let before = self.spots.len();
        self.spots.retain(|s| s.dim != dim);
        before - self.spots.len()
    }

    /// The chunks held under a cap of `max`: the first `max` in order (level id, x, z).
    pub fn held_under(&self, max: usize) -> BTreeSet<&Spot> {
        self.spots.iter().take(max).collect()
    }
}

/// The chunks of the rectangle between blocks `from` and `to` (x, z, either corner), as
/// `/forceload add` takes them; `None` when it holds more than [`MAX_RECT`].
pub fn rect(from: [i32; 2], to: [i32; 2]) -> Option<Vec<[i32; 2]>> {
    let (x0, x1) = (from[0].min(to[0]) >> 4, from[0].max(to[0]) >> 4);
    let (z0, z1) = (from[1].min(to[1]) >> 4, from[1].max(to[1]) >> 4);
    let n = (i64::from(x1) - i64::from(x0) + 1) * (i64::from(z1) - i64::from(z0) + 1);
    if n > MAX_RECT as i64 {
        return None;
    }
    let mut out = Vec::with_capacity(n as usize);
    for x in x0..=x1 {
        for z in z0..=z1 {
            out.push([x, z]);
        }
    }
    Some(out)
}

/// What a level's sweep does to its tickets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub hold: Vec<[i32; 2]>,
    pub release: Vec<[i32; 2]>,
    /// Chunks that want holding but are over the cap.
    pub waiting: usize,
}

/// One level's machine chunks in mode `create`: what it holds, and the loaded chunks seen
/// without machines once (released when they are still empty at the next sweep).
#[derive(Clone, Debug, Default)]
pub struct Keeper {
    pub held: BTreeSet<[i32; 2]>,
    empty_once: BTreeSet<[i32; 2]>,
    /// Mode `active`: the working factories (groups of touching machine chunks) at the last sweep.
    pub factories: usize,
}

impl Keeper {
    /// The sweep: `machines` are the loaded chunks with a Create machine, `loaded` says
    /// whether a chunk is loaded, `room` is how many more chunks the cap allows over the whole
    /// world. The plan is applied to `held` already.
    pub fn sweep(
        &mut self,
        machines: &BTreeSet<[i32; 2]>,
        loaded: impl Fn([i32; 2]) -> bool,
        room: usize,
    ) -> Plan {
        let mut plan = Plan::default();
        // Held chunks whose machines went: let go after two empty sweeps in a row.
        let mut empty_now = BTreeSet::new();
        for &c in &self.held {
            if machines.contains(&c) || !loaded(c) {
                continue;
            }
            if self.empty_once.contains(&c) {
                plan.release.push(c);
            } else {
                empty_now.insert(c);
            }
        }
        self.empty_once = empty_now;
        for c in &plan.release {
            self.held.remove(c);
        }
        let room = room + plan.release.len();
        for &c in machines {
            if self.held.contains(&c) {
                continue;
            }
            if plan.hold.len() < room {
                plan.hold.push(c);
            } else {
                plan.waiting += 1;
            }
        }
        self.held.extend(plan.hold.iter().copied());
        plan
    }

    /// Mode `active`: the work record ([`Keeper::active_sweep`]'s `last_work`) before a sweep. A held
    /// chunk with no record (the world opened, the mode changed) counts as working `now`: a factory
    /// held before a restart has a full idle time to show it works. A held chunk's record is kept
    /// however old, so an idle factory is let go; other records older than `idle` are dropped.
    pub fn age_work(&self, work: &mut HashMap<[i32; 2], u64>, now: u64, idle: u64) {
        for &c in &self.held {
            work.entry(c).or_insert(now);
        }
        work.retain(|c, t| now.saturating_sub(*t) < idle || self.held.contains(c));
    }

    /// Mode `active`: holds whole factories while they work. A factory is a group of machine
    /// chunks touching at a side or corner, joined by the held chunks not loaded yet (a group
    /// held before a restart stays one). It works when one of its chunks did work
    /// (`last_work`: the tick its saved state last changed) less than `idle` ticks before `now`;
    /// then every chunk of it is held, groups already partly held first, while `room` lasts.
    /// A group that has not worked for `idle` ticks is let go, except its chunks still loading.
    /// A held chunk whose machines went is let go after two sweeps, as in [`Keeper::sweep`].
    /// Holding a factory loads the chunks around it: the next sweep finds the rest of it.
    pub fn active_sweep(
        &mut self,
        machines: &BTreeSet<[i32; 2]>,
        last_work: &HashMap<[i32; 2], u64>,
        now: u64,
        idle: u64,
        loaded: impl Fn([i32; 2]) -> bool,
        room: usize,
    ) -> Plan {
        let mut plan = Plan::default();
        let mut empty_now = BTreeSet::new();
        let mut loading = BTreeSet::new();
        for &c in &self.held {
            if machines.contains(&c) {
                continue;
            }
            if !loaded(c) {
                loading.insert(c);
            } else if self.empty_once.contains(&c) {
                plan.release.push(c);
            } else {
                empty_now.insert(c);
            }
        }
        self.empty_once = empty_now;
        for c in &plan.release {
            self.held.remove(c);
        }
        let nodes: BTreeSet<[i32; 2]> = machines.union(&loading).copied().collect();
        let works = |c: &[i32; 2]| {
            last_work
                .get(c)
                .is_some_and(|&t| now.saturating_sub(t) < idle)
        };
        let mut seen = BTreeSet::new();
        // (partly held, the group's chunks not held) of each working group.
        let mut want: Vec<(bool, Vec<[i32; 2]>)> = Vec::new();
        for &start in &nodes {
            if !seen.insert(start) {
                continue;
            }
            let mut group = vec![start];
            let mut i = 0;
            while i < group.len() {
                let [x, z] = group[i];
                i += 1;
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        let n = [x + dx, z + dz];
                        if nodes.contains(&n) && seen.insert(n) {
                            group.push(n);
                        }
                    }
                }
            }
            if group.iter().any(works) {
                let partly = group.iter().any(|c| self.held.contains(c));
                let mut free: Vec<_> = group
                    .into_iter()
                    .filter(|c| !self.held.contains(c))
                    .collect();
                free.sort_unstable();
                want.push((partly, free));
            } else {
                for c in group {
                    if self.held.contains(&c) && loaded(c) {
                        plan.release.push(c);
                        self.held.remove(&c);
                    }
                }
            }
        }
        self.factories = want.len();
        let room = room + plan.release.len();
        want.sort_by_key(|(partly, _)| !partly);
        for (_, free) in want {
            for c in free {
                if plan.hold.len() < room {
                    plan.hold.push(c);
                } else {
                    plan.waiting += 1;
                }
            }
        }
        self.held.extend(plan.hold.iter().copied());
        plan
    }

    /// Lets go of everything (another mode): what was held.
    pub fn drain(&mut self) -> Vec<[i32; 2]> {
        self.empty_once.clear();
        self.factories = 0;
        std::mem::take(&mut self.held).into_iter().collect()
    }
}

/// What a level holds in mode `admin`: its part of the selection under the cap, against what
/// it holds now.
pub fn admin_plan(want: &BTreeSet<[i32; 2]>, held: &mut BTreeSet<[i32; 2]>) -> Plan {
    let hold: Vec<_> = want.difference(held).copied().collect();
    let release: Vec<_> = held.difference(want).copied().collect();
    *held = want.clone();
    Plan {
        hold,
        release,
        waiting: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(cs: &[[i32; 2]]) -> BTreeSet<[i32; 2]> {
        cs.iter().copied().collect()
    }

    #[test]
    fn always_active_covers_all_machines_and_drops_stale_seeds() {
        let (config, errors) = Config::parse("mode = always-active\nmax_chunks = 1");
        assert!(errors.is_empty());
        assert_eq!(config.mode.name(), "always-active");
        assert!(config.mode.holds_machines());
        let mut keeper = Keeper::default();
        let mut cols: BTreeSet<_> = (0..4100).map(|x| [x, -2]).collect();
        let first = keeper.sweep(&cols, |_| false, config.machine_room(0, cols.len()));
        assert_eq!(config.excess(4100), 0);
        let capped = Config {
            mode: Mode::Create,
            ..config
        };
        assert_eq!(capped.machine_room(0, cols.len()), 1);
        assert_eq!(capped.excess(4100), 4099);
        assert_eq!((first.hold.len(), first.waiting), (4100, 0));
        cols.remove(&[0, -2]);
        assert!(
            keeper
                .sweep(&cols, |_| false, cols.len())
                .release
                .is_empty()
        );
        assert!(keeper.sweep(&cols, |_| true, cols.len()).release.is_empty());
        assert_eq!(keeper.sweep(&cols, |_| true, cols.len()).release, [[0, -2]]);
        assert_eq!(keeper.drain().len(), 4099);
    }

    #[test]
    fn the_default_file_reads_as_the_default_config() {
        assert_eq!(Config::parse(DEFAULT_FILE), (Config::default(), vec![]));
    }

    #[test]
    fn a_config_reads_its_keys_and_reports_bad_lines() {
        let (c, bad) =
            Config::parse("mode = create # all\nmax_chunks = 10\nmode = fast\nnoise\nx = 1\n");
        assert_eq!(
            c,
            Config {
                mode: Mode::Create,
                max_chunks: 10,
                idle_minutes: DEFAULT_IDLE_MINUTES,
            }
        );
        assert_eq!(bad.iter().map(|b| b.line).collect::<Vec<_>>(), [3, 4, 5]);
        let (c, bad) = Config::parse("max_chunks = 99999\n");
        assert_eq!(c.max_chunks, DEFAULT_MAX_CHUNKS);
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn a_rewrite_keeps_comments_and_changes_only_the_keys() {
        let c = Config {
            mode: Mode::Admin,
            max_chunks: 12,
            ..Config::default()
        };
        let text = c.rewrite(DEFAULT_FILE);
        assert_eq!(Config::parse(&text), (c, vec![]));
        assert!(text.starts_with("# Create: which chunks"));
        assert_eq!(text.lines().count(), DEFAULT_FILE.lines().count());
        let text = c.rewrite("# empty\n");
        assert_eq!(Config::parse(&text).0, c);
    }

    #[test]
    fn a_selection_survives_its_text() {
        let mut s = Selection::default();
        assert!(s.insert(Spot {
            dim: "minecraft:overworld".into(),
            chunk: [3, -4]
        }));
        assert!(s.insert(Spot {
            dim: "minecraft:the_nether".into(),
            chunk: [0, 0]
        }));
        assert!(!s.insert(Spot {
            dim: "minecraft:overworld".into(),
            chunk: [3, -4]
        }));
        let (back, bad) = Selection::parse(&s.to_text());
        assert!(bad.is_empty());
        assert_eq!(back, s);
        assert_eq!(
            back.in_dim("minecraft:overworld").collect::<Vec<_>>(),
            [[3, -4]]
        );
        let (_, bad) = Selection::parse("overworld 1 2\nminecraft:overworld x 2\n");
        assert_eq!(bad.len(), 2);
    }

    #[test]
    fn the_cap_holds_the_first_chunks_in_order() {
        let mut s = Selection::default();
        for x in 0..5 {
            s.insert(Spot {
                dim: "minecraft:overworld".into(),
                chunk: [x, 0],
            });
        }
        let held = s.held_under(3);
        assert_eq!(held.len(), 3);
        assert!(held.iter().all(|sp| sp.chunk[0] < 3));
    }

    #[test]
    fn a_rectangle_is_its_chunks_and_has_a_limit() {
        assert_eq!(rect([0, 0], [15, 15]), Some(vec![[0, 0]]));
        assert_eq!(rect([17, -1], [0, 0]).unwrap().len(), 4);
        assert!(rect([0, 0], [16 * 16 - 1, 16 * 16 - 1]).is_some());
        assert!(rect([0, 0], [16 * 16, 16 * 16 - 1]).is_none());
        assert!(rect([i32::MIN, i32::MIN], [i32::MAX, i32::MAX]).is_none());
    }

    #[test]
    fn a_keeper_holds_machine_chunks_up_to_the_room() {
        let mut k = Keeper::default();
        let plan = k.sweep(&set(&[[0, 0], [1, 0], [2, 0]]), |_| true, 2);
        assert_eq!(plan.hold, [[0, 0], [1, 0]]);
        assert_eq!(plan.waiting, 1);
        // Nothing changed: nothing to do, the third still waits.
        let plan = k.sweep(&set(&[[0, 0], [1, 0], [2, 0]]), |_| true, 0);
        assert!(plan.hold.is_empty() && plan.release.is_empty());
        assert_eq!(plan.waiting, 1);
    }

    #[test]
    fn a_keeper_lets_go_after_two_empty_sweeps_and_keeps_unloaded_chunks() {
        let mut k = Keeper::default();
        k.sweep(&set(&[[0, 0], [5, 5]]), |_| true, 10);
        // [0,0] lost its machines; [5,5] is not loaded (its entities not counted yet).
        let loaded = |c: [i32; 2]| c != [5, 5];
        let plan = k.sweep(&set(&[]), loaded, 8);
        assert!(plan.release.is_empty(), "one empty sweep is not enough");
        let plan = k.sweep(&set(&[]), loaded, 8);
        assert_eq!(plan.release, [[0, 0]]);
        assert_eq!(k.held, set(&[[5, 5]]));
    }

    #[test]
    fn a_machine_back_before_the_second_sweep_keeps_the_chunk() {
        let mut k = Keeper::default();
        k.sweep(&set(&[[0, 0]]), |_| true, 10);
        k.sweep(&set(&[]), |_| true, 9);
        let plan = k.sweep(&set(&[[0, 0]]), |_| true, 9);
        assert_eq!(plan, Plan::default());
        let plan = k.sweep(&set(&[]), |_| true, 9);
        assert!(plan.release.is_empty(), "the empty count started again");
    }

    #[test]
    fn a_released_chunk_makes_room_in_the_same_sweep() {
        let mut k = Keeper::default();
        k.sweep(&set(&[[0, 0]]), |_| true, 1);
        k.sweep(&set(&[[1, 0]]), |_| true, 0);
        let plan = k.sweep(&set(&[[1, 0]]), |_| true, 0);
        assert_eq!(plan.release, [[0, 0]]);
        assert_eq!(plan.hold, [[1, 0]]);
        assert_eq!(k.drain(), [[1, 0]]);
        assert!(k.held.is_empty());
    }

    #[test]
    fn an_admin_plan_moves_held_to_wanted() {
        let mut held = set(&[[0, 0], [1, 1]]);
        let plan = admin_plan(&set(&[[1, 1], [2, 2]]), &mut held);
        assert_eq!(plan.hold, [[2, 2]]);
        assert_eq!(plan.release, [[0, 0]]);
        assert_eq!(held, set(&[[1, 1], [2, 2]]));
    }

    #[test]
    fn a_working_group_is_held_whole_including_chunks_that_did_no_work_themselves() {
        let mut k = Keeper::default();
        // Two groups far apart (no diagonal contact); only the left group works.
        let machines = set(&[[0, 0], [1, 0], [10, 10], [11, 10]]);
        let mut last_work = HashMap::new();
        last_work.insert([0, 0], 100); // [0, 0] works; [1, 0] does no work itself
        let plan = k.active_sweep(&machines, &last_work, 100, 50, |_| true, 10);
        // The whole working group is held, including the chunk that did no work.
        assert_eq!(plan.hold, vec![[0, 0], [1, 0]]);
        assert_eq!(k.factories, 1);
    }

    #[test]
    fn diagonal_touch_joins_groups() {
        let mut k = Keeper::default();
        // [0, 0] and [1, 1] touch only along a diagonal, so they form one group.
        let machines = set(&[[0, 0], [1, 1]]);
        let mut last_work = HashMap::new();
        last_work.insert([0, 0], 100);
        let plan = k.active_sweep(&machines, &last_work, 100, 50, |_| true, 10);
        assert_eq!(plan.hold, vec![[0, 0], [1, 1]]);
        assert_eq!(k.factories, 1);
    }

    #[test]
    fn a_held_group_is_released_when_every_chunk_is_idle_but_an_unloaded_chunk_is_kept() {
        let mut k = Keeper::default();
        k.held.insert([0, 0]);
        k.held.insert([1, 0]);
        k.held.insert([2, 0]);
        let machines = set(&[[0, 0], [1, 0]]);
        let mut last_work = HashMap::new();
        last_work.insert([0, 0], 0); // now - 0 >= idle, so the group is idle
        last_work.insert([1, 0], 0);
        // [2, 0] is held but not loaded, so it is kept.
        let plan = k.active_sweep(&machines, &last_work, 100, 50, |c| c != [2, 0], 10);
        assert_eq!(plan.release, vec![[0, 0], [1, 0]]);
        assert!(k.held.contains(&[2, 0]));
        assert_eq!(k.factories, 0);
    }

    #[test]
    fn a_partly_held_group_gets_room_before_a_new_group_and_waiting_counts_the_rest() {
        let mut k = Keeper::default();
        // New group at low coords (visited first), partly-held group at high coords.
        let machines = set(&[[0, 0], [1, 0], [10, 10], [11, 10], [12, 10]]);
        k.held.insert([10, 10]);
        let mut last_work = HashMap::new();
        last_work.insert([0, 0], 100);
        last_work.insert([10, 10], 100);
        let plan = k.active_sweep(&machines, &last_work, 100, 50, |_| true, 2);
        // The partly-held group is sorted first and its two free chunks take all
        // the room; the new group's two chunks end up waiting.
        assert_eq!(plan.hold, vec![[11, 10], [12, 10]]);
        assert_eq!(plan.waiting, 2);
        assert_eq!(k.factories, 2);
    }

    #[test]
    fn a_held_chunk_with_no_machines_and_loaded_is_released_on_the_second_sweep_not_the_first() {
        let mut k = Keeper::default();
        k.held.insert([0, 0]);
        let machines = set(&[]);
        let last_work = HashMap::new();
        // First sweep: only marked empty, not released yet.
        let first = k.active_sweep(&machines, &last_work, 100, 50, |_| true, 10);
        assert!(first.release.is_empty());
        assert!(k.held.contains(&[0, 0]));
        // Second sweep: now released.
        let second = k.active_sweep(&machines, &last_work, 100, 50, |_| true, 10);
        assert_eq!(second.release, vec![[0, 0]]);
        assert!(k.held.is_empty());
    }

    #[test]
    fn a_held_idle_factory_is_let_go_after_its_idle_time_and_a_restart_gets_one() {
        let mut k = Keeper::default();
        let machines = set(&[[0, 0], [1, 0]]);
        let mut work = HashMap::new();
        // Held before a restart: no record yet, so a full idle time from the first sweep.
        k.held.extend([[0, 0], [1, 0]]);
        for now in [100, 120, 140] {
            k.age_work(&mut work, now, 50);
            let plan = k.active_sweep(&machines, &work, now, 50, |_| true, 10);
            assert!(plan.release.is_empty(), "at {now}");
        }
        // No work since 100: let go at 150, the records of its chunks dropped after.
        k.age_work(&mut work, 150, 50);
        let plan = k.active_sweep(&machines, &work, 150, 50, |_| true, 10);
        assert_eq!(plan.release, vec![[0, 0], [1, 0]]);
        assert_eq!(k.factories, 0);
        k.age_work(&mut work, 170, 50);
        assert!(work.is_empty());
        // A chunk that works brings it back whole.
        work.insert([1, 0], 170);
        let plan = k.active_sweep(&machines, &work, 170, 50, |_| true, 10);
        assert_eq!(plan.hold, vec![[0, 0], [1, 0]]);
    }

    #[test]
    fn mode_active_and_its_idle_time_read_from_the_file() {
        let (c, bad) = Config::parse(
            "mode = active\nidle_minutes = 3\nidle_minutes = 0\nidle_minutes = 2000\n",
        );
        assert_eq!(c.mode, Mode::Active);
        assert_eq!(c.idle_minutes, 3);
        assert_eq!(bad.iter().map(|b| b.line).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(Mode::parse(Mode::Active.name()), Some(Mode::Active));
        assert_eq!(
            Config::parse("mode = standard\n").0.idle_minutes,
            DEFAULT_IDLE_MINUTES
        );
    }
}
