//! What the site's JSON routes are built from, over the six recorded swaps. No network. The expected
//! numbers were worked by hand (PLAN.md); none is computed here.

use std::fs;

use serde_json::{Value, json};
use shortchange::{audit, claim, ledger, serve, tx};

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
    // The floor is the after side here: its cost in USD, 14.385511 (PLAN.md), not 3.0464% of the before total.
    let floor_usd = fill["floor_usd"].as_f64().unwrap();
    assert!((floor_usd - 14.385511).abs() <= 0.001, "floor_usd: {floor_usd}");
    assert_eq!(fill["router"]["program"], FLASH);
    assert_eq!(fill["router"]["name"], "Axiom");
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

/// The evidence text for the 2026-12-01 CASH swap. Every figure in it was worked outside the code
/// (PLAN.md); the times are the candles' starts, 60 seconds before and after the swap minute 12:59 UTC.
#[test]
fn claim_text_for_a_fill_far_off_the_market() {
    let expected = "\
Swap qiJibTZrP7RMcYN3ps4ba4ArZ252H1ENnr92ou9MseKZtciobrPJNsgaPf3UFNjGDmWuCFznZzymmxeDfoEjMeo
2026-12-01 12:59:30 UTC. Wallet 51MEa8HzKmtzratAZFmw7C5pQU1kzckfX6zxHY4QH1VG. Router: Jupiter v6.

Went in
- 30,127.624793 of token CASHx9KJUStyftLFWGvEVf59SGeG9sh5FfcnZMVPCASH, worth $30,154.01
- Network fee, $0.62
- Side payment, 2.077336809 SOL to 9yj3zvLS3fDMqi1F8zhkaWfq8TZpZWHe6cz1Sgt7djXf, $153.77
Total $30,308.40

Came back
- 244.392565808 SOL, worth $18,090.88
- 242.315228999 SOL of it went on to FtVq2huUhU33TNmEbmEQb4kwDEfZeU9tFvBgk7mwWnBx in the same transaction.
Total $18,090.88

Short by $12,217.52, 40.31% of what went in, at the market price in the minute before the swap.
Short by $10,819.73, 37.49%, at the market price in the minute after it.
On both sides of the swap it came back at least 37.49% under the market.

Reference prices: closes of Coingecko onchain minute candles.
- CASHx9KJUStyftLFWGvEVf59SGeG9sh5FfcnZMVPCASH: $1.00087570 at 12:58 UTC, $0.95282492 at 13:00 UTC
- SOL: $74.02384719 at 12:58 UTC, $73.81807750 at 13:00 UTC
USDC and USDT are taken at $1.00.

Transaction: https://solscan.io/tx/qiJibTZrP7RMcYN3ps4ba4ArZ252H1ENnr92ou9MseKZtciobrPJNsgaPf3UFNjGDmWuCFznZzymmxeDfoEjMeo
Data by Coingecko API.
";
    assert_eq!(claim::text(&record("qiJibTZr")).as_deref(), Some(expected));
    // A fill in line with the market has no claim.
    assert_eq!(claim::text(&record("2kyuWhpu")), None);
}

/// A swap as one line of a tool answer: who, what, the verdict and the cost, without the evidence.
#[test]
fn swap_line_keeps_the_verdict_and_cost_only() {
    let line = serve::swap_line(&record("2M8TSiZ5"));
    assert!(line["signature"].as_str().unwrap().starts_with("2M8TSiZ5"));
    assert_eq!(line["verdict"], "off_market");
    assert!((line["gave_usd"].as_f64().unwrap() - 480.436387).abs() <= 0.0001);
    assert!((line["cost_usd"].as_f64().unwrap() - 21.403227).abs() <= 0.0001);
    assert!((line["cost_pct"].as_f64().unwrap() - 4.4550).abs() <= 0.0001);
    assert!((line["floor_pct"].as_f64().unwrap() - 3.0464).abs() <= 0.0001);
    assert_eq!(line["router"]["program"], FLASH);
    assert!(line["gave"].is_array() && line["got"].is_array());
    assert!(line.get("references").is_none() && line.get("programs").is_none());
}

#[test]
fn signature_check() {
    assert!(serve::valid_signature("qiJibTZrP7RMcYN3ps4ba4ArZ252H1ENnr92ou9MseKZtciobrPJNsgaPf3UFNjGDmWuCFznZzymmxeDfoEjMeo"));
    assert!(serve::valid_signature(load("2kyuWhpu")["signature"].as_str().unwrap()));
    assert!(!serve::valid_signature("51MEa8HzKmtzratAZFmw7C5pQU1kzckfX6zxHY4QH1VG"), "an address is too short");
    assert!(!serve::valid_signature(&"2".repeat(89)));
    assert!(!serve::valid_signature(&format!("{}0", "2".repeat(87))));
    assert!(!serve::valid_signature(""));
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
