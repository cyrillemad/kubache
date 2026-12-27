//! Game process: command line, default options, spawn with the log redirected.

use crate::paths::DataDirs;
use dist_format::report_token::{ReportToken, TOKEN_ENV};
use anyhow::{Context, Result, bail};
use std::io;
use std::process::{Child, Command, Stdio};

const DEFAULT_OPTIONS: &str =
    "renderDistance:12\nsimulationDistance:4\ntutorialStep:none\nmaxFps:90\n";

/// The game command: binary `game/<launch>` (only a safe relative path), fixed args and env,
/// working directory `play`. The bug report token goes in the environment: other users can read a
/// command line.
pub fn game_command(
    dirs: &DataDirs,
    launch: &str,
    nick: &str,
    port: u16,
    report_token: Option<&ReportToken>,
) -> Result<Command> {
    if !dist_format::path_is_safe(launch) {
        bail!("unsafe launch path in the manifest");
    }
    let mut cmd = Command::new(dirs.game.join(launch));
    cmd.arg("--home")
        .arg(dirs.game_home())
        .arg("--resources")
        .arg(dirs.game_resources())
        .arg("--game-dir")
        .arg(&dirs.play)
        .arg("--server")
        .arg(format!("127.0.0.1:{port}"))
        .arg("--name")
        .arg(nick)
        .env("SUNRISE_HOME", dirs.game_home())
        .env("SUNRISE_LAUNCHER_NO_SELF_UPDATE", "1")
        .env_remove(crate::selfupdate::UPDATED_TO_ENV)
        .env_remove(TOKEN_ENV)
        .current_dir(&dirs.play);
    if let Some(token) = report_token {
        cmd.env(TOKEN_ENV, &token.0);
    }
    Ok(cmd)
}

/// The smallest `renderDistance` the launcher gives a player once (VIEW-01).
pub const MIN_RENDER_DISTANCE: i64 = 12;

/// In the data root: the `MIN_RENDER_DISTANCE` already applied to `play/options.txt`.
const RAISED_MARKER: &str = "render-distance-min";

/// Creates `play/options.txt` with the defaults unless it already exists. An existing file gets its
/// `renderDistance` raised to `MIN_RENDER_DISTANCE`, once per minimum: a player may lower it again
/// afterwards, and the launcher will not undo that. A failed raise is logged and never stops the game.
pub fn ensure_options(dirs: &DataDirs) -> io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(&dirs.play)?;
    let path = dirs.play.join("options.txt");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => f.write_all(DEFAULT_OPTIONS.as_bytes())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if raised_already(dirs) {
                return Ok(());
            }
            if let Err(e) = raise_in_file(dirs, &path) {
                eprintln!("launcher: cannot raise renderDistance in options.txt: {e}");
                return Ok(());
            }
        }
        Err(e) => return Err(e),
    }
    if let Err(e) = std::fs::write(dirs.root.join(RAISED_MARKER), MIN_RENDER_DISTANCE.to_string()) {
        eprintln!("launcher: cannot write {RAISED_MARKER}: {e}");
    }
    Ok(())
}

fn raise_in_file(dirs: &DataDirs, path: &std::path::Path) -> io::Result<()> {
    let old = std::fs::read(path)?;
    if let Some(new) = raise_render_distance(&old, MIN_RENDER_DISTANCE) {
        let tmp = dirs.play.join("options.txt.launcher-tmp");
        std::fs::write(&tmp, new)?;
        std::fs::rename(&tmp, path)?;
    }
    Ok(())
}

fn raised_already(dirs: &DataDirs) -> bool {
    std::fs::read_to_string(dirs.root.join(RAISED_MARKER))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .is_some_and(|v| v >= MIN_RENDER_DISTANCE)
}

/// Raises every `renderDistance` line of an options file below `min` (or unreadable to the game) to
/// `min`, and appends one when the file has none. Every other byte stays as it was. `None`: nothing to
/// change.
///
/// Reads the file the way the game does: lines end at `\n`, `\r\n` or a lone `\r`; the key is the
/// exact text before the first `:`; the value goes through Java `Integer.parseInt`.
pub fn raise_render_distance(text: &[u8], min: i64) -> Option<Vec<u8>> {
    const KEY: &[u8] = b"renderDistance:";
    let mut out = Vec::with_capacity(text.len() + 20);
    let mut changed = false;
    let mut found = false;
    let mut first_eol: Option<&[u8]> = None;
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(rest.len());
        let eol_len = match rest.get(end) {
            Some(b'\r') if rest.get(end + 1) == Some(&b'\n') => 2,
            Some(_) => 1,
            None => 0,
        };
        let (line, eol) = (&rest[..end], &rest[end..end + eol_len]);
        if first_eol.is_none() && !eol.is_empty() {
            first_eol = Some(eol);
        }
        match line.strip_prefix(KEY) {
            Some(value) => {
                found = true;
                if java_parse_int(value).is_some_and(|v| v >= min) {
                    out.extend_from_slice(line);
                } else {
                    out.extend_from_slice(KEY);
                    out.extend_from_slice(min.to_string().as_bytes());
                    changed = true;
                }
            }
            None => out.extend_from_slice(line),
        }
        out.extend_from_slice(eol);
        rest = &rest[end + eol_len..];
    }
    if !found {
        let eol = first_eol.unwrap_or(b"\n");
        if !text.is_empty() && !text.ends_with(b"\n") && !text.ends_with(b"\r") {
            out.extend_from_slice(eol);
        }
        out.extend_from_slice(KEY);
        out.extend_from_slice(min.to_string().as_bytes());
        out.extend_from_slice(eol);
        changed = true;
    }
    changed.then_some(out)
}

/// Java `Integer.parseInt`: optional sign, ASCII digits only, 32-bit range.
fn java_parse_int(s: &[u8]) -> Option<i64> {
    let digits = match s.first() {
        Some(b'+' | b'-') => &s[1..],
        _ => s,
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse::<i32>().ok().map(i64::from)
}

/// Starts the game with stdout and stderr in `play/client.log` (truncated on every start).
pub fn spawn_game(dirs: &DataDirs, mut cmd: Command) -> Result<Child> {
    std::fs::create_dir_all(&dirs.play).context("creating the play directory")?;
    let log = std::fs::File::create(dirs.play.join("client.log")).context("creating client.log")?;
    let log2 = log.try_clone().context("cloning the log handle")?;
    cmd.stdin(Stdio::null()).stdout(log).stderr(log2);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.spawn().context("starting the game")
}
