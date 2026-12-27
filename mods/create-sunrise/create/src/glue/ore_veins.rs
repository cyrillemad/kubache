//! Create Ore Excavation's hidden ore veins (tom5454, MIT): the rules are
//! `create_engine::ore_veins`'; here are the world's seed and biomes, what each chunk keeps,
//! the server's settings, the vein finder and the `/coe` commands.
//!
//! - A chunk's vein is a function of the seed: the first time it is asked for a loaded chunk
//!   it is drawn and kept in the chunk's own attachment `<NS>:ore_vein` (the original's
//!   `ore_data`), with what drills took from it, written at once on each change. The addon's
//!   data stays apart from Create's columns, so turning it off leaves them clean. Chunks that are
//!   not loaded are never loaded to answer: their vein is drawn again from the seed, as the
//!   finder and `locate` do.
//! - Biomes come from the level's generator (`find_closest_biome` at one sample, radius 0),
//!   which neither loads nor generates chunks and answers the same for loaded and unloaded
//!   chunks.
//! - Settings: `ore_veins.cfg` in the mod's data folder (`sunrise-mod-data/create/`), written
//!   with the defaults when missing, read when the world opens and on `/coe reload`. Veins never
//!   run out unless `default_infinite = false`.
//! - The drill asks `vein_at` and takes what a cycle uses with `extract`.
//! - The vein types are the server's `<NS>:vein` recipes (`recipe/ore_vein_type/*.json`) once
//!   that recipe type loads; until then, and when a data pack leaves none, the 15 of the
//!   addon's own data, built in (`rules::builtin`).

use super::data_dir::{DataDir, Leaf};
use super::server::ServerLevel;
use super::subsystem::{CommandCall, Subsystem};
use crate::platform::serde_json::Value;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, BiomeSearch, Command,
    CommandArgumentValue, Compound, Flow, Holder, HostSide, InteractionResult, ItemPart, LevelRef,
    Registrar, RegistrationContext, ServerHost, Tag, Text, UseItemEvent,
};
use create_engine::ore_veins::{
    self as rules, Biomes, Build, Config, Finding, Finite, Left, OreData, Placement, VeinTable,
    VeinType,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::RwLock;

/// The addon's namespace: its vein ids, items and translation keys are in it.
pub(crate) const NS: &str = "createoreexcavation";
/// The chunk attachment, in `NS` (the original's `ore_data`).
const ATTACHMENT: &str = "createoreexcavation:ore_vein";
/// The issued attachment key, once the mod has registered.
static KEY: RwLock<Option<AttachmentKey<Compound>>> = RwLock::new(None);
/// The settings file in the mod's data folder, and the most of it that is read.
const FILE: &str = "ore_veins.cfg";
const MAX_FILE: u64 = 16 * 1024;
/// The recipe type of the vein types.
const VEIN_RECIPE: &str = "createoreexcavation:vein";
/// The vein types the server's data gave, when it gave any.
static FROM_DATA: RwLock<Option<Vec<VeinType>>> = RwLock::new(None);
/// How far `/coe locate` looks, in placement rings (the original's 100).
const LOCATE_RINGS: i32 = 100;

/// A line for the server's console and Create's debug log.
macro_rules! note {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        eprintln!("[create] {line}");
        crate::create_log!("[create] {line}");
    }};
}

/// The vein finder's item id.
const FINDER: &str = "createoreexcavation:vein_finder";

/// The vein finder (`OreVeinFinderItem`).
struct FinderItem;

#[crate::platform::sunrise_part]
impl ItemPart for FinderItem {
    /// `OreVeinFinderItem.use`: on the server, what the finder finds around its holder, told to
    /// them, then the item's cooldown.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let at = player.entity().position(&*host)?;
        let pos = at.map(|c| c.floor() as i32);
        let dimension = player.dimension(&*host)?.to_string();
        let lines = {
            let mut lv = ServerLevel::new(host, &dimension)?;
            let f = run_finder(&mut lv, pos)?;
            with_state(|s| finding_lines(&s.table, &f)).unwrap_or_default()
        };
        for line in lines {
            let _ = player.tell(host, line);
        }
        let cooldown = with_state(|s| s.config.finder_cooldown).unwrap_or(100);
        player.set_item_cooldown(host, FINDER, cooldown);
        Some(InteractionResult::Success)
    }
}

struct State {
    table: VeinTable,
    config: Config,
    /// What each loaded chunk keeps (its attachment as read or last written), by level index and
    /// chunk; a loaded chunk not here holds no attachment.
    kept: HashMap<(usize, [i32; 2]), OreData>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

// ---- vein types ----

/// One `<NS>:vein` recipe as a vein type (`VeinRecipe`'s serializer); None for one that does not
/// read.
fn vein_type(id: &str, json: &Value) -> Option<VeinType> {
    let tag = |key: &str| {
        json.get(key)
            .and_then(Value::as_str)
            .map(|t| t.trim_start_matches('#').to_owned())
    };
    let name: Value = crate::platform::serde_json::from_str(json["name"].as_str()?).ok()?;
    let finite = match json
        .get("finite")
        .and_then(Value::as_str)
        .unwrap_or("default")
    {
        "default" => Finite::Default,
        "always" => Finite::Always,
        "never" => Finite::Never,
        _ => return None,
    };
    let int = |v: &Value| v.as_i64().and_then(|v| i32::try_from(v).ok());
    let placement = &json["placement"];
    let placement = Placement {
        spacing: int(&placement["spacing"])?,
        separation: int(&placement["separation"])?,
        salt: int(&placement["salt"])?,
    };
    if placement.spacing <= placement.separation || placement.separation < 0 {
        return None;
    }
    let icon = &json["icon"];
    Some(VeinType {
        id: id.to_owned(),
        name_key: name["translate"].as_str()?.to_owned(),
        priority: json.get("priority").map_or(Some(0), int)?,
        whitelist: tag("biomeWhitelist"),
        blacklist: tag("biomeBlacklist"),
        finite,
        amount_min: json["amountMultiplierMin"].as_f64()? as f32,
        amount_max: json["amountMultiplierMax"].as_f64()? as f32,
        placement,
        icon: (
            icon["id"].as_str()?.to_owned(),
            icon.get("count").map_or(Some(1), |c| c.as_u64())? as u32,
        ),
    })
}

/// The vein types in use: the server's data, else the built-in 15.
fn vein_table() -> VeinTable {
    let data = FROM_DATA.read().ok().and_then(|d| d.clone());
    VeinTable::new(data.unwrap_or_else(|| rules::builtin(NS)))
}

// ---- what a chunk keeps ----

fn encode(d: &OreData) -> Compound {
    let mut c = Compound::new();
    if let Some(v) = &d.vein {
        c.insert("vein".into(), Tag::String(v.as_str().into()));
    }
    c.insert("random".into(), Tag::Float(d.random_mul.to_bits()));
    c.insert(
        "extracted".into(),
        Tag::Long(d.extracted.min(i64::MAX as u64) as i64),
    );
    c
}

fn decode(c: &Compound) -> OreData {
    OreData {
        vein: match c.get(&"vein".into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        },
        random_mul: match c.get(&"random".into()) {
            Some(Tag::Float(bits)) => f32::from_bits(*bits),
            _ => 0.0,
        },
        extracted: match c.get(&"extracted".into()) {
            Some(Tag::Long(n)) => (*n).max(0) as u64,
            _ => 0,
        },
    }
}

fn key() -> Option<AttachmentKey<Compound>> {
    KEY.read().ok().and_then(|k| k.clone())
}

/// Chunk `chunk`'s attachment, read from the game.
fn read_attachment(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<OreData> {
    let key = key()?;
    match key.get_existing(&mut *lv.host, Holder::Chunk(chunk), |d| d.map(decode)) {
        Ok(d) => d,
        Err(e) => {
            note!("ore vein of chunk {chunk:?} of {}: {e:?}", lv.dimension);
            None
        }
    }
}

/// Keeps `data` for chunk `chunk` and writes its attachment now (the game saves it with the
/// chunk).
fn keep(lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: OreData) {
    let dim = lv.dim;
    if let Some(key) = key()
        && let Err(e) = key.set(&mut *lv.host, Holder::Chunk(chunk), encode(&data))
    {
        note!(
            "writing the ore vein of chunk {chunk:?} of {}: {e:?}",
            lv.dimension
        );
    }
    with_state(|s| s.kept.insert((dim, chunk), data));
}

// ---- the level as the rules see it ----

/// The level's generator, asked for one biome sample at a time, remembered for one search.
struct LevelBiomes<'a> {
    host: &'a dyn ServerHost,
    level: LevelRef,
    seen: HashMap<([i32; 3], String), bool>,
}

impl<'a> LevelBiomes<'a> {
    fn new(host: &'a dyn ServerHost, level: LevelRef) -> Self {
        LevelBiomes {
            host,
            level,
            seen: HashMap::new(),
        }
    }
}

impl Biomes for LevelBiomes<'_> {
    fn in_tag(&mut self, pos: [i32; 3], tag: &str) -> bool {
        let key = (pos, tag.to_owned());
        if let Some(&b) = self.seen.get(&key) {
            return b;
        }
        super::probe::count("ore_veins.biome_samples", 1);
        // Radius 0 and a vertical step past the build height: the one cell at `pos`.
        let search = BiomeSearch::new(pos, 0, 1, 1 << 20);
        let found = self
            .level
            .find_closest_biome(self.host, &format!("#{tag}"), search)
            .is_some();
        self.seen.insert(key, found);
        found
    }
}

/// The level's seed and build range; None off a server or for a stale level.
fn level_facts(lv: &ServerLevel<'_>) -> Option<(i64, Build)> {
    let seed = lv.level.seed(&*lv.host)?;
    let build = lv
        .level
        .dimension_shape(&*lv.host)
        .map(|s| Build {
            min_y: s.min_y,
            height: s.height,
        })
        .unwrap_or(Build::OVERWORLD);
    Some((seed, build))
}

fn is_loaded(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> bool {
    lv.level
        .chunk_ref(&*lv.host, chunk)
        .is_some_and(|c| c.loaded(&*lv.host))
}

/// What loaded chunk `chunk` keeps, drawn and kept now if it was never asked. None for an
/// unloaded chunk, a closed world or a level with no seed.
fn kept(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<OreData> {
    if !is_loaded(lv, chunk) {
        return None;
    }
    let dim = lv.dim;
    if let Some(d) = with_state(|s| s.kept.get(&(dim, chunk)).cloned())? {
        return Some(d);
    }
    // A chunk whose load this subsystem was not told of yet: its attachment first.
    if let Some(d) = read_attachment(lv, chunk) {
        with_state(|s| s.kept.insert((dim, chunk), d.clone()));
        return Some(d);
    }
    let (seed, build) = level_facts(lv)?;
    let mut biomes = LevelBiomes::new(&*lv.host, lv.level);
    let data = with_state(|s| OreData::populate(&s.table, seed, chunk, build, &mut biomes))?;
    keep(lv, chunk, data.clone());
    Some(data)
}

// ---- for the drill ----

/// A chunk's vein as the drill sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Vein {
    /// The vein type's id (`createoreexcavation:ore_vein_type/iron`), as the drilling recipes
    /// name it.
    pub id: String,
    pub left: Left,
    /// Its name's translation key (`VeinRecipe.getName`).
    pub name_key: String,
}

/// The vein of loaded chunk `chunk` of `lv`, drawn the first time it is asked. None for no
/// vein (or an unloaded chunk, a closed world).
pub(crate) fn vein_at(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<Vein> {
    let data = kept(lv, chunk)?;
    let id = data.vein.clone()?;
    with_state(|s| {
        let t = s.table.get(s.table.index_of(&id)?);
        Some(Vein {
            left: data.left(t, &s.config),
            id: id.clone(),
            name_key: t.name_key.clone(),
        })
    })
    .flatten()
}

/// Takes `amount` drilling cycles from chunk `chunk`'s vein. False, and nothing taken, for no
/// vein or one that ran out: the cycle does not count.
pub(crate) fn extract(lv: &mut ServerLevel<'_>, chunk: [i32; 2], amount: u32) -> bool {
    let Some(mut data) = kept(lv, chunk) else {
        return false;
    };
    let taken = with_state(|s| data.extract(&s.table, &s.config, amount)).unwrap_or(false);
    if taken {
        keep(lv, chunk, data);
    }
    taken
}

// ---- searching ----

/// A chunk's vein by type index: what it keeps when loaded, else the seed's.
fn vein_index(lv: &mut ServerLevel<'_>, chunk: [i32; 2], seed: i64, build: Build) -> Option<usize> {
    if is_loaded(lv, chunk) {
        let id = kept(lv, chunk)?.vein?;
        return with_state(|s| s.table.index_of(&id)).flatten();
    }
    let mut biomes = LevelBiomes::new(&*lv.host, lv.level);
    with_state(|s| s.table.pick(seed, chunk, build, &mut biomes)).flatten()
}

/// What a loaded chunk keeps, for the searches: `Some(vein)` for a chunk kept here (every
/// loaded chunk with saved data, and those already asked), None to trust the seed.
fn known_vein(dim: usize, chunk: [i32; 2]) -> Option<Option<usize>> {
    with_state(|s| {
        s.kept
            .get(&(dim, chunk))
            .map(|d| d.vein.as_deref().and_then(|id| s.table.index_of(id)))
    })
    .flatten()
}

/// Runs the vein finder at block `pos` of `lv`.
fn run_finder(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Finding> {
    let (seed, build) = level_facts(lv)?;
    let (table, config) = with_state(|s| (s.table.clone(), s.config))?;
    let chunk = [pos[0] >> 4, pos[2] >> 4];
    let near = config.finder_near;
    // The chunks around: loaded ones keep what they are given, as the original's `getData`
    // does; unloaded ones are only drawn from the seed.
    let mut veins: HashMap<[i32; 2], Option<usize>> = HashMap::new();
    for x in -near..=near {
        for z in -near..=near {
            let c = [chunk[0] + x, chunk[1] + z];
            veins.insert(c, vein_index(lv, c, seed, build));
        }
    }
    let dim = lv.dim;
    let mut biomes = LevelBiomes::new(&*lv.host, lv.level);
    Some(rules::find(
        &table,
        &config,
        seed,
        [pos[0], pos[2]],
        build,
        &mut biomes,
        &mut |c, _| veins.get(&c).copied().flatten(),
        &mut |c| known_vein(dim, c),
    ))
}

/// The vein type's name, translated on the client.
fn vein_name(table: &VeinTable, i: usize) -> Text {
    Text::translate(table.get(i).name_key.clone(), vec![])
}

/// A line of the original's finder (`chat.coe.veinFinder.*`, from the addon's language files),
/// with its English text where those are missing.
fn finder_text(key: &str, english: &str, args: Vec<Text>) -> Text {
    Text::translate_with_fallback(format!("chat.coe.veinFinder.{key}"), english, args)
}

/// A line of `/coe` for its operator: `command.coe.<key>`, one of the port's own entries
/// (`lang::COE`, English and Russian). The addon has keys for `setvein`, `locate` and its
/// settings only.
fn say(key: &str, args: Vec<Text>) -> Text {
    super::lang::own(&format!("command.coe.{key}"), args)
}

/// Each argument as a literal.
fn lits<const N: usize>(args: [String; N]) -> Vec<Text> {
    args.into_iter().map(Text::literal).collect()
}

/// The finder's lines for its user, as the original's `detect` says them.
fn finding_lines(table: &VeinTable, f: &Finding) -> Vec<Text> {
    let nothing = || finder_text("nothing", "Nothing", vec![]);
    let here = f.here.map_or_else(nothing, |i| vein_name(table, i));
    let mut nearby = Text::literal("");
    if f.nearby.is_empty() {
        nearby = nearby.append(nothing());
    }
    for (n, &i) in f.nearby.iter().enumerate() {
        if n > 0 {
            nearby = nearby.append(Text::literal(", "));
        }
        nearby = nearby.append(vein_name(table, i));
    }
    let far = match f.far {
        Some((i, d)) => finder_text(
            "distance",
            "%s (~%s blocks away)",
            vec![vein_name(table, i), Text::literal(d.to_string())],
        ),
        None => nothing(),
    };
    vec![
        finder_text("info", "Vein Finder Result:", vec![]),
        finder_text(
            "pos",
            "At: %s, %s",
            vec![
                Text::literal(f.chunk[0].to_string()),
                Text::literal(f.chunk[1].to_string()),
            ],
        ),
        finder_text("found", "Found in Chunk: %s", vec![here]),
        finder_text("nearby", "Found nearby: %s", vec![nearby]),
        finder_text("far", "Found traces of: %s", vec![far]),
    ]
}

// ---- settings ----

/// What was wrong with the settings file.
enum Problem {
    /// A line that does not read, and why (English, from the engine's parser).
    BadLine { line: usize, why: String },
    /// The file could not be read at all.
    Unread(String),
}

impl Problem {
    /// The line for the server's console.
    fn english(&self) -> String {
        match self {
            Problem::BadLine { line, why } => format!("{FILE} line {line}: {why} (skipped)"),
            Problem::Unread(e) => format!("{FILE} not read ({e}): the defaults apply"),
        }
    }

    /// The line for `/coe reload`'s operator.
    fn text(&self) -> Text {
        match self {
            Problem::BadLine { line, why } => say(
                "reload.bad_line",
                lits([FILE.to_owned(), line.to_string(), why.clone()]),
            ),
            Problem::Unread(e) => say("reload.unread", lits([FILE.to_owned(), e.clone()])),
        }
    }
}

/// The settings in the data folder of `instance`, with each problem; the file is written with
/// the defaults when there is none.
fn read_config(instance: &Path) -> (Config, Vec<Problem>) {
    let text = (|| -> std::io::Result<Option<String>> {
        let dir = DataDir::open(instance, true)?;
        let leaf = Leaf::new(FILE)?;
        if dir.existing_name(leaf)?.is_none() {
            dir.write_new(leaf, Config::default().text().as_bytes())?;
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
        Ok(None) => (Config::default(), Vec::new()),
        Ok(Some(text)) => {
            let (config, bad) = Config::parse(&text);
            let lines = bad
                .iter()
                .map(|b| Problem::BadLine {
                    line: b.line,
                    why: b.why.clone(),
                })
                .collect();
            (config, lines)
        }
        Err(e) => (Config::default(), vec![Problem::Unread(e.to_string())]),
    }
}

/// The settings in force, for the console and `/coe reload`.
fn describe(config: &Config) -> Text {
    let veins = if config.default_infinite {
        say("reload.infinite", vec![])
    } else {
        say(
            "reload.finite",
            lits([config.finite_amount_base.to_string()]),
        )
    };
    let mut args = vec![veins];
    args.extend(lits([
        config.finder_near.to_string(),
        config.finder_far.to_string(),
        config.finder_cooldown.to_string(),
    ]));
    say("reload.settings", args)
}

// ---- the subsystem ----

pub struct OreVeins;

impl Subsystem for OreVeins {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // The vein recipe type and its serializer, which reads a file as its JSON (as Create's).
        r.register_recipe_type(VEIN_RECIPE);
        r.register_raw_recipe_serializer(VEIN_RECIPE, VEIN_RECIPE);
        let finder = r.item_key(FINDER);
        r.item_part(finder, FinderItem);
        let descriptor =
            AttachmentDescriptor::new(ATTACHMENT, Compound::new).serialize(AttachmentCodec {
                encode: |data, _| Ok(Some(data.clone())),
                decode: |data, _| Ok(data.clone()),
            });
        match r.register_attachment_type(descriptor) {
            Ok(k) => {
                if let Ok(mut slot) = KEY.write() {
                    *slot = Some(k);
                }
            }
            Err(e) => crate::create_log!("[create] the ore vein attachment was refused: {e:?}"),
        }
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        let (config, problems) = read_config(&host.instance_dir());
        for p in &problems {
            note!("{}", p.english());
        }
        note!("{}", host.text_string(&describe(&config)));
        let state = State {
            table: vein_table(),
            config,
            kept: HashMap::new(),
        };
        STATE.with_borrow_mut(|s| *s = Some(state));
    }

    fn tags_updated(&self, cx: &dyn crate::platform::ReloadContext) {
        let recipes = cx.recipes_of_type(VEIN_RECIPE);
        let mut types = Vec::new();
        for r in recipes.iter() {
            match vein_type(&r.id, &r.json) {
                Some(t) => types.push(t),
                None => note!("ore veins: recipe {} does not read; left out", r.id),
            }
        }
        note!(
            "ore veins: {}",
            if types.is_empty() {
                "no vein recipes in the data, the 15 built in are used".to_owned()
            } else {
                format!("{} vein types from the data", types.len())
            }
        );
        if let Ok(mut d) = FROM_DATA.write() {
            *d = (!types.is_empty()).then_some(types);
        }
        with_state(|s| s.table = vein_table());
    }

    fn world_closed(&self) {
        STATE.with_borrow_mut(|s| *s = None);
    }

    fn probe_name(&self) -> &'static str {
        "ore_veins"
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], _data: &Compound) {
        if with_state(|_| ()).is_none() {
            return;
        }
        if let Some(d) = read_attachment(lv, chunk) {
            let dim = lv.dim;
            with_state(|s| s.kept.insert((dim, chunk), d));
        }
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        with_state(|s| s.kept.remove(&(dim, chunk)));
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        for usage in [
            "coe info",
            "coe info <pos:block_pos>",
            "coe list",
            "coe setvein <pos:block_pos> <vein:word>",
            "coe setvein <pos:block_pos> <vein:word> <multiplier:number>",
            "coe removevein <pos:block_pos>",
            "coe locate <vein:word>",
            "coe find",
            "coe extract <pos:block_pos> <amount:integer>",
            "coe reload",
        ] {
            commands.push(Command::op(usage, 2));
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, call: &mut CommandCall<'_>) -> Flow {
        let cmd = call.command;
        let sub = match cmd.literals.as_slice() {
            [root, sub] if root == "coe" => sub.as_str(),
            _ => return Flow::Continue,
        };
        let here = [
            cmd.position[0].floor() as i32,
            cmd.position[1].floor() as i32,
            cmd.position[2].floor() as i32,
        ];
        let pos = match cmd.argument("pos") {
            Some(CommandArgumentValue::BlockPos(p)) => *p,
            _ => here,
        };
        let word = |name: &str| match cmd.argument(name) {
            Some(CommandArgumentValue::String(s)) => Some(s.clone()),
            _ => None,
        };
        let vein = word("vein");
        let dimension = cmd.dimension.id(&*host).map(str::to_owned);
        let lines: Vec<Text> = if with_state(|_| ()).is_none() {
            vec![say("world_closed", vec![])]
        } else if sub == "reload" {
            let (config, problems) = read_config(&host.instance_dir());
            with_state(|s| s.config = config);
            let mut lines: Vec<Text> = problems.iter().map(Problem::text).collect();
            lines.push(describe(&config));
            lines
        } else if sub == "list" {
            with_state(|s| {
                s.table
                    .types()
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let biomes = match t.whitelist.as_deref() {
                            Some(w) => Text::literal(w),
                            None => say("list.any_biome", vec![]),
                        };
                        let mut args =
                            vec![Text::literal(short(&t.id)), vein_name(&s.table, i), biomes];
                        args.extend(lits([
                            t.placement.spacing.to_string(),
                            t.placement.spacing.to_string(),
                            t.amount_min.to_string(),
                            t.amount_max.to_string(),
                        ]));
                        say("list.vein", args)
                    })
                    .collect()
            })
            .unwrap_or_default()
        } else {
            let Some(dimension) = dimension else {
                let _ = host.commands().feedback(say("level_closed", vec![]), false);
                return Flow::Cancel;
            };
            let Some(mut lv) = ServerLevel::new(host, &dimension) else {
                let _ = host.commands().feedback(say("level_closed", vec![]), false);
                return Flow::Cancel;
            };
            let chunk = [pos[0] >> 4, pos[2] >> 4];
            match sub {
                "info" => info(&mut lv, chunk),
                "setvein" => {
                    let mul = match cmd.argument("multiplier") {
                        Some(CommandArgumentValue::Number(n)) => *n as f32,
                        _ => 0.8,
                    };
                    set_vein(&mut lv, chunk, vein.as_deref(), mul)
                }
                "removevein" => set_vein(&mut lv, chunk, None, 0.0),
                "extract" => {
                    let amount = match cmd.argument("amount") {
                        Some(CommandArgumentValue::Integer(n)) => (*n).max(0) as u32,
                        _ => 1,
                    };
                    let taken = extract(&mut lv, chunk, amount);
                    let at = [chunk[0].to_string(), chunk[1].to_string()];
                    let mut lines = vec![if taken {
                        say(
                            "extract.took",
                            lits([amount.to_string(), at[0].clone(), at[1].clone()]),
                        )
                    } else {
                        say("extract.nothing", lits(at))
                    }];
                    lines.extend(info(&mut lv, chunk));
                    lines
                }
                "locate" => locate(&mut lv, vein.as_deref(), [here[0], here[2]]),
                "find" => match run_finder(&mut lv, here) {
                    Some(f) => with_state(|s| finding_lines(&s.table, &f)).unwrap_or_default(),
                    None => vec![no_seed()],
                },
                _ => Vec::new(),
            }
        };
        for line in lines {
            let _ = host.commands().feedback(line, false);
        }
        Flow::Cancel
    }
}

/// `iron` of `createoreexcavation:ore_vein_type/iron`.
fn short(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// The type index named by a command: `iron` or a whole id.
fn type_named(table: &VeinTable, name: &str) -> Option<usize> {
    table
        .index_of(name)
        .or_else(|| table.types().iter().position(|t| short(&t.id) == name))
}

/// `/coe info`: the chunk's vein as the drill sees it (`vein_at`), with its draw and what was
/// taken.
fn info(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Vec<Text> {
    let at = || lits([chunk[0].to_string(), chunk[1].to_string()]);
    let Some(data) = kept(lv, chunk) else {
        return vec![say("info.not_loaded", at())];
    };
    let Some(vein) = vein_at(lv, chunk) else {
        return vec![say("info.no_vein", at())];
    };
    let left = match vein.left {
        Left::Infinite => say("info.infinite", vec![]),
        Left::Some(n) => say("info.left", lits([n.to_string()])),
        Left::Depleted => say("info.depleted", vec![]),
    };
    let line = with_state(|s| {
        let name = s.table.index_of(&vein.id).map(|i| vein_name(&s.table, i));
        let mut args = at();
        args.push(Text::literal(short(&vein.id)));
        args.push(name.unwrap_or_else(|| Text::literal("?")));
        args.extend(lits([
            format!("{:.3}", data.random_mul),
            data.extracted.to_string(),
        ]));
        args.push(left);
        say("info.vein", args)
    });
    line.into_iter().collect()
}

/// The answer where the level has no seed to draw veins from.
fn no_seed() -> Text {
    say("no_seed", vec![])
}

/// The answer to a vein type no table names.
fn unknown_vein(name: &str) -> Text {
    say("unknown_vein", lits([name.to_owned()]))
}

/// `/coe setvein` and `removevein`: the chunk keeps `vein` (None: no vein) with draw `mul`,
/// nothing taken.
fn set_vein(lv: &mut ServerLevel<'_>, chunk: [i32; 2], vein: Option<&str>, mul: f32) -> Vec<Text> {
    if !is_loaded(lv, chunk) {
        return vec![say("chunk_not_loaded", vec![])];
    }
    let id = match vein {
        None => None,
        Some(name) => {
            match with_state(|s| type_named(&s.table, name).map(|i| s.table.get(i).id.clone()))
                .flatten()
            {
                Some(id) => Some(id),
                None => return vec![unknown_vein(name)],
            }
        }
    };
    let what = match &id {
        Some(id) => Text::literal(id.clone()),
        None => finder_text("nothing", "Nothing", vec![]),
    };
    keep(
        lv,
        chunk,
        OreData {
            vein: id,
            random_mul: mul,
            extracted: 0,
        },
    );
    let mut lines = vec![Text::translate_with_fallback(
        "command.coe.setvein.success",
        "Successfully set vein to: %s",
        vec![what],
    )];
    lines.extend(info(lv, chunk));
    lines
}

/// `/coe locate`: the nearest vein of a type, from the seed (loaded chunks by what they keep).
fn locate(lv: &mut ServerLevel<'_>, vein: Option<&str>, from: [i32; 2]) -> Vec<Text> {
    let Some(name) = vein else {
        return vec![say("locate.usage", vec![])];
    };
    let Some(i) = with_state(|s| type_named(&s.table, name)).flatten() else {
        return vec![unknown_vein(name)];
    };
    let Some((seed, build)) = level_facts(lv) else {
        return vec![no_seed()];
    };
    let Some(table) = with_state(|s| s.table.clone()) else {
        return Vec::new();
    };
    let started = std::time::Instant::now();
    let dim = lv.dim;
    let mut biomes = LevelBiomes::new(&*lv.host, lv.level);
    let found = table.locate(seed, i, from, LOCATE_RINGS, build, &mut biomes, &mut |c| {
        known_vein(dim, c)
    });
    let samples = biomes.seen.len();
    drop(biomes);
    note!(
        "/coe locate {} took {} ms, {samples} biome samples",
        short(&table.get(i).id),
        started.elapsed().as_millis()
    );
    let id = table.get(i).id.clone();
    match found {
        Some(at) => {
            let d = rules::distance(at, from).floor() as i32;
            vec![Text::translate_with_fallback(
                "command.coe.locate.success",
                "The nearest %s is at %s (%s blocks away)",
                vec![
                    Text::literal(id),
                    Text::literal(format!("[{}, ~, {}]", at[0], at[1])),
                    Text::literal(d.to_string()),
                ],
            )]
        }
        None => vec![Text::translate_with_fallback(
            "command.coe.locate.failed",
            "Could not find \"%s\" within reasonable distance",
            vec![Text::literal(id)],
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addons_vein_recipes_read_as_the_built_in_table() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/createoreexcavation/recipe/ore_vein_type");
        let mut read = Vec::new();
        for f in std::fs::read_dir(&dir).unwrap() {
            let path = f.unwrap().path();
            let json: Value =
                crate::platform::serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(json["type"], VEIN_RECIPE);
            let name = path.file_stem().unwrap().to_str().unwrap();
            read.push(vein_type(&format!("{NS}:ore_vein_type/{name}"), &json).unwrap());
        }
        let data = VeinTable::new(read);
        let built = VeinTable::new(rules::builtin(NS));
        assert_eq!(data.types().len(), 15);
        assert_eq!(data.types(), built.types());
    }

    #[test]
    fn what_a_chunk_keeps_survives_its_compound() {
        let d = OreData {
            vein: Some(format!("{NS}:ore_vein_type/iron")),
            random_mul: 0.25,
            extracted: 1234,
        };
        assert_eq!(decode(&encode(&d)), d);
        let none = OreData {
            vein: None,
            random_mul: 0.0,
            extracted: 0,
        };
        assert_eq!(decode(&encode(&none)), none);
    }

    #[test]
    fn the_attachment_is_in_the_addons_namespace() {
        assert_eq!(ATTACHMENT.split_once(':').map(|(ns, _)| ns), Some(NS));
    }

    #[test]
    fn a_command_names_a_vein_by_its_short_name_or_id() {
        let t = VeinTable::new(rules::builtin(NS));
        let iron = type_named(&t, "iron").unwrap();
        assert_eq!(t.get(iron).id, format!("{NS}:ore_vein_type/iron"));
        assert_eq!(
            type_named(&t, &format!("{NS}:ore_vein_type/iron")),
            Some(iron)
        );
        assert_eq!(type_named(&t, "unobtainium"), None);
    }

    /// The key of each `say` call in this file: `say(`, blanks, then the quoted key.
    fn said() -> Vec<String> {
        let source = include_str!("ore_veins.rs");
        // Spelled in two pieces so that this scan does not find itself.
        let call = concat!("sa", "y(");
        source
            .match_indices(call)
            .filter_map(|(at, _)| {
                let rest = source[at + call.len()..].trim_start().strip_prefix('"')?;
                Some(format!("command.coe.{}", &rest[..rest.find('"')?]))
            })
            .collect()
    }

    #[test]
    fn every_operator_line_is_one_of_the_port_s_entries() {
        let said = said();
        assert!(said.len() >= 20, "the source scan found only {said:?}");
        for key in &said {
            assert!(
                super::super::lang::COE.iter().any(|e| e.key == key),
                "{key} has no entry"
            );
        }
        for e in super::super::lang::COE {
            assert!(said.iter().any(|k| k == e.key), "{} is never said", e.key);
        }
    }
}
