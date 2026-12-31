//! Create's own block entity fields (`SmartBlockEntity.write` and `read`) in each entity's saved
//! data, through `saveAdditional` and `loadAdditional`, so a chunk save, `/data`, loot and
//! pick-block-with-data all see them.
//!
//! A subsystem writes the fields of its block entities in a column
//! ([`Subsystem::save_entities`]) when the column is published; what it wrote is kept here by
//! entity and given to the entity's `saveAdditional`. The save hook cannot reach the item
//! registry a stack's NBT needs, so the fields are made at publication, which is also when a
//! changed entity is marked for its chunk's next save (`setChanged`). Saved data an entity loads
//! is given to every subsystem ([`Subsystem::load_entity`]) once its column's legacy data is in,
//! as Create's `read` runs before the block entity first ticks.

use super::SUBSYSTEMS;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::platform::{
    BlockEntityLoadAdditionalEvent, BlockEntityPart, BlockEntitySaveAdditionalEvent,
    BlockEntityTypeKey, BlockPart, BlockUpdateFlags, Compound, LevelHost, LevelRef, Registrar, Tag,
};
use create_engine::Block;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

/// What the subsystems write for the block entities of one column, by position.
pub type Entities = BTreeMap<[i32; 3], Compound>;

/// Marks data saved with the fields: what an older version put under the same keys (a drawn
/// filter's id, say) is not read as them, so its column's data stands. Data without it is read
/// unless it came with a column an older version saved (placing with data, `/data` and cloning
/// give a block entity Create's own keys alone, as `loadWithComponents` reads them).
const MARKER: &str = "create:fields";

/// A block entity's fields as last published or loaded, and the block they were written for.
#[derive(Clone, Debug, PartialEq)]
struct Record {
    block: Block,
    fields: Compound,
}

/// Data a block entity loaded: its level and position, its fields, and whether they are known
/// to be them ([`loaded`]).
type Loaded = (LevelRef, [i32; 3], Record, bool);

thread_local! {
    /// Each level's index and game time at its last publication, for the save hook's live fields.
    static CLOCKS: RefCell<HashMap<LevelRef, (usize, i64)>> = RefCell::new(HashMap::new());
    static RECORDS: RefCell<Records> = RefCell::new(Records::default());
    /// Data block entities loaded that the subsystems have not read yet, and whether it is
    /// known to be the fields (saved with the marker, or loaded into an entity that has some).
    static PENDING: RefCell<Vec<Loaded>> = const { RefCell::new(Vec::new()) };
    /// The changes [`give_entity`] made that the game has not told of yet: level, position, the
    /// old state and the new.
    static SWAPS: RefCell<Vec<(usize, [i32; 3], u32, u32)>> = const { RefCell::new(Vec::new()) };
}

/// Adds the saved-fields part to block entity type `kind`: every type of Create's has it.
pub fn attach(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    if let Err(e) = r.block_entity_part(kind, SavedFields) {
        crate::create_log!("[create] the saved-fields part was refused: {e:?}");
    }
}

fn keys<'a>(
    systems: &'a [&'a dyn Subsystem],
    block: Block,
) -> impl Iterator<Item = &'static str> + 'a {
    systems
        .iter()
        .flat_map(move |s| s.saved_keys(block).iter().copied())
        .chain([MARKER])
}

fn own_fields(systems: &[&dyn Subsystem], block: Block, tag: &Compound) -> Compound {
    keys(systems, block)
        .filter_map(|k| Some((k.into(), tag.get(&k.into())?.clone())))
        .collect()
}

struct SavedFields;

#[crate::platform::sunrise_part]
impl BlockPart for SavedFields {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for SavedFields {
    fn block_entity_save_additional(
        &self,
        level: &dyn LevelHost,
        event: &mut BlockEntitySaveAdditionalEvent<'_>,
    ) {
        let block = level
            .block_state(event.pos)
            .and_then(|s| states::level_block(level, s));
        write_record(SUBSYSTEMS, event.level, event.pos, block, event.tag);
    }

    fn block_entity_load_additional(&self, event: &mut BlockEntityLoadAdditionalEvent<'_>) {
        let Some((at, pos, state)) = event
            .subject
            .with_view(|v| (v.level(), v.position(), v.state()))
        else {
            return;
        };
        let level = event.subject.host();
        let Some(block) = states::level_block(level, state) else {
            return;
        };
        let known = RECORDS.with_borrow(|r| r.get(at, pos).is_some());
        let Some((fields, sure)) = loaded(SUBSYSTEMS, block, event.tag, known) else {
            return;
        };
        PENDING.with_borrow_mut(|p| {
            p.retain(|(l, q, _, _)| (*l, *q) != (at, pos));
            p.push((at, pos, Record { block, fields }, sure));
        });
    }
}

/// What `loadAdditional` gives `block`'s subsystems to read from `tag`: its own fields, and
/// whether they are known to be them (saved with the marker, or loaded into an entity that had
/// fields, `known`). None when the tag holds none of them.
fn loaded(
    systems: &[&dyn Subsystem],
    block: Block,
    tag: &Compound,
    known: bool,
) -> Option<(Compound, bool)> {
    let fields = own_fields(systems, block, tag);
    let marker = MARKER.into();
    if !known && fields.keys().all(|k| *k == marker) {
        return None;
    }
    Some((fields, known || tag.contains_key(&marker)))
}

/// Whether loaded fields are read: unless they came without the marker in a column an older
/// version saved (`legacy`), whose block entities held what it drew under the same keys.
fn read(sure: bool, legacy: bool) -> bool {
    sure || !legacy
}

/// `saveAdditional`: the entity's record replaces its block's saved keys (none for an entity
/// without one), unless data it loaded is still to be read (the tag is that data then). Every
/// entity saves the marker, so `/data merge` on one that never had fields is read.
fn write_record(
    systems: &[&dyn Subsystem],
    level: LevelRef,
    pos: [i32; 3],
    block: Option<Block>,
    tag: &mut Compound,
) {
    if PENDING.with_borrow(|p| p.iter().any(|(l, q, _, _)| (*l, *q) == (level, pos))) {
        return;
    }
    let record = RECORDS.with_borrow(|r| r.get(level, pos).cloned());
    let block = record.as_ref().map(|r| r.block).or(block);
    if let Some(block) = block {
        for k in keys(systems, block) {
            tag.remove(&k.into());
        }
    }
    if let Some(record) = record {
        tag.extend(record.fields);
    }
    if let Some(block) = block
        && let Some((dim, now)) = CLOCKS.with_borrow(|c| c.get(&level).copied())
    {
        for s in systems {
            s.live_fields(dim, now, pos, block, tag);
        }
    }
    tag.insert(MARKER.into(), Tag::Byte(1));
}

/// Sets `inner` to `value` in the compound field `outer` of `fields`, when the record holds one.
pub fn patch(fields: &mut Compound, outer: &str, inner: &str, value: Tag) {
    if let Some(Tag::Compound(c)) = fields.get_mut(&outer.into()) {
        c.insert(inner.into(), value);
    }
}

/// The game time `lv` publishes at: what the save hook's live fields are counted from.
pub fn note_clock(lv: &ServerLevel<'_>) {
    let now = lv.game_time();
    CLOCKS.with_borrow_mut(|c| {
        c.insert(lv.level, (lv.dim, now));
    });
}

/// The columns of `lv` holding loaded data still to be read.
pub fn pending_columns(lv: &ServerLevel<'_>) -> Vec<[i32; 2]> {
    let mut columns: Vec<[i32; 2]> = PENDING.with_borrow(|p| {
        p.iter()
            .filter(|(l, _, _, _)| *l == lv.level)
            .map(|(_, q, _, _)| [q[0] >> 4, q[2] >> 4])
            .collect()
    });
    columns.sort_unstable();
    columns.dedup();
    columns
}

/// `SmartBlockEntity.read` for each block entity of column `chunk` of `lv` that loaded data;
/// `legacy`: the column's data is an older version's, so data without the marker is not read.
pub fn load(lv: &mut ServerLevel<'_>, chunk: [i32; 2], legacy: bool) {
    let level = lv.level;
    let loaded: Vec<([i32; 3], Record)> = PENDING.with_borrow_mut(|p| {
        let (mine, rest) = std::mem::take(p)
            .into_iter()
            .partition(|(l, q, _, _)| *l == level && [q[0] >> 4, q[2] >> 4] == chunk);
        *p = rest;
        mine.into_iter()
            .filter(|(_, _, _, sure)| read(*sure, legacy))
            .map(|(_, q, r, _)| (q, r))
            .collect()
    });
    for (pos, record) in loaded {
        for s in SUBSYSTEMS {
            s.load_entity(lv, pos, record.block, &record.fields);
        }
        RECORDS.with_borrow_mut(|r| r.insert(level, pos, record));
    }
}

/// `SmartBlockEntity.write` for column `chunk` of `lv`: each block entity whose fields changed
/// keeps the new ones and is marked for its chunk's next save.
pub fn save(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let mut fresh = Entities::new();
    super::probe::time("entity_data.save_entities", || {
        for s in SUBSYSTEMS {
            s.save_entities(lv, chunk, &mut fresh);
        }
    });
    // Fix 6: the engine keeps the kinetic blocks' states, so only the others ask the host.
    let engine_blocks = super::probe::net_fix(6);
    let dim = lv.dim;
    let fresh: Vec<([i32; 3], Record)> = fresh
        .into_iter()
        .filter_map(|(pos, mut fields)| {
            fields.insert(MARKER.into(), Tag::Byte(1));
            let kept = engine_blocks
                .then(|| with_world(|w| w.block_at(dim, pos)).flatten())
                .flatten();
            let block = match kept {
                Some(block) => block,
                None => {
                    let id = lv.block(pos);
                    with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()?
                }
            };
            Some((pos, Record { block, fields }))
        })
        .collect();
    let dirty = super::probe::time("entity_data.changed", || changed(lv.level, chunk, fresh));
    super::probe::count("entity_data.changed_entities", dirty.len() as u64);
    mark_dirty(lv, dirty);
}

// Never merge a sparse set with merge_column: an omitted position there
// means removal. Validate the complete batch before touching any record.
fn patch_column(
    column: &mut Column,
    entries: BTreeMap<[i32; 3], (Block, Compound)>,
) -> Option<Vec<[i32; 3]>> {
    for (p, (block, fields)) in &entries {
        let old = column.get(p)?;
        if old.block != *block
            || fields.is_empty()
            || !old.fields.contains_key(&MARKER.into())
            || fields.keys().any(|k| !old.fields.contains_key(k))
        {
            return None;
        }
    }
    let mut dirty = vec![];
    for (p, (_, fields)) in entries {
        let record = column.get_mut(&p)?;
        if fields.iter().any(|(k, v)| record.fields.get(k) != Some(v)) {
            record.fields.extend(fields);
            dirty.push(p);
        }
    }
    Some(dirty)
}

pub(super) fn patch_mechanisms(
    lv: &mut ServerLevel<'_>,
    chunk: [i32; 2],
    entries: BTreeMap<[i32; 3], (Block, Compound)>,
) -> Option<usize> {
    let n = entries.len();
    let dirty =
        RECORDS.with_borrow_mut(|r| patch_column(r.0.get_mut(&(lv.level, chunk))?, entries))?;
    let changed = dirty.len();
    super::probe::count("entity_data.patched_positions", n as u64);
    super::probe::count("entity_data.changed_entities", dirty.len() as u64);
    mark_dirty(lv, dirty);
    Some(changed)
}

fn mark_dirty(lv: &mut ServerLevel<'_>, dirty: Vec<[i32; 3]>) {
    let mark = |lv: &mut ServerLevel<'_>, pos| {
        lv.host
            .block_entity(lv.level, pos)
            .is_some_and(|e| e.set_changed(&mut *lv.host).is_ok())
    };
    let missing: Vec<[i32; 3]> = dirty.into_iter().filter(|p| !mark(lv, *p)).collect();
    for pos in missing {
        give_entity(lv, pos);
        if !mark(lv, pos) {
            RECORDS.with_borrow_mut(|r| r.remove(lv.level, pos));
        }
    }
}

/// Blocks a world saved before 2026-12-25 holds without a block entity: they were not in
/// `world::keeps_state`.
fn once_without_entity(block: Block) -> bool {
    matches!(
        block,
        Block::StockLink
            | Block::RedstoneRequester
            | Block::LinearChassis
            | Block::SecondaryLinearChassis
            | Block::RadialChassis
    )
}

/// Gives the block at `pos` that came from an older save without one its block entity. The game
/// makes one only for a block written over another, so a casing takes its place and it comes back
/// at once: no neighbour, client or subsystem is told ([`swapped`]).
fn give_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let id = states::id_or_none(state);
    let block = with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten();
    if !block.is_some_and(once_without_entity) {
        return;
    }
    let Some(casing) = super::trains::default_state(&*lv.host, "create:andesite_casing") else {
        return;
    };
    let other = states::id_or_none(casing);
    let quiet = BlockUpdateFlags::KNOWN_SHAPE
        | BlockUpdateFlags::SUPPRESS_DROPS
        | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS
        | BlockUpdateFlags::SKIP_ON_PLACE;
    let dim = lv.dim;
    SWAPS.with_borrow_mut(|s| s.extend([(dim, pos, id, other), (dim, pos, other, id)]));
    let gone = lv.set_state(pos, casing, quiet);
    if !gone || !lv.set_state(pos, state, quiet) {
        crate::create_log!("[create] no block entity for {block:?} at {pos:?}");
        SWAPS.with_borrow_mut(|s| s.retain(|(d, p, _, _)| (*d, *p) != (dim, pos)));
    }
}

/// Whether the change of `pos` from state `old` to `new` is one of [`give_entity`]'s, which
/// leaves the block as it was: nobody is to hear of it. Each is answered once.
pub fn swapped(dim: usize, pos: [i32; 3], old: u32, new: u32) -> bool {
    SWAPS.with_borrow_mut(|s| {
        let found = s.iter().position(|w| *w == (dim, pos, old, new));
        found.map(|i| s.remove(i)).is_some()
    })
}

type Column = BTreeMap<[i32; 3], Record>;

fn changed(level: LevelRef, chunk: [i32; 2], fresh: Vec<([i32; 3], Record)>) -> Vec<[i32; 3]> {
    let live = super::probe::net_fix(7);
    RECORDS.with_borrow_mut(|r| {
        let key = (level, chunk);
        if fresh.is_empty() && !r.0.contains_key(&key) {
            return Vec::new();
        }
        let column = r.0.entry(key).or_default();
        super::probe::count("entity_data.records_scanned", column.len() as u64);
        merge_column(column, fresh, live)
    })
}

// Entities already arrive in position order. Walk both sides once without
// a second hash table. A missing record clears its fields exactly once.
// Column-only invalidations still require a complete subsystem snapshot.
fn merge_column(column: &mut Column, fresh: Vec<([i32; 3], Record)>, live: bool) -> Vec<[i32; 3]> {
    debug_assert!(fresh.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let mut incoming = fresh.into_iter().peekable();
    let mut dirty = Vec::new();
    let mut added = Vec::new();
    for (&pos, old) in column.iter_mut() {
        while incoming.peek().is_some_and(|(p, _)| *p < pos) {
            added.push(incoming.next().unwrap());
        }
        let new = match incoming.next_if(|(p, _)| *p == pos) {
            Some((_, record)) => record,
            None if old.fields.is_empty() => continue,
            None => Record {
                block: old.block,
                fields: Compound::new(),
            },
        };
        if *old == new {
            continue;
        }
        let counts = !(live && only_live_keys_differ(old, &new));
        if super::probe::on() {
            if counts {
                count_changed_keys(old, &new);
            } else {
                super::probe::count("entity_data.live_only", 1);
            }
        }
        *old = new;
        if counts {
            dirty.push(pos);
        }
    }
    let before = dirty.len();
    for (pos, record) in added.into_iter().chain(incoming) {
        if !record.fields.is_empty() {
            column.insert(pos, record);
            dirty.push(pos);
        }
    }
    if dirty.len() != before {
        dirty.sort_unstable();
    }
    dirty
}

/// The value of `key` in the record last published for the block entity at `pos` of `level`.
pub fn published(level: LevelRef, pos: [i32; 3], key: &str) -> Option<Tag> {
    RECORDS.with_borrow(|r| r.get(level, pos)?.fields.get(&key.into()).cloned())
}

/// Whether `old` and `new` are records of one block that differ only in keys its subsystems'
/// `live_fields` write at every save (`Subsystem::live_keys`).
fn only_live_keys_differ(old: &Record, new: &Record) -> bool {
    if old.block != new.block {
        return false;
    }
    let live = |k: &crate::platform::JavaString| {
        SUBSYSTEMS.iter().any(|s| {
            s.live_keys(new.block)
                .iter()
                .any(|l| k.0.iter().copied().eq(l.encode_utf16()))
        })
    };
    old.fields
        .iter()
        .all(|(k, v)| new.fields.get(k) == Some(v) || live(k))
        && new
            .fields
            .iter()
            .all(|(k, _)| old.fields.contains_key(k) || live(k))
}

/// The probe's count of the fields that made `old` and `new` differ, by key and block: what
/// marks a block entity changed at each flush of its column.
fn count_changed_keys(old: &Record, new: &Record) {
    let block = format!("{:?}", new.block);
    for (k, v) in old.fields.iter() {
        if new.fields.get(k) != Some(v) {
            super::probe::count_keyed("entity_data.changed_key", &k.to_string_lossy(), &block, 1);
        }
    }
    for k in new.fields.keys() {
        if !old.fields.contains_key(k) {
            super::probe::count_keyed("entity_data.changed_key", &k.to_string_lossy(), &block, 1);
        }
    }
}

/// The records published, by level and column, so a column's save looks at its own block
/// entities only.
#[derive(Default)]
struct Records(HashMap<(LevelRef, [i32; 2]), Column>);

impl Records {
    fn column_of(pos: [i32; 3]) -> [i32; 2] {
        [pos[0] >> 4, pos[2] >> 4]
    }

    fn get(&self, level: LevelRef, pos: [i32; 3]) -> Option<&Record> {
        self.0.get(&(level, Self::column_of(pos)))?.get(&pos)
    }

    fn insert(&mut self, level: LevelRef, pos: [i32; 3], record: Record) {
        let column = self.0.entry((level, Self::column_of(pos))).or_default();
        column.insert(pos, record);
    }

    fn remove(&mut self, level: LevelRef, pos: [i32; 3]) {
        let key = (level, Self::column_of(pos));
        if let Some(column) = self.0.get_mut(&key) {
            column.remove(&pos);
            if column.is_empty() {
                self.0.remove(&key);
            }
        }
    }

    fn remove_column(&mut self, level: LevelRef, chunk: [i32; 2]) {
        self.0.remove(&(level, chunk));
    }
}

/// Splits column data whose lists hold compounds of block entities, each with its position under
/// `pos_key`, into the entities' fields: for each `(list, key)` of `names`, the entries of `list`
/// at a position, without it, are the list under `key` of the entity there.
pub fn split(lists: &Compound, pos_key: &str, names: &[(&str, &str)], out: &mut Entities) {
    for (list, key) in names {
        let Some(Tag::List(entries)) = lists.get(&(*list).into()) else {
            continue;
        };
        for entry in entries {
            let Tag::Compound(c) = entry else {
                continue;
            };
            let mut c = c.clone();
            let Some(Tag::IntArray(p)) = c.remove(&pos_key.into()) else {
                continue;
            };
            let Ok(pos) = <[i32; 3]>::try_from(p.as_slice()) else {
                continue;
            };
            let fields = out.entry(pos).or_default();
            if let Tag::List(l) = fields
                .entry((*key).into())
                .or_insert_with(|| Tag::List(Vec::new()))
            {
                l.push(Tag::Compound(c));
            }
        }
    }
}

/// What [`split`] took from column data for the block entity at `pos`, as column data again
/// (its entries at `pos`), for the column's reader.
pub fn join(tag: &Compound, pos: [i32; 3], pos_key: &str, names: &[(&str, &str)]) -> Compound {
    names
        .iter()
        .filter_map(|(list, key)| {
            let Tag::List(entries) = tag.get(&(*key).into())? else {
                return None;
            };
            let entries = entries
                .iter()
                .filter_map(|e| {
                    let Tag::Compound(c) = e else { return None };
                    let mut c = c.clone();
                    c.insert(pos_key.into(), Tag::IntArray(pos.to_vec()));
                    Some(Tag::Compound(c))
                })
                .collect();
            Some(((*list).into(), Tag::List(entries)))
        })
        .collect()
}

/// Column `chunk` of `level` left: its block entities were saved with it.
pub fn column_unloaded(level: LevelRef, chunk: [i32; 2]) {
    let outside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] != chunk;
    RECORDS.with_borrow_mut(|r| r.remove_column(level, chunk));
    PENDING.with_borrow_mut(|p| p.retain(|(l, q, _, _)| *l != level || outside(q)));
}

/// The world closed.
pub fn clear() {
    CLOCKS.with_borrow_mut(HashMap::clear);
    RECORDS.with_borrow_mut(|r| r.0.clear());
    PENDING.with_borrow_mut(Vec::clear);
    SWAPS.with_borrow_mut(Vec::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_update_is_atomic_and_preserves_unmentioned_records_and_keys() {
        let a = [0, 1, 0];
        let b = [1, 2, 3];
        let block = Block::FluidPipe;
        let fields = |n| Compound::from([("Connections".into(), Tag::Int(n))]);
        let mut record = Record {
            block,
            fields: fields(1),
        };
        record.fields.insert(MARKER.into(), Tag::Byte(1));
        record.fields.insert("Other".into(), Tag::Int(42));
        let mut column = Column::from([(a, record.clone()), (b, record.clone())]);
        let before = column.clone();
        let mut edits = BTreeMap::from([
            (a, (block, fields(2))),
            (b, (Block::MechanicalPump, fields(3))),
        ]);
        assert!(patch_column(&mut column, edits.clone()).is_none());
        assert_eq!(column, before);
        edits.remove(&b);
        assert_eq!(patch_column(&mut column, edits.clone()), Some(vec![a]));
        assert_eq!(patch_column(&mut column, edits), Some(vec![]));
        assert_eq!(column[&b], record);
        assert_eq!(column[&a].fields.get(&"Other".into()), Some(&Tag::Int(42)));
        assert_eq!(
            column[&a].fields.get(&"Connections".into()),
            Some(&Tag::Int(2))
        );
    }

    #[test]
    fn ordered_delta_matches_full_snapshot_across_removal_and_replacement() {
        let mut column = Column::new();
        let mut reference = Column::new();
        for tick in 0..100 {
            let fresh: Vec<_> = (0..64)
                .filter(|i| (i + tick) % 11 != 0)
                .map(|i| {
                    let block = if i == tick {
                        Block::Basin
                    } else {
                        Block::Millstone
                    };
                    let n = if i % 7 == 0 { tick } else { i };
                    (
                        [0, i, 0],
                        Record {
                            block,
                            fields: Compound::from([("key".into(), Tag::Int(n))]),
                        },
                    )
                })
                .collect();
            let mut next = reference.clone();
            for record in next.values_mut() {
                record.fields.clear();
            }
            next.extend(fresh.clone());
            let expected: Vec<_> = next
                .iter()
                .filter_map(|(p, r)| (reference.get(p) != Some(r)).then_some(*p))
                .collect();
            assert_eq!(merge_column(&mut column, fresh, false), expected);
            assert_eq!(column, next);
            reference = next;
        }
        assert!(!merge_column(&mut column, vec![], true).is_empty());
        assert!(merge_column(&mut column, vec![], true).is_empty());
    }

    #[test]
    fn saved_fields_never_share_a_key_with_what_clients_are_sent() {
        let synced: std::collections::HashSet<&str> = SUBSYSTEMS
            .iter()
            .flat_map(|s| s.synced_keys().iter().copied())
            .collect();
        for block in Block::ALL {
            let valve = create_engine::dye::is_valve_handle(block);
            for key in keys(SUBSYSTEMS, block) {
                let handle_only = key == super::super::sources::handles::SCROLL_VALUE;
                if handle_only && !valve {
                    continue;
                }
                assert!(!synced.contains(key), "{block:?} saves synced key {key}");
            }
        }
    }

    #[test]
    fn a_swap_is_hidden_once_and_other_changes_are_not() {
        SWAPS.with_borrow_mut(|s| s.extend([(0, [1, 64, 1], 7, 2), (0, [1, 64, 1], 2, 7)]));
        assert!(!swapped(0, [1, 64, 1], 7, 0));
        assert!(!swapped(1, [1, 64, 1], 7, 2));
        assert!(swapped(0, [1, 64, 1], 7, 2) && swapped(0, [1, 64, 1], 2, 7));
        assert!(!swapped(0, [1, 64, 1], 7, 2));
    }

    #[test]
    fn data_placed_without_the_marker_is_read_outside_an_older_column() {
        let filter = Tag::Compound(Compound::from([(
            "id".into(),
            Tag::String("minecraft:diamond".into()),
        )]));
        // `block_entity_data` on an item: Create's keys alone, as `loadWithComponents` reads them.
        let placed = Compound::from([
            ("id".into(), Tag::String("create:kinetic".into())),
            ("Filter".into(), filter.clone()),
        ]);
        let (fields, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &placed, false).unwrap();
        assert_eq!(fields.get(&"Filter".into()), Some(&filter));
        assert!(fields.get(&"id".into()).is_none());
        assert!(!sure);
        assert!(read(sure, false));
        assert!(!read(sure, true));
        // Saved with the fields, or loaded into an entity that had them: always read.
        let mut saved = placed.clone();
        saved.insert(MARKER.into(), Tag::Byte(1));
        let (_, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &saved, false).unwrap();
        assert!(sure && read(sure, true));
        let (_, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &placed, true).unwrap();
        assert!(sure && read(sure, true));
        // Nothing of the block's own: nothing to read.
        let other = Compound::from([("id".into(), Tag::String("create:kinetic".into()))]);
        assert!(loaded(SUBSYSTEMS, Block::BrassFunnel, &other, false).is_none());
        let marked = Compound::from([(MARKER.into(), Tag::Byte(1))]);
        assert!(loaded(SUBSYSTEMS, Block::BrassFunnel, &marked, false).is_none());
    }

    /// `MillstoneBlockEntity.write` saves its `Timer`, so a millstone's milling goes on after a
    /// reload: the field is its block entity's own, read back with the rest.
    #[test]
    fn a_millstone_reads_back_its_timer() {
        let saved = Compound::from([
            ("id".into(), Tag::String("create:kinetic".into())),
            ("Timer".into(), Tag::Int(87)),
            (MARKER.into(), Tag::Byte(1)),
        ]);
        let (fields, sure) = loaded(SUBSYSTEMS, Block::Millstone, &saved, false).unwrap();
        assert!(sure);
        assert_eq!(fields.get(&"Timer".into()), Some(&Tag::Int(87)));
        // Not another block's.
        assert!(
            loaded(SUBSYSTEMS, Block::Basin, &saved, false)
                .is_none_or(|(f, _)| !f.contains_key(&"Timer".into()))
        );
    }
}
