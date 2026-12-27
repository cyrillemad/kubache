//! The reports, in one SQLite database (`<data>/reports.sqlite`): a row per report, its log in a
//! table of its own so listing never reads it, the schema's version in `user_version`, WAL.
//! Every query is parameterised.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::Serialize;

/// The database's file name under the data folder.
pub const FILE: &str = "reports.sqlite";

/// The schema, one step per version: step `n` takes `user_version` from `n` to `n + 1`.
const MIGRATIONS: &[&str] = &[
    // 1: reports and their logs.
    "CREATE TABLE reports(
        id TEXT PRIMARY KEY,
        received INTEGER NOT NULL,
        format INTEGER NOT NULL,
        ip TEXT NOT NULL,
        user_agent TEXT,
        accept_language TEXT,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        channel TEXT NOT NULL,
        server TEXT,
        sent_at INTEGER NOT NULL,
        os TEXT,
        gpu TEXT,
        happened TEXT NOT NULL,
        system TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'seen', 'fixed')),
        note TEXT
    );
    CREATE INDEX reports_received ON reports(received);
    CREATE INDEX reports_version ON reports(version);
    CREATE TABLE report_logs(
        id TEXT PRIMARY KEY REFERENCES reports(id) ON DELETE CASCADE,
        log TEXT NOT NULL
    );",
    // 2: the checked token's nick, and testers whose reports are refused.
    "ALTER TABLE reports ADD COLUMN verified_nick TEXT;
    CREATE TABLE blocked(
        nick TEXT PRIMARY KEY COLLATE NOCASE,
        since INTEGER NOT NULL
    );",
];

/// The schema version this build writes.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// Where a report stands with us.
pub const STATUSES: [&str; 3] = ["new", "seen", "fixed"];

/// One report as kept: what the game sent, what the connection said, and our triage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stored {
    pub id: String,
    /// Unix seconds, our clock.
    pub received: i64,
    pub format: u32,
    /// The client's address: the socket's, or the proxy's `X-Forwarded-For`.
    pub ip: String,
    pub user_agent: Option<String>,
    pub accept_language: Option<String>,
    /// The tester's nick from the token the gate signed; `name` is whatever the sender wrote.
    pub verified_nick: Option<String>,
    pub name: String,
    pub version: String,
    pub channel: String,
    pub server: Option<String>,
    /// Unix seconds, the player's clock.
    pub sent_at: i64,
    /// `Operating System` from `system`, for the list.
    pub os: Option<String>,
    /// `Graphics Adapter` from `system`, for the list.
    pub gpu: Option<String>,
    pub happened: String,
    pub system: Vec<(String, String)>,
    pub status: String,
    pub note: Option<String>,
    /// The end of the game's log; empty in a list.
    pub log: String,
}

/// What `list` shows and `delete` takes: by received time, build, status and address (newest
/// first for `list`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// From this time on (Unix seconds), inclusive.
    pub since: Option<i64>,
    /// Before this time (Unix seconds), exclusive.
    pub until: Option<i64>,
    pub version: Option<String>,
    pub status: Option<String>,
    /// The client address, as kept.
    pub ip: Option<String>,
    /// Most reports `list` gives (`delete` takes every match).
    pub limit: u32,
}

impl Filter {
    /// `WHERE ...` for this filter and, when `ids` is not empty, those ids only.
    fn clause(&self, ids: &[String]) -> (String, Vec<rusqlite::types::Value>) {
        let mut sql = String::from(" WHERE 1 = 1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let mut add = |cond: &str, value: rusqlite::types::Value| {
            sql.push_str(cond);
            args.push(value);
        };
        if let Some(since) = self.since {
            add(" AND received >= ?", since.into());
        }
        if let Some(until) = self.until {
            add(" AND received < ?", until.into());
        }
        if let Some(version) = &self.version {
            add(" AND version = ?", version.clone().into());
        }
        if let Some(status) = &self.status {
            add(" AND status = ?", status.clone().into());
        }
        if let Some(ip) = &self.ip {
            add(" AND ip = ?", ip.clone().into());
        }
        if !ids.is_empty() {
            sql.push_str(" AND id IN (");
            sql.push_str(&vec!["?"; ids.len()].join(", "));
            sql.push(')');
            args.extend(ids.iter().map(|id| id.clone().into()));
        }
        (sql, args)
    }

    /// Whether the filter picks anything less than every report.
    pub fn narrows(&self) -> bool {
        self.since.is_some()
            || self.until.is_some()
            || self.version.is_some()
            || self.status.is_some()
            || self.ip.is_some()
    }
}

pub struct Store {
    conn: Connection,
}

const COLS: &str = "id, received, format, ip, user_agent, accept_language, name, version, channel, \
                    server, sent_at, os, gpu, happened, system, status, note, \
                    verified_nick";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    let system: String = r.get(14)?;
    Ok(Stored {
        id: r.get(0)?,
        received: r.get(1)?,
        format: r.get(2)?,
        ip: r.get(3)?,
        user_agent: r.get(4)?,
        accept_language: r.get(5)?,
        name: r.get(6)?,
        version: r.get(7)?,
        channel: r.get(8)?,
        server: r.get(9)?,
        sent_at: r.get(10)?,
        os: r.get(11)?,
        gpu: r.get(12)?,
        happened: r.get(13)?,
        system: serde_json::from_str(&system).unwrap_or_default(),
        status: r.get(15)?,
        note: r.get(16)?,
        verified_nick: r.get(17)?,
        log: String::new(),
    })
}

impl Store {
    /// Opens (or creates) the database and brings its schema up to [`SCHEMA_VERSION`]. A
    /// database from a newer build is refused rather than written with an older schema.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // WAL: `list` from the command line while the service writes.
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let have: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if have > SCHEMA_VERSION {
            bail!(
                "the database's schema is version {have}, newer than this build's {SCHEMA_VERSION}"
            );
        }
        for (step, sql) in MIGRATIONS.iter().enumerate().skip(have as usize) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            // `user_version` takes no parameter; the number is ours.
            tx.execute_batch(&format!("PRAGMA user_version = {}", step + 1))?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The schema version of the open database.
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    /// The journal mode (`wal`).
    pub fn journal_mode(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    /// Keeps a report and its log.
    pub fn insert(&mut self, r: &Stored) -> Result<()> {
        let system = serde_json::to_string(&r.system)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            &format!(
                "INSERT INTO reports({COLS}) VALUES \
                 (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
            ),
            params![
                r.id,
                r.received,
                r.format,
                r.ip,
                r.user_agent,
                r.accept_language,
                r.name,
                r.version,
                r.channel,
                r.server,
                r.sent_at,
                r.os,
                r.gpu,
                r.happened,
                system,
                r.status,
                r.note,
                r.verified_nick
            ],
        )?;
        tx.execute(
            "INSERT INTO report_logs(id, log) VALUES (?1, ?2)",
            params![r.id, r.log],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The reports `filter` takes, newest first, without their logs.
    pub fn list(&self, filter: &Filter) -> Result<Vec<Stored>> {
        let (clause, mut args) = filter.clause(&[]);
        let mut sql = format!("SELECT {COLS} FROM reports{clause}");
        sql.push_str(" ORDER BY received DESC, id DESC LIMIT ?");
        args.push(i64::from(filter.limit).into());
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params_from_iter(args), row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// How many reports `filter` (and `ids`, when not empty) picks.
    pub fn count(&self, filter: &Filter, ids: &[String]) -> Result<u64> {
        let (clause, args) = filter.clause(ids);
        let sql = format!("SELECT COUNT(*) FROM reports{clause}");
        Ok(self
            .conn
            .query_row(&sql, params_from_iter(args), |r| r.get(0))?)
    }

    /// Deletes the reports `filter` (and `ids`, when not empty) picks, with their logs; returns
    /// how many. The space they held counts as free for [`used_bytes`](Self::used_bytes) at once.
    pub fn delete(&mut self, filter: &Filter, ids: &[String]) -> Result<u64> {
        let (clause, args) = filter.clause(ids);
        let tx = self.conn.transaction()?;
        // The logs go with their reports (`ON DELETE CASCADE`).
        let n = tx.execute(
            &format!("DELETE FROM reports{clause}"),
            params_from_iter(args),
        )?;
        tx.commit()?;
        Ok(n as u64)
    }

    /// Bytes of database pages in use: the file without its free pages (the WAL not counted).
    pub fn used_bytes(&self) -> Result<u64> {
        let pragma = |name: &str| -> Result<u64> {
            let v: i64 = self
                .conn
                .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))?;
            Ok(v.max(0) as u64)
        };
        let pages = pragma("page_count")?.saturating_sub(pragma("freelist_count")?);
        Ok(pages * pragma("page_size")?)
    }

    /// One report with its log; `None` when there is none with this id.
    pub fn get(&self, id: &str) -> Result<Option<Stored>> {
        let found = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM reports WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?;
        let Some(mut report) = found else {
            return Ok(None);
        };
        report.log = self
            .conn
            .query_row("SELECT log FROM report_logs WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or_default();
        Ok(Some(report))
    }

    /// Sets a report's status (one of [`STATUSES`]) and, when given, its note. `false` when
    /// there is no such report.
    pub fn set_status(&self, id: &str, status: &str, note: Option<&str>) -> Result<bool> {
        if !STATUSES.contains(&status) {
            bail!("unknown status {status:?}: one of {}", STATUSES.join(", "));
        }
        let n = match note {
            Some(note) => self.conn.execute(
                "UPDATE reports SET status = ?2, note = ?3 WHERE id = ?1",
                params![id, status, note],
            )?,
            None => self.conn.execute(
                "UPDATE reports SET status = ?2 WHERE id = ?1",
                params![id, status],
            )?,
        };
        Ok(n > 0)
    }

    /// Refuses a tester's reports from now on; their token stays good until it expires.
    pub fn block(&self, nick: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO blocked(nick, since) VALUES (?1, ?2)",
            params![nick, now],
        )?;
        Ok(())
    }

    /// Takes a tester's reports again; `false` when they were not blocked.
    pub fn unblock(&self, nick: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM blocked WHERE nick = ?1", [nick])?
            > 0)
    }

    pub fn is_blocked(&self, nick: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM blocked WHERE nick = ?1")?
            .exists([nick])?)
    }

    /// Blocked nicks and since when (Unix seconds).
    pub fn blocked(&self) -> Result<Vec<(String, i64)>> {
        let mut st = self
            .conn
            .prepare("SELECT nick, since FROM blocked ORDER BY nick")?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
