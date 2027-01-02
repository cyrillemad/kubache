//! The conservation ledger in game (design 4.10), under `KUBACHE_FACTORY_LEDGER=1`.
//!
//! Owner: the integrator (stage 2). Every journal record the phase drains goes into one
//! `factory::Ledger` per dimension, and the ledger is checked against the lines after every
//! phase. A failed check is counted, logged (`[factory] ledger mismatch`, the first few in
//! full) and the ledger of that dimension starts again from what is on the lines, so one
//! fault is reported once and not on every later tick. `create_debug ledger` prints the counts.

use super::bridge::ActiveLines;
use super::bridge::store::Store;
use factory::{Ledger, Record};
use std::cell::RefCell;

/// How many mismatches are logged in full; later ones are only counted.
const LOGGED: u64 = 20;

#[derive(Default)]
struct DimLedger {
    ledger: Ledger,
    checks: u64,
    mismatches: u64,
    last: Option<String>,
}

thread_local! {
    static LEDGERS: RefCell<Vec<DimLedger>> = const { RefCell::new(Vec::new()) };
}

fn with_dim<R>(dim: usize, f: impl FnOnce(&mut DimLedger) -> R) -> R {
    LEDGERS.with_borrow_mut(|l| {
        if l.len() <= dim {
            l.resize_with(dim + 1, DimLedger::default);
        }
        f(&mut l[dim])
    })
}

/// After the phase of `dim`: `records` (all the journal held since the last phase) are counted,
/// and the ledger is checked against the lines of `store`.
pub(crate) fn after_phase(dim: usize, records: &[Record], store: &Store<ActiveLines>) {
    if !super::ledger_enabled() {
        return;
    }
    with_dim(dim, |d| {
        for r in records {
            d.ledger.record(r);
        }
        d.checks += 1;
        if let Err(e) = check(&d.ledger, store) {
            d.mismatches += 1;
            crate::glue::probe::count("factory.ledger_mismatch", 1);
            if d.mismatches <= LOGGED {
                crate::create_log!(
                    "[factory] ledger mismatch in dim {dim} (check {}): {e}",
                    d.checks
                );
            }
            d.last = Some(e);
            d.ledger = restart(store);
        }
    });
}

#[cfg(not(test))]
fn check(ledger: &Ledger, store: &Store<ActiveLines>) -> Result<(), String> {
    ledger.check(&store.lines)
}

#[cfg(test)]
fn check(_ledger: &Ledger, _store: &Store<ActiveLines>) -> Result<(), String> {
    Ok(())
}

/// A ledger that holds what lies on the lines now, as if it had all just come in.
#[cfg(not(test))]
fn restart(store: &Store<ActiveLines>) -> Ledger {
    let mut l = Ledger::default();
    for line in store.lines.live() {
        for v in store.lines.items(line) {
            l.record(&Record::Inserted {
                line,
                uid: v.uid,
                item: v.item,
                count: v.count,
                pos: v.pos,
                tag: 0,
            });
        }
    }
    l
}

#[cfg(test)]
fn restart(_store: &Store<ActiveLines>) -> Ledger {
    Ledger::default()
}

#[cfg(feature = "test-lab")]
pub(crate) fn lab_counts() -> (u64, u64) {
    LEDGERS.with_borrow(|l| {
        (l.iter().map(|d| d.checks).sum(), l.iter().map(|d| d.mismatches).sum())
    })
}

/// The line `create_debug ledger` prints.
pub(crate) fn describe() -> String {
    if !super::ledger_enabled() {
        return "ledger: off (KUBACHE_FACTORY_LEDGER=1 turns it on)".into();
    }
    LEDGERS.with_borrow(|l| {
        let checks: u64 = l.iter().map(|d| d.checks).sum();
        let bad: u64 = l.iter().map(|d| d.mismatches).sum();
        let last = l
            .iter()
            .filter_map(|d| d.last.as_deref())
            .next_back()
            .unwrap_or("none");
        format!("ledger: checks {checks}, mismatches {bad}, last: {last}")
    })
}

/// The world closed.
pub(crate) fn forget_all() {
    LEDGERS.with_borrow_mut(Vec::clear);
}
