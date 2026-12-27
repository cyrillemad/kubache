use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use dist_format::{GateAddr, OwnerKey, Platform};
use kubache_publish::{
    DEFAULT_KEEP, PublishConfig, S3Store, channel_state, flip, flip_and_prune, keygen, launcher_version, list_builds, prune, publish_build,
    publish_gates, publish_launcher,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kubache-publish", about = "Publish Kubache alpha builds")]
struct Cli {
    /// Config file (default: ~/.kubache/publish.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate an owner signing key; prints the public key (base64).
    Keygen {
        /// Where to write the raw 32-byte seed (must not exist)
        #[arg(long)]
        out: PathBuf,
    },
    /// Pack and upload a build, then upload its signed manifests.
    Build {
        /// Build id
        #[arg(long)]
        build: String,
        /// Tree to publish, as <platform>=<dir>; repeatable (released platforms only:
        /// windows-x64, macos-arm64)
        #[arg(long = "tree", value_name = "PLATFORM=DIR")]
        trees: Vec<String>,
        /// Overwrite a build id that already exists in the store (never the live one)
        #[arg(long)]
        force: bool,
    },
    /// Print the build ids that have manifests in the store, one per line.
    ListBuilds,
    /// Print the channel's live build per released platform (`live <platform> <build|->`), then
    /// its history, live first (`history <build>`). Reads only.
    History {
        #[arg(long)]
        channel: String,
    },
    /// Point a channel at a build (a rollback too: a build still in the store), then delete
    /// every build but the live one and those the channel pointed at just before it.
    Flip {
        #[arg(long)]
        channel: String,
        #[arg(long)]
        build: String,
        /// Builds to keep, the live one included (default: keep_builds in publish.toml, else 3)
        #[arg(long)]
        keep: Option<usize>,
        /// Print what would be deleted; change nothing (no flip, no delete)
        #[arg(long)]
        dry_run: bool,
    },
    /// Publish a launcher version and remove older versions' files.
    Launcher {
        /// Version to publish. Default: the VERSION file package.py writes next to the
        /// files; if both are given they must match.
        #[arg(long)]
        version: Option<String>,
        /// Oldest launcher version still allowed to run
        #[arg(long)]
        min: String,
        /// Launcher binary, as <platform>=<path>; repeatable (all released platforms required: windows-x64, macos-arm64)
        #[arg(long = "file", value_name = "PLATFORM=PATH")]
        files: Vec<String>,
    },
    /// Publish the signed, public list of gate addresses.
    Gates {
        /// Gate as <api host:port>,<game host:port>,<cert sha256 hex>; repeatable
        #[arg(long = "gate", value_name = "API,GAME,CERT_SHA256")]
        gates: Vec<String>,
    },
}

fn parse_platform(p: &str) -> Result<Platform> {
    Platform::ALL
        .into_iter()
        .find(|x| x.as_str() == p)
        .with_context(|| format!("unknown platform {p:?} (windows-x64, linux-x64, macos-arm64)"))
}

fn parse_pair(flag: &str, s: &str) -> Result<(Platform, PathBuf)> {
    let (p, path) =
        s.split_once('=').with_context(|| format!("--{flag} {s:?}: expected <platform>=<path>"))?;
    Ok((parse_platform(p)?, PathBuf::from(path)))
}

fn parse_gate(s: &str) -> Result<GateAddr> {
    let parts: Vec<&str> = s.split(',').collect();
    let [api, game, cert] = parts[..] else {
        bail!("--gate {s:?}: expected <api>,<game>,<cert_sha256>");
    };
    let cert = cert.to_ascii_lowercase();
    if cert.len() != 64 || !cert.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("--gate {s:?}: cert sha256 must be 64 hex characters");
    }
    Ok(GateAddr { api: api.to_string(), game: game.to_string(), cert_sha256: cert })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Keygen { out } = &cli.command {
        let public = keygen(out)?;
        println!("wrote {}", out.display());
        println!("public key (base64): {public}");
        return Ok(());
    }
    let cfg_path = match cli.config {
        Some(p) => p,
        None => PublishConfig::default_path().context("no home directory; pass --config")?,
    };
    match cli.command {
        Command::Keygen { .. } => unreachable!(),
        Command::Build { build, trees, force } => {
            if trees.is_empty() {
                bail!("at least one --tree is required");
            }
            let trees: Vec<_> =
                trees.iter().map(|t| parse_pair("tree", t)).collect::<Result<_>>()?;
            let cfg = PublishConfig::load(&cfg_path)?;
            let signer = cfg.load_signing_key()?;
            let store = S3Store::new(&cfg.s3)?;
            let r = publish_build(&store, &signer, &cfg.key_id, &build, &trees, force)?;
            println!(
                "build {build}: {} packs uploaded, {} reused, {} bytes",
                r.packs_uploaded, r.packs_reused, r.bytes_uploaded
            );
        }
        Command::Flip { channel, build, keep, dry_run } => {
            let cfg = PublishConfig::load(&cfg_path)?;
            let signer = cfg.load_signing_key()?;
            let store = S3Store::new(&cfg.s3)?;
            let keep = keep.or(cfg.keep_builds).unwrap_or(DEFAULT_KEEP);
            if keep == 0 {
                bail!("--keep must be at least 1 (the live build)");
            }
            if dry_run {
                let report = flip_and_prune(&store, &signer, &cfg.key_id, &channel, &build, Some(keep), true)?;
                println!("dry run: channel {channel} not flipped; would keep {}; would delete:", report.kept_builds.join(", "));
                for k in &report.deleted {
                    println!("  {k}");
                }
                println!("{} would be deleted, {} packs kept", report.deleted.len(), report.kept_packs);
            } else {
                flip(&store, &signer, &cfg.key_id, &channel, &build)?;
                println!("channel {channel} -> build {build} (released platforms)");
                let owners = [OwnerKey { id: cfg.key_id.clone(), key: signer.verifying_key() }];
                let report = prune(&store, &owners, &channel, &build, keep, false)?;
                for k in &report.deleted {
                    println!("deleted {k}");
                }
                println!(
                    "{} deleted, {} packs kept; builds in the store: {}",
                    report.deleted.len(),
                    report.kept_packs,
                    report.kept_builds.join(", ")
                );
            }
        }
        Command::ListBuilds => {
            let cfg = PublishConfig::load(&cfg_path)?;
            let store = S3Store::new(&cfg.s3)?;
            for id in list_builds(&store)? {
                println!("{id}");
            }
        }
        Command::History { channel } => {
            let cfg = PublishConfig::load(&cfg_path)?;
            let signer = cfg.load_signing_key()?;
            let store = S3Store::new(&cfg.s3)?;
            let owners = [OwnerKey { id: cfg.key_id.clone(), key: signer.verifying_key() }];
            let state = channel_state(&store, &owners, &channel)?;
            for (p, build) in &state.live {
                println!("live {} {}", p.as_str(), build.as_deref().unwrap_or("-"));
            }
            for b in &state.history {
                println!("history {b}");
            }
        }
        Command::Launcher { version, min, files } => {
            if files.is_empty() {
                bail!("--file <platform>=<path> is required for all released platforms (windows-x64, macos-arm64)");
            }
            let files: Vec<_> =
                files.iter().map(|t| parse_pair("file", t)).collect::<Result<_>>()?;
            let version = launcher_version(version.as_deref(), &files)?;
            let cfg = PublishConfig::load(&cfg_path)?;
            let signer = cfg.load_signing_key()?;
            let store = S3Store::new(&cfg.s3)?;
            publish_launcher(&store, &signer, &cfg.key_id, &version, &min, &files)?;
            println!("launcher {version} (min {min}) published");
        }
        Command::Gates { gates } => {
            if gates.is_empty() {
                bail!("at least one --gate is required");
            }
            let gates: Vec<_> = gates.iter().map(|g| parse_gate(g)).collect::<Result<_>>()?;
            let cfg = PublishConfig::load(&cfg_path)?;
            let signer = cfg.load_signing_key()?;
            let store = S3Store::new(&cfg.s3)?;
            publish_gates(&store, &signer, &cfg.key_id, &gates)?;
            println!("published {} gate(s) to public/gates.json", gates.len());
        }
    }
    Ok(())
}
