//! The evidence for a fill far off the market as plain text: what went in, what came back, the
//! shortfall on both sides and the reference prices, ready to send to the app that routed the swap.
//! Every figure is taken from the audit record; nothing is computed here but sums the record holds.

use serde_json::Value;

use crate::{
    audit::{USDC, USDT},
    ledger,
    tx::SOL,
};

/// `1234567.5` as `1,234,567.50`.
fn grouped(value: f64, decimals: usize) -> String {
    let text = format!("{:.*}", decimals, value.abs());
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

fn usd(value: f64) -> String {
    format!("{}${}", if value < 0.0 { "-" } else { "" }, grouped(value, 2))
}

/// An amount with up to nine decimals, the trailing zeros dropped.
fn amount(value: f64) -> String {
    let text = grouped(value, 9);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn asset(value: f64, mint: &str) -> String {
    match mint {
        SOL => format!("{} SOL", amount(value)),
        USDC => format!("{} USDC", amount(value)),
        USDT => format!("{} USDT", amount(value)),
        _ => format!("{} of token {mint}", amount(value)),
    }
}

/// Civil date and time of unix seconds, UTC (Howard Hinnant's algorithm): there is no date crate.
pub(crate) fn civil(ts: i64) -> (i64, i64, i64, i64, i64, i64) {
    let (days, secs) = (ts.div_euclid(86_400), ts.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + (m <= 2) as i64, m, d, secs / 3_600, secs % 3_600 / 60, secs % 60)
}

fn clock(ts: i64) -> String {
    let (.., h, min, _) = civil(ts);
    format!("{h:02}:{min:02} UTC")
}

/// The claim text of an audit record (the audit's JSON plus `programs`), or `None` unless its verdict
/// is `off_market`.
pub fn text(record: &Value) -> Option<String> {
    if record["verdict"] != "off_market" {
        return None;
    }
    let costs = &record["costs"];
    let number = |v: &Value| v.as_f64();
    let list = |key: &str| record[key].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let price = |mint: &str| if mint == USDC || mint == USDT { Some(1.0) } else { list("references").iter().find(|r| r["mint"] == mint).and_then(|r| r["close"].as_f64()) };
    let signature = record["signature"].as_str()?;
    let (y, mo, d, h, mi, s) = civil(record["timestamp"].as_i64()?);
    let router = ledger::router_of(record);
    let role = if router["kind"] == "relayer" { "App" } else { "Router" };
    let router = router["name"].as_str().or(router["program"].as_str()).unwrap_or("unknown");

    let mut out = format!("Swap {signature}\n{y}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC. Wallet {}. {role}: {router}.", record["wallet"].as_str()?);
    if let Some(relayer) = record["relayer"].as_str() {
        out.push_str(&format!(" Sent by relayer {relayer}."));
    }

    out.push_str("\n\nWent in\n");
    for g in list("gave") {
        let (value, mint) = (number(&g["amount"])?, g["mint"].as_str()?);
        out.push_str(&format!("- {}, worth {}\n", asset(value, mint), usd(value * price(mint)?)));
    }
    if record["network_fee_lamports"].as_u64().is_some_and(|l| l > 0) {
        out.push_str(&format!("- Network fee, {}\n", usd(number(&costs["network_fee_usd"])?)));
    }
    for (key, label) in [("tips", "Tip"), ("side_payments", "Side payment")] {
        for p in list(key) {
            out.push_str(&format!("- {label}, {} to {}, {}\n", asset(p["lamports"].as_u64()? as f64 / 1e9, SOL), p["receiver"].as_str()?, usd(number(&p["usd"])?)));
        }
    }
    for p in list("token_side_payments") {
        out.push_str(&format!("- Side payment, {} to {}, {}\n", asset(number(&p["amount"])?, p["mint"].as_str()?), p["receiver"].as_str()?, usd(number(&p["usd"])?)));
    }
    out.push_str(&format!("Total {}\n\nCame back\n", usd(number(&costs["gave_usd"])?)));
    for g in list("got") {
        let (value, mint) = (number(&g["amount"])?, g["mint"].as_str()?);
        out.push_str(&format!("- {}, worth {}\n", asset(value, mint), usd(value * price(mint)?)));
    }
    for p in list("delivered") {
        out.push_str(&format!("- {} of it went on to {} in the same transaction.\n", asset(number(&p["amount"])?, p["mint"].as_str()?), p["receiver"].as_str()?));
    }
    out.push_str(&format!("Total {}\n\n", usd(number(&costs["got_usd"])?)));

    out.push_str(&format!(
        "Short by {}, {:.2}% of what went in, at the market price in the minute before the swap.\nShort by {}, {:.2}%, at the market price in the minute after it.\nOn both sides of the swap it came back at least {:.2}% under the market.\n\n",
        usd(number(&costs["cost_usd"])?),
        number(&costs["cost_pct"])?,
        usd(number(&costs["cost_after_usd"])?),
        number(&costs["cost_after_pct"])?,
        number(&costs["floor_pct"])?,
    ));

    out.push_str("Reference prices: closes of Coingecko onchain minute candles.\n");
    let mut references: Vec<&Value> = list("references").iter().collect();
    references.sort_by_key(|r| r["mint"] == SOL);
    for before in references {
        let mint = before["mint"].as_str()?;
        let after = list("after_references").iter().find(|a| a["mint"] == mint)?;
        let name = if mint == SOL { "SOL" } else { mint };
        out.push_str(&format!(
            "- {name}: ${:.8} at {}, ${:.8} at {}\n",
            number(&before["close"])?,
            clock(before["candle_ts"].as_i64()?),
            number(&after["close"])?,
            clock(after["candle_ts"].as_i64()?)
        ));
    }
    out.push_str(&format!("USDC and USDT are taken at $1.00.\n\nTransaction: https://solscan.io/tx/{signature}\nData by Coingecko API.\n"));
    Some(out)
}
