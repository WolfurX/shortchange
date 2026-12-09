//! The site: one page that shows the ledger, a wallet's audit or one swap's, the JSON routes it reads,
//! and the MCP endpoint that offers the same audits to other agents.

use std::{
    cmp::Reverse,
    collections::HashMap,
    env,
    io::Read,
    path::Path,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};

use crate::{
    audit::{self, Audit, Candle},
    anchor, cg, claim, guard, ledger, mcp, rpc,
    tx::{self, SOL},
};

/// Audits one client address may start in `AUDIT_WINDOW`. Answers still kept are not counted.
const AUDITS: usize = 20;
const AUDIT_WINDOW: Duration = Duration::from_secs(600);
const TOO_MANY: &str = "too many audits from this address in the last 10 minutes; try again a little later";
/// The server's caps on calls to the two paid APIs per UTC day. Coingecko's key allows 500,000 a
/// month; the sampler stops at its own share so audits on request are still answered.
const COINGECKO_CALLS: u32 = 10_000;
pub const SAMPLER_CALLS: u32 = 6_000;
const HELIUS_REQUESTS: u32 = 1_500;
const ANCHORS_SHOWN: usize = 5;
/// The largest MCP message read, in bytes.
const MCP_BODY: u64 = 65_536;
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
/// The ledger page's JSON. Worked out again only when the file has grown, and by one request at a
/// time: the others wait for that answer instead of each reading the whole file.
fn ledger_json(path: &Path) -> Result<Value, String> {
    static LAST: Mutex<Option<(u64, Value)>> = Mutex::new(None);
    let size = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, body)) = last.as_ref().filter(|(at, _)| *at == size) {
        return Ok(body.clone());
    }
    let records = ledger::read_slim(path)?;
    let mut out = ledger::aggregate(&records, MIN_WALLETS);
    out["sample"] = ledger::sample(&records);
    out["worst"] = ledger::worst(&records, WORST_FILLS).into();
    *last = Some((size, out.clone()));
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

/// An audit record as one line of a tool answer: the swap, its verdict and its cost, without the
/// references and the evidence (`audit_swap` gives those for one signature).
pub fn swap_line(record: &Value) -> Value {
    let costs = &record["costs"];
    let mut line = json!({"router": ledger::router_of(record)});
    for key in ["signature", "timestamp", "wallet", "relayer", "verdict", "gave", "got"] {
        line[key] = record[key].clone();
    }
    for key in ["gave_usd", "got_usd", "cost_usd", "cost_pct", "cost_after_pct", "floor_pct", "side_payments_usd"] {
        line[key] = costs[key].clone();
    }
    line
}

/// Counts one audit for the client address, or refuses it.
fn audit_allowed(who: &str) -> bool {
    static SEEN: LazyLock<Mutex<guard::Limiter>> = LazyLock::new(|| Mutex::new(guard::Limiter::new(AUDITS, AUDIT_WINDOW)));
    SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).allow(who, Instant::now())
}

/// The shared key of the front this server sits behind, when `SHORTCHANGE_ORIGIN_KEY` is set.
fn origin_key() -> Option<&'static str> {
    static KEY: LazyLock<Option<String>> = LazyLock::new(|| env::var("SHORTCHANGE_ORIGIN_KEY").ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()));
    KEY.as_deref()
}

fn header<'a>(request: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// The address a request is counted under. Only a front that got past the origin key names the caller.
fn client(request: &tiny_http::Request) -> String {
    let named = origin_key().and(header(request, "x-shortchange-client"));
    guard::client_of(named, request.remote_addr().map(|a| a.ip()), header(request, "x-forwarded-for"))
}

/// Runs one MCP tool. An error is the tool's failure in words the calling model can act on.
fn tool(name: &str, arguments: &Value, ledger: &Path, who: &str) -> Result<Value, String> {
    if name != "swap_cost_ledger" && !audit_allowed(who) {
        return Err(TOO_MANY.to_string());
    }
    match name {
        "audit_swap" => {
            let signature = arguments["signature"].as_str().filter(|s| valid_signature(s)).ok_or("signature must be a Solana transaction signature: 64 to 88 base58 characters")?;
            audit_swap(&cg::Client::from_env()?, &rpc::Client::from_env()?, signature).map_err(|(_, e)| scrubbed(e))
        }
        "audit_wallet" => {
            let wallet = arguments["wallet"].as_str().filter(|w| valid_address(w)).ok_or("wallet must be a Solana address: 32 to 44 base58 characters")?;
            let mut body = audit_json(wallet).map_err(scrubbed)?;
            body["swaps"] = body["swaps"].as_array().into_iter().flatten().map(swap_line).collect();
            Ok(body)
        }
        _ => {
            let mut body = ledger_json(ledger)?;
            for (key, most) in [("routers", 15), ("fee_accounts", 15), ("worst", 10)] {
                if let Some(rows) = body[key].as_array_mut() {
                    rows.truncate(most);
                }
            }
            body["worst"] = body["worst"].as_array().into_iter().flatten().map(swap_line).collect();
            Ok(body)
        }
    }
}

/// `/mcp`: one JSON-RPC message per POST, answered as plain JSON.
fn mcp_reply(request: &mut tiny_http::Request, ledger: &Path) -> Reply {
    if *request.method() != tiny_http::Method::Post {
        return reply("POST one JSON-RPC message", 405, "text/plain").with_header(tiny_http::Header::from_bytes("allow", "POST").expect("ascii header"));
    }
    // A browser page on another site must not drive this endpoint: an Origin, when sent, has to be the host itself.
    // Behind the keyed front the public host is the one the front names.
    let host = origin_key().and(header(request, "x-shortchange-host")).or(header(request, "host"));
    if let Some(origin) = header(request, "origin")
        && Some(origin.split("://").nth(1).unwrap_or("")) != host
    {
        return reply("origin not allowed", 403, "text/plain");
    }
    let mut body = String::new();
    let mut reader = request.as_reader();
    if (&mut reader).take(MCP_BODY + 1).read_to_string(&mut body).is_err() || body.len() as u64 > MCP_BODY {
        return reply("the message is too large or not text", 413, "text/plain");
    }
    let message: Value = match serde_json::from_str::<Value>(&body) {
        Ok(v) if v.is_object() => v,
        _ => return json_reply(&json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "the body must be one JSON-RPC message"}}), 400),
    };
    let who = client(request);
    match mcp::handle(&message, &|name: &str, arguments: &Value| tool(name, arguments, ledger, &who)) {
        Some(response) => json_reply(&response, 200),
        None => reply("", 202, "text/plain"),
    }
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
            Ok(mut body) => {
                // The newest fingerprints sent to Solana, newest first.
                body["anchors"] = anchor::read(&anchor::file_beside(ledger)).into_iter().rev().take(ANCHORS_SHOWN).collect();
                json_reply(&body, 200)
            }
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
            if !audit_allowed(&client(request)) {
                return json_reply(&json!({"error": TOO_MANY}), 429);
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
            if !audit_allowed(&client(request)) {
                return json_reply(&json!({"error": TOO_MANY}), 429);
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
pub fn run(bind: &str, port: u16, ledger: &Path, dev: bool) -> Result<(), String> {
    cg::CALLS.set_limit(COINGECKO_CALLS);
    rpc::CALLS.set_limit(HELIUS_REQUESTS);
    let addr = format!("{bind}:{port}");
    let server = Arc::new(tiny_http::Server::http(&addr).map_err(|e| format!("{addr}: {e}"))?);
    let page: Arc<String> = Arc::new(if dev { INDEX.replacen("</head>", &format!("{DEV_HOOK}</head>"), 1) } else { INDEX.to_string() });
    let kept: Arc<Kept> = Arc::new(Mutex::new(Vec::new()));
    eprintln!("serving http://{addr}");
    // An audit takes many seconds; the other workers keep answering the ledger meanwhile.
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (server, page, kept, ledger) = (server.clone(), page.clone(), kept.clone(), ledger.to_path_buf());
            thread::spawn(move || {
                while let Ok(mut request) = server.recv() {
                    let response = if !guard::admitted(origin_key(), header(&request, "x-shortchange-origin")) {
                        reply("forbidden", 403, "text/plain")
                    } else if request.url() == "/ledger.jsonl" && *request.method() == tiny_http::Method::Get {
                        // The whole file, streamed: what the fingerprints on Solana are checked against.
                        let _ = match std::fs::File::open(&ledger) {
                            Ok(file) if audit_allowed(&client(&request)) => request.respond(tiny_http::Response::from_file(file).with_header(tiny_http::Header::from_bytes("content-type", "application/x-ndjson").expect("ascii header"))),
                            Ok(_) => request.respond(json_reply(&json!({"error": TOO_MANY}), 429)),
                            Err(_) => request.respond(reply("not found", 404, "text/plain")),
                        };
                        continue;
                    } else if request.url().split('?').next() == Some("/mcp") {
                        mcp_reply(&mut request, &ledger)
                    } else {
                        respond(&request, &ledger, &page, dev, &kept)
                    };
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
