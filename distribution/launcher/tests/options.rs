//! `play/options.txt`: the defaults for a new player and the one-time `renderDistance` raise (VIEW-01).

use launcher::DataDirs;
use launcher::game::{MIN_RENDER_DISTANCE, ensure_options, raise_render_distance};

fn dirs() -> (tempfile::TempDir, DataDirs) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(&tmp.path().join("Пользователь Тест").join("Kubache"));
    (tmp, dirs)
}

fn raise(text: &[u8]) -> Option<Vec<u8>> {
    raise_render_distance(text, 12)
}

#[track_caller]
fn raised(text: &[u8], want: &[u8]) {
    let got = raise(text).expect("expected a change");
    assert_eq!(got, want, "{:?} -> {:?}", String::from_utf8_lossy(text), String::from_utf8_lossy(&got));
}

#[test]
fn low_value_is_raised_other_lines_kept() {
    raised(
        b"version:3955\nrenderDistance:6\nsimulationDistance:4\nmaxFps:90\n",
        b"version:3955\nrenderDistance:12\nsimulationDistance:4\nmaxFps:90\n",
    );
}

#[test]
fn bigger_or_equal_value_is_left_alone() {
    for text in [
        &b"renderDistance:12\n"[..],
        b"renderDistance:32\n",
        b"renderDistance:200\n",
        b"renderDistance:+16\n",
        b"a:1\r\nrenderDistance:32\r\nb:2",
    ] {
        assert_eq!(raise(text), None, "{:?}", String::from_utf8_lossy(text));
    }
}

#[test]
fn crlf_and_lone_cr_line_endings_kept() {
    raised(b"a:1\r\nrenderDistance:6\r\nb:2\r\n", b"a:1\r\nrenderDistance:12\r\nb:2\r\n");
    raised(b"a:1\rrenderDistance:6\rb:2\r", b"a:1\rrenderDistance:12\rb:2\r");
    raised(b"a:1\r\nrenderDistance:6\nb:2", b"a:1\r\nrenderDistance:12\nb:2");
    // Last line without a line end.
    raised(b"a:1\nrenderDistance:8", b"a:1\nrenderDistance:12");
}

#[test]
fn missing_line_is_appended_in_the_file_style() {
    raised(b"", b"renderDistance:12\n");
    raised(b"maxFps:90\n", b"maxFps:90\nrenderDistance:12\n");
    raised(b"maxFps:90\r\nlang:ru_ru\r\n", b"maxFps:90\r\nlang:ru_ru\r\nrenderDistance:12\r\n");
    raised(b"maxFps:90", b"maxFps:90\nrenderDistance:12\n");
    raised(b"a:1\r\nmaxFps:90", b"a:1\r\nmaxFps:90\r\nrenderDistance:12\r\n");
    // Only the exact key counts, as in the game.
    raised(b"renderdistance:6\n", b"renderdistance:6\nrenderDistance:12\n");
    raised(b" renderDistance:6\n", b" renderDistance:6\nrenderDistance:12\n");
    raised(b"renderDistance 6\n", b"renderDistance 6\nrenderDistance:12\n");
}

#[test]
fn bom_on_the_first_line_hides_the_key_from_the_game() {
    // The game keeps the BOM in the first key, so it never sees this line: the raise is appended.
    raised(
        b"\xEF\xBB\xBFrenderDistance:6\r\nmaxFps:90\r\n",
        b"\xEF\xBB\xBFrenderDistance:6\r\nmaxFps:90\r\nrenderDistance:12\r\n",
    );
    raised(b"\xEF\xBB\xBFmaxFps:90\nrenderDistance:4\n", b"\xEF\xBB\xBFmaxFps:90\nrenderDistance:12\n");
}

#[test]
fn values_the_game_cannot_read_are_replaced() {
    // Integer.parseInt fails on these, and the game would drop the rest of the file.
    for bad in [
        &b""[..], b"abc", b" 16", b"16 ", b"12.0", b"99999999999", b"2147483648", b"6:9", b"6\xFF", b"-",
        b"+", b"\xFF",
    ] {
        let mut text = b"a:1\nrenderDistance:".to_vec();
        text.extend_from_slice(bad);
        text.extend_from_slice(b"\nb:2\n");
        raised(&text, b"a:1\nrenderDistance:12\nb:2\n");
    }
    raised(b"renderDistance:-5\n", b"renderDistance:12\n");
    raised(b"renderDistance:2\n", b"renderDistance:12\n");
    raised(b"renderDistance:006\n", b"renderDistance:12\n");
    assert_eq!(raise(b"renderDistance:016\n"), None);
}

#[test]
fn blank_lines_and_bare_keys_kept() {
    raised(b"\r\n", b"\r\nrenderDistance:12\r\n");
    raised(b"\n\nrenderDistance:6\n\n", b"\n\nrenderDistance:12\n\n");
    raised(b"renderDistance\n", b"renderDistance\nrenderDistance:12\n");
}

#[test]
fn every_duplicate_below_the_minimum_is_raised() {
    raised(
        b"renderDistance:6\nrenderDistance:20\nrenderDistance:4\n",
        b"renderDistance:12\nrenderDistance:20\nrenderDistance:12\n",
    );
}

#[test]
fn non_utf8_bytes_elsewhere_are_kept() {
    raised(b"lastServer:\xFF\xFE\nrenderDistance:6\n", b"lastServer:\xFF\xFE\nrenderDistance:12\n");
}

#[test]
fn new_player_gets_the_defaults() {
    let (_t, dirs) = dirs();
    ensure_options(&dirs).unwrap();
    let f = dirs.play.join("options.txt");
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "renderDistance:12\nsimulationDistance:4\ntutorialStep:none\nmaxFps:90\n"
    );
    // The defaults count as the raise: a later lowering by the player stays.
    std::fs::write(&f, "renderDistance:6\n").unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "renderDistance:6\n");
}

#[test]
fn returning_player_is_raised_once() {
    let (_t, dirs) = dirs();
    std::fs::create_dir_all(&dirs.play).unwrap();
    let f = dirs.play.join("options.txt");
    std::fs::write(&f, "version:3955\r\nrenderDistance:6\r\nsimulationDistance:4\r\n").unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "version:3955\r\nrenderDistance:12\r\nsimulationDistance:4\r\n"
    );
    assert_eq!(
        std::fs::read_to_string(dirs.root.join("render-distance-min")).unwrap(),
        MIN_RENDER_DISTANCE.to_string()
    );
    assert!(!dirs.play.join("options.txt.launcher-tmp").exists());
    // The player lowers it in the game afterwards: the launcher leaves that choice alone.
    std::fs::write(&f, "version:3955\r\nrenderDistance:8\r\n").unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "version:3955\r\nrenderDistance:8\r\n");
}

#[test]
fn returning_player_with_a_bigger_value_keeps_it_byte_for_byte() {
    let (_t, dirs) = dirs();
    std::fs::create_dir_all(&dirs.play).unwrap();
    let f = dirs.play.join("options.txt");
    let text = b"\xEF\xBB\xBFlang:ru_ru\r\nrenderDistance:32\r\nmaxFps:260";
    std::fs::write(&f, text).unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), text);
}

#[test]
fn a_lower_old_marker_raises_again() {
    let (_t, dirs) = dirs();
    std::fs::create_dir_all(&dirs.play).unwrap();
    std::fs::write(dirs.root.join("render-distance-min"), "8").unwrap();
    let f = dirs.play.join("options.txt");
    std::fs::write(&f, "renderDistance:8\n").unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "renderDistance:12\n");
}

#[test]
fn a_failed_raise_does_not_stop_the_game() {
    let (_t, dirs) = dirs();
    std::fs::create_dir_all(&dirs.play).unwrap();
    let f = dirs.play.join("options.txt");
    std::fs::write(&f, "renderDistance:6\n").unwrap();
    // A folder in the way of the temporary file: the write fails.
    std::fs::create_dir_all(dirs.play.join("options.txt.launcher-tmp")).unwrap();
    ensure_options(&dirs).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "renderDistance:6\n");
    // No marker: the next start tries again.
    assert!(!dirs.root.join("render-distance-min").exists());
}
