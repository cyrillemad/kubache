use anyhow::{Context, Result};
use dist_format::{GateAddr, OwnerKey};
use serde::Deserialize;

pub const OVERRIDE_ENV: &str = "KUBACHE_GATE_OVERRIDE";

#[derive(Debug, Clone)]
pub struct Baked {
    pub gates_url: String,
    pub owner_keys: Vec<OwnerKey>,
    pub gates: Vec<GateAddr>,
}

#[derive(Deserialize)]
struct RawKey {
    id: String,
    key: String,
}

#[derive(Deserialize, Default)]
struct Raw {
    #[serde(default)]
    gates_url: String,
    #[serde(default)]
    owner_keys: Vec<RawKey>,
    #[serde(default)]
    gates: Vec<GateAddr>,
}

impl Baked {
    pub fn load() -> Baked {
        #[cfg(any(debug_assertions, feature = "dev-override"))]
        let env = std::env::var(OVERRIDE_ENV).ok();
        // Release builds without `dev-override` never read the variable.
        #[cfg(not(any(debug_assertions, feature = "dev-override")))]
        let env: Option<String> = None;
        Self::from_sources(include_str!("../baked.toml"), env.as_deref())
    }

    /// Never panics: a broken baked file gives empty settings (warning on stderr).
    pub fn from_sources(toml_text: &str, override_json: Option<&str>) -> Baked {
        let mut baked = match Self::parse(toml_text) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("warning: baked.toml is invalid: {e:#}");
                Baked { gates_url: String::new(), owner_keys: vec![], gates: vec![] }
            }
        };
        let override_json = if cfg!(any(debug_assertions, feature = "dev-override")) {
            override_json
        } else {
            None
        };
        if let Some(json) = override_json {
            match serde_json::from_str::<GateAddr>(json) {
                Ok(g) => baked.gates = vec![g],
                Err(e) => eprintln!("warning: ignoring {OVERRIDE_ENV}: {e}"),
            }
        }
        baked
    }

    pub fn parse(toml_text: &str) -> Result<Baked> {
        let raw: Raw = toml::from_str(toml_text).context("parsing baked.toml")?;
        let owner_keys = raw
            .owner_keys
            .iter()
            .map(|k| {
                OwnerKey::from_base64(&k.id, &k.key)
                    .map_err(|e| anyhow::anyhow!("owner key {:?}: {e}", k.id))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Baked { gates_url: raw.gates_url, owner_keys, gates: raw.gates })
    }
}
