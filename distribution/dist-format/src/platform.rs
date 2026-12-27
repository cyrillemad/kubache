use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Platform {
    #[serde(rename = "windows-x64")]
    WindowsX64,
    #[serde(rename = "linux-x64")]
    LinuxX64,
    #[serde(rename = "macos-arm64")]
    MacosArm64,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::WindowsX64, Platform::LinuxX64, Platform::MacosArm64];

    /// Platforms the first alpha series actually ships (owner decision 2026-12-13, see
    /// CLAUDE.md and the launcher design spec §7). The format, launcher and manifests still
    /// know every variant of `ALL`; publishing (`kubache-publish`) and channel flips cover
    /// only these. `linux-x64` is in the backlog.
    pub const RELEASED: &'static [Platform] = &[Platform::WindowsX64, Platform::MacosArm64];

    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::WindowsX64 => "windows-x64",
            Platform::LinuxX64 => "linux-x64",
            Platform::MacosArm64 => "macos-arm64",
        }
    }

    /// The platform this binary was compiled for.
    pub fn current() -> Platform {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        return Platform::WindowsX64;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        return Platform::LinuxX64;
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return Platform::MacosArm64;
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
        )))]
        compile_error!("unsupported platform: need windows-x64, linux-x64 or macos-arm64");
    }
}
