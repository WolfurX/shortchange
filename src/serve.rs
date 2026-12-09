//! The site: one page that shows the ledger or a wallet's audit, and the two JSON routes it reads.

use std::{
    cmp::Reverse,
    collections::HashMap,
    env,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};

use crate::{
    audit::{self, Audit, Candle},
    cg, claim, ledger, rpc,
    tx::{self, SOL},
};

/// Coingecko requests in flight at once while a wallet is audited.
const FETCHERS: usize = 6;
const INDEX: &str = include_str!("../site/index.html");
/// The worst-case fixture of the page. Served, and reachable from the page, only with `--dev`.
const WORST: &str = include_str!("../site/worst.json");
/// Put into the page with `--dev` only: `?data=worst` answers the page's two requests from the fixture
/// (`&state=empty`, `one` or `error` picks another state, `&delay=` holds the answer back that many ms).
const DEV_HOOK: &str = r#"<script>
(() => {
  const q = new URLSearchParams(location.search);
  if (q.get('data') !== 'worst') return;
  const real = window.fetch.bind(window);
  window.fetch = async (url) => {
    const all = await (await real('/worst.json')).json();
    const state = q.get('state');
    await new Promise((done) => setTimeout(done, Number(q.get('delay')) || 0));
    if (state === 'error') return new Response(JSON.stringify(all.error), { status: 502 });
    const kind = String(url).startsWith('/api/audit') ? 'audit' : 'ledger';
    return new Response(JSON.stringify(all[state ? `${kind}_${state}` : kind] ?? all[kind]), { status: 200 });
  };
})();
</script>
"#;

/// Fee accounts are listed once this many distinct wallets have paid them.
const MIN_WALLETS: usize = 3;
const WORST_FILLS: usize = 20;
/// A wallet page covers this many days, and at most this many of the newest signatures.
const DAYS: i64 = 7;
const NEWEST: usize = 60;
/// A wallet's audit is kept this long before it is run again.
const KEPT_FOR: Duration = Duration::from_secs(600);

/// Whether `s` can be a Solana address: 32 to 44 base58 characters (no `0`, `O`, `I` or `l`).
pub fn valid_address(s: &str) -> bool {
    (32..=44).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() && !b"0OIl".contains(&b))
}

/// A transaction signature: 64 to 88 base58 characters.
pub fn valid_signature(s: &str) -> bool {
    (64..=88).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() && !b"0OIl".contains(&b))
}

/// The wallet's swaps in `history` (parsed transactions, any order) that another account sent, at or
/// after `from`, leaving out the signatures in `listed`.
pub fn relayed_swaps(history: &[Value], wallet: &str, from: i64, listed: &[String]) -> Vec<tx::Effect> {
    history
        .iter()
        .filter(|t| t["feePayer"].as_str() != Some(wallet) && t["transactionError"].is_null())
        .filter(|t| t["timestamp"].as_i64().is_some_and(|ts| ts >= from))
        .filter(|t| !listed.iter().any(|s| Some(s.as_str()) == t["signature"].as_str()))
        .filter_map(|t| tx::effect(t, wallet))
        .collect()
}

/// Audits the wallet's swaps of the last `days` days (the `newest` of them when given) and hands
/// each audit to `each` as it is made. Returns the number of signatures and of transactions that were not
/// the wallet's swap.
pub fn audit_wallet(cg: &cg::Client, rpc: &rpc::Client, wallet: &str, days: i64, newest: Option<usize>, mut each: impl FnMut(&Audit)) -> Result<(usize, u32), String> {
    let to = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as i64;
    let from = to - days * 86_400;
    let signatures = cg.wallet_signatures(wallet, from, to, newest)?;
    let parsed = rpc.parsed(&signatures)?;

    let mut effects: Vec<tx::Effect> = parsed.iter().filter_map(|t| tx::effect(t, wallet)).collect();
    let skipped = (parsed.len() - effects.len()) as u32;
    // Coingecko lists trades by sender. Swaps a relayer sent for the wallet are in its own history.
    match rpc.history(wallet) {
        Ok(history) => effects.extend(relayed_swaps(&history, wallet, from, &signatures)),
        Err(e) => eprintln!("{e}"),
    }
    if let Some(newest) = newest {
        effects.sort_by_key(|e| Reverse(e.timestamp));
        effects.truncate(newest);
    }

    // Every (asset, swap minute) the audits will ask for, fetched a few at a time: one after another
    // a wallet with 40 swaps waited half a minute.
    let mut wanted: Vec<(&str, i64)> = Vec::new();
    for effect in &effects {
        let start = audit::minute_start(effect.timestamp);
        let mints = effect.gave.iter().chain(&effect.got).map(|a| a.mint.as_str()).chain(effect.token_side_payments.iter().map(|p| p.mint.as_str()));
        for mint in mints.chain([SOL]).filter(|m| *m != audit::USDC && *m != audit::USDT) {
            if !wanted.contains(&(mint, start)) {
                wanted.push((mint, start));
            }
        }
    }
    let next = AtomicUsize::new(0);
    let fetched: Mutex<HashMap<(&str, i64), Vec<Candle>>> = Mutex::new(HashMap::new());
    thread::scope(|scope| {
        for _ in 0..FETCHERS {
            scope.spawn(|| {
                while let Some(&(mint, start)) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                    match cg.token_candles(mint, start) {
                        Ok(candles) => drop(fetched.lock().unwrap_or_else(|p| p.into_inner()).insert((mint, start), candles)),
                        Err(e) => eprintln!("{e}"),
                    }
                }
            });
        }
    });
    let fetched = fetched.into_inner().unwrap_or_else(|p| p.into_inner());

    for effect in &effects {
        let start = audit::minute_start(effect.timestamp);
        let candles = |mint: &str| fetched.get(&(mint, start)).cloned().unwrap_or_default();
        each(&audit::audit(effect, candles, &candles(SOL)));
    }
    Ok((signatures.len(), skipped))
}

/// Audits one transaction as the swap of whoever owns the funds in it: the sender, or the co-signer
/// a relayer sent it for. The audit's JSON plus `programs`, `source`, `router` and, for a fill far off
/// the market, `claim` (the evidence as text). The error carries the HTTP status that fits it.
pub fn audit_swap(cg: &cg::Client, rpc: &rpc::Client, signature: &str) -> Result<Value, (u16, String)> {
    let parsed = rpc.parsed(&[signature.to_string()]).map_err(|e| (502, e))?;
    let transaction = parsed.first().ok_or((404, "no transaction with this signature was found".to_string()))?;
    if !transaction["transactionError"].is_null() {
        return Err((404, "the transaction failed on the chain, so nothing was swapped".to_string()));
    }
    let effect = match tx::effect(transaction, transaction["feePayer"].as_str().unwrap_or("")) {
        Some(effect) => effect,
        None => {
            let signers = rpc.signers(&[signature.to_string()]).map_err(|e| (502, e))?;
            signers.get(signature).and_then(|s| tx::relayed(transaction, s)).ok_or((404, "no swap was found in this transaction".to_string()))?
        }
    };
    let start = audit::minute_start(effect.timestamp);
    let candles = |mint: &str| cg.token_candles(mint, start).unwrap_or_else(|e| {
        eprintln!("{e}");
        Vec::new()
    });
    let sol = candles(SOL);
    let mut record = audit::audit(&effect, candles, &sol).to_json();
    record["programs"] = tx::programs(transaction).into();
    record["source"] = transaction["source"].clone();
    record["router"] = ledger::router_of(&record);
    record["claim"] = claim::text(&record).into();
    Ok(record)
}

/// `/api/ledger`: the aggregate, what the file holds and the worst fills.
fn ledger_json(path: &Path) -> Result<Value, String> {
    let records = ledger::read(path)?;
    let mut out = ledger::aggregate(&records, MIN_WALLETS);
    out["sample"] = ledger::sample(&records);
    out["worst"] = ledger::worst(&records, WORST_FILLS).into();
    Ok(out)
}

/// `/api/audit`: the wallet's swaps, newest first, with the same totals a ledger row carries.
fn audit_json(wallet: &str) -> Result<Value, String> {
    let cg = cg::Client::from_env()?;
    let rpc = rpc::Client::from_env()?;
    let mut swaps: Vec<Value> = Vec::new();
    let (_, skipped) = audit_wallet(&cg, &rpc, wallet, DAYS, Some(NEWEST), |audit| swaps.push(audit.to_json()))?;
    swaps.sort_by_key(|s| Reverse(s["timestamp"].as_i64()));
    let totals = ledger::aggregate(&swaps, 1)["totals"].clone();
    Ok(json!({"wallet": wallet, "days": DAYS, "swaps": swaps, "totals": totals, "skipped": skipped}))
}

/// An upstream error as the page gets it. The clients scrub their keys already; this is the second pass.
fn scrubbed(mut message: String) -> String {
    for name in ["COINGECKO_API_KEY", "HELIUS_API_KEY"] {
        if let Some(key) = env::var(name).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
            message = message.replace(&key, "<key>");
        }
    }
    message
}

type Reply = tiny_http::Response<std::io::Cursor<Vec<u8>>>;
/// Wallets and single swaps audited lately, with when and the answer.
type Kept = Mutex<Vec<(String, Instant, Value)>>;

fn reply(body: impl Into<Vec<u8>>, status: u16, content_type: &str) -> Reply {
    let header = tiny_http::Header::from_bytes("content-type", content_type).expect("ascii header");
    tiny_http::Response::from_data(body).with_status_code(status).with_header(header)
}

fn json_reply(body: &Value, status: u16) -> Reply {
    reply(body.to_string(), status, "application/json")
}

fn respond(request: &tiny_http::Request, ledger: &Path, page: &str, dev: bool, kept: &Kept) -> Reply {
    if !matches!(request.method(), tiny_http::Method::Get | tiny_http::Method::Head) {
        return reply("not found", 404, "text/plain");
    }
    let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
    match path {
        "/" => reply(page, 200, "text/html; charset=utf-8"),
        p if p.starts_with("/w/") || p.starts_with("/s/") => reply(page, 200, "text/html; charset=utf-8"),
        "/api/ledger" => match ledger_json(ledger) {
            Ok(body) => json_reply(&body, 200),
            Err(e) => json_reply(&json!({"error": e}), 500),
        },
        "/api/audit" => {
            let wallet = query.split('&').find_map(|pair| pair.strip_prefix("wallet=")).unwrap_or("");
            if !valid_address(wallet) {
                return json_reply(&json!({"error": "wallet must be a Solana address: 32 to 44 base58 characters"}), 400);
            }
            // The lock is held for the length of an audit: one runs at a time, and a second request for
            // the same wallet finds the first one's answer when its turn comes.
            let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            kept.retain(|(_, at, _)| at.elapsed() < KEPT_FOR);
            if let Some((_, _, body)) = kept.iter().find(|(w, _, _)| w == wallet) {
                return json_reply(body, 200);
            }
            match audit_json(wallet) {
                Ok(body) => {
                    kept.push((wallet.to_string(), Instant::now(), body.clone()));
                    json_reply(&body, 200)
                }
                Err(e) => json_reply(&json!({"error": scrubbed(e)}), 502),
            }
        }
        "/api/swap" => {
            let signature = query.split('&').find_map(|pair| pair.strip_prefix("signature=")).unwrap_or("");
            if !valid_signature(signature) {
                return json_reply(&json!({"error": "signature must be a Solana transaction signature: 64 to 88 base58 characters"}), 400);
            }
            let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            kept.retain(|(_, at, _)| at.elapsed() < KEPT_FOR);
            if let Some((_, _, body)) = kept.iter().find(|(s, _, _)| s == signature) {
                return json_reply(body, 200);
            }
            let clients = cg::Client::from_env().and_then(|cg| Ok((cg, rpc::Client::from_env()?))).map_err(|e| (502, e));
            match clients.and_then(|(cg, rpc)| audit_swap(&cg, &rpc, signature)) {
                Ok(body) => {
                    kept.push((signature.to_string(), Instant::now(), body.clone()));
                    json_reply(&body, 200)
                }
                Err((status, e)) => json_reply(&json!({"error": scrubbed(e)}), status),
            }
        }
        "/worst.json" if dev => reply(WORST, 200, "application/json"),
        _ => reply("not found", 404, "text/plain"),
    }
}

/// Serves the page and its two JSON routes on 127.0.0.1 until the process is stopped.
pub fn run(port: u16, ledger: &Path, dev: bool) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let server = Arc::new(tiny_http::Server::http(&addr).map_err(|e| format!("{addr}: {e}"))?);
    let page: Arc<String> = Arc::new(if dev { INDEX.replacen("</head>", &format!("{DEV_HOOK}</head>"), 1) } else { INDEX.to_string() });
    let kept: Arc<Kept> = Arc::new(Mutex::new(Vec::new()));
    eprintln!("serving http://{addr}");
    // An audit takes many seconds; the other workers keep answering the ledger meanwhile.
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (server, page, kept, ledger) = (server.clone(), page.clone(), kept.clone(), ledger.to_path_buf());
            thread::spawn(move || {
                while let Ok(request) = server.recv() {
                    let response = respond(&request, &ledger, &page, dev, &kept);
                    let _ = request.respond(response);
                }
            })
        })
        .collect();
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}
