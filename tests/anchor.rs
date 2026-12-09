//! The ledger's fingerprint and the memo transaction that carries it. Expected hashes come from
//! `sha256sum`; the message layout from Solana's transaction format.

use std::fs;

use serde_json::json;
use shortchange::anchor;

#[test]
fn the_fingerprint_covers_the_whole_lines_of_the_file() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("anchor.jsonl");
    // printf '{"a":1}\n{"a":2}\n' | sha256sum
    fs::write(&path, "{\"a\":1}\n{\"a\":2}\n{\"a\":").unwrap();
    let print = anchor::fingerprint(&path).unwrap();
    assert_eq!((print.lines, print.bytes), (2, 16));
    assert_eq!(print.sha256, "e91bd3062f38c3f1df2165d987872b022fb39a08c642a6fbc3b862dd2a2aaf24");

    // Appending changes nothing about the first 16 bytes: the earlier fingerprint still checks out.
    fs::write(&path, "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n").unwrap();
    assert_eq!(anchor::fingerprint_of(&path, 16).unwrap().sha256, print.sha256);
    assert_eq!(anchor::fingerprint(&path).unwrap().lines, 3);
    assert!(anchor::fingerprint_of(&path, 17).is_err(), "17 bytes do not end on a line");
}

#[test]
fn the_memo_says_the_day_the_size_and_the_hash() {
    let print = anchor::Fingerprint { lines: 2, bytes: 16, sha256: "e91bd3062f38c3f1df2165d987872b022fb39a08c642a6fbc3b862dd2a2aaf24".to_string() };
    // 1796774400 is 2026-12-09 00:00:00 UTC (date -u -d @1796774400).
    assert_eq!(anchor::day(1796774400), "2026-12-09");
    assert_eq!(anchor::day(1796774399), "2026-12-08");
    assert_eq!(
        anchor::memo_text("2026-12-09", &print),
        "shortchange:v1:2026-12-09:2:16:e91bd3062f38c3f1df2165d987872b022fb39a08c642a6fbc3b862dd2a2aaf24"
    );
}

#[test]
fn one_memo_a_day() {
    let anchors = [json!({"day": "2026-12-08", "signature": "x"})];
    assert!(anchor::due(&anchors, "2026-12-09"));
    assert!(!anchor::due(&anchors, "2026-12-08"));
    assert!(anchor::due(&[], "2026-12-09"));
}

#[test]
fn memo_message_layout() {
    let memo = "m".repeat(95);
    let message = anchor::memo_message(&[7; 32], &[9; 32], &memo);
    // Header (1 signer, 0 read-only signers, 1 read-only non-signer), 2 account keys, the blockhash,
    // then one instruction: program index 1, no accounts, 95 bytes of data.
    assert_eq!(message.len(), 4 + 32 + 32 + 32 + 3 + 1 + 95);
    assert_eq!(&message[..4], &[1, 0, 1, 2]);
    assert_eq!(&message[4..36], &[7; 32]);
    // The memo program id, MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr, as bytes.
    assert_eq!(bs58::encode(&message[36..68]).into_string(), "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
    assert_eq!(&message[68..100], &[9; 32]);
    assert_eq!(&message[100..104], &[1, 1, 0, 95]);
    assert_eq!(&message[104..], memo.as_bytes());
    // A memo of 128 bytes or more takes a two-byte length (Solana's compact-u16).
    let long = anchor::memo_message(&[7; 32], &[9; 32], &"m".repeat(128));
    assert_eq!(&long[100..105], &[1, 1, 0, 0x80, 0x01]);
}
