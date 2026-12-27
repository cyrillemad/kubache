use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};
use kubache_gate::config::{GateConfig, KeysConfig};
use kubache_gate::source::{S3Reader, system_clock};
use kubache_gate::startup::{ApiLimits, Deps, REVOKE_POLL, open_keys, start};
use kubache_gate::tls::{load_or_create_identity, load_or_create_report_key};

#[derive(Parser)]
#[command(name = "kubache-gate", version)]
struct Cli {
    /// Path to gate.toml
    #[arg(long, global = true, default_value = "gate.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the HTTP API and the game entry until Ctrl-C / SIGTERM
    Run,
    /// Print the sha256 of the TLS certificate (for gates.json and baked.toml)
    CertFingerprint,
    /// Print the public key of the bug report tokens (for kubache-report --gate-key)
    ReportKey,
    /// Manage tester keys
    Key {
        #[command(subcommand)]
        action: KeyCmd,
    },
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Create a key for a nick; printed once
    Add { nick: String },
    /// Revoke the key of a nick
    Revoke { nick: String },
    /// List keys (without secrets)
    List,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run => return run(&cli.config),
        Command::CertFingerprint => {
            let cfg = KeysConfig::load(&cli.config)?;
            println!("{}", load_or_create_identity(&cfg.data_dir)?.cert_sha256);
        }
        Command::ReportKey => {
            let cfg = KeysConfig::load(&cli.config)?;
            let secret = load_or_create_report_key(&cfg.data_dir)?;
            println!("{}", dist_format::report_token::TokenSigner::new(secret).public_base64());
        }
        Command::Key { action } => {
            let cfg = KeysConfig::load(&cli.config)?;
            let store = open_keys(&cfg.data_dir)?;
            match action {
                KeyCmd::Add { nick } => println!("{}", store.add(&nick)?),
                KeyCmd::Revoke { nick } => {
                    store.revoke(&nick)?;
                    eprintln!("revoked {nick}");
                }
                KeyCmd::List => {
                    println!("{:<16} {:<12} {:<12} {:<12}", "NICK", "CREATED", "REVOKED", "LAST_SEEN");
                    for r in store.list()? {
                        let f = |v: Option<i64>| v.map_or("-".to_string(), |x| x.to_string());
                        println!(
                            "{:<16} {:<12} {:<12} {:<12}",
                            r.nick,
                            r.created,
                            f(r.revoked),
                            f(r.last_seen)
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn run(config: &std::path::Path) -> Result<()> {
    let cfg = GateConfig::load(config)?;
    let reader = Arc::new(S3Reader::new(&cfg.s3)?);
    let deps = Deps { reader, clock: system_clock(), revoke_poll: REVOKE_POLL, limits: ApiLimits::default() };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let mut running = start(cfg, deps).await?;
        eprintln!("gate: api listening on {}", running.api_addr);
        eprintln!("gate: game entry listening on {}", running.game_addr);
        eprintln!("gate: certificate sha256 {}", running.cert_sha256);
        let failed = tokio::select! {
            _ = shutdown_signal() => false,
            _ = running.failed() => true,
        };
        if failed {
            anyhow::bail!("a listener stopped unexpectedly");
        }
        eprintln!("gate: stopping");
        running.shutdown().await;
        Ok(())
    })
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
