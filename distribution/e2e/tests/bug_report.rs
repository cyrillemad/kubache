//! The pause menu's bug report, end to end on 127.0.0.1: the game's sending (core's
//! `sunrise-bug-report`, as `ClientHost::send_bug_report` runs it) to a real `kubache-report`
//! on a socket, then the report in `list` and `show`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dist_format::report_token::TokenSigner;
use kubache_report::api::{AppState, router};
use kubache_report::limit::{Limiter, Limits};
use kubache_report::store::{FILE, Filter, Store};
use sunrise_bug_report::{BugReport, CATEGORY_BUG, FORMAT, Outcome, spawn, status};

fn report(happened: &str) -> BugReport {
    BugReport {
        format: FORMAT,
        category: CATEGORY_BUG.into(),
        happened: happened.into(),
        name: "TestOne".into(),
        version: "2026-12-15.1".into(),
        channel: "alpha".into(),
        server: Some("127.0.0.1:25565".into()),
        sent_at: 1_797_292_800,
        system: vec![
            (
                "Operating System".into(),
                "Windows 11 (amd64) version 10.0".into(),
            ),
            (
                "Graphics Adapter".into(),
                "Test GPU (Vulkan, driver 1.0)".into(),
            ),
            ("Language".into(), "ru_ru".into()),
        ],
        log: "[12:00:00] [Render thread/INFO]: Stopping!\n".into(),
    }
}

/// Sends on the game's worker and waits for its outcome, as the form does frame by frame.
async fn send(url: &str, happened: &str) -> Outcome {
    let (url, happened) = (url.to_owned(), happened.to_owned());
    let ticket = spawn(url, Some("ru-RU".into()), move || report(&happened));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match status(ticket) {
            Some(Some(outcome)) => return outcome,
            Some(None) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await
            }
            other => panic!("ticket {ticket}: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_from_the_game_lands_in_the_list() {
    // What the gate gave the launcher for this tester, as the game takes it at start.
    let gate = TokenSigner::new([7; 32]);
    let token = gate.issue("Steve_1", "alpha-12", kubache_report::now());
    let data = tempfile::tempdir().unwrap();
    let state = Arc::new(AppState {
        store: Mutex::new(Store::open(&data.path().join(FILE)).unwrap()),
        limiter: Limiter::default(),
        limits: Limits {
            nick_per_hour: 2,
            ..Limits::default()
        },
        gate_keys: vec![gate.public_base64().parse().unwrap()],
        require_token: true,
        clock: Arc::new(kubache_report::now),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/report", listener.local_addr().unwrap());
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // A game started without the launcher has no token: refused.
    assert_eq!(
        send(&url, "no token").await,
        Outcome::Refused("update_required".into())
    );
    assert!(sunrise_bug_report::set_token(&token.0));

    let Outcome::Sent(id) = send(&url, "Поезд встал на стрелке").await else {
        panic!("not sent");
    };
    let second = send(&url, "second").await;
    assert!(matches!(second, Outcome::Sent(_)), "{second:?}");
    // The third from this tester in the hour: the form shows minutes to wait.
    match send(&url, "third").await {
        Outcome::RateLimited(secs) => assert!((3500..=3600).contains(&secs), "{secs}"),
        other => panic!("{other:?}"),
    }

    let store = Store::open(&data.path().join(FILE)).unwrap();
    let listed = store
        .list(&Filter {
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|r| r.id == id));
    let shown = store.get(&id).unwrap().unwrap();
    assert_eq!(shown.happened, "Поезд встал на стрелке");
    assert_eq!(shown.name, "TestOne");
    assert_eq!(shown.verified_nick.as_deref(), Some("Steve_1"));
    assert_eq!(shown.version, "2026-12-15.1");
    assert_eq!(shown.channel, "alpha");
    assert_eq!(shown.server.as_deref(), Some("127.0.0.1:25565"));
    assert_eq!(shown.os.as_deref(), Some("Windows 11 (amd64) version 10.0"));
    assert_eq!(shown.gpu.as_deref(), Some("Test GPU (Vulkan, driver 1.0)"));
    assert_eq!(shown.ip, "127.0.0.1");
    assert_eq!(shown.accept_language.as_deref(), Some("ru-RU"));
    assert!(
        shown.user_agent.as_deref().unwrap().starts_with("kubache/"),
        "{:?}",
        shown.user_agent
    );
    assert_eq!(shown.log, "[12:00:00] [Render thread/INFO]: Stopping!\n");
    assert_eq!(shown.status, "new");

    // Nobody at the address: the form says the server isn't answering.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert_eq!(
        send(&format!("http://{closed}/v1/report"), "x").await,
        Outcome::Unreachable
    );
}
