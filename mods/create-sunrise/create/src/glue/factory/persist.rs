//! Saving the new core's belts.
//!
//! Owner: front F2 (saving). Design: `docs/superpowers/specs/2026-12-13-factory-core-design.md`,
//! 4.7 and 7; plan: `docs/superpowers/plans/2026-12-13-factory-f2-save.md`.
//!
//! A column's belts are saved in the chunk attachment `create:belts` of the column that holds
//! their controllers (the host refuses an attachment outside the package's own namespaces, so
//! not `kubache:belts`). Its value is either what was read from disk ([`ColumnBelts::Saved`]) or
//! a handle on the live column ([`ColumnBelts::Live`]). The handle is encoded only when the game
//! saves the chunk: its codec reads the engine's `column_belts` then, through the belt items port
//! when one is installed and from the old path when not.
//!
//! Marking needs no hook in the engine. Storing an attachment value marks the holder's chunk
//! modified (`world_attachment_changed`), and the codec runs when the chunk is captured for its
//! save, on the server thread. So [`changed`] stores the handle once per save of the column,
//! and the codec clears that mark. Counts on disk never lag; positions are exact at the save.
//!
//! Old saves keep a controller's items under `Inventory` in its block entity data. A column
//! that has the attachment claims its controllers, so their old `Inventory`, read after the
//! column, is skipped ([`belt_entity_loaded`]); with the new core on, an `Inventory` read
//! without the attachment marks the column, so the next save writes the new form. With the old
//! core (`KUBACHE_FACTORY=old`) the attachment is read the same way and then retired: the old
//! path writes `Inventory` again, and a later switch back reads that.
//!
//! A belt with a member column unloaded is frozen by the engine (its items wait in
//! `belt_saved` until the chain is whole again, in both modes); `column_belts` keeps such a belt
//! with its controller's column, so it is saved and loaded like a live one.
//!
//! The signatures `register`, `chunk_load` and `chunk_save` are the contract with the
//! integrator. `belt_entity_loaded`, `changed` and `journal_changed` are the hooks the
//! integrator wires in (the plan's H2 and H3).

#[cfg(feature = "math-shadow")]
use super::shadow::chests::offline::checkpoint;
use crate::glue::server::ServerLevel;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, CodecContext, Compound,
    Holder, Registrar, Tag,
};
use create_engine::belt::{Inventory, Item};
use create_engine::kinetics::Dir;
use factory::save::{self, Assembly, SavedItem, SavedLine};
use factory::{LineId, Pos, Record};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

/// The attachment's id.
pub const ID: &str = "create:belts";
const FORMAT: &str = "format";
const LINES: &str = "lines";
/// The old key of a controller's items in its block entity data.
const INVENTORY: &str = "Inventory";

/// What a column's `create:belts` attachment holds.
#[derive(Clone, Debug, PartialEq)]
pub enum ColumnBelts {
    /// The lines as read from disk, until the column changes.
    Saved(Vec<SavedLine>),
    #[cfg(feature = "math-shadow")]
    Timed(Vec<SavedLine>, Vec<Tag>),
    /// The column of level `dim` changed since it was read: the save reads the world. `disk`
    /// is the form it replaced, written instead if the world cannot be read at the save.
    Live {
        dim: usize,
        chunk: [i32; 2],
        disk: Option<Arc<[u8]>>,
    },
}

static KEY: RwLock<Option<AttachmentKey<ColumnBelts>>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST_KEY: RefCell<Option<AttachmentKey<ColumnBelts>>> = const { RefCell::new(None) };
}

fn key() -> Option<AttachmentKey<ColumnBelts>> {
    #[cfg(test)]
    if let Some(k) = TEST_KEY.with_borrow(Clone::clone) {
        return Some(k);
    }
    KEY.read().ok().and_then(|k| k.clone())
}

fn descriptor() -> AttachmentDescriptor<ColumnBelts> {
    AttachmentDescriptor::new(ID, || ColumnBelts::Saved(Vec::new()))
        .serialize(AttachmentCodec { encode, decode })
}

thread_local! {
    /// Columns, by level index, whose handle was stored since their last save.
    static MARKED: RefCell<HashSet<(usize, [i32; 2])>> = RefCell::new(HashSet::new());
    /// Controllers, by level index, whose items came from the attachment: their old `Inventory`
    /// is not read.
    static CLAIMS: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
    /// Controllers, by level index, whose saved items this module handed to the engine at load
    /// (from the attachment or an old `Inventory`). Until their belt forms the engine stages the
    /// items in `belt_saved`, which `column_belts` skips while the controller's block is not
    /// loaded yet; a save in between reads them from there ([`column_lines`]).
    static HANDED: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
}

/// `KUBACHE_FACTORY_SAVE_LOG=1`: each encode and load writes the column's item totals to the
/// mod's log (for the in-game checks). Read once.
fn logging() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_FACTORY_SAVE_LOG").is_ok_and(|v| v == "1"))
}

fn log_totals<'a>(
    what: &str,
    dim: usize,
    at: String,
    totals: impl Iterator<Item = (&'a str, u64)>,
) {
    let mut line = format!("[factory-save] {what} dim={dim} {at}");
    for (k, n) in totals {
        // Keys of stacks with components can be long: their name is enough to compare.
        let name = k.split('#').next().unwrap_or(k);
        line.push_str(&format!(" {name}={n}"));
    }
    crate::create_log!("{line}");
}

fn chunk_of(p: [i32; 3]) -> [i32; 2] {
    [p[0] >> 4, p[2] >> 4]
}

/// Registrations of the new core's saving (`Subsystem::register`), once per game.
pub fn register(r: &mut dyn Registrar) {
    match r.register_attachment_type(descriptor()) {
        Ok(k) => {
            if let Ok(mut slot) = KEY.write() {
                *slot = Some(k);
            }
        }
        Err(e) => crate::create_log!("[create] the {ID} attachment was refused: {e:?}"),
    }
}

// ---------------------------------------------------------------------------------------------
// The codec.

fn to_compound(bytes: Vec<u8>) -> Compound {
    Compound::from([
        (FORMAT.into(), Tag::Int(i32::from(save::FORMAT))),
        (LINES.into(), Tag::ByteArray(bytes)),
    ])
}

fn encode(v: &ColumnBelts, _: &CodecContext) -> Result<Option<Compound>, AttachmentError> {
    // The stand's belt time counts this as the new core's share of saving (stage 2).
    let _t = crate::glue::probe::timer("factory.persist.encode");
    match v {
        #[cfg(feature = "math-shadow")]
        ColumnBelts::Timed(lines, tags) => {
            let mut out = to_compound(save::encode(lines));
            out.insert(checkpoint::KEY.into(), Tag::List(tags.clone()));
            Ok(Some(out))
        }
        ColumnBelts::Saved(lines) if lines.is_empty() => Ok(None),
        ColumnBelts::Saved(lines) => Ok(Some(to_compound(save::encode(lines)))),
        ColumnBelts::Live { dim, chunk, disk } => match column_lines(*dim, *chunk) {
            Some(lines) => {
                MARKED.with_borrow_mut(|m| m.remove(&(*dim, *chunk)));
                if logging() {
                    let at = format!("chunk={},{}", chunk[0], chunk[1]);
                    log_totals("encode", *dim, at, save::totals(&lines).into_iter());
                }
                Ok((!lines.is_empty()).then(|| {
                    #[allow(unused_mut)]
                    let mut out = to_compound(save::encode(&lines));
                    #[cfg(feature = "math-shadow")]
                    checkpoint::write(*dim, *chunk, &lines, &mut out);
                    out
                }))
            }
            None => {
                crate::create_log!(
                    "[factory-save] column {chunk:?} of level {dim} saved while Create's world \
                     could not be read: its belts keep what was on disk"
                );
                match disk {
                    Some(bytes) => Ok(Some(to_compound(bytes.to_vec()))),
                    None => Err(AttachmentError::Encode),
                }
            }
        },
    }
}

fn decode(c: &Compound, _: &CodecContext) -> Result<ColumnBelts, AttachmentError> {
    match (c.get(&FORMAT.into()), c.get(&LINES.into())) {
        (Some(Tag::Int(f)), Some(Tag::ByteArray(bytes))) if *f == i32::from(save::FORMAT) => {
            save::decode(bytes)
                .map(|lines| {
                    #[cfg(feature = "math-shadow")]
                    if let Some(Tag::List(tags)) = c.get(&checkpoint::KEY.into())
                        && !tags.is_empty()
                        && tags.len() <= lines.len()
                    {
                        return ColumnBelts::Timed(lines, tags.clone());
                    }
                    ColumnBelts::Saved(lines)
                })
                .map_err(|e| {
                    crate::create_log!("[factory-save] a saved belt column was refused: {e:?}");
                    AttachmentError::Decode
                })
        }
        _ => Err(AttachmentError::Decode),
    }
}

/// The saved lines of column `chunk` of level `dim` as the world holds them now; `None` when
/// Create's world cannot be read (none open, or a hook inside one of the glue's own writes).
///
/// Items handed to the engine at load wait in `belt_saved` until their belt forms; while the
/// controller's block is not loaded `column_belts` leaves them out, and a save then must not
/// drop them. A staged entry goes when its controller's block is removed (its items drop), so
/// what is still staged is still the belt's.
fn column_lines(dim: usize, chunk: [i32; 2]) -> Option<Vec<SavedLine>> {
    crate::glue::world::try_with_world(|w| {
        (dim < w.dims.len()).then(|| {
            let belts = w.column_belts(dim, chunk[0], chunk[1]);
            let mut lines: Vec<SavedLine> =
                belts.iter().map(|(c, inv)| to_saved(*c, inv)).collect();
            HANDED.with_borrow_mut(|h| {
                h.retain(|&(d, c)| {
                    if d != dim || chunk_of(c) != chunk {
                        return true;
                    }
                    if belts.iter().any(|(b, _)| *b == c) {
                        return false;
                    }
                    match w.staged_belt_items(dim, c) {
                        Some(inv) => {
                            lines.push(to_saved(c, &inv.to_save()));
                            true
                        }
                        None => false,
                    }
                });
            });
            lines.sort_by_key(|l| l.controller);
            lines
        })
    })
    .flatten()
}

const FDIRS: [factory::Dir; 6] = [
    factory::Dir::Down,
    factory::Dir::Up,
    factory::Dir::North,
    factory::Dir::South,
    factory::Dir::West,
    factory::Dir::East,
];

/// What a save keeps of controller `controller`'s items (`BeltInventory.write`): `inv` as
/// `column_belts` gives it, queued inserts in and stacks being removed out.
pub fn to_saved(controller: Pos, inv: &Inventory) -> SavedLine {
    SavedLine {
        controller,
        positive: inv.positive,
        items: inv
            .items
            .iter()
            .filter(|i| !i.is_empty() && !i.removing)
            .map(|i| SavedItem {
                key: i.item.clone(),
                count: i.count,
                pos: i.position,
                side: i.side_offset,
                locked: i.locked,
                angle: i.angle,
                inserted_at: i.inserted_at,
                inserted_from: i.inserted_from.map(|d| FDIRS[d.index() as usize]),
                assembly: i.progress.as_ref().map(|p| Assembly {
                    id: p.id.clone(),
                    step: p.step,
                }),
            })
            .collect(),
    }
}

/// The engine's inventory for a saved line, read as `BeltBlockEntity.read` reads `Inventory`.
pub fn to_inventory(line: &SavedLine) -> Inventory {
    let items = line
        .items
        .iter()
        // Earlier versions saved spent inputs as air with their old recipe.
        // Do not restore them on a stationary or only partly loaded line.
        .filter(|s| s.count != 0 && s.key != "minecraft:air")
        .map(|s| {
            let mut item = Item::from_saved(
                s.key.as_str(),
                i32::from(s.count),
                s.angle,
                false,
                [s.pos, s.side],
            );
            item.locked = s.locked;
            item.inserted_at = s.inserted_at;
            item.inserted_from = s
                .inserted_from
                .and_then(|d| FDIRS.iter().position(|x| *x == d))
                .and_then(|i| Dir::from_index(i as i32));
            item.progress = s
                .assembly
                .as_ref()
                .map(|a| create_engine::sequenced::Progress {
                    id: a.id.clone(),
                    step: a.step,
                });
            item
        })
        .collect();
    Inventory::from_saved(items, line.positive)
}

// ---------------------------------------------------------------------------------------------
// Loading.

/// Column `chunk` came into level `lv` with what was saved for it (`Subsystem::chunk_load`).
/// Runs with the old core too (H1): that is how a rollback reads the new form.
pub fn chunk_load(lv: &mut ServerLevel<'_>, chunk: [i32; 2], _data: &Compound) {
    load_with(super::enabled(), lv, chunk);
}

/// [`chunk_load`] with the core's mode given.
fn load_with(new_core: bool, lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let dim = lv.dim;
    // A column that comes in again starts with no mark: its attachment is what disk had.
    MARKED.with_borrow_mut(|m| m.remove(&(dim, chunk)));
    CLAIMS.with_borrow_mut(|c| c.retain(|(d, p)| !(*d == dim && chunk_of(*p) == chunk)));
    HANDED.with_borrow_mut(|h| h.retain(|(d, p)| !(*d == dim && chunk_of(*p) == chunk)));
    let Some(key) = key() else {
        return;
    };
    let read = key.get_existing(&mut *lv.host, Holder::Chunk(chunk), |v| match v {
        #[cfg(feature = "math-shadow")]
        Some(ColumnBelts::Timed(lines, tags)) => {
            if new_core && super::shadow::enabled() {
                checkpoint::read(dim, chunk, lines, tags);
            }
            Some(lines.clone())
        }
        Some(ColumnBelts::Saved(lines)) => Some(lines.clone()),
        _ => None,
    });
    let lines = match read {
        Ok(Some(lines)) => lines,
        Ok(None) => return,
        Err(e) => {
            crate::create_log!("[factory-save] column {chunk:?} of {}: {e:?}", lv.dimension);
            return;
        }
    };
    if logging() {
        let at = format!("chunk={},{}", chunk[0], chunk[1]);
        log_totals("load", dim, at, save::totals(&lines).into_iter());
    }
    for line in &lines {
        if chunk_of(line.controller) != chunk {
            crate::create_log!(
                "[factory-save] column {chunk:?} holds a belt controlled at {:?}: skipped",
                line.controller
            );
            continue;
        }
        let inv = to_inventory(line);
        crate::glue::world::with_world(|w| w.read_belt_items(dim, line.controller, inv));
        CLAIMS.with_borrow_mut(|c| c.insert((dim, line.controller)));
        HANDED.with_borrow_mut(|h| h.insert((dim, line.controller)));
    }
    if !new_core {
        // The old core writes `Inventory` again at this tick's end; the attachment goes, so a
        // later switch back reads that instead of these lines.
        if let Err(e) = key.remove(&mut *lv.host, Holder::Chunk(chunk)) {
            crate::create_log!("[factory-save] retiring {ID} of {chunk:?}: {e:?}");
        }
        crate::glue::persist::mark_unsaved(dim, chunk);
    }
}

/// A belt block entity at `pos` of `lv` loaded `tag` (H2, from the logistics `load_entity`):
/// true when its old `Inventory` is not to be read, because the column's attachment gave the
/// controller its items. With the new core on, an `Inventory` read marks the column, so the
/// next save writes the new form (the new core stops writing `Inventory`: without this, a belt
/// that does not change before its column is written again would lose both).
#[allow(dead_code)] // Called from the logistics `load_entity` once the integrator wires H2.
pub fn belt_entity_loaded(lv: &mut ServerLevel<'_>, pos: [i32; 3], tag: &Compound) -> bool {
    belt_entity_loaded_with(super::enabled(), lv, pos, tag)
}

fn belt_entity_loaded_with(
    new_core: bool,
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    tag: &Compound,
) -> bool {
    let dim = lv.dim;
    if CLAIMS.with_borrow_mut(|c| c.remove(&(dim, pos))) {
        if logging() {
            let stale = tag.contains_key(&INVENTORY.into());
            crate::create_log!(
                "[factory-save] claimed dim={dim} pos={pos:?} stale_inventory={stale}"
            );
        }
        return true;
    }
    let Some(Tag::Compound(inv)) = tag.get(&INVENTORY.into()) else {
        return false;
    };
    if logging() {
        let totals = old_totals(inv);
        let at = format!("pos={},{},{}", pos[0], pos[1], pos[2]);
        log_totals(
            "inventory",
            dim,
            at,
            totals.iter().map(|(k, n)| (k.as_str(), *n)),
        );
    }
    if new_core {
        // The logistics `load_entity` hands these items to the engine next.
        HANDED.with_borrow_mut(|h| h.insert((dim, pos)));
        changed(lv, pos);
    }
    false
}

/// Item totals of an old `Inventory` compound (`belt_to_tag`'s `items` and `ids`), for the log.
fn old_totals(inv: &Compound) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    if let (Some(Tag::IntArray(numbers)), Some(Tag::List(ids))) =
        (inv.get(&"items".into()), inv.get(&"ids".into()))
    {
        for (n, id) in numbers.as_chunks::<5>().0.iter().zip(ids) {
            if let Tag::String(id) = id {
                *out.entry(id.to_string_lossy().to_string()).or_default() +=
                    n[3].clamp(0, 255) as u64;
            }
        }
    }
    out
}

/// What to keep for column `chunk` of level `lv` (`Subsystem::chunk_data_save`). Nothing: the
/// belts are not part of the `create:column` compound, which is written at the end of every
/// tick that changes it; they have their own attachment, encoded when the chunk is saved.
pub fn chunk_save(_lv: &ServerLevel<'_>, _chunk: [i32; 2], _data: &mut Compound) {}

// ---------------------------------------------------------------------------------------------
// Marking.

/// The items of the belt whose controller is `controller` changed (H3): its column is saved
/// with them at its next save. Stores the column's handle once per save of the column.
pub fn changed(lv: &mut ServerLevel<'_>, controller: [i32; 3]) {
    let dim = lv.dim;
    let chunk = chunk_of(controller);
    let Some(key) = key() else {
        return;
    };
    let holder = Holder::Chunk(chunk);
    let marked = MARKED.with_borrow(|m| m.contains(&(dim, chunk)));
    let current = key.get_existing(&mut *lv.host, holder, |v| match v {
        Some(ColumnBelts::Live { disk, .. }) => (true, disk.clone()),
        Some(ColumnBelts::Saved(lines)) if !lines.is_empty() => {
            (false, Some(Arc::from(save::encode(lines))))
        }
        _ => (false, None),
    });
    let disk = match current {
        Ok((true, _)) if marked => return,
        Ok((_, disk)) => disk,
        Err(e) => {
            crate::create_log!(
                "[factory-save] marking {chunk:?} of {}: {e:?}",
                lv.dimension
            );
            return;
        }
    };
    match key.set(
        &mut *lv.host,
        holder,
        ColumnBelts::Live { dim, chunk, disk },
    ) {
        Ok(()) => MARKED.with_borrow_mut(|m| {
            m.insert((dim, chunk));
        }),
        Err(e) => crate::create_log!(
            "[factory-save] marking {chunk:?} of {}: {e:?}",
            lv.dimension
        ),
    }
}

/// Before an offline exchange, require a live attachment without stale
/// fallback inventory. Refuse publication if this holder cannot be marked.
#[cfg(feature = "math-shadow")]
pub(crate) fn prepare_exchange(lv: &mut ServerLevel<'_>, c: Pos) -> Option<()> {
    let dim = lv.dim;
    let chunk = chunk_of(c);
    key()?
        .set(
            &mut *lv.host,
            Holder::Chunk(chunk),
            ColumnBelts::Live {
                dim,
                chunk,
                disk: None,
            },
        )
        .ok()?;
    MARKED.with_borrow_mut(|m| m.insert((dim, chunk)));
    Some(())
}

/// The lines a tick's journal changed (`records`) mark their controllers' columns (H3, from the
/// belts' phase). `controller_of` names a line's controller; a line it does not know is skipped.
#[allow(dead_code)] // Called by the belts' phase once F1 and F4 land (stage 2).
pub fn journal_changed(
    lv: &mut ServerLevel<'_>,
    records: &[Record],
    controller_of: impl Fn(LineId) -> Option<Pos>,
) {
    for line in save::lines_to_mark(records) {
        if let Some(c) = controller_of(line) {
            changed(lv, c);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
