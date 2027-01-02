//! Process-wide server settings. Never change belt ownership, tickets or
//! the world format as a side effect of selecting a performance profile.
use std::{cell::Cell, sync::OnceLock};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    name: &'static str,
    pub save_delta: bool,
    pub pipe_events: bool,
}

fn resolve(profile: Option<&str>, save: bool, pipes: bool) -> Settings {
    let (name, save_delta, pipe_events) = match profile {
        Some("efficient") => ("efficient", true, true),
        Some("standard") => ("standard", false, false),
        None if save || pipes => ("custom", save, pipes),
        None => ("standard", false, false),
        Some(_) => ("invalid", false, false),
    };
    Settings {
        name,
        save_delta,
        pipe_events,
    }
}

pub(crate) fn settings() -> &'static Settings {
    static SETTINGS: OnceLock<Settings> = OnceLock::new();
    SETTINGS.get_or_init(|| {
        let on = |k| std::env::var(k).is_ok_and(|v| v == "1");
        let profile = std::env::var_os("KUBACHE_FACTORY_PROFILE");
        resolve(
            profile.as_ref().map(|v| v.to_str().unwrap_or("")),
            on("KUBACHE_SAVE_DELTA"),
            on("KUBACHE_PIPE_EVENTS"),
        )
    })
}

// Like the ledger, scoped to the server thread and reset on world open.
// Keep the counter path available without the detailed timing probe.
#[derive(Clone, Copy, Default)]
struct Totals {
    changed: u64,
    fallback: u64,
    skipped: u64,
}

thread_local! {
    static TOTALS: Cell<Totals> = Cell::default();
}

pub(crate) fn patched(changed: usize) {
    TOTALS.with(|cell| {
        let t = cell.get();
        cell.set(Totals {
            changed: t.changed.saturating_add(changed as u64),
            ..t
        });
    });
}

pub(crate) fn fallback() {
    TOTALS.with(|cell| {
        let t = cell.get();
        cell.set(Totals {
            fallback: t.fallback.saturating_add(1),
            ..t
        });
    });
}

pub(crate) fn skipped() {
    TOTALS.with(|cell| {
        let t = cell.get();
        cell.set(Totals {
            skipped: t.skipped.saturating_add(1),
            ..t
        });
    });
}

#[cfg(feature = "test-lab")]
pub(crate) fn lab_profile() -> (bool, u64, u64, u64) {
    let s = settings();
    let t = TOTALS.get();
    (s.name == "efficient" && s.save_delta && s.pipe_events, t.changed, t.fallback, t.skipped)
}

pub(super) fn describe() -> String {
    let s = settings();
    let t = TOTALS.get();
    format!(
        "factory profile={} save_delta={} pipe_events={} belts={} patched={} fallback={} skipped={}",
        s.name,
        u8::from(s.save_delta),
        u8::from(s.pipe_events),
        if super::enabled() { "new" } else { "old" },
        t.changed,
        t.fallback,
        t.skipped
    )
}

pub(super) fn opened() {
    TOTALS.set(Totals::default());
    if settings().name == "invalid" {
        log::warn!(
            "create: unknown KUBACHE_FACTORY_PROFILE, disabling delta saves and pipe events"
        );
    }
    crate::create_log!("[create] {}", describe());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_rollback_wins_over_inherited_switches() {
        for (name, save, pipes, expected) in [
            (None, false, false, ("standard", false, false)),
            (None, true, false, ("custom", true, false)),
            (None, false, true, ("custom", false, true)),
            (Some("efficient"), false, false, ("efficient", true, true)),
            (Some("standard"), true, true, ("standard", false, false)),
            (Some("typo"), true, true, ("invalid", false, false)),
        ] {
            let s = resolve(name, save, pipes);
            assert_eq!((s.name, s.save_delta, s.pipe_events), expected);
        }
    }

    #[test]
    fn counters_are_per_world() {
        opened();
        patched(3);
        fallback();
        skipped();
        assert!(describe().ends_with("patched=3 fallback=1 skipped=1"));
        opened();
        assert!(describe().ends_with("patched=0 fallback=0 skipped=0"));
    }
}
