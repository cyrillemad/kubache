//! Read-only predictions for isolated presses. No ServerLevel, item writes or
//! world scans. Only inserted stacks start forecasts. Deadlines also catch a
//! missing event when the belt emits no journal record at all.
use super::bridge::store::Store;
use crate::glue::processing::recipes;
use create_engine::{belt, press, processing::Book, sequenced, world::CreateWorld};
use factory::{Ending, LineId, LineShape, Pos, Record, RemoveReason, Uid, math::press_path};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::OnceLock,
};

#[cfg(test)]
mod air_tests;
pub(crate) mod chests;
pub(crate) mod flight;
pub(crate) mod routes;
#[cfg(test)]
mod tests;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_MATH_SHADOW").is_ok_and(|v| v == "1"))
}

thread_local! {
    static LEVELS: RefCell<HashMap<usize,Observer>>=RefCell::new(HashMap::new());
}

pub(crate) fn reset() {
    LEVELS.with_borrow_mut(|levels| levels.clear());
    chests::reset();
}

pub(super) fn invalidate(dim: usize, line: LineId) {
    if enabled() {
        chests::invalidate(dim, line);
        LEVELS.with_borrow_mut(|levels| {
            if let Some(o) = levels.get_mut(&dim) {
                o.routes.cancel(line);
                o.cancel(line);
            }
        });
    }
}

fn result(book: &Book, input: &str) -> Option<String> {
    let recipe = book.get(book.find_single(input)?);
    let [product] = recipe.results.as_slice() else {
        return None;
    };
    (product.count == 1 && product.chance == 1.0).then(|| product.item.clone())
}

fn resolve(
    w: &CreateWorld,
    dim: usize,
    shape: LineShape,
    segment: u8,
    key: &str,
) -> Option<(f32, String)> {
    let d = &w.dims[dim];
    let b = d.belts.get(&shape.controller)?;
    let [x, y, z] = belt::position_for_offset(
        shape.controller,
        &b.segment,
        shape.length.into(),
        segment.into(),
    );
    let at = [x, y + 2, z];
    if d.presses.get(&at)?.running {
        return None;
    }
    let rpm = w.speed(dim, at)?;
    Some((rpm, product(key)?))
}

fn product(key: &str) -> Option<String> {
    let input = create_engine::arm::item_id(key);
    recipes::with(|r| {
        if sequenced::step_for(&r.sequenced, input, None, "create:pressing").is_some() {
            return None;
        }
        result(&r.pressing, input)
    })?
}

pub(super) fn execute_routes(dim: usize, now: u64, s: &mut Store) {
    static EXEC: OnceLock<bool> = OnceLock::new();
    if *EXEC.get_or_init(|| std::env::var("KUBACHE_FLOW_EXEC").is_ok_and(|v| v == "1")) {
        LEVELS.with_borrow(|levels| {
            if let Some(o) = levels.get(&dim) {
                let n = o.routes.execute(now, s);
                crate::glue::probe::count("factory.route_executed", n as u64);
            }
        });
    }
}

pub(super) fn after_phase(dim: usize, now: u64, s: &Store, w: &CreateWorld, records: &[Record]) {
    let _timing = crate::glue::probe::timer("factory.shadow");
    chests::after_phase(dim, now, s, w, records);
    LEVELS.with_borrow_mut(|levels| {
        let o = levels.entry(dim).or_default();
        static ROUTES: OnceLock<bool> = OnceLock::new();
        if *ROUTES.get_or_init(|| std::env::var("KUBACHE_FLOW_ROUTE").is_ok_and(|v| v == "1")) {
            let _timer = crate::glue::probe::timer("factory.route");
            o.routes.observe(now, s, w, dim, records);
        }
        o.observe(dim, now, s, records, |shape, segment, key| {
            resolve(w, dim, shape, segment, key)
        });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Arrival,
    Impact,
    Product,
    Release,
    Exit,
}

struct Forecast {
    controller: Pos,
    uid: Uid,
    output: String,
    stage: Stage,
    due: [u64; 5],
}

impl Forecast {
    fn deadline(&self) -> u64 {
        self.due[self.stage as usize]
    }

    fn start(
        now: u64,
        s: &Store,
        line: LineId,
        uid: Uid,
        endpoint: Option<bool>,
        resolve: impl FnOnce(LineShape, u8, &str) -> Option<(f32, String)>,
    ) -> Option<Self> {
        let (points, end) = s.lines.observed_points(line)?;
        let shape = s.lines.shape(line);
        let mask = if endpoint.is_some() {
            if !(4..=20).contains(&shape.length) {
                return None;
            }
            1 | (1 << (shape.length - 1))
        } else {
            0
        };
        if points.machines.count_ones() != 1
            || points.funnels != mask
            || points.tunnels != 0
            || (endpoint.is_none() && matches!(end, Some(Ending::Insert | Ending::Blocked)))
        {
            return None;
        }
        let mut items = s.lines.items(line);
        let v = items.next()?;
        if v.uid != uid || v.count != 1 || v.locked || items.next().is_some() {
            return None;
        }
        let item = s.item(&v);
        if item.is_empty() || item.progress.is_some() || item.held_externally || item.stalled {
            return None;
        }
        let speed = s.lines.speed(line);
        // The freshly landed product must still be under the same press
        // when the bridge restores its lock after its first movement.
        if speed.abs() >= 0.5 - 1.0 / 512.0 {
            return None;
        }
        let segment = points.machines.trailing_zeros() as u8;
        if endpoint.is_some()
            && (segment == 0
                || segment >= shape.length - 1
                || (if speed > 0.0 {
                    shape.length - 1 - segment
                } else {
                    segment
                }) < 2)
        {
            return None;
        }
        let (rpm, output) = resolve(shape, segment, &item.item)?;
        if !rpm.is_finite() || rpm == 0.0 {
            return None;
        }
        let rate = press::tick_speed(rpm) as u32;
        let half = (press::CYCLE / 2) as u32;
        let hit = half.div_ceil(rate);
        let mut p = press_path(
            shape,
            speed,
            segment,
            hit,
            [&item.item, &output],
            v.pos,
            endpoint,
        )
        .ok()?
        .start(now);
        p.insert(0, 1).ok()?;
        let mut completion = |i: usize| -> Option<u64> {
            while p.jobs()[i].finished == 0 {
                p.advance_to(p.next_event()?).ok()?;
            }
            Some(p.now())
        };
        let arrival = completion(0)?;
        let impact = completion(1)?;
        let flight_end = completion(2)?;
        // Press::tick clamps at half-cycle, then stops on the turn AFTER
        // exceeding CYCLE. The first and last output turns already move.
        let wait = u64::from(half / rate);
        let release = impact.checked_add(wait + 2)?;
        let exit = flight_end.checked_add(wait)?;
        Some(Self {
            controller: shape.controller,
            uid,
            output,
            stage: Stage::Arrival,
            due: [arrival, impact, impact + 1, release, exit],
        })
    }
}

#[derive(Default)]
struct Observer {
    routes: routes::Tracker,
    active: HashMap<LineId, Forecast>,
    alarms: BTreeMap<u64, Vec<LineId>>,
    started: u64,
    matched: u64,
    cancelled: u64,
    mismatched: u64,
}

impl Observer {
    fn cancel(&mut self, line: LineId) {
        if self.active.remove(&line).is_some() {
            self.cancelled += 1;
            crate::glue::probe::count("factory.math_cancelled", 1);
        }
    }

    fn fail(&mut self, dim: usize, line: LineId, now: u64, why: &str) {
        let Some(f) = self.active.remove(&line) else {
            return;
        };
        self.mismatched += 1;
        crate::glue::probe::count("factory.math_mismatch", 1);
        if self.mismatched <= 20 {
            crate::create_log!(
                "[math] mismatch dim={dim} at={:?} stage={:?} expected={} actual={now} reason={why}",
                f.controller,
                f.stage,
                f.deadline()
            );
        }
    }

    fn observe(
        &mut self,
        dim: usize,
        now: u64,
        s: &Store,
        records: &[Record],
        resolve: impl Fn(LineShape, u8, &str) -> Option<(f32, String)>,
    ) {
        for r in records {
            let line = match *r {
                Record::Inserted { line, .. }
                | Record::Removed { line, .. }
                | Record::Locked { line, .. }
                | Record::Unlocked { line, .. } => line,
                Record::CountChanged { line, .. }
                | Record::Speed { line, .. }
                | Record::Reshaped { line } => {
                    self.cancel(line);
                    continue;
                }
                Record::Moved { .. } => continue,
            };
            let Some(f) = self.active.get_mut(&line) else {
                if let Record::Inserted {
                    uid,
                    count: 1,
                    tag: 0,
                    ..
                } = *r
                    && let Some(f) = Forecast::start(now, s, line, uid, None, &resolve)
                {
                    self.alarms.entry(f.deadline()).or_default().push(line);
                    self.active.insert(line, f);
                    self.started += 1;
                    crate::glue::probe::count("factory.math_started", 1);
                    if self.started == 1 {
                        crate::create_log!("[math] observing press in dim={dim}");
                    }
                }
                continue;
            };
            // Detachment may have happened later in the same journal.
            if s.controller_of(line).is_none() {
                self.cancel(line);
                continue;
            }
            let expected = f.deadline();
            let next = match (f.stage, r) {
                (Stage::Arrival, Record::Locked { uid, .. }) if *uid == f.uid => Stage::Impact,
                (
                    Stage::Impact,
                    Record::Removed {
                        uid,
                        reason: RemoveReason::Processed,
                        ..
                    },
                ) if *uid == f.uid => Stage::Product,
                (
                    Stage::Product,
                    Record::Inserted {
                        uid,
                        item,
                        count: 1,
                        tag,
                        ..
                    },
                ) if *tag != 0
                    && s.lines
                        .items(line)
                        .any(|v| v.uid == *uid && v.locked && v.item == *item)
                    && s.interner.key(*item) == f.output =>
                {
                    f.uid = *uid;
                    Stage::Release
                }
                (Stage::Release, Record::Locked { uid, .. }) if *uid == f.uid => continue,
                (Stage::Release, Record::Unlocked { uid, .. }) if *uid == f.uid => Stage::Exit,
                (
                    Stage::Exit,
                    Record::Removed {
                        uid,
                        reason: RemoveReason::Ejected,
                        ..
                    },
                ) if *uid == f.uid && now == expected => {
                    self.active.remove(&line);
                    self.matched += 1;
                    crate::glue::probe::count("factory.math_matched", 1);
                    if self.matched.is_power_of_two() {
                        crate::create_log!(
                            "[math] dim={dim} started={} matched={} cancelled={} mismatched={}",
                            self.started,
                            self.matched,
                            self.cancelled,
                            self.mismatched
                        );
                    }
                    continue;
                }
                (
                    _,
                    Record::Inserted { tag: 0, .. }
                    | Record::Removed {
                        reason:
                            RemoveReason::Extracted
                            | RemoveReason::Broken
                            | RemoveReason::ToLine
                            | RemoveReason::ToWorld,
                        ..
                    },
                ) => {
                    self.cancel(line);
                    continue;
                }
                _ => {
                    self.fail(dim, line, now, "unexpected event or product");
                    continue;
                }
            };
            if now != expected {
                self.fail(dim, line, now, "timing");
                continue;
            }
            f.stage = next;
            self.alarms.entry(f.deadline()).or_default().push(line);
        }
        while let Some((&due, _)) = self.alarms.first_key_value()
            && due <= now
        {
            let lines = self.alarms.remove(&due).unwrap_or_default();
            for line in lines {
                if self.active.get(&line).is_some_and(|f| f.deadline() == due) {
                    if matches!(
                        s.lines.observed_points(line),
                        None | Some((_, Some(Ending::Blocked | Ending::Insert)))
                    ) {
                        self.cancel(line);
                    } else {
                        self.fail(dim, line, now, "missing event");
                    }
                }
            }
        }
    }
}
