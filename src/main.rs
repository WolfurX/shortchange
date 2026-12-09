use std::{env, path::PathBuf, process::ExitCode};

use shortchange::{anchor, cg, guard, ledger, rpc, sample, serve};

const USAGE: &str = "usage:
  shortchange audit <wallet> [--days 7]    one JSON audit per swap of the wallet, one per line (at most 30 days)
  shortchange swap <signature> [--claim]   the audit of one transaction as JSON; with --claim, the evidence text of a
                                           fill far off the market
  shortchange sample [--pools 10] [--per-pool 10] [--ledger data/ledger.jsonl]
                                           audit recent swaps of trending pools and append them to the ledger file
  shortchange reaudit --from OLD.jsonl [--ledger data/ledger.jsonl]
                                           audit the swaps of an older ledger file again, after a change to the rules
  shortchange ledger [--ledger data/ledger.jsonl] [--min-wallets 3]
                                           cost per router program and fee account, as one JSON object
  shortchange fingerprint [--ledger data/ledger.jsonl] [--bytes N]
                                           lines, bytes and SHA-256 of the ledger file's whole lines, or of its first
                                           N bytes: what a memo on Solana is checked against
  shortchange anchor [--ledger data/ledger.jsonl]
                                           send today's fingerprint as a Solana memo, signed by the keypair file named
                                           in SHORTCHANGE_KEYPAIR, unless today has one (the server does this itself)
  shortchange serve [--bind 127.0.0.1] [--port 8795] [--ledger data/ledger.jsonl] [--dev]
                    [--sample-every MINUTES] [--pools 20] [--per-pool 5]
                                           the site: the ledger page, a wallet's or a swap's audit, and the MCP endpoint
                                           at /mcp; with --sample-every it also samples the trending pools into the
                                           ledger on that interval, inside a daily budget of API calls. With
                                           SHORTCHANGE_ORIGIN_KEY set, only a front that sends the key in
                                           x-shortchange-origin is served, and it names the caller in
                                           x-shortchange-client";
const LEDGER: &str = "data/ledger.jsonl";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("audit") => run(&args[1..]),
        Some("swap") => run_swap(&args[1..]),
        Some("sample") => run_sample(&args[1..]),
        Some("reaudit") => run_reaudit(&args[1..]),
        Some("ledger") => run_ledger(&args[1..]),
        Some("fingerprint") => run_fingerprint(&args[1..]),
        Some("anchor") => run_anchor(&args[1..]),
        Some("serve") => run_serve(&args[1..]),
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
    let (mut audited, mut verdicts) = (0, 0);
    let (signatures, skipped) = serve::audit_wallet(&cg, &rpc, wallet, days, None, |audit| {
        audited += 1;
        verdicts += audit.costs.is_some() as u32;
        println!("{}", audit.to_json());
    })?;
    eprintln!(
        "{wallet}: {signatures} signatures, {audited} swaps audited, {verdicts} with a verdict, {} without a reference, {skipped} not the wallet's swap",
        audited - verdicts
    );
    Ok(())
}

fn run_swap(args: &[String]) -> Result<(), String> {
    let claim = args.iter().any(|a| a == "--claim");
    let signature = match args.iter().filter(|a| *a != "--claim").collect::<Vec<_>>()[..] {
        [signature] if serve::valid_signature(signature) => signature,
        _ => return Err(USAGE.to_string()),
    };
    let record = serve::audit_swap(&cg::Client::from_env()?, &rpc::Client::from_env()?, signature).map_err(|(_, e)| e)?;
    if claim {
        print!("{}", record["claim"].as_str().ok_or("this fill is not far off the market on both sides, so there is no claim")?);
    } else {
        println!("{record}");
    }
    Ok(())
}

/// The value after `--flag`, parsed, and at least `min`.
fn number(it: &mut std::slice::Iter<String>, flag: &str, min: usize) -> Result<usize, String> {
    it.next().and_then(|v| v.parse().ok()).filter(|n| *n >= min).ok_or(format!("{flag} takes a number of at least {min}"))
}

fn run_sample(args: &[String]) -> Result<(), String> {
    let (mut pools, mut per_pool, mut ledger) = (10, 10, PathBuf::from(LEDGER));
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--pools" => pools = number(&mut it, "--pools", 1)?,
            "--per-pool" => per_pool = number(&mut it, "--per-pool", 1)?,
            "--ledger" => ledger = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            _ => return Err(USAGE.to_string()),
        }
    }
    let cg = cg::Client::from_env()?;
    let rpc = rpc::Client::from_env()?;
    eprintln!("{} ({} Coingecko calls)", sample::run(&cg, &rpc, pools, per_pool, &ledger)?, cg::CALLS.used(guard::now()));
    Ok(())
}

fn run_reaudit(args: &[String]) -> Result<(), String> {
    let (mut from, mut ledger) = (None, PathBuf::from(LEDGER));
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--from" => from = it.next().map(PathBuf::from),
            "--ledger" => ledger = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            _ => return Err(USAGE.to_string()),
        }
    }
    let from = from.ok_or("reaudit takes --from, the ledger file to audit again")?;
    let cg = cg::Client::from_env()?;
    let rpc = rpc::Client::from_env()?;
    eprintln!("{}", sample::reaudit(&cg, &rpc, &from, &ledger)?);
    Ok(())
}

fn run_fingerprint(args: &[String]) -> Result<(), String> {
    let (mut path, mut bytes) = (PathBuf::from(LEDGER), None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ledger" => path = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            "--bytes" => bytes = Some(it.next().and_then(|v| v.parse::<u64>().ok()).ok_or("--bytes takes a number")?),
            _ => return Err(USAGE.to_string()),
        }
    }
    let print = match bytes {
        Some(bytes) => anchor::fingerprint_of(&path, bytes)?,
        None => anchor::fingerprint(&path)?,
    };
    println!("{} lines, {} bytes, sha256 {}", print.lines, print.bytes, print.sha256);
    Ok(())
}

/// The keypair named in `SHORTCHANGE_KEYPAIR`, when it is set.
fn keypair() -> Result<Option<anchor::Keypair>, String> {
    match env::var("SHORTCHANGE_KEYPAIR").ok().filter(|p| !p.is_empty()) {
        Some(path) => anchor::Keypair::load(&PathBuf::from(path)).map(Some),
        None => Ok(None),
    }
}

fn run_anchor(args: &[String]) -> Result<(), String> {
    let mut path = PathBuf::from(LEDGER);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ledger" => path = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            _ => return Err(USAGE.to_string()),
        }
    }
    let keypair = keypair()?.ok_or("SHORTCHANGE_KEYPAIR is not set")?;
    match anchor::run(&rpc::Client::from_env()?, &keypair, &path, guard::now())? {
        Some(anchor) => println!("{anchor}"),
        None => eprintln!("today already has a memo, or the ledger is empty"),
    }
    Ok(())
}

fn run_ledger(args: &[String]) -> Result<(), String> {
    let (mut min_wallets, mut path) = (3, PathBuf::from(LEDGER));
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--min-wallets" => min_wallets = number(&mut it, "--min-wallets", 1)?,
            "--ledger" => path = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            _ => return Err(USAGE.to_string()),
        }
    }
    println!("{}", ledger::aggregate(&ledger::read_slim(&path)?, min_wallets));
    Ok(())
}

fn run_serve(args: &[String]) -> Result<(), String> {
    let (mut port, mut path, mut dev, mut every, mut pools, mut per_pool) = (8795, PathBuf::from(LEDGER), false, None, 20, 5);
    let mut bind = "127.0.0.1".to_string();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--port" => port = it.next().and_then(|v| v.parse::<u16>().ok()).filter(|p| *p > 0).ok_or("--port takes a number from 1 to 65535")?,
            "--ledger" => path = it.next().map(PathBuf::from).ok_or("--ledger takes a path")?,
            "--dev" => dev = true,
            "--bind" => bind = it.next().filter(|a| a.parse::<std::net::IpAddr>().is_ok()).cloned().ok_or("--bind takes an IP address")?,
            "--sample-every" => every = Some(number(&mut it, "--sample-every", 1)?),
            "--pools" => pools = number(&mut it, "--pools", 1)?,
            "--per-pool" => per_pool = number(&mut it, "--per-pool", 1)?,
            _ => return Err(USAGE.to_string()),
        }
    }
    // The agent's own loop: sample the trending pools into the ledger, with nobody starting it.
    if let Some(minutes) = every {
        let (cg, rpc, ledger, keypair) = (cg::Client::from_env()?, rpc::Client::from_env()?, path.clone(), keypair()?);
        std::thread::spawn(move || {
            loop {
                if cg::CALLS.used(guard::now()) >= serve::SAMPLER_CALLS {
                    eprintln!("sampling paused: its share of the day's Coingecko calls is used");
                } else {
                    // Once a UTC day, before the day's first round: the ledger's fingerprint goes to Solana.
                    if let Some(keypair) = &keypair {
                        match anchor::run(&rpc, keypair, &ledger, guard::now()) {
                            Ok(Some(anchor)) => eprintln!("fingerprint sent: {}", anchor["signature"].as_str().unwrap_or("")),
                            Ok(None) => {}
                            Err(e) => eprintln!("fingerprint failed: {e}"),
                        }
                    }
                    match sample::run(&cg, &rpc, pools, per_pool, &ledger) {
                        Ok(line) => eprintln!("sampled: {line} ({} Coingecko calls today)", cg::CALLS.used(guard::now())),
                        Err(e) => eprintln!("sampling failed: {e}"),
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(minutes as u64 * 60));
            }
        });
    }
    serve::run(&bind, port, &path, dev)
}
