//! Relay tickets: what the browser gets in place of a gateway token. A ticket names a gateway that already accepted
//! a token from this server, and holds the caller's [`Slot`] until the relay takes it or it expires.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand::Rng;

use super::Chosen;
use super::limits::Slot;

/// How long a ticket waits for its WebSocket. The bridge connects at once, so this only covers a slow network.
pub const TICKET_TTL: Duration = Duration::from_secs(30);

/// What the relay needs to open the connection, and the slot it keeps until the connection closes.
#[derive(Debug)]
pub struct Ticket {
    pub chosen: Chosen,
    pub slot: Slot,
    issued: Instant,
}

#[derive(Default)]
pub struct Tickets(Mutex<HashMap<String, Ticket>>);

impl Tickets {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Ticket>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops expired tickets, which frees their slots. Run before counting a caller's open connections.
    pub fn sweep(&self, now: Instant) {
        let expired: Vec<Ticket> = {
            let mut map = self.lock();
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, t)| now.saturating_duration_since(t.issued) >= TICKET_TTL)
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        // Slots take the limits' lock as they drop: not while holding this one
        drop(expired);
    }

    pub fn issue(&self, chosen: Chosen, slot: Slot, now: Instant) -> String {
        let id = hex::encode(rand::rng().random::<[u8; 32]>());
        self.lock().insert(id.clone(), Ticket { chosen, slot, issued: now });
        id
    }

    /// Takes the ticket out: each one opens one connection.
    pub fn take(&self, id: &str, now: Instant) -> Option<Ticket> {
        let ticket = self.lock().remove(id)?;
        (now.saturating_duration_since(ticket.issued) < TICKET_TTL).then_some(ticket)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::entities::gateway;
    use crate::gateways::limits::{Caller, Limits};

    fn chosen() -> Chosen {
        let gateway = gateway::Model { id: 1, host: "gw".into(), port: 1, admin_port: 2, enabled: true, secure: true };
        Chosen { gateway, auth_token: "t".into() }
    }

    #[test]
    fn tickets_are_used_once_and_expire() {
        let limits = Arc::new(Limits::default());
        let tickets = Tickets::default();
        let caller = Caller::User(1);
        let t0 = Instant::now();
        let a = tickets.issue(chosen(), limits.admit(caller, Some(2), t0).unwrap(), t0);
        let b = tickets.issue(chosen(), limits.admit(caller, Some(2), t0).unwrap(), t0);
        assert_ne!(a, b);
        assert_eq!(limits.open(caller), 2);
        let taken = tickets.take(&a, t0 + Duration::from_secs(1)).unwrap();
        assert_eq!(taken.chosen.auth_token, "t");
        assert!(tickets.take(&a, t0).is_none(), "a ticket opens one connection");
        // The taken ticket's slot stays held by whoever holds the ticket; the unused one expires
        tickets.sweep(t0 + TICKET_TTL);
        assert_eq!(limits.open(caller), 1);
        assert!(tickets.take(&b, t0).is_none());
        drop(taken);
        assert_eq!(limits.open(caller), 0);
        // A late ticket isn't honoured even before a sweep
        let c = tickets.issue(chosen(), limits.admit(caller, None, t0).unwrap(), t0);
        assert!(tickets.take(&c, t0 + TICKET_TTL).is_none());
        assert!(tickets.take("nope", t0).is_none());
    }
}
