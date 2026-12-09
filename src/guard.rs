//! Guards on what the server spends: a daily cap on calls to a paid API that fails closed, and a
//! limit on audits per client address.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::SystemTime,
    time::{Duration, Instant},
};

/// A count of calls per UTC day, refused once the limit is reached.
pub struct Daily {
    limit: AtomicU32,
    used: Mutex<(i64, u32)>,
}

impl Daily {
    pub const fn new(limit: u32) -> Self {
        Daily { limit: AtomicU32::new(limit), used: Mutex::new((0, 0)) }
    }

    /// The server sets its cap at start; the one-off commands run without one.
    pub fn set_limit(&self, limit: u32) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    /// Counts one call at Unix time `now`, or refuses it when the day's limit is used up.
    pub fn take(&self, now: i64) -> bool {
        let mut used = self.used.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if used.0 != now.div_euclid(86_400) {
            *used = (now.div_euclid(86_400), 0);
        }
        if used.1 >= self.limit.load(Ordering::Relaxed) {
            return false;
        }
        used.1 += 1;
        true
    }

    /// Calls counted on the UTC day of `now`.
    pub fn used(&self, now: i64) -> u32 {
        let used = self.used.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if used.0 == now.div_euclid(86_400) { used.1 } else { 0 }
    }
}

/// Unix time now, in seconds.
pub fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// At most `most` calls per address inside `window`.
pub struct Limiter {
    most: usize,
    window: Duration,
    seen: HashMap<String, Vec<Instant>>,
}

impl Limiter {
    pub fn new(most: usize, window: Duration) -> Self {
        Limiter { most, window, seen: HashMap::new() }
    }

    pub fn allow(&mut self, who: &str, now: Instant) -> bool {
        let inside = |at: &Instant| now.saturating_duration_since(*at) < self.window;
        // Addresses with nothing left in the window are dropped, so the map cannot grow without end.
        self.seen.retain(|_, calls| {
            calls.retain(inside);
            !calls.is_empty()
        });
        let calls = self.seen.entry(who.to_string()).or_default();
        if calls.len() >= self.most {
            return false;
        }
        calls.push(now);
        true
    }
}

/// Whether a request may be served. With an origin key set, only a front that presents the same
/// key gets in; the comparison takes the same time wherever the two differ.
pub fn admitted(key: Option<&str>, presented: Option<&str>) -> bool {
    let Some(key) = key else { return true };
    let presented = presented.unwrap_or("");
    key.len() == presented.len() && key.bytes().zip(presented.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// The address a request is counted under: the one a front that holds the origin key named
/// (`named`, passed only when the key matched), else the peer, or, when the peer is a proxy on this
/// machine, the last address in its `X-Forwarded-For` (the one the proxy itself saw).
pub fn client_of(named: Option<&str>, peer: Option<IpAddr>, forwarded: Option<&str>) -> String {
    if let Some(caller) = named.and_then(|n| n.trim().parse::<IpAddr>().ok()) {
        return caller.to_string();
    }
    let Some(peer) = peer else { return "unknown".to_string() };
    if peer.is_loopback()
        && let Some(seen) = forwarded.and_then(|f| f.rsplit(',').next()).and_then(|a| a.trim().parse::<IpAddr>().ok())
    {
        return seen.to_string();
    }
    peer.to_string()
}
