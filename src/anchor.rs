//! The ledger's fingerprint on Solana. Once a UTC day the SHA-256 of the ledger file, as far as its
//! last whole line, goes out as a memo transaction. The file only grows, so every earlier
//! fingerprint stays checkable: the first `bytes` bytes of the file still hash to it.
//! The transaction is built by hand: one signer, the memo program, one instruction.

use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::rpc;

const MEMO_PROGRAM: &str = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";

pub struct Fingerprint {
    pub lines: u64,
    pub bytes: u64,
    pub sha256: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The fingerprint of the file's whole lines: a last line still being written is left out.
pub fn fingerprint(path: &Path) -> Result<Fingerprint, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut hasher, mut lines, mut bytes) = (Sha256::new(), 0u64, 0u64);
    // What follows the last newline seen so far is held back until another newline ends it.
    let (mut held, mut chunk) = (Vec::new(), vec![0u8; 65_536]);
    loop {
        let n = file.read(&mut chunk).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        match chunk[..n].iter().rposition(|b| *b == b'\n') {
            Some(end) => {
                hasher.update(&held);
                hasher.update(&chunk[..=end]);
                bytes += (held.len() + end + 1) as u64;
                lines += chunk[..=end].iter().filter(|b| **b == b'\n').count() as u64;
                held.clear();
                held.extend_from_slice(&chunk[end + 1..n]);
            }
            None => held.extend_from_slice(&chunk[..n]),
        }
    }
    Ok(Fingerprint { lines, bytes, sha256: hex(&hasher.finalize()) })
}

/// The fingerprint of the file's first `bytes` bytes, which must end on a line: how an earlier
/// memo is checked against the file as it is now.
pub fn fingerprint_of(path: &Path, bytes: u64) -> Result<Fingerprint, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut hasher, mut lines, mut read, mut last) = (Sha256::new(), 0u64, 0u64, 0u8);
    let (mut part, mut chunk) = (file.take(bytes), vec![0u8; 65_536]);
    loop {
        let n = part.read(&mut chunk).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
        lines += chunk[..n].iter().filter(|b| **b == b'\n').count() as u64;
        read += n as u64;
        last = chunk[n - 1];
    }
    if read != bytes || last != b'\n' {
        return Err(format!("{}: its first {bytes} bytes do not end on a line", path.display()));
    }
    Ok(Fingerprint { lines, bytes, sha256: hex(&hasher.finalize()) })
}

/// The UTC day of a Unix time, as `YYYY-MM-DD`.
pub fn day(ts: i64) -> String {
    let (y, m, d, ..) = crate::claim::civil(ts);
    format!("{y}-{m:02}-{d:02}")
}

pub fn memo_text(day: &str, print: &Fingerprint) -> String {
    format!("shortchange:v1:{day}:{}:{}:{}", print.lines, print.bytes, print.sha256)
}

/// Whether `day` has no memo yet among the anchors on file.
pub fn due(anchors: &[Value], day: &str) -> bool {
    !anchors.iter().any(|a| a["day"] == day)
}

/// The anchors on file, oldest first; none when the file does not exist yet.
pub fn read(path: &Path) -> Vec<Value> {
    fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub struct Keypair(SigningKey);

impl Keypair {
    /// Loads a keypair file (the 64-number JSON list the Solana CLI writes).
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bytes: Vec<u8> = serde_json::from_str(&text).map_err(|_| format!("{}: not a keypair file", path.display()))?;
        let secret: [u8; 32] = bytes.get(..32).and_then(|b| b.try_into().ok()).ok_or("keypair file is too short")?;
        Ok(Keypair(SigningKey::from_bytes(&secret)))
    }

    pub fn address(&self) -> String {
        bs58::encode(self.0.verifying_key().as_bytes()).into_string()
    }
}

/// Solana's compact length prefix.
fn short_len(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// The unsigned message of a transaction that carries `memo` and nothing else.
pub fn memo_message(payer: &[u8; 32], blockhash: &[u8; 32], memo: &str) -> Vec<u8> {
    let program: [u8; 32] = bs58::decode(MEMO_PROGRAM).into_vec().ok().and_then(|v| v.try_into().ok()).expect("memo program id");
    // Header: one signer, no read-only signers, one read-only non-signer (the program).
    let mut message = vec![1, 0, 1, 2];
    message.extend_from_slice(payer);
    message.extend_from_slice(&program);
    message.extend_from_slice(blockhash);
    // One instruction: program at index 1, no accounts, the memo as data.
    message.extend_from_slice(&[1, 1, 0]);
    short_len(memo.len(), &mut message);
    message.extend_from_slice(memo.as_bytes());
    message
}

/// Sends a memo transaction and returns its signature.
fn send_memo(rpc: &rpc::Client, keypair: &Keypair, memo: &str) -> Result<String, String> {
    let latest = rpc.call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))?;
    let blockhash: [u8; 32] = latest["value"]["blockhash"]
        .as_str()
        .and_then(|b| bs58::decode(b).into_vec().ok())
        .and_then(|v| v.try_into().ok())
        .ok_or("getLatestBlockhash: no blockhash")?;
    let message = memo_message(keypair.0.verifying_key().as_bytes(), &blockhash, memo);
    let mut transaction = vec![1];
    transaction.extend_from_slice(&keypair.0.sign(&message).to_bytes());
    transaction.extend_from_slice(&message);
    let encoded = base64::engine::general_purpose::STANDARD.encode(transaction);
    let signature = rpc.call("sendTransaction", json!([encoded, {"encoding": "base64", "preflightCommitment": "confirmed"}]))?;
    signature.as_str().map(str::to_string).ok_or_else(|| "sendTransaction: no signature".to_string())
}

/// Sends the day's memo for `ledger` unless the anchors file beside it already has one for that
/// day, and writes it down there. Returns the new anchor, or `None` when the day has one.
pub fn run(rpc: &rpc::Client, keypair: &Keypair, ledger: &Path, now: i64) -> Result<Option<Value>, String> {
    let path = file_beside(ledger);
    let today = day(now);
    if !due(&read(&path), &today) {
        return Ok(None);
    }
    let print = fingerprint(ledger)?;
    if print.lines == 0 {
        return Ok(None);
    }
    let memo = memo_text(&today, &print);
    let signature = send_memo(rpc, keypair, &memo)?;
    let anchor = json!({"day": today, "at": now, "lines": print.lines, "bytes": print.bytes, "sha256": print.sha256, "memo": memo, "signature": signature, "address": keypair.address()});
    let mut file = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(file, "{anchor}").map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(anchor))
}

/// Where the anchors of a ledger file are kept: `anchors.jsonl` in the same directory.
pub fn file_beside(ledger: &Path) -> std::path::PathBuf {
    ledger.with_file_name("anchors.jsonl")
}
