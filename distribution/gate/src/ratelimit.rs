//! Per-IP exponential backoff for failed key/ticket checks.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

/// Upper bound of the block time, seconds.
const MAX_BLOCK_SECS: u64 = 60;
/// Entries untouched for this long are forgotten (bounds memory).
const FORGET_AFTER_SECS: i64 = 3600;

struct Entry {
    fails: u32,
    blocked_until: i64,
    last_fail: i64,
}

/// After the n-th consecutive failure an IP is blocked for `min(2^(n-1), 60)` seconds.
/// Shareable across tasks (`&self`, internal mutex).
#[derive(Default)]
pub struct RateLimiter {
    map: Mutex<HashMap<IpAddr, Entry>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Ok(())` if the IP may try, else `Err(retry_after_secs)` (at least 1).
    pub fn check(&self, ip: IpAddr, now: i64) -> Result<(), u64> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(&ip) {
            Some(e) if e.blocked_until > now => Err((e.blocked_until - now) as u64),
            _ => Ok(()),
        }
    }

    pub fn fail(&self, ip: IpAddr, now: i64) {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, e| now - e.last_fail < FORGET_AFTER_SECS);
        let e = map.entry(ip).or_insert(Entry { fails: 0, blocked_until: 0, last_fail: now });
        e.fails = e.fails.saturating_add(1);
        let block = 1u64.checked_shl(e.fails - 1).unwrap_or(u64::MAX).min(MAX_BLOCK_SECS);
        e.blocked_until = now + block as i64;
        e.last_fail = now;
    }

    pub fn success(&self, ip: IpAddr) {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).remove(&ip);
    }
}
