use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use dist_format::tester_key;
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub nick: String,
    pub created: i64,
    pub revoked: Option<i64>,
    pub last_seen: Option<i64>,
}

pub struct KeyStore {
    conn: Connection,
}

/// Player-name rule: 3-16 characters of `[A-Za-z0-9_]`.
pub fn validate_nick(nick: &str) -> Result<()> {
    let ok = (3..=16).contains(&nick.len())
        && nick.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok {
        bail!("invalid nick {nick:?}: need 3-16 characters of [A-Za-z0-9_]");
    }
    Ok(())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn row_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<KeyRow> {
    Ok(KeyRow {
        nick: r.get(0)?,
        created: r.get(1)?,
        revoked: r.get(2)?,
        last_seen: r.get(3)?,
    })
}

const COLS: &str = "nick, created, revoked, last_seen";

impl KeyStore {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS keys(
                nick TEXT PRIMARY KEY COLLATE NOCASE,
                key_sha256 BLOB NOT NULL UNIQUE,
                created INTEGER NOT NULL,
                revoked INTEGER,
                last_seen INTEGER
            );",
        )?;
        Ok(Self { conn })
    }

    /// Creates a key for `nick`. The plaintext key is returned once and never stored.
    pub fn add(&self, nick: &str) -> Result<String> {
        validate_nick(nick)?;
        let key = tester_key::generate();
        let normalized = tester_key::normalize(&key).map_err(|e| anyhow!("{e}"))?;
        let hash = tester_key::hash(&normalized);
        match self.conn.execute(
            "INSERT INTO keys(nick, key_sha256, created) VALUES (?1, ?2, ?3)",
            params![nick, &hash[..], now()],
        ) {
            Ok(_) => Ok(key),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::ConstraintViolation => {
                bail!("nick {nick} already has a key")
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn revoke(&self, nick: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE keys SET revoked = ?2 WHERE nick = ?1 AND revoked IS NULL",
            params![nick, now()],
        )?;
        if n == 0 {
            let exists: Option<i64> = self
                .conn
                .query_row("SELECT 1 FROM keys WHERE nick = ?1", [nick], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                bail!("no such nick: {nick}");
            }
        }
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<KeyRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM keys ORDER BY nick COLLATE NOCASE"))?;
        let rows = st.query_map([], row_from)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Returns the row for a key hash, revoked or not; callers check `revoked`.
    pub fn lookup(&self, hash: &[u8; 32]) -> Result<Option<KeyRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM keys WHERE key_sha256 = ?1"),
                [&hash[..]],
                row_from,
            )
            .optional()?)
    }

    /// Row for a nick (case-insensitive), revoked or not.
    pub fn by_nick(&self, nick: &str) -> Result<Option<KeyRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {COLS} FROM keys WHERE nick = ?1"), [nick], row_from)
            .optional()?)
    }

    pub fn touch(&self, nick: &str, now: i64) -> Result<()> {
        self.conn
            .execute("UPDATE keys SET last_seen = ?2 WHERE nick = ?1", params![nick, now])?;
        Ok(())
    }

    /// Nicks revoked at or after `since` (unix seconds).
    pub fn revoked_since(&self, since: i64) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT nick FROM keys WHERE revoked IS NOT NULL AND revoked >= ?1 ORDER BY nick")?;
        let rows = st.query_map([since], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }
}
