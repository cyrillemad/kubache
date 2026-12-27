//! Opt-in timings and counts of the server glue, for finding what a factory's tick and traffic
//! go to. Off unless `KUBACHE_CREATE_PROBE` is set (to anything but empty, `0` or `off`); when
//! off, each probe point is one load of a cached flag. When on, every [`REPORT_TICKS`] server
//! ticks it writes per-tick averages to the mod's log (`CREATE_DEBUG_LOG`, see `log.rs`) and
//! starts over:
//!
//! - `[probe] t <name> <µs/tick> us/tick <calls/tick> calls/tick max <µs> us`: a [`timer`];
//! - `[probe] n <name> <per tick>/tick`: a [`count`], with the engine's own counters
//!   (`create_engine::probe`) as `engine.*`;
//! - `[probe] peak <name> <value>`: the largest value a [`peak`] saw.
//!
//! Without a log the probe still runs but writes nothing.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Server ticks per report: 10 s at 20 TPS.
pub const REPORT_TICKS: u64 = 200;

static ON: OnceLock<bool> = OnceLock::new();

/// Whether the probe runs (`KUBACHE_CREATE_PROBE`).
#[inline]
pub fn on() -> bool {
    *ON.get_or_init(|| {
        std::env::var("KUBACHE_CREATE_PROBE")
            .is_ok_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("off"))
    })
}

/// How many net-server fixes [`net_fix`] knows.
pub const NET_FIXES: usize = 9;

/// The fixes that are off unless `KUBACHE_NET_FIX<n>=1` turns them on: 6 measured no gain.
const OFF_BY_DEFAULT: &[usize] = &[6];

/// Whether net-server fix `n` is on (docs/fronts/net-server.md §4.2, §6):
/// 1. a carrying belt's `Shown` quiet;
/// 2. belt saves whose items only moved deferred;
/// 3. `BELT_STATE` only on change;
/// 4. a turning belt's empty ↔ carrying flip quiet (fix 0);
/// 5. `Shown` compared glue-side and its quiet writes on the deferred-save cadence;
/// 6. a column flush reads blocks from the engine instead of the host (off by default);
/// 7. a record whose only changes are counters the save rewrites (`Subsystem::live_keys`) is not
///    marked changed;
/// 8. a belt whose save is deferred (fix 2) keeps its last published record in column flushes;
/// 9. a belt refuses an insert from above (a hopper's offer) before it builds the item, as
///    `insertItem` checks `canInsertAt` first.
///
/// All are on unless `KUBACHE_NET_FIX=0` turns them all off, or `KUBACHE_NET_FIX<n>=0` that one;
/// those in `OFF_BY_DEFAULT` need `KUBACHE_NET_FIX<n>=1`. A bench compares both builds' worth
/// from one build.
pub fn net_fix(n: usize) -> bool {
    static FIXES: OnceLock<[bool; NET_FIXES]> = OnceLock::new();
    let fixes = FIXES.get_or_init(|| {
        let off = |name: &str| std::env::var(name).is_ok_and(|v| v == "0" || v == "off");
        let on = |name: &str| std::env::var(name).is_ok_and(|v| v == "1" || v == "on");
        let all = !off("KUBACHE_NET_FIX");
        let fixes: [bool; NET_FIXES] = std::array::from_fn(|i| {
            let name = format!("KUBACHE_NET_FIX{}", i + 1);
            let wanted = if OFF_BY_DEFAULT.contains(&(i + 1)) {
                on(&name)
            } else {
                !off(&name)
            };
            all && wanted
        });
        crate::create_log!(
            "[create] net fixes on: {fixes:?} (KUBACHE_NET_FIX, KUBACHE_NET_FIX1..{NET_FIXES})"
        );
        fixes
    });
    n.checked_sub(1)
        .and_then(|i| fixes.get(i))
        .copied()
        .unwrap_or(false)
}

#[derive(Clone, Copy, Default)]
struct Timing {
    total: Duration,
    calls: u64,
    max: Duration,
}

struct State {
    ticks: u64,
    timers: BTreeMap<&'static str, Timing>,
    counts: BTreeMap<String, u64>,
    peaks: BTreeMap<&'static str, u64>,
}

/// One for the server: level ticks may run on several threads, and the report covers them all.
static STATE: Mutex<State> = Mutex::new(State {
    ticks: 0,
    timers: BTreeMap::new(),
    counts: BTreeMap::new(),
    peaks: BTreeMap::new(),
});

fn with_state(f: impl FnOnce(&mut State)) {
    if let Ok(mut s) = STATE.lock() {
        f(&mut s);
    }
}

/// Times its scope under `name` when the probe is on.
#[must_use = "a timer measures until it is dropped"]
pub struct Timer(Option<(&'static str, Instant)>);

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some((name, start)) = self.0.take() {
            let elapsed = start.elapsed();
            with_state(|s| {
                let t = s.timers.entry(name).or_default();
                t.total += elapsed;
                t.calls += 1;
                t.max = t.max.max(elapsed);
            });
        }
    }
}

/// `let _t = probe::timer("belt.send");`: times the rest of the scope.
#[inline]
pub fn timer(name: &'static str) -> Timer {
    Timer(on().then(|| (name, Instant::now())))
}

/// Runs `f`, timed under `name`.
#[inline]
pub fn time<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
    let _t = timer(name);
    f()
}

fn add_count(name: &str, n: u64) {
    with_state(|s| match s.counts.get_mut(name) {
        Some(c) => *c += n,
        None => {
            s.counts.insert(name.to_owned(), n);
        }
    });
}

/// Adds `n` to the count `name`.
#[inline]
pub fn count(name: &str, n: u64) {
    if on() && n > 0 {
        add_count(name, n);
    }
}

/// Adds `n` to the count `<prefix>.<key>.<suffix>`, building the name only when on: for a name
/// that holds a runtime key (a field, a channel).
#[inline]
pub fn count_keyed(prefix: &str, key: &str, suffix: &str, n: u64) {
    if on() && n > 0 {
        add_count(&format!("{prefix}.{key}.{suffix}"), n);
    }
}

/// Keeps the largest `value` seen for `name` in this report.
#[inline]
pub fn peak(name: &'static str, value: u64) {
    if on() {
        with_state(|s| {
            let p = s.peaks.entry(name).or_default();
            *p = (*p).max(value);
        });
    }
}

/// The end of a server tick: every [`REPORT_TICKS`], the report.
pub fn server_tick_end() {
    if !on() {
        return;
    }
    // The walk's timers cost ≈ 0.25 µs an entity: only with `KUBACHE_WALK_PROBE=1` as well.
    static WALK: OnceLock<bool> = OnceLock::new();
    let walk = *WALK.get_or_init(|| std::env::var("KUBACHE_WALK_PROBE").is_ok_and(|v| v == "1"));
    create_engine::probe::TIMING.store(walk, std::sync::atomic::Ordering::Relaxed);
    let mut report = None;
    with_state(|s| {
        s.ticks += 1;
        if s.ticks < REPORT_TICKS {
            return;
        }
        for (name, c) in create_engine::probe::all() {
            let n = c.take();
            if n > 0 {
                *s.counts.entry(name.to_owned()).or_default() += n;
            }
        }
        report = Some((
            std::mem::take(&mut s.ticks),
            std::mem::take(&mut s.timers),
            std::mem::take(&mut s.counts),
            std::mem::take(&mut s.peaks),
        ));
    });
    let Some((ticks, timers, counts, peaks)) = report else {
        return;
    };
    let per = ticks as f64;
    let fixes: [bool; NET_FIXES] = std::array::from_fn(|i| net_fix(i + 1));
    crate::create_log!("[probe] report over {ticks} server ticks, net fixes {fixes:?}");
    for (name, t) in &timers {
        crate::create_log!(
            "[probe] t {name} {:.1} us/tick {:.2} calls/tick max {:.1} us",
            t.total.as_secs_f64() * 1e6 / per,
            t.calls as f64 / per,
            t.max.as_secs_f64() * 1e6,
        );
    }
    for (name, n) in &counts {
        crate::create_log!("[probe] n {name} {:.2}/tick", *n as f64 / per);
    }
    for (name, v) in &peaks {
        crate::create_log!("[probe] peak {name} {v}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_off_records_nothing() {
        // The probe is off in tests unless the environment turns it on.
        if on() {
            return;
        }
        drop(timer("probe.test"));
        count("probe.test", 1);
        let s = STATE.lock().unwrap();
        assert!(!s.timers.contains_key("probe.test"));
        assert!(!s.counts.contains_key("probe.test"));
    }
}
