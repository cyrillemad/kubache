//! The oil in the chunks' glue (`create_engine::diesel::oil`): what is left of each chunk in
//! its save, the oil scanner. D2.
//!
//! - **What is left** of a chunk is its own attachment `createdieselgenerators:oil` (one int,
//!   `Amountmb` as the original's `cdg_oil_chunks` entry), written at once on each stroke and
//!   by `/cdg oil set`. A chunk without one holds its base. A drawn-out chunk keeps 0 for good.
//! - **The base** is the seed's noise and the chunk's biomes ([`oil::base_amount`]), kept in
//!   memory per level and chunk; it is never saved. Biomes come from the level's generator
//!   (`find_closest_biome` at one quart cell, radius 0), so no chunk is loaded or generated to
//!   answer; a chunk is high in oil when any quart cell of it at y 60–109 (the original's
//!   `getBiomesInChunk` range) is in `#createdieselgenerators:oil_biomes`. The original reads
//!   `level.getBiome` per block, which zooms with the seed and may land a cell beyond the
//!   chunk's edge: this reads the chunk's own 4 × 13 × 4 cells, no more.
//! - **Settings**: `oil.cfg` in the mod's data folder, beside `ore_veins.cfg`.

use super::super::data_dir::{DataDir, Leaf};
use super::super::server::ServerLevel;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, BiomeSearch, Compound, HostSide,
    InteractionResult, ItemPart, Registrar, ServerHost, Tag, Text, UseItemEvent,
};
use create_engine::diesel::oil::{self, Config, Kind, OilNoise, Reading};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::RwLock;

/// The chunk attachment: what is left, once drawn.
const ATTACHMENT: &str = "createdieselgenerators:oil";
/// Its one field, as the original's `cdg_oil_chunks` entry names it.
const AMOUNT: &str = "Amountmb";
static KEY: RwLock<Option<AttachmentKey<Compound>>> = RwLock::new(None);
/// The settings file in the mod's data folder, and the most of it that is read.
const FILE: &str = "oil.cfg";
const MAX_FILE: u64 = 16 * 1024;
/// The biome tags of the original (`CDGTags`).
const OIL_BIOMES: &str = "#createdieselgenerators:oil_biomes";
const DENY_OIL_BIOMES: &str = "#createdieselgenerators:deny_oil_biomes";
/// The scanner's item id.
const SCANNER: &str = "createdieselgenerators:oil_scanner";
/// The most base entries kept in memory before the cache starts over.
const MAX_BASES: usize = 1 << 20;

macro_rules! note {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        eprintln!("[create] {line}");
        crate::create_log!("[create] {line}");
    }};
}

pub(crate) struct State {
    pub config: Config,
    /// The noise of the seed it was made for.
    noise: Option<(i64, OilNoise)>,
    /// What each loaded chunk keeps (its attachment as read or last written); a loaded chunk not
    /// here holds its base.
    kept: HashMap<(usize, [i32; 2]), u32>,
    /// Each asked chunk's biome kind, by level index and chunk, and whether it was read from the
    /// chunk's own cells (else from the generator).
    kinds: HashMap<(usize, [i32; 2]), (Kind, bool)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

// ---- what a chunk keeps ----

fn key() -> Option<AttachmentKey<Compound>> {
    KEY.read().ok().and_then(|k| k.clone())
}

fn encode(left: u32) -> Compound {
    let mut c = Compound::new();
    c.insert(AMOUNT.into(), Tag::Int(left.min(i32::MAX as u32) as i32));
    c
}

fn decode(c: &Compound) -> Option<u32> {
    match c.get(&AMOUNT.into()) {
        Some(Tag::Int(n)) => Some((*n).max(0) as u32),
        _ => None,
    }
}

fn read_attachment(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<u32> {
    let key = key()?;
    match key.get_existing(&mut *lv.host, crate::platform::Holder::Chunk(chunk), |d| {
        d.and_then(decode)
    }) {
        Ok(d) => d,
        Err(e) => {
            note!("oil of chunk {chunk:?} of {}: {e:?}", lv.dimension);
            None
        }
    }
}

/// Keeps `left` for chunk `chunk` and writes its attachment now (the game saves it with the
/// chunk).
fn keep(lv: &mut ServerLevel<'_>, chunk: [i32; 2], left: u32) {
    let dim = lv.dim;
    if let Some(key) = key()
        && let Err(e) = key.set(
            &mut *lv.host,
            crate::platform::Holder::Chunk(chunk),
            encode(left),
        )
    {
        note!(
            "writing the oil of chunk {chunk:?} of {}: {e:?}",
            lv.dimension
        );
    }
    with_state(|s| s.kept.insert((dim, chunk), left));
}

fn is_loaded(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> bool {
    lv.level
        .chunk_ref(&*lv.host, chunk)
        .is_some_and(|c| c.loaded(&*lv.host))
}

/// What loaded chunk `chunk` keeps of its own: None while it holds its base (never drawn).
fn own(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<u32> {
    let dim = lv.dim;
    if let Some(n) = with_state(|s| s.kept.get(&(dim, chunk)).copied())? {
        return Some(n);
    }
    // A chunk whose load this subsystem was not told of yet: its attachment first.
    let n = read_attachment(lv, chunk)?;
    with_state(|s| s.kept.insert((dim, chunk), n));
    Some(n)
}

// ---- the base ----

/// The biome kind of chunk `chunk`, as Java's `getBiomesInChunk` reads it (y 60–109), and whether
/// it was read from the chunk's own cells. A loaded chunk reads its quart cells (`biome_at`, cheap,
/// and it sees `/fillbiome` as Java does); one not loaded asks the generator in one sampled search
/// per height (25 columns over the chunk and its near edge, at y 64, 84 and 104), since each search
/// costs about a millisecond whatever it samples. None when the level answers neither way.
fn read_kind(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> (Kind, bool) {
    if is_loaded(lv, chunk)
        && let Some(kind) = kind_from_cells(lv, chunk)
    {
        return (kind, true);
    }
    let any = |tag: &str| {
        [64, 84, 104].into_iter().any(|y| {
            super::super::probe::count("diesel.oil.biome_searches", 1);
            let origin = [chunk[0] * 16 + 8, y, chunk[1] * 16 + 8];
            // Radius 8 in steps of 4 and a vertical step past the build height: 5 × 5 columns
            // at this one height.
            let search = BiomeSearch::new(origin, 8, 4, 1 << 20);
            lv.level
                .find_closest_biome(&*lv.host, tag, search)
                .is_some()
        })
    };
    let kind = if any(DENY_OIL_BIOMES) {
        Kind::Denied
    } else if any(OIL_BIOMES) {
        Kind::High
    } else {
        Kind::Normal
    };
    (kind, false)
}

/// The kind from a loaded chunk's 4 × 13 × 4 quart cells at y 60–108, each distinct biome's tags
/// asked once. None when a cell does not answer.
fn kind_from_cells(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> Option<Kind> {
    let mut seen: Vec<String> = Vec::new();
    for y in (60..110).step_by(4) {
        for qx in 0..4 {
            for qz in 0..4 {
                let pos = [
                    chunk[0] * 16 + qx * 4 + 2,
                    y + 2,
                    chunk[1] * 16 + qz * 4 + 2,
                ];
                let name = lv.level.biome_at(&*lv.host, pos)?;
                if !seen.contains(&name) {
                    seen.push(name);
                }
            }
        }
    }
    let in_tag = |tag: &str| {
        seen.iter()
            .any(|b| lv.level.biome_in_tag(&*lv.host, b, tag) == Some(true))
    };
    Some(if in_tag(DENY_OIL_BIOMES) {
        Kind::Denied
    } else if in_tag(OIL_BIOMES) {
        Kind::High
    } else {
        Kind::Normal
    })
}

/// The noise of chunk `chunk` and the base it makes, its kind read only when it can matter (a
/// chunk under the threshold even as a high one holds none whatever its biomes). None off a
/// server or for a level with no seed.
fn base(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<(u32, Kind)> {
    let seed = lv.level.seed(&*lv.host)?;
    let (noise, config) = with_state(|s| {
        if s.noise.as_ref().is_none_or(|(sd, _)| *sd != seed) {
            s.noise = Some((seed, OilNoise::new(seed)));
            s.kinds.clear();
        }
        let n = s.noise.as_ref().map(|(_, n)| n.value(chunk[0], chunk[1]));
        (n, s.config)
    })?;
    let noise = noise?;
    if oil::base_amount(noise, Kind::High, &config) == 0 {
        return Some((0, Kind::Normal));
    }
    let dim = lv.dim;
    // A kind the generator gave stands until the chunk loads (`chunk_load` drops it).
    let cached = with_state(|s| s.kinds.get(&(dim, chunk)).copied())?;
    let kind = match cached {
        Some((k, _)) => k,
        None => {
            let (kind, own_cells) = read_kind(lv, chunk);
            with_state(|s| {
                if s.kinds.len() >= MAX_BASES {
                    s.kinds.clear();
                }
                s.kinds.insert((dim, chunk), (kind, own_cells))
            });
            kind
        }
    };
    Some((oil::base_amount(noise, kind, &config), kind))
}

/// What chunk `chunk` holds now: its own number once drawn (loaded chunks only), else its base;
/// with whether it is its own number. None off a server or for a level with no seed.
pub(crate) fn left(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<(u32, Option<Kind>)> {
    if is_loaded(lv, chunk)
        && let Some(n) = own(lv, chunk)
    {
        return Some((n, None));
    }
    base(lv, chunk).map(|(n, k)| (n, Some(k)))
}

/// The biome kind of chunk `chunk` as its base reads it (for `/cdg oil info`).
pub(crate) fn kind(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Option<Kind> {
    base(lv, chunk).map(|(_, k)| k)
}

/// A stroke at loaded chunk `chunk` takes up to `want` mB (`pumpjackRotation`): what it took.
/// The chunk keeps what is left from now on, 0 included.
pub(crate) fn draw(lv: &mut ServerLevel<'_>, chunk: [i32; 2], want: u32) -> u32 {
    if !is_loaded(lv, chunk) {
        return 0;
    }
    let Some((left, _)) = left(lv, chunk) else {
        return 0;
    };
    let (taken, rest) = oil::draw(left, want);
    // The original writes the chunk's entry on every stroke, the first one included.
    keep(lv, chunk, rest);
    taken
}

/// `/cdg oil set`: loaded chunk `chunk` holds `amount` from now on. False for an unloaded chunk.
pub(crate) fn set(lv: &mut ServerLevel<'_>, chunk: [i32; 2], amount: u32) -> bool {
    if !is_loaded(lv, chunk) {
        return false;
    }
    keep(lv, chunk, amount);
    true
}

// ---- the scanner ----

/// The oil scanner (`OilScannerItem`).
struct ScannerItem;

/// The scanner's line for `reading` (`actionbar.oil_scanner.*` of the mod's language files,
/// with the original's three-step bar).
pub(crate) fn reading_line(reading: Reading) -> Text {
    let (key, english, bar, color) = match reading {
        Reading::None => ("oil_none", "No oil found %s", "▒▒▒", "gray"),
        Reading::Low => ("oil_low", "Small amounts of oil found %s", "█▒▒", "green"),
        Reading::High => ("oil_high", "Large amounts of oil found %s", "██▒", "yellow"),
    };
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(color.to_owned());
    Text::translate_with_fallback(
        format!("createdieselgenerators.actionbar.oil_scanner.{key}"),
        english,
        vec![Text::literal(bar)],
    )
    .with_style(style)
}

#[crate::platform::sunrise_part]
impl ItemPart for ScannerItem {
    /// `OilScannerItem.use` and the reading its `inventoryTick` gives 20 ticks later, at once:
    /// the chunk of its holder, told on the action bar.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let at = player.entity().position(&*host)?;
        let pos = at.map(|c| c.floor() as i32);
        let dimension = player.dimension(&*host)?.to_string();
        let reading = {
            let mut lv = ServerLevel::new(host, &dimension)?;
            let (amount, _) = left(&mut lv, [pos[0] >> 4, pos[2] >> 4])?;
            let config = with_state(|s| s.config)?;
            oil::reading(amount, &config)
        };
        let _ = player.action_bar(host, reading_line(reading));
        Some(InteractionResult::Success)
    }
}

// ---- settings ----

/// The settings in the data folder of `instance`, with each problem; the file is written with
/// the defaults when there is none.
pub(crate) fn read_config(instance: &Path) -> (Config, Vec<String>) {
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
                .map(|b| format!("{FILE} line {}: {}", b.line, b.why))
                .collect();
            (config, lines)
        }
        Err(e) => (Config::default(), vec![format!("{FILE} not read: {e}")]),
    }
}

/// The settings in force, in one line.
pub(crate) fn describe(c: &Config) -> String {
    format!(
        "oil: multipliers {} / {} (high), threshold {} mB{}{}, every chunk finite",
        c.normal_multiplier,
        c.high_multiplier,
        c.threshold,
        if c.disable_normal {
            ", normal chunks off"
        } else {
            ""
        },
        if c.disable_high {
            ", high chunks off"
        } else {
            ""
        },
    )
}

// ---- the subsystem's moments (through `super::Diesel`) ----

pub(crate) fn register(r: &mut dyn Registrar) {
    let scanner = r.item_key(SCANNER);
    r.item_part(scanner, ScannerItem);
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
        Err(e) => crate::create_log!("[create] the oil attachment was refused: {e:?}"),
    }
}

pub(crate) fn world_opened(host: &mut dyn ServerHost) {
    let (config, problems) = read_config(&host.instance_dir());
    for p in &problems {
        note!("{p}");
    }
    note!("{}", describe(&config));
    STATE.with_borrow_mut(|s| {
        *s = Some(State {
            config,
            noise: None,
            kept: HashMap::new(),
            kinds: HashMap::new(),
        })
    });
}

pub(crate) fn world_closed() {
    STATE.with_borrow_mut(|s| *s = None);
}

pub(crate) fn chunk_load(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    if with_state(|_| ()).is_none() {
        return;
    }
    let dim = lv.dim;
    if let Some(n) = read_attachment(lv, chunk) {
        with_state(|s| s.kept.insert((dim, chunk), n));
    }
    // A kind the generator gave gets one read of the chunk's own cells, now they are here.
    with_state(|s| {
        if s.kinds.get(&(dim, chunk)).is_some_and(|&(_, own)| !own) {
            s.kinds.remove(&(dim, chunk));
        }
    });
}

pub(crate) fn chunk_unload(dim: usize, chunk: [i32; 2]) {
    with_state(|s| s.kept.remove(&(dim, chunk)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_chunk_keeps_survives_its_compound() {
        for n in [0, 1, 4_207_990, 15_700_000] {
            assert_eq!(decode(&encode(n)), Some(n));
        }
        assert_eq!(decode(&Compound::new()), None);
    }
}
