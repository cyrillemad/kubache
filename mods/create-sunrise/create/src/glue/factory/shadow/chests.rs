//! Read-only taps at the two successful handoffs. Combine the chest receipts
//! with the journal only after the belt releases its mutable store borrow.
pub(crate) mod graph;
pub(crate) mod live;
pub(crate) mod offline;
mod run;
use super::{Forecast, Stage, Store};
use crate::glue::{
    logistics::{funnel_at, items},
    server::ServerLevel,
    world::with_world,
};
use crate::platform::ItemResource;
use create_engine::{
    belt,
    funnel::{self, BeltShape},
    kinetics::Dir,
    world::CreateWorld,
};
use factory::{LineId, LineShape, Pos, Record, RemoveReason, Uid};
use run::{Event, Run, Stats};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, VecDeque},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Route {
    source: Pos,
    target: Pos,
    extended: bool,
}

struct Feed {
    route: Route,
    key: String,
    empty: bool,
    stock: Option<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transfer {
    Delivered,
    Full,
    Unknown,
}

struct Receipt {
    target: Pos,
    key: String,
    outcome: Transfer,
}

#[derive(Default)]
struct Events {
    samples: graph::execute::Samples,
    feeds: HashMap<Pos, Feed>,
    receipts: HashMap<Pos, Receipt>,
}

thread_local! {
    static EVENTS: RefCell<HashMap<usize,Events>> = RefCell::new(HashMap::new());
    static CHAINS: RefCell<HashMap<usize,Chains>> = RefCell::new(HashMap::new());
}

pub(super) fn reset() {
    offline::reset();
    graph::reset();
    EVENTS.with_borrow_mut(|e| e.clear());
    CHAINS.with_borrow_mut(|c| c.clear());
}

pub(super) fn invalidate(dim: usize, line: LineId) {
    CHAINS.with_borrow_mut(|c| {
        if let Some(chains) = c.get_mut(&dim) {
            chains.cancel(line);
        }
    });
}

pub(in crate::glue::factory) fn changed(dim: usize, blocks: &[Pos], speeds: &[Pos]) {
    if blocks.is_empty() && speeds.is_empty() {
        return;
    }
    CHAINS.with_borrow_mut(|levels| {
        if let Some(level) = levels.get_mut(&dim) {
            for &p in blocks {
                level.graph.changed(p);
            }
            for &p in speeds {
                level.graph.speed_changed(p);
            }
        }
    })
}

/// Emitted by the server's existing flow change detection, before publication.
pub(crate) fn flow_changed(dim: usize, pos: Pos) {
    if enabled() && live::observing() {
        CHAINS.with_borrow_mut(|levels| {
            if let Some(level) = levels.get_mut(&dim) {
                level.graph.flow_changed(pos);
            }
        });
    }
}

fn enabled() -> bool {
    crate::glue::factory::enabled() && super::enabled()
}

fn route(lv: &ServerLevel<'_>, c: Pos, pos: Pos, index: i32) -> Option<(Route, Dir)> {
    let f = funnel_at(lv, pos)?;
    if f.brass || f.powered || f.belt? == BeltShape::Pulling {
        return None;
    }
    let far = with_world(|w| {
        let b = w.dims[lv.dim].belts.get(&c)?;
        let len = b.chain.len() as i32;
        let rpm = w.speed(lv.dim, c)?;
        let forward = belt::direction_aware_speed(rpm, b.segment.facing) > 0.0;
        if !(4..=20).contains(&len)
            || index != if forward { 0 } else { len - 1 }
            || belt::movement_facing(rpm, b.segment.facing) != f.facing
        {
            return None;
        }
        let [x, y, z] = belt::position_for_offset(c, &b.segment, len, len - 1 - index);
        Some([x, y + 1, z])
    })??;
    let out = funnel_at(lv, far)?;
    if out.brass
        || out.powered
        || out.facing != f.facing.opposite()
        || out.belt? == BeltShape::Pushing
    {
        return None;
    }
    let source = funnel::behind(pos, f.facing);
    let target = funnel::behind(far, out.facing);
    if [source, target]
        .iter()
        .any(|&p| lv.block_name(p).as_deref() != Some("minecraft:chest"))
    {
        return None;
    }
    Some((
        Route {
            source,
            target,
            extended: out.belt == Some(BeltShape::Extended),
        },
        out.facing,
    ))
}

/// Called only after the original extraction and the belt insertion both succeeded.
pub(crate) fn fed(
    lv: &mut ServerLevel<'_>,
    c: Pos,
    pos: Pos,
    index: i32,
    side: crate::platform::Direction,
    item: &belt::Item,
) {
    if !enabled() || item.count != 1 || item.progress.is_some() {
        return;
    }
    let Some((route, out)) = route(lv, c, pos, index) else {
        return;
    };
    let Some(h) = items::items_at(lv, route.source, Some(side)) else {
        return;
    };
    let size = h.size(&mut *lv.host);
    if size != 27 {
        return;
    }
    let active = CHAINS.with_borrow(|levels| {
        levels.get(&lv.dim).is_some_and(|level| {
            level
                .sites
                .get(&c)
                .is_some_and(|chain| chain.run.is_none() || !level.graph.needs_stock(c))
        })
    });
    let stock = if active {
        None
    } else {
        run::stock(lv, route, out, &h, &item.item).map(|(remaining, space)| (remaining + 1, space))
    };
    let empty = (0..size).all(|i| h.amount(&mut *lv.host, i) == 0);
    EVENTS.with_borrow_mut(|e| {
        let events = e.entry(lv.dim).or_default();
        if live::observing() {
            events.samples.feed(route, stock);
        }
        events.feeds.insert(
            c,
            Feed {
                route,
                key: item.item.clone(),
                empty,
                stock,
            },
        );
    });
}

/// A refusal alone does not establish a full inventory. Confirm there is
/// neither an empty slot nor room in any compatible stack.
pub(crate) fn received(
    lv: &mut ServerLevel<'_>,
    c: Pos,
    target: Pos,
    facing: Dir,
    item: &belt::Item,
    left: Option<&crate::platform::ItemStack>,
) {
    if !enabled() || item.count != 1 {
        return;
    }
    let Some(waiting) = CHAINS.with_borrow(|levels| {
        let chain = levels.get(&lv.dim)?.sites.get(&c)?;
        (chain.route.target == target).then_some(chain.blocked)
    }) else {
        return;
    };
    if waiting && left.is_some() {
        return;
    }
    let outcome = if lv.block_name(target).as_deref() != Some("minecraft:chest")
        || items::blocked(lv, target)
    {
        Transfer::Unknown
    } else if let Some(h) = items::items_at(lv, target, Some(items::face(facing))) {
        if h.size(&mut *lv.host) != 27 {
            Transfer::Unknown
        } else if let Some(stack) = left {
            let resource = ItemResource::of(stack);
            let limit = u32::from(items::stack_limit(
                &*lv.host,
                create_engine::arm::item_id(&item.item),
            ));
            if (0..27).all(|i| {
                h.resource(&mut *lv.host, i).is_some_and(|r| {
                    let count = h.amount(&mut *lv.host, i);
                    count > 0 && (r != resource || count >= limit)
                })
            }) {
                Transfer::Full
            } else {
                Transfer::Unknown
            }
        } else {
            Transfer::Delivered
        }
    } else {
        Transfer::Unknown
    };
    EVENTS.with_borrow_mut(|e| {
        let events = e.entry(lv.dim).or_default();
        if live::observing() {
            events.samples.receive(target, outcome);
        }
        events.receipts.insert(
            c,
            Receipt {
                target,
                key: item.item.clone(),
                outcome,
            },
        );
    });
}

pub(super) fn after_phase(dim: usize, now: u64, s: &Store, w: &CreateWorld, records: &[Record]) {
    offline::completed(dim, w.dims[dim].clock);
    EVENTS.with_borrow_mut(|events| {
        CHAINS.with_borrow_mut(|levels| {
            let events = events.entry(dim).or_default();
            let chains = levels.entry(dim).or_default();
            chains.graph.verify(now, s, events, w, dim, &chains.sites);
            chains.observe(now, s, records, events, |shape, segment, key| {
                super::resolve(w, dim, shape, segment, key)
            });
            chains
                .graph
                .update(w, dim, s, &chains.sites, now, &events.samples);
            events.samples.clear();
            events.feeds.clear();
            events.receipts.clear();
        })
    });
}

// The press serializes work, but several inputs and finished sheets can be
// travelling simultaneously. A queued input has no exact arrival deadline
// until the preceding items clear. Its stroke is timed from the observed lock.
struct Unit {
    uid: Uid,
    stage: Stage,
    due: Option<u64>,
}

struct Chain {
    route: Route,
    line: LineId,
    input: String,
    output: String,
    first: u64,
    hit: u64,
    release: u64,
    flight: u64,
    queue: VecDeque<Unit>,
    blocked: bool,
    run: Option<Run>,
}

#[derive(Default)]
struct Chains {
    graph: graph::Index,
    live: live::Live,
    batches: Stats,
    columns: HashMap<[i32; 2], std::collections::BTreeSet<Pos>>,
    sites: HashMap<Pos, Chain>,
    controllers: HashMap<LineId, Pos>,
    deadlines: BTreeMap<u64, Vec<LineId>>,
    fed: u64,
    delivered: u64,
    cancelled: u64,
    mismatch: u64,
    full: u64,
    resumed: u64,
    exhausted: u64,
    drained: HashMap<LineId, Route>,
    refills: u64,
}

impl Chains {
    fn remove(&mut self, line: LineId) -> Option<Chain> {
        let c = self.controllers.remove(&line)?;
        let chain = self.sites.remove(&c)?;
        self.graph.remove(c);
        for chunk in chain.route.columns() {
            if let Some(sites) = self.columns.get_mut(&chunk) {
                sites.remove(&c);
                if sites.is_empty() {
                    self.columns.remove(&chunk);
                }
            }
        }
        Some(chain)
    }

    fn cancel(&mut self, line: LineId) {
        self.drained.remove(&line);
        if let Some(mut chain) = self.remove(line) {
            self.batches.cancel(&mut chain.run);
            let count = chain.queue.len() as u64;
            self.cancelled += count;
            crate::glue::probe::count("factory.chest_cancelled", count);
        }
    }

    fn fail(&mut self, line: LineId, now: u64, why: &str) {
        self.mismatch += 1;
        crate::glue::probe::count("factory.chest_mismatch", 1);
        if self.mismatch <= 20 {
            crate::create_log!(
                "[math] chest mismatch controller={:?} tick={now} reason={why}",
                self.controllers.get(&line)
            );
        }
        self.cancel(line);
    }

    fn admit(
        &mut self,
        now: u64,
        s: &Store,
        line: LineId,
        uid: Uid,
        feed: Feed,
        resolve: impl Fn(LineShape, u8, &str) -> Option<(f32, String)>,
    ) {
        let Some(c) = s.controller_of(line) else {
            return;
        };
        let Some(item) = s.lines.items(line).find(|v| v.uid == uid) else {
            return;
        };
        if item.count != 1 || s.interner.key(item.item) != feed.key {
            self.cancel(line);
            return;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.sites.entry(c) {
            let Some(f) = Forecast::start(now, s, line, uid, Some(feed.route.extended), resolve)
            else {
                return;
            };
            let [first, impact, _, release, exit] = f.due;
            if exit < release {
                return;
            }
            let run = feed.stock.and_then(|stock| {
                self.batches.start(
                    s,
                    line,
                    factory::math::Stroke {
                        feed: now,
                        capture: first,
                        release,
                        exit,
                    },
                    stock,
                )
            });
            if let Some(r) = &run {
                self.deadlines.entry(r.attempt()).or_default().push(line);
            }
            self.controllers.insert(line, c);
            for chunk in feed.route.columns() {
                self.columns.entry(chunk).or_default().insert(c);
            }
            self.graph.admit(c);
            slot.insert(Chain {
                route: feed.route,
                line,
                input: feed.key.clone(),
                output: f.output,
                first: first - now,
                hit: impact - first,
                release: release - impact,
                flight: exit - release,
                queue: VecDeque::new(),
                blocked: false,
                run,
            });
        }
        let chain = self.sites.get_mut(&c).unwrap();
        if chain.route != feed.route || chain.input != feed.key || chain.line != line {
            self.cancel(line);
            return;
        }
        if self.graph.needs_stock(c)
            && let Some(stock) = feed.stock
            && let Some(run) = &mut chain.run
        {
            if run.resample(s, line, now, stock).is_some() {
                self.graph.sampled(c);
            } else {
                self.batches.cancel(&mut chain.run);
            }
        }
        if let Some(t) =
            self.batches
                .observe(&mut chain.run, now, Event::Feed { empty: feed.empty })
        {
            self.deadlines.entry(t).or_default().push(line);
        }
        let due = chain.queue.is_empty().then_some(now + chain.first);
        chain.queue.push_back(Unit {
            uid,
            stage: Stage::Arrival,
            due,
        });
        if let Some(t) = due {
            self.deadlines.entry(t).or_default().push(line);
        }
        // A drained belt has no active forecast. Remember an exhausted
        // source by line generation until the next transfer or invalidation.
        if self.drained.remove(&line) == Some(feed.route) {
            self.refills += 1;
            crate::glue::probe::count("factory.chest_refill", 1);
        }
        if feed.empty {
            self.drained.insert(line, feed.route);
            self.exhausted += 1;
            crate::glue::probe::count("factory.chest_empty", 1);
        }
        self.fed += 1;
        crate::glue::probe::count("factory.chest_fed", 1);
    }

    fn observe(
        &mut self,
        now: u64,
        s: &Store,
        records: &[Record],
        events: &mut Events,
        resolve: impl Fn(LineShape, u8, &str) -> Option<(f32, String)>,
    ) {
        for r in records {
            let line = match *r {
                Record::Inserted {
                    line, uid, tag: 0, ..
                } => {
                    if let Some(feed) = s.controller_of(line).and_then(|c| events.feeds.remove(&c))
                    {
                        self.admit(now, s, line, uid, feed, &resolve);
                    } else {
                        self.cancel(line);
                    }
                    continue;
                }
                Record::Moved { .. } => continue,
                Record::CountChanged { line, .. }
                | Record::Speed { line, .. }
                | Record::Reshaped { line } => {
                    self.cancel(line);
                    continue;
                }
                Record::Inserted { line, .. }
                | Record::Locked { line, .. }
                | Record::Unlocked { line, .. }
                | Record::Removed { line, .. } => line,
            };
            let Some(&c) = self.controllers.get(&line) else {
                continue;
            };
            if s.controller_of(line) != Some(c) {
                self.cancel(line);
                continue;
            }
            let chain = self.sites.get_mut(&c).unwrap();
            let index = match *r {
                Record::Inserted { .. } => {
                    chain.queue.iter().position(|u| u.stage == Stage::Product)
                }
                Record::Removed { uid, .. }
                | Record::Locked { uid, .. }
                | Record::Unlocked { uid, .. } => chain.queue.iter().position(|u| u.uid == uid),
                _ => None,
            };
            let Some(i) = index else {
                self.fail(line, now, "unpaired item");
                continue;
            };
            let u = &mut chain.queue[i];
            if matches!(r, Record::Locked { .. }) && u.stage == Stage::Release {
                continue;
            }
            if matches!(
                r,
                Record::Removed {
                    reason: RemoveReason::Broken | RemoveReason::Extracted | RemoveReason::ToLine,
                    ..
                }
            ) {
                self.cancel(line);
                continue;
            }
            if u.due.is_some_and(|t| t != now) {
                self.fail(line, now, "timing");
                continue;
            }
            let (stage, due) = match (u.stage, r) {
                (Stage::Arrival, Record::Locked { .. }) => (Stage::Impact, Some(now + chain.hit)),
                (
                    Stage::Impact,
                    Record::Removed {
                        reason: RemoveReason::Processed,
                        ..
                    },
                ) => (Stage::Product, Some(now + 1)),
                (
                    Stage::Product,
                    Record::Inserted {
                        uid,
                        item,
                        count: 1,
                        ..
                    },
                ) if s
                    .lines
                    .items(line)
                    .any(|v| v.uid == *uid && v.item == *item && v.locked)
                    && s.interner.key(*item) == chain.output =>
                {
                    u.uid = *uid;
                    (Stage::Release, Some(now + chain.release - 1))
                }
                (Stage::Release, Record::Unlocked { .. }) => {
                    (Stage::Exit, (i == 0).then_some(now + chain.flight))
                }
                (
                    Stage::Exit,
                    Record::Removed {
                        reason: RemoveReason::ToWorld,
                        ..
                    },
                ) if i == 0 => {
                    let receipt = events.receipts.remove(&c);
                    if receipt
                        .as_ref()
                        .is_some_and(|a| a.outcome == Transfer::Unknown)
                    {
                        self.cancel(line);
                        continue;
                    }
                    if !receipt.is_some_and(|a| {
                        a.outcome == Transfer::Delivered
                            && a.target == chain.route.target
                            && a.key == chain.output
                    }) {
                        self.fail(line, now, "missing chest transfer");
                        continue;
                    }
                    if let Some(t) =
                        self.batches
                            .observe(&mut chain.run, now, Event::Attempt { full: false })
                    {
                        self.deadlines.entry(t).or_default().push(line);
                    }
                    if chain.blocked {
                        self.resumed += 1;
                        crate::glue::probe::count("factory.chest_resumed", 1);
                        chain.blocked = false;
                    }
                    chain.queue.pop_front();
                    self.delivered += 1;
                    crate::glue::probe::count("factory.chest_delivered", 1);
                    if self.delivered.is_power_of_two() {
                        crate::create_log!(
                            "[math] chest fed={} delivered={} empty={} refills={} full={} resumed={} cancelled={} mismatches={}",
                            self.fed,
                            self.delivered,
                            self.exhausted,
                            self.refills,
                            self.full,
                            self.resumed,
                            self.cancelled,
                            self.mismatch
                        );
                    }
                    if chain.queue.is_empty() {
                        self.remove(line);
                    }
                    continue;
                }
                _ => {
                    self.fail(line, now, "unexpected event or product");
                    continue;
                }
            };
            u.stage = stage;
            u.due = due;
            if let Some(t) = due {
                self.deadlines.entry(t).or_default().push(line);
            }
        }
        for (&c, receipt) in &events.receipts {
            let Some(chain) = self.sites.get_mut(&c) else {
                continue;
            };
            let line = chain.line;
            if receipt.outcome == Transfer::Unknown {
                self.cancel(line);
                continue;
            }
            let u = chain.queue.front_mut().unwrap();
            if receipt.outcome != Transfer::Full
                || receipt.key != chain.output
                || receipt.target != chain.route.target
                || u.stage != Stage::Exit
                || u.due.is_some_and(|t| t != now)
            {
                self.fail(line, now, "unpaired chest transfer");
                continue;
            }
            u.due = None;
            if !chain.blocked {
                self.batches
                    .observe(&mut chain.run, now, Event::Attempt { full: true });
                chain.blocked = true;
                self.full += 1;
                crate::glue::probe::count("factory.chest_full", 1);
            }
        }
        while let Some((&t, _)) = self.deadlines.first_key_value()
            && t <= now
        {
            for line in self.deadlines.remove(&t).unwrap_or_default() {
                let Some(chain) = self
                    .controllers
                    .get(&line)
                    .and_then(|c| self.sites.get_mut(c))
                else {
                    continue;
                };
                if chain.run.as_ref().is_some_and(|r| r.missed(t)) {
                    self.batches.cancel(&mut chain.run);
                }
                if chain.queue.iter().any(|u| u.due == Some(t)) {
                    self.fail(line, now, "missing event");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
