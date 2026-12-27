use crate::Platform;

pub const LATEST: &str = "launcher/latest.json";
pub const GATES: &str = "public/gates.json";

pub fn pack(id: &str) -> String {
    format!("packs/{id}.tar.zst")
}

pub fn manifest(build: &str, platform: Platform) -> String {
    format!("builds/{build}/{}.json", platform.as_str())
}

pub fn channel(channel: &str, platform: Platform) -> String {
    format!("channels/{channel}/{}.json", platform.as_str())
}

pub fn launcher_file(platform: Platform, version: &str, name: &str) -> String {
    format!("launcher/{}/{version}/{name}", platform.as_str())
}
