//! The guards on what the server spends: a daily cap on calls to a paid API, and a limit on audits
//! per client address.

use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

use shortchange::guard::{Daily, Limiter, admitted, client_of};

const DAY: i64 = 86_400;

#[test]
fn the_daily_budget_stops_at_its_limit_and_starts_again_the_next_utc_day() {
    let budget = Daily::new(3);
    let noon = 20_000 * DAY + 43_200;
    assert!(budget.take(noon) && budget.take(noon + 1) && budget.take(noon + 2));
    assert!(!budget.take(noon + 3));
    assert!(!budget.take(20_000 * DAY + DAY - 1), "23:59:59 of the same day");
    assert_eq!(budget.used(noon), 3, "a refused call is not counted");
    assert!(budget.take(20_001 * DAY), "00:00:00 of the next day");
    assert_eq!(budget.used(20_001 * DAY), 1);
}

#[test]
fn the_limiter_counts_per_address_inside_a_window() {
    let mut limiter = Limiter::new(2, Duration::from_secs(600));
    let t0 = Instant::now();
    assert!(limiter.allow("a", t0));
    assert!(limiter.allow("a", t0 + Duration::from_secs(1)));
    assert!(!limiter.allow("a", t0 + Duration::from_secs(2)));
    assert!(limiter.allow("b", t0 + Duration::from_secs(2)), "another address has its own count");
    assert!(!limiter.allow("a", t0 + Duration::from_secs(599)));
    assert!(limiter.allow("a", t0 + Duration::from_secs(600)), "the first call has left the window");
    assert!(!limiter.allow("a", t0 + Duration::from_secs(600)), "the second has not");
}

#[test]
fn the_client_is_the_peer_unless_a_local_proxy_passed_it_on() {
    let ip = |s: &str| Some(s.parse::<IpAddr>().unwrap());
    // Reached directly: the header is the client's own claim and is ignored.
    assert_eq!(client_of(None, ip("203.0.113.9"), Some("198.51.100.1")), "203.0.113.9");
    assert_eq!(client_of(None, ip("203.0.113.9"), None), "203.0.113.9");
    // Behind a proxy on this machine: the last address is the one the proxy saw.
    assert_eq!(client_of(None, ip("127.0.0.1"), Some("198.51.100.1")), "198.51.100.1");
    assert_eq!(client_of(None, ip("::1"), Some("10.9.9.9, 198.51.100.7")), "198.51.100.7");
    // No header, or one that is not an address: the peer.
    assert_eq!(client_of(None, ip("127.0.0.1"), None), "127.0.0.1");
    assert_eq!(client_of(None, ip("127.0.0.1"), Some("not an address")), "127.0.0.1");
    assert_eq!(client_of(None, None, None), "unknown");
    // A front that proved itself with the origin key names the caller, whatever the peer is.
    assert_eq!(client_of(Some("198.51.100.44"), ip("203.0.113.9"), Some("10.0.0.1")), "198.51.100.44");
    assert_eq!(client_of(Some(""), ip("203.0.113.9"), None), "203.0.113.9", "an empty name falls back to the peer");
    assert_eq!(client_of(Some("not an address"), ip("203.0.113.9"), None), "203.0.113.9");
}

#[test]
fn with_an_origin_key_set_only_the_front_that_holds_it_gets_in() {
    assert!(admitted(None, None), "no key set: everyone");
    assert!(admitted(None, Some("anything")));
    assert!(admitted(Some("s3cret-key"), Some("s3cret-key")));
    assert!(!admitted(Some("s3cret-key"), None));
    assert!(!admitted(Some("s3cret-key"), Some("")));
    assert!(!admitted(Some("s3cret-key"), Some("s3cret-kez")));
    assert!(!admitted(Some("s3cret-key"), Some("s3cret-key ")));
}
