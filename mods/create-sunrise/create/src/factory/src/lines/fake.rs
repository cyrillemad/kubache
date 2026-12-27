//! A scripted world for the line tests: fixed answers per segment, counts of every call, and a
//! tally of what the world took off lines and gave back, for the conservation checks.

use rustc_hash::FxHashMap;

use crate::ids::{ItemId, LineId};
use crate::lines::{ItemView, NewItem};
use crate::surroundings::{Ending, FunnelOnBelt, Points, Process, Surroundings, TunnelStep};

/// What a machine over a segment answers.
#[derive(Clone, Debug)]
pub(crate) enum Machine {
    /// Holds an arriving item, then turns it into `outputs` after `ticks` held ticks.
    Press { ticks: u32, outputs: Vec<NewItem> },
    /// Consumes what arrives.
    Eat,
}

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Calls {
    pub ending: u32,
    pub insert: u32,
    pub process: u32,
    pub tunnel: u32,
    pub funnel: u32,
    pub funnel_insert: u32,
    pub points: u32,
    pub eject: u32,
}

pub(crate) struct Fake {
    pub ending: Ending,
    /// Most `insert_at_end` takes per call.
    pub end_takes: u8,
    pub funnels: FxHashMap<u8, (FunnelOnBelt, u8)>,
    /// Answer of the tunnel over a segment: step and how much of the item it takes.
    pub tunnels: FxHashMap<u8, (TunnelStep, u8)>,
    pub machines: FxHashMap<u8, Machine>,
    pub points: Option<Points>,
    /// Ticks each machine has held its item.
    held_for: FxHashMap<u8, u32>,
    /// What the world took off lines, per key.
    pub took: FxHashMap<ItemId, u64>,
    /// What the world put back onto lines (machine outputs), per key.
    pub gave: FxHashMap<ItemId, u64>,
    pub ejected: Vec<ItemView>,
    pub calls: Calls,
}

impl Fake {
    pub fn new(ending: Ending) -> Fake {
        Fake {
            ending,
            end_takes: 0,
            funnels: FxHashMap::default(),
            tunnels: FxHashMap::default(),
            machines: FxHashMap::default(),
            points: None,
            held_for: FxHashMap::default(),
            took: FxHashMap::default(),
            gave: FxHashMap::default(),
            ejected: Vec::new(),
            calls: Calls::default(),
        }
    }

    fn take(&mut self, item: ItemId, n: u8) {
        *self.took.entry(item).or_default() += u64::from(n);
    }
}

impl Surroundings for Fake {
    fn ending(&mut self, _: LineId) -> Ending {
        self.calls.ending += 1;
        self.ending
    }

    fn insert_at_end(&mut self, _: LineId, item: &ItemView) -> u8 {
        self.calls.insert += 1;
        let n = item.count.min(self.end_takes);
        self.take(item.item, n);
        n
    }

    fn process(
        &mut self,
        _: LineId,
        segment: u8,
        item: &ItemView,
        locked: bool,
    ) -> Option<Process> {
        self.calls.process += 1;
        match self.machines.get(&segment)?.clone() {
            Machine::Eat => {
                self.take(item.item, item.count);
                Some(Process::Remove)
            }
            Machine::Press { ticks, outputs } => {
                if !locked {
                    self.held_for.insert(segment, 0);
                    return Some(Process::Hold);
                }
                let held = self.held_for.entry(segment).or_default();
                *held += 1;
                if *held < ticks {
                    return Some(Process::Hold);
                }
                self.held_for.remove(&segment);
                self.take(item.item, item.count);
                for o in &outputs {
                    *self.gave.entry(o.item).or_default() += u64::from(o.count);
                }
                Some(Process::Convert {
                    held: None,
                    outputs,
                })
            }
        }
    }

    fn eject(&mut self, _: LineId, item: &ItemView) {
        self.calls.eject += 1;
        self.take(item.item, item.count);
        self.ejected.push(*item);
    }

    fn tunnel(&mut self, _: LineId, segment: u8, item: &ItemView) -> (TunnelStep, u8) {
        self.calls.tunnel += 1;
        let Some(&(step, takes)) = self.tunnels.get(&segment) else {
            return (TunnelStep::Pass, 0);
        };
        let n = takes.min(item.count);
        self.take(item.item, n);
        (step, n)
    }

    fn funnel(&mut self, _: LineId, segment: u8) -> Option<FunnelOnBelt> {
        self.calls.funnel += 1;
        self.funnels.get(&segment).map(|f| f.0)
    }

    fn funnel_insert(&mut self, _: LineId, segment: u8, item: &ItemView) -> u8 {
        self.calls.funnel_insert += 1;
        let takes = self.funnels.get(&segment).map_or(0, |f| f.1);
        let n = takes.min(item.count);
        self.take(item.item, n);
        n
    }

    fn points(&mut self, _: LineId) -> Points {
        self.calls.points += 1;
        self.points.unwrap_or(Points::ALL)
    }
}
