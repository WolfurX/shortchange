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
    let effect = match fixture.get("rpc_transaction") {
        Some(rpc) => tx::relayed(&fixture["transaction"], &tx::signers(rpc)).unwrap(),
        None => tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).unwrap(),
    };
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

    // Names come from labels.json, each checked against a source that shows the address (README).
    let flash = router(&out, FLASH);
    assert_eq!(flash["name"], "Axiom");
    assert_eq!(flash["kind"], "program");
    assert_eq!(flash["swaps"], 1);
    assert_eq!(flash["wallets"], 1);
    close(&flash["volume_usd"], 480.436387, 0.0001, "FLASH volume");
    assert_eq!(flash["off_market"], 1);

    let b311 = router(&out, B311);
    assert_eq!(b311["name"], "Binance Wallet");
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

/// A swap sent by a relayer with a name is the app's, whichever router the app sent it through:
/// `3Xvo78UZ` went through the OKX router, sent by FOMO's fee payer. A relayer without a name leaves
/// the swap with its program: `2YRR4tv5` ran the pump.fun app's program.
#[test]
fn a_named_relayer_is_the_app() {
    let records = [record("3Xvo78UZ"), record("2YRR4tv5")];
    let out = ledger::aggregate(&records, 1);
    let rows = out["routers"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let fomo = router(&out, "AgmLJBMDCqWynYnQiPCuj9ewsNNsBJXyzoUhD9LJzN51");
    assert_eq!(fomo["name"], "FOMO");
    assert_eq!(fomo["kind"], "relayer");
    assert_eq!(fomo["swaps"], 1);
    close(&fomo["volume_usd"], 16.0, 0.0001, "FOMO volume");
    let pump = router(&out, "6Vo3245eszAb5wuqEMw8mGdbfRUdKbHhDHP5LcaGuTAB");
    assert_eq!(pump["name"], "pump.fun app");
    assert_eq!(pump["kind"], "program");
    close(&pump["volume_usd"], 25.648606, 0.0001, "pump.fun app volume");

    assert_eq!(ledger::router_of(&records[0])["name"], "FOMO");
    // The fee accounts carry their names too.
    let fees = out["fee_accounts"].as_array().unwrap();
    assert_eq!(fees.iter().find(|a| a["receiver"] == "R4rNJHaffSUotNmqSKNEfDcJE8A7zJUkaoM5Jkd7cYX").unwrap()["name"], "FOMO");
    assert_eq!(fees.iter().find(|a| a["receiver"] == "KfHbT5Jrr5SV3CDkQVCLiSNWyVv5DmuVaCzbAHrzMFQ").unwrap()["name"], "pump.fun app");
}

/// Lighthouse only asserts on balances; it routes nothing, so it never names a swap.
#[test]
fn an_assertion_program_is_not_a_router() {
    let record = json!({"wallet": "w", "verdict": "in_line", "costs": {"gave_usd": 1.0, "cost_usd": 0.0, "cost_pct": 0.0},
        "programs": ["L2TExMFKdjpN9kozasaurPirfHy9P8sbXoAN1qA3S95", "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4"]});
    assert_eq!(ledger::router_of(&record)["name"], "Jupiter v6");
}

/// The sampler appends while the site reads. A last line cut short by an append in progress (no
/// newline yet) is left out; a broken line anywhere else is an error.
#[test]
fn a_line_still_being_written_is_left_out() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join("partial.jsonl");
    std::fs::write(&path, "{\"a\":1}\n{\"a\":2}\n{\"a\":").unwrap();
    assert_eq!(ledger::read(&path).unwrap(), vec![json!({"a": 1}), json!({"a": 2})]);

    std::fs::write(&path, "{\"a\":1}\n{\"a\":\n{\"a\":3}\n").unwrap();
    assert!(ledger::read(&path).unwrap_err().contains("line 2"));

    std::fs::write(&path, "{\"a\":1}\n{\"a\":\n").unwrap();
    assert!(ledger::read(&path).is_err());
}

/// The site reads the ledger with `read_slim`, which keeps only what the ledger page needs so the
/// file can grow. Everything computed from it must equal the same thing computed from the whole records.
#[test]
fn the_slim_read_gives_the_same_ledger() {
    let mut all: Vec<Value> = FIXTURES.iter().chain(&["3Xvo78UZ", "2YRR4tv5"]).map(|n| record(n)).collect();
    all.push(json!({"signature": "s1", "wallet": "w1", "timestamp": 1796000000, "skipped": "not_the_senders_swap", "pool": "p"}));
    all.push(json!({"signature": "s2", "wallet": "w2", "timestamp": 1796900000, "verdict": "no_reference", "programs": [FLASH]}));
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("slim.jsonl");
    fs::write(&path, all.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();

    let (whole, slim) = (ledger::read(&path).unwrap(), ledger::read_slim(&path).unwrap());
    assert_eq!(whole, all);
    assert_eq!(slim.len(), whole.len());
    assert_eq!(ledger::aggregate(&slim, 1), ledger::aggregate(&whole, 1));
    assert_eq!(ledger::sample(&slim), ledger::sample(&whole));
    assert_eq!(ledger::worst(&slim, 20), ledger::worst(&whole, 20));
    assert!(!ledger::worst(&whole, 20).is_empty());
    // A record that is not far off the market drops its evidence.
    let in_line = slim.iter().find(|r| r["verdict"] == "in_line").unwrap();
    assert!(in_line.get("references").is_none());
}
