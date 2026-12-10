//! Server-side limits on handing out gateway tokens. The gateway protocol has only `authorize-client`: tokens
//! carry no user, never expire on the gateway, and nothing reports when a connection ends, so open connections
//! can't be counted here. What can be bounded is issuance: a rate per caller, and per connection limit a number
//! of tokens counted as outstanding for [`LEASE`] after they're issued, which stops stockpiling them.
//! Kept in memory: each server process counts on its own.
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Tokens a caller may ask for per [`RATE_WINDOW`], whatever its limit.
pub const RATE_MAX: usize = 20;
pub const RATE_WINDOW: Duration = Duration::from_secs(60);
/// How long an issued token counts against the caller's connection limit. The bridge uses a token within a
/// second, so this only has to cover that; longer would block reconnecting after a drop.
pub const LEASE: Duration = Duration::from_secs(60);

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
    /// `limit` tokens already issued within [`LEASE`].
    Limit { limit: u32, retry_after: Duration },
}

impl Refusal {
    pub fn retry_after(&self) -> Duration {
        match self {
            Refusal::Rate { retry_after } | Refusal::Limit { retry_after, .. } => *retry_after,
        }
    }

    pub fn message(&self) -> String {
        let secs = self.retry_after().as_secs().max(1);
        match self {
            Refusal::Rate { .. } => format!("Too many connection requests. Try again in {secs} s."),
            Refusal::Limit { limit: 0, .. } => "Your account can't open connections.".to_owned(),
            Refusal::Limit { limit, .. } => format!(
                "Connection limit reached: {limit} connection{} opened in the last minute. Try again in {secs} s.",
                if *limit == 1 { " was" } else { "s were" }
            ),
        }
    }
}

/// A reserved slot; hand it back with [`Limits::release`] if no token was issued after all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease(Instant);

#[derive(Default)]
struct Entry {
    attempts: VecDeque<Instant>,
    leases: VecDeque<Instant>,
}

pub struct Limits {
    entries: Mutex<HashMap<Caller, Entry>>,
    rate_max: usize,
    rate_window: Duration,
    lease: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::new(RATE_MAX, RATE_WINDOW, LEASE)
    }
}

fn expire(times: &mut VecDeque<Instant>, now: Instant, ttl: Duration) {
    while times.front().is_some_and(|t| now.saturating_duration_since(*t) >= ttl) {
        times.pop_front();
    }
}

impl Limits {
    pub fn new(rate_max: usize, rate_window: Duration, lease: Duration) -> Self {
        Limits { entries: Mutex::default(), rate_max, rate_window, lease }
    }

    /// Counts a request from `caller` and reserves one of its `limit` slots (`None`: unlimited).
    pub fn admit(&self, caller: Caller, limit: Option<u32>, now: Instant) -> Result<Lease, Refusal> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() > 4096 {
            entries.retain(|_, e| {
                e.attempts.back().is_some_and(|t| now.saturating_duration_since(*t) < self.rate_window)
                    || e.leases.back().is_some_and(|t| now.saturating_duration_since(*t) < self.lease)
            });
        }
        let entry = entries.entry(caller).or_default();
        expire(&mut entry.attempts, now, self.rate_window);
        expire(&mut entry.leases, now, self.lease);
        if entry.attempts.len() >= self.rate_max {
            let oldest = entry.attempts.front().copied().unwrap_or(now);
            return Err(Refusal::Rate { retry_after: (oldest + self.rate_window).saturating_duration_since(now) });
        }
        entry.attempts.push_back(now);
        if let Some(limit) = limit
            && entry.leases.len() >= limit as usize
        {
            let oldest = entry.leases.front().copied().unwrap_or(now);
            return Err(Refusal::Limit { limit, retry_after: (oldest + self.lease).saturating_duration_since(now) });
        }
        entry.leases.push_back(now);
        Ok(Lease(now))
    }

    /// Gives a slot back: no gateway took the token.
    pub fn release(&self, caller: Caller, lease: Lease) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get_mut(&caller)
            && let Some(i) = entry.leases.iter().position(|t| *t == lease.0)
        {
            entry.leases.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_limit_counts_recent_tokens() {
        let limits = Limits::default();
        let (alice, bob) = (Caller::User(1), Caller::User(2));
        let t0 = Instant::now();
        assert!(limits.admit(alice, Some(2), t0).is_ok());
        let second = limits.admit(alice, Some(2), t0 + Duration::from_secs(10)).unwrap();
        let refused = limits.admit(alice, Some(2), t0 + Duration::from_secs(20)).unwrap_err();
        assert_eq!(refused, Refusal::Limit { limit: 2, retry_after: Duration::from_secs(40) });
        assert!(refused.message().contains("2 connections were"));
        // Others aren't affected, and an unlimited caller only meets the rate
        assert!(limits.admit(bob, Some(2), t0).is_ok());
        assert!(limits.admit(bob, None, t0).is_ok());
        // A token no gateway took gives its slot back
        limits.release(alice, second);
        assert!(limits.admit(alice, Some(2), t0 + Duration::from_secs(21)).is_ok());
        // Slots come back once the lease runs out
        assert!(limits.admit(alice, Some(2), t0 + Duration::from_secs(30)).is_err());
        assert!(limits.admit(alice, Some(2), t0 + LEASE).is_ok());
        assert_eq!(limits.admit(alice, Some(0), t0).unwrap_err().message(), "Your account can't open connections.");
    }

    #[test]
    fn rate_applies_to_everyone() {
        let limits = Limits::new(3, Duration::from_secs(60), Duration::from_secs(1));
        let ip = Caller::Anonymous("192.0.2.1".parse().unwrap());
        let t0 = Instant::now();
        for i in 0..3 {
            assert!(limits.admit(ip, None, t0 + Duration::from_secs(i)).is_ok());
        }
        let refused = limits.admit(ip, None, t0 + Duration::from_secs(5)).unwrap_err();
        assert_eq!(refused, Refusal::Rate { retry_after: Duration::from_secs(55) });
        // Refused requests don't count, so the window frees up on time
        assert!(limits.admit(ip, None, t0 + Duration::from_secs(60)).is_ok());
        assert!(limits.admit(Caller::Anonymous("192.0.2.2".parse().unwrap()), None, t0).is_ok());
    }
}
