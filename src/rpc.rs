//! Helius parsed transactions. The key rides in the URL, so it is kept out of every error.

use std::time::Duration;

use serde_json::{Value, json};

const URL: &str = "https://api.helius.xyz/v0/transactions";
/// Helius takes at most this many signatures per request.
const BATCH: usize = 100;

pub struct Client {
    key: String,
    agent: ureq::Agent,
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
}
