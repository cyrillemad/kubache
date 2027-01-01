//! Discover the whole connected component, including competing consumers
//! and fuel producers. This is a read-only plan, never another inventory.
use super::{Error, Plant, partition};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug)]
pub enum Drive {
    Unknown,
    Fixed,
    /// Buffer feeding the engine and first known change of its running state.
    /// The tank itself belongs to the engine, not the supply buffer.
    Engine {
        supply: usize,
        change: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum Port {
    Unknown,
    Owned,
    /// Shared drop buffer with verified geometry and a finite capacity.
    /// Arrival is absolute. None means no items currently in flight.
    Air {
        arrival: Option<u64>,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub operations: BTreeSet<usize>,
    pub buffers: BTreeSet<usize>,
    pub fuel: BTreeSet<usize>,
    pub air: BTreeSet<usize>,
    pub empty: BTreeSet<usize>,
    pub full: BTreeSet<usize>,
    pub next: Option<u64>,
}

impl Plan {
    fn schedule(&mut self, at: Option<u64>) {
        self.next = self.next.into_iter().chain(at).min();
    }
    /// Rebuild before a change to any member, including currently idle ones.
    pub fn affected(&self, operations: &[usize], buffers: &[usize]) -> bool {
        operations.iter().any(|i| self.operations.contains(i))
            || buffers.iter().any(|i| self.buffers.contains(i))
    }
}

impl Plant {
    // Power connects scheduling domains even when the sole interaction
    // between their material clocks is an externally scheduled fuel event.
    fn coupled(&self, drives: &[Drive], ports: &[Port]) -> Option<Vec<Vec<usize>>> {
        if drives.len() != self.jobs.len() || ports.len() != self.bins.len() {
            return None;
        }
        Some(partition::components(
            self.graph.ops.iter().zip(drives).map(|(op, drive)| {
                let fuel = match *drive {
                    Drive::Engine { supply, .. } => Some(supply),
                    _ => None,
                };
                op.resources().chain(fuel)
            }),
        ))
    }

    /// Build all wake groups in one pass. Every endpoint must be confirmed.
    /// For partially known sites use discover on the component of interest.
    pub fn discover_all(&self, drives: &[Drive], ports: &[Port]) -> Option<Vec<Plan>> {
        self.coupled(drives, ports)?
            .into_iter()
            .map(|members| self.plan(&members, drives, ports))
            .collect()
    }

    /// Unknown endpoints fail closed only in the component being inspected.
    /// IDs are indices into this exact graph, never matched by item name.
    pub fn discover(&self, seed: usize, drives: &[Drive], ports: &[Port]) -> Option<Plan> {
        let members = self
            .coupled(drives, ports)?
            .into_iter()
            .find(|g| g.binary_search(&seed).is_ok())?;
        self.plan(&members, drives, ports)
    }

    fn plan(&self, members: &[usize], drives: &[Drive], ports: &[Port]) -> Option<Plan> {
        let mut plan = Plan::default();
        for &i in members {
            plan.operations.insert(i);
            let op = &self.graph.ops[i];
            let j = self.jobs[i];
            let fuel = match drives[i] {
                Drive::Unknown => return None,
                Drive::Fixed => None,
                Drive::Engine { supply, change } => {
                    if !matches!(ports.get(supply)?, Port::Owned) {
                        return None;
                    }
                    plan.fuel.insert(supply);
                    plan.schedule(change.map(|t| t.max(self.now)));
                    Some(supply)
                }
            };
            for b in op.resources().chain(fuel) {
                if !plan.buffers.insert(b) {
                    continue;
                }
                match ports[b] {
                    Port::Unknown => return None,
                    Port::Owned => {}
                    Port::Air { arrival } => {
                        plan.air.insert(b);
                        plan.schedule(arrival.map(|t| t.max(self.now)));
                    }
                }
            }
            if j.remaining == 0 {
                for &(b, n) in &op.inputs {
                    if self.bins[b].available < n {
                        plan.empty.insert(b);
                    }
                }
                let (b, n) = op.output;
                let bin = self.bins[b];
                if self.graph.buffers[b].capacity - bin.available - bin.reserved < n {
                    plan.full.insert(b);
                }
            }
            if j.powered && (j.remaining > 0 || self.ready(op)) {
                plan.schedule(self.now.checked_add(u64::from(j.remaining.max(1))));
            }
        }
        Some(plan)
    }

    /// Transfer only completed supply to a matching shadow tank, at a
    /// confirmed transfer event. No prediction of pump rate or pipe order.
    pub fn refuel(
        &mut self,
        b: usize,
        key: &str,
        tank: &mut u32,
        capacity: u32,
        limit: u32,
    ) -> Result<u32, Error> {
        let buffer = self.graph.buffers.get(b).ok_or(Error::InvalidTransfer)?;
        if buffer.key != key || *tank > capacity {
            return Err(Error::InvalidTransfer);
        }
        let n = self.bins[b]
            .available
            .min(u64::from(limit.min(capacity - *tank))) as u32;
        if n > 0 {
            self.take(b, u64::from(n))?;
            *tank += n;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Buffer, Graph, Operation};
    fn plant() -> Plant {
        let bins = ["ore", "plate", "oil", "diesel", "stone", "sand"].map(|k| Buffer {
            key: k.into(),
            capacity: 4,
        });
        let ops = [(0, 1), (2, 3), (4, 5)].map(|(from, to)| Operation {
            inputs: vec![(from, 1)],
            output: (to, 1),
            ticks: 3,
        });
        Graph::new(bins.into(), ops.into()).unwrap().start(0)
    }
    #[test]
    fn fuel_line_wakes_idle_consumer_and_never_credits_unfinished_fuel() {
        let mut p = plant();
        p.insert(2, 1).unwrap();
        p.insert(0, 1).unwrap();
        p.set_power(0, false).unwrap();
        let d = [
            Drive::Engine {
                supply: 3,
                change: None,
            },
            Drive::Fixed,
            Drive::Unknown,
        ];
        let mut ports = [Port::Owned; 6];
        ports[5] = Port::Unknown;
        let plan = p.discover(0, &d, &ports).unwrap();
        assert_eq!(plan.operations, BTreeSet::from([0, 1]));
        assert!(plan.affected(&[], &[2]) && !plan.affected(&[2], &[4]));
        assert_eq!(plan.next, Some(1));
        p.advance_to(2).unwrap();
        assert_eq!(p.discover(0, &d, &ports).unwrap().next, Some(3));
        let mut tank = 0;
        assert_eq!(p.refuel(3, "diesel", &mut tank, 4, 1), Ok(0));
        p.advance_to(3).unwrap();
        assert_eq!(
            p.refuel(3, "water", &mut tank, 4, 1),
            Err(Error::InvalidTransfer)
        );
        assert_eq!(p.refuel(3, "diesel", &mut tank, 4, 1), Ok(1));
        assert_eq!(p.refuel(3, "diesel", &mut tank, 4, 1), Ok(0));
        assert_eq!(tank, 1);
        p.set_power(0, true).unwrap();
        p.advance_to(6).unwrap();
        assert_eq!(p.stocks()[1].available, 1);
        ports[2] = Port::Unknown;
        assert!(p.discover(0, &d, &ports).is_none());
    }
    #[test]
    fn competing_consumers_and_air_arrivals_change_the_wake_time() {
        let mut p = plant();
        p.insert(1, 4).unwrap();
        let mut d = [
            Drive::Engine {
                supply: 3,
                change: Some(20),
            },
            Drive::Fixed,
            Drive::Engine {
                supply: 3,
                change: Some(8),
            },
        ];
        let mut ports = [Port::Owned; 6];
        ports[5] = Port::Air { arrival: Some(5) };
        let plan = p.discover(0, &d, &ports).unwrap();
        assert_eq!(plan.next, Some(5));
        assert!(plan.full.contains(&1) && plan.empty.contains(&0));
        ports[5] = Port::Air { arrival: None };
        assert_eq!(p.discover(0, &d, &ports).unwrap().next, Some(8));
        d[1] = Drive::Unknown;
        assert!(p.discover(0, &d, &ports).is_none());
    }
}
