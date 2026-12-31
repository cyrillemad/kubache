//! Observe a single isolated stack over consecutive collinear belts. A
//! forecast never reserves an entrance, changes a stack or wakes a line.
use super::{CreateWorld, LineId, LineShape, Pos, Record, RemoveReason, Store, Uid};
use crate::glue::probe::count;
use create_engine::{belt::HANDOFF_EXTRA, kinetics::Dir};
use factory::{Ending, Slope, math::transport::TravelTimes};
use std::collections::{BTreeSet, HashMap, VecDeque};

struct Section {
    shape: LineShape,
    speed: f32,
    direction: Dir,
    insert: bool,
}

impl Section {
    fn known(s: &Store, line: LineId) -> Option<Self> {
        let (points, ending) = s.lines.observed_points(line)?;
        let shape = s.lines.shape(line);
        let speed = s.lines.speed(line);
        if points.machines | points.funnels | points.tunnels != 0
            || shape.slope != Slope::Horizontal
            || !(2..=32).contains(&shape.length)
            || !(1.0 / 480.0..0.5).contains(&speed.abs())
        {
            return None;
        }
        let facing = match shape.facing {
            factory::Dir::South => Dir::South,
            factory::Dir::North => Dir::North,
            factory::Dir::East => Dir::East,
            factory::Dir::West => Dir::West,
            _ => return None,
        };
        let direction = if speed > 0. {
            facing
        } else {
            facing.opposite()
        };
        Some(Self {
            shape,
            speed,
            direction,
            insert: ending == Some(Ending::Insert),
        })
    }

    fn offset(&self, steps: i32) -> Option<Pos> {
        let mut p = self.shape.controller;
        for (x, delta) in p.iter_mut().zip(self.direction.offset()) {
            *x = x.checked_add(steps * delta)?;
        }
        Some(p)
    }

    fn entrance(&self) -> Option<Pos> {
        self.offset(if self.speed > 0. {
            0
        } else {
            1 - i32::from(self.shape.length)
        })
    }

    fn past_end(&self) -> Option<Pos> {
        self.offset(if self.speed > 0. {
            i32::from(self.shape.length)
        } else {
            1
        })
    }

    fn entry(&self) -> f32 {
        if self.speed > 0. {
            -HANDOFF_EXTRA
        } else {
            f32::from(self.shape.length) + HANDOFF_EXTRA
        }
    }
}

struct Hop {
    from: LineId,
    to: LineId,
    at: u64,
    entry: f32,
}

struct Trip {
    key: String,
    count: u8,
    uid: Uid,
    landing: bool,
    hops: VecDeque<Hop>,
}

impl Trip {
    fn deadline(&self) -> u64 {
        self.hops[0].at + u64::from(self.landing)
    }

    // After a successful transfer the source UID is dead. Verify the
    // deferred arrival before following the destination's new UID.
    fn transfer(&mut self, s: &Store, now: u64, line: LineId, uid: Uid) -> bool {
        let hop = &self.hops[0];
        if self.landing || hop.at != now || line != hop.from || uid != self.uid {
            return false;
        }
        let Some([(next, item)]) = s.queued(hop.to) else {
            return false;
        };
        if item.position != hop.entry
            || item.item != self.key
            || item.count != self.count
            || item.locked
        {
            return false;
        }
        self.uid = *next;
        self.landing = true;
        true
    }
}

#[derive(Default)]
pub(crate) struct Tracker {
    serial: u64,
    watching: HashMap<LineId, u64>,
    trips: HashMap<u64, Trip>,
    due: BTreeSet<(u64, u64)>,
    #[cfg(test)]
    pub(crate) stats: Stats,
}

#[cfg(test)]
#[derive(Default, Debug)]
pub(crate) struct Stats {
    pub(crate) started: u64,
    pub(crate) cancelled: u64,
    pub(crate) matched: u64,
    pub(crate) missed: u64,
    pub(crate) hops: usize,
    pub(crate) spans: usize,
    pub(crate) arrival: u64,
}

impl Tracker {
    fn start(&mut self, now: u64, s: &Store, w: &CreateWorld, dim: usize, mut line: LineId) {
        if self.watching.contains_key(&line) {
            return;
        }
        let Some(mut section) = Section::known(s, line) else {
            return;
        };
        let mut items = s.lines.items(line);
        let Some(item) = items.next() else { return };
        if items.next().is_some()
            || item.locked
            || item.count == 0
            || !matches!(s.queued(line), Some([]))
        {
            return;
        }
        let mut pos = item.pos;
        let mut at = now;
        let mut times = TravelTimes::default();
        let mut hops = VecDeque::new();
        // Strictly monotone along the same axis. No world queries or graph
        // scans: only loaded controllers already observed by the normal tick.
        while section.insert {
            let Some(p) = section.past_end() else { break };
            let Some(c) = super::super::phase::controller_at(w, dim, p) else {
                break;
            };
            let Some(to) = s.line_of(c) else { break };
            let Some(next) = Section::known(s, to) else {
                break;
            };
            if next.direction != section.direction
                || next.entrance() != Some(p)
                || self.watching.contains_key(&to)
                || s.lines.items(to).next().is_some()
                || !matches!(s.queued(to), Some([]))
            {
                break;
            }
            let Some(duration) = times.handoff(section.shape.length, section.speed, pos) else {
                break;
            };
            let Some(end) = at
                .checked_add(u64::from(duration))
                .filter(|&t| t < u64::MAX)
            else {
                return;
            };
            at = end;
            pos = next.entry();
            hops.push_back(Hop {
                from: line,
                to,
                at,
                entry: pos,
            });
            line = to;
            section = next;
        }
        if hops.len() < 2 {
            return;
        }
        self.serial += 1;
        let id = self.serial;
        for h in &hops {
            self.watching.insert(h.from, id);
        }
        self.watching.insert(line, id);
        count("factory.route_started", 1);
        crate::glue::probe::peak("factory.route_eta_ticks", at + 1 - now);
        count("factory.route_hops", hops.len() as u64);
        count("factory.route_spans", times.distinct_spans() as u64);
        #[cfg(test)]
        {
            self.stats.started += 1;
            self.stats.hops = hops.len();
            self.stats.spans = times.distinct_spans();
            self.stats.arrival = at + 1;
        }
        let trip = Trip {
            key: s.interner.key(item.item).to_owned(),
            count: item.count,
            uid: item.uid,
            landing: false,
            hops,
        };
        self.due.insert((trip.deadline(), id));
        self.trips.insert(id, trip);
    }

    fn drop_trip(&mut self, id: u64, missed: bool) {
        let trip = self.trips.remove(&id).unwrap();
        self.due.remove(&(trip.deadline(), id));
        self.watching.remove(&trip.hops[0].from);
        for hop in trip.hops {
            self.watching.remove(&hop.to);
        }
        if missed {
            count("factory.route_missed", 1);
            #[cfg(test)]
            {
                self.stats.missed += 1;
            }
        } else {
            count("factory.route_cancelled", 1);
            #[cfg(test)]
            {
                self.stats.cancelled += 1;
            }
        }
    }

    pub(crate) fn execute(&self, now: u64, s: &mut Store) -> usize {
        if self.trips.is_empty() {
            return 0;
        }
        s.lines.project_routes(|line, uid| {
            let trip = self.trips.get(self.watching.get(&line)?)?;
            let h = trip.hops.front()?;
            if trip.landing || trip.uid != uid || h.from != line {
                return None;
            }
            u32::try_from(h.at.checked_sub(now)?.checked_sub(1)?).ok()
        })
    }

    pub(crate) fn cancel(&mut self, line: LineId) {
        if let Some(&id) = self.watching.get(&line) {
            self.drop_trip(id, false);
        }
    }

    pub(crate) fn observe(
        &mut self,
        now: u64,
        s: &Store,
        w: &CreateWorld,
        dim: usize,
        records: &[Record],
    ) {
        // Revoke before processing hand-offs, regardless of record order.
        for r in records {
            match *r {
                Record::Speed { line, .. }
                | Record::Reshaped { line }
                | Record::Locked { line, .. }
                | Record::Unlocked { line, .. }
                | Record::CountChanged { line, .. } => self.cancel(line),
                Record::Removed { line, reason, .. } if reason != RemoveReason::ToWorld => {
                    self.cancel(line)
                }
                _ => {}
            }
        }
        for r in records {
            match *r {
                Record::Removed {
                    line,
                    uid,
                    reason: RemoveReason::ToWorld,
                } => {
                    let Some(&id) = self.watching.get(&line) else {
                        continue;
                    };
                    let trip = self.trips.get_mut(&id).unwrap();
                    if !trip.transfer(s, now, line, uid) {
                        self.drop_trip(id, true);
                        continue;
                    }
                    self.due.remove(&(now, id));
                    self.due.insert((trip.deadline(), id));
                }
                Record::Inserted {
                    line,
                    uid,
                    pos,
                    count: amount,
                    ..
                } => {
                    let Some(&id) = self.watching.get(&line) else {
                        continue;
                    };
                    let trip = self.trips.get_mut(&id).unwrap();
                    let h = &trip.hops[0];
                    if !trip.landing || h.to != line || uid != trip.uid {
                        self.drop_trip(id, false);
                        continue;
                    }
                    if trip.deadline() != now || h.entry != pos || trip.count != amount {
                        self.drop_trip(id, true);
                        continue;
                    }
                    self.due.remove(&(now, id));
                    self.watching.remove(&h.from);
                    trip.hops.pop_front();
                    trip.landing = false;
                    count("factory.route_confirmed_hops", 1);
                    if trip.hops.is_empty() {
                        self.watching.remove(&line);
                        self.trips.remove(&id);
                        count("factory.route_matched", 1);
                        #[cfg(test)]
                        {
                            self.stats.matched += 1;
                        }
                    } else {
                        self.due.insert((trip.deadline(), id));
                    }
                }
                _ => {}
            }
        }
        while let Some(&(at, id)) = self.due.first() {
            if at > now {
                break;
            }
            self.drop_trip(id, true);
        }
        // A hand-off from a feeder can start the first plain section.
        // Existing trips already watch their receiving line. After a speed
        // change use the actual position at the end of this phase.
        for r in records {
            match *r {
                Record::Inserted { line, .. } => self.start(now, s, w, dim, line),
                Record::Speed { line, speed } if speed != 0. => self.start(now, s, w, dim, line),
                _ => {}
            }
        }
    }
}
