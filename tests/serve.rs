//! What the site's JSON routes are built from, over the six recorded swaps. No network. The expected
//! numbers were worked by hand (PLAN.md); none is computed here.

use std::fs;

use serde_json::{Value, json};
use shortchange::{audit, ledger, serve, tx};

const FIXTURES: [&str; 6] = ["2kyuWhpu", "5qn9rjGa", "28ks6t9a", "xxqZjQeN", "ffSXtqqE", "2M8TSiZ5"];
const FLASH: &str = "FLASHX8DrLbgeR8FcfNV1F5krxYcYMUdBkrP1EPBtxB9";

fn load(name: &str) -> Value {
    let path = format!("{}/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// The audit line the sampler would have written: the audit's JSON plus the transaction's programs.
fn record(name: &str) -> Value {
    let fixture = load(name);
    let effect = tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).unwrap();
    let tokens = &fixture["coingecko_minute_candles"];
    let sol = audit::candles(&fixture["sol_reference"]["candles"]);
    let mut json = audit::audit(&effect, |mint| audit::candles(&tokens[mint]), &sol).to_json();
    let mut programs: Vec<&str> = Vec::new();
    for p in fixture["transaction"]["instructions"].as_array().unwrap().iter().filter_map(|i| i["programId"].as_str()) {
        if !programs.contains(&p) {
            programs.push(p);
        }
    }
    json["programs"] = json!(programs);
    json
}

fn records() -> Vec<Value> {
    FIXTURES.iter().map(|n| record(n)).collect()
}

#[test]
fn worst_list_holds_the_one_off_market_fill() {
    let worst = ledger::worst(&records(), 20);
    assert_eq!(worst.len(), 1);
    let fill = &worst[0];
    assert!(fill["signature"].as_str().unwrap().starts_with("2M8TSiZ5"));
    // 3.0464% of 480.436387.
    let floor_usd = fill["floor_usd"].as_f64().unwrap();
    assert!((floor_usd - 14.6360).abs() <= 0.001, "floor_usd: {floor_usd}");
    assert_eq!(fill["router"]["program"], FLASH);
    assert!(fill["router"]["name"].is_null());
    // The whole record rides along.
    assert_eq!(fill["verdict"], "off_market");
    assert!(fill["costs"]["gave_usd"].is_number());

    assert!(ledger::worst(&records(), 0).is_empty());
}

#[test]
fn sample_block_counts_the_lines() {
    let mut records = records();
    records.push(json!({"signature": "s", "wallet": "w", "pool": "p", "skipped": "not_the_senders_swap", "sampled_at": 1}));
    records.push(json!({"wallet": "someone", "timestamp": 1_796_000_000, "costs": null, "verdict": "no_reference"}));
    // A counted swap that a relayer sent, and one a relayer sent that is not counted.
    records.push(json!({"wallet": "owner", "relayer": "sender", "timestamp": 1_796_000_100, "verdict": "in_line"}));
    records.push(json!({"wallet": "owner", "relayer": "sender", "timestamp": 1_796_000_100, "verdict": "one_sided"}));
    let sample = ledger::sample(&records);
    assert_eq!(sample["lines"], 10);
    assert_eq!(sample["counted"], 6);
    assert_eq!(sample["relayed"], 1);
    assert_eq!(sample["unsteady_market"], 1);
    assert_eq!(sample["skipped"], 1);
    assert_eq!(sample["no_reference"], 1);
    assert_eq!(sample["first_swap_ts"], 1_796_000_000);
    assert_eq!(sample["last_swap_ts"], records.iter().filter_map(|r| r["timestamp"].as_i64()).max().unwrap());

    let empty = ledger::sample(&[]);
    assert_eq!(empty["lines"], 0);
    assert!(empty["first_swap_ts"].is_null());
}

/// Coingecko lists a wallet's trades by sender, so swaps a relayer sent for the wallet are read from
/// the wallet's own history: those another account sent, inside the window, not already listed.
#[test]
fn relayed_swaps_come_from_the_wallets_history() {
    let fixture = load("2YRR4tv5");
    let history = [fixture["transaction"].clone(), load("2kyuWhpu")["transaction"].clone()];
    let sender = fixture["wallet"].as_str().unwrap();
    let owner = "EFdZKp6TLdqxeiq8fS2ACo4k5RKT58TnUjJd2E4WLGWp";
    let signature = fixture["signature"].as_str().unwrap().to_string();
    // The swap happened at 1796699396.
    let found = serve::relayed_swaps(&history, owner, 1_796_699_000, &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].signature, signature);
    assert_eq!(found[0].relayer.as_deref(), Some(sender));

    assert!(serve::relayed_swaps(&history, sender, 1_796_699_000, &[]).is_empty(), "the relayer has no swap in it");
    assert!(serve::relayed_swaps(&history, owner, 1_796_699_397, &[]).is_empty(), "before the window");
    assert!(serve::relayed_swaps(&history, owner, 1_796_699_000, &[signature]).is_empty(), "already listed");
    // A swap the wallet sent itself is Coingecko's to list, not the history's.
    let own = load("2kyuWhpu");
    assert!(serve::relayed_swaps(&history, own["wallet"].as_str().unwrap(), 0, &[]).is_empty());
}

#[test]
fn address_check() {
    for name in FIXTURES {
        let fixture = load(name);
        let wallet = fixture["wallet"].as_str().unwrap();
        assert!(serve::valid_address(wallet), "{wallet}");
    }
    assert!(serve::valid_address("11111111111111111111111111111111"));

    assert!(!serve::valid_address("abc"));
    assert!(!serve::valid_address(""));
    // 45 characters.
    assert!(!serve::valid_address(&"2".repeat(45)));
    assert!(!serve::valid_address(&"2".repeat(31)));
    for bad in ['0', 'O', 'I', 'l'] {
        let address = format!("{}{bad}", "2".repeat(35));
        assert!(!serve::valid_address(&address), "{address}");
    }
    assert!(!serve::valid_address("EwLgb3NDzdsoEA4zGnCTQz5c5A2PRUwhASwQvH9QNxu3?x=1"));
    assert!(!serve::valid_address("EwLgb3NDzdsoEA4zGnCTQz5c5A2PRUwhASwQvH9QNx/3"));
}
