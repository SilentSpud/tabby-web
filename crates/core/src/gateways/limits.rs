//! Server-side limits on connections through the shared gateways. The browser never sees a gateway token: it gets
//! a relay ticket, and its connection runs through this server (`GET /api/1/gateways/connect`), which holds a
//! [`Slot`] for as long as the connection is open. So the connection limit counts open connections, and a
//! request rate per caller bounds how fast they're asked for.
//! Kept in memory: each server process counts on its own.
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Connections a caller may ask for per [`RATE_WINDOW`], whatever its limit.
pub const RATE_MAX: usize = 20;
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Caller {
    User(i64),
    /// Only when `CONNECTION_GATEWAY_REQUIRE_LOGIN` is off.
    Anonymous(IpAddr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// More than [`RATE_MAX`] requests in [`RATE_WINDOW`].
    Rate { retry_after: Duration },
    /// `limit` connections already open (or about to be).
    Limit { limit: u32 },
}

impl Refusal {
    /// When asking again can succeed; `None` when that depends on closing a connection.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Refusal::Rate { retry_after } => Some(*retry_after),
            Refusal::Limit { .. } => None,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Refusal::Rate { retry_after } => {
                format!("Too many connection requests. Try again in {} s.", retry_after.as_secs().max(1))
            }
            Refusal::Limit { limit: 0 } => "Your account can't open connections.".to_owned(),
            Refusal::Limit { limit } => format!(
                "Connection limit reached: {limit} connection{} already open. Close one to open another.",
                if *limit == 1 { " is" } else { "s are" }
            ),
        }
    }
}

#[derive(Default)]
struct Entry {
    attempts: VecDeque<Instant>,
    open: u32,
}

impl Entry {
    fn idle(&self, now: Instant, window: Duration) -> bool {
        self.open == 0 && self.attempts.back().is_none_or(|t| now.saturating_duration_since(*t) >= window)
    }
}

pub struct Limits {
    entries: Mutex<HashMap<Caller, Entry>>,
    rate_max: usize,
    rate_window: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::new(RATE_MAX, RATE_WINDOW)
    }
}

/// One of a caller's open connections. Dropping it, when the connection ends or its ticket expires, frees it.
pub struct Slot {
    limits: Arc<Limits>,
    caller: Caller,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").field("caller", &self.caller).finish()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut entries = self.limits.lock();
        if let Some(entry) = entries.get_mut(&self.caller) {
            entry.open = entry.open.saturating_sub(1);
        }
    }
}

impl Limits {
    pub fn new(rate_max: usize, rate_window: Duration) -> Self {
        Limits { entries: Mutex::default(), rate_max, rate_window }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Caller, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts a request from `caller` and takes one of its `limit` slots (`None`: unlimited).
    pub fn admit(self: &Arc<Self>, caller: Caller, limit: Option<u32>, now: Instant) -> Result<Slot, Refusal> {
        let mut entries = self.lock();
        if entries.len() > 4096 {
            entries.retain(|_, e| !e.idle(now, self.rate_window));
        }
        let entry = entries.entry(caller).or_default();
        while entry.attempts.front().is_some_and(|t| now.saturating_duration_since(*t) >= self.rate_window) {
            entry.attempts.pop_front();
        }
        if entry.attempts.len() >= self.rate_max {
            let oldest = entry.attempts.front().copied().unwrap_or(now);
            return Err(Refusal::Rate { retry_after: (oldest + self.rate_window).saturating_duration_since(now) });
        }
        entry.attempts.push_back(now);
        if let Some(limit) = limit
            && entry.open >= limit
        {
            return Err(Refusal::Limit { limit });
        }
        entry.open += 1;
        Ok(Slot { limits: self.clone(), caller })
    }

    /// Connections `caller` holds open.
    pub fn open(&self, caller: Caller) -> u32 {
        self.lock().get(&caller).map_or(0, |e| e.open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_limit_counts_open_connections() {
        let limits = Arc::new(Limits::default());
        let (alice, bob) = (Caller::User(1), Caller::User(2));
        let t0 = Instant::now();
        let first = limits.admit(alice, Some(2), t0).unwrap();
        let second = limits.admit(alice, Some(2), t0).unwrap();
        let refused = limits.admit(alice, Some(2), t0 + Duration::from_secs(3600)).unwrap_err();
        assert_eq!(refused, Refusal::Limit { limit: 2 });
        assert_eq!(refused.retry_after(), None);
        assert!(refused.message().contains("2 connections are already open"), "{}", refused.message());
        assert_eq!(limits.open(alice), 2);
        // Others aren't affected, and an unlimited caller only meets the rate
        let _b = limits.admit(bob, Some(2), t0).unwrap();
        let _b2 = limits.admit(bob, None, t0).unwrap();
        // A closed connection gives its slot back, however long it was open
        drop(second);
        let third = limits.admit(alice, Some(2), t0 + Duration::from_secs(3601)).unwrap();
        assert!(limits.admit(alice, Some(2), t0 + Duration::from_secs(3602)).is_err());
        drop((first, third));
        assert_eq!(limits.open(alice), 0);
        assert_eq!(limits.admit(alice, Some(0), t0).unwrap_err().message(), "Your account can't open connections.");
    }

    #[test]
    fn rate_applies_to_everyone() {
        let limits = Arc::new(Limits::new(3, Duration::from_secs(60)));
        let ip = Caller::Anonymous("192.0.2.1".parse().unwrap());
        let t0 = Instant::now();
        for i in 0..3 {
            drop(limits.admit(ip, None, t0 + Duration::from_secs(i)).unwrap());
        }
        let refused = limits.admit(ip, None, t0 + Duration::from_secs(5)).unwrap_err();
        assert_eq!(refused, Refusal::Rate { retry_after: Duration::from_secs(55) });
        assert_eq!(refused.retry_after(), Some(Duration::from_secs(55)));
        // Refused requests don't count, so the window frees up on time
        assert!(limits.admit(ip, None, t0 + Duration::from_secs(60)).is_ok());
        assert!(limits.admit(Caller::Anonymous("192.0.2.2".parse().unwrap()), None, t0).is_ok());
    }

    #[test]
    fn idle_callers_are_forgotten_but_open_ones_kept() {
        let limits = Arc::new(Limits::default());
        let t0 = Instant::now();
        let held = limits.admit(Caller::User(0), Some(1), t0).unwrap();
        for i in 1..=4097 {
            drop(limits.admit(Caller::User(i), None, t0).unwrap());
        }
        let later = t0 + RATE_WINDOW;
        drop(limits.admit(Caller::User(-1), None, later).unwrap());
        assert!(limits.lock().len() <= 3);
        assert_eq!(limits.admit(Caller::User(0), Some(1), later).unwrap_err(), Refusal::Limit { limit: 1 });
        drop(held);
    }
}
