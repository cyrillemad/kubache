//! Sending a report from the game: on a worker thread, so the game keeps drawing, with its
//! progress kept under a ticket the form reads every frame.

use std::io::Read;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::{BugReport, Outcome};

/// How long a receiver may take to answer.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The most of an answer read: answers are a few dozen bytes.
const ANSWER_LIMIT: u64 = 64 * 1024;
/// The most finished tickets kept; the oldest go first.
const KEPT: usize = 64;

/// Posts `report` to `url` and waits for the answer. `language` is sent as `Accept-Language`.
/// The log goes without its chat, whatever the caller put there ([`without_chat`](crate::without_chat)).
/// `token` ([`set_token`](crate::set_token)) as `Authorization: Bearer`.
pub fn send(
    url: &str,
    report: &BugReport,
    language: Option<&str>,
    token: Option<&str>,
) -> Outcome {
    let report = BugReport {
        log: crate::without_chat(&report.log),
        ..report.clone()
    };
    let Ok(body) = serde_json::to_vec(&report) else {
        return Outcome::Refused(crate::error::BAD_REQUEST.into());
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .redirects(0)
        .build();
    let mut request = agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("User-Agent", &format!("kubache/{}", report.version));
    if let Some(language) = language {
        request = request.set("Accept-Language", language);
    }
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let response = match request.send_bytes(&body) {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(_)) => return Outcome::Unreachable,
    };
    let status = response.status();
    let mut answer = Vec::new();
    if response
        .into_reader()
        .take(ANSWER_LIMIT)
        .read_to_end(&mut answer)
        .is_err()
    {
        return Outcome::Unreachable;
    }
    crate::outcome(status, &answer)
}

static NEXT: AtomicU64 = AtomicU64::new(1);
/// Each ticket's outcome, `None` while it is being sent.
static TICKETS: Mutex<Vec<(u64, Option<Outcome>)>> = Mutex::new(Vec::new());

fn tickets() -> std::sync::MutexGuard<'static, Vec<(u64, Option<Outcome>)>> {
    TICKETS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Builds a report with `build` and sends it to `url`, both on a worker thread; returns its
/// ticket for [`status`] at once. A panic in `build` or in sending ends as
/// [`Outcome::Unreachable`], never as a report that stays "sending".
pub fn spawn<F>(url: String, language: Option<String>, build: F) -> u64
where
    F: FnOnce() -> BugReport + Send + 'static,
{
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut all = tickets();
        all.push((ticket, None));
        // Forget the oldest finished ones; one still sending is kept.
        while all.len() > KEPT {
            match all.iter().position(|(_, o)| o.is_some()) {
                Some(i) => drop(all.remove(i)),
                None => break,
            }
        }
    }
    let finish = move |outcome: Outcome| {
        if let Some(slot) = tickets().iter_mut().find(|(t, _)| *t == ticket) {
            slot.1 = Some(outcome);
        }
    };
    let worker = std::thread::Builder::new()
        .name("Bug report".into())
        .spawn(move || {
            // A panic leaves nothing half-done behind: the ticket just ends unreachable.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let mut report = build();
                report.clip();
                send(&url, &report, language.as_deref(), crate::token())
            }))
            .unwrap_or(Outcome::Unreachable);
            finish(outcome);
        });
    if worker.is_err()
        && let Some(slot) = tickets().iter_mut().find(|(t, _)| *t == ticket)
    {
        slot.1 = Some(Outcome::Unreachable);
    }
    ticket
}

/// A ticket's progress: `None` for one [`spawn`] never gave (or long forgotten), `Some(None)`
/// while it is being sent, `Some(Some(outcome))` once it is done.
pub fn status(ticket: u64) -> Option<Option<Outcome>> {
    tickets()
        .iter()
        .find(|(t, _)| *t == ticket)
        .map(|(_, o)| o.clone())
}
