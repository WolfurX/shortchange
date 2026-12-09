//! The MCP endpoint: Shortchange as tools another agent can call after it trades. JSON-RPC over
//! HTTP, one request per POST, no session, no stream. It answers the `initialize` handshake of the
//! 2025 revisions and the `server/discover` call of 2026-07-28. Nothing here calls the network.

use serde_json::{Value, json};

const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const CURRENT: &str = "2026-07-28";
const INSTRUCTIONS: &str = "Shortchange audits Solana swaps after the fact against Coingecko minute candles. After a swap, call audit_swap with its signature: it returns what went in, what came back, the cost against the market a minute before and a minute after, and a verdict. Every figure comes from the transaction and the candles.";

fn info() -> Value {
    json!({"name": "shortchange", "title": "Shortchange", "version": env!("CARGO_PKG_VERSION")})
}

/// The tools, as `tools/list` gives them.
pub fn tools() -> Value {
    json!([
        {
            "name": "audit_swap",
            "title": "Audit one swap",
            "description": "Audit one Solana swap transaction after it landed. Returns what the owner of the funds gave (input, network fee, tips, side payments with their receivers) and got, both valued in USD at the Coingecko minute candle before the swap and again at the one after, the cost in USD and percent, the reference prices used, the router program, and a verdict: in_line, off_market (3% or more under the market on both sides), unsteady_market (the reference moved more than 10% around the swap), above_market (10% or more above the market on both sides: more than a swap is in the transaction, or the reference is not the price it traded at), one_sided, no_reference or token_for_token. Only in_line and off_market are judgments on the fill. For off_market the field claim holds the evidence as plain text.",
            "inputSchema": {"type": "object", "properties": {"signature": {"type": "string", "description": "The transaction signature, base58."}}, "required": ["signature"], "additionalProperties": false}
        },
        {
            "name": "audit_wallet",
            "title": "Audit a wallet's recent swaps",
            "description": "Audit the newest swaps (60 at most) of a Solana wallet over the last 7 days, including swaps a relayer sent for it. Returns totals (swaps judged, volume in USD, cost as a share of volume, median cost, how many were far off the market) and one line per swap with its signature, verdict and cost. Use audit_swap on a signature for the full evidence.",
            "inputSchema": {"type": "object", "properties": {"wallet": {"type": "string", "description": "The wallet address, base58."}}, "required": ["wallet"], "additionalProperties": false}
        },
        {
            "name": "swap_cost_ledger",
            "title": "Read the swap cost ledger",
            "description": "The running ledger of sampled Solana swaps from Coingecko's trending pools: what swaps cost against the market per router program and per fee account, the totals, and the fills furthest off the market.",
            "inputSchema": {"type": "object", "additionalProperties": false}
        }
    ])
}

/// The response to one JSON-RPC message, or `None` for a notification. `call` runs a tool by name
/// with its arguments; its error is the tool's failure, told to the model as text.
pub fn handle(request: &Value, call: &dyn Fn(&str, &Value) -> Result<Value, String>) -> Option<Value> {
    let id = request.get("id").filter(|id| !id.is_null())?;
    let done = |result: Value| Some(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    let failed = |code: i64, message: String| Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    let params = &request["params"];
    match request["method"].as_str().unwrap_or("") {
        "initialize" => {
            let version = params["protocolVersion"].as_str().filter(|v| LEGACY.contains(v)).unwrap_or(LEGACY[0]);
            done(json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": info(), "instructions": INSTRUCTIONS}))
        }
        "server/discover" => done(json!({
            "resultType": "complete",
            "supportedVersions": [CURRENT, LEGACY[0], LEGACY[1], LEGACY[2]],
            "capabilities": {"tools": {}},
            "_meta": {"io.modelcontextprotocol/serverInfo": info()},
            "instructions": INSTRUCTIONS,
            "ttlMs": 3_600_000,
            "cacheScope": "public"
        })),
        "ping" => done(json!({})),
        "tools/list" => done(json!({"resultType": "complete", "tools": tools(), "ttlMs": 3_600_000, "cacheScope": "public"})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            if !tools().as_array().is_some_and(|t| t.iter().any(|tool| tool["name"] == name)) {
                return failed(-32602, format!("Unknown tool: {name}"));
            }
            match call(name, &params["arguments"]) {
                Ok(value) => done(json!({"resultType": "complete", "content": [{"type": "text", "text": value.to_string()}], "structuredContent": value, "isError": false})),
                Err(e) => done(json!({"resultType": "complete", "content": [{"type": "text", "text": e}], "isError": true})),
            }
        }
        method => failed(-32601, format!("Method not found: {method}")),
    }
}
