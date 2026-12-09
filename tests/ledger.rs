//! The ledger over six recorded swaps, built in memory. One of them (28ks6t9a, 62.414686 USD through
//! FLASH) sits in a market that moved 11.67% around it, so five count. The expected numbers were worked by hand
//! (PLAN.md); none is computed here.

use std::fs;

use serde_json::{Value, json};
use shortchange::{audit, ledger, tx};

const FIXTURES: [&str; 6] = ["2kyuWhpu", "5qn9rjGa", "28ks6t9a", "xxqZjQeN", "ffSXtqqE", "2M8TSiZ5"];
const FLASH: &str = "FLASHX8DrLbgeR8FcfNV1F5krxYcYMUdBkrP1EPBtxB9";
const B311: &str = "B3111yJCeHBcA1bizdJjUFPALfhAfSRnAbJzGUtnt56A";
const FEE_ACCOUNT: &str = "8Xn4YW9vTrW3MXkLdT2vbxd3ykcpMQK5iy9RuD146H6y";

/// The audit line the sampler would have written: the audit's JSON plus the transaction's programs.
fn record(name: &str) -> Value {
    let path = format!("{}/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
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

fn close(actual: &Value, expected: f64, tolerance: f64, what: &str) {
    let actual = actual.as_f64().unwrap_or_else(|| panic!("{what}: not a number: {actual}"));
    assert!((actual - expected).abs() <= tolerance, "{what}: {actual} vs {expected}");
}

fn router<'a>(out: &'a Value, program: &str) -> &'a Value {
    out["routers"].as_array().unwrap().iter().find(|r| r["program"] == program).unwrap_or_else(|| panic!("no router {program}"))
}

#[test]
fn totals_and_routers() {
    let out = ledger::aggregate(&records(), 1);
    assert_eq!(out["totals"]["swaps"], 5);
    assert_eq!(out["totals"]["wallets"], 3);
    close(&out["totals"]["volume_usd"], 667.157661, 0.0001, "total volume");

    let jupiter = router(&out, "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4");
    assert_eq!(jupiter["name"], "Jupiter v6");
    assert_eq!(jupiter["swaps"], 1);
    close(&jupiter["volume_usd"], 50.210701, 0.0001, "Jupiter volume");

    let flash = router(&out, FLASH);
    assert!(flash["name"].is_null());
    assert_eq!(flash["swaps"], 1);
    assert_eq!(flash["wallets"], 1);
    close(&flash["volume_usd"], 480.436387, 0.0001, "FLASH volume");
    assert_eq!(flash["off_market"], 1);

    let b311 = router(&out, B311);
    assert!(b311["name"].is_null());
    assert_eq!(b311["swaps"], 3);
    assert_eq!(b311["wallets"], 1);
    close(&b311["volume_usd"], 136.510573, 0.0001, "B311 volume");

    // Sorted by swaps.
    let swaps: Vec<u64> = out["routers"].as_array().unwrap().iter().map(|r| r["swaps"].as_u64().unwrap()).collect();
    assert_eq!(swaps, [3, 1, 1]);
}

#[test]
fn fee_accounts_need_enough_wallets() {
    let out = ledger::aggregate(&records(), 1);
    let accounts = out["fee_accounts"].as_array().unwrap();
    let account = accounts.iter().find(|a| a["receiver"] == FEE_ACCOUNT).expect("the fee account");
    // 0.535733 USDC of 108.908019 (0.4919%), 0.061478 of 12.298797 (0.4999%) and, as wrapped SOL,
    // 0.076513 of 15.303757 (0.5000%).
    assert_eq!(account["swaps"], 3);
    assert_eq!(account["wallets"], 1);
    assert!(account["name"].is_null());
    close(&account["total_usd"], 0.673724, 0.0001, "fee account total");
    close(&account["median_share_pct"], 0.4999, 0.001, "fee account median share");

    // 10,000 lamports on a 12.30 USD swap is 0.005% of it: dust, not a cut.
    assert!(!accounts.iter().any(|a| a["receiver"] == "Dmc9WJfdn945wXLfxGSPEseLgybS3sKxVpQi95TgjLPS"));

    assert!(ledger::aggregate(&records(), 2)["fee_accounts"].as_array().unwrap().is_empty());
}

#[test]
fn records_without_a_verdict_on_the_price_do_not_count() {
    let mut records = records();
    records.push(json!({"wallet": "someone", "programs": [FLASH], "costs": null, "verdict": "no_reference"}));
    records.push(json!({"wallet": "someone", "programs": [FLASH], "costs": {"gave_usd": 10.0, "cost_usd": 1.0, "cost_pct": 10.0}, "verdict": "one_sided"}));
    let out = ledger::aggregate(&records, 1);
    assert_eq!(out["totals"]["swaps"], 5);
    assert_eq!(router(&out, FLASH)["swaps"], 1);
}
