//! Item keys to small numbers, per world (design 4.2).
//!
//! The reference counts are kept by the bookkeeping of instances on lines and in queues. A key
//! whose count reached zero stays known until `sweep` (called when the world is saved) frees its
//! number for reuse.

use rustc_hash::FxHashMap;

use crate::ids::ItemId;

pub struct Interner {
    /// Key of each number; None for a freed number.
    keys: Vec<Option<Box<str>>>,
    /// References to each number.
    refs: Vec<u32>,
    /// Key to number, for every number not freed.
    ids: FxHashMap<Box<str>, ItemId>,
    /// Freed numbers, highest first, so the lowest is reused first.
    free: Vec<ItemId>,
}

impl Default for Interner {
    fn default() -> Self {
        Self::new()
    }
}

impl Interner {
    pub fn new() -> Self {
        Interner {
            keys: Vec::new(),
            refs: Vec::new(),
            ids: FxHashMap::default(),
            free: Vec::new(),
        }
    }

    /// The number of `key`, with one more reference. A new key takes a freed number, or the next.
    pub fn intern(&mut self, key: &str) -> ItemId {
        if let Some(&id) = self.ids.get(key) {
            self.refs[id.0 as usize] += 1;
            return id;
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.keys[id.0 as usize] = Some(key.into());
                self.refs[id.0 as usize] = 1;
                id
            }
            None => {
                let id =
                    ItemId(u32::try_from(self.keys.len()).expect("more than u32::MAX item keys"));
                self.keys.push(Some(key.into()));
                self.refs.push(1);
                id
            }
        };
        self.ids.insert(key.into(), id);
        id
    }

    /// One more reference to `id`.
    pub fn retain(&mut self, id: ItemId) {
        debug_assert!(self.is_live(id), "retain of a freed item id {id:?}");
        self.refs[id.0 as usize] += 1;
    }

    /// One reference fewer to `id`. Below zero is a bookkeeping bug: a panic in debug builds; in
    /// release the count stays at zero.
    pub fn release(&mut self, id: ItemId) {
        debug_assert!(self.is_live(id), "release of a freed item id {id:?}");
        let refs = &mut self.refs[id.0 as usize];
        debug_assert!(*refs > 0, "release of item id {id:?} with no references");
        *refs = refs.saturating_sub(1);
    }

    /// The key of `id`. Panics for a freed or never given number.
    pub fn key(&self, id: ItemId) -> &str {
        self.keys
            .get(id.0 as usize)
            .and_then(|k| k.as_deref())
            .unwrap_or_else(|| panic!("no key for item id {id:?}"))
    }

    /// References to `id`; 0 for a freed or never given number.
    pub fn refs(&self, id: ItemId) -> u32 {
        if self.is_live(id) {
            self.refs[id.0 as usize]
        } else {
            0
        }
    }

    /// Frees every number with no references and returns them, lowest first.
    pub fn sweep(&mut self) -> Vec<ItemId> {
        let mut swept = Vec::new();
        for (index, key) in self.keys.iter_mut().enumerate() {
            if self.refs[index] == 0
                && let Some(key) = key.take()
            {
                self.ids.remove(&key);
                swept.push(ItemId(index as u32));
            }
        }
        self.free.extend(swept.iter().copied());
        self.free.sort_unstable_by(|a, b| b.cmp(a));
        swept
    }

    fn is_live(&self, id: ItemId) -> bool {
        matches!(self.keys.get(id.0 as usize), Some(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_same_id_and_counts_refs() {
        let mut i = Interner::new();
        let a = i.intern("minecraft:iron_ingot");
        let b = i.intern("minecraft:iron_ingot");
        assert_eq!(a, b);
        assert_eq!(i.refs(a), 2);
        assert_eq!(i.key(a), "minecraft:iron_ingot");
    }

    #[test]
    fn swept_id_is_reused_for_a_new_key() {
        let mut i = Interner::new();
        let a = i.intern("a");
        i.release(a);
        assert_eq!(i.sweep(), vec![a]);
        let b = i.intern("b");
        assert_eq!(b, a);
        assert_eq!(i.key(b), "b");
    }

    #[test]
    fn sweep_keeps_referenced_ids() {
        let mut i = Interner::new();
        let a = i.intern("a");
        assert!(i.sweep().is_empty());
        assert_eq!(i.key(a), "a");
    }

    #[test]
    fn long_package_key_round_trips() {
        let key = format!("create:package#{}", "ab".repeat(4096)); // 8192+ bytes, like NAME_MAX
        let mut i = Interner::new();
        let a = i.intern(&key);
        assert_eq!(i.key(a), key);
    }
}
