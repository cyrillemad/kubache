//! The window as a pure state machine: `next(screen, event)` returns the new screen and the
//! commands (side effects) for the background worker. No I/O here.

use crate::api::ApiError;
use crate::messages;
use crate::proxy::ProxyEvent;
use crate::selfupdate::{LocationProblem, SelfUpdate};
use crate::update::{Progress, UpdateError};
use dist_format::tester_key;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    NeedKey { error: Option<String> },
    Working { status: String, progress: Option<(u64, u64)> },
    /// `outdated`: a newer build came out while playing; the next Play runs the update.
    Ready { nick: String, build: String, notice: Option<String>, outdated: bool },
    Playing { nick: String, build: String, notice: Option<String>, outdated: bool },
    /// `back` is the screen to return to on Cancel (always `Playing`).
    ConfirmClose { back: Box<Screen> },
    Error { text: String, can_change_key: bool, can_repair: bool, can_retry: bool },
}

/// What the launcher itself should do about its own version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfUpdateAction {
    None,
    Optional,
    /// The running version is below the minimum: Play stays unavailable until it updates.
    Required,
    /// A required update did not take: we just installed the offered version and still run
    /// an older one.
    LoopBlocked,
    /// A required update cannot be applied where the launcher runs; the tester must move it.
    Misplaced(LocationProblem),
}

/// What keeps the worker from applying an offered launcher update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    None,
    /// `selfupdate::loop_guard`: the previous process installed this very version.
    Loop,
    Location(LocationProblem),
}

/// State of `installed.json` as the worker found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledState {
    Missing,
    Loaded { build: String, has_pending: bool },
    Corrupt,
}

/// The worker's digest of a verified session (the worker keeps the session itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub nick: String,
    pub build: String,
    pub update_files: usize,
    pub update_bytes: u64,
    pub needs_update: bool,
    pub installed_corrupt: bool,
    pub self_update: SelfUpdateAction,
    /// The launcher version the release offers, if it is newer than ours.
    pub launcher_latest: Option<String>,
}

impl SessionInfo {
    /// `plan` is (files to write or delete, bytes to download). The game must be updated when
    /// the plan is non-empty, when any installed entry is `pending` (interrupted update), or
    /// when the installed build differs from the manifest's (an interrupted update leaves "").
    ///
    /// A `blocker` stops a required launcher update with an error; an optional one is skipped
    /// (Play is never blocked for an optional update).
    pub fn assess(
        nick: &str,
        manifest_build: &str,
        plan: (usize, u64),
        installed: &InstalledState,
        self_update: &SelfUpdate,
        blocker: Blocker,
    ) -> SessionInfo {
        let (files, bytes) = plan;
        let plan_nonempty = files > 0 || bytes > 0;
        let (needs_update, installed_corrupt) = match installed {
            InstalledState::Missing => (true, false),
            InstalledState::Corrupt => (false, true),
            InstalledState::Loaded { build, has_pending } => {
                (plan_nonempty || *has_pending || build != manifest_build, false)
            }
        };
        let launcher_latest = match self_update {
            SelfUpdate::Update { version, .. } => Some(version.clone()),
            SelfUpdate::UpToDate => None,
        };
        let self_update = match (self_update, blocker) {
            (SelfUpdate::UpToDate, _) => SelfUpdateAction::None,
            (SelfUpdate::Update { required: false, .. }, Blocker::Loop | Blocker::Location(_)) => {
                SelfUpdateAction::None
            }
            (SelfUpdate::Update { .. }, Blocker::Loop) => SelfUpdateAction::LoopBlocked,
            (SelfUpdate::Update { .. }, Blocker::Location(p)) => SelfUpdateAction::Misplaced(p),
            (SelfUpdate::Update { required: true, .. }, Blocker::None) => SelfUpdateAction::Required,
            (SelfUpdate::Update { .. }, Blocker::None) => SelfUpdateAction::Optional,
        };
        SessionInfo {
            nick: nick.to_string(),
            build: manifest_build.to_string(),
            update_files: files,
            update_bytes: bytes,
            needs_update,
            installed_corrupt,
            self_update,
            launcher_latest,
        }
    }
}

#[derive(Debug)]
pub enum Event {
    KeySubmitted(String),
    SessionOk(SessionInfo),
    SessionFailed(ApiError),
    Progress(Progress),
    UpdateDone { nick: String, build: String },
    UpdateFailed(UpdateError),
    SelfUpdating,
    /// `restart_failed`: the file was replaced but the new process did not start.
    SelfUpdateFailed { restart_failed: bool },
    PlayClicked,
    GameStarted { nick: String, build: String },
    LaunchFailed,
    GameExited(i32),
    Proxy(ProxyEvent),
    CloseRequested,
    CloseConfirmed,
    CloseCancelled,
    ChangeKey,
    Retry,
    Repair,
    /// The worker thread is gone (it panicked): nothing will answer any more.
    WorkerGone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    SaveKey(String),
    ClearKey,
    StartSession,
    StartUpdate { full_check: bool },
    /// A fresh session whose plan hashes every file, then the update as usual.
    Repair,
    StartSelfUpdate,
    LaunchGame,
    StopProxy,
    Exit,
}

/// First screen and commands: with a saved key go straight to the session.
pub fn start(has_key: bool) -> (Screen, Vec<Command>) {
    if has_key {
        (working(messages::CONNECTING), vec![Command::StartSession])
    } else {
        (Screen::NeedKey { error: None }, vec![])
    }
}

fn working(status: &str) -> Screen {
    Screen::Working { status: status.to_string(), progress: None }
}

fn error(text: impl Into<String>, can_change_key: bool, can_repair: bool, can_retry: bool) -> Screen {
    Screen::Error { text: text.into(), can_change_key, can_repair, can_retry }
}

fn ready(nick: String, build: String, notice: Option<String>, outdated: bool) -> Screen {
    Screen::Ready { nick, build, notice, outdated }
}

pub fn next(screen: &Screen, event: Event) -> (Screen, Vec<Command>) {
    use Command::*;
    let stay = || (screen.clone(), vec![]);
    match event {
        Event::KeySubmitted(raw) => match tester_key::normalize(&raw) {
            Ok(key) => (working(messages::CONNECTING), vec![SaveKey(key), StartSession]),
            Err(_) => (Screen::NeedKey { error: Some(messages::KEY_BAD_FORMAT.into()) }, vec![]),
        },
        Event::SessionOk(info) => session_ok(info),
        Event::SessionFailed(e) => match e {
            ApiError::UnknownKey => {
                (Screen::NeedKey { error: Some(messages::KEY_UNKNOWN.into()) }, vec![ClearKey])
            }
            ApiError::Revoked => (error(messages::KEY_REVOKED, true, false, false), vec![]),
            ApiError::RateLimited(n) => (error(messages::rate_limited(n), true, false, true), vec![]),
            ApiError::Unreachable => (error(messages::UNREACHABLE, false, false, true), vec![]),
            ApiError::NoBuild => (error(messages::NO_BUILD, false, false, true), vec![]),
            ApiError::OutdatedBuild => (error(messages::OUTDATED, false, false, true), vec![]),
            ApiError::Protocol(_) => (error(messages::PROTOCOL, false, false, true), vec![]),
        },
        Event::Progress(p) => match (screen, p) {
            (Screen::Working { status, .. }, Progress::Downloading { done, total }) => (
                Screen::Working { status: status.clone(), progress: Some((done, total)) },
                vec![],
            ),
            (Screen::Working { status, .. }, Progress::Applying { done, total }) => (
                Screen::Working { status: status.clone(), progress: Some((done as u64, total as u64)) },
                vec![],
            ),
            _ => stay(),
        },
        Event::UpdateDone { nick, build } => match screen {
            Screen::Working { .. } => (ready(nick, build, None, false), vec![]),
            _ => stay(),
        },
        Event::UpdateFailed(e) => (update_error(e), vec![]),
        Event::SelfUpdating => (working(messages::UPDATING_LAUNCHER), vec![]),
        Event::SelfUpdateFailed { restart_failed } => {
            // After a restart failure the file is already replaced: never apply again here.
            if restart_failed {
                (error(messages::RESTART_MANUALLY, false, false, false), vec![])
            } else {
                (error(messages::SELF_UPDATE_FAILED, false, false, true), vec![])
            }
        }
        Event::PlayClicked => match screen {
            Screen::Ready { outdated: true, .. } => (working(messages::CONNECTING), vec![StartSession]),
            Screen::Ready { .. } => (working(messages::STARTING_GAME), vec![LaunchGame]),
            _ => stay(),
        },
        Event::GameStarted { nick, build } => match screen {
            Screen::Working { .. } => {
                (Screen::Playing { nick, build, notice: None, outdated: false }, vec![])
            }
            _ => stay(),
        },
        Event::LaunchFailed => (error(messages::LAUNCH_FAILED, false, true, true), vec![StopProxy]),
        Event::GameExited(_) => {
            let back = match screen {
                Screen::ConfirmClose { back } => back.as_ref(),
                other => other,
            };
            match back {
                Screen::Playing { nick, build, outdated, .. } => {
                    let notice = outdated.then(|| messages::OUTDATED.to_string());
                    (ready(nick.clone(), build.clone(), notice, *outdated), vec![StopProxy])
                }
                // Always make sure the proxy is gone, whatever the screen is.
                other => (other.clone(), vec![StopProxy]),
            }
        }
        Event::Proxy(ev) => proxy_event(screen, ev),
        Event::CloseRequested => match screen {
            Screen::Playing { .. } => (Screen::ConfirmClose { back: Box::new(screen.clone()) }, vec![]),
            Screen::ConfirmClose { .. } => stay(),
            _ => (screen.clone(), vec![Exit]),
        },
        Event::CloseConfirmed => (screen.clone(), vec![StopProxy, Exit]),
        Event::CloseCancelled => match screen {
            Screen::ConfirmClose { back } => ((**back).clone(), vec![]),
            _ => stay(),
        },
        Event::ChangeKey => (Screen::NeedKey { error: None }, vec![ClearKey]),
        Event::Retry => match screen {
            Screen::Error { can_retry: true, .. } => (working(messages::CONNECTING), vec![StartSession]),
            _ => stay(),
        },
        // Always a new session: one kept on Ready may have expired links or an old build.
        Event::Repair => match screen {
            Screen::Ready { .. } | Screen::Error { can_repair: true, .. } => {
                (working(messages::CHECKING_FILES), vec![Repair])
            }
            _ => stay(),
        },
        Event::WorkerGone => match screen {
            Screen::Error { .. } => stay(),
            _ => (error(messages::WORKER_GONE, false, false, false), vec![]),
        },
    }
}

fn session_ok(info: SessionInfo) -> (Screen, Vec<Command>) {
    match info.self_update {
        SelfUpdateAction::LoopBlocked => {
            let target = info.launcher_latest.as_deref().unwrap_or("?");
            let text = messages::self_update_loop(env!("CARGO_PKG_VERSION"), target);
            return (error(text, false, false, false), vec![]);
        }
        SelfUpdateAction::Misplaced(p) => {
            return (error(messages::misplaced(p), false, false, false), vec![]);
        }
        SelfUpdateAction::Required | SelfUpdateAction::Optional => {
            return (working(messages::UPDATING_LAUNCHER), vec![Command::StartSelfUpdate]);
        }
        SelfUpdateAction::None => {}
    }
    if info.installed_corrupt {
        return (error(messages::INSTALLED_CORRUPT, false, true, false), vec![]);
    }
    if info.needs_update {
        let status = messages::update_summary(info.update_files, info.update_bytes);
        return (working(&status), vec![Command::StartUpdate { full_check: false }]);
    }
    (ready(info.nick, info.build, None, false), vec![])
}

fn update_error(e: UpdateError) -> Screen {
    match e {
        UpdateError::NoSpace { need, have } => error(messages::no_space(need, have), false, false, true),
        UpdateError::Locked(path) => error(messages::file_locked(&path.to_string_lossy()), false, false, true),
        // Retry starts a new session, which brings new download links.
        UpdateError::Network(_) | UpdateError::LinkExpired => error(messages::UNREACHABLE, false, false, true),
        UpdateError::BadPack(_) | UpdateError::BadFile(_) | UpdateError::Io(_) => {
            error(messages::UPDATE_FAILED, false, true, true)
        }
    }
}

fn proxy_event(screen: &Screen, ev: ProxyEvent) -> (Screen, Vec<Command>) {
    let (nick, build, outdated) = match screen {
        Screen::Playing { nick, build, outdated, .. } => (nick, build, *outdated),
        _ => return (screen.clone(), vec![]),
    };
    let playing = |notice: &str, outdated: bool| Screen::Playing {
        nick: nick.clone(),
        build: build.clone(),
        notice: Some(notice.to_string()),
        outdated,
    };
    let revoked = || (error(messages::KEY_REVOKED, true, false, false), vec![Command::StopProxy]);
    match ev {
        ProxyEvent::Rejected(4) | ProxyEvent::TicketFailed(ApiError::OutdatedBuild) => {
            (playing(messages::OUTDATED, true), vec![])
        }
        ProxyEvent::Rejected(5) | ProxyEvent::TicketFailed(ApiError::Revoked) => revoked(),
        ProxyEvent::TicketFailed(ApiError::UnknownKey) => {
            (error(messages::KEY_UNKNOWN, true, false, false), vec![Command::StopProxy])
        }
        ProxyEvent::GateUnreachable | ProxyEvent::TicketFailed(ApiError::Unreachable) => {
            (playing(messages::UNREACHABLE, outdated), vec![])
        }
        // Codes 1, 2, 3, 6 and anything else transient: keep playing, tell the player.
        ProxyEvent::Rejected(_) | ProxyEvent::TicketFailed(_) => {
            (playing(messages::CONNECT_RETRY, outdated), vec![])
        }
    }
}
