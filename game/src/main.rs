//! Standalone Sunrise + native Create. See tools/stage_create.py.
#![forbid(unsafe_code)]


use std::path::PathBuf;

/// The game identity marker for launcher imports, retained by `main` (as in sunrise-official).
static GAME_IDENTITY: [u8; sunrise_game::GAME_IDENTITY.len()] = sunrise_game::GAME_IDENTITY;

/// The staged manifest of built-in `id`: `<exe dir>/sunrise-native-mods/<id>/sunrise-mod.toml`.
fn staged_manifest(id: &str) -> &'static str {
    let path: PathBuf = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("sunrise-native-mods").join(id).join("sunrise-mod.toml")))
        .expect("the executable's folder");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        eprintln!("kubache: {}: {e} (run tools/stage_create.py)", path.display());
        std::process::exit(1);
    });
    Box::leak(text.into_boxed_str())
}

// The launcher starts bin/kubache directly on macOS, without a game .app bundle.
#[cfg(all(feature = "client-icon", target_os = "macos"))]
fn set_dock_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage, NSImageView};
    use objc2_foundation::NSData;

    if std::env::args_os().any(|arg| arg == "--dedicated") {
        return;
    }
    let mtm = MainThreadMarker::new().expect("client starts on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let data = NSData::with_bytes(include_bytes!("../icons/kubache.icns"));
    let image = NSImage::initWithData(NSImage::alloc(), &data).expect("valid Kubache icon");
    let view = NSImageView::imageViewWithImage(&image, mtm);
    let tile = app.dockTile();
    tile.setContentView(Some(&view));
    tile.display();
}

fn main() {
    #[cfg(feature = "test-lab")]
    sunrise_game::register_lab_metrics(create::lab_metrics, create::lab_inspect);
    #[cfg(feature = "factory-recovery")]
    kubache_factory_recovery::install();
    std::hint::black_box(&GAME_IDENTITY);
    // Sunrise keeps the first icon registered before window creation.
    #[cfg(feature = "client-icon")]
    sunrise_client_input::window::set_icon_png(include_bytes!("../icons/kubache-64.png"));
    #[cfg(all(feature = "client-icon", target_os = "macos"))]
    set_dock_icon();
    // Bug reports go to the address this build was made with (optional environment variables);
    // a build without one sends none, and the report form says so.
    sunrise_bug_report::set_endpoint(
        option_env!("KUBACHE_REPORT_URL").unwrap_or(""),
        option_env!("KUBACHE_BUILD_ID").unwrap_or(""),
        option_env!("KUBACHE_CHANNEL").unwrap_or(""),
    );
    // The launcher's word for who plays (dist-format's `report_token`); without the launcher, none.
    if let Ok(token) = std::env::var("KUBACHE_REPORT_TOKEN") {
        sunrise_bug_report::set_token(&token);
    }
    let builtins = [
        sunrise_game::BuiltInMod { manifest_toml: staged_manifest("create"), hooks: create::hooks },
    ];
    sunrise_game::main_with(&builtins);
}
