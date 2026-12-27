//! Integration tests for `kubache_report`'s receiver: the store, the limits and the HTTP surface.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sunrise_bug_report::{Accepted, Refusal};
use tempfile::TempDir;
use tower::ServiceExt;

use dist_format::report_token::{GateKey, TOKEN_TTL_SECS, TokenSigner};
use kubache_report::api::{AppState, BAD_TOKEN, BLOCKED, UPDATE_REQUIRED, router};
use kubache_report::limit::{Limiter, Limits};
use kubache_report::store::{Filter, SCHEMA_VERSION, Store, Stored};

const START: i64 = 1_700_000_000;
/// A player's address, as the socket sees it (no proxy).
const PLAYER: &str = "203.0.113.9:40000";

/// A service under test, its database in a folder of its own and its clock turned by hand.
struct App {
    router: axum::Router,
    dir: TempDir,
    now: Arc<AtomicI64>,
}

impl App {
    fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    fn with_limits(limits: Limits) -> Self {
        Self::build(limits, Vec::new(), false)
    }

    /// A service that checks the tokens of [`gate`].
    fn checking(limits: Limits, require_token: bool) -> Self {
        let key = gate().public_base64().parse().unwrap();
        Self::build(limits, vec![key], require_token)
    }

    fn build(limits: Limits, gate_keys: Vec<GateKey>, require_token: bool) -> Self {
        let dir = TempDir::new().unwrap();
        let now = Arc::new(AtomicI64::new(START));
        let clock = now.clone();
        let state = Arc::new(AppState {
            store: Mutex::new(Store::open(&dir.path().join("reports.sqlite")).unwrap()),
            limiter: Limiter::default(),
            limits,
            gate_keys,
            require_token,
            clock: Arc::new(move || clock.load(Ordering::SeqCst)),
        });
        App {
            router: router(state),
            dir,
            now,
        }
    }

    fn set_clock(&self, t: i64) {
        self.now.store(t, Ordering::SeqCst);
    }

    /// Posts `body` from the socket address `peer`, with these extra headers: `(status, text)`.
    async fn post_from(
        &self,
        peer: &str,
        headers: &[(&str, &str)],
        body: impl Into<Body>,
    ) -> (u16, String) {
        let mut req = Request::post("/v1/report").header("content-type", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut req = req.body(body.into()).unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn post(&self, peer: &str, report: &Value) -> (u16, String) {
        self.post_from(peer, &[], report.to_string()).await
    }

    /// Posts one report from [`PLAYER`]; panics unless it was kept.
    async fn post_ok(&self, report: &Value) -> Accepted {
        let (status, text) = self.post(PLAYER, report).await;
        assert_eq!(status, 200, "the report should be kept, got: {text}");
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{text} is not an Accepted: {e}"))
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("reports.sqlite")).unwrap()
    }

    fn ids(&self) -> Vec<String> {
        self.store()
            .list(&Filter {
                limit: u32::MAX,
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect()
    }
}

/// The gate whose tokens [`App::checking`] takes.
fn gate() -> TokenSigner {
    TokenSigner::new([7; 32])
}

fn bearer(signer: &TokenSigner, nick: &str, now: i64) -> String {
    format!("Bearer {}", signer.issue(nick, "alpha-12", now).0)
}

fn report(name: &str, happened: &str) -> Value {
    json!({
        "format": 1,
        "category": "bug",
        "happened": happened,
        "name": name,
        "version": "2026-12-15.1",
        "channel": "alpha",
        "server": "play.example.test:25565",
        "sent_at": 1_700_000_000u64,
        "system": [
            ["Operating System", "Windows 11 (amd64) version 10.0"],
            ["Graphics Adapter", "NVIDIA GeForce RTX 3070 (Vulkan, driver 566.36)"]
        ],
        "log": "[12:00:01] [Render thread/INFO]: Stopping!\n"
    })
}

fn refusal(text: &str) -> Refusal {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{text} is not a Refusal: {e}"))
}

fn is_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 8
        && parts[0].bytes().all(|b| b.is_ascii_digit())
        && parts[1].len() == 6
        && parts[1].bytes().all(|b| b.is_ascii_digit())
        && parts[2].len() == 8
        && parts[2].bytes().all(|b| b.is_ascii_hexdigit())
}

// (1) A valid report is kept whole, with what the connection said.

#[tokio::test]
async fn valid_report_is_kept() {
    let app = App::new();
    let (status, text) = app
        .post_from(
            PLAYER,
            &[
                ("user-agent", "kubache/2026-12-15.1"),
                ("accept-language", "ru-RU"),
            ],
            report("Tester", "The chunk vanished").to_string(),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let accepted: Accepted = serde_json::from_str(&text).unwrap();
    assert!(
        is_id(&accepted.id),
        "id {:?} is not YYYYMMDD-HHMMSS-8hex",
        accepted.id
    );
    assert!(
        accepted.id.starts_with("20231114-221320-"),
        "{}",
        accepted.id
    );

    let stored = app
        .store()
        .get(&accepted.id)
        .unwrap()
        .expect("the report is there");
    assert_eq!(stored.received, START);
    assert_eq!(stored.format, 1);
    assert_eq!(stored.ip, "203.0.113.9");
    assert_eq!(stored.user_agent.as_deref(), Some("kubache/2026-12-15.1"));
    assert_eq!(stored.accept_language.as_deref(), Some("ru-RU"));
    assert_eq!(
        stored.os.as_deref(),
        Some("Windows 11 (amd64) version 10.0")
    );
    assert_eq!(
        stored.gpu.as_deref(),
        Some("NVIDIA GeForce RTX 3070 (Vulkan, driver 566.36)")
    );
    assert_eq!(stored.name, "Tester");
    assert_eq!(stored.version, "2026-12-15.1");
    assert_eq!(stored.channel, "alpha");
    assert_eq!(stored.server.as_deref(), Some("play.example.test:25565"));
    assert_eq!(stored.sent_at, 1_700_000_000);
    assert_eq!(stored.happened, "The chunk vanished");
    assert_eq!(stored.log, "[12:00:01] [Render thread/INFO]: Stopping!\n");
    assert_eq!(stored.status, "new");
    assert_eq!(stored.note, None);
    assert_eq!(stored.system.len(), 2);
    assert_eq!(stored.system[0].0, "Operating System");

    // The list never reads the log table.
    let listed = app
        .store()
        .list(&Filter {
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, accepted.id);
    assert_eq!(listed[0].log, "");
    assert_eq!(listed[0].happened, "The chunk vanished");
}

// (2) Filters, newest first.

#[tokio::test]
async fn list_filters_and_order() {
    let app = App::new();
    let mut ids = Vec::new();
    for (i, version) in ["b1", "b1", "b2"].iter().enumerate() {
        app.set_clock(START + 100 * i as i64);
        let mut r = report("Tester", "boom");
        r["version"] = json!(version);
        ids.push(app.post_ok(&r).await.id);
    }
    app.set_clock(START + 500);
    let mut r = report("Tester", "later");
    r["version"] = json!("b1");
    let last = app.post_ok(&r).await;

    let all = |f: Filter| app.store().list(&f).unwrap();

    let listed = all(Filter {
        limit: 10,
        ..Default::default()
    });
    let order: Vec<&str> = listed.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(order, [last.id.as_str(), &ids[2], &ids[1], &ids[0]]);

    // since is inclusive, until exclusive.
    assert_eq!(
        all(Filter {
            since: Some(START + 100),
            limit: 10,
            ..Default::default()
        })
        .len(),
        3
    );
    assert_eq!(
        all(Filter {
            until: Some(START + 200),
            limit: 10,
            ..Default::default()
        })
        .len(),
        2
    );
    let between = all(Filter {
        since: Some(START + 100),
        until: Some(START + 300),
        limit: 10,
        ..Default::default()
    });
    assert_eq!(
        between.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        [ids[2].clone(), ids[1].clone()]
    );

    // By build.
    assert_eq!(
        all(Filter {
            version: Some("b1".into()),
            limit: 10,
            ..Default::default()
        })
        .len(),
        3
    );
    let b2 = all(Filter {
        version: Some("b2".into()),
        limit: 10,
        ..Default::default()
    });
    assert_eq!(b2.len(), 1);
    assert_eq!(b2[0].id, ids[2]);
    assert!(
        all(Filter {
            version: Some("b3".into()),
            limit: 10,
            ..Default::default()
        })
        .is_empty()
    );

    // By status.
    assert_eq!(
        all(Filter {
            status: Some("new".into()),
            limit: 10,
            ..Default::default()
        })
        .len(),
        4
    );
    app.store().set_status(&last.id, "seen", None).unwrap();
    let seen = all(Filter {
        status: Some("seen".into()),
        limit: 10,
        ..Default::default()
    });
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].id, last.id);
    assert_eq!(
        all(Filter {
            status: Some("new".into()),
            limit: 10,
            ..Default::default()
        })
        .len(),
        3
    );

    // The limit keeps the newest.
    let two = all(Filter {
        limit: 2,
        ..Default::default()
    });
    assert_eq!(two.len(), 2);
    assert_eq!(two[0].id, last.id);
    assert_eq!(two[1].id, ids[2]);
}

// (3) Triage.

#[tokio::test]
async fn set_status() {
    let app = App::new();
    let first = app.post_ok(&report("Tester", "one")).await;
    let second = app.post_ok(&report("Tester", "two")).await;

    assert!(app.store().set_status(&first.id, "seen", None).unwrap());
    let seen = app.store().get(&first.id).unwrap().unwrap();
    assert_eq!(seen.status, "seen");
    assert_eq!(seen.note, None);

    assert!(
        app.store()
            .set_status(&second.id, "fixed", Some("reproduced; patched"))
            .unwrap()
    );
    let fixed = app.store().get(&second.id).unwrap().unwrap();
    assert_eq!(fixed.status, "fixed");
    assert_eq!(fixed.note.as_deref(), Some("reproduced; patched"));
    // A status change without a note keeps the note.
    assert!(app.store().set_status(&second.id, "seen", None).unwrap());
    assert_eq!(
        app.store()
            .get(&second.id)
            .unwrap()
            .unwrap()
            .note
            .as_deref(),
        Some("reproduced; patched")
    );

    let err = app
        .store()
        .set_status(&first.id, "wontfix", None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown status"), "{err}");
    assert_eq!(app.store().get(&first.id).unwrap().unwrap().status, "seen");

    assert!(!app.store().set_status("no-such-id", "seen", None).unwrap());
    assert!(
        !app.store()
            .set_status("' OR 1=1 --", "fixed", Some("x"))
            .unwrap()
    );
    assert_eq!(app.store().get(&first.id).unwrap().unwrap().status, "seen");
    assert_eq!(app.store().get("' OR 1=1 --").unwrap(), None);
}

// (4) Migration.

#[test]
fn migration_from_an_empty_file() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("reports.sqlite");
    // An empty file, as `touch` leaves it.
    std::fs::write(&db, b"").unwrap();

    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(store.journal_mode().unwrap(), "wal");
    assert!(
        store
            .list(&Filter {
                limit: 10,
                ..Default::default()
            })
            .unwrap()
            .is_empty()
    );

    store
        .insert(&Stored {
            id: "20231114-221320-abcd1234".into(),
            received: START,
            format: 1,
            ip: "203.0.113.9".into(),
            user_agent: None,
            accept_language: None,
            verified_nick: None,
            name: "Tester".into(),
            version: "b1".into(),
            channel: "alpha".into(),
            server: None,
            sent_at: START,
            os: None,
            gpu: None,
            happened: "kept across a reopen".into(),
            system: vec![("Operating System".into(), "Linux".into())],
            status: "new".into(),
            note: None,
            log: "the end of the log".into(),
        })
        .unwrap();
    drop(store);

    // Reopening keeps the rows and runs no step twice.
    let store = Store::open(&db).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let found = store.get("20231114-221320-abcd1234").unwrap().unwrap();
    assert_eq!(found.happened, "kept across a reopen");
    assert_eq!(found.log, "the end of the log");
    assert_eq!(
        found.system,
        vec![("Operating System".to_string(), "Linux".to_string())]
    );
    drop(store);

    // A database from a newer build is refused.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA user_version = 99").unwrap();
    drop(conn);
    let err = Store::open(&db)
        .err()
        .expect("a newer schema is refused")
        .to_string();
    assert!(err.contains("99") && err.contains("newer"), "{err}");
}

// (5) Refusals.

#[tokio::test]
async fn body_over_the_limit_is_too_large() {
    let app = App::new();
    let mut r = report("Tester", "boom");
    r["log"] = json!("x".repeat(1024 * 1024));
    let (status, text) = app.post(PLAYER, &r).await;
    assert_eq!(status, 413, "{text}");
    let refusal = refusal(&text);
    assert_eq!(refusal.error, sunrise_bug_report::error::TOO_LARGE);
    assert_eq!(refusal.retry_after, None);
    assert!(app.ids().is_empty());
}

#[tokio::test]
async fn body_that_is_not_a_report_is_bad_request() {
    let app = App::new();
    for body in ["not a report at all", "{}", "[1,2]", r#"{"format":"1"}"#] {
        let (status, text) = app.post_from(PLAYER, &[], body).await;
        assert_eq!(status, 400, "{body}: {text}");
        assert_eq!(
            refusal(&text).error,
            sunrise_bug_report::error::BAD_REQUEST,
            "{body}"
        );
    }
    assert!(app.ids().is_empty());
}

#[tokio::test]
async fn another_format_is_unsupported() {
    let app = App::new();
    let mut r = report("Tester", "boom");
    r["format"] = json!(2);
    let (status, text) = app.post(PLAYER, &r).await;
    assert_eq!(status, 400, "{text}");
    assert_eq!(
        refusal(&text).error,
        sunrise_bug_report::error::UNSUPPORTED_FORMAT
    );
    assert!(app.ids().is_empty());
}

#[tokio::test]
async fn reports_outside_the_limits_are_invalid() {
    let app = App::new();
    let mut cases = vec![
        report("Tester", ""),
        report("Tester", "   \n"),
        report("", "boom"),
        report(&"n".repeat(129), "boom"),
        report("Tester", &"h".repeat(16 * 1024 + 1)),
    ];
    let mut r = report("Tester", "boom");
    r["category"] = json!("performance");
    cases.push(r);
    let mut r = report("Tester", "boom");
    r["system"] = json!(vec![["k", "v"]; 65]);
    cases.push(r);
    let mut r = report("Tester", "boom");
    r["log"] = json!("l".repeat(256 * 1024 + 1));
    cases.push(r);
    for r in &cases {
        let (status, text) = app.post(PLAYER, r).await;
        assert_eq!(status, 400, "{text}");
        assert_eq!(refusal(&text).error, sunrise_bug_report::error::INVALID);
    }
    assert!(app.ids().is_empty());
    // Refusals take nothing from the limit.
    for _ in 0..10 {
        app.post_ok(&report("Tester", "boom")).await;
    }
}

#[tokio::test]
async fn per_hour_limit() {
    let app = App::new();
    for _ in 0..10 {
        app.post_ok(&report("Tester", "boom")).await;
    }
    app.set_clock(START + 600);
    let (status, text) = app.post(PLAYER, &report("Tester", "boom")).await;
    assert_eq!(status, 429, "{text}");
    let refusal = refusal(&text);
    assert_eq!(refusal.error, sunrise_bug_report::error::RATE_LIMITED);
    assert_eq!(refusal.retry_after, Some(3000));

    // Another address still passes.
    let (status, text) = app
        .post("198.51.100.3:1234", &report("Tester", "boom"))
        .await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(app.ids().len(), 11);

    // After the hour, the first address may send again.
    app.set_clock(START + 3600);
    let (status, text) = app.post(PLAYER, &report("Tester", "boom")).await;
    assert_eq!(status, 200, "{text}");
}

#[tokio::test]
async fn per_day_limit() {
    let app = App::with_limits(Limits {
        per_hour: 100,
        per_day: 2,
        ..Limits::default()
    });
    app.post_ok(&report("Tester", "one")).await;
    app.post_ok(&report("Tester", "two")).await;
    // Another address, the same UTC day: the day's bound holds however many addresses send.
    let (status, text) = app
        .post("198.51.100.3:1234", &report("Tester", "three"))
        .await;
    assert_eq!(status, 429, "{text}");
    let refusal = refusal(&text);
    assert_eq!(refusal.error, sunrise_bug_report::error::RATE_LIMITED);
    let next_day = (START.div_euclid(86_400) + 1) * 86_400;
    assert_eq!(refusal.retry_after, Some((next_day - START) as u64));

    app.set_clock(next_day);
    let (status, text) = app
        .post("198.51.100.3:1234", &report("Tester", "three"))
        .await;
    assert_eq!(status, 200, "{text}");
}

#[tokio::test]
async fn per_address_day_limit() {
    let app = App::with_limits(Limits {
        per_hour: 100,
        per_ip_day: 2,
        ..Limits::default()
    });
    app.post_ok(&report("Tester", "one")).await;
    app.set_clock(START + 600);
    app.post_ok(&report("Tester", "two")).await;
    // Later, the same address, the same UTC day (START is 22:13 UTC): refused until the next day.
    app.set_clock(START + 1200);
    let (status, text) = app.post(PLAYER, &report("Tester", "three")).await;
    assert_eq!(status, 429, "{text}");
    let refusal = refusal(&text);
    assert_eq!(refusal.error, sunrise_bug_report::error::RATE_LIMITED);
    let next_day = (START.div_euclid(86_400) + 1) * 86_400;
    assert_eq!(
        refusal.retry_after,
        Some((next_day - START - 1200) as u64)
    );
    // Another address is not held by it.
    let (status, text) = app
        .post("198.51.100.3:1234", &report("Tester", "other"))
        .await;
    assert_eq!(status, 200, "{text}");
    // The next day the first address may send again.
    app.set_clock(next_day);
    let (status, text) = app.post(PLAYER, &report("Tester", "three")).await;
    assert_eq!(status, 200, "{text}");
}

#[tokio::test]
async fn a_full_database_takes_no_report() {
    // Any database holds a few pages, so one byte is always past the bound.
    let app = App::with_limits(Limits {
        max_storage: 1,
        ..Limits::default()
    });
    let (status, text) = app.post(PLAYER, &report("Tester", "boom")).await;
    assert_eq!(status, 503, "{text}");
    assert_eq!(refusal(&text).error, kubache_report::api::STORAGE_FULL);
    assert_eq!(app.store().count(&Filter::default(), &[]).unwrap(), 0);
}

/// A report as kept, with this id.
fn stored(id: &str) -> Stored {
    Stored {
        id: id.to_owned(),
        received: START,
        format: sunrise_bug_report::FORMAT,
        ip: "198.51.100.1".into(),
        user_agent: None,
        accept_language: None,
        verified_nick: None,
        name: "Tester".into(),
        version: "2026-12-16.1".into(),
        channel: "alpha".into(),
        server: None,
        sent_at: START,
        os: None,
        gpu: None,
        happened: "boom".into(),
        system: Vec::new(),
        status: "new".into(),
        note: None,
        log: String::new(),
    }
}

/// Logs in the database, read beside the store.
fn log_count(dir: &std::path::Path) -> i64 {
    rusqlite::Connection::open(dir.join("reports.sqlite"))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM report_logs", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn deleting_frees_space_and_takes_the_logs() {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open(&dir.path().join("reports.sqlite")).unwrap();
    let empty = store.used_bytes().unwrap();
    assert!(empty > 0);
    let big = "x".repeat(200_000);
    for (i, ip) in ["198.51.100.1", "198.51.100.1", "198.51.100.2"]
        .iter()
        .enumerate()
    {
        let mut r = stored(&format!("20261216-000000-0000000{i}"));
        r.ip = ip.to_string();
        r.log = big.clone();
        store.insert(&r).unwrap();
    }
    let full = store.used_bytes().unwrap();
    assert!(full >= empty + 3 * 200_000, "{empty} -> {full}");

    let by_ip = Filter {
        ip: Some("198.51.100.1".into()),
        ..Default::default()
    };
    assert!(by_ip.narrows() && !Filter::default().narrows());
    assert_eq!(store.count(&by_ip, &[]).unwrap(), 2);
    // Ids and filters together: the ids the filter also picks.
    let other = ["20261216-000000-00000002".to_owned()];
    assert_eq!(store.count(&by_ip, &other).unwrap(), 0);
    assert_eq!(store.delete(&by_ip, &[]).unwrap(), 2);
    assert_eq!(store.count(&Filter::default(), &[]).unwrap(), 1);
    assert_eq!(store.get("20261216-000000-00000000").unwrap(), None);
    let left = store.used_bytes().unwrap();
    assert!(left + 2 * 200_000 <= full, "{full} -> {left}");
    // No log is left without its report.
    assert_eq!(log_count(dir.path()), 1);

    assert_eq!(store.delete(&Filter::default(), &other).unwrap(), 1);
    assert_eq!(log_count(dir.path()), 0);
}

// (6) X-Forwarded-For.

#[tokio::test]
async fn forwarded_for_from_the_proxy() {
    let app = App::new();
    let body = report("Tester", "boom").to_string();
    // The proxy on this machine appends the client's address: the last one is read.
    let (status, text) = app
        .post_from(
            "127.0.0.1:55555",
            &[("x-forwarded-for", "10.0.0.1, 198.51.100.7")],
            body.clone(),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let id: Accepted = serde_json::from_str(&text).unwrap();
    assert_eq!(app.store().get(&id.id).unwrap().unwrap().ip, "198.51.100.7");

    // Over IPv6 loopback too.
    let (status, text) = app
        .post_from(
            "[::1]:55555",
            &[("x-forwarded-for", "2001:db8::5")],
            body.clone(),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let id: Accepted = serde_json::from_str(&text).unwrap();
    assert_eq!(app.store().get(&id.id).unwrap().unwrap().ip, "2001:db8::5");

    // A garbled header from the proxy: the socket's address.
    let (status, text) = app
        .post_from("127.0.0.1:55555", &[("x-forwarded-for", "not-an-ip")], body)
        .await;
    assert_eq!(status, 200, "{text}");
    let id: Accepted = serde_json::from_str(&text).unwrap();
    assert_eq!(app.store().get(&id.id).unwrap().unwrap().ip, "127.0.0.1");
}

#[tokio::test]
async fn forwarded_for_from_elsewhere_is_ignored() {
    let app = App::new();
    let body = report("Tester", "boom").to_string();
    let (status, text) = app
        .post_from(PLAYER, &[("x-forwarded-for", "198.51.100.7")], body.clone())
        .await;
    assert_eq!(status, 200, "{text}");
    let id: Accepted = serde_json::from_str(&text).unwrap();
    assert_eq!(app.store().get(&id.id).unwrap().unwrap().ip, "203.0.113.9");

    // A client can't dodge its limit by writing the header.
    for i in 0..9 {
        let fake = format!("198.51.100.{i}");
        let (status, _) = app
            .post_from(PLAYER, &[("x-forwarded-for", &fake)], body.clone())
            .await;
        assert_eq!(status, 200);
    }
    let (status, _) = app
        .post_from(PLAYER, &[("x-forwarded-for", "198.51.100.99")], body)
        .await;
    assert_eq!(status, 429);
}

// (7) Chat is never kept.

#[tokio::test]
async fn chat_in_a_sent_log_is_not_kept() {
    let app = App::new();
    let mut r = report("Tester", "boom");
    r["log"] = json!(
        "[02:43:11] [Render thread/INFO]: Sunrise 0.1.0\n\
         [02:43:12] [Render thread/INFO]: [CHAT] <Alice> hi\n\
         [02:43:13] [Server thread/INFO]: System chat: Bob joined the game\n\
         [02:43:14] [Server thread/INFO]: <Bob> hello\n\
         [02:43:15] [Render thread/INFO]: kept\n"
    );
    let id = app.post_ok(&r).await.id;
    let log = app.store().get(&id).unwrap().unwrap().log;
    assert_eq!(
        log,
        "[02:43:11] [Render thread/INFO]: Sunrise 0.1.0\n[02:43:15] [Render thread/INFO]: kept\n"
    );
}

#[tokio::test]
async fn user_folders_in_a_sent_report_are_kept_without_the_name() {
    let app = App::new();
    let mut r = report("Tester", "boom");
    r["log"] = json!(
        "[02:43:11] [Render thread/INFO]: content in C:\\Users\\someone\\AppData\\Local\\Kubache\n\
         [02:43:12] [Render thread/INFO]: Saved screenshot to /Users/someone/x.png and /home/someone/y\n"
    );
    r["system"] = json!([["Resource Packs", "file/C:\\Users\\someone\\pack.zip"]]);
    let id = app.post_ok(&r).await.id;
    let stored = app.store().get(&id).unwrap().unwrap();
    assert_eq!(
        stored.log,
        "[02:43:11] [Render thread/INFO]: content in %USERPROFILE%\\AppData\\Local\\Kubache\n\
         [02:43:12] [Render thread/INFO]: Saved screenshot to $HOME/x.png and $HOME/y\n"
    );
    assert_eq!(
        stored.system,
        vec![(
            "Resource Packs".to_owned(),
            "file/%USERPROFILE%\\pack.zip".to_owned()
        )]
    );
}

// (8) The id and the file are ours alone.

#[tokio::test]
async fn id_and_path_never_come_from_input() {
    let app = App::new();
    let mut r = report("../../etc/passwd", "boom");
    r["id"] = json!("../../evil");
    r["version"] = json!("../../../tmp/x");
    let (status, text) = app
        .post_from(PLAYER, &[("x-request-id", "../../evil")], r.to_string())
        .await;
    assert_eq!(status, 200, "{text}");
    let accepted: Accepted = serde_json::from_str(&text).unwrap();
    assert!(is_id(&accepted.id), "id {:?}", accepted.id);

    let stored = app.store().get(&accepted.id).unwrap().unwrap();
    assert_eq!(stored.name, "../../etc/passwd");
    assert_eq!(app.store().get("../../evil").unwrap(), None);

    // Nothing but the database (and its WAL files) in the data folder.
    for entry in std::fs::read_dir(app.dir.path()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            ["reports.sqlite", "reports.sqlite-wal", "reports.sqlite-shm"].contains(&name.as_str()),
            "{name}"
        );
    }
    assert!(!app.dir.path().join("../evil").exists());
}

// (9) Tokens from the gate.

#[tokio::test]
async fn a_token_names_the_tester_whatever_the_report_says() {
    let app = App::checking(Limits::default(), true);
    let auth = bearer(&gate(), "Steve_1", START);
    let body = report("Owner", "boom").to_string();
    let (status, text) = app
        .post_from(PLAYER, &[("authorization", &auth)], body)
        .await;
    assert_eq!(status, 200, "{text}");
    let id = serde_json::from_str::<Accepted>(&text).unwrap().id;
    let kept = app.store().get(&id).unwrap().unwrap();
    assert_eq!(kept.verified_nick.as_deref(), Some("Steve_1"));
    assert_eq!(kept.name, "Owner");
}

#[tokio::test]
async fn without_a_good_token_nothing_is_kept_when_required() {
    let app = App::checking(Limits::default(), true);
    let body = report("Tester", "boom").to_string();
    let (status, text) = app.post_from(PLAYER, &[], body.clone()).await;
    assert_eq!((status, refusal(&text).error.as_str()), (403, UPDATE_REQUIRED));

    let good = bearer(&gate(), "Steve_1", START);
    let bad = [
        bearer(&TokenSigner::new([8; 32]), "Steve_1", START),
        bearer(&gate(), "Steve_1", START - TOKEN_TTL_SECS - 1),
        good.replace("Bearer ", "Basic "),
        format!("{good}x"),
        "Bearer ".into(),
    ];
    for auth in &bad {
        let (status, text) = app
            .post_from(PLAYER, &[("authorization", auth)], body.clone())
            .await;
        assert_eq!((status, refusal(&text).error.as_str()), (401, BAD_TOKEN), "{auth}");
    }
    // Refused by its headers: a body over the limit is never read to be called too large.
    let (status, _) = app.post_from(PLAYER, &[], "x".repeat(2 << 20)).await;
    assert_eq!(status, 403);
    assert!(app.ids().is_empty());
}

#[tokio::test]
async fn a_bad_token_is_refused_even_when_none_is_required() {
    let app = App::checking(Limits::default(), false);
    let auth = bearer(&TokenSigner::new([8; 32]), "Steve_1", START);
    let body = report("Tester", "boom").to_string();
    let (status, _) = app
        .post_from(PLAYER, &[("authorization", &auth)], body)
        .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn limits_follow_the_tester_not_the_address() {
    let app = App::checking(Limits { nick_per_hour: 2, ..Limits::default() }, true);
    let body = report("Tester", "boom").to_string();
    let send = async |peer: &str, nick: &str| {
        let auth = bearer(&gate(), nick, START);
        app.post_from(peer, &[("authorization", &auth)], body.clone())
            .await
            .0
    };
    assert_eq!(send(PLAYER, "Steve_1").await, 200);
    assert_eq!(send("198.51.100.3:1", "Steve_1").await, 200);
    // A third address, the same tester.
    assert_eq!(send("198.51.100.4:1", "Steve_1").await, 429);
    // Another tester behind the first address.
    assert_eq!(send(PLAYER, "Alex_2").await, 200);
}

#[tokio::test]
async fn a_flood_without_tokens_leaves_testers_their_place() {
    let app = App::checking(
        Limits { unsigned_per_day: 4, ..Limits::default() },
        false,
    );
    let body = report("Tester", "boom").to_string();
    let mut taken = 0;
    for i in 0..20 {
        let peer = format!("198.51.100.{i}:1");
        taken += u32::from(app.post_from(&peer, &[], body.clone()).await.0 == 200);
    }
    assert_eq!(taken, 4);
    let auth = bearer(&gate(), "Steve_1", START);
    let (status, text) = app
        .post_from("198.51.100.1:1", &[("authorization", &auth)], body.clone())
        .await;
    assert_eq!(status, 200, "{text}");

    // One address without a token: three an hour.
    let app = App::checking(Limits::default(), false);
    for want in [200, 200, 200, 429] {
        assert_eq!(app.post_from(PLAYER, &[], body.clone()).await.0, want);
    }
}

#[tokio::test]
async fn a_blocked_tester_is_refused_at_once() {
    let app = App::checking(Limits::default(), true);
    let body = report("Tester", "boom").to_string();
    let auth = bearer(&gate(), "Steve_1", START);
    let send = async || {
        app.post_from(PLAYER, &[("authorization", &auth)], body.clone())
            .await
    };
    assert_eq!(send().await.0, 200);
    app.store().block("steve_1", START).unwrap();
    assert_eq!(app.store().blocked().unwrap(), [("steve_1".to_owned(), START)]);
    let (status, text) = send().await;
    assert_eq!((status, refusal(&text).error.as_str()), (403, BLOCKED));
    assert!(app.store().unblock("STEVE_1").unwrap());
    assert!(!app.store().unblock("Steve_1").unwrap());
    assert_eq!(send().await.0, 200);
}

#[test]
fn a_database_of_the_first_version_keeps_its_reports() {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("reports.sqlite");
    let mut store = Store::open(&db).unwrap();
    store.insert(&stored("20261216-000000-00000001")).unwrap();
    drop(store);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "DROP TABLE blocked; ALTER TABLE reports DROP COLUMN verified_nick; PRAGMA user_version = 1",
    )
    .unwrap();
    drop(conn);
    let store = Store::open(&db).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let kept = store.get("20261216-000000-00000001").unwrap().unwrap();
    assert_eq!(kept, stored("20261216-000000-00000001"));
}
