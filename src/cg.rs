//! Coingecko pro API client: the market reference and a wallet's recent swaps.

use std::time::Duration;

use serde_json::Value;

use crate::audit::{Candle, MAX_AGE_S, candles};
use crate::guard;
use crate::tx::SOL;

/// Calls to Coingecko today. Without a limit until the server sets one.
pub static CALLS: guard::Daily = guard::Daily::new(u32::MAX);
const BASE: &str = "https://pro-api.coingecko.com/api/v3";
const SOLANA: &str = "/onchain/networks/solana";
/// The busiest SOL/USDC pool: SOL's own token candles are sparse.
const SOL_POOL: &str = "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE";

pub struct Client {
    key: String,
    agent: ureq::Agent,
}

impl Client {
    /// Reads the key from `COINGECKO_API_KEY`.
    pub fn from_env() -> Result<Self, String> {
        let key = std::env::var("COINGECKO_API_KEY").map_err(|_| "COINGECKO_API_KEY is not set".to_string())?;
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        Ok(Client { key: key.trim().to_string(), agent })
    }

    /// The key goes in a header, but errors are scrubbed of it all the same.
    fn get(&self, path: &str) -> Result<Value, String> {
        if !CALLS.take(guard::now()) {
            return Err("the day's budget of Coingecko calls is used up; it starts again at 00:00 UTC".to_string());
        }
        let mut response = self
            .agent
            .get(format!("{BASE}{path}"))
            .header("x-cg-pro-api-key", &self.key)
            .header("accept", "application/json")
            .call()
            .map_err(|e| format!("{path}: {}", e.to_string().replace(&self.key, "<key>")))?;
        response.body_mut().read_json().map_err(|e| format!("{path}: {e}"))
    }

    /// The minute candles of `mint` around the swap minute that starts at `start`: seven candles ending at
    /// `start + 180`, which holds the reference before the swap and the first candle after it.
    pub fn token_candles(&self, mint: &str, start: i64) -> Result<Vec<Candle>, String> {
        let before_ts = start + MAX_AGE_S;
        let path = if mint == SOL {
            format!("{SOLANA}/pools/{SOL_POOL}/ohlcv/minute?before_timestamp={before_ts}&limit=7&currency=usd&token={SOL}")
        } else {
            format!("{SOLANA}/tokens/{mint}/ohlcv/minute?before_timestamp={before_ts}&limit=7&currency=usd")
        };
        Ok(candles(self.get(&path)?.pointer("/data/attributes/ohlcv_list").unwrap_or(&Value::Null)))
    }

    /// SOL in USD from the SOL/USDC pool.
    pub fn sol_candles(&self, start: i64) -> Result<Vec<Candle>, String> {
        self.token_candles(SOL, start)
    }

    /// Addresses of the trending pools, in Coingecko's order.
    pub fn trending_pools(&self) -> Result<Vec<String>, String> {
        let page = self.get(&format!("{SOLANA}/trending_pools?page=1"))?;
        Ok(page["data"].as_array().into_iter().flatten().filter_map(|p| p.pointer("/attributes/address").and_then(Value::as_str)).map(str::to_string).collect())
    }

    /// The `attributes` of a pool's trades of the last 24 hours (up to 300 rows).
    pub fn pool_trades(&self, pool: &str) -> Result<Vec<Value>, String> {
        let page = self.get(&format!("{SOLANA}/pools/{pool}/trades"))?;
        Ok(page["data"].as_array().into_iter().flatten().filter_map(|t| t.get("attributes").cloned()).collect())
    }

    /// Signatures of the swaps Coingecko saw the wallet make between `from` and `to` (at most 30 days apart),
    /// newest first. With `newest` the paging stops once that many are in hand: a bot's week is thousands of rows.
    pub fn wallet_signatures(&self, wallet: &str, from: i64, to: i64, newest: Option<usize>) -> Result<Vec<String>, String> {
        let mut signatures: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut path = format!("{SOLANA}/wallets/{wallet}/trades?from={from}&to={to}&per_page=300");
            if let Some(c) = &cursor {
                path.push_str(&format!("&cursor={c}"));
            }
            let page = self.get(&path)?;
            for row in page["data"].as_array().into_iter().flatten() {
                // A route through several pools is several rows of one transaction.
                if let Some(hash) = row.pointer("/attributes/tx_hash").and_then(Value::as_str)
                    && !signatures.iter().any(|s| s == hash)
                {
                    signatures.push(hash.to_string());
                }
            }
            if let Some(newest) = newest.filter(|n| signatures.len() >= *n) {
                signatures.truncate(newest);
                return Ok(signatures);
            }
            match page.pointer("/meta/next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()) {
                Some(next) => cursor = Some(next.to_string()),
                None => return Ok(signatures),
            }
        }
    }
}
