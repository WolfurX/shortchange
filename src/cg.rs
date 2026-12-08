//! Coingecko pro API client: the market reference and a wallet's recent swaps.

use std::time::Duration;

use serde_json::Value;

use crate::audit::{Candle, candles};
use crate::tx::SOL;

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
        let mut response = self
            .agent
            .get(format!("{BASE}{path}"))
            .header("x-cg-pro-api-key", &self.key)
            .header("accept", "application/json")
            .call()
            .map_err(|e| format!("{path}: {}", e.to_string().replace(&self.key, "<key>")))?;
        response.body_mut().read_json().map_err(|e| format!("{path}: {e}"))
    }

    /// The minute candles of `mint` that opened at or before `before_ts`, the last three.
    pub fn token_candles(&self, mint: &str, before_ts: i64) -> Result<Vec<Candle>, String> {
        let path = if mint == SOL {
            format!("{SOLANA}/pools/{SOL_POOL}/ohlcv/minute?before_timestamp={before_ts}&limit=3&currency=usd&token={SOL}")
        } else {
            format!("{SOLANA}/tokens/{mint}/ohlcv/minute?before_timestamp={before_ts}&limit=3&currency=usd")
        };
        Ok(candles(self.get(&path)?.pointer("/data/attributes/ohlcv_list").unwrap_or(&Value::Null)))
    }

    /// SOL in USD from the SOL/USDC pool.
    pub fn sol_candles(&self, before_ts: i64) -> Result<Vec<Candle>, String> {
        self.token_candles(SOL, before_ts)
    }

    /// Signatures of the swaps Coingecko saw the wallet make between `from` and `to` (at most 30 days apart).
    pub fn wallet_signatures(&self, wallet: &str, from: i64, to: i64) -> Result<Vec<String>, String> {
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
            match page.pointer("/meta/next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()) {
                Some(next) => cursor = Some(next.to_string()),
                None => return Ok(signatures),
            }
        }
    }
}
