//! Per-column plant deadlines. Vanilla block ticks save a relative delay and
//! pause during unload. These timestamps stay on the world's game-time axis.
//! ChunkExtras.root is retained by the column codec, including on a server
//! that has not opted into this policy.
use super::{BlockPos, BlockStateId, Chunk, ChunkExtras, ChunkPos, Tag};

use sunrise_world::level::Life;

const KEY: &str = "kubache:farm_v1";
/// The clocks of plants under a growth policy. A chunk has only one of the two.
const LIVES: &str = "kubache:farm_v2";
type Entry = (BlockPos, i64, i32);

pub(super) fn save(extras: &mut ChunkExtras, entries: Vec<Entry>) {
    extras.root.remove(&LIVES.into());
    if entries.is_empty() {
        extras.root.remove(&KEY.into());
        return;
    }
    let mut words = Vec::with_capacity(entries.len() * 3);
    for (pos, due, period) in entries {
        words.extend([pos.pack(), due, i64::from(period)]);
    }
    extras.root.insert(KEY.into(), Tag::LongArray(words));
}

pub(super) fn save_lives(extras: &mut ChunkExtras, lives: Vec<Life>) {
    extras.root.remove(&KEY.into());
    if lives.is_empty() {
        extras.root.remove(&LIVES.into());
        return;
    }
    let mut words = Vec::with_capacity(lives.len() * 5);
    for life in lives {
        let harm = life.harm.clamp(0, i64::from(i32::MAX));
        let policy = harm << 32 | i64::from(life.note as u32);
        let period = i64::from(life.period);
        words.extend([life.pos.pack(), life.mark, life.left, period, policy]);
    }
    extras.root.insert(LIVES.into(), Tag::LongArray(words));
}

fn decode_lives(chunk: &Chunk, plant: &impl Fn(BlockStateId) -> bool) -> Option<Vec<Life>> {
    let Tag::LongArray(words) = chunk.saved.as_ref()?.root.get(&LIVES.into())? else {
        return None;
    };
    let (rows, []) = words.as_chunks::<5>() else {
        return None;
    };
    if rows.is_empty() || rows.len() > chunk.sections.len() * 4096 {
        return None;
    }
    let column = ChunkPos::new(chunk.x, chunk.z);
    let mut lives = Vec::with_capacity(rows.len());
    for &[pos, mark, left, period, policy] in rows {
        let pos = BlockPos::unpack(pos);
        let period = i32::try_from(period).ok()?;
        if pos.chunk() != column
            || chunk.section_index(pos.y).is_none()
            || period < -1
            || (period == 0) != (mark == i64::MIN)
            || !(-1..=i64::from(period.max(-1))).contains(&left)
            || policy < 0
        {
            return None;
        }
        if plant(chunk.block(pos.x, pos.y, pos.z)) {
            let (harm, note) = (policy >> 32, policy as i32);
            lives.push(Life {
                pos,
                mark,
                left,
                period,
                harm,
                note,
            });
        }
    }
    Some(lives)
}

/// The clocks for a growth policy, and whether they are new. Deadlines from a world without one
/// go on from now; plants that had none, like ripe ones, start anew.
pub(super) fn restore_lives(
    chunk: &Chunk,
    plant: impl Fn(BlockStateId) -> bool,
    now: i64,
) -> (Vec<Life>, bool) {
    if let Some(lives) = decode_lives(chunk, &plant) {
        return (lives, false);
    }
    let old = decode(chunk, &plant).unwrap_or_default();
    let mut old: std::collections::HashMap<_, _> = old
        .into_iter()
        .map(|(pos, due, period)| (pos, (due, period)))
        .collect();
    let life = |pos| match old.remove(&pos) {
        Some((due, period)) if period != 0 => Life {
            mark: now,
            left: match period {
                -1 => -1,
                _ => due.saturating_sub(now).clamp(0, i64::from(period)),
            },
            period,
            ..Life::unseen(pos)
        },
        _ => Life::unseen(pos),
    };
    let lives: Vec<_> = chunk.blocks_where(&plant).into_iter().map(life).collect();
    let is_new = !lives.is_empty();
    (lives, is_new)
}

fn decode(chunk: &Chunk, plant: &impl Fn(BlockStateId) -> bool) -> Option<Vec<Entry>> {
    let Tag::LongArray(words) = chunk.saved.as_ref()?.root.get(&KEY.into())? else {
        return None;
    };
    if words.is_empty() || words.len() % 3 != 0 || words.len() / 3 > chunk.sections.len() * 4096 {
        return None;
    }
    let column = ChunkPos::new(chunk.x, chunk.z);
    let mut entries = Vec::with_capacity(words.len() / 3);
    for row in words.chunks_exact(3) {
        let pos = BlockPos::unpack(row[0]);
        let due = row[1];
        let period = i32::try_from(row[2]).ok()?;
        if pos.chunk() != column
            || chunk.section_index(pos.y).is_none()
            || period < -1
            || (period == 0) != (due == i64::MIN)
        {
            return None;
        }
        if plant(chunk.block(pos.x, pos.y, pos.z)) {
            entries.push((pos, due, period));
        }
    }
    Some(entries)
}

/// A world created before the policy has no timestamps. Seed at the current
/// age, with no credit for time before the first observation. blocks_where
/// skips whole sections whose palettes contain no supported plant.
pub(super) fn restore(chunk: &Chunk, plant: impl Fn(BlockStateId) -> bool) -> (Vec<Entry>, bool) {
    if let Some(entries) = decode(chunk, &plant) {
        return (entries, false);
    }
    // Saved with a growth policy that is gone.
    if let Some(lives) = decode_lives(chunk, &plant) {
        let entry = |life: Life| match life.left {
            _ if life.period == 0 => (life.pos, i64::MIN, 0),
            -1 => (life.pos, life.mark, -1),
            left => (life.pos, life.mark.saturating_add(left), life.period),
        };
        return (lives.into_iter().map(entry).collect(), true);
    }
    let positions = chunk.blocks_where(plant);
    let discovered = !positions.is_empty();
    let entries = positions
        .into_iter()
        .map(|pos| (pos, i64::MIN, 0))
        .collect();
    (entries, discovered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use sunrise_core::nbt::{Limits, NamedTag, read_named, write_named};

    fn planted() -> (Chunk, BlockPos) {
        let mut chunk = Chunk::empty(-2, 1);
        let pos = BlockPos::new(-19, -10, 28);
        chunk.set(pos.x, pos.y, pos.z, 1);
        (chunk, pos)
    }

    #[test]
    fn old_column_starts_at_its_current_stage_then_keeps_absolute_deadlines() {
        let (mut chunk, pos) = planted();
        let plant = |id: BlockStateId| id.0 == 1;
        assert_eq!(restore(&chunk, plant), (vec![(pos, i64::MIN, 0)], true));
        let mut extras = ChunkExtras::default();
        for (due, period) in [(i64::MIN, 0), (12_000, 4096), (97_000, -1)] {
            let entries = vec![(pos, due, period)];
            save(&mut extras, entries.clone());
            let root = NamedTag {
                name: "".into(),
                tag: Tag::Compound(extras.root),
            };
            let bytes = write_named(&root, Limits::default()).unwrap();
            let (decoded, _) = read_named(&bytes, Limits::default()).unwrap();
            let Tag::Compound(root) = decoded.tag else {
                panic!("expected a chunk root")
            };
            extras.root = root;
            chunk.saved = Some(Arc::new(extras.clone()));
            assert_eq!(restore(&chunk, plant), (entries, false));
        }
        chunk.set(pos.x, pos.y, pos.z, 0);
        assert_eq!(restore(&chunk, plant), (vec![], false));
        save(&mut extras, vec![]);
        assert!(!extras.root.contains_key(&KEY.into()));
    }

    fn saved(chunk: &mut Chunk, key: &str, words: Vec<i64>) {
        let mut extras = ChunkExtras::default();
        extras.root.insert(key.into(), Tag::LongArray(words));
        chunk.saved = Some(Arc::new(extras));
    }

    #[test]
    fn lives_come_back_as_they_were_saved() {
        let (mut chunk, pos) = planted();
        let plant = |id: BlockStateId| id.0 == 1;
        let life = |mark, left, period, harm, note| Life {
            pos,
            mark,
            left,
            period,
            harm,
            note,
        };
        for life in [
            life(-5, 4000, 4096, 23_999, i32::MIN),
            life(1 << 40, -1, -1, i64::from(i32::MAX), -1),
            Life::unseen(pos),
        ] {
            let mut extras = ChunkExtras::default();
            save(&mut extras, vec![(pos, 5, 200)]);
            save_lives(&mut extras, vec![life]);
            assert!(!extras.root.contains_key(&KEY.into()));
            chunk.saved = Some(Arc::new(extras.clone()));
            assert_eq!(restore_lives(&chunk, plant, 77), (vec![life], false));
            save(&mut extras, vec![(pos, 5, 200)]);
            assert!(!extras.root.contains_key(&LIVES.into()));
        }
    }

    #[test]
    fn deadlines_become_lives_and_ripe_plants_get_one() {
        let (mut chunk, pos) = planted();
        let ripe = pos.offset(1, 0, 0);
        chunk.set(ripe.x, ripe.y, ripe.z, 1);
        let plant = |id: BlockStateId| id.0 == 1;
        let expected = [
            ((5000, 4096), (1000, 4000)),
            ((900, 4096), (1000, 0)),
            ((99_000, 4096), (1000, 4096)),
            ((1100, -1), (1000, -1)),
        ];
        for ((due, period), (mark, left)) in expected {
            saved(&mut chunk, KEY, vec![pos.pack(), due, i64::from(period)]);
            let (lives, is_new) = restore_lives(&chunk, plant, 1000);
            assert!(is_new && lives.len() == 2);
            let find = |pos| *lives.iter().find(|life| life.pos == pos).unwrap();
            let life = find(pos);
            assert_eq!((life.mark, life.left, life.period), (mark, left, period));
            assert_eq!(find(ripe), Life::unseen(ripe));
        }
    }

    #[test]
    fn without_the_policy_lives_become_deadlines() {
        let (mut chunk, pos) = planted();
        let plant = |id: BlockStateId| id.0 == 1;
        for (row, entry) in [
            ([1000, 300, 4096], (pos, 1300, 4096)),
            ([1000, -1, -1], (pos, 1000, -1)),
            ([i64::MIN, -1, 0], (pos, i64::MIN, 0)),
        ] {
            let [mark, left, period] = row;
            saved(
                &mut chunk,
                LIVES,
                vec![pos.pack(), mark, left, period, 5 << 32],
            );
            assert_eq!(restore(&chunk, plant), (vec![entry], true));
        }
    }

    #[test]
    fn damaged_lives_are_not_believed() {
        let (mut chunk, pos) = planted();
        let here = pos.pack();
        for words in [
            vec![pos.offset(16, 0, 0).pack(), 1, 2, 200, 0],
            vec![here, 1, 2, 200],
            vec![here, 1, 2, i64::MAX, 0],
            vec![here, 1, 201, 200, 0],
            vec![here, 1, -2, 200, 0],
            vec![here, 1, 2, 200, -1],
            vec![here, 1, -1, 0, 0],
            vec![here, 1, 2, 200, 0, here, 1, 201, 200, 0],
        ] {
            saved(&mut chunk, LIVES, words);
            let restored = restore_lives(&chunk, |id| id.0 == 1, 50);
            assert_eq!(restored, (vec![Life::unseen(pos)], true));
        }
    }

    #[test]
    fn foreign_or_malformed_deadlines_cannot_grow_another_column() {
        let (mut chunk, pos) = planted();
        for words in [
            vec![pos.offset(16, 0, 0).pack(), 1, 200],
            vec![pos.pack(), 1],
            vec![pos.pack(), 1, i64::MAX],
            vec![pos.pack(), 1, 0],
        ] {
            let mut extras = ChunkExtras::default();
            extras.root.insert(KEY.into(), Tag::LongArray(words));
            chunk.saved = Some(Arc::new(extras));
            assert_eq!(
                restore(&chunk, |id| id.0 == 1),
                (vec![(pos, i64::MIN, 0)], true)
            );
        }
    }
}
