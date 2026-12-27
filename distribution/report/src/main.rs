use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use dist_format::report_token::GateKey;
use kubache_report::api::{AppState, router};
use kubache_report::limit::{Limiter, Limits};
use kubache_report::store::{FILE, Filter, STATUSES, Store};
use kubache_report::{parse_day, printable, printable_block, utc_string};

#[derive(Parser)]
#[command(name = "kubache-report", about = "Kubache's bug report receiver")]
struct Cli {
    /// The data folder: reports.sqlite lives here.
    #[arg(long, default_value = "/var/lib/kubache-report")]
    data: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Receive reports (behind a reverse proxy that holds the TLS).
    Serve {
        /// Where to listen: keep it on localhost.
        #[arg(long, default_value = "127.0.0.1:8090")]
        listen: SocketAddr,
        /// Reports per client address in any hour.
        #[arg(long, default_value_t = Limits::default().per_hour)]
        per_hour: u32,
        /// Reports per client address in a UTC day.
        #[arg(long, default_value_t = Limits::default().per_ip_day)]
        per_ip_day: u32,
        /// Reports from everyone in a UTC day.
        #[arg(long, default_value_t = Limits::default().per_day)]
        per_day: u32,
        /// MiB the database may hold; past it reports are refused until some are deleted.
        #[arg(long, default_value_t = Limits::default().max_storage >> 20)]
        max_storage_mib: u64,
        /// A gate's public key (`kubache-gate report-key`): its testers' tokens are checked, and
        /// limits go by nick. Repeatable, to change keys. Without one no token is looked at.
        #[arg(long = "gate-key")]
        gate_keys: Vec<GateKey>,
        /// Take no report without a token (once every player's launcher sends one).
        #[arg(long, requires = "gate_keys")]
        require_token: bool,
        /// Reports per tester in any hour.
        #[arg(long, default_value_t = Limits::default().nick_per_hour)]
        nick_per_hour: u32,
        /// Reports per tester in a UTC day.
        #[arg(long, default_value_t = Limits::default().nick_per_day)]
        nick_per_day: u32,
        /// With --gate-key: reports without a token per client address in any hour.
        #[arg(long, default_value_t = Limits::default().unsigned_per_hour)]
        unsigned_per_hour: u32,
        /// With --gate-key: reports without a token from everyone in a UTC day.
        #[arg(long, default_value_t = Limits::default().unsigned_per_day)]
        unsigned_per_day: u32,
    },
    /// Refuse a tester's reports at once (their token stays good up to 72 hours).
    Block { nick: String },
    /// Take a tester's reports again.
    Unblock { nick: String },
    /// The blocked testers.
    Blocked,
    /// The newest reports.
    List {
        #[command(flatten)]
        pick: Pick,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Delete reports, with their logs: those ids, or every report the filters pick (both: ids
    /// the filters also pick). Without --yes only says how many.
    Delete {
        ids: Vec<String>,
        #[command(flatten)]
        pick: Pick,
        /// Delete them; without it nothing changes.
        #[arg(long)]
        yes: bool,
    },
    /// One report, with the end of its log.
    Show {
        id: String,
        /// Leave the log out.
        #[arg(long)]
        no_log: bool,
    },
    /// Mark a report new, seen or fixed, with an optional note.
    Status {
        id: String,
        status: String,
        #[arg(long)]
        note: Option<String>,
    },
}

/// Which reports: by day, build, status and address.
#[derive(Args)]
struct Pick {
    /// From this UTC day on (YYYY-MM-DD).
    #[arg(long)]
    since: Option<String>,
    /// Up to and including this UTC day (YYYY-MM-DD).
    #[arg(long)]
    until: Option<String>,
    /// Only this build id.
    #[arg(long)]
    build: Option<String>,
    /// Only this status: new, seen or fixed.
    #[arg(long)]
    status: Option<String>,
    /// Only from this client address.
    #[arg(long)]
    ip: Option<String>,
}

impl Pick {
    fn filter(self, limit: u32) -> Result<Filter> {
        if let Some(s) = &self.status
            && !STATUSES.contains(&s.as_str())
        {
            bail!("unknown status {s:?}: one of {}", STATUSES.join(", "));
        }
        Ok(Filter {
            since: day(&self.since, "since")?,
            until: day(&self.until, "until")?.map(|d| d + 86_400),
            version: self.build,
            status: self.status,
            ip: self.ip,
            limit,
        })
    }
}

fn day(arg: &Option<String>, what: &str) -> Result<Option<i64>> {
    arg.as_deref()
        .map(|d| parse_day(d).with_context(|| format!("--{what} {d:?}: expected YYYY-MM-DD")))
        .transpose()
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.data.join(FILE);
    match cli.command {
        Command::Serve {
            listen,
            per_hour,
            per_ip_day,
            per_day,
            max_storage_mib,
            gate_keys,
            require_token,
            nick_per_hour,
            nick_per_day,
            unsigned_per_hour,
            unsigned_per_day,
        } => {
            std::fs::create_dir_all(&cli.data)
                .with_context(|| format!("creating {}", cli.data.display()))?;
            let store = Store::open(&path)?;
            let state = Arc::new(AppState {
                store: Mutex::new(store),
                limiter: Limiter::default(),
                limits: Limits {
                    per_hour,
                    per_ip_day,
                    per_day,
                    nick_per_hour,
                    nick_per_day,
                    unsigned_per_hour,
                    unsigned_per_day,
                    max_storage: max_storage_mib.saturating_mul(1 << 20),
                },
                gate_keys,
                require_token,
                clock: Arc::new(kubache_report::now),
            });
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind(listen)
                    .await
                    .with_context(|| format!("listening on {listen}"))?;
                eprintln!(
                    "kubache-report: listening on {listen}, data in {}",
                    path.display()
                );
                let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = tokio::signal::ctrl_c().await;
                    })
                    .await?;
                Ok::<_, anyhow::Error>(())
            })?;
        }
        Command::List { pick, limit } => {
            let filter = pick.filter(limit)?;
            let store = Store::open(&path)?;
            println!(
                "{:<24} {:<19} {:<6} {:<16} {:<16} TEXT",
                "ID", "RECEIVED (UTC)", "STATUS", "NICK", "BUILD"
            );
            for r in store.list(&filter)? {
                println!(
                    "{:<24} {:<19} {:<6} {:<16} {:<16} {}",
                    r.id,
                    utc_string(r.received),
                    r.status,
                    // `?`: the name as the sender wrote it, checked by nobody.
                    match &r.verified_nick {
                        Some(nick) => printable(nick, 16),
                        None => format!("{}?", printable(&r.name, 14)),
                    },
                    printable(&r.version, 16),
                    printable(r.happened.trim(), 60)
                );
            }
        }
        Command::Show { id, no_log } => {
            let store = Store::open(&path)?;
            let Some(r) = store.get(&id)? else {
                bail!("no report {}", printable(&id, 40));
            };
            let opt =
                |v: &Option<String>| v.as_deref().map_or("-".to_owned(), |v| printable(v, 200));
            println!("id:        {}", r.id);
            println!("received:  {} UTC", utc_string(r.received));
            println!("status:    {}", r.status);
            println!("note:      {}", opt(&r.note));
            println!("nick:      {} (as sent)", printable(&r.name, 64));
            println!("tester:    {}", opt(&r.verified_nick));
            println!(
                "build:     {} ({})",
                printable(&r.version, 64),
                printable(&r.channel, 64)
            );
            println!("server:    {}", opt(&r.server));
            println!("ip:        {}", r.ip);
            println!("agent:     {}", opt(&r.user_agent));
            println!("language:  {}", opt(&r.accept_language));
            println!("sent at:   {} UTC (player's clock)", utc_string(r.sent_at));
            println!("format:    {}", r.format);
            println!("\n--- text ---\n{}", printable_block(&r.happened));
            println!("\n--- system ---");
            for (k, v) in &r.system {
                println!("{}: {}", printable(k, 200), printable(v, 2000));
            }
            if no_log {
                println!("\n--- log: {} bytes (left out) ---", r.log.len());
            } else {
                println!(
                    "\n--- log: {} bytes ---\n{}",
                    r.log.len(),
                    printable_block(&r.log)
                );
            }
        }
        Command::Delete { ids, pick, yes } => {
            let filter = pick.filter(0)?;
            if ids.is_empty() && !filter.narrows() {
                bail!("name the reports: ids, or --since, --until, --build, --status or --ip");
            }
            let mut store = Store::open(&path)?;
            if yes {
                let n = store.delete(&filter, &ids)?;
                println!("deleted {n} report(s)");
            } else {
                let n = store.count(&filter, &ids)?;
                println!("{n} report(s) match; add --yes to delete them");
            }
        }
        Command::Block { nick } => {
            Store::open(&path)?.block(&nick, kubache_report::now())?;
            println!("{nick}: blocked");
        }
        Command::Unblock { nick } => {
            if !Store::open(&path)?.unblock(&nick)? {
                bail!("{} is not blocked", printable(&nick, 40));
            }
            println!("{nick}: not blocked any more");
        }
        Command::Blocked => {
            for (nick, since) in Store::open(&path)?.blocked()? {
                println!("{:<16} {}", printable(&nick, 16), utc_string(since));
            }
        }
        Command::Status { id, status, note } => {
            let store = Store::open(&path)?;
            if !store.set_status(&id, &status, note.as_deref())? {
                bail!("no report {}", printable(&id, 40));
            }
            println!("{id}: {status}");
        }
    }
    Ok(())
}
