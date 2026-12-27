#![cfg_attr(windows, windows_subsystem = "windows")]

use launcher::app::start;
use launcher::{DataDirs, keyfile, messages, selfupdate, ui, worker};
use std::fs::{File, OpenOptions, TryLockError};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Exclusive lock on `<root>/launcher.lock`; held (by keeping the file open) until exit.
/// Right after a self-update the previous process may still be exiting: wait a little then.
fn take_lock(dirs: &DataDirs) -> Result<File, ()> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dirs.root.join("launcher.lock"))
        .map_err(|e| eprintln!("cannot open launcher.lock: {e}"))?;
    let patient = std::env::var_os(selfupdate::UPDATED_TO_ENV).is_some();
    let deadline = Instant::now() + if patient { Duration::from_secs(5) } else { Duration::ZERO };
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::WouldBlock) => return Err(()),
            Err(TryLockError::Error(e)) => {
                eprintln!("cannot lock launcher.lock: {e}");
                return Err(());
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Before anything else (no window, lock or data directory): `package.py` and the owner
    // read the exact version the binary was built as. With the Windows GUI subsystem this
    // reaches a redirected stdout only (`kubache-launcher.exe --version | more`).
    if args.iter().any(|a| a == "--version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    selfupdate::cleanup_old();
    let reset_key = args.iter().any(|a| a == "--reset-key");
    let repair = args.iter().any(|a| a == "--repair");

    let dirs = match DataDirs::resolve() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e:#}");
            return ui::show_message(messages::STARTUP_FAILED);
        }
    };
    if let Err(e) = std::fs::create_dir_all(&dirs.root) {
        eprintln!("cannot create the data directory: {e}");
        return ui::show_message(messages::STARTUP_FAILED);
    }
    let Ok(_lock) = take_lock(&dirs) else {
        return ui::show_message(messages::ALREADY_RUNNING);
    };

    if reset_key && let Err(e) = keyfile::clear(&dirs) {
        eprintln!("cannot remove the key: {e:#}");
    }
    let has_key = matches!(keyfile::load(&dirs), Ok(Some(_)));
    let (screen, initial) = start(has_key);

    let result = eframe::run_native(
        messages::WINDOW_TITLE,
        ui::native_options(),
        Box::new(move |cc| {
            let (ev_tx, ev_rx) = channel();
            let ctx = cc.egui_ctx.clone();
            let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
            let cmd_tx = worker::spawn(dirs, repair, ev_tx, notify);
            for cmd in initial {
                let _ = cmd_tx.send(cmd);
            }
            Ok(Box::new(ui::LauncherApp::new(screen, ev_rx, cmd_tx)))
        }),
    );
    if let Err(e) = result {
        eprintln!("window error: {e}");
        std::process::exit(1);
    }
}
