//! Level.blockEntityTickers registration order, with an indexed chute view.
//! Hash lookups and doubly linked slots make registration/removal O(1) on average;
//! column unload visits only that column. Walks borrow no world and copy no entries.
//! S2 (`KUBACHE_SCHED`): the entities awake, in the same order, for a walk that visits only them.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    All,
    /// Chutes and smart chutes (`ChuteBlockEntity.tick`).
    Chute,
}

#[derive(Clone, Copy, Default)]
struct Links {
    previous: Option<usize>,
    next: Option<usize>,
}

struct Slot {
    pos: Pos,
    sequence: u64,
    live: bool,
    view: Option<View>,
    links: [Links; 2],
    /// In [`BlockEntityOrder::awake`].
    awake: bool,
}

#[derive(Default)]
struct List {
    first: Option<usize>,
    last: Option<usize>,
}

#[derive(Default)]
pub(crate) struct BlockEntityOrder {
    positions: HashMap<Pos, usize>,
    columns: HashMap<(i32, i32), HashSet<Pos>>,
    slots: Vec<Slot>,
    free: Vec<usize>,
    lists: [List; 2],
    /// The entities whose turns a walk of the awake visits, by sequence: all of them but those
    /// put to sleep ([`BlockEntityOrder::sleep`]) until woken.
    awake: BTreeMap<u64, usize>,
    sequence: u64,
    /// Slots removed during a walk retain their forward links until all walks end.
    /// This lease prevents reuse while a paused walk could still reference them.
    walks: Rc<()>,
}

impl BlockEntityOrder {
    pub(crate) fn register(&mut self, pos: Pos, view: Option<View>) -> u64 {
        if let Some(&index) = self.positions.get(&pos) {
            return self.slots[index].sequence;
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("entity order exhausted");
        let slot = Slot {
            pos,
            sequence: self.sequence,
            live: true,
            view,
            links: [Links::default(); 2],
            awake: true,
        };
        let index = if Rc::strong_count(&self.walks) == 1 {
            self.free.pop()
        } else {
            None
        };
        let index = match index {
            Some(index) => {
                self.slots[index] = slot;
                index
            }
            None => {
                self.slots.push(slot);
                self.slots.len() - 1
            }
        };
        for view in [Some(View::All), view].into_iter().flatten() {
            let v = view as usize;
            let last = self.lists[v].last;
            self.slots[index].links[v].previous = last;
            if let Some(last) = last {
                self.slots[last].links[v].next = Some(index);
            } else {
                self.lists[v].first = Some(index);
            }
            self.lists[v].last = Some(index);
        }
        self.positions.insert(pos, index);
        self.awake.insert(self.sequence, index);
        self.columns
            .entry((pos[0] >> 4, pos[2] >> 4))
            .or_default()
            .insert(pos);
        self.sequence
    }

    pub(crate) fn registration_order(&self, pos: Pos) -> Option<u64> {
        self.positions
            .get(&pos)
            .map(|&index| self.slots[index].sequence)
    }

    pub(crate) fn remove(&mut self, pos: Pos) {
        let Some(index) = self.positions.remove(&pos) else {
            return;
        };
        for view in [Some(View::All), self.slots[index].view]
            .into_iter()
            .flatten()
        {
            let v = view as usize;
            let Links { previous, next } = self.slots[index].links[v];
            if let Some(previous) = previous {
                self.slots[previous].links[v].next = next;
            } else {
                self.lists[v].first = next;
            }
            if let Some(next) = next {
                self.slots[next].links[v].previous = previous;
            } else {
                self.lists[v].last = previous;
            }
        }
        self.slots[index].live = false;
        if self.slots[index].awake {
            self.slots[index].awake = false;
            self.awake.remove(&self.slots[index].sequence);
        }
        self.free.push(index);
        let column = (pos[0] >> 4, pos[2] >> 4);
        if let Some(positions) = self.columns.get_mut(&column) {
            positions.remove(&pos);
            if positions.is_empty() {
                self.columns.remove(&column);
            }
        }
    }

    pub(crate) fn unload(&mut self, cx: i32, cz: i32) {
        if let Some(positions) = self.columns.remove(&(cx, cz)) {
            for pos in positions {
                self.remove(pos);
            }
        }
    }

    /// Walk the registration prefix ending at an existing entity, without collecting it.
    pub(crate) fn walk_through(&self, view: View, pos: Pos) -> Walk {
        let mut walk = self.walk(view);
        walk.end = self.registration_order(pos).unwrap_or(0);
        walk
    }

    pub(crate) fn walk(&self, view: View) -> Walk {
        Walk {
            next: self.lists[view as usize].first,
            end: self.sequence,
            view,
            lease: Some(self.walks.clone()),
            awake: None,
        }
    }

    /// A walk of the awake entities in registration order: one woken before its turn has it,
    /// one put to sleep before its turn does not, later registrations wait as in [`Self::walk`].
    pub(crate) fn walk_awake(&self) -> Walk {
        Walk {
            next: None,
            end: self.sequence,
            view: View::All,
            lease: Some(self.walks.clone()),
            awake: Some(0),
        }
    }

    /// Takes the entity at `pos` out of the walks of the awake: its sequence, None if it is
    /// not registered or already asleep.
    pub(crate) fn sleep(&mut self, pos: Pos) -> Option<u64> {
        let &index = self.positions.get(&pos)?;
        let slot = &mut self.slots[index];
        if !slot.awake {
            return None;
        }
        slot.awake = false;
        self.awake.remove(&slot.sequence);
        Some(slot.sequence)
    }

    /// Puts the registered entity at `pos` back among the awake: whether it was asleep.
    pub(crate) fn wake(&mut self, pos: Pos) -> bool {
        let Some(&index) = self.positions.get(&pos) else {
            return false;
        };
        let slot = &mut self.slots[index];
        if slot.awake {
            return false;
        }
        slot.awake = true;
        self.awake.insert(slot.sequence, index);
        true
    }

    /// How many entities are awake.
    #[cfg(test)]
    pub(crate) fn awake_len(&self) -> usize {
        self.awake.len()
    }

    /// The sleeping entities among every `step`-th slot from `first`: a slice of them to look
    /// at, with their sequence.
    pub(crate) fn asleep_slice(
        &self,
        first: usize,
        step: usize,
    ) -> impl Iterator<Item = (Pos, u64)> + '_ {
        self.slots
            .iter()
            .skip(first)
            .step_by(step.max(1))
            .filter(|s| s.live && !s.awake)
            .map(|s| (s.pos, s.sequence))
    }
}

/// A resumable walk excludes later registrations and skips entities removed before their turn.
/// Removed slots keep their successor, so deleting the next entity cannot truncate the walk.
pub(crate) struct Walk {
    next: Option<usize>,
    end: u64,
    view: View,
    lease: Option<Rc<()>>,
    /// A walk of the awake ([`BlockEntityOrder::walk_awake`]): the sequence of the entity it
    /// gave last (0 before the first).
    awake: Option<u64>,
}

impl Walk {
    /// The sequence of the entity a walk of the awake gave last: those before it have had their
    /// turn in it, visited or asleep. 0 for other walks.
    pub(crate) fn sequence(&self) -> u64 {
        self.awake.unwrap_or(0)
    }

    pub(crate) fn next(&mut self, order: &BlockEntityOrder) -> Option<Pos> {
        if let Some(cursor) = self.awake {
            let next = (cursor < self.end)
                .then(|| order.awake.range(cursor + 1..=self.end).next())
                .flatten();
            let Some((&sequence, &index)) = next else {
                self.awake = Some(self.end);
                self.lease = None;
                return None;
            };
            self.awake = Some(sequence);
            return Some(order.slots[index].pos);
        }
        while let Some(index) = self.next {
            let slot = &order.slots[index];
            if slot.sequence > self.end {
                self.next = None;
                self.lease = None;
                return None;
            }
            self.next = slot.links[self.view as usize].next;
            if slot.live {
                return Some(slot.pos);
            }
        }
        self.lease = None;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positions(order: &BlockEntityOrder, view: View) -> Vec<Pos> {
        let mut walk = order.walk(view);
        std::iter::from_fn(|| walk.next(order)).collect()
    }

    fn awake(order: &BlockEntityOrder) -> Vec<Pos> {
        let mut walk = order.walk_awake();
        std::iter::from_fn(|| walk.next(order)).collect()
    }

    /// S2: the walk of the awake keeps registration order and skips the sleeping; one woken
    /// ahead of the walk has its turn in it, one woken behind it waits for the next walk.
    #[test]
    fn a_walk_of_the_awake_skips_the_sleeping_in_order() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c, d) = ([0, 0, 0], [1, 0, 0], [2, 0, 0], [3, 0, 0]);
        for pos in [a, b, c, d] {
            order.register(pos, None);
        }
        assert_eq!(awake(&order), [a, b, c, d]);
        assert_eq!(order.sleep(b), order.registration_order(b));
        assert_eq!(order.sleep(b), None, "already asleep");
        order.sleep(d);
        assert_eq!(awake(&order), [a, c]);
        assert_eq!(positions(&order, View::All), [a, b, c, d]);
        assert_eq!(order.awake_len(), 2);
        // Woken ahead of the walk, and behind it.
        let mut walk = order.walk_awake();
        assert_eq!(walk.next(&order), Some(a));
        assert_eq!(walk.sequence(), order.registration_order(a).unwrap());
        assert!(order.wake(d));
        assert!(!order.wake(d), "already awake");
        assert_eq!(walk.next(&order), Some(c));
        assert!(order.wake(b));
        assert_eq!(walk.next(&order), Some(d));
        // Asleep before its turn: skipped; registered during the walk: waits.
        order.register([4, 0, 0], None);
        assert_eq!(walk.next(&order), None);
        assert_eq!(awake(&order), [a, b, c, d, [4, 0, 0]]);
        let asleep: Vec<_> = order.asleep_slice(0, 1).map(|(p, _)| p).collect();
        assert!(asleep.is_empty(), "{asleep:?}");
        // Removed asleep, registered again: awake, at the end.
        order.sleep(a);
        assert_eq!(
            order.asleep_slice(0, 1).map(|(p, _)| p).collect::<Vec<_>>(),
            [a]
        );
        order.remove(a);
        assert_eq!(order.asleep_slice(0, 1).count(), 0);
        order.register(a, None);
        assert_eq!(awake(&order), [b, c, d, [4, 0, 0], a]);
        order.sleep(c);
        order.unload(0, 0);
        assert_eq!(awake(&order), Vec::<Pos>::new());
        assert!(!order.wake(c), "unloaded");
    }

    #[test]
    fn prefix_walk_keeps_its_boundary_when_the_target_is_replaced() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c) = ([0, 0, 0], [1, 0, 0], [2, 0, 0]);
        for pos in [a, b, c] {
            order.register(pos, None);
        }
        let mut prefix = order.walk_through(View::All, b);
        assert_eq!(prefix.next(&order), Some(a));
        order.remove(b);
        order.register(b, None);
        assert_eq!(prefix.next(&order), None);
        let mut prefix = order.walk_through(View::All, b);
        assert_eq!(prefix.next(&order), Some(a));
        assert_eq!(prefix.next(&order), Some(c));
        assert_eq!(prefix.next(&order), Some(b));
        assert_eq!(prefix.next(&order), None);
    }

    #[test]
    fn state_change_keeps_slot_and_replacement_registers_at_end() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c) = ([0, 0, 0], [1, 0, 0], [2, 0, 0]);
        let sequence = order.register(a, Some(View::Chute));
        order.register(b, None);
        order.register(c, Some(View::Chute));
        assert_eq!(order.register(a, Some(View::Chute)), sequence);
        assert_eq!(positions(&order, View::All), [a, b, c]);
        order.remove(a);
        assert!(order.register(a, Some(View::Chute)) > sequence);
        assert_eq!(positions(&order, View::All), [b, c, a]);
        assert_eq!(positions(&order, View::Chute), [c, a]);
    }

    #[test]
    fn paused_walk_survives_removal_replacement_and_unload() {
        let mut order = BlockEntityOrder::default();
        let (a, b, c, d) = ([0, 0, 0], [1, 0, 0], [16, 0, 0], [-1, 0, -1]);
        for p in [a, b, c, d] {
            order.register(p, Some(View::Chute));
        }
        let mut walk = order.walk(View::Chute);
        assert_eq!(walk.next(&order), Some(a));
        order.unload(0, 0);
        order.register(b, Some(View::Chute));
        assert_eq!(walk.next(&order), Some(c));
        order.remove(c);
        assert_eq!(walk.next(&order), Some(d));
        assert_eq!(walk.next(&order), None);
        drop(walk);
        let slots = order.slots.len();
        order.register(a, Some(View::Chute));
        assert_eq!(order.slots.len(), slots, "reuse slots after walks end");
        assert!(order.registration_order(a).unwrap() > order.registration_order(b).unwrap());
        order.unload(-1, -1);
        assert_eq!(positions(&order, View::All), [b, a]);
    }
}
