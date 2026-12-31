//! One alarm per connected component. Keys are local to a dimension.
//! No world handles and no callbacks while the queue is borrowed.
use crate::Pos;
use std::collections::{BTreeMap, BTreeSet};

mod closed;
pub use closed::{ClosedCircuit, ClosedReport};
mod fuel;
pub use fuel::{Burn, Tank};
mod plant;
mod pumps;
pub use plant::{Circuit, Motor, Prefix, autonomous_ticks, horizon};
pub use pumps::{Pump, Pumped};

struct Entry<T> {
    members: BTreeSet<Pos>,
    through: Option<u64>,
    value: T,
}
pub struct Schedule<T> {
    entries: BTreeMap<Pos, Entry<T>>,
    owner: BTreeMap<Pos, Pos>,
    alarms: BTreeSet<(u64, Pos)>,
}
impl<T> Default for Schedule<T> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            owner: BTreeMap::new(),
            alarms: BTreeSet::new(),
        }
    }
}
impl<T> Schedule<T> {
    /// None means asleep until an external event. Reject overlaps atomically.
    pub fn park(
        &mut self,
        members: BTreeSet<Pos>,
        through: Option<u64>,
        value: T,
    ) -> Result<(), T> {
        let Some(&id) = members.first() else {
            return Err(value);
        };
        if members.iter().any(|p| self.owner.contains_key(p)) {
            return Err(value);
        }
        for &p in &members {
            self.owner.insert(p, id);
        }
        if let Some(t) = through {
            self.alarms.insert((t, id));
        }
        self.entries.insert(
            id,
            Entry {
                members,
                through,
                value,
            },
        );
        Ok(())
    }
    pub fn get(&self, p: Pos) -> Option<&T> {
        Some(&self.entries.get(self.owner.get(&p)?)?.value)
    }
    pub fn get_mut(&mut self, p: Pos) -> Option<&mut T> {
        Some(&mut self.entries.get_mut(self.owner.get(&p)?)?.value)
    }
    pub fn next(&self) -> Option<u64> {
        self.alarms.first().map(|a| a.0)
    }
    pub fn take(&mut self, p: Pos) -> Option<T> {
        let id = *self.owner.get(&p)?;
        let e = self.entries.remove(&id)?;
        if let Some(t) = e.through {
            self.alarms.remove(&(t, id));
        }
        for m in e.members {
            self.owner.remove(&m);
        }
        Some(e.value)
    }
    pub fn due(&mut self, now: u64) -> Option<(u64, T)> {
        let &(t, id) = self.alarms.first()?;
        if t > now {
            return None;
        }
        Some((t, self.take(id)?))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_alarm_per_group_and_atomic_external_wake() {
        let mut q = Schedule::default();
        for x in 0..10000 {
            q.park([[x, 0, 0]].into(), None, x).unwrap();
        }
        let a = [0, 1, 0];
        let b = [1, 1, 0];
        q.park([a, b].into(), Some(5), 11).unwrap();
        assert_eq!(q.park([b, [0, 2, 0]].into(), Some(1), 15), Err(15));
        assert!(q.get([0, 2, 0]).is_none());
        assert_eq!(q.next(), Some(5));
        assert_eq!(q.take(b), Some(11));
        assert_eq!(q.take(a), None);
        q.park([a].into(), Some(9), 21).unwrap();
        q.park([b].into(), Some(9), 22).unwrap();
        assert_eq!(q.due(8), None);
        assert_eq!(q.due(9), Some((9, 21)));
        assert_eq!(q.due(12), Some((9, 22)));
        assert_eq!(q.due(u64::MAX), None);
        assert_eq!(q.take([9999, 0, 0]), Some(9999));
    }
}
