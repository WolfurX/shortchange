//! The three recorded swaps, audited offline. The expected numbers were worked by hand (PLAN.md);
//! none is computed here.

use std::fs;

use serde_json::Value;
use shortchange::{
    audit::{self, Audit, Candle},
    tx::{self, Effect, SOL},
};

fn load(name: &str) -> Value {
    let path = format!("{}/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn run(name: &str) -> (Effect, Audit) {
    let fixture = load(name);
    let wallet = fixture["wallet"].as_str().unwrap();
    let effect = tx::effect(&fixture["transaction"], wallet).expect("the wallet's swap");
    let tokens = &fixture["coingecko_minute_candles"];
    let sol = audit::candles(&fixture["sol_reference"]["candles"]);
    let audit = audit::audit(&effect, |mint| audit::candles(&tokens[mint]), &sol);
    (effect, audit)
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!((actual - expected).abs() <= 0.0001, "{what}: {actual} vs {expected}");
}

/// gave, network fee, tips, side payments, got, cost_usd, cost_pct
fn check(name: &str, expected: [f64; 7]) -> (Effect, Audit) {
    let (effect, audit) = run(name);
    let c = audit.costs.as_ref().expect("a verdict");
    close(c.gave_usd, expected[0], "gave");
    close(c.network_fee_usd, expected[1], "network fee");
    close(c.tips_usd, expected[2], "tips");
    close(c.side_payments_usd, expected[3], "side payments");
    close(c.got_usd, expected[4], "got");
    close(c.cost_usd, expected[5], "cost_usd");
    close(c.cost_pct, expected[6], "cost_pct");
    (effect, audit)
}

#[test]
fn usdc_for_token_with_fee_only() {
    let (effect, audit) = check("2kyuWhpu", [50.210701, 0.010701, 0.0, 0.0, 50.354506, -0.143805, -0.2864]);
    assert!(effect.tips.is_empty() && effect.side_payments.is_empty());
    // The swap minute starts at 1796658900; the reference candle opened a minute before.
    assert_eq!(audit.age_s, Some(60));
}

#[test]
fn sol_for_token_with_tip() {
    let (effect, _) = check("5qn9rjGa", [15.303757, 0.000906, 0.000257, 0.0, 15.082510, 0.221247, 1.4457]);
    assert_eq!(effect.tips.len(), 1);
    assert_eq!(effect.tips[0].lamports, 4_200);
    assert!(effect.side_payments.is_empty());
}

#[test]
fn sol_for_token_with_side_payments() {
    let (effect, _) = check("28ks6t9a", [62.414686, 0.003149, 0.0, 0.689201, 62.523288, -0.108602, -0.1740]);
    assert_eq!(effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_054_493, 10_000_000]);
    assert!(effect.tips.is_empty());
    // Two of the wallet's own new token accounts took rent (the token received, and a token it only
    // passed through): the wallet gets that back on closing them, so it is not a cost.
    assert_eq!(effect.rent_locked.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_513_840, 1_559_560]);
    close(effect.gave[0].amount, 0.99, "swap input");
}

/// SOL wrapped into the wallet's own temporary token account is the swap input, not a payment.
#[test]
fn wrapped_sol_for_token_with_fee_account() {
    let (effect, _) = check("xxqZjQeN", [12.298797, 0.002585, 0.0, 0.062093, 12.234588, 0.064208, 0.5221]);
    assert_eq!(effect.gave.len(), 1);
    assert_eq!(effect.gave[0].mint, SOL);
    close(effect.gave[0].amount, 0.199, "swap input");
    assert_eq!(effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>(), [10_000, 1_000_000]);
    assert_eq!(effect.rent_locked.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_513_840]);
    assert!(effect.token_side_payments.is_empty());
}

/// A fee taken out of the proceeds in the token received is a side payment, and the proceeds count gross.
#[test]
fn token_for_usdc_with_fee_in_usdc() {
    let (effect, audit) = check("ffSXtqqE", [108.908019, 0.025268, 0.0, 0.594003, 107.146641, 1.761378, 1.6173]);
    assert_eq!(effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>(), [985_203]);
    assert_eq!(effect.rent_locked.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_488_440]);
    assert_eq!(effect.token_side_payments.len(), 1);
    assert!(effect.token_side_payments[0].receiver.starts_with("8Xn4YW9v"));
    close(effect.token_side_payments[0].amount, 0.535733, "fee in USDC");
    close(effect.got[0].amount, 107.146641, "gross proceeds");
    assert_eq!(audit.age_s, Some(120));
}

/// A sale whose SOL arrives wrapped in the wallet's own account and is unwrapped to it: the SOL is
/// the proceeds, and the 1% the wallet then pays a fee account is a side payment.
#[test]
fn token_for_wrapped_sol_with_one_percent_fee() {
    let (effect, _) = check("2M8TSiZ5", [480.436387, 0.005217, 0.0, 4.703794, 459.033160, 21.403227, 4.4550]);
    assert_eq!(effect.got.len(), 1);
    assert_eq!(effect.got[0].mint, SOL);
    close(effect.got[0].amount, 7.754996641, "proceeds");
    assert_eq!(effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_916_862, 77_549_966]);
    assert!(effect.rent_locked.is_empty());
}

#[test]
fn stale_or_missing_reference_gives_no_verdict() {
    let fixture = load("5qn9rjGa");
    let effect = tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).unwrap();
    let tokens = &fixture["coingecko_minute_candles"];
    let sol = audit::candles(&fixture["sol_reference"]["candles"]);
    let mint = effect.got[0].mint.clone();
    let start = audit::minute_start(effect.timestamp);

    let old = |age: i64| vec![Candle { ts: start - age, low: 0.0004, high: 0.0005, close: 0.00045 }];
    assert!(audit::audit(&effect, |_| old(240), &sol).costs.is_none());
    assert!(audit::audit(&effect, |_| Vec::new(), &sol).costs.is_none());
    assert!(audit::audit(&effect, |_| old(180), &sol).costs.is_some());
    // The candle of the swap minute itself is not a reference.
    assert!(audit::audit(&effect, |_| old(0), &sol).costs.is_none());
    assert!(audit::audit(&effect, |m| audit::candles(&tokens[m]), &sol).costs.is_some());
    assert_ne!(mint, SOL);
}

#[test]
fn fewer_than_two_asset_changes_is_not_the_swap() {
    let fixture = load("2kyuWhpu");
    assert!(tx::effect(&fixture["transaction"], "11111111111111111111111111111111").is_none());
}
