//! Helius parsed transactions, a wallet's history, and the signers of a transaction from the Helius
//! RPC node. The key rides in the URL, so it is kept out of every error.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::guard;

/// Requests to Helius today. Without a limit until the server sets one.
pub static CALLS: guard::Daily = guard::Daily::new(u32::MAX);
const URL: &str = "https://api.helius.xyz/v0/transactions";
/// Helius takes at most this many signatures per request.
const BATCH: usize = 100;
const HISTORY_URL: &str = "https://api.helius.xyz/v0/addresses";
const RPC_URL: &str = "https://mainnet.helius-rpc.com/";
/// `getTransaction` calls per RPC request.
const RPC_BATCH: usize = 25;

pub struct Client {
    key: String,
    agent: ureq::Agent,
}

/// One request counted against the day's budget, or the reason it is refused.
fn budget() -> Result<(), String> {
    if CALLS.take(guard::now()) { Ok(()) } else { Err("the day's budget of Helius requests is used up; it starts again at 00:00 UTC".to_string()) }
}

impl Client {
    /// Reads the key from `HELIUS_API_KEY`.
    pub fn from_env() -> Result<Self, String> {
        let key = std::env::var("HELIUS_API_KEY").map_err(|_| "HELIUS_API_KEY is not set".to_string())?;
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        Ok(Client { key: key.trim().to_string(), agent })
    }

    /// The parsed form of each signature that Helius knows, in no promised order.
    pub fn parsed(&self, signatures: &[String]) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        for batch in signatures.chunks(BATCH) {
            budget()?;
            let mut response = self
                .agent
                .post(format!("{URL}?api-key={}", self.key))
                .send_json(json!({"transactions": batch}))
                .map_err(|e| format!("helius transactions: {}", e.to_string().replace(&self.key, "<key>")))?;
            let body: Value = response.body_mut().read_json().map_err(|e| format!("helius transactions: {e}"))?;
            out.extend(body.as_array().cloned().unwrap_or_default());
        }
        Ok(out)
    }

    /// The newest 100 transactions the wallet is part of, parsed.
    pub fn history(&self, wallet: &str) -> Result<Vec<Value>, String> {
        budget()?;
        let mut response = self
            .agent
            .get(format!("{HISTORY_URL}/{wallet}/transactions?api-key={}&limit=100", self.key))
            .call()
            .map_err(|e| format!("helius history: {}", e.to_string().replace(&self.key, "<key>")))?;
        let body: Value = response.body_mut().read_json().map_err(|e| format!("helius history: {e}"))?;
        Ok(body.as_array().cloned().unwrap_or_default())
    }

    /// One JSON-RPC call to the node; the result, or the node's error.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        budget()?;
        let mut response = self
            .agent
            .post(format!("{RPC_URL}?api-key={}", self.key))
            .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .map_err(|e| format!("{method}: {}", e.to_string().replace(&self.key, "<key>")))?;
        let answer: Value = response.body_mut().read_json().map_err(|e| format!("{method}: {e}"))?;
        match answer.get("error") {
            Some(error) => Err(format!("{method}: {error}")),
            None => Ok(answer["result"].clone()),
        }
    }

    /// Who signed each transaction, the sender first. One the node does not return is left out.
    pub fn signers(&self, signatures: &[String]) -> Result<HashMap<String, Vec<String>>, String> {
        let mut out = HashMap::new();
        for batch in signatures.chunks(RPC_BATCH) {
            let calls: Vec<Value> = batch
                .iter()
                .enumerate()
                .map(|(id, s)| json!({"jsonrpc": "2.0", "id": id, "method": "getTransaction", "params": [s, {"encoding": "json", "maxSupportedTransactionVersion": 1}]}))
                .collect();
            budget()?;
            let mut response = self
                .agent
                .post(format!("{RPC_URL}?api-key={}", self.key))
                .send_json(&calls)
                .map_err(|e| format!("helius rpc: {}", e.to_string().replace(&self.key, "<key>")))?;
            let body: Value = response.body_mut().read_json().map_err(|e| format!("helius rpc: {e}"))?;
            let replies = body.as_array().ok_or_else(|| format!("helius rpc: {}", body["error"]["message"].as_str().unwrap_or("no batch reply")))?;
            for reply in replies {
                let signers = crate::tx::signers(&reply["result"]);
                if let Some(signature) = reply["id"].as_u64().and_then(|id| batch.get(id as usize))
                    && !signers.is_empty()
                {
                    out.insert(signature.clone(), signers);
                }
            }
        }
        Ok(out)
    }
}
