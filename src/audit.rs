//! An effect priced against reference candles. Pure: nothing here calls the network.

use serde_json::{Value, json};

use crate::tx::{Effect, SOL};

pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";

/// A reference older than this, counted from the start of the swap minute to the candle's open, is
/// too stale to judge a fill by.
pub const MAX_AGE_S: i64 = 180;

const LAMPORTS: f64 = 1e9;

/// One minute candle. Coingecko rows are `[open time, open, high, low, close, volume_usd]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candle {
    pub ts: i64,
    pub low: f64,
    pub high: f64,
    pub close: f64,
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Candles from an array of rows (a fixture's, or `data.attributes.ohlcv_list` of a response).
pub fn candles(rows: &Value) -> Vec<Candle> {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some(Candle { ts: row.get(0)?.as_i64()?, low: num(row.get(3)?)?, high: num(row.get(2)?)?, close: num(row.get(4)?)? }))
        .collect()
}

/// The start of the minute a timestamp falls in: the candle the swap itself ran in opens here.
pub fn minute_start(ts: i64) -> i64 {
    ts - ts.rem_euclid(60)
}

/// The last candle that opened before the swap minute. `None` when it is older than `MAX_AGE_S`.
fn reference(candles: &[Candle], start: i64) -> Option<Candle> {
    candles.iter().filter(|c| c.ts < start && c.close > 0.0).max_by_key(|c| c.ts).filter(|c| start - c.ts <= MAX_AGE_S).copied()
}

/// What an asset was priced at: the candle's close, and the band of the minute it closes.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    pub mint: String,
    pub candle_ts: i64,
    pub close: f64,
    pub low: f64,
    pub high: f64,
}

/// A swap that costs this much or more against both the minute before and the minute after is far off market.
pub const OFF_MARKET_PCT: f64 = 3.0;

/// No market fill comes back this far above the market on both sides. A transaction that does holds
/// more than a swap (a deposit from elsewhere, a receipt token minted for a deposit), or the
/// reference is not the price it traded at: no verdict, and it stays out of the ledger.
pub const ABOVE_MARKET_PCT: f64 = 10.0;

/// A reference that moved more than this from the candle before the swap minute to the one after
/// says too little about the price at the swap: no verdict, and the swap stays out of the ledger.
pub const STEADY_PCT: f64 = 10.0;

/// The same sums as `Costs` with every asset valued at its after-reference.
#[derive(Debug, Clone, PartialEq)]
pub struct After {
    pub gave_usd: f64,
    pub got_usd: f64,
    pub cost_usd: f64,
    /// Percent of `gave_usd` (after).
    pub cost_pct: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Costs {
    pub gave_usd: f64,
    pub got_usd: f64,
    pub cost_usd: f64,
    /// Percent of `gave_usd`.
    pub cost_pct: f64,
    pub network_fee_usd: f64,
    pub tips_usd: f64,
    pub side_payments_usd: f64,
    /// Pool fees, price impact, fees taken inside the route and drift: what the parts above leave.
    pub execution_shortfall_usd: f64,
    /// `None` when an asset has no candle after the swap minute yet.
    pub after: Option<After>,
    /// The smaller of `cost_pct` and the after figure: the cost against whichever side is kinder to the venue.
    pub floor_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Audit {
    pub effect: Effect,
    /// Stablecoins are not listed: they are taken at 1.00.
    pub references: Vec<Reference>,
    /// The first candle after the swap minute of each asset, when the audit has costs.
    pub after_references: Vec<Reference>,
    /// Seconds from the start of the swap minute back to the oldest reference candle.
    pub age_s: Option<i64>,
    /// `None` when a reference is missing or too old: no verdict.
    pub costs: Option<Costs>,
}

/// The effect valued at one reference per asset.
struct Priced {
    references: Vec<Reference>,
    missing: bool,
    gave_usd: f64,
    got_usd: f64,
    network_fee_usd: f64,
    tips_usd: f64,
    side_payments_usd: f64,
}

/// Values the effect with `pick`, which returns the reference candle of a mint (not asked for stablecoins).
fn price_effect(effect: &Effect, pick: &dyn Fn(&str) -> Option<Candle>) -> Priced {
    let mut references: Vec<Reference> = Vec::new();
    let mut missing = false;
    let mut price = |mint: &str| -> f64 {
        if mint == USDC || mint == USDT {
            return 1.0;
        }
        if let Some(r) = references.iter().find(|r| r.mint == mint) {
            return r.close;
        }
        match pick(mint) {
            Some(c) => {
                references.push(Reference { mint: mint.to_string(), candle_ts: c.ts, close: c.close, low: c.low, high: c.high });
                c.close
            }
            None => {
                missing = true;
                0.0
            }
        }
    };

    let value = |side: &[crate::tx::Amount], price: &mut dyn FnMut(&str) -> f64| side.iter().map(|a| a.amount * price(&a.mint)).sum::<f64>();
    let gave_assets = value(&effect.gave, &mut price);
    let got_usd = value(&effect.got, &mut price);
    let sol_price = if effect.fee_lamports > 0 || !effect.tips.is_empty() || !effect.side_payments.is_empty() { price(SOL) } else { 0.0 };
    let usd = |lamports: u64| lamports as f64 / LAMPORTS * sol_price;
    let network_fee_usd = usd(effect.fee_lamports);
    let tips_usd = usd(effect.tips.iter().map(|p| p.lamports).sum());
    let side_payments_usd = usd(effect.side_payments.iter().map(|p| p.lamports).sum())
        + effect.token_side_payments.iter().map(|p| p.amount * price(&p.mint)).sum::<f64>();
    let gave_usd = gave_assets + network_fee_usd + tips_usd + side_payments_usd;
    Priced { references, missing, gave_usd, got_usd, network_fee_usd, tips_usd, side_payments_usd }
}

/// The first candle that opened after the swap minute, within `MAX_AGE_S` of its start.
fn after_reference(candles: &[Candle], start: i64) -> Option<Candle> {
    candles.iter().filter(|c| c.ts > start && c.ts <= start + MAX_AGE_S && c.close > 0.0).min_by_key(|c| c.ts).copied()
}

/// Audits `effect`. `tokens` returns the candles of a mint around the swap (called once per mint), `sol` those of
/// the SOL/USDC pool.
pub fn audit(effect: &Effect, tokens: impl Fn(&str) -> Vec<Candle>, sol: &[Candle]) -> Audit {
    let start = minute_start(effect.timestamp);
    let mut mints: Vec<&str> = Vec::new();
    for mint in effect.gave.iter().chain(&effect.got).map(|a| a.mint.as_str()).chain(effect.token_side_payments.iter().map(|p| p.mint.as_str())) {
        if mint != SOL && mint != USDC && mint != USDT && !mints.contains(&mint) {
            mints.push(mint);
        }
    }
    let fetched: Vec<(&str, Vec<Candle>)> = mints.into_iter().map(|m| (m, tokens(m))).collect();
    let candles_of = |mint: &str| -> &[Candle] { if mint == SOL { sol } else { fetched.iter().find(|f| f.0 == mint).map_or(&[], |f| &f.1) } };

    let before = price_effect(effect, &|mint| reference(candles_of(mint), start));
    let age_s = before.references.iter().map(|r| start - r.candle_ts).max();
    let mut after_references = Vec::new();
    // With no SOL or stablecoin on either side both values rest on a token candle, and the two errors add up.
    let anchored = effect.gave.iter().chain(&effect.got).any(|a| a.mint == SOL || a.mint == USDC || a.mint == USDT);
    let costs = (anchored && !before.missing && before.gave_usd > 0.0).then(|| {
        let cost_usd = before.gave_usd - before.got_usd;
        let cost_pct = cost_usd / before.gave_usd * 100.0;
        let later = price_effect(effect, &|mint| after_reference(candles_of(mint), start));
        after_references = later.references.clone();
        let after = (!later.missing && later.gave_usd > 0.0).then(|| {
            let cost_usd = later.gave_usd - later.got_usd;
            After { gave_usd: later.gave_usd, got_usd: later.got_usd, cost_usd, cost_pct: cost_usd / later.gave_usd * 100.0 }
        });
        let floor_pct = after.as_ref().map(|a| cost_pct.min(a.cost_pct));
        Costs {
            gave_usd: before.gave_usd,
            got_usd: before.got_usd,
            cost_usd,
            cost_pct,
            network_fee_usd: before.network_fee_usd,
            tips_usd: before.tips_usd,
            side_payments_usd: before.side_payments_usd,
            execution_shortfall_usd: cost_usd - before.network_fee_usd - before.tips_usd - before.side_payments_usd,
            after,
            floor_pct,
        }
    });
    Audit { effect: effect.clone(), references: before.references, after_references, age_s, costs }
}

impl Audit {
    /// The largest move of a reference from before the swap minute to after it, in percent.
    pub fn reference_move_pct(&self) -> Option<f64> {
        let moved = |before: &Reference| Some((self.after_references.iter().find(|a| a.mint == before.mint)?.close / before.close - 1.0).abs() * 100.0);
        self.references.iter().filter_map(moved).max_by(f64::total_cmp)
    }

    /// `token_for_token` (not priced in v1), `no_reference`, `one_sided` (before only), `unsteady_market`,
    /// `above_market`, `off_market` or `in_line`.
    pub fn verdict(&self) -> &'static str {
        let e = &self.effect;
        if !e.gave.iter().chain(&e.got).any(|a| a.mint == SOL || a.mint == USDC || a.mint == USDT) {
            return "token_for_token";
        }
        match self.costs.as_ref().map(|c| c.floor_pct) {
            None => "no_reference",
            Some(None) => "one_sided",
            Some(Some(_)) if self.reference_move_pct().is_some_and(|m| m > STEADY_PCT) => "unsteady_market",
            Some(Some(_)) if self.costs.as_ref().is_some_and(|c| c.after.as_ref().is_some_and(|a| c.cost_pct.max(a.cost_pct) <= -ABOVE_MARKET_PCT)) => "above_market",
            Some(Some(floor)) if floor >= OFF_MARKET_PCT => "off_market",
            Some(Some(_)) => "in_line",
        }
    }

    pub fn to_json(&self) -> Value {
        let e = &self.effect;
        let sol_price = self.references.iter().find(|r| r.mint == SOL).map_or(0.0, |r| r.close);
        let token_price = |mint: &str| if mint == USDC || mint == USDT { 1.0 } else { self.references.iter().find(|r| r.mint == mint).map_or(0.0, |r| r.close) };
        let has_costs = self.costs.is_some();
        let amounts = |side: &[crate::tx::Amount]| side.iter().map(|a| json!({"mint": a.mint, "amount": a.amount})).collect::<Vec<_>>();
        let payments = |list: &[crate::tx::Payment]| list.iter().map(|p| json!({"receiver": p.receiver, "lamports": p.lamports})).collect::<Vec<_>>();
        // Tips and side payments also say what they were worth at the before-reference.
        let priced = |list: &[crate::tx::Payment]| {
            list.iter()
                .map(|p| {
                    let mut v = json!({"receiver": p.receiver, "lamports": p.lamports});
                    if has_costs {
                        v["usd"] = json!(p.lamports as f64 / LAMPORTS * sol_price);
                    }
                    v
                })
                .collect::<Vec<_>>()
        };
        let reference = |list: &[Reference]| list.iter().map(|r| json!({"mint": r.mint, "candle_ts": r.candle_ts, "close": r.close, "low": r.low, "high": r.high})).collect::<Vec<_>>();
        json!({
            "signature": e.signature,
            "wallet": e.wallet,
            "relayer": e.relayer,
            "timestamp": e.timestamp,
            "gave": amounts(&e.gave),
            "got": amounts(&e.got),
            "network_fee_lamports": e.fee_lamports,
            "tips": priced(&e.tips),
            "side_payments": priced(&e.side_payments),
            "token_side_payments": e.token_side_payments.iter().map(|p| {
                let mut v = json!({"receiver": p.receiver, "mint": p.mint, "amount": p.amount});
                if has_costs {
                    v["usd"] = json!(p.amount * token_price(&p.mint));
                }
                v
            }).collect::<Vec<_>>(),
            "delivered": e.delivered.iter().map(|p| json!({"receiver": p.receiver, "mint": p.mint, "amount": p.amount})).collect::<Vec<_>>(),
            "rent_locked": payments(&e.rent_locked),
            "float_returned": payments(&e.float_returned),
            "stablecoins_at": 1.0,
            "references": reference(&self.references),
            "after_references": reference(&self.after_references),
            "reference_age_s": self.age_s,
            "reference_move_pct": self.reference_move_pct(),
            "verdict": self.verdict(),
            "costs": self.costs.as_ref().map(|c| json!({
                "gave_usd": c.gave_usd,
                "got_usd": c.got_usd,
                "cost_usd": c.cost_usd,
                "cost_pct": c.cost_pct,
                "network_fee_usd": c.network_fee_usd,
                "tips_usd": c.tips_usd,
                "side_payments_usd": c.side_payments_usd,
                "execution_shortfall_usd": c.execution_shortfall_usd,
                "gave_after_usd": c.after.as_ref().map(|a| a.gave_usd),
                "got_after_usd": c.after.as_ref().map(|a| a.got_usd),
                "cost_after_usd": c.after.as_ref().map(|a| a.cost_usd),
                "cost_after_pct": c.after.as_ref().map(|a| a.cost_pct),
                "floor_pct": c.floor_pct,
            })),
        })
    }
}
