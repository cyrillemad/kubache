use super::*;

fn report() -> BugReport {
    BugReport {
        format: FORMAT,
        category: CATEGORY_BUG.into(),
        happened: "The train stopped".into(),
        name: "Tester".into(),
        version: "2026-12-15.1".into(),
        channel: "alpha".into(),
        server: Some("play.example.test:25565".into()),
        sent_at: 1_797_292_800,
        system: vec![("Operating System".into(), "Windows 11".into())],
        log: "[12:00:00] [main/INFO]: started\n".into(),
    }
}

#[test]
fn a_report_survives_json_and_reads_without_optional_fields() {
    let r = report();
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(serde_json::from_str::<BugReport>(&json).unwrap(), r);
    // `server`, `system` and `log` may be missing; `server: None` is not written.
    let bare = r#"{"format":1,"category":"bug","happened":"x","name":"n","version":"v","channel":"c","sent_at":0}"#;
    let read: BugReport = serde_json::from_str(bare).unwrap();
    assert_eq!(
        (read.server, read.system.len(), read.log.len()),
        (None, 0, 0)
    );
    let mut no_server = report();
    no_server.server = None;
    assert!(
        !serde_json::to_string(&no_server)
            .unwrap()
            .contains("server")
    );
}

#[test]
fn check_holds_the_limits() {
    assert_eq!(report().check(), Ok(()));
    let refused = |change: &dyn Fn(&mut BugReport)| {
        let mut r = report();
        change(&mut r);
        r.check()
    };
    assert_eq!(refused(&|r| r.format = 2), Err(error::UNSUPPORTED_FORMAT));
    for change in [
        &(|r: &mut BugReport| r.category = "performance".into()) as &dyn Fn(&mut BugReport),
        &|r| r.happened = " \n\t".into(),
        &|r| r.happened = "h".repeat(HAPPENED_LIMIT + 1),
        &|r| r.name = String::new(),
        &|r| r.name = "n".repeat(SHORT_LIMIT + 1),
        &|r| r.version = "v".repeat(SHORT_LIMIT + 1),
        &|r| r.channel = "c".repeat(SHORT_LIMIT + 1),
        &|r| r.server = Some("s".repeat(SHORT_LIMIT + 1)),
        &|r| r.system = vec![("k".into(), "v".into()); SYSTEM_ENTRIES + 1],
        &|r| r.system = vec![("k".repeat(SYSTEM_VALUE_LIMIT + 1), "v".into())],
        &|r| r.system = vec![("k".into(), "v".repeat(SYSTEM_VALUE_LIMIT + 1))],
        &|r| r.log = "l".repeat(LOG_LIMIT + 1),
    ] {
        assert_eq!(refused(change), Err(error::INVALID));
    }
    // Exactly at the limits is fine.
    assert_eq!(
        refused(&|r| {
            r.happened = "h".repeat(HAPPENED_LIMIT);
            r.name = "n".repeat(SHORT_LIMIT);
            r.system = vec![("k".into(), "v".repeat(SYSTEM_VALUE_LIMIT)); SYSTEM_ENTRIES];
            r.log = "l".repeat(LOG_LIMIT);
        }),
        Ok(())
    );
}

#[test]
fn clip_brings_a_report_within_check() {
    let mut r = report();
    // Two-byte characters, so the cuts must find character boundaries.
    r.happened = "ж".repeat(HAPPENED_LIMIT);
    r.name = "я".repeat(SHORT_LIMIT);
    r.server = Some("с".repeat(SHORT_LIMIT));
    r.system = vec![("ключ".repeat(1000), "значение".repeat(1000)); SYSTEM_ENTRIES + 5];
    r.log = (0..40_000).map(|i| format!("строка {i}\n")).collect();
    r.clip();
    assert_eq!(r.check(), Ok(()));
    assert_eq!(r.happened.len(), HAPPENED_LIMIT);
    assert_eq!(r.name.len(), SHORT_LIMIT);
    assert_eq!(r.system.len(), SYSTEM_ENTRIES);
    // The log keeps its newest lines, whole.
    assert!(r.log.ends_with("строка 39999\n"));
    assert!(r.log.starts_with("строка "));
    assert!(r.log.len() <= LOG_LIMIT);
    // A report within the limits is left as it is.
    let mut same = report();
    same.clip();
    assert_eq!(same, report());
}

#[test]
fn log_tail_starts_at_a_line() {
    assert_eq!(log_tail(b"one\ntwo\nthree\n", 100), "one\ntwo\nthree\n");
    // Cut inside "two": that line is left out.
    assert_eq!(log_tail(b"one\ntwo\nthree\n", 8), "three\n");
    assert_eq!(log_tail(b"one\ntwo\nthree\n", 10), "three\n");
    assert_eq!(log_tail(b"one\ntwo\nthree\n", 11), "two\nthree\n");
    // No line break in the cut part: nothing whole to show.
    assert_eq!(log_tail(b"abcdefghij", 4), "");
    assert_eq!(log_tail(b"", 4), "");
    // Invalid UTF-8 becomes U+FFFD, and the result still keeps the limit.
    let bytes = b"x\n\xff\xff\xff\xff\n";
    let tail = log_tail(bytes, 7);
    assert!(tail.len() <= 7, "{tail:?}");
    assert!(tail.ends_with('\n'));
}

/// A log with every kind of chat line the game writes, between lines that must stay.
const CHATTY: &str = "\
[02:43:11] [Render thread/INFO]: Sunrise 0.1.0
[02:43:12] [Render thread/INFO]: [CHAT] <Alice> hi
[02:43:13] [Render thread/INFO]: loaded C:\\Users\\alice\\AppData\\Local\\Kubache\\x
[02:43:14] [Render thread/INFO]: [CHAT] Bob whispers to you: the base is at 100 64 -20
[02:43:15] [Render thread/INFO]: [CHAT] Bob joined the game
[02:43:16] [Render thread/INFO]: [CHAT] [Server: a line
that goes on without its own header
and on]
[02:43:17] [Server thread/INFO]: System chat: Bob left the game
[02:43:18] [Server thread/INFO]: <Alice> hello from the world's own server
[02:43:19] [Server thread/INFO]: [Not Secure] <Bob> unsigned
[02:43:20] [Server thread/INFO]: * Alice waves
[02:43:21] [Server thread/INFO]: [Alice] said with /say
[02:43:22] [Server thread/INFO]: [Red] <Bob> team chat
[02:43:23] [Server thread/INFO]: Saving chunks for level 'ServerLevel[world]'/minecraft:overworld
[02:43:24] [Server thread/INFO]: [create::trains] train 3 stalled at 10 64 5
[02:43:25] [Render thread/WARN]: Sunrise: couldn't bind entity_type tag: a < b
[02:43:26] [Server Connector #1/INFO]: Connecting to 127.0.0.1, 52124
";

const KEPT: &str = "\
[02:43:11] [Render thread/INFO]: Sunrise 0.1.0
[02:43:13] [Render thread/INFO]: loaded C:\\Users\\alice\\AppData\\Local\\Kubache\\x
[02:43:23] [Server thread/INFO]: Saving chunks for level 'ServerLevel[world]'/minecraft:overworld
[02:43:24] [Server thread/INFO]: [create::trains] train 3 stalled at 10 64 5
[02:43:25] [Render thread/WARN]: Sunrise: couldn't bind entity_type tag: a < b
[02:43:26] [Server Connector #1/INFO]: Connecting to 127.0.0.1, 52124
";

#[test]
fn chat_never_stays_in_the_log() {
    let out = without_chat(CHATTY);
    assert_eq!(out, KEPT);
    for gone in [
        "[CHAT]",
        "Alice",
        "Bob",
        "whispers",
        "goes on",
        "System chat",
    ] {
        assert!(!out.contains(gone), "{gone}: {out}");
    }
    // Lines before the first record belong to one cut off, which may be chat.
    assert_eq!(
        without_chat("the rest of a whisper\n[02:43:26] [Render thread/INFO]: kept\n"),
        "[02:43:26] [Render thread/INFO]: kept\n"
    );
    // A line that only looks like a record (no level, no time) does not start one.
    assert_eq!(
        without_chat(
            "[02:43:12] [Render thread/INFO]: [CHAT] a\n[02:43] [x/INFO]: b\n[ab:cd:ef] [x/INFO]: c\n"
        ),
        ""
    );
    assert_eq!(without_chat(""), "");
    // Without a final line break the last record is kept or dropped all the same.
    assert_eq!(
        without_chat("[02:43:12] [Render thread/INFO]: [CHAT] a"),
        ""
    );
    assert_eq!(
        without_chat("[02:43:12] [Render thread/INFO]: b"),
        "[02:43:12] [Render thread/INFO]: b"
    );
}

#[test]
fn the_filter_drops_chat_and_hides_the_home_folder_by_default() {
    let home = Some("C:\\Users\\alice");
    assert_eq!(LOG_FILTER, LogFilter { hide_home: true });
    let out = LOG_FILTER.apply(CHATTY, home);
    assert_eq!(out, KEPT.replace("C:\\Users\\alice", "%USERPROFILE%"));
    assert!(!out.contains("alice"));
    // Switched off, only the chat goes.
    let off = LogFilter { hide_home: false };
    assert_eq!(off.apply(CHATTY, home), KEPT);
}

#[test]
fn user_folders_lose_the_account_s_name() {
    let win = Some("C:\\Users\\Иван Петров");
    for (text, home, want) in [
        // The user's own home, exactly: a name with spaces, `/` for `\`, a path shown in quotes.
        (
            "in C:\\Users\\Иван Петров\\AppData\\Local\\Kubache",
            win,
            "in %USERPROFILE%\\AppData\\Local\\Kubache",
        ),
        (
            "C:/Users/Иван Петров/AppData/x",
            win,
            "%USERPROFILE%/AppData/x",
        ),
        (
            "path \"C:\\\\Users\\\\Иван Петров\\\\x\"",
            win,
            "path \"%USERPROFILE%\\\\x\"",
        ),
        ("C:\\Users\\Иван Петров", win, "%USERPROFILE%"),
        ("c:\\users\\Иван Петров\\x", win, "%USERPROFILE%\\x"),
        (
            "C:\\Users\\Иван Петров\\",
            Some("C:\\Users\\Иван Петров\\"),
            "%USERPROFILE%\\",
        ),
        // Any user folder by its shape, whatever the environment says.
        ("c:\\users\\bob\\x", None, "%USERPROFILE%\\x"),
        (
            "D:\\Users\\bob\\x and E:/USERS/eve/y",
            None,
            "%USERPROFILE%\\x and %USERPROFILE%/y",
        ),
        ("\\\\?\\C:\\Users\\bob\\x", None, "\\\\?\\%USERPROFILE%\\x"),
        ("(C:\\Users\\bob)", None, "(%USERPROFILE%)"),
        (
            "/Users/alice/Library/Application Support/Kubache",
            None,
            "$HOME/Library/Application Support/Kubache",
        ),
        (
            "/home/bob/.local/share/kubache",
            None,
            "$HOME/.local/share/kubache",
        ),
        (
            "open file:///Users/alice/x.png",
            None,
            "open file://$HOME/x.png",
        ),
        ("saved to '/home/bob'", None, "saved to '$HOME'"),
        (
            "/Users/alice/game/home/.sunrise-cache",
            Some("/Users/alice"),
            "$HOME/game/home/.sunrise-cache",
        ),
        // A longer name that starts like the user's is still a user folder, whole.
        (
            "C:\\Users\\alice2\\x",
            Some("C:\\Users\\alice"),
            "%USERPROFILE%\\x",
        ),
        // Shared folders and lookalikes stay.
        (
            "C:\\Users\\Public\\Documents",
            None,
            "C:\\Users\\Public\\Documents",
        ),
        ("/Users/Shared/x", None, "/Users/Shared/x"),
        (
            "Kubache/game/home/.sunrise-cache",
            None,
            "Kubache/game/home/.sunrise-cache",
        ),
        (
            "C:\\Program Files\\Users\\x",
            None,
            "C:\\Program Files\\Users\\x",
        ),
        ("/var/home/x", None, "/var/home/x"),
        ("C:\\Users\\", None, "C:\\Users\\"),
        // A home that is only a root is not looked for.
        ("C:\\Games\\x", Some("C:\\"), "C:\\Games\\x"),
        ("/opt/x", Some("/"), "/opt/x"),
    ] {
        assert_eq!(hide_home(text, home), want, "{text:?} with {home:?}");
    }
}

/// The machine's own home, as the game finds it: its account name is in no sent report.
#[cfg(feature = "send")]
fn machine_home() -> Option<String> {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()
}

/// The one test that sets the endpoint: it is set once per process.
#[test]
fn endpoint_takes_https_or_this_machine_only() {
    for url in [
        "",
        "  ",
        "http://report.kubache.invalid/v1/report",
        "http://127.0.0.1.evil.test:80/x",
        "ftp://127.0.0.1:21/",
        "report.kubache.invalid/v1/report",
        "file:///etc/passwd",
    ] {
        assert!(!set_endpoint(url, "b", "c"), "{url:?}");
        assert_eq!(endpoint(), None, "{url:?}");
    }
    assert!(set_endpoint(" http://127.0.0.1:8090/v1/report ", " ", ""));
    assert_eq!(
        endpoint(),
        Some(&Endpoint {
            url: "http://127.0.0.1:8090/v1/report".into(),
            build: "dev".into(),
            channel: "dev".into(),
        })
    );
    // Only once.
    assert!(!set_endpoint(
        "https://report.kubache.invalid/v1/report",
        "b",
        "c"
    ));
    assert_eq!(endpoint().unwrap().build, "dev");
}

#[test]
fn accept_language_from_the_game_s_language() {
    assert_eq!(accept_language("ru_ru"), "ru-RU");
    assert_eq!(accept_language("en_us"), "en-US");
    assert_eq!(accept_language("lol"), "lol");
}

#[test]
fn outcomes_of_a_receiver_s_answers() {
    assert_eq!(
        outcome(200, br#"{"id":"20261215-101500-0a1b2c3d"}"#),
        Outcome::Sent("20261215-101500-0a1b2c3d".into())
    );
    // A wild id stays within the form's line.
    let long = format!(r#"{{"id":"{}\u001b[31m"}}"#, "a".repeat(100));
    assert_eq!(outcome(200, long.as_bytes()), Outcome::Sent("a".repeat(40)));
    assert_eq!(
        outcome(200, br#"{"id":"\u001b"}"#),
        Outcome::Refused(error::BAD_REQUEST.into())
    );
    assert_eq!(
        outcome(200, b"<html>"),
        Outcome::Refused(error::BAD_REQUEST.into())
    );
    assert_eq!(
        outcome(429, br#"{"error":"rate_limited","retry_after":61}"#),
        Outcome::RateLimited(61)
    );
    assert_eq!(
        outcome(429, br#"{"error":"rate_limited"}"#),
        Outcome::RateLimited(3600)
    );
    assert_eq!(
        outcome(429, br#"{"error":"rate_limited","retry_after":0}"#),
        Outcome::RateLimited(1)
    );
    assert_eq!(
        outcome(
            429,
            br#"{"error":"rate_limited","retry_after":18446744073709551615}"#
        ),
        Outcome::RateLimited(86_400)
    );
    assert_eq!(
        outcome(400, br#"{"error":"invalid"}"#),
        Outcome::Refused("invalid".into())
    );
    assert_eq!(
        outcome(400, "{\"error\":\"in valid\\n\"}".as_bytes()),
        Outcome::Refused("invalid".into())
    );
    assert_eq!(
        outcome(502, b"<html>Bad Gateway</html>"),
        Outcome::Unreachable
    );
    assert_eq!(
        outcome(404, b"not found"),
        Outcome::Refused("http_404".into())
    );
}

/// Sending, against a receiver of one answer on this machine.
#[cfg(feature = "send")]
mod sending {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    use super::*;

    /// Answers one request with `status` and `body`; gives back what it read.
    fn receiver(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/v1/report",
            listener.local_addr().unwrap().port()
        );
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 8192];
            // Headers, then as many body bytes as Content-Length says.
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got);
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if rest.len() >= len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(got).unwrap()
        });
        (url, handle)
    }

    #[test]
    fn a_real_user_name_never_reaches_the_sent_report() {
        let home = machine_home().unwrap_or_else(|| "C:\\Users\\Иван Петров".into());
        let name = home
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap()
            .to_owned();
        assert!(name.len() >= 2, "{home:?}");
        let mut r = report();
        r.log = format!(
            "[02:43:17] [resource-loader/INFO]: Sunrise: content from 2 mod(s) in {home}\\AppData\\Local\\Kubache\\x\n\
             [02:43:18] [Render thread/INFO]: Saved screenshot to {}\n\
             [02:43:19] [main/INFO]: other users: C:\\Users\\someone\\x /home/someone /Users/someone\n",
            home.replace('\\', "/")
        );
        r.system
            .push(("Resource Packs".into(), format!("file/{home}\\pack.zip")));
        LOG_FILTER.apply_to(&mut r, Some(&home));
        let (url, server) = receiver("200 OK", r#"{"id":"r-4"}"#);
        assert_eq!(send(&url, &r, None, None), Outcome::Sent("r-4".into()));
        let request = server.join().unwrap();
        let body = request.split_once("\r\n\r\n").unwrap().1;
        let sent: BugReport = serde_json::from_str(body).unwrap();
        for text in std::iter::once(&sent.log).chain(sent.system.iter().map(|(_, v)| v)) {
            assert!(!text.contains(&name), "{name:?} in {text:?}");
            assert!(!text.contains("someone"), "{text:?}");
        }
        assert!(
            sent.log.contains("%USERPROFILE%") || sent.log.contains("$HOME"),
            "{}",
            sent.log
        );
    }

    #[test]
    fn a_log_with_chat_is_sent_without_it() {
        let (url, server) = receiver("200 OK", r#"{"id":"r-3"}"#);
        let mut chatty = report();
        chatty.log = CHATTY.into();
        assert_eq!(send(&url, &chatty, None, None), Outcome::Sent("r-3".into()));
        let request = server.join().unwrap();
        let body = request.split_once("\r\n\r\n").unwrap().1;
        let sent: BugReport = serde_json::from_str(body).unwrap();
        assert_eq!(sent.log, KEPT);
        assert!(!body.contains("[CHAT]"), "{body}");
    }

    #[test]
    fn send_posts_the_report_as_json() {
        let (url, server) = receiver("200 OK", r#"{"id":"r-1"}"#);
        assert_eq!(
            send(&url, &report(), Some("ru-RU"), Some("body.sig")),
            Outcome::Sent("r-1".into())
        );
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /v1/report HTTP/1.1\r\n"),
            "{request}"
        );
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("\r\ncontent-type: application/json\r\n"),
            "{request}"
        );
        assert!(
            lower.contains("\r\naccept-language: ru-ru\r\n"),
            "{request}"
        );
        assert!(lower.contains("\r\nuser-agent: kubache/"), "{request}");
        assert!(
            request.contains("\r\nAuthorization: Bearer body.sig\r\n"),
            "{request}"
        );
        let body = request.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(serde_json::from_str::<BugReport>(body).unwrap(), report());
    }

    #[test]
    fn send_reads_refusals_and_a_missing_receiver() {
        let (url, server) = receiver(
            "429 Too Many Requests",
            r#"{"error":"rate_limited","retry_after":120}"#,
        );
        assert_eq!(send(&url, &report(), None, None), Outcome::RateLimited(120));
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(!request.contains("accept-language"), "{request}");
        assert!(!request.contains("authorization"), "{request}");
        // A redirect is not followed.
        let (url, server) = receiver("302 Found", "");
        assert_eq!(
            send(&url, &report(), None, None),
            Outcome::Refused("http_302".into())
        );
        server.join().unwrap();
        // Nobody listening.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(
            send(
                &format!("http://127.0.0.1:{port}/v1/report"),
                &report(),
                None,
                None
            ),
            Outcome::Unreachable
        );
    }

    #[test]
    fn spawn_builds_and_sends_on_a_worker() {
        let (url, server) = receiver("200 OK", r#"{"id":"r-2"}"#);
        let ticket = spawn(url, None, || {
            let mut r = report();
            // Over the limits: the worker clips it before sending.
            r.happened = "h".repeat(HAPPENED_LIMIT * 2);
            r
        });
        assert!(ticket > 0);
        let deadline = Instant::now() + Duration::from_secs(20);
        let outcome = loop {
            match status(ticket) {
                Some(Some(o)) => break o,
                Some(None) => {}
                None => panic!("the ticket was forgotten"),
            }
            assert!(Instant::now() < deadline, "no answer");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(outcome, Outcome::Sent("r-2".into()));
        let body = server.join().unwrap();
        let sent: BugReport = serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(sent.happened.len(), HAPPENED_LIMIT);
        assert_eq!(status(u64::MAX), None);
    }

    #[test]
    fn a_panicking_build_ends_as_unreachable() {
        let ticket = spawn("http://127.0.0.1:9/v1/report".into(), None, || {
            panic!("no system details")
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while status(ticket) == Some(None) {
            assert!(Instant::now() < deadline, "no answer");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(status(ticket), Some(Some(Outcome::Unreachable)));
    }
}
