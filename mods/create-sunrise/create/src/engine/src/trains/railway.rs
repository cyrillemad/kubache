//! The railway (`GlobalRailwayManager`): the track, stations and signals the world has, the graph built
//! from them, its trains and the tick that runs them.

use super::collision::Crash;
use super::motion::Event;
use super::observers::{OBSERVER_KEEP_ALIVE, ObserverBlock};
use super::signals::{Occupancy, SignalBlock, SignalState};
use super::status::Status;
use super::train::{Run, TrainOnTrack};
use crate::bezier::Vec3;
use crate::network::{Network, Place, SignalType};
use crate::schedule::{Inputs, Order, Schedule, station_matches};
use crate::track::TrackShape;
use crate::track_curves::Curves;
use std::collections::HashMap;

/// GlobalStation's name until one is given.
pub const DEFAULT_STATION_NAME: &str = "Track Station";

/// The railway (`GlobalRailwayManager`): its track, stations (with their names) and signals as
/// the world has them, the graph built from them (again only when they or the curves change),
/// its trains and its signals' states (worked out after the trains move, and when signals
/// change).
#[derive(Debug, Default)]
pub struct Railway {
    pub tracks: HashMap<Place, TrackShape>,
    /// Each portal track and the track in the other level it is bound to (the block entity's
    /// `boundLocation`).
    pub portals: HashMap<Place, Place>,
    /// The tracks a removed portal track was bound to, for the glue to destroy without drops
    /// (`TrackBlockEntity.remove`).
    pub partners_gone: Vec<Place>,
    pub stations: HashMap<Place, String>,
    pub signals: HashMap<Place, SignalBlock>,
    /// What each station, signal and track observer picked with its item
    /// (`TrackTargetingBehaviour`), as its block entity keeps it; one with none binds to the
    /// track beside it.
    pub targets: HashMap<Place, crate::network::Target>,
    /// Stations in assembly mode (`StationBlock.ASSEMBLING`), each with its assembly
    /// direction (a unit along x or z from its track); no train is sent to them.
    pub assembling: HashMap<Place, [i32; 3]>,
    /// `Train.currentStation` of each orphaned train (by id): the station it stood at when its
    /// track went, which is its station again once it is back on the track
    /// (`getCurrentStation` finds it on the graph again). Not saved.
    pub orphan_stations: HashMap<u32, Place>,
    /// The name of the train last taken apart at a station (`lastDisassembledTrainName`),
    /// given to the next one assembled there.
    pub prev_train_names: HashMap<Place, String>,
    /// The schedule a station holds (`getAutoSchedule`), given to each train arriving there;
    /// those of stations taken away, for the glue to drop.
    pub auto_schedules: HashMap<Place, Schedule>,
    pub dropped_schedules: Vec<(Place, Schedule)>,
    /// Stations taken away, for the glue to drop their map markers.
    pub removed_stations: Vec<Place>,
    /// A station's markers on filled maps, by map id (`MapItemSavedDataMixin`'s table).
    pub station_markers: HashMap<i32, Vec<crate::station_map::Marker>>,
    /// The level's day time and the stations with a redstone signal, as the glue read them
    /// before the tick (the schedules' `TimeOfDayCondition`, `StationPoweredCondition`).
    pub day_time: i64,
    pub powered: std::collections::HashSet<Place>,
    pub trains: Vec<TrainOnTrack>,
    pub net: Network,
    pub occupancy: Occupancy,
    /// Each boundary side's state (`cachedStates`), and each signal block's light as clients
    /// were last told (its side's state); `lights_changed` holds the blocks to tell them of (None: the
    /// signal is gone).
    pub states: Vec<[SignalState; 2]>,
    pub lights: HashMap<Place, SignalState>,
    pub lights_changed: Vec<(Place, Option<SignalState>)>,
    /// `SignalBlockEntity.switchToRedAfterTrainEntered`: ticks each signal block that turned
    /// green or yellow still refuses to show red (15 from the change). Not saved.
    pub red_hold: HashMap<Place, u8>,
    /// Trains that met this tick (`collideWithOtherTrains`), for the glue's blast and awards.
    pub crashes: Vec<Crash>,
    /// Track observers as the world has them, the observers each train stands over as of its
    /// last move (`occupiedObservers`), and the observers whose `powered` must change.
    pub observers: HashMap<Place, ObserverBlock>,
    pub(super) occupied: HashMap<u32, Vec<Place>>,
    pub observer_changes: Vec<(Place, bool)>,
    pub(super) observers_active: bool,
    pub(super) dirty: bool,
    pub(super) signals_dirty: bool,
    /// The stations whose train was present as of `present_changes` last asked.
    pub(super) present_seen: std::collections::HashSet<Place>,
    /// The revision of each level's curves the graph was built from, by level index.
    curves_seen: Vec<u64>,
    /// The server's train speeds, standard and powered (`CTrains`), as the glue read them.
    pub speeds: super::fuel::Speeds,
    /// What trains tell their owners (`TrainStatus`), by train id, for the glue to say.
    pub statuses: Vec<(u32, Status)>,
    /// `Train.carriageWaitingForChunks`: by train id, the carriage whose seated player is about
    /// to ride into chunks that do not tick yet; the glue sets it before each tick (as
    /// `alignEntity` does), and the train moves no distance while it is set. Not saved.
    pub waiting_for_chunks: HashMap<u32, usize>,
}

impl Railway {
    pub fn set_track(&mut self, pos: Place, shape: TrackShape) {
        if self.tracks.insert(pos, shape) != Some(shape) {
            self.dirty = true;
        }
    }

    /// A portal track bound to a track of another level, or unbound (`bind`).
    pub fn set_portal(&mut self, pos: Place, bound: Option<Place>) {
        let old = match bound {
            Some(b) => self.portals.insert(pos, b),
            None => self.portals.remove(&pos),
        };
        if old != bound {
            self.dirty = true;
        }
    }

    pub fn add_station(&mut self, pos: Place) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.stations.entry(pos) {
            e.insert(DEFAULT_STATION_NAME.to_owned());
            self.dirty = true;
        }
    }

    /// A track, station or signal at `pos` is gone.
    pub fn remove(&mut self, pos: Place) {
        let signal = self.signals.remove(&pos).is_some();
        self.targets.remove(&pos);
        if signal && self.lights.remove(&pos).is_some() {
            self.lights_changed.push((pos, None));
        }
        self.red_hold.remove(&pos);
        let observer = self.observers.remove(&pos).is_some();
        self.assembling.remove(&pos);
        self.prev_train_names.remove(&pos);
        if let Some(s) = self.auto_schedules.remove(&pos) {
            self.dropped_schedules.push((pos, s));
        }
        if self.stations.contains_key(&pos) {
            self.removed_stations.push(pos);
        }
        let bound = self.portals.remove(&pos);
        self.partners_gone.extend(bound);
        if self.tracks.remove(&pos).is_some()
            || bound.is_some()
            || self.stations.remove(&pos).is_some()
            || signal
            || observer
        {
            self.dirty = true;
        }
    }

    pub fn next_id(&self) -> u32 {
        self.trains.iter().map(|t| t.id).max().unwrap_or(0) + 1
    }

    /// Whether a level's `curves` are not the revision the graph was built from.
    fn curves_changed<'a>(&self, mut curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        curves.any(|(dim, c)| c.revision != self.curves_seen.get(dim).copied().unwrap_or(0))
    }

    /// The trains with a carriage in level `dim` (`Carriage.entities` has it), for the glue's
    /// per-level passes: a train across a portal is in both levels.
    pub fn present_in(&self, dim: usize) -> impl Iterator<Item = &TrainOnTrack> {
        self.trains
            .iter()
            .filter(move |t| t.train.bound && t.train.in_levels().any(|d| d == dim))
    }

    /// The trains whose first wheel is in level `dim`, for passes that treat a train once: its
    /// schedule's probes, its signal lead.
    pub fn homed_in(&self, dim: usize) -> impl Iterator<Item = &TrainOnTrack> {
        self.trains
            .iter()
            .filter(move |t| t.level(&self.net) == dim)
    }

    /// Builds the graph again if track, stations, signals or `curves` (each level's, by its
    /// index) changed (`revision`): trains are found on it again, and those navigating look for
    /// their path again.
    pub fn ensure<'a>(
        &mut self,
        curves: impl Iterator<Item = (usize, &'a Curves)> + Clone,
    ) -> bool {
        if !self.dirty && !self.curves_changed(curves.clone()) {
            return false;
        }
        for t in &mut self.trains {
            t.train.remember(&self.net);
        }
        let mut stations: Vec<Place> = self.stations.keys().copied().collect();
        stations.sort_unstable();
        let signals: Vec<(Place, SignalType)> =
            self.signals.iter().map(|(p, s)| (*p, s.kind)).collect();
        self.net = Network::build_world(
            &self.tracks,
            curves.clone(),
            &self.portals,
            &stations,
            &signals,
            &self.targets,
        );
        let mut observers: Vec<Place> = self.observers.keys().copied().collect();
        observers.sort_unstable();
        self.net
            .bind_observers(&self.tracks, &observers, &self.targets);
        self.dirty = false;
        self.signals_dirty = true;
        for (dim, c) in curves {
            if self.curves_seen.len() <= dim {
                self.curves_seen.resize(dim + 1, 0);
            }
            self.curves_seen[dim] = c.revision;
        }
        self.states = vec![[SignalState::Invalid; 2]; self.net.signals.len()];
        self.refresh_forced();
        self.occupancy.fill(&self.net, &[]);
        let mut orphaned = false;
        for i in 0..self.trains.len() {
            // Sections are counted anew on the new graph: what it reserved is gone
            // (`startNavigation` again below).
            self.trains[i].train.reserved.clear();
            let was = self.trains[i].train.bound;
            let was_orphan = self.trains[i].train.orphaned;
            let bound = self.trains[i].train.bind(&self.net);
            if bound && was_orphan {
                self.status(i, Status::BackOnTrack);
                let id = self.trains[i].id;
                if let Some(station) = self.orphan_stations.remove(&id)
                    && self.station_index(station).is_some()
                {
                    self.trains[i].train.at_station = Some(station);
                }
            }
            if bound && !was {
                self.trains[i].fresh = true;
            }
            if !bound {
                orphaned |= self.orphan(i);
                continue;
            }
            if let Some(station) = self.trains[i].train.nav.as_ref().map(|n| n.station) {
                let target: Vec<usize> = self.station_index(station).into_iter().collect();
                if !self.navigate(i, &target) {
                    self.trains[i].train.nav = None;
                    self.trains[i].runtime.interrupted();
                }
            }
        }
        if orphaned {
            self.occupancy.fill(&self.net, &[]);
        }
        // `updateSignalBlocks`: what each train stands over on the new graph.
        self.occupy_observers(|_| true);
        true
    }

    /// `Train.detachFromTracks` with a failed `reattachToTracks` (`status.failedMigration`): train
    /// `i`'s track is gone, so it stands where it was, derailed, on orphan track of its own, its
    /// navigation cancelled; it shows, keeps its cargo and is moved with the wrench, and is back
    /// on the track once track is under it again. False when it has no places to stand at.
    fn orphan(&mut self, i: usize) -> bool {
        let id = self.trains[i].id;
        let t = &mut self.trains[i].train;
        if t.placed.is_empty() || t.placed.len() != t.bogeys.len() * 2 {
            return false;
        }
        // Orphaned again while still off the track, it keeps the station it had.
        match t.at_station {
            Some(station) => {
                self.orphan_stations.insert(id, station);
            }
            None if !t.orphaned => {
                self.orphan_stations.remove(&id);
            }
            None => {}
        }
        // Each wheel faces the way of its bogey: from its back wheel to its front one.
        let wheels: Vec<(usize, Vec3, Vec3)> = (0..t.placed.len())
            .map(|k| {
                let b = k / 2;
                let way = super::geometry::sub(t.placed[2 * b].at, t.placed[2 * b + 1].at);
                (t.placed[k].from.dim, t.placed[k].at, way)
            })
            .collect();
        t.points = self.net.lay_orphan(&wheels);
        t.bound = true;
        t.orphaned = true;
        t.derailed = true;
        t.speed = 0.0;
        t.nav = None;
        t.manual = None;
        t.at_station = None;
        t.reserved.clear();
        t.remember(&self.net);
        t.presence.clear();
        t.manage(&self.net.graph);
        self.trains[i].fresh = true;
        self.trains[i].runtime.interrupted();
        self.status(i, Status::TrackMissing);
        true
    }

    /// Train `i` tells its owner `s` (`TrainStatus`), unless it said so already.
    pub(super) fn status(&mut self, i: usize, s: Status) {
        if self.trains[i].track_status.say(&s) {
            self.statuses.push((self.trains[i].id, s));
        }
    }

    /// The index of a station on the graph.
    pub fn station_index(&self, pos: Place) -> Option<usize> {
        self.net.stations.iter().position(|(p, _)| *p == pos)
    }

    /// The stations whose names match a schedule's filter (none in assembly mode:
    /// `GlobalStation.assembling`).
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        self.net
            .stations
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| {
                !self.assembling.contains_key(p)
                    && self
                        .stations
                        .get(p)
                        .is_some_and(|name| station_matches(filter, name))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Whether a tick has nothing to do: no trains, no signal changed, and nothing for clients;
    /// with signals, track or curves changed builds the graph (once) for their states.
    pub fn idle<'a>(&self, curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        self.trains.is_empty()
            && !self.signals_dirty
            && !self.observers_active
            && self.lights_changed.is_empty()
            // A light that went green counts its ticks down before it may show red.
            && self.red_hold.values().all(|&h| h == 0)
            && self.observer_changes.is_empty()
            && (self.signals.is_empty() || (!self.dirty && !self.curves_changed(curves)))
    }

    /// A tick of every train: schedules give orders, navigating trains drive, those whose
    /// controls are held drive by hand, the others coast to a stop; then the signals' states.
    /// Nothing is done without trains unless a signal changed.
    pub fn tick(&mut self, events: &mut Vec<Event>) {
        self.tick_fuelled(events, &mut super::fuel::NoFuel);
    }

    /// [`Railway::tick`] with each train taking the fuel it burns from `fuel` (`burnFuel`).
    pub fn tick_fuelled(
        &mut self,
        events: &mut Vec<Event>,
        fuel: &mut dyn super::fuel::FuelSource,
    ) {
        events.clear();
        if self.trains.is_empty()
            && !self.signals_dirty
            && !self.observers_active
            && self.red_hold.values().all(|&h| h == 0)
        {
            return;
        }
        self.signals_dirty = false;
        // Observers: `tickPoints(true)`, then each train keeps those it stands over alive
        // (`tickOccupiedObservers` in `earlyTick`, before it moves).
        if !self.observers.is_empty() {
            self.tick_observers();
            let trains = &self.trains;
            self.occupied
                .retain(|id, _| trains.iter().any(|t| t.id == *id));
            for (id, over) in &self.occupied {
                for p in over {
                    if let Some(o) = self.observers.get_mut(p)
                        && !o.filtered
                    {
                        o.activated = OBSERVER_KEEP_ALIVE;
                        o.train = Some(*id);
                    }
                }
            }
        }
        self.occupancy.fill(&self.net, &self.trains);
        for i in 0..self.trains.len() {
            if !self.trains[i].train.bound {
                continue;
            }
            self.trains[i].idle = self.trains[i].idle.saturating_add(1);
            // `ScheduleRuntime.tick`: a derailed train's schedule stands (`if (train.derailed)
            // return`), conditions and all.
            if self.trains[i].train.derailed {
                continue;
            }
            let Some(schedule) = self.trains[i].schedule.take() else {
                continue;
            };
            let t = &mut self.trains[i];
            let inputs = Inputs {
                idle_cargo: t.idle,
                day_time: self.day_time,
                players: t.players,
                powered: t
                    .train
                    .at_station
                    .is_some_and(|p| self.powered.contains(&p)),
            };
            let probes = std::mem::take(&mut t.probes);
            let order = t
                .runtime
                .tick(&schedule, t.train.nav.is_some(), inputs, &probes);
            if let Order::Throttle(p) = order {
                // `ChangeThrottleInstruction`: `train.throttle`.
                t.train.throttle = f64::from(p.clamp(5, 100)) / 100.0;
            }
            if let Order::Navigate(filter) = &order {
                let targets = self.matching(filter);
                let here = self.trains[i].train.at_station;
                if here.is_some_and(|h| {
                    self.stations
                        .get(&h)
                        .is_some_and(|n| station_matches(filter, n))
                }) {
                    self.status(i, Status::NavigationSuccess);
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.status(i, Status::NavigationSuccess);
                    self.trains[i].runtime.started();
                } else {
                    // `DestinationInstruction.start`: `failedNavigation` when a station of the
                    // graph matches (one being assembled too), else `failedNavigationNoTarget`.
                    let any = self.net.stations.iter().any(|(p, _)| {
                        self.stations
                            .get(p)
                            .is_some_and(|name| station_matches(filter, name))
                    });
                    let s = if any {
                        Status::NoPath
                    } else {
                        Status::NoMatch(filter.clone())
                    };
                    self.status(i, s);
                    self.trains[i].runtime.no_path();
                }
            }
            if let Order::NavigateTo(stations) = &order {
                let here = self.trains[i].train.at_station;
                let targets: Vec<usize> = stations
                    .iter()
                    .filter(|p| !self.assembling.contains_key(*p))
                    .filter_map(|p| self.station_index(*p))
                    .collect();
                if here.is_some_and(|h| stations.contains(&h)) {
                    self.status(i, Status::NavigationSuccess);
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.status(i, Status::NavigationSuccess);
                    self.trains[i].runtime.started();
                } else {
                    // `DeliverPackagesInstruction` / `FetchPackagesInstruction`: `failedNavigation`.
                    self.status(i, Status::NoPath);
                    self.trains[i].runtime.no_path();
                }
            }
            self.trains[i].schedule = Some(schedule);
        }
        for i in 0..self.trains.len() {
            let t = &mut self.trains[i];
            let was = t.train.speed;
            let before = t.train.nav.as_ref().map(|n| n.distance);
            let held = self.waiting_for_chunks.contains_key(&t.id);
            let run = t.train.tick_held(
                &self.net,
                &mut self.occupancy,
                t.id,
                &self.speeds,
                fuel,
                held,
            );
            if t.train.bound
                && (run != Run::Still || was != 0.0 || t.train.presence.iter().any(|p| p.len() > 1))
            {
                t.train.manage_entities(&self.net.graph);
            }
            match run {
                Run::Arrived => {
                    t.idle = 0;
                    if let Some(s) = &t.schedule {
                        t.runtime.arrived(s);
                    }
                }
                Run::Blocked | Run::Derailed => t.runtime.interrupted(),
                _ => {}
            }
            // Kubache: out of fuel where it is required, its owner is told once, until it has
            // fuel again.
            let required = self.speeds.required;
            let fuelled = self.trains[i].train.fuel_ticks > 0;
            let out = &mut self.trains[i].train.fuel_out;
            if fuelled {
                *out = super::fuel::FuelOut::default();
            } else if required && out.wanting && !out.said {
                out.said = true;
                self.statuses.push((self.trains[i].id, Status::OutOfFuel));
            }
            // `Train.tick`'s end: `endOfTrack`, `highStress`, else `trackOK` while it runs.
            match run {
                Run::Blocked => self.status(i, Status::EndOfTrack),
                Run::Derailed => self.status(i, Status::CouplingStress),
                _ if self.trains[i].train.speed != 0.0 => self.trains[i].track_status.ok(),
                _ => {}
            }
            let t = &mut self.trains[i];
            if run != Run::Still || was != 0.0 {
                events.push(Event {
                    id: t.id,
                    run,
                    started: was == 0.0 && t.train.speed != 0.0,
                    accelerating: was != t.train.speed,
                });
            }
            if let Some(before) = before {
                self.refresh_navigation(i, before);
            }
        }
        self.collide();
        if !self.observers.is_empty() {
            // The listeners as each moving train ran, then `tickPoints(false)`; the blocks
            // whose light changed are told (`TrackObserverBlockEntity.tick`).
            let moved: Vec<u32> = events.iter().map(|e| e.id).collect();
            self.occupy_observers(|t| moved.contains(&t.id));
            self.observers_active = self.tick_observers();
            for (p, o) in self.observers.iter_mut() {
                let lit = o.activated > 0;
                if lit != o.lit {
                    o.lit = lit;
                    self.observer_changes.push((*p, lit));
                }
            }
        } else {
            self.observers_active = false;
        }
        self.tick_signal_states();
    }
}

impl Railway {
    /// `Train.updateNavigationTarget`: a train its schedule sends to a station looks for its
    /// way again (`startCurrentInstruction`) each time it comes within a hundred blocks' step
    /// of its destination while more than a hundred off (`before` the tick, now after), and
    /// every hundred ticks it waits at a cross signal: a free way round may have opened. Not
    /// while it holds sections reserved, nor paused for manual driving.
    fn refresh_navigation(&mut self, i: usize, before: f64) {
        let t = &self.trains[i];
        let (Some(nav), Some(schedule)) = (&t.train.nav, &t.schedule) else {
            return;
        };
        if t.runtime.paused {
            return;
        }
        let after = nav.distance;
        let mut full = before > 100.0 && before % 100.0 > 20.0 && after % 100.0 <= 20.0;
        full |= nav.signal.is_some() && nav.waiting_cross && nav.ticks_waiting % 100 == 50;
        if !full || !t.train.reserved.is_empty() {
            return;
        }
        // Only a station instruction finds its way here: a package instruction's stations are
        // measured by the glue before the schedule's tick.
        let Some(crate::schedule::Instruction::Destination(filter)) = schedule
            .entries
            .get(t.runtime.current)
            .map(|e| &e.instruction)
        else {
            return;
        };
        let filter = filter.clone();
        let targets = self.matching(&filter);
        match self.find_path_for(i, &targets) {
            Some(found) => self.trains[i].train.start(&self.net, found),
            None => {
                // `DestinationInstruction.start`: `failedNavigation` or
                // `failedNavigationNoTarget`, `startCooldown`; it goes on as it was.
                let any = self.net.stations.iter().any(|(p, _)| {
                    self.stations
                        .get(p)
                        .is_some_and(|name| station_matches(&filter, name))
                });
                let s = if any {
                    Status::NoPath
                } else {
                    Status::NoMatch(filter)
                };
                self.status(i, s);
                self.trains[i].runtime.no_path();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Condition, Entry, TimeUnit};
    use crate::trains::geometry::{length, sub};
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, portal_railway};

    #[test]
    fn a_train_waiting_at_a_cross_signal_looks_again_for_a_way_round() {
        // The west straight forks at x = 3: east to x = 40, south (the L's curve) to z = 91.
        // Two stations are named P: east at x = 20, south at z = 85. A cross signal at x = -10
        // guards the fork; entry signals stand on each branch (east x = 8, south z = 20). A train
        // parked at x = 14 holds the east branch. The train at x = -30 heads for the nearer P,
        // east, and waits at the cross signal; every hundred ticks it waits there it looks again
        // (`updateNavigationTarget`), its wait now weighing on the red way, and takes the south.
        let mut r = l_shape();
        let mut t = HashMap::new();
        crate::trains::test_support::line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
        crate::trains::test_support::line(&mut t, [10, 64, 51], [0, 0, 1], 41, TrackShape::Zo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_signal(at([-10, 64, 1]), SignalType::Cross, false);
        r.add_signal(at([8, 64, 1]), SignalType::Entry, false);
        r.add_signal(at([9, 64, 20]), SignalType::Entry, false);
        r.add_station(at([20, 64, 1]));
        r.add_station(at([11, 64, 85]));
        r.stations.insert(at([20, 64, 1]), "P".into());
        r.stations.insert(at([11, 64, 85]), "P".into());
        r.ensure(std::iter::once((0, &l_curves())));
        let parked = assemble(&mut r, &[[14, 64, 0]], [1.0, 0.0, 0.0]);
        // Scheduled, for nowhere: it stays, weighing on its edge as any train (`ANY_TRAIN`).
        r.trains[parked].schedule = Some(Schedule {
            entries: vec![Entry::station("Nowhere", vec![])],
            cyclic: true,
            saved_progress: 0,
        });
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].schedule = Some(Schedule {
            entries: vec![Entry::station("P", vec![])],
            cyclic: false,
            saved_progress: 0,
        });
        let mut events = Vec::new();
        let mut went_east_first = false;
        let mut arrived = None;
        for _ in 0..3000 {
            r.tick(&mut events);
            if let Some(nav) = &r.trains[i].train.nav
                && nav.station == at([20, 64, 1])
            {
                went_east_first = true;
            }
            if events
                .iter()
                .any(|e| e.id == r.trains[i].id && e.run == Run::Arrived)
            {
                arrived = r.trains[i].train.at_station;
                break;
            }
        }
        assert!(went_east_first, "it first heads for the nearer P");
        assert_eq!(arrived, Some(at([11, 64, 85])), "it took the way round");
        let front = r.trains[parked].train.points[0].at(&r.net.graph);
        assert!(
            (front[0] - 14.5).abs() < 2.0,
            "the parked train stayed: {front:?}"
        );
    }

    #[test]
    fn a_scheduled_train_shuttles_between_stations() {
        let mut r = l_shape();
        r.add_station(at([-30, 64, 1]));
        r.add_station(at([11, 64, 40]));
        r.stations.insert(at([-30, 64, 1]), "West".into());
        r.stations.insert(at([11, 64, 40]), "South".into());
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.at_station = Some(at([-30, 64, 1]));
        r.trains[i].schedule = Some(Schedule {
            entries: vec![
                Entry::station(
                    "South",
                    vec![vec![Condition::Delay {
                        value: 2,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
                Entry::station(
                    "W*",
                    vec![vec![Condition::Delay {
                        value: 2,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
            ],
            cyclic: true,
            saved_progress: 0,
        });
        let mut events = Vec::new();
        let mut visits = Vec::new();
        for _ in 0..3000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                visits.push(r.trains[i].train.at_station.unwrap());
            }
        }
        assert!(visits.len() >= 4, "{visits:?}");
        assert_eq!(visits[0], at([11, 64, 40]));
        assert_eq!(visits[1], at([-30, 64, 1]));
        assert_eq!(visits[2], at([11, 64, 40]));
    }

    #[test]
    fn a_train_that_crossed_a_portal_stays_the_stations_train_and_departs_by_schedule() {
        let mut r = portal_railway();
        let (home, far) = (
            at([5, 64, 1]),
            Place {
                dim: 1,
                pos: [130, 64, 1],
            },
        );
        r.add_station(home);
        r.add_station(far);
        r.stations.insert(home, "Home".into());
        r.stations.insert(far, "Far".into());
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves)].into_iter());
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let delay = || {
            vec![vec![Condition::Delay {
                value: 2,
                unit: TimeUnit::Seconds,
            }]]
        };
        r.trains[i].schedule = Some(Schedule {
            entries: vec![
                Entry::station("Far", delay()),
                Entry::station("Home", delay()),
            ],
            cyclic: true,
            saved_progress: 0,
        });
        let mut events = Vec::new();
        let mut visits = Vec::new();
        for _ in 0..4000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                visits.push(r.trains[i].train.at_station.unwrap());
                if visits.len() == 1 {
                    // Track laid elsewhere: the graph is built again with the train across it.
                    r.set_track(at([-60, 64, 30]), TrackShape::Xo);
                    assert!(r.ensure([(0, &curves), (1, &curves)].into_iter()));
                    assert!(r.trains[i].train.bound);
                    assert_eq!(r.present_train(far).map(|p| p.id), Some(r.trains[i].id));
                }
            }
            if visits.len() == 2 {
                break;
            }
        }
        assert_eq!(visits, [far, home]);
        assert_eq!(r.present_train(home).map(|p| p.id), Some(r.trains[i].id));
        assert!(r.present_train(far).is_none());
    }

    #[test]
    fn trains_are_found_again_when_the_graph_is_built_anew() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        // Into the turn.
        while r.net.graph.edges[r.trains[i].train.points[0].edge]
            .turn
            .is_none()
        {
            r.tick(&mut events);
        }
        let before = r.trains[i].train.points[0].at(&r.net.graph);
        // Track laid elsewhere: the graph is built again, the train found on it.
        r.set_track(at([-60, 64, 30]), TrackShape::Xo);
        assert!(r.ensure(std::iter::once((0, &l_curves()))));
        let t = &r.trains[i].train;
        assert!(t.bound);
        let after = t.points[0].at(&r.net.graph);
        assert!(length(sub(before, after)) < 1e-6, "{before:?} {after:?}");
        assert!(r.trains[i].train.nav.is_some());
        // Saved and loaded: unbound until the graph is built, then on the curve again.
        r.trains[i].train.remember(&r.net);
        let saved = r.trains[i].clone();
        r.trains.clear();
        r.load_trains(vec![saved]);
        r.ensure(std::iter::once((0, &l_curves())));
        let t = &r.trains[0].train;
        assert!(t.bound);
        let again = t.points[0].at(&r.net.graph);
        assert!(length(sub(before, again)) < 1e-6);
        while !r.trains[0].train.points.is_empty() {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        assert_eq!(r.trains[0].train.at_station, Some(at([11, 64, 40])));
    }

    #[test]
    fn removing_a_portal_track_names_the_track_it_was_bound_to() {
        let mut r = portal_railway();
        let (a, b) = (
            at([40, 64, 0]),
            Place {
                dim: 1,
                pos: [100, 64, 0],
            },
        );
        r.remove(at([10, 64, 0]));
        assert!(r.partners_gone.is_empty());
        r.remove(a);
        assert_eq!(r.partners_gone, [b]);
        assert!(!r.portals.contains_key(&a));
        // The other end's own removal names the first again; the glue finds nothing there.
        r.remove(b);
        assert_eq!(r.partners_gone, [b, a]);
        assert!(r.portals.is_empty());
    }
}

/// A train whose track is taken away (`detachFromTracks`, `failedMigration`): it never vanishes.
#[cfg(test)]
mod orphan_tests {
    use super::super::status::Status;
    use super::super::test_support::{assemble, at, straight};
    use crate::bezier::Vec3;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;

    fn wheels(r: &super::Railway, i: usize) -> Vec<Vec3> {
        let g = &r.net.graph;
        r.trains[i].train.points.iter().map(|p| p.at(g)).collect()
    }

    fn rebuild(r: &mut super::Railway) {
        r.ensure(std::iter::once((0, &Curves::default())));
    }

    fn near(a: &[Vec3], b: &[Vec3]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(p, q)| (0..3).all(|k| (p[k] - q[k]).abs() < 1.0e-6))
    }

    #[test]
    fn a_train_whose_track_is_broken_stands_derailed_where_it_was_until_the_track_is_back() {
        let mut r = straight(100);
        rebuild(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [24, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        let before = wheels(&r, a);
        for x in 10..40 {
            r.remove(at([x, 64, 0]));
        }
        rebuild(&mut r);
        let t = &r.trains[a].train;
        assert!(t.bound && t.orphaned && t.derailed, "it stands, derailed");
        assert!(near(&wheels(&r, a), &before), "where it was");
        assert_eq!(r.statuses, [(id, Status::TrackMissing)]);
        // It stands: ticks don't move it and its controls can't be taken.
        let mut events = Vec::new();
        for _ in 0..20 {
            r.tick(&mut events);
        }
        assert!(near(&wheels(&r, a), &before));
        assert!(!r.start_controlling(id));
        // Other track changing builds the graph again: it stays, told once.
        r.remove(at([90, 64, 0]));
        rebuild(&mut r);
        assert!(r.trains[a].train.orphaned && near(&wheels(&r, a), &before));
        assert_eq!(r.statuses.len(), 1);
        // The orphan track is no track for anything else to find.
        let t = &r.trains[a].train;
        assert!(t.points.iter().all(|p| r.net.is_orphan(p.edge)));
        assert!(r.net.locate(0, before[0], [1.0, 0.0, 0.0]).is_none());
        // The track laid again: back on it, not derailed, and told so.
        for x in 10..40 {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        rebuild(&mut r);
        let t = &r.trains[a].train;
        assert!(t.bound && !t.orphaned && !t.derailed);
        assert!(t.points.iter().all(|p| !r.net.is_orphan(p.edge)));
        assert!(near(&wheels(&r, a), &before));
        assert_eq!(r.statuses.last(), Some(&(id, Status::BackOnTrack)));
        assert!(r.start_controlling(id));
    }

    #[test]
    fn a_train_at_a_station_whose_track_goes_and_comes_back_is_at_the_station_again() {
        let mut r = straight(100);
        r.add_station(at([26, 64, 1]));
        rebuild(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [24, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        r.trains[a].train.at_station = Some(at([26, 64, 1]));
        for x in 10..40 {
            r.remove(at([x, 64, 0]));
        }
        rebuild(&mut r);
        // Off the track: no station has it (`getCurrentStation` without a graph).
        assert!(r.trains[a].train.orphaned);
        assert_eq!(r.trains[a].train.at_station, None);
        // Other track changing: still off, the station kept.
        r.remove(at([90, 64, 0]));
        rebuild(&mut r);
        for x in 10..40 {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        rebuild(&mut r);
        assert_eq!(r.statuses.last(), Some(&(id, Status::BackOnTrack)));
        assert_eq!(r.trains[a].train.at_station, Some(at([26, 64, 1])));
        assert_eq!(r.present_train(at([26, 64, 1])).map(|t| t.id), Some(id));
    }

    #[test]
    fn a_wrench_puts_a_train_whose_track_is_gone_back_on_other_track() {
        let mut r = straight(100);
        rebuild(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [24, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        for x in 10..40 {
            r.remove(at([x, 64, 0]));
        }
        rebuild(&mut r);
        assert!(r.trains[a].train.orphaned);
        let net = std::mem::take(&mut r.net);
        assert!(
            r.trains[a]
                .train
                .relocate(&net, at([70, 64, 0]), [-1.0, 0.0, 0.0])
        );
        r.net = net;
        let t = &r.trains[a].train;
        assert!(!t.orphaned && !t.derailed && t.bound);
        assert!(t.points.iter().all(|p| !r.net.is_orphan(p.edge)));
        assert!(r.start_controlling(id));
        // A later build keeps it on the track it was put on.
        r.remove(at([95, 64, 0]));
        rebuild(&mut r);
        assert!(!r.trains[a].train.orphaned && !r.trains[a].train.derailed);
    }

    #[test]
    fn track_back_under_some_wheels_only_leaves_the_train_standing_off_it() {
        let mut r = straight(100);
        rebuild(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [24, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        let before = wheels(&r, a);
        for x in 10..40 {
            r.remove(at([x, 64, 0]));
        }
        rebuild(&mut r);
        // Track under the front bogey only (the rear one, about x 20, still has none).
        for x in 23..40 {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        rebuild(&mut r);
        let t = &r.trains[a].train;
        assert!(t.orphaned && t.derailed && near(&wheels(&r, a), &before));
        assert_eq!(
            r.statuses,
            [(id, Status::TrackMissing)],
            "told once, not back"
        );
        for x in 10..23 {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        rebuild(&mut r);
        assert!(!r.trains[a].train.orphaned);
        assert_eq!(
            r.statuses,
            [(id, Status::TrackMissing), (id, Status::BackOnTrack)]
        );
    }

    #[test]
    fn a_train_loaded_where_its_track_is_gone_stands_there() {
        let mut r = straight(100);
        rebuild(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [24, 64, 0]], [1.0, 0.0, 0.0]);
        let before = wheels(&r, a);
        // As saved and loaded: its places kept, no points, not bound.
        let t = &mut r.trains[a].train;
        t.remember(&r.net);
        t.points.clear();
        t.bound = false;
        for x in 10..40 {
            r.remove(at([x, 64, 0]));
        }
        rebuild(&mut r);
        let t = &r.trains[a].train;
        assert!(t.bound && t.orphaned && t.derailed);
        assert!(near(&wheels(&r, a), &before));
    }
}
