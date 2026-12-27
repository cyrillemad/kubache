//! A bug report the game sends when the player presses Send in the pause menu's report form, and
//! what a receiver accepts: one JSON object ([`BugReport`]) in an HTTP POST to the address the
//! game was built with ([`set_endpoint`]). A game built without one sends nothing, and its form
//! says so.
//!
//! Field names follow Sunrise's own `game_report` intake where they mean the same thing
//! (`category`, `happened`, `name`, `version`, `system`, `log`), so the two can meet later.
//! What each field holds and why is listed in Kubache's `docs/privacy/report-data.md`.
//!
//! The game builds the report in [`spawn`]'s worker and reads its progress with [`status`]
//! (feature `send`); a receiver reads it with [`BugReport::check`] and answers with
//! [`Accepted`] or a [`Refusal`].

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// This format's version: a receiver refuses others with [`error::UNSUPPORTED_FORMAT`].
pub const FORMAT: u32 = 1;
/// The one category the form sends (Sunrise's intake also has `performance`).
pub const CATEGORY_BUG: &str = "bug";
/// The largest request body a receiver takes.
pub const BODY_LIMIT: usize = 1024 * 1024;
/// The longest text the player may write, in bytes.
pub const HAPPENED_LIMIT: usize = 16 * 1024;
/// The longest end of the log a report carries, in bytes.
pub const LOG_LIMIT: usize = 256 * 1024;
/// The most `system` entries.
pub const SYSTEM_ENTRIES: usize = 64;
/// The longest `system` name or value, in bytes.
pub const SYSTEM_VALUE_LIMIT: usize = 2048;
/// The longest nick, build id, channel or server address, in bytes.
pub const SHORT_LIMIT: usize = 128;

/// A bug report, as the game sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReport {
    /// [`FORMAT`].
    pub format: u32,
    /// [`CATEGORY_BUG`].
    pub category: String,
    /// What the player wrote.
    pub happened: String,
    /// The name the player plays under (not checked by anyone).
    pub name: String,
    /// The build id the game was built with.
    pub version: String,
    /// The channel the game was built for (it says nothing of a later move to another channel).
    pub channel: String,
    /// The server the player is on or was last on, `host:port`; none in a single-player world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// When the game sent it, Unix seconds by the player's clock.
    pub sent_at: u64,
    /// The machine and the game: a crash report's System Details (operating system, CPU, memory,
    /// graphics adapter with its backend and driver, render settings, packs, mods) and the window
    /// size and language, as `(name, value)` pairs.
    #[serde(default)]
    pub system: Vec<(String, String)>,
    /// The end of the game's log (`logs/latest.log`), from the start of a line.
    #[serde(default)]
    pub log: String,
}

/// Why a receiver refused a report: the `error` of its [`Refusal`].
pub mod error {
    /// The body is over [`BODY_LIMIT`](crate::BODY_LIMIT).
    pub const TOO_LARGE: &str = "too_large";
    /// The body is not a report.
    pub const BAD_REQUEST: &str = "bad_request";
    /// A `format` this receiver does not read.
    pub const UNSUPPORTED_FORMAT: &str = "unsupported_format";
    /// A report outside the limits: empty text, a field too long, too many entries.
    pub const INVALID: &str = "invalid";
    /// Too many reports from this address lately; `retry_after` says when to try again.
    pub const RATE_LIMITED: &str = "rate_limited";
}

/// A receiver's answer to a report it kept (HTTP 200).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    /// The receiver's number for the report, shown to the player.
    pub id: String,
}

/// A receiver's answer to a report it did not keep (HTTP 4xx or 5xx).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// One of [`error`]'s codes, or another a newer receiver uses.
    pub error: String,
    /// Seconds until a report may be sent again, with [`error::RATE_LIMITED`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

impl BugReport {
    /// Whether a receiver should keep it: `Err` with the [`error`] code to answer.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.format != FORMAT {
            return Err(error::UNSUPPORTED_FORMAT);
        }
        let short = |s: &str| s.len() <= SHORT_LIMIT;
        let ok = self.category == CATEGORY_BUG
            && !self.happened.trim().is_empty()
            && self.happened.len() <= HAPPENED_LIMIT
            && !self.name.trim().is_empty()
            && short(&self.name)
            && short(&self.version)
            && short(&self.channel)
            && self.server.as_deref().is_none_or(short)
            && self.system.len() <= SYSTEM_ENTRIES
            && self
                .system
                .iter()
                .all(|(k, v)| k.len() <= SYSTEM_VALUE_LIMIT && v.len() <= SYSTEM_VALUE_LIMIT)
            && self.log.len() <= LOG_LIMIT;
        if ok { Ok(()) } else { Err(error::INVALID) }
    }

    /// Cuts what the game gathered to the limits [`check`](Self::check) holds it to: the text,
    /// names and values at a character boundary, the extra `system` entries, and the log from
    /// its front, keeping its newest lines whole.
    pub fn clip(&mut self) {
        cut_to(&mut self.happened, HAPPENED_LIMIT);
        for s in [&mut self.name, &mut self.version, &mut self.channel] {
            cut_to(s, SHORT_LIMIT);
        }
        if let Some(server) = &mut self.server {
            cut_to(server, SHORT_LIMIT);
        }
        self.system.truncate(SYSTEM_ENTRIES);
        for (k, v) in &mut self.system {
            cut_to(k, SYSTEM_VALUE_LIMIT);
            cut_to(v, SYSTEM_VALUE_LIMIT);
        }
        if self.log.len() > LOG_LIMIT {
            self.log = log_tail(self.log.as_bytes(), LOG_LIMIT);
        }
    }
}

/// Cuts `s` to at most `max` bytes at a character boundary.
fn cut_to(s: &mut String, max: usize) {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

/// The last at most `limit` bytes of a log as text, from the start of a line (a line cut at the
/// front is left out); invalid UTF-8 is shown as U+FFFD and the result still keeps the limit.
pub fn log_tail(bytes: &[u8], limit: usize) -> String {
    let start = bytes.len().saturating_sub(limit);
    let mut tail = &bytes[start..];
    if start > 0 {
        tail = match tail.iter().position(|&b| b == b'\n') {
            Some(nl) => &tail[nl + 1..],
            None => &[],
        };
    }
    let mut text = String::from_utf8_lossy(tail).into_owned();
    if text.len() > limit {
        let mut from = text.len() - limit;
        while !text.is_char_boundary(from) {
            from += 1;
        }
        text.drain(..from);
    }
    text
}

/// The log without its chat: chat never leaves the game in a report (the owner's rule, not a
/// switch). [`send`](crate::send) applies it to every report, and a receiver again before keeping
/// one.
///
/// The log is read as records, a line `[HH:MM:SS] [thread/LEVEL]: message` and the lines after it
/// that start no record (a message with line breaks). A chat record goes whole:
///
/// - the client's `[CHAT] ...`: every message shown in chat, others' and whispers, joins and
///   leaves;
/// - `System chat: ...` from the world's own server (single player, or opened to LAN);
/// - that server's public chat on `Server thread`: `<nick> ...`, `[Not Secure] ...`,
///   `* nick ...` (`/me`), `[nick] ...` (`/say`), team chat with a `<nick>`.
///
/// Lines before the first record go too: the record they belong to was cut off. A server's chat
/// type of its own, in another shape, is not recognised.
pub fn without_chat(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    // Lines up to the first record belong to a record cut off: dropped.
    let mut keep = false;
    for line in log.split_inclusive('\n') {
        if let Some((thread, message)) = record(line) {
            keep = !is_chat(thread, message);
        }
        if keep {
            out.push_str(line);
        }
    }
    out
}

/// The thread and message of a line that starts a log record (`sunrise_level::logging`'s
/// `[HH:MM:SS] [thread/LEVEL]: message`).
fn record(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix('[')?;
    let (time, rest) = rest.split_at_checked(8)?;
    let time_ok = time.bytes().enumerate().all(|(i, b)| {
        if i == 2 || i == 5 {
            b == b':'
        } else {
            b.is_ascii_digit()
        }
    });
    let rest = rest.strip_prefix("] [").filter(|_| time_ok)?;
    let (head, message) = rest.split_once("]: ")?;
    let (thread, level) = head.rsplit_once('/')?;
    ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"]
        .contains(&level)
        .then_some((thread, message))
}

fn is_chat(thread: &str, message: &str) -> bool {
    if message.starts_with("[CHAT]") || message.starts_with("System chat: ") {
        return true;
    }
    if thread != "Server thread" {
        return false;
    }
    let nick = |s: &str| {
        (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    // `[nick] text` (`/say`). Another crate's log target is shown as `[target] text` too: one with
    // `::` stays, a crate's root target such as `[create]` goes with the chat.
    let say = message
        .strip_prefix('[')
        .and_then(|m| m.split_once("] "))
        .is_some_and(|(name, _)| nick(name));
    // `<nick> text`, also after a team's name.
    let public = message
        .split_once("> ")
        .and_then(|(head, _)| head.rsplit_once('<'))
        .is_some_and(|(before, name)| nick(name) && (before.is_empty() || before.ends_with(' ')));
    message.starts_with("[Not Secure] ") || message.starts_with("* ") || say || public
}

/// What else is taken out of a report before it leaves the game, beyond its chat
/// (`docs/privacy/report-data.md` lists what the log holds).
// TODO(REPORT-01 privacy): the rest (`sunrise_system::scrub::Scrubber`) once the owner decides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogFilter {
    /// Write user folders without the account's name ([`hide_home`]): the user's own home as
    /// `%USERPROFILE%` (Windows) or `$HOME` (macOS, Linux), and any `X:\Users\<name>`,
    /// `/Users/<name>` or `/home/<name>` the same way.
    pub hide_home: bool,
}

/// The filter the game applies: user folders are hidden (the owner's decision).
pub const LOG_FILTER: LogFilter = LogFilter { hide_home: true };

impl LogFilter {
    /// `log` without its chat ([`without_chat`], always) and with what this filter takes out
    /// taken out; `home` is the user's home folder.
    pub fn apply(&self, log: &str, home: Option<&str>) -> String {
        let out = without_chat(log);
        if self.hide_home {
            hide_home(&out, home)
        } else {
            out
        }
    }

    /// The report's log ([`apply`](Self::apply)) and its `system` values as they leave the game.
    pub fn apply_to(&self, report: &mut BugReport, home: Option<&str>) {
        report.log = self.apply(&report.log, home);
        if self.hide_home {
            for (_, value) in &mut report.system {
                *value = hide_home(value, home);
            }
        }
    }
}

/// `text` with user folders written without the account's name. First the user's own `home`
/// (`USERPROFILE`, else `HOME`) exactly, so a name with spaces goes too, also with `/` for `\`
/// and with the doubled `\\` of a path shown in quotes; then any folder shaped like a user's:
/// `X:\Users\<name>` (any drive, any case) as `%USERPROFILE%`, `/Users/<name>` and
/// `/home/<name>` as `$HOME`. Shared folders (`Public`, `Default`, `Shared`, ...) stay.
pub fn hide_home(text: &str, home: Option<&str>) -> String {
    let mut out = text.to_owned();
    if let Some(home) = home
        .map(|h| h.trim_end_matches(['\\', '/']))
        .filter(|h| own_home(h))
    {
        let windows = home.as_bytes().get(1) == Some(&b':');
        let token = if windows { "%USERPROFILE%" } else { "$HOME" };
        let mut forms = vec![home.to_owned()];
        if windows {
            forms.push(home.replace('\\', "/"));
            forms.push(home.replace('\\', "\\\\"));
        }
        for form in forms {
            // Windows paths may come with another case (`c:\users\...`).
            out = replace_whole(&out, &form, token, windows);
        }
    }
    user_folders(&out)
}

/// A home folder worth looking for: below a root, not a drive or `/` alone.
fn own_home(home: &str) -> bool {
    let rest = home.get(3..).unwrap_or("");
    home.len() > 3 && !rest.is_empty() && !rest.chars().all(|c| c == '\\' || c == '/')
}

/// `text` with every `needle` not followed by more of a name replaced by `token`; with
/// `ignore_case`, ASCII letters match in either case.
fn replace_whole(text: &str, needle: &str, token: &str, ignore_case: bool) -> String {
    let find = |hay: &str| {
        if !ignore_case {
            return hay.find(needle);
        }
        let n = needle.len();
        (0..=hay.len().checked_sub(n)?).find(|&at| {
            hay.is_char_boundary(at)
                && hay.is_char_boundary(at + n)
                && hay.as_bytes()[at..at + n].eq_ignore_ascii_case(needle.as_bytes())
        })
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find(rest) {
        let after = &rest[at + needle.len()..];
        let more_name = after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-');
        out.push_str(&rest[..at]);
        out.push_str(if more_name {
            &rest[at..at + needle.len()]
        } else {
            token
        });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Folders shared by every account, which name nobody.
const SHARED_FOLDERS: [&str; 5] = ["public", "default", "default user", "all users", "shared"];

/// Characters that end a folder name found by its shape (a name with spaces is only found as the
/// user's own home).
fn ends_name(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\\' | '/'
                | '"'
                | '\''
                | '`'
                | ')'
                | ']'
                | '}'
                | '>'
                | ','
                | ';'
                | '|'
                | '?'
                | '*'
                | '<'
        )
}

fn user_folders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if let Some((len, token)) = user_folder_at(text, i) {
            out.push_str(token);
            i += len;
        } else {
            let c = text[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// A user folder starting at byte `i`: its length and what it is written as.
fn user_folder_at(text: &str, i: usize) -> Option<(usize, &'static str)> {
    let rest = &text[i..];
    let b = rest.as_bytes();
    let prev = text[..i].chars().next_back();
    // `X:` then `\`, `\\` or `/`, then `Users`, then a separator.
    let (prefix, token) = if b.len() > 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && prev.is_none_or(|c| !c.is_alphanumeric())
    {
        let sep = separator(&rest[2..])?;
        let users = &rest[2 + sep..];
        if !users
            .get(..5)
            .is_some_and(|u| u.eq_ignore_ascii_case("users"))
        {
            return None;
        }
        (2 + sep + 5 + separator(&users[5..])?, "%USERPROFILE%")
    } else if b.first() == Some(&b'/')
        && prev.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '\\' | ':')))
    {
        let base = ["Users/", "home/"]
            .into_iter()
            .find(|base| rest[1..].starts_with(base))?;
        (1 + base.len(), "$HOME")
    } else {
        return None;
    };
    let name_len = rest[prefix..]
        .find(ends_name)
        .unwrap_or(rest.len() - prefix);
    let name = &rest[prefix..prefix + name_len];
    let shared = SHARED_FOLDERS.iter().any(|f| name.eq_ignore_ascii_case(f));
    (name_len > 0 && !shared && !name.starts_with('.')).then_some((prefix + name_len, token))
}

/// The length of a path separator at the start of `s`: `/`, `\` or a doubled `\\`.
fn separator(s: &str) -> Option<usize> {
    if s.starts_with("\\\\") {
        Some(2)
    } else if s.starts_with('\\') || s.starts_with('/') {
        Some(1)
    } else {
        None
    }
}

/// Where this build sends reports, and what it says it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// `https://...`, or `http://` to this machine (a local receiver for tests).
    pub url: String,
    /// The build id ([`BugReport::version`]).
    pub build: String,
    /// The channel ([`BugReport::channel`]).
    pub channel: String,
}

static ENDPOINT: OnceLock<Endpoint> = OnceLock::new();

/// Sets, once at start, where reports go: the address the game was built with. A blank address,
/// or one neither HTTPS nor HTTP to this machine, sets nothing and returns `false`: such a game
/// sends no reports.
pub fn set_endpoint(url: &str, build: &str, channel: &str) -> bool {
    let url = url.trim();
    let local = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"];
    if !(url.starts_with("https://") || local.iter().any(|p| url.starts_with(p))) {
        return false;
    }
    let or_dev = |s: &str| {
        if s.trim().is_empty() {
            "dev".to_owned()
        } else {
            s.trim().to_owned()
        }
    };
    ENDPOINT
        .set(Endpoint {
            url: url.to_owned(),
            build: or_dev(build),
            channel: or_dev(channel),
        })
        .is_ok()
}

/// Where reports go, if this build sends them.
pub fn endpoint() -> Option<&'static Endpoint> {
    ENDPOINT.get()
}

static TOKEN: OnceLock<String> = OnceLock::new();

/// Sets, once at start, the token sent with every report (`Authorization: Bearer ...`): whoever
/// started the game vouches with it for the player. Blank, too long or not plain visible ASCII
/// sets nothing and returns `false`; reports then go without one.
pub fn set_token(token: &str) -> bool {
    let plain = !token.is_empty() && token.len() <= 1024 && token.bytes().all(|b| b.is_ascii_graphic());
    plain && TOKEN.set(token.to_owned()).is_ok()
}

/// The token sent with reports, if one was set.
pub fn token() -> Option<&'static str> {
    TOKEN.get().map(String::as_str)
}

/// `Accept-Language` for the game's language: `ru_ru` becomes `ru-RU`.
pub fn accept_language(language: &str) -> String {
    match language.split_once('_') {
        Some((lang, region)) => format!("{lang}-{}", region.to_ascii_uppercase()),
        None => language.to_owned(),
    }
}

/// What came of sending a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Kept, under this number.
    Sent(String),
    /// Too many lately: try again after this many seconds.
    RateLimited(u64),
    /// Refused, with the receiver's [`error`] code.
    Refused(String),
    /// The receiver could not be reached, or did not answer.
    Unreachable,
}

/// The [`Outcome`] of a receiver's answer: its HTTP status and body.
pub fn outcome(status: u16, body: &[u8]) -> Outcome {
    if status == 200 {
        return match serde_json::from_slice::<Accepted>(body) {
            Ok(a) => {
                // The receiver's ids are short; anything else is cut so it fits the form's line.
                let id: String =
                    a.id.chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .take(40)
                        .collect();
                if id.is_empty() {
                    Outcome::Refused(error::BAD_REQUEST.into())
                } else {
                    Outcome::Sent(id)
                }
            }
            Err(_) => Outcome::Refused(error::BAD_REQUEST.into()),
        };
    }
    match serde_json::from_slice::<Refusal>(body) {
        Ok(r) if r.error == error::RATE_LIMITED => {
            // At most a day: a receiver's limits reset within one.
            Outcome::RateLimited(r.retry_after.unwrap_or(3600).clamp(1, 86_400))
        }
        Ok(r) => Outcome::Refused(
            r.error
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .take(40)
                .collect(),
        ),
        // A proxy's own page: the receiver behind it is down.
        Err(_) if status >= 500 => Outcome::Unreachable,
        Err(_) => Outcome::Refused(format!("http_{status}")),
    }
}

#[cfg(feature = "send")]
mod send;
#[cfg(feature = "send")]
pub use send::{send, spawn, status};

#[cfg(test)]
mod tests;
