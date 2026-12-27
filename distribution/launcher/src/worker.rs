//! Background worker: executes the state machine's `Command`s on a dedicated thread with its own
//! tokio runtime and reports back with `Event`s. The tester key and URLs never leave this
//! module (they are not put into events or logs).

use crate::api::{ApiError, GateClient, VerifiedSession};
use crate::app::{Blocker, Command, Event, InstalledState, SessionInfo};
use crate::baked::Baked;
use crate::proxy::{ProxyHandle, start_proxy};
use crate::selfupdate::{self, SelfUpdate};
use crate::update::{self, HttpFetcher, RealFs, UpdateError, UpdatePlan};
use crate::{DataDirs, game, installed, keyfile};
use dist_format::Platform;
use dist_format::api::{SessionRequest, TicketRequest};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

type Notify = Arc<dyn Fn() + Send + Sync>;

/// Starts the worker thread. `full_check_first`: the first session also hashes every file
/// (`--repair`). Returns the command channel; dropping it stops the thread.
pub fn spawn(dirs: DataDirs, full_check_first: bool, events: Sender<Event>, notify: Notify) -> Sender<Command> {
    let (cmd_tx, cmd_rx) = channel();
    std::thread::Builder::new()
        .name("launcher-worker".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("worker: cannot build the runtime: {e}");
                    let _ = events.send(Event::SessionFailed(ApiError::Protocol("runtime".into())));
                    notify();
                    return;
                }
            };
            let baked = Baked::load();
            let client = Arc::new(GateClient::connect(&baked, &dirs));
            let mut w = Worker {
                dirs,
                rt,
                client,
                events,
                notify,
                session: None,
                self_update: None,
                last_info: None,
                plan: None,
                full_pending: full_check_first,
                proxy: None,
            };
            w.run(cmd_rx);
        })
        .expect("spawning the worker thread");
    cmd_tx
}

struct Worker {
    dirs: DataDirs,
    rt: tokio::runtime::Runtime,
    client: Arc<GateClient>,
    events: Sender<Event>,
    notify: Notify,
    session: Option<VerifiedSession>,
    self_update: Option<SelfUpdate>,
    last_info: Option<SessionInfo>,
    /// The plan the last session computed; the update that follows uses it instead of
    /// checking (and, for a repair, hashing) every file a second time.
    plan: Option<UpdatePlan>,
    /// The next session hashes every file (repair). Cleared when that check found nothing to
    /// do or when the update after it succeeded.
    full_pending: bool,
    proxy: Option<ProxyHandle>,
}

fn platform() -> Platform {
    Platform::current()
}

impl Worker {
    fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
        (self.notify)();
    }

    fn run(&mut self, rx: Receiver<Command>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Command::SaveKey(k) => {
                    if let Err(e) = keyfile::save(&self.dirs, &k) {
                        eprintln!("worker: cannot save the key: {e:#}");
                    }
                }
                Command::ClearKey => {
                    self.session = None;
                    if let Err(e) = keyfile::clear(&self.dirs) {
                        eprintln!("worker: cannot remove the key: {e:#}");
                    }
                }
                Command::StartSession => self.session_step(),
                Command::Repair => {
                    self.full_pending = true;
                    self.session_step();
                }
                Command::StartUpdate { full_check } => self.update_step(full_check),
                Command::StartSelfUpdate => self.self_update_step(),
                Command::LaunchGame => self.launch_step(),
                Command::StopProxy => self.proxy = None,
                // Closing the window is the UI's job.
                Command::Exit => {}
            }
        }
        self.proxy = None;
    }

    /// Reads `installed.json`. When a repair is pending, a corrupt one is kept aside as
    /// `installed.json.bad` and treated as missing (every file is hashed anyway).
    fn installed_state(&mut self) -> (InstalledState, Option<installed::Installed>) {
        match installed::load(&self.dirs) {
            Ok(None) => (InstalledState::Missing, None),
            Ok(Some(i)) => {
                let has_pending = i.files.values().any(|f| f.pending);
                (InstalledState::Loaded { build: i.build.clone(), has_pending }, Some(i))
            }
            Err(e) => {
                eprintln!("worker: installed.json is unreadable: {e:#}");
                if !self.full_pending {
                    return (InstalledState::Corrupt, None);
                }
                self.set_corrupt_installed_aside();
                (InstalledState::Missing, None)
            }
        }
    }

    fn set_corrupt_installed_aside(&mut self) {
        let bad = self.dirs.root.join("installed.json.bad");
        let _ = std::fs::remove_file(&bad);
        if let Err(e) = std::fs::rename(&self.dirs.installed_file, &bad) {
            eprintln!("worker: cannot move installed.json aside: {e}");
        }
        self.full_pending = true;
    }

    fn session_step(&mut self) {
        self.session = None;
        self.plan = None;
        let key = match keyfile::load(&self.dirs) {
            Ok(Some(k)) => k,
            Ok(None) => return self.emit(Event::SessionFailed(ApiError::UnknownKey)),
            Err(e) => {
                eprintln!("worker: cannot read the key: {e:#}");
                return self.emit(Event::SessionFailed(ApiError::Protocol("key file".into())));
            }
        };
        let (state, installed) = self.installed_state();
        let installed_build = match &state {
            InstalledState::Loaded { build, .. } if !build.is_empty() => Some(build.clone()),
            _ => None,
        };
        let req = SessionRequest {
            key,
            launcher_version: env!("CARGO_PKG_VERSION").to_string(),
            platform: platform().as_str().to_string(),
            installed_build,
        };
        let fetcher = match HttpFetcher::new() {
            Ok(f) => f,
            Err(e) => {
                eprintln!("worker: {e:#}");
                return self.emit(Event::SessionFailed(ApiError::Protocol("http client".into())));
            }
        };
        let session = match self.rt.block_on(self.client.session(req, &fetcher)) {
            Ok(s) => s,
            Err(e) => return self.emit(Event::SessionFailed(e)),
        };

        let self_update = match &session.launcher {
            Some((release, url)) => {
                match selfupdate::decide(env!("CARGO_PKG_VERSION"), release, platform(), Some(url.clone())) {
                    Ok(u) => u,
                    Err(e) => {
                        eprintln!("worker: ignoring the launcher release: {e:#}");
                        SelfUpdate::UpToDate
                    }
                }
            }
            None => SelfUpdate::UpToDate,
        };
        let blocker = match &self_update {
            SelfUpdate::UpToDate => Blocker::None,
            update if selfupdate::loop_guard(update) => Blocker::Loop,
            _ => match selfupdate::current_location_problem() {
                Some(p) => Blocker::Location(p),
                None => Blocker::None,
            },
        };

        let plan = match update::plan(&session.manifest, &session.packs, installed.as_ref(), &self.dirs.game, self.full_pending) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("worker: cannot plan the update: {e:#}");
                return self.emit(Event::SessionFailed(ApiError::Protocol("plan".into())));
            }
        };
        if plan.write.is_empty() && plan.delete.is_empty() {
            // A full check that found nothing is done; one that found work stays pending until
            // the update succeeds (a failed update leaves the bad files in place).
            self.full_pending = false;
        }
        let info = SessionInfo::assess(
            &session.nick,
            &session.build,
            (plan.write.len() + plan.delete.len(), plan.download_bytes),
            &state,
            &self_update,
            blocker,
        );
        self.plan = Some(plan);
        self.session = Some(session);
        self.self_update = Some(self_update);
        self.last_info = Some(info.clone());
        self.emit(Event::SessionOk(info));
    }

    fn self_update_step(&mut self) {
        let Some(update) = self.self_update.take() else {
            return self.emit(Event::SelfUpdateFailed { restart_failed: false });
        };
        let required = matches!(update, SelfUpdate::Update { required: true, .. });
        let result = match HttpFetcher::new() {
            Ok(fetcher) => self.rt.block_on(selfupdate::apply(update, &fetcher, &self.dirs)),
            Err(e) => Err(e),
        };
        // `apply` returns only on error (on success the process is replaced).
        let Err(e) = result else { return };
        let restart_failed = e.chain().any(|c| c.to_string() == "restarting the launcher");
        eprintln!("worker: self-update failed: {e:#}");
        if restart_failed {
            // The file is already replaced: never try again in this process.
            return self.emit(Event::SelfUpdateFailed { restart_failed: true });
        }
        if required {
            return self.emit(Event::SelfUpdateFailed { restart_failed: false });
        }
        // Optional update failed: carry on with the game update.
        if let Some(mut info) = self.last_info.clone() {
            info.self_update = crate::app::SelfUpdateAction::None;
            self.emit(Event::SessionOk(info));
        }
    }

    fn update_step(&mut self, full_check: bool) {
        if full_check {
            self.full_pending = true;
        }
        if self.session.is_none() {
            // Repair without a session: get one first (hashing every file on the way).
            return self.session_step();
        }
        let session = self.session.clone().expect("checked above");
        let installed = match installed::load(&self.dirs) {
            Ok(i) => i,
            Err(e) => {
                // A corrupt installed.json: keep it as .bad and check everything.
                eprintln!("worker: installed.json is unreadable: {e:#}");
                self.set_corrupt_installed_aside();
                self.plan = None;
                None
            }
        };
        // The session's plan was computed moments ago with the same check level: reuse it
        // rather than check (or hash) every file again.
        let plan = match self.plan.take() {
            Some(p) if !full_check => p,
            _ => {
                let full = full_check || self.full_pending;
                match update::plan(&session.manifest, &session.packs, installed.as_ref(), &self.dirs.game, full) {
                    Ok(p) => p,
                    Err(e) => return self.emit(Event::UpdateFailed(UpdateError::Io(format!("{e:#}")))),
                }
            }
        };
        let fetcher = match HttpFetcher::new() {
            Ok(f) => f,
            Err(e) => return self.emit(Event::UpdateFailed(UpdateError::Io(format!("{e:#}")))),
        };
        let events = self.events.clone();
        let notify = self.notify.clone();
        let progress = move |p| {
            let _ = events.send(Event::Progress(p));
            notify();
        };
        // Expired download links (a slow first install outlives them): one new session, same
        // build, new links; packs already downloaded are kept. The client still holds the
        // verified manifest of this build, so the new session does not download it again.
        let refresh = {
            let client = self.client.clone();
            let fetcher = &fetcher;
            let req = keyfile::load(&self.dirs).ok().flatten().map(|key| SessionRequest {
                key,
                launcher_version: env!("CARGO_PKG_VERSION").to_string(),
                platform: platform().as_str().to_string(),
                installed_build: installed.as_ref().map(|i| i.build.clone()).filter(|b| !b.is_empty()),
            });
            let build = session.build.clone();
            let manifest_sha256 = session.manifest_sha256.clone();
            move || async move {
                let req = req.ok_or(UpdateError::LinkExpired)?;
                let fresh = client.session(req, fetcher).await.map_err(|e| {
                    eprintln!("worker: renewing the session failed: {e:?}");
                    UpdateError::LinkExpired
                })?;
                if fresh.build != build || fresh.manifest_sha256 != manifest_sha256 {
                    // A new build came out meanwhile: Retry starts over with it.
                    return Err(UpdateError::LinkExpired);
                }
                Ok(fresh.packs)
            }
        };
        // `apply` is not `Send`: drive it on this thread, never cancel it.
        let result = self.rt.block_on(update::apply_refreshing(
            plan,
            &session.manifest,
            &self.dirs,
            &fetcher,
            &RealFs,
            &progress,
            refresh,
        ));
        match result {
            Ok(_) => {
                self.full_pending = false;
                self.emit(Event::UpdateDone { nick: session.nick, build: session.build });
            }
            Err(e) => {
                eprintln!("worker: update failed: {e}");
                self.emit(Event::UpdateFailed(e));
            }
        }
    }

    fn launch_step(&mut self) {
        match self.launch() {
            Ok(()) => {}
            Err(e) => {
                eprintln!("worker: cannot launch the game: {e:#}");
                self.proxy = None;
                self.emit(Event::LaunchFailed);
            }
        }
    }

    fn launch(&mut self) -> anyhow::Result<()> {
        use anyhow::{Context, anyhow};
        let session = self.session.clone().ok_or_else(|| anyhow!("no session"))?;
        let key = keyfile::load(&self.dirs)?.ok_or_else(|| anyhow!("no key"))?;
        let installed = installed::load(&self.dirs)?.ok_or_else(|| anyhow!("nothing installed"))?;
        if installed.build.is_empty() || installed.files.values().any(|f| f.pending) {
            return Err(anyhow!("installation is unfinished"));
        }
        game::ensure_options(&self.dirs).context("creating options.txt")?;

        let (ptx, mut prx) = tokio::sync::mpsc::channel(32);
        let req = TicketRequest {
            key,
            platform: platform().as_str().to_string(),
            installed_build: installed.build.clone(),
        };
        let (port, handle) = self.rt.block_on(start_proxy(self.client.clone(), req, ptx))?;
        // Keep the proxy until the game is gone (or spawning fails below).
        self.proxy = Some(handle);

        let events = self.events.clone();
        let notify = self.notify.clone();
        self.rt.spawn(async move {
            while let Some(ev) = prx.recv().await {
                let _ = events.send(Event::Proxy(ev));
                notify();
            }
        });

        let cmd = game::game_command(&self.dirs, &session.manifest.launch, &session.nick, port, session.report_token.as_ref())?;
        let mut child = game::spawn_game(&self.dirs, cmd)?;
        self.emit(Event::GameStarted { nick: session.nick.clone(), build: installed.build });

        let events = self.events.clone();
        let notify = self.notify.clone();
        std::thread::spawn(move || {
            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
            let _ = events.send(Event::GameExited(code));
            notify();
        });
        Ok(())
    }
}
