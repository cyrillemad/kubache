//! How many reports are taken: per sender in any hour and in a UTC day, from everyone in a UTC day
//! (a bound on disk use however many send), and how much the database may hold. A sender is a
//! tester (a checked token's nick) or, without a token, a client address; once tokens are checked,
//! reports without one also share a small quota, so they cannot crowd out the testers'. Counts are kept in memory: a restart forgets them.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Reports per address in any hour.
    pub per_hour: u32,
    /// Reports per address in a UTC day.
    pub per_ip_day: u32,
    /// Reports from everyone in a UTC day.
    pub per_day: u32,
    /// Reports per tester in any hour.
    pub nick_per_hour: u32,
    /// Reports per tester in a UTC day.
    pub nick_per_day: u32,
    /// Reports without a token per address in any hour, when tokens are checked.
    pub unsigned_per_hour: u32,
    /// Reports without a token from everyone in a UTC day, when tokens are checked.
    pub unsigned_per_day: u32,
    /// Bytes of database pages in use past which no report is kept.
    pub max_storage: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            per_hour: 10,
            per_ip_day: 30,
            per_day: 1000,
            nick_per_hour: 10,
            nick_per_day: 50,
            unsigned_per_hour: 3,
            unsigned_per_day: 50,
            max_storage: 2 << 30,
        }
    }
}

/// Who sent a report, for the limits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Sender {
    /// An address, while this receiver checks no tokens.
    Address(IpAddr),
    /// An address that sent no token to a receiver that checks them.
    Unsigned(IpAddr),
    /// A tester: a checked token's nick.
    Tester(String),
}

#[derive(Default)]
struct State {
    by_sender: HashMap<Sender, VecDeque<i64>>,
    day: i64,
    day_count: u32,
    unsigned_count: u32,
    day_by_sender: HashMap<Sender, u32>,
    full_said: Option<i64>,
}

#[derive(Default)]
pub struct Limiter {
    state: Mutex<State>,
}

impl Limiter {
    /// Takes one report from `who` at `now` (Unix seconds), or says in how many seconds one may
    /// be sent again.
    pub fn take(&self, limits: Limits, who: Sender, now: i64) -> Result<(), u64> {
        let unsigned = matches!(who, Sender::Unsigned(_));
        let (per_hour, per_sender_day) = match who {
            Sender::Address(_) => (limits.per_hour, limits.per_ip_day),
            Sender::Unsigned(_) => (limits.unsigned_per_hour, limits.per_ip_day),
            Sender::Tester(_) => (limits.nick_per_hour, limits.nick_per_day),
        };
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let day = now.div_euclid(86_400);
        let next_day = ((day + 1) * 86_400 - now).max(1) as u64;
        if st.day != day {
            st.day = day;
            st.day_count = 0;
            st.unsigned_count = 0;
            st.day_by_sender.clear();
        }
        if st.day_count >= limits.per_day
            || (unsigned && st.unsigned_count >= limits.unsigned_per_day)
        {
            return Err(next_day);
        }
        if st
            .day_by_sender
            .get(&who)
            .is_some_and(|n| *n >= per_sender_day)
        {
            return Err(next_day);
        }
        // Forget senders quiet for an hour: memory stays bounded by an hour's senders (and the
        // day's count by the day's taken reports).
        st.by_sender
            .retain(|_, times| times.back().is_some_and(|t| now - t < 3600));
        let times = st.by_sender.entry(who.clone()).or_default();
        while times.front().is_some_and(|t| now - t >= 3600) {
            times.pop_front();
        }
        if times.len() >= per_hour as usize {
            let oldest = times.front().copied().unwrap_or(now);
            return Err((oldest + 3600 - now).max(1) as u64);
        }
        times.push_back(now);
        *st.day_by_sender.entry(who).or_default() += 1;
        st.unsigned_count += u32::from(unsigned);
        st.day_count += 1;
        Ok(())
    }

    /// `true` when a full database should be written to the log now: at most once an hour, so a
    /// flood against a full receiver does not fill the journal instead.
    pub fn say_full(&self, now: i64) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.full_said.is_some_and(|t| now - t < 3600) {
            return false;
        }
        st.full_said = Some(now);
        true
    }
}
