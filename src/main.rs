use std::{env, process::ExitCode, time::SystemTime};

use shortchange::{
    audit::{self, Candle},
    cg, rpc,
    tx::{self, SOL},
};

const USAGE: &str = "usage:
  shortchange audit <wallet> [--days 7]    one JSON audit per swap of the wallet, one per line (at most 30 days)";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("audit") => run(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let mut wallet: Option<&str> = None;
    let mut days: i64 = 7;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--days" {
            days = it.next().and_then(|v| v.parse().ok()).filter(|d| (1..=30).contains(d)).ok_or("--days takes a number from 1 to 30")?;
        } else if wallet.is_none() && !arg.starts_with("--") {
            wallet = Some(arg);
        } else {
            return Err(USAGE.to_string());
        }
    }
    let wallet = wallet.ok_or(USAGE)?;

    let cg = cg::Client::from_env()?;
    let rpc = rpc::Client::from_env()?;
    let to = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as i64;
    let signatures = cg.wallet_signatures(wallet, to - days * 86_400, to)?;
    let parsed = rpc.parsed(&signatures)?;

    let (mut audited, mut verdicts, mut skipped) = (0, 0, 0);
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
        let audit = audit::audit(&effect, |mint| fetch(mint), &sol);
        audited += 1;
        verdicts += audit.costs.is_some() as u32;
        println!("{}", audit.to_json());
    }
    eprintln!(
        "{wallet}: {} signatures, {audited} swaps audited, {verdicts} with a verdict, {} without a reference, {skipped} not the wallet's swap",
        signatures.len(),
        audited - verdicts
    );
    Ok(())
}
