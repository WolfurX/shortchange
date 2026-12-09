//! The ledger: what swaps cost per router program and per fee account, from the sampler's JSONL file.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

use serde_json::{Map, Value, json};

/// Programs every swap runs through whatever the router: they say nothing about who routed it.
const INFRASTRUCTURE: [&str; 6] = [
    "11111111111111111111111111111111",
    "ComputeBudget111111111111111111111111111111",
    "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
    "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
    "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
    // Lighthouse: asserts on balances after the swap, routes nothing.
    "L2TExMFKdjpN9kozasaurPirfHy9P8sbXoAN1qA3S95",
];

/// Names of programs, relayers and fee accounts, each checked against the source `sources` gives for
/// it. Nothing is named that is not in this file.
const LABELS: &str = include_str!("../labels.json");

/// The records of a ledger file, one JSON object per line.
pub fn read(path: &Path) -> Result<Vec<Value>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // The sampler appends while the site reads: text after the last newline is a line still being written.
    let whole = text.rfind('\n').map_or("", |end| &text[..end]);
    whole
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("{} line {}: {e}", path.display(), i + 1)))
        .collect()
}

/// The records of a ledger file with only what `aggregate`, `sample` and `worst` read, so a file of
/// many thousands of lines stays small in memory: a record far off the market is kept whole (the
/// page shows its evidence), every other one keeps its verdict, wallet, router, costs and side payments.
pub fn read_slim(path: &Path) -> Result<Vec<Value>, String> {
    let labels: Value = serde_json::from_str(LABELS).unwrap_or(Value::Null);
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let (mut records, mut line, mut number) = (Vec::new(), String::new(), 0);
    loop {
        line.clear();
        number += 1;
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) if !line.ends_with('\n') => break, // a line still being written
            Ok(_) if line.trim().is_empty() => continue,
            Ok(_) => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        let record: Value = serde_json::from_str(&line).map_err(|e| format!("{} line {number}: {e}", path.display()))?;
        if record["verdict"] == "off_market" {
            records.push(record);
            continue;
        }
        let mut slim = Map::new();
        for key in ["verdict", "wallet", "relayer", "timestamp", "skipped"] {
            if let Some(value) = record.get(key) {
                slim.insert(key.into(), value.clone());
            }
        }
        if record["verdict"] == "in_line" {
            // Only the program the record is filed under: `router` finds it again as the first.
            if let Some((address, "programs")) = router(&record, &labels) {
                slim.insert("programs".into(), json!([address]));
            }
            let costs: Map<String, Value> = ["gave_usd", "cost_usd", "cost_pct", "side_payments_usd", "execution_shortfall_usd"]
                .iter()
                .filter_map(|key| Some((key.to_string(), record["costs"].get(*key)?.clone())))
                .collect();
            slim.insert("costs".into(), costs.into());
            for key in ["side_payments", "token_side_payments"] {
                let paid: Vec<Value> = record[key].as_array().into_iter().flatten().map(|p| json!({"receiver": p["receiver"], "usd": p["usd"]})).collect();
                if !paid.is_empty() {
                    slim.insert(key.into(), paid.into());
                }
            }
        }
        records.push(slim.into());
    }
    Ok(records)
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(values[n / 2]),
        _ => Some((values[n / 2 - 1] + values[n / 2]) / 2.0),
    }
}

fn distinct(records: &[&Value]) -> usize {
    let mut wallets: Vec<&str> = records.iter().filter_map(|r| r["wallet"].as_str()).collect();
    wallets.sort_unstable();
    wallets.dedup();
    wallets.len()
}

/// The figures every row carries, over records with a verdict on the price.
fn stats(records: &[&Value]) -> Map<String, Value> {
    let sum = |key: &str| records.iter().filter_map(|r| r["costs"][key].as_f64()).sum::<f64>();
    let volume = sum("gave_usd");
    let share = |key: &str| if volume > 0.0 { json!(sum(key) / volume * 100.0) } else { Value::Null };
    let mut row = Map::new();
    row.insert("swaps".into(), records.len().into());
    row.insert("wallets".into(), distinct(records).into());
    row.insert("volume_usd".into(), volume.into());
    row.insert("median_cost_pct".into(), median(records.iter().filter_map(|r| r["costs"]["cost_pct"].as_f64()).collect()).into());
    row.insert("cost_share_pct".into(), share("cost_usd"));
    row.insert("side_payment_share_pct".into(), share("side_payments_usd"));
    row.insert("shortfall_share_pct".into(), share("execution_shortfall_usd"));
    row.insert("off_market".into(), records.iter().filter(|r| r["verdict"] == "off_market").count().into());
    row
}

/// A receiver whose typical take is under this share of the swap is collecting dust, not a cut.
const MIN_SHARE_PCT: f64 = 0.05;

/// Who a record's swap is filed under, with the label group that names it: a relayer with a name
/// (an app that sends its users' swaps, through whichever router), else the first program that is
/// not infrastructure.
fn router<'a>(record: &'a Value, labels: &Value) -> Option<(&'a str, &'static str)> {
    if let Some(relayer) = record["relayer"].as_str().filter(|r| labels["relayers"][*r].is_string()) {
        return Some((relayer, "relayers"));
    }
    let program = record["programs"].as_array()?.iter().filter_map(Value::as_str).find(|p| !INFRASTRUCTURE.contains(p))?;
    Some((program, "programs"))
}

/// The record's router as `program` (the address it is filed under), `kind` (`program` or `relayer`)
/// and its checked `name`, each null when there is none.
pub fn router_of(record: &Value) -> Value {
    let labels: Value = serde_json::from_str(LABELS).unwrap_or(Value::Null);
    match router(record, &labels) {
        Some((address, group)) => json!({"program": address, "kind": group.trim_end_matches('s'), "name": labels[group][address]}),
        None => json!({"program": null, "kind": null, "name": null}),
    }
}

/// Every side payment of a record (SOL and token) as (receiver, usd).
fn side_payments(record: &Value) -> Vec<(&str, f64)> {
    ["side_payments", "token_side_payments"]
        .iter()
        .flat_map(|key| record[*key].as_array().into_iter().flatten())
        .filter_map(|p| Some((p["receiver"].as_str()?, p["usd"].as_f64()?)))
        .collect()
}

/// `totals`, `routers` and `fee_accounts` of the records. Only records judged `in_line` or `off_market`
/// count: the rest have no reference on both sides, or one that moved too far; a fee account is
/// listed when `min_wallets` distinct wallets paid it and its median take is at least `MIN_SHARE_PCT`.
pub fn aggregate(records: &[Value], min_wallets: usize) -> Value {
    let labels: Value = serde_json::from_str(LABELS).unwrap_or(Value::Null);
    let name = |group: &str, key: &str| labels[group][key].clone();
    let counted: Vec<&Value> = records.iter().filter(|r| r["verdict"] == "in_line" || r["verdict"] == "off_market").collect();

    let mut programs: Vec<(&str, &str, Vec<&Value>)> = Vec::new();
    for record in &counted {
        let Some((address, group)) = router(record, &labels) else { continue };
        match programs.iter_mut().find(|p| p.0 == address) {
            Some(p) => p.2.push(record),
            None => programs.push((address, group, vec![record])),
        }
    }
    programs.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.cmp(b.0)));
    let routers: Vec<Value> = programs
        .iter()
        .map(|(address, group, swaps)| {
            let mut row = stats(swaps);
            row.insert("program".into(), json!(address));
            row.insert("kind".into(), json!(group.trim_end_matches('s')));
            row.insert("name".into(), name(group, address));
            Value::Object(row)
        })
        .collect();

    // Per receiver: the swaps that paid it, each with the USD paid and its share of what the wallet gave.
    let mut receivers: Vec<(&str, Vec<(&Value, f64)>)> = Vec::new();
    for record in &counted {
        let mut paid: Vec<(&str, f64)> = Vec::new();
        for (receiver, usd) in side_payments(record) {
            match paid.iter_mut().find(|p| p.0 == receiver) {
                Some(p) => p.1 += usd,
                None => paid.push((receiver, usd)),
            }
        }
        for (receiver, usd) in paid {
            match receivers.iter_mut().find(|r| r.0 == receiver) {
                Some(r) => r.1.push((record, usd)),
                None => receivers.push((receiver, vec![(record, usd)])),
            }
        }
    }
    let mut fee_accounts: Vec<(&str, Vec<(&Value, f64)>)> =
        receivers.into_iter().filter(|(_, swaps)| distinct(&swaps.iter().map(|s| s.0).collect::<Vec<_>>()) >= min_wallets).collect();
    fee_accounts.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    let fee_accounts: Vec<Value> = fee_accounts
        .iter()
        .filter_map(|(receiver, swaps)| {
            let shares = swaps.iter().filter_map(|(r, usd)| Some(usd / r["costs"]["gave_usd"].as_f64().filter(|g| *g > 0.0)? * 100.0)).collect();
            let median_share_pct = median(shares).filter(|share| *share >= MIN_SHARE_PCT)?;
            Some(json!({
                "receiver": receiver,
                "name": name("fee_accounts", receiver),
                "swaps": swaps.len(),
                "wallets": distinct(&swaps.iter().map(|s| s.0).collect::<Vec<_>>()),
                "total_usd": swaps.iter().map(|s| s.1).sum::<f64>(),
                "median_share_pct": median_share_pct,
            }))
        })
        .collect();

    json!({"totals": Value::Object(stats(&counted)), "routers": routers, "fee_accounts": fee_accounts})
}

/// What the file holds: its lines, how many could be judged (and how many of those a relayer sent
/// for the owner of the funds), and the first and last swap in it.
pub fn sample(records: &[Value]) -> Value {
    let timestamps = || records.iter().filter_map(|r| r["timestamp"].as_i64());
    let counted = || records.iter().filter(|r| r["verdict"] == "in_line" || r["verdict"] == "off_market");
    json!({
        "lines": records.len(),
        "counted": counted().count(),
        "relayed": counted().filter(|r| r["relayer"].is_string()).count(),
        "unsteady_market": records.iter().filter(|r| r["verdict"] == "unsteady_market").count(),
        "above_market": records.iter().filter(|r| r["verdict"] == "above_market").count(),
        "skipped": records.iter().filter(|r| r["skipped"].is_string()).count(),
        "no_reference": records.iter().filter(|r| r["verdict"] == "no_reference").count(),
        "first_swap_ts": timestamps().min(),
        "last_swap_ts": timestamps().max(),
    })
}

/// The off-market records by their floor cost in USD, largest first, at most `limit`: each the whole
/// record plus `router` (`program`, `name`) and `floor_usd`.
pub fn worst(records: &[Value], limit: usize) -> Vec<Value> {
    let mut listed: Vec<(f64, &Value)> = records
        .iter()
        .filter(|r| r["verdict"] == "off_market")
        .filter_map(|r| {
            // The floor in USD is the cost on the side with the smaller percentage.
            let c = &r["costs"];
            let after_is_floor = c["cost_after_pct"].as_f64()? < c["cost_pct"].as_f64()?;
            Some((c[if after_is_floor { "cost_after_usd" } else { "cost_usd" }].as_f64()?, r))
        })
        .collect();
    listed.sort_by(|a, b| b.0.total_cmp(&a.0));
    listed
        .into_iter()
        .take(limit)
        .map(|(floor_usd, record)| {
            let mut row = record.clone();
            row["router"] = router_of(record);
            row["floor_usd"] = json!(floor_usd);
            row
        })
        .collect()
}
