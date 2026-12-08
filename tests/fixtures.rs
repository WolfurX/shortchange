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

/// The proceeds went straight on to another wallet: the swap still got them, and a rent payment the
/// chain shows as refunded (the wallet's SOL did not change) is not income.
#[test]
fn token_for_usdc_delivered_to_another_wallet() {
    let (effect, audit) = check("47v1fjqx", [248.966601, 0.0, 0.0, 0.0, 245.336647, 3.629954, 1.4580]);
    assert_eq!(effect.got.len(), 1);
    assert_eq!(effect.got[0].mint, "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    assert!(effect.delivered_to.as_deref().is_some_and(|r| r.starts_with("DDTQ6hC2")));
    assert!(effect.side_payments.is_empty() && effect.rent_locked.is_empty());
    let c = audit.costs.as_ref().unwrap();
    close(c.after.as_ref().unwrap().cost_usd, -1.866470, "cost after");
    close(c.floor_pct.unwrap(), -0.7666, "floor");
}

/// Token for token: no SOL leg, and two listed SOL payments that the wallet's balance shows never
/// left it are dropped.
#[test]
fn token_for_token_without_a_sol_leg() {
    let fixture = load("5kMsxv5Y");
    let effect = tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).unwrap();
    assert_eq!(effect.gave.len(), 1);
    assert!(effect.gave[0].mint.starts_with("HkRQ6Q"));
    close(effect.gave[0].amount, 60_000.0, "gave");
    assert_eq!(effect.got.len(), 1);
    assert!(effect.got[0].mint.starts_with("FZqdw6"));
    close(effect.got[0].amount, 138_328.326046, "got");
    assert_eq!(effect.fee_lamports, 17_393);
    assert!(effect.side_payments.is_empty() && effect.tips.is_empty() && effect.rent_locked.is_empty());
    // Both sides would rest on a token candle, so v1 gives no figure.
    let tokens = &fixture["coingecko_minute_candles"];
    let audit = audit::audit(&effect, |mint| audit::candles(&tokens[mint]), &audit::candles(&fixture["sol_reference"]["candles"]));
    assert!(audit.costs.is_none());
    assert_eq!(audit.verdict(), "token_for_token");
}

/// An arbitrage round trip leaves the wallet with gains and nothing given: not a swap to audit.
#[test]
fn gains_with_nothing_given_is_not_a_swap() {
    let fixture = load("3Pyar3DT");
    assert!(tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).is_none());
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
    assert_eq!(audit::audit(&effect, |_| Vec::new(), &sol).verdict(), "no_reference");
    assert_eq!(audit::audit(&effect, |_| old(180), &sol).verdict(), "one_sided");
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

/// gave (after), got (after), cost_after_usd, cost_after_pct, floor_pct, verdict, SOL after-reference,
/// token after-reference: worked by hand in PLAN.md.
const AFTER: [(&str, [f64; 7], &str); 6] = [
    ("2kyuWhpu", [50.210713, 51.941672, -1.730959, -3.4474, -3.4474, 61.47735020576691, 0.05915394731878091], "in_line"),
    ("5qn9rjGa", [15.343096, 14.805373, 0.537723, 3.5047, 1.4457, 61.36771983642207, 0.00043041814136886], "in_line"),
    ("28ks6t9a", [62.356199, 69.820886, -7.464688, -11.9710, -11.9710, 62.287371196771616, 0.000010496824709655098], "in_line"),
    ("xxqZjQeN", [12.325439, 12.136818, 0.188621, 1.5303, 0.5221, 61.6111646084276, 0.000455557351790626], "in_line"),
    ("ffSXtqqE", [111.384801, 107.146641, 4.238160, 3.8050, 1.6173, 59.120291476818096, 0.0002718050258151605], "in_line"),
    ("2M8TSiZ5", [472.220833, 457.835322, 14.385511, 3.0464, 3.0464, 59.037462357828524, 0.0002799532163748617], "off_market"),
];

#[test]
fn after_references_and_floor() {
    for (name, e, verdict) in AFTER {
        let (_, audit) = run(name);
        let c = audit.costs.as_ref().expect("a verdict");
        let a = c.after.as_ref().expect("an after side");
        close(a.gave_usd, e[0], &format!("{name} gave after"));
        close(a.got_usd, e[1], &format!("{name} got after"));
        close(a.cost_usd, e[2], &format!("{name} cost_after_usd"));
        close(a.cost_pct, e[3], &format!("{name} cost_after_pct"));
        close(c.floor_pct.unwrap(), e[4], &format!("{name} floor_pct"));
        assert_eq!(audit.verdict(), verdict, "{name}");
        let sol = audit.after_references.iter().find(|r| r.mint == SOL).expect("SOL after-reference");
        assert!((sol.close - e[5]).abs() < 1e-12, "{name} SOL after: {}", sol.close);
        let token = audit.after_references.iter().find(|r| r.mint != SOL).expect("token after-reference");
        assert!((token.close - e[6]).abs() < 1e-15, "{name} token after: {}", token.close);

        let json = audit.to_json();
        assert_eq!(json["verdict"], verdict);
        close(json["costs"]["cost_after_pct"].as_f64().unwrap(), e[3], "json cost_after_pct");
        close(json["costs"]["floor_pct"].as_f64().unwrap(), e[4], "json floor_pct");
    }
}

/// Without the rows after the swap minute a fixture has costs but no after figures and no floor.
#[test]
fn without_after_rows_it_is_one_sided() {
    for (name, ..) in AFTER {
        let fixture = load(name);
        let wallet = fixture["wallet"].as_str().unwrap();
        let effect = tx::effect(&fixture["transaction"], wallet).unwrap();
        let start = audit::minute_start(effect.timestamp);
        let upto = |rows: &Value| audit::candles(rows).into_iter().filter(|c| c.ts <= start).collect::<Vec<_>>();
        let tokens = &fixture["coingecko_minute_candles"];
        let sol = upto(&fixture["sol_reference"]["candles"]);
        let audit = audit::audit(&effect, |mint| upto(&tokens[mint]), &sol);
        let c = audit.costs.as_ref().expect("costs");
        assert!(c.after.is_none() && c.floor_pct.is_none(), "{name}");
        assert_eq!(audit.verdict(), "one_sided", "{name}");
        let json = audit.to_json();
        assert_eq!(json["verdict"], "one_sided");
        assert!(json["costs"]["floor_pct"].is_null());
    }
}

#[test]
fn payments_carry_usd_when_there_are_costs() {
    let (_, audit) = run("28ks6t9a");
    let json = audit.to_json();
    let usd: Vec<f64> = json["side_payments"].as_array().unwrap().iter().map(|p| p["usd"].as_f64().unwrap()).collect();
    close(usd.iter().sum::<f64>(), 0.689201, "side payments usd");
    let (_, audit) = run("ffSXtqqE");
    close(audit.to_json()["token_side_payments"][0]["usd"].as_f64().unwrap(), 0.535733, "token side payment usd");
    let (_, audit) = run("5qn9rjGa");
    close(audit.to_json()["tips"][0]["usd"].as_f64().unwrap(), 0.000257, "tip usd");
}
