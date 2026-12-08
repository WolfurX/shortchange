//! The site: one page that shows the ledger or a wallet's audit, and the two JSON routes it reads.

use std::{
    cmp::Reverse,
    env,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};

use crate::{
    audit::{self, Audit, Candle},
    cg, ledger, rpc,
    tx::{self, SOL},
};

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

/// Audits the wallet's swaps of the last `days` days (the first `newest` signatures when given) and hands
/// each audit to `each` as it is made. Returns the number of signatures and of transactions that were not
/// the wallet's swap.
pub fn audit_wallet(cg: &cg::Client, rpc: &rpc::Client, wallet: &str, days: i64, newest: Option<usize>, mut each: impl FnMut(&Audit)) -> Result<(usize, u32), String> {
    let to = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as i64;
    let mut signatures = cg.wallet_signatures(wallet, to - days * 86_400, to)?;
    if let Some(newest) = newest {
        signatures.truncate(newest);
    }
    let parsed = rpc.parsed(&signatures)?;

    let mut skipped = 0;
    for transaction in &parsed {
        let Some(effect) = tx::effect(transaction, wallet) else {
            skipped += 1;
            continue;
        };
        let start = audit::minute_start(effect.timestamp);
        let fetch = |mint: &str| -> Vec<Candle> {
            cg.token_candles(mint, start).unwrap_or_else(|e| {
                eprintln!("{e}");
                Vec::new()
            })
        };
        let sol = fetch(SOL);
        each(&audit::audit(&effect, |mint| fetch(mint), &sol));
    }
    Ok((signatures.len(), skipped))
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
/// Wallets audited lately, with when and the answer.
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
        p if p.starts_with("/w/") => reply(page, 200, "text/html; charset=utf-8"),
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
