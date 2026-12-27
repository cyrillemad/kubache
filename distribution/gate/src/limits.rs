//! Connection limits shared by both listeners: a per-IP cap on concurrent connections and
//! rate-limited log lines for connections dropped at the door.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Counts the open connections of each peer IP and refuses more than `cap` at once, so one
/// host cannot take every slot of a listener.
#[derive(Clone)]
pub struct PerIp {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    cap: usize,
}

/// One open connection of an IP; released on drop.
pub struct IpPermit {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
}

impl PerIp {
    pub fn new(cap: usize) -> Self {
        PerIp { open: Arc::default(), cap }
    }

    pub fn try_acquire(&self, ip: IpAddr) -> Option<IpPermit> {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let n = open.entry(ip).or_insert(0);
        if *n >= self.cap {
            return None;
        }
        *n += 1;
        Some(IpPermit { open: self.open.clone(), ip })
    }
}

impl Drop for IpPermit {
    fn drop(&mut self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = open.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

/// At most one log line per `every` for connections dropped at the door; the line counts
/// what was not logged meanwhile. A flood of refused sockets cannot flood the journal.
pub struct DropLog {
    listener: &'static str,
    every: Duration,
    state: Mutex<(Option<Instant>, u64)>,
}

impl DropLog {
    pub fn new(listener: &'static str) -> Self {
        DropLog { listener, every: Duration::from_secs(10), state: Mutex::new((None, 0)) }
    }

    pub fn dropped(&self, ip: IpAddr, why: &str) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if s.0.is_some_and(|last| now.duration_since(last) < self.every) {
            s.1 += 1;
            return;
        }
        let more = match s.1 {
            0 => String::new(),
            n => format!(" ({n} more dropped since the last line)"),
        };
        eprintln!("gate: {} connection from {ip} dropped: {why}{more}", self.listener);
        *s = (Some(now), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_ip_cap_and_release() {
        let p = PerIp::new(2);
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        let b: IpAddr = "10.0.0.2".parse().unwrap();
        let x = p.try_acquire(a).unwrap();
        let _y = p.try_acquire(a).unwrap();
        assert!(p.try_acquire(a).is_none());
        assert!(p.try_acquire(b).is_some(), "other hosts are not affected");
        drop(x);
        assert!(p.try_acquire(a).is_some());
    }

    #[test]
    fn released_ips_are_forgotten() {
        let p = PerIp::new(1);
        let a: IpAddr = "10.0.0.1".parse().unwrap();
        drop(p.try_acquire(a).unwrap());
        assert!(p.open.lock().unwrap().is_empty());
    }

    #[test]
    fn drop_log_counts_suppressed_lines() {
        let l = DropLog::new("test");
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        l.dropped(ip, "full");
        l.dropped(ip, "full");
        l.dropped(ip, "full");
        assert_eq!(l.state.lock().unwrap().1, 2);
    }
}
