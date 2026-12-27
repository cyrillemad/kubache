use dist_format::tester_key;
use launcher::api::ApiError;
use launcher::app::*;
use launcher::messages;
use launcher::proxy::ProxyEvent;
use launcher::selfupdate::{LocationProblem, SelfUpdate};
use launcher::update::{Progress, UpdateError};

fn info() -> SessionInfo {
    SessionInfo {
        nick: "Cyrille".into(),
        build: "12-14.2".into(),
        update_files: 0,
        update_bytes: 0,
        needs_update: false,
        installed_corrupt: false,
        self_update: SelfUpdateAction::None,
        launcher_latest: None,
    }
}

fn launcher_update(required: bool) -> SelfUpdate {
    SelfUpdate::Update {
        version: "0.2.0".into(),
        file: dist_format::ReleaseFile { key: "k".into(), sha256: "0".repeat(64), size: 1 },
        url: "https://x.invalid/".into(),
        required,
    }
}

fn ready() -> Screen {
    Screen::Ready { nick: "Cyrille".into(), build: "12-14.2".into(), notice: None, outdated: false }
}

fn playing() -> Screen {
    Screen::Playing { nick: "Cyrille".into(), build: "12-14.2".into(), notice: None, outdated: false }
}

fn working(status: &str) -> Screen {
    Screen::Working { status: status.into(), progress: None }
}

#[test]
fn first_run_asks_key() {
    let (s, cmds) = start(false);
    assert_eq!(s, Screen::NeedKey { error: None });
    assert!(cmds.is_empty());
    let (s, cmds) = start(true);
    assert!(matches!(s, Screen::Working { .. }));
    assert_eq!(cmds, vec![Command::StartSession]);
}

#[test]
fn key_submit_starts_session() {
    let key = tester_key::generate();
    let (s, cmds) = next(&Screen::NeedKey { error: None }, Event::KeySubmitted(key.to_lowercase()));
    assert!(matches!(s, Screen::Working { .. }));
    assert_eq!(cmds, vec![Command::SaveKey(key), Command::StartSession]);

    let (s, cmds) = next(&Screen::NeedKey { error: None }, Event::KeySubmitted("junk".into()));
    assert_eq!(s, Screen::NeedKey { error: Some(messages::KEY_BAD_FORMAT.into()) });
    assert!(cmds.is_empty());
}

#[test]
fn unknown_key_returns_to_key_prompt_and_clears_it() {
    let (s, cmds) = next(&working("x"), Event::SessionFailed(ApiError::UnknownKey));
    assert_eq!(s, Screen::NeedKey { error: Some(messages::KEY_UNKNOWN.into()) });
    assert_eq!(cmds, vec![Command::ClearKey]);
}

#[test]
fn revoked_shows_error_with_change_key() {
    let (s, _) = next(&working("x"), Event::SessionFailed(ApiError::Revoked));
    match s {
        Screen::Error { text, can_change_key, .. } => {
            assert_eq!(text, messages::KEY_REVOKED);
            assert!(can_change_key);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn session_errors_have_messages() {
    let err = |e| match next(&working("x"), Event::SessionFailed(e)).0 {
        Screen::Error { text, .. } => text,
        other => panic!("{other:?}"),
    };
    assert_eq!(err(ApiError::RateLimited(7)), "Слишком много попыток, подождите 7 с");
    assert_eq!(err(ApiError::Unreachable), messages::UNREACHABLE);
    assert_eq!(err(ApiError::NoBuild), messages::NO_BUILD);
}

#[test]
fn session_ok_without_changes_is_ready() {
    let (s, cmds) = next(&working("x"), Event::SessionOk(info()));
    assert_eq!(s, ready());
    assert!(cmds.is_empty());
}

#[test]
fn outdated_build_triggers_update() {
    let mut i = info();
    i.needs_update = true;
    i.update_files = 41;
    i.update_bytes = 186 * 1024 * 1024;
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    match s {
        Screen::Working { status, .. } => assert_eq!(status, "Обновление: 41 файлов, 186 МБ"),
        other => panic!("{other:?}"),
    }
    assert_eq!(cmds, vec![Command::StartUpdate { full_check: false }]);
}

#[test]
fn pending_installed_triggers_update() {
    // Interrupted update: build is "" and an entry is pending, the plan itself is empty.
    let installed = InstalledState::Loaded { build: String::new(), has_pending: true };
    let i = SessionInfo::assess("Cyrille", "12-14.2", (0, 0), &installed, &SelfUpdate::UpToDate, Blocker::None);
    assert!(i.needs_update);
    // Same build, pending entry only.
    let installed = InstalledState::Loaded { build: "12-14.2".into(), has_pending: true };
    assert!(SessionInfo::assess("c", "12-14.2", (0, 0), &installed, &SelfUpdate::UpToDate, Blocker::None).needs_update);
    // Different build, empty plan.
    let installed = InstalledState::Loaded { build: "old".into(), has_pending: false };
    assert!(SessionInfo::assess("c", "12-14.2", (0, 0), &installed, &SelfUpdate::UpToDate, Blocker::None).needs_update);
    // Non-empty plan.
    let installed = InstalledState::Loaded { build: "12-14.2".into(), has_pending: false };
    assert!(SessionInfo::assess("c", "12-14.2", (1, 5), &installed, &SelfUpdate::UpToDate, Blocker::None).needs_update);
    // Nothing to do.
    assert!(!SessionInfo::assess("c", "12-14.2", (0, 0), &installed, &SelfUpdate::UpToDate, Blocker::None).needs_update);
    // Nothing installed.
    assert!(
        SessionInfo::assess("c", "12-14.2", (0, 0), &InstalledState::Missing, &SelfUpdate::UpToDate, Blocker::None)
            .needs_update
    );
}

#[test]
fn corrupt_installed_offers_repair() {
    let i = SessionInfo::assess("c", "b", (0, 0), &InstalledState::Corrupt, &SelfUpdate::UpToDate, Blocker::None);
    assert!(i.installed_corrupt);
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    match s {
        Screen::Error { text, can_repair, .. } => {
            assert_eq!(text, messages::INSTALLED_CORRUPT);
            assert!(can_repair);
        }
        other => panic!("{other:?}"),
    }
    assert!(cmds.is_empty());
}

#[test]
fn required_self_update_blocks_play() {
    let mut i = info();
    i.self_update = SelfUpdateAction::Required;
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    assert_eq!(s, working(messages::UPDATING_LAUNCHER));
    assert_eq!(cmds, vec![Command::StartSelfUpdate]);
    // Play does nothing meanwhile.
    let (s2, cmds) = next(&s, Event::PlayClicked);
    assert_eq!(s2, s);
    assert!(cmds.is_empty());
    // A failed required update ends in an error, not in Ready.
    let (s3, _) = next(&s, Event::SelfUpdateFailed { restart_failed: false });
    assert!(matches!(s3, Screen::Error { .. }));
}

#[test]
fn optional_self_update_runs_before_the_game_update() {
    let mut i = info();
    i.self_update = SelfUpdateAction::Optional;
    i.needs_update = true;
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    assert_eq!(s, working(messages::UPDATING_LAUNCHER));
    assert_eq!(cmds, vec![Command::StartSelfUpdate]);
}

#[test]
fn self_update_loop_guard_errors_for_a_required_update() {
    let i = SessionInfo::assess("c", "b", (0, 0), &InstalledState::Missing, &launcher_update(true), Blocker::Loop);
    assert_eq!(i.self_update, SelfUpdateAction::LoopBlocked);
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    match s {
        Screen::Error { text, .. } => {
            assert_eq!(text, messages::self_update_loop(env!("CARGO_PKG_VERSION"), "0.2.0"));
            assert!(text.contains("0.2.0") && text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        }
        other => panic!("{other:?}"),
    }
    assert!(cmds.is_empty());
}

#[test]
fn loop_guard_never_blocks_play_for_an_optional_update() {
    let i = SessionInfo::assess("c", "b", (0, 0), &InstalledState::Missing, &launcher_update(false), Blocker::Loop);
    assert_eq!(i.self_update, SelfUpdateAction::None);
    let (s, cmds) = next(&working("x"), Event::SessionOk(i));
    assert!(matches!(s, Screen::Working { .. }), "{s:?}");
    assert_eq!(cmds, vec![Command::StartUpdate { full_check: false }]);
}

#[test]
fn misplaced_launcher_explains_instead_of_updating() {
    for p in [LocationProblem::Translocated, LocationProblem::ReadOnly] {
        let blocker = Blocker::Location(p);
        let i = SessionInfo::assess("c", "b", (0, 0), &InstalledState::Missing, &launcher_update(true), blocker);
        assert_eq!(i.self_update, SelfUpdateAction::Misplaced(p));
        let (s, cmds) = next(&working("x"), Event::SessionOk(i));
        match s {
            Screen::Error { text, can_retry, .. } => {
                assert_eq!(text, messages::misplaced(p));
                assert!(!can_retry, "only moving the app helps");
            }
            other => panic!("{other:?}"),
        }
        assert!(cmds.is_empty(), "no self-update attempt");
        // Optional: no attempt either, and the game goes on.
        let i = SessionInfo::assess("c", "b", (0, 0), &InstalledState::Missing, &launcher_update(false), blocker);
        assert_eq!(i.self_update, SelfUpdateAction::None);
    }
    assert!(messages::misplaced(LocationProblem::Translocated).contains("Программы"));
}

#[test]
fn restart_failure_asks_manual_restart() {
    let (s, cmds) = next(&working("x"), Event::SelfUpdateFailed { restart_failed: true });
    match s {
        Screen::Error { text, can_retry, .. } => {
            assert_eq!(text, messages::RESTART_MANUALLY);
            assert!(!can_retry, "never apply the update again in this process");
        }
        other => panic!("{other:?}"),
    }
    assert!(cmds.is_empty());
}

#[test]
fn play_flow() {
    let (s, cmds) = next(&ready(), Event::PlayClicked);
    assert!(matches!(s, Screen::Working { .. }));
    assert_eq!(cmds, vec![Command::LaunchGame]);
    let (s, _) = next(&s, Event::GameStarted { nick: "Cyrille".into(), build: "12-14.2".into() });
    assert_eq!(s, playing());
    let (s, cmds) = next(&s, Event::GameExited(0));
    assert_eq!(s, ready());
    assert_eq!(cmds, vec![Command::StopProxy]);
}

#[test]
fn launch_failure_is_an_error() {
    let (s, cmds) = next(&working("x"), Event::LaunchFailed);
    match s {
        Screen::Error { text, can_retry, .. } => {
            assert_eq!(text, messages::LAUNCH_FAILED);
            assert!(can_retry);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(cmds, vec![Command::StopProxy]);
}

#[test]
fn game_exit_stops_proxy() {
    let (_, cmds) = next(&playing(), Event::GameExited(1));
    assert_eq!(cmds, vec![Command::StopProxy]);
    let confirm = Screen::ConfirmClose { back: Box::new(playing()) };
    let (s, cmds) = next(&confirm, Event::GameExited(0));
    assert_eq!(s, ready());
    assert_eq!(cmds, vec![Command::StopProxy]);
}

#[test]
fn close_while_playing_asks() {
    let (s, cmds) = next(&playing(), Event::CloseRequested);
    assert_eq!(s, Screen::ConfirmClose { back: Box::new(playing()) });
    assert!(cmds.is_empty());
    let (back, cmds) = next(&s, Event::CloseCancelled);
    assert_eq!(back, playing());
    assert!(cmds.is_empty());
    let (_, cmds) = next(&s, Event::CloseConfirmed);
    assert_eq!(cmds, vec![Command::StopProxy, Command::Exit]);
}

#[test]
fn close_elsewhere_exits() {
    let (_, cmds) = next(&ready(), Event::CloseRequested);
    assert_eq!(cmds, vec![Command::Exit]);
}

#[test]
fn outdated_while_playing_updates_after_exit() {
    for ev in [
        Event::Proxy(ProxyEvent::Rejected(4)),
        Event::Proxy(ProxyEvent::TicketFailed(ApiError::OutdatedBuild)),
    ] {
        let (s, cmds) = next(&playing(), ev);
        assert!(cmds.is_empty());
        assert!(
            matches!(&s, Screen::Playing { outdated: true, notice: Some(n), .. } if n == messages::OUTDATED)
        );
        let (s, _) = next(&s, Event::GameExited(0));
        assert!(
            matches!(&s, Screen::Ready { outdated: true, notice: Some(n), .. } if n == messages::OUTDATED)
        );
        // The next Play runs the whole session/update flow.
        let (s, cmds) = next(&s, Event::PlayClicked);
        assert!(matches!(s, Screen::Working { .. }));
        assert_eq!(cmds, vec![Command::StartSession]);
    }
}

#[test]
fn revoked_while_playing_errors() {
    let (s, cmds) = next(&playing(), Event::Proxy(ProxyEvent::Rejected(5)));
    match s {
        Screen::Error { text, can_change_key, .. } => {
            assert_eq!(text, messages::KEY_REVOKED);
            assert!(can_change_key);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(cmds, vec![Command::StopProxy]);
}

#[test]
fn transient_proxy_problems_keep_playing() {
    for ev in [
        ProxyEvent::Rejected(1),
        ProxyEvent::Rejected(2),
        ProxyEvent::Rejected(3),
        ProxyEvent::Rejected(6),
        ProxyEvent::GateUnreachable,
        ProxyEvent::TicketFailed(ApiError::Unreachable),
    ] {
        let (s, cmds) = next(&playing(), Event::Proxy(ev));
        assert!(cmds.is_empty());
        assert!(matches!(&s, Screen::Playing { notice: Some(_), outdated: false, .. }), "{s:?}");
    }
}

#[test]
fn repair_starts_a_fresh_session_with_a_full_check() {
    // From Ready the session may be an hour old (expired links, maybe a newer build).
    let (s, cmds) = next(&ready(), Event::Repair);
    assert_eq!(s, working(messages::CHECKING_FILES));
    assert_eq!(cmds, vec![Command::Repair]);
    let err = Screen::Error { text: "x".into(), can_change_key: false, can_repair: true, can_retry: true };
    let (s, cmds) = next(&err, Event::Repair);
    assert_eq!(s, working(messages::CHECKING_FILES));
    assert_eq!(cmds, vec![Command::Repair]);
}

#[test]
fn dead_worker_is_an_error_not_a_spinner() {
    for screen in [working("x"), ready(), Screen::NeedKey { error: None }] {
        let (s, cmds) = next(&screen, Event::WorkerGone);
        match s {
            Screen::Error { text, can_retry, can_repair, .. } => {
                assert_eq!(text, messages::WORKER_GONE);
                assert!(!can_retry && !can_repair, "nothing would answer");
            }
            other => panic!("{other:?}"),
        }
        assert!(cmds.is_empty());
    }
    // An error already on screen stays (it says more than "internal error").
    let err = Screen::Error { text: "x".into(), can_change_key: false, can_repair: false, can_retry: false };
    assert_eq!(next(&err, Event::WorkerGone).0, err);
}

#[test]
fn change_key_clears_it() {
    let (s, cmds) = next(&ready(), Event::ChangeKey);
    assert_eq!(s, Screen::NeedKey { error: None });
    assert_eq!(cmds, vec![Command::ClearKey]);
}

#[test]
fn update_progress_and_done() {
    let (s, _) = next(&working("Обновление"), Event::Progress(Progress::Downloading { done: 5, total: 10 }));
    assert_eq!(s, Screen::Working { status: "Обновление".into(), progress: Some((5, 10)) });
    let (s, _) = next(&s, Event::Progress(Progress::Applying { done: 1, total: 4 }));
    assert_eq!(s, Screen::Working { status: "Обновление".into(), progress: Some((1, 4)) });
    let (s, cmds) = next(&s, Event::UpdateDone { nick: "Cyrille".into(), build: "12-14.2".into() });
    assert_eq!(s, ready());
    assert!(cmds.is_empty());
}

#[test]
fn update_errors_have_messages() {
    let err = |e| match next(&working("x"), Event::UpdateFailed(e)).0 {
        Screen::Error { text, can_repair, .. } => (text, can_repair),
        other => panic!("{other:?}"),
    };
    let (text, _) = err(UpdateError::NoSpace { need: 200 * 1024 * 1024, have: 50 * 1024 * 1024 });
    assert_eq!(text, "Не хватает места на диске: нужно 200 МБ, свободно 50 МБ");
    let (text, _) = err(UpdateError::Locked("C:\\Kubache\\game\\a.dll".into()));
    assert_eq!(
        text,
        "Файл занят другой программой: C:\\Kubache\\game\\a.dll. Закройте игру или антивирус и повторите"
    );
    let (text, _) = err(UpdateError::Network("x".into()));
    assert_eq!(text, messages::UNREACHABLE);
    let (text, _) = err(UpdateError::LinkExpired);
    assert_eq!(text, messages::UNREACHABLE);
    let (_, repair) = err(UpdateError::BadPack("x".into()));
    assert!(repair);
}

#[test]
fn self_updating_event_shows_status() {
    let (s, _) = next(&working("x"), Event::SelfUpdating);
    assert_eq!(s, working(messages::UPDATING_LAUNCHER));
}
