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
    // A fixture with the RPC form of the transaction is a relayed swap: the sender has none of its own.
    let effect = match fixture.get("rpc_transaction") {
        Some(rpc) => tx::relayed(&fixture["transaction"], &tx::signers(rpc)).expect("the co-signer's swap"),
        None => tx::effect(&fixture["transaction"], wallet).expect("the wallet's swap"),
    };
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
    // 0.00125 of the 0.25 SOL (0.5%) went as wrapped SOL to a fee account: a side payment of 0.076513
    // USD, and a swap input of 0.24875 SOL.
    let (effect, _) = check("5qn9rjGa", [15.303757, 0.000906, 0.000257, 0.076513, 15.082510, 0.221247, 1.4457]);
    assert_eq!(effect.tips.len(), 1);
    assert_eq!(effect.tips[0].lamports, 4_200);
    assert_eq!(effect.side_payments, [tx::Payment { receiver: "8Xn4YW9vTrW3MXkLdT2vbxd3ykcpMQK5iy9RuD146H6y".to_string(), lamports: 1_250_000 }]);
    close(effect.gave[0].amount, 0.24875, "swap input");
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
    assert_eq!(effect.delivered.len(), 1);
    assert!(effect.delivered[0].receiver.starts_with("DDTQ6hC2"));
    assert!(effect.side_payments.is_empty() && effect.rent_locked.is_empty());
    let c = audit.costs.as_ref().unwrap();
    close(c.after.as_ref().unwrap().cost_usd, -1.866470, "cost after");
    close(c.floor_pct.unwrap(), -0.7666, "floor");
}

/// A gas sponsor lent the wallet 0.05 SOL in the transaction before and takes back what is left of
/// it, along with a fee in the token given. The SOL going back is neither trade nor cost; the USDC
/// fee and the 1% of the proceeds sent on are side payments.
#[test]
fn usdc_for_token_with_a_gas_float_returned() {
    let (effect, audit) = check("5dFWZkra", [35.442307, 0.000416, 0.0, 0.441890, 35.074124, 0.368183, 1.0388]);
    assert_eq!(effect.gave.len(), 1);
    assert_eq!(effect.gave[0].mint, audit::USDC);
    close(effect.gave[0].amount, 35.0, "swap input");
    close(effect.got[0].amount, 1855.61802, "gross proceeds");
    assert!(effect.side_payments.is_empty());
    assert_eq!(effect.float_returned.iter().map(|p| p.lamports).collect::<Vec<_>>(), [48_479_423]);
    assert!(effect.float_returned[0].receiver.starts_with("6TeBJ1"));
    assert_eq!(effect.rent_locked.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_513_840]);
    let mut cuts: Vec<(&str, f64)> = effect.token_side_payments.iter().map(|p| (&p.receiver[..6], p.amount)).collect();
    cuts.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(cuts.len(), 2);
    assert_eq!(cuts[0].0, "6TeBJ1");
    close(cuts[0].1, 0.091149, "fee in USDC");
    assert_eq!(cuts[1].0, "6ooVBX");
    close(cuts[1].1, 18.55618, "cut of the proceeds");
    assert_eq!(audit.verdict(), "in_line");
    let json = audit.to_json();
    assert_eq!(json["float_returned"][0]["lamports"], 48_479_423);
}

/// A 1% fee taken from the USDC given, a payment to an account outside the tip list, and a wrap
/// account the route only passed through and left open: its rent is locked, not given.
#[test]
fn usdc_for_token_with_a_fee_from_the_usdc_given() {
    let (effect, audit) = check("3ouzzq92", [372.079899, 0.020610, 0.0, 3.779289, 360.744858, 11.335041, 3.0464]);
    assert_eq!(effect.gave.len(), 1);
    assert_eq!(effect.gave[0].mint, audit::USDC);
    close(effect.gave[0].amount, 368.28, "swap input");
    assert_eq!(effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_000_000]);
    let mut rent: Vec<u64> = effect.rent_locked.iter().map(|p| p.lamports).collect();
    rent.sort();
    assert_eq!(rent, [1_488_440, 1_513_840]);
    assert_eq!(effect.token_side_payments.len(), 1);
    assert!(effect.token_side_payments[0].receiver.starts_with("DymeoW"));
    close(effect.token_side_payments[0].amount, 3.72, "fee in USDC");
    assert!(effect.float_returned.is_empty());
    assert_eq!(audit.age_s, Some(120));
}

/// An arbitrage loop that came back a little short: USDC out and USDC in. What the wallet is down
/// is a sliver of what it sent, so there is no swap to audit.
#[test]
fn a_round_trip_that_lost_a_little_is_not_a_swap() {
    let fixture = load("64Yg13QN");
    assert!(tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).is_none());
}

/// Token for token: no SOL leg, and two listed SOL payments that the wallet's balance shows never
/// left it are dropped.
#[test]
fn token_for_token_without_a_sol_leg() {
    let fixture = load("5kMsxv5Y");
    let effect = tx::effect(&fixture["transaction"], fixture["wallet"].as_str().unwrap()).unwrap();
    assert_eq!(effect.gave.len(), 1);
    assert!(effect.gave[0].mint.starts_with("HkRQ6Q"));
    // 60,000 left the wallet: 59,880 into the pool and 120 (0.2%) to an account that sends nothing.
    close(effect.gave[0].amount, 59_880.0, "swap input");
    assert_eq!(effect.token_side_payments.len(), 1);
    assert!(effect.token_side_payments[0].receiver.starts_with("6Gfahm"));
    close(effect.token_side_payments[0].amount, 120.0, "fee in the token given");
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

const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

/// The after side of a swap with no SOL in it, so with the token's reference only: gave, got,
/// cost_after_usd, cost_after_pct, floor_pct, then the token's after-reference close.
fn check_after(audit: &Audit, e: [f64; 5], token_close: f64) {
    let c = audit.costs.as_ref().expect("costs");
    let a = c.after.as_ref().expect("an after side");
    close(a.gave_usd, e[0], "gave after");
    close(a.got_usd, e[1], "got after");
    close(a.cost_usd, e[2], "cost_after_usd");
    close(a.cost_pct, e[3], "cost_after_pct");
    close(c.floor_pct.unwrap(), e[4], "floor_pct");
    assert_eq!(audit.after_references.len(), 1);
    assert!((audit.after_references[0].close - token_close).abs() < 1e-15);
    assert_eq!(audit.verdict(), "in_line");
}

/// A relayer sent the transaction and paid its network fee, the account creations and a tip; the
/// owner of the funds co-signed. The swap is the owner's. Both fees came out of the owner's USDC, one
/// of them to the relayer itself. Signers read off the RPC form of the transaction by hand.
#[test]
fn relayed_swap_is_the_co_signers() {
    let fixture = load("2YRR4tv5");
    let sender = "FHpcNSe6tb2n15bAdq4BkeYWGyZKFD7yLYrH92ng7wCT";
    let owner = "EFdZKp6TLdqxeiq8fS2ACo4k5RKT58TnUjJd2E4WLGWp";
    assert_eq!(fixture["wallet"], sender);
    assert!(tx::effect(&fixture["transaction"], sender).is_none());
    assert_eq!(tx::signers(&fixture["rpc_transaction"]), [sender, owner]);

    let (effect, audit) = check("2YRR4tv5", [25.648606, 0.0, 0.0, 0.295302, 25.512514, 0.136092, 0.5306]);
    assert_eq!(effect.wallet, owner);
    assert_eq!(effect.relayer.as_deref(), Some(sender));
    assert_eq!(effect.fee_lamports, 0);
    assert!(effect.tips.is_empty() && effect.side_payments.is_empty() && effect.rent_locked.is_empty());
    assert_eq!(effect.gave.len(), 1);
    assert_eq!(effect.gave[0].mint, USDC);
    close(effect.gave[0].amount, 25.353304, "swap input");
    close(effect.got[0].amount, 78548.328612, "proceeds");
    let fees: Vec<(&str, f64)> = effect.token_side_payments.iter().map(|p| (p.receiver.as_str(), p.amount)).collect();
    assert_eq!(fees, [("KfHbT5Jrr5SV3CDkQVCLiSNWyVv5DmuVaCzbAHrzMFQ", 0.114605), (sender, 0.180697)]);
    assert_eq!(audit.age_s, Some(60));
    assert!((audit.reference_move_pct().unwrap() - 0.8908).abs() <= 0.001);
    check_after(&audit, [25.648606, 25.285248, 0.363358, 1.4167, 0.5306], 0.0003219068833103174);
    let json = audit.to_json();
    assert_eq!(json["wallet"], owner);
    assert_eq!(json["relayer"], sender);
}

/// A second relayer: one 2% fee from the owner's USDC, and the route runs through an account that
/// both receives and sends, so only the fee is a side payment.
#[test]
fn relayed_swap_with_one_fee() {
    let (effect, audit) = check("3Xvo78UZ", [16.0, 0.0, 0.0, 0.32, 16.336272, -0.336272, -2.1017]);
    assert_eq!(effect.wallet, "EMk3KNzA7976HfUVs6VhZ1aedWMpxCm9ZTid3DwDJGuU");
    assert_eq!(effect.relayer.as_deref(), Some("AgmLJBMDCqWynYnQiPCuj9ewsNNsBJXyzoUhD9LJzN51"));
    close(effect.gave[0].amount, 15.68, "swap input");
    close(effect.got[0].amount, 55476.825234, "proceeds");
    assert_eq!(effect.token_side_payments.len(), 1);
    assert_eq!(effect.token_side_payments[0].receiver, "R4rNJHaffSUotNmqSKNEfDcJE8A7zJUkaoM5Jkd7cYX");
    assert!((audit.reference_move_pct().unwrap() - 4.7597).abs() <= 0.001);
    check_after(&audit, [16.0, 15.558709, 0.441291, 2.7581, -2.1017], 0.0002804542065958734);
}

/// One signer, and the tokens only moved between pools: an arbitrage loop, nobody's swap.
#[test]
fn single_signer_route_between_pools_is_nobodys_swap() {
    let fixture = load("5CLKgYQn");
    let signers = tx::signers(&fixture["rpc_transaction"]);
    assert_eq!(signers, ["HYe4vSaEGqQKnDrxWDrk3o5H2gznv7qtij5G6NNG8WHd"]);
    assert!(tx::effect(&fixture["transaction"], &signers[0]).is_none());
    assert!(tx::relayed(&fixture["transaction"], &signers).is_none());
}

/// Swap and pay: 0.101106035 SOL sold for 6.058087 USDC, of which 5.931182 went straight on to another
/// account and 0.004053 to the relayer as its fee. The swap got all 6.058087; what the wallet then
/// paid away is not a cost of the swap. Read without the onward payment this was a 98% loss.
#[test]
fn proceeds_paid_onward_are_still_proceeds() {
    let (effect, audit) = check("vzBDrFV8", [6.037902, 0.0, 0.0, 0.004053, 6.058087, -0.020185, -0.3343]);
    assert_eq!(effect.relayer.as_deref(), Some("FHpcNSe6tb2n15bAdq4BkeYWGyZKFD7yLYrH92ng7wCT"));
    close(effect.gave[0].amount, 0.101106035, "swap input");
    assert_eq!(effect.gave[0].mint, SOL);
    close(effect.got[0].amount, 6.058087, "gross proceeds");
    assert_eq!(effect.got[0].mint, USDC);
    let delivered: Vec<(&str, f64)> = effect.delivered.iter().map(|p| (p.receiver.as_str(), p.amount)).collect();
    assert_eq!(delivered, [("5Zs2Gi9kKvMzzRxmXc5TPEhGBhon2TdMMRAqRx26B4aC", 5.931182)]);
    assert_eq!(effect.token_side_payments.len(), 1);
    assert_eq!(effect.token_side_payments[0].amount, 0.004053);
    assert!(effect.rent_locked.is_empty() && effect.side_payments.is_empty());
    check_after(&audit, [6.053968, 6.058087, -0.004119, -0.0680, -0.3343], 59.83733214269402);
    assert_eq!(audit.to_json()["delivered"][0]["amount"], 5.931182);
}

/// The 2026-12-01 CASH swap: 30,127.624793 CASH sold through Jupiter inside a wallet app for
/// 244.392565808 SOL, received wrapped. 2.077336809 of it (0.85%) went to a fee account as wrapped
/// SOL, and the other 242.315228999 SOL landed in another account, as the node's balances show; the
/// sender's own SOL only fell by the network fee and one account's rent.
#[test]
fn sol_proceeds_delivered_to_another_account_with_a_fee_in_wrapped_sol() {
    let (effect, audit) = check("qiJibTZr", [30308.402220, 0.622170, 0.0, 153.772463, 18090.877946, 12217.524275, 40.3107]);
    assert_eq!(effect.relayer, None);
    assert_eq!(effect.fee_lamports, 8_405_000);
    close(effect.gave[0].amount, 30127.624793, "CASH given");
    assert_eq!(effect.got.len(), 1);
    assert_eq!(effect.got[0].mint, SOL);
    close(effect.got[0].amount, 244.392565808, "gross SOL proceeds");
    assert_eq!(effect.side_payments, [tx::Payment { receiver: "9yj3zvLS3fDMqi1F8zhkaWfq8TZpZWHe6cz1Sgt7djXf".to_string(), lamports: 2_077_336_809 }]);
    assert_eq!(effect.delivered.len(), 1);
    assert_eq!(effect.delivered[0].receiver, "FtVq2huUhU33TNmEbmEQb4kwDEfZeU9tFvBgk7mwWnBx");
    assert_eq!(effect.delivered[0].mint, SOL);
    close(effect.delivered[0].amount, 242.315228999, "SOL delivered");
    assert_eq!(effect.rent_locked.iter().map(|p| p.lamports).collect::<Vec<_>>(), [1_488_440]);
    assert!(effect.tips.is_empty() && effect.token_side_payments.is_empty());
    assert_eq!(audit.age_s, Some(60));
    assert!((audit.reference_move_pct().unwrap() - 4.8009).abs() <= 0.001);
    assert_eq!(audit.verdict(), "off_market");
    // The node's own balance changes, recorded beside the parsed form.
    let node = &load("qiJibTZr")["node_balance_changes"];
    assert_eq!(node["FtVq2huUhU33TNmEbmEQb4kwDEfZeU9tFvBgk7mwWnBx"], 242_315_228_999_i64);
    assert_eq!(node["51MEa8HzKmtzratAZFmw7C5pQU1kzckfX6zxHY4QH1VG"], -9_893_440);
}

/// A wallet that sent its own swap has no relayer.
#[test]
fn own_swap_has_no_relayer() {
    let (effect, audit) = run("2kyuWhpu");
    assert_eq!(effect.relayer, None);
    assert!(audit.to_json()["relayer"].is_null());
}

/// gave (after), got (after), cost_after_usd, cost_after_pct, floor_pct, verdict, SOL after-reference,
/// token after-reference: worked by hand in PLAN.md.
const AFTER: [(&str, [f64; 7], &str); 10] = [
    ("2kyuWhpu", [50.210713, 51.941672, -1.730959, -3.4474, -3.4474, 61.47735020576691, 0.05915394731878091], "in_line"),
    ("5qn9rjGa", [15.343096, 14.805373, 0.537723, 3.5047, 1.4457, 61.36771983642207, 0.00043041814136886], "in_line"),
    ("28ks6t9a", [62.356199, 69.820886, -7.464688, -11.9710, -11.9710, 62.287371196771616, 0.000010496824709655098], "unsteady_market"),
    ("xxqZjQeN", [12.325439, 12.136818, 0.188621, 1.5303, 0.5221, 61.6111646084276, 0.000455557351790626], "in_line"),
    ("ffSXtqqE", [111.384801, 107.146641, 4.238160, 3.8050, 1.6173, 59.120291476818096, 0.0002718050258151605], "in_line"),
    ("2M8TSiZ5", [472.220833, 457.835322, 14.385511, 3.0464, 3.0464, 59.037462357828524, 0.0002799532163748617], "off_market"),
    ("5dFWZkra", [35.441865, 35.029942, 0.411923, 1.1622, 1.0388, 59.29692963128877, 0.018877776525755077], "in_line"),
    ("3ouzzq92", [372.080087, 365.292826, 6.787261, 1.8241, 1.8241, 59.4284018373787, 0.0004148775225470723], "in_line"),
    ("qiJibTZr", [28860.317157, 18040.589363, 10819.727793, 37.4900, 37.4900, 73.8180775, 0.9528249207602504], "off_market"),
    ("2YkEho1N", [370.204572, 366.132760, 4.071812, 1.0999, 1.0999, 59.96158256591424, 0.0005376135878365141], "in_line"),
];

/// How far the token's reference moved from the candle before the swap minute to the one after, in
/// percent: the closes read off the fixture files by hand. Past 10 there is no verdict on the price.
#[test]
fn reference_move_decides_whether_the_market_held_still() {
    for (name, expected) in [("28ks6t9a", 11.6718), ("2kyuWhpu", 3.1520), ("5qn9rjGa", 1.8375), ("xxqZjQeN", 0.7991), ("ffSXtqqE", 2.2872), ("2M8TSiZ5", 1.7244), ("3ouzzq92", 1.2607)] {
        let (_, audit) = run(name);
        let moved = audit.reference_move_pct().expect("both references");
        assert!((moved - expected).abs() <= 0.001, "{name}: {moved} vs {expected}");
        assert!((audit.to_json()["reference_move_pct"].as_f64().unwrap() - expected).abs() <= 0.001);
    }
    let (_, audit) = run("28ks6t9a");
    assert_eq!(audit.verdict(), "unsteady_market");
}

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
        let (effect, _) = run(name);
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

/// `2VsDfzNK`: 243.899883 USDC and 0.05000153 SOL left the wallet, 9,919,009.042656 of a token came
/// back that Coingecko prices at 0.00022597 before and 0.00022574 after: 2,241.43 USD for at most
/// 246.91, more than 800% above the market on both sides. No market fill does that; the token is a
/// receipt minted for a deposit and its reference is not the price it was issued at. Such a
/// transaction gets no verdict on the price and stays out of the ledger's totals.
#[test]
fn a_fill_far_above_the_market_on_both_sides_is_not_judged() {
    let (_, audit) = run("2VsDfzNK");
    let costs = audit.costs.as_ref().expect("costs");
    assert!((costs.got_usd - 2241.427208).abs() <= 0.01, "got {}", costs.got_usd);
    assert!(costs.gave_usd <= 246.905098 + 0.0001, "gave {}", costs.gave_usd);
    assert!(costs.cost_pct < -800.0, "before {}", costs.cost_pct);
    assert!(costs.after.as_ref().unwrap().cost_pct < -800.0);
    assert_eq!(audit.verdict(), "above_market");
    assert_eq!(audit.to_json()["verdict"], "above_market");
    // Better than the market on one side only, or by less than 10% on both, is still a fill.
    assert_eq!(run("3Xvo78UZ").1.verdict(), "in_line");
    assert_eq!(run("2kyuWhpu").1.verdict(), "in_line");
    // A reference that moved comes first: that record says why it is not judged.
    assert_eq!(run("28ks6t9a").1.verdict(), "unsteady_market");
}

/// `2YkEho1N`: 688,562 tokens sold on PumpSwap for 6.106122357 SOL, and in the same transaction the
/// wallet sent 6.038942678 SOL of it (98.9%) on to another account. That is the seller moving the
/// proceeds, not a fee: no fee takes most of what a swap pays. Counted as a side payment it read as
/// a fill 50% short. By hand: gave 688,562 x 0.0005384538751249372 + 0.000405 SOL of network fee
/// = 370.783151, got 6.106122357 x 59.93615341438133 = 365.977486.
#[test]
fn sol_proceeds_sent_on_by_the_seller_are_not_a_fee() {
    let (effect, audit) = check("2YkEho1N", [370.783151, 0.024274, 0.0, 0.0, 365.977486, 4.805665, 1.2961]);
    assert!(effect.side_payments.is_empty(), "{:?}", effect.side_payments.iter().map(|p| p.lamports).collect::<Vec<_>>());
    close(effect.got[0].amount, 6.106122357, "gross proceeds");
    assert_eq!(effect.got[0].mint, SOL);
    let delivered: Vec<(&str, &str, f64)> = effect.delivered.iter().map(|p| (p.receiver.as_str(), p.mint.as_str(), p.amount)).collect();
    assert_eq!(delivered, [("Dz7pWtBrWLQ8hJ46tSFSfjAJr6CSAXXzvd8ouDz4S9n", SOL, 6.038942678)]);
    assert_eq!(audit.verdict(), "in_line");
}
