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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Audit {
    pub effect: Effect,
    /// Stablecoins are not listed: they are taken at 1.00.
    pub references: Vec<Reference>,
    /// Seconds from the start of the swap minute back to the oldest reference candle.
    pub age_s: Option<i64>,
    /// `None` when a reference is missing or too old: no verdict.
    pub costs: Option<Costs>,
}

/// Audits `effect`. `tokens` returns the recent candles of a mint, `sol` those of the SOL/USDC pool.
pub fn audit(effect: &Effect, tokens: impl Fn(&str) -> Vec<Candle>, sol: &[Candle]) -> Audit {
    let start = minute_start(effect.timestamp);
    let mut references: Vec<Reference> = Vec::new();
    let mut missing = false;
    let mut price = |mint: &str| -> f64 {
        if mint == USDC || mint == USDT {
            return 1.0;
        }
        if let Some(r) = references.iter().find(|r| r.mint == mint) {
            return r.close;
        }
        let found = if mint == SOL { reference(sol, start) } else { reference(&tokens(mint), start) };
        match found {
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

    let age_s = references.iter().map(|r| start - r.candle_ts).max();
    let gave_usd = gave_assets + network_fee_usd + tips_usd + side_payments_usd;
    let costs = (!missing && gave_usd > 0.0).then(|| {
        let cost_usd = gave_usd - got_usd;
        Costs {
            gave_usd,
            got_usd,
            cost_usd,
            cost_pct: cost_usd / gave_usd * 100.0,
            network_fee_usd,
            tips_usd,
            side_payments_usd,
            execution_shortfall_usd: cost_usd - network_fee_usd - tips_usd - side_payments_usd,
        }
    });
    Audit { effect: effect.clone(), references, age_s, costs }
}

impl Audit {
    pub fn to_json(&self) -> Value {
        let e = &self.effect;
        let amounts = |side: &[crate::tx::Amount]| side.iter().map(|a| json!({"mint": a.mint, "amount": a.amount})).collect::<Vec<_>>();
        let payments = |list: &[crate::tx::Payment]| list.iter().map(|p| json!({"receiver": p.receiver, "lamports": p.lamports})).collect::<Vec<_>>();
        json!({
            "signature": e.signature,
            "wallet": e.wallet,
            "timestamp": e.timestamp,
            "gave": amounts(&e.gave),
            "got": amounts(&e.got),
            "network_fee_lamports": e.fee_lamports,
            "tips": payments(&e.tips),
            "side_payments": payments(&e.side_payments),
            "token_side_payments": e.token_side_payments.iter().map(|p| json!({"receiver": p.receiver, "mint": p.mint, "amount": p.amount})).collect::<Vec<_>>(),
            "rent_locked": payments(&e.rent_locked),
            "stablecoins_at": 1.0,
            "references": self.references.iter().map(|r| json!({
                "mint": r.mint, "candle_ts": r.candle_ts, "close": r.close, "low": r.low, "high": r.high,
            })).collect::<Vec<_>>(),
            "reference_age_s": self.age_s,
            "verdict": self.costs.is_some(),
            "costs": self.costs.as_ref().map(|c| json!({
                "gave_usd": c.gave_usd,
                "got_usd": c.got_usd,
                "cost_usd": c.cost_usd,
                "cost_pct": c.cost_pct,
                "network_fee_usd": c.network_fee_usd,
                "tips_usd": c.tips_usd,
                "side_payments_usd": c.side_payments_usd,
                "execution_shortfall_usd": c.execution_shortfall_usd,
            })),
        })
    }
}
