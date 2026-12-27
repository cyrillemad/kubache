// Same stack reservation as Sunrise's executables (core/packaging/windows/exe.rs).
fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" {
        let stack = if env == "msvc" { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
        println!("cargo:rustc-link-arg-bin=kubache={stack}");
        println!("cargo:rerun-if-changed=icons/kubache.ico");
        winresource::WindowsResource::new()
            .set_icon("icons/kubache.ico")
            .compile_for("kubache")
            .expect("embedding the Kubache game icon");
    } else if os == "macos" {
        let plist = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("game-info.plist");
        println!("cargo:rerun-if-changed={}", plist.display());
        // Zig 0.13 does not forward -sectcreate. Supply the same section as a Mach-O object.
        println!("cargo:rerun-if-env-changed=KUBACHE_ZIG_PLIST");
        if std::env::var_os("KUBACHE_ZIG_PLIST").is_some() {
            let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
            let source = out.join("info.s");
            let object = out.join("info.o");
            std::fs::write(
                &source,
                ".section __TEXT,__info_plist,regular,no_dead_strip\n.incbin \"game-info.plist\"\n",
            ).unwrap();
            let target = format!("{}-macos", std::env::var("CARGO_CFG_TARGET_ARCH").unwrap());
            let status = std::process::Command::new("zig")
                .args(["cc", "-target", &target, "-c"])
                .arg(source)
                .arg("-o")
                .arg(&object)
                .status()
                .expect("running zig cc for the macOS Info.plist");
            assert!(status.success(), "assembling the macOS Info.plist failed");
            println!("cargo:rustc-link-arg-bin=kubache={}", object.display());
            return;
        }
        for arg in ["-sectcreate", "__TEXT", "__info_plist", &plist.to_string_lossy()] {
            println!("cargo:rustc-link-arg-bin=kubache=-Xlinker");
            println!("cargo:rustc-link-arg-bin=kubache={arg}");
        }
    }
}
