//! The real launcher binary, run as a process.

use std::process::{Command, Stdio};

/// `--version` prints exactly the crate version and exits, before any window, lock or data
/// directory. On Windows the binary uses the GUI subsystem: this checks that the version
/// still reaches a redirected stdout (how `package.py` and the owner read it).
#[test]
fn version_flag_prints_the_crate_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_kubache-launcher"))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), env!("CARGO_PKG_VERSION"));
}

/// Without eframe's "clipboard" feature egui uses an in-app clipboard: Ctrl+V pastes nothing
/// copied from another program (launcher 0.1.0 shipped like that).
#[test]
fn eframe_uses_the_system_clipboard() {
    let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml");
    let text = std::fs::read_to_string(ws).unwrap();
    let line = text.lines().find(|l| l.trim_start().starts_with("eframe =")).expect("eframe in workspace deps");
    assert!(line.contains("\"clipboard\""), "eframe needs the clipboard feature: {line}");
}
