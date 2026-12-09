//! The sampler: recent swaps from trending pools, audited and appended to the JSONL ledger.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::SystemTime,
};

use serde_json::Value;

use crate::{
    audit::{self, Candle},
    cg, rpc,
    tx::{self, SOL},
};

/// A trade younger than this has no candle after its minute yet.
const MIN_AGE_S: i64 = 240;
const MIN_VOLUME_USD: f64 = 10.0;

/// Days from 1970-01-01 to a civil date (Howard Hinnant's algorithm): there is no date crate.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Unix seconds of a UTC timestamp like `2026-12-08T02:17:05Z`.
pub fn parse_iso(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    ((1..=12).contains(&m) && (1..=31).contains(&day) && h < 24 && min < 60 && sec < 61).then(|| days_from_civil(y, m, day) * 86_400 + h * 3_600 + min * 60 + sec)
}

/// Signatures already in the ledger file; empty when there is no file yet.
fn known_signatures(path: &Path) -> Result<HashSet<String>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    Ok(text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|v| v["signature"].as_str().map(str::to_string)).collect())
}

struct Pick {
    pool: String,
    signature: String,
    wallet: String,
    sampled_at: i64,
}

/// Samples up to `per_pool` swaps from each of the first `pools` trending pools and appends their audits to
/// `ledger`. Returns the summary line.
pub fn run(cg: &cg::Client, rpc: &rpc::Client, pools: usize, per_pool: usize, ledger: &Path) -> Result<String, String> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as i64;
    let mut seen = known_signatures(ledger)?;
    let trending = cg.trending_pools()?;

    let mut picks: Vec<Pick> = Vec::new();
    let mut pool_count = 0;
    for pool in trending.iter().take(pools) {
        pool_count += 1;
        let trades = match cg.pool_trades(pool) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        let mut rows: Vec<(i64, String, String)> = trades
            .iter()
            .filter_map(|t| {
                let ts = parse_iso(t["block_timestamp"].as_str()?)?;
                let volume: f64 = t["volume_in_usd"].as_str().and_then(|v| v.parse().ok()).or_else(|| t["volume_in_usd"].as_f64())?;
                (now - ts >= MIN_AGE_S && volume >= MIN_VOLUME_USD).then(|| (ts, t["tx_hash"].as_str().unwrap_or("").to_string(), t["tx_from_address"].as_str().unwrap_or("").to_string()))
            })
            .filter(|(_, hash, from)| !hash.is_empty() && !from.is_empty())
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        let mut taken = 0;
        for (_, signature, wallet) in rows {
            if taken == per_pool {
                break;
            }
            if seen.insert(signature.clone()) {
                picks.push(Pick { pool: pool.clone(), signature, wallet, sampled_at: now });
                taken += 1;
            }
        }
    }

    Ok(format!("{pool_count} pools, {}", audit_picks(cg, rpc, &picks, ledger)?))
}

/// Audits again every swap of the ledger file `from` (after a change to the parser or the rules) and
/// appends the results to `ledger`, leaving out what `ledger` already holds. Returns the summary line.
pub fn reaudit(cg: &cg::Client, rpc: &rpc::Client, from: &Path, ledger: &Path) -> Result<String, String> {
    let seen = known_signatures(ledger)?;
    let text = fs::read_to_string(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let picks: Vec<Pick> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let text = |key: &str| v[key].as_str().map(str::to_string);
            Some(Pick { pool: text("pool")?, signature: text("signature")?, wallet: text("wallet")?, sampled_at: v["sampled_at"].as_i64()? })
        })
        .filter(|p| !seen.contains(&p.signature))
        .collect();
    audit_picks(cg, rpc, &picks, ledger)
}

/// Fetches and audits `picks` and appends a line for each to `ledger`. Returns the counts.
fn audit_picks(cg: &cg::Client, rpc: &rpc::Client, picks: &[Pick], ledger: &Path) -> Result<String, String> {
    let signatures: Vec<String> = picks.iter().map(|p| p.signature.clone()).collect();
    let parsed = rpc.parsed(&signatures)?;
    let by_signature: HashMap<&str, &Value> = parsed.iter().filter_map(|t| Some((t["signature"].as_str()?, t))).collect();

    // A sender with no swap of its own may have relayed someone else's: ask the node who else signed.
    let no_swap: Vec<String> = picks
        .iter()
        .filter(|p| by_signature.get(p.signature.as_str()).is_some_and(|t| t["transactionError"].is_null() && tx::effect(t, &p.wallet).is_none()))
        .map(|p| p.signature.clone())
        .collect();
    let signers = if no_swap.is_empty() { HashMap::new() } else { rpc.signers(&no_swap)? };

    // Candles by (mint, swap minute start): the same token is often swapped twice in a minute.
    let cache: RefCell<HashMap<(String, i64), Vec<Candle>>> = RefCell::new(HashMap::new());
    let fetch = |mint: &str, start: i64| -> Vec<Candle> {
        let key = (mint.to_string(), start);
        if let Some(c) = cache.borrow().get(&key) {
            return c.clone();
        }
        match cg.token_candles(mint, start) {
            Ok(c) => {
                cache.borrow_mut().insert(key, c.clone());
                c
            }
            Err(e) => {
                eprintln!("{e}");
                Vec::new()
            }
        }
    };

    if let Some(dir) = ledger.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(ledger).map_err(|e| format!("{}: {e}", ledger.display()))?;
    let (mut audited, mut with_costs, mut relayed, mut skipped) = (0, 0, 0, 0);
    for pick in picks {
        // A skipped swap is written down with its reason, so the next run does not pick it again
        // and the ledger can say how much of the sample it could not judge.
        let transaction = by_signature.get(pick.signature.as_str());
        let effect = match transaction {
            None => Err("not_returned"),
            Some(t) if !t["transactionError"].is_null() => Err("failed"),
            Some(t) => tx::effect(t, &pick.wallet).or_else(|| tx::relayed(t, signers.get(&pick.signature)?)).ok_or("not_the_senders_swap"),
        };
        let (Some(transaction), Ok(effect)) = (transaction, &effect) else {
            let line = serde_json::json!({"signature": pick.signature, "wallet": pick.wallet, "pool": pick.pool, "skipped": effect.err(), "sampled_at": pick.sampled_at});
            writeln!(file, "{line}").map_err(|e| format!("{}: {e}", ledger.display()))?;
            skipped += 1;
            continue;
        };
        let start = audit::minute_start(effect.timestamp);
        let sol = fetch(SOL, start);
        let audit = audit::audit(effect, |mint| fetch(mint, start), &sol);
        let mut programs: Vec<&str> = Vec::new();
        for program in transaction["instructions"].as_array().into_iter().flatten().filter_map(|i| i["programId"].as_str()) {
            if !programs.contains(&program) {
                programs.push(program);
            }
        }
        let mut line = audit.to_json();
        line["pool"] = pick.pool.clone().into();
        line["source"] = transaction["source"].clone();
        line["programs"] = programs.into();
        line["sampled_at"] = pick.sampled_at.into();
        writeln!(file, "{line}").map_err(|e| format!("{}: {e}", ledger.display()))?;
        audited += 1;
        with_costs += audit.costs.is_some() as u32;
        relayed += effect.relayer.is_some() as u32;
    }
    Ok(format!("{} swaps picked, {audited} audited ({relayed} sent by a relayer), {with_costs} with costs, {skipped} skipped, appended to {}", picks.len(), ledger.display()))
}

#[cfg(test)]
mod tests {
    use super::parse_iso;

    #[test]
    fn iso_timestamps() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-12-08T02:15:48Z"), Some(1_796_696_148));
        assert_eq!(parse_iso("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(parse_iso("2026-12-08 02:17:05"), None);
    }
}
