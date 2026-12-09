//! A Helius parsed transaction read as one wallet's effect. Nothing here calls the network.

use serde_json::Value;

pub const SOL: &str = "So11111111111111111111111111111111111111112";

/// Jito tip accounts. SOL sent to one of them is a tip, not part of the trade.
const TIP_ACCOUNTS: [&str; 8] = [
    "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5",
    "HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe",
    "Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY",
    "ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49",
    "DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh",
    "ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt",
    "DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL",
    "3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT",
];

/// An amount of one asset. Native SOL and wrapped SOL both carry the mint `SOL`.
#[derive(Debug, Clone, PartialEq)]
pub struct Amount {
    pub mint: String,
    pub amount: f64,
}

/// SOL sent to a third party.
#[derive(Debug, Clone, PartialEq)]
pub struct Payment {
    pub receiver: String,
    pub lamports: u64,
}

/// A cut of the proceeds sent on in the token the wallet received.
#[derive(Debug, Clone, PartialEq)]
pub struct TokenPayment {
    pub receiver: String,
    pub mint: String,
    pub amount: f64,
}

/// A cut larger than this share of the proceeds is taken for a route leg, not a fee.
const MAX_TOKEN_CUT: f64 = 0.05;

/// More SOL than this left behind in a wrap account is not rent (a token account's rent is about
/// 0.002 SOL), so it is left in the trade.
const MAX_RENT: i128 = 5_000_000;
/// A send of SOL above this share of the SOL the swap paid the wallet is the wallet moving its
/// proceeds, not a fee. Tips and fees on small swaps can run to tens of percent, so the line is high.
const MAX_SOL_CUT: f64 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub signature: String,
    pub wallet: String,
    pub timestamp: i64,
    /// What the wallet lost in the trade itself. SOL is the net swap input: the network fee, tips
    /// and side payments are left out and listed below.
    pub gave: Vec<Amount>,
    /// Gross: a cut sent on in the same token is in `token_side_payments`, not netted off here.
    pub got: Vec<Amount>,
    /// Only when the wallet is the fee payer.
    pub fee_lamports: u64,
    pub tips: Vec<Payment>,
    pub side_payments: Vec<Payment>,
    pub token_side_payments: Vec<TokenPayment>,
    /// Proceeds the wallet paid onward in the same transaction, to an account that sent nothing in it
    /// (a swap and a payment in one). They are in `got`: the swap got them, whoever holds them now.
    pub delivered: Vec<TokenPayment>,
    /// SOL put into the wallet's own new token accounts. The wallet gets it back when it closes
    /// the account, so it is neither part of the trade nor a cost.
    pub rent_locked: Vec<Payment>,
    /// SOL sent to an account the wallet also paid a token fee in this transaction: a gas sponsor
    /// taking back what is left of the SOL it lent for the swap. Neither part of the trade nor a cost.
    pub float_returned: Vec<Payment>,
    /// The account that sent the transaction and paid its network fee, when that is not the wallet.
    pub relayer: Option<String>,
}

/// Coingecko and Helius send amounts both bare and as strings.
fn int(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) => n.as_i64().map(i128::from),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn lamports(v: &Value) -> i128 {
    int(v).unwrap_or(0)
}

/// The programs the transaction's instructions call, in order, each once.
pub fn programs(tx: &Value) -> Vec<&str> {
    let mut programs: Vec<&str> = Vec::new();
    for program in tx["instructions"].as_array().into_iter().flatten().filter_map(|i| i["programId"].as_str()) {
        if !programs.contains(&program) {
            programs.push(program);
        }
    }
    programs
}

/// The accounts that signed, read from an RPC `getTransaction` result in json encoding: the first
/// `numRequiredSignatures` account keys, the sender first.
pub fn signers(rpc: &Value) -> Vec<String> {
    let message = &rpc["transaction"]["message"];
    let count = message["header"]["numRequiredSignatures"].as_u64().unwrap_or(0) as usize;
    message["accountKeys"].as_array().into_iter().flatten().take(count).filter_map(|k| k.as_str().map(str::to_string)).collect()
}

/// The swap of a transaction whose sender has none of its own: a relayer sent it and the owner of
/// the funds co-signed. A pool cannot sign, so the one co-signer with a swap is that owner. `None`
/// with no such co-signer (a route between pools, an arbitrage loop) or with more than one.
pub fn relayed(tx: &Value, signers: &[String]) -> Option<Effect> {
    let sender = tx["feePayer"].as_str();
    let mut swaps = signers.iter().filter(|s| Some(s.as_str()) != sender).filter_map(|s| effect(tx, s));
    let first = swaps.next()?;
    swaps.next().is_none().then_some(first)
}

/// The wallet's effect in `tx` (the `transaction` object of a fixture), or `None` when the wallet
/// has fewer than two asset changes: a relayer paid for the swap, or the wallet was not in it.
pub fn effect(tx: &Value, wallet: &str) -> Option<Effect> {
    let accounts = tx["accountData"].as_array()?;
    let fee = if tx["feePayer"].as_str() == Some(wallet) { lamports(&tx["fee"]) } else { 0 };

    // Net change per mint from the balance changes, which already net out wrapping and unwrapping.
    let mut changes: Vec<(String, i128, u32)> = Vec::new();
    let mut own_token_accounts: Vec<&str> = Vec::new();
    let mut native: i128 = 0;
    for account in accounts {
        if account["account"].as_str() == Some(wallet) {
            native += lamports(&account["nativeBalanceChange"]);
        }
        for change in account["tokenBalanceChanges"].as_array().into_iter().flatten() {
            if change["userAccount"].as_str() != Some(wallet) {
                continue;
            }
            own_token_accounts.extend(change["tokenAccount"].as_str());
            let (Some(mint), Some(raw)) = (change["mint"].as_str(), int(&change["rawTokenAmount"]["tokenAmount"])) else { continue };
            let decimals = change["rawTokenAmount"]["decimals"].as_u64().unwrap_or(0) as u32;
            match changes.iter_mut().find(|c| c.0 == mint) {
                Some(c) => c.1 += raw,
                None => changes.push((mint.to_string(), raw, decimals)),
            }
        }
    }

    // SOL the wallet traded with: what is left once the fee is back in; tips and side payments come out below.
    let mut sol = native + fee;
    if let Some(i) = changes.iter().position(|c| c.0 == SOL) {
        sol += changes[i].1;
        changes.remove(i);
    }

    // Token transfers name the wallet's token accounts too, including temporary ones that end at
    // zero and so have no balance change. `wrapped_out` is the wrapped SOL the wallet sent on, net of
    // what it received: the swap's SOL input when positive, its SOL proceeds when negative.
    let token_transfers = tx["tokenTransfers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut wrapped_out: i128 = 0;
    for t in token_transfers {
        let wsol = if t["mint"].as_str() == Some(SOL) { (t["tokenAmount"].as_f64().unwrap_or(0.0) * 1e9).round() as i128 } else { 0 };
        if t["fromUserAccount"].as_str() == Some(wallet) {
            own_token_accounts.extend(t["fromTokenAccount"].as_str());
            wrapped_out += wsol;
        }
        if t["toUserAccount"].as_str() == Some(wallet) {
            own_token_accounts.extend(t["toTokenAccount"].as_str());
            wrapped_out -= wsol;
        }
    }
    let holds_wrapped = |account: &str| {
        token_transfers.iter().any(|t| t["mint"].as_str() == Some(SOL) && (t["fromTokenAccount"].as_str() == Some(account) || t["toTokenAccount"].as_str() == Some(account)))
    };

    // Third parties the wallet sent SOL to, with what each sent back.
    let transfers = tx["nativeTransfers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut parties: Vec<(String, i128, i128)> = Vec::new();
    for t in transfers {
        let (Some(from), Some(to)) = (t["fromUserAccount"].as_str(), t["toUserAccount"].as_str()) else { continue };
        let amount = lamports(&t["amount"]);
        let (party, out, back) = if from == wallet && to != wallet {
            (to, amount, 0)
        } else if to == wallet && from != wallet {
            (from, 0, amount)
        } else {
            continue;
        };
        match parties.iter_mut().find(|p| p.0 == party) {
            Some(p) => {
                p.1 += out;
                p.2 += back;
            }
            None => parties.push((party.to_string(), out, back)),
        }
    }
    // An account that sends tokens in this transaction is a counterparty of the route; one that only
    // receives them is a sink.
    let sends_tokens = |account: &str| token_transfers.iter().any(|t| t["fromUserAccount"].as_str() == Some(account));
    let paid_in_tokens = |account: &str| token_transfers.iter().any(|t| t["fromUserAccount"].as_str() == Some(wallet) && t["toUserAccount"].as_str() == Some(account));

    // SOL can only be proceeds if some reached the wallet: unwrapped from its own account, or sent
    // by a third party.
    let sol_arrived = wrapped_out < 0 || parties.iter().any(|(party, _, back)| *back > 0 && !own_token_accounts.contains(&party.as_str()));

    // SOL that reached the wallet as proceeds: wrapped SOL it received, and SOL third parties sent it.
    let sol_proceeds = (-wrapped_out).max(0) + parties.iter().filter(|(party, _, _)| !own_token_accounts.contains(&party.as_str())).map(|p| p.2).sum::<i128>();

    let (mut tips, mut side_payments, mut rent_locked, mut float_returned): (Vec<Payment>, Vec<Payment>, Vec<Payment>, Vec<Payment>) = Default::default();
    let mut delivered: Vec<TokenPayment> = Vec::new();
    for (receiver, out, back) in parties {
        if out == 0 {
            continue;
        }
        if own_token_accounts.contains(&receiver.as_str()) {
            // SOL moved to or from the wallet's wrapped-SOL account is the trade itself, already in
            // the wallet's balance change; what stays behind there as rent is settled after the loop.
            if !holds_wrapped(&receiver) {
                sol += out - back;
                rent_locked.push(Payment { receiver, lamports: (out - back).max(0) as u64 });
            }
        } else if TIP_ACCOUNTS.contains(&receiver.as_str()) {
            sol += out - back;
            tips.push(Payment { receiver, lamports: (out - back).max(0) as u64 });
        } else if back == 0 && !sends_tokens(&receiver) {
            // SOL to a counterparty is the trade and stays in. A sink that is also paid a token fee
            // here is a gas sponsor getting its float back; any other sink took a side payment.
            sol += out;
            if sol_proceeds > 0 && out as f64 > sol_proceeds as f64 * MAX_SOL_CUT {
                // More than half of the SOL the swap paid, sent on to an account that takes no part
                // in it: the seller moving the proceeds. No fee takes most of what a swap pays.
                delivered.push(TokenPayment { receiver, mint: SOL.to_string(), amount: out as f64 / 1e9 });
                continue;
            }
            let list = if paid_in_tokens(&receiver) { &mut float_returned } else { &mut side_payments };
            list.push(Payment { receiver, lamports: out as u64 });
        }
    }

    // With a wrap account the trade is what crossed it, which is nothing when the route only passed
    // through. Anything the wallet is short of beyond that stayed in the account as rent; a closed
    // account has already paid it back.
    let rent = -sol - wrapped_out;
    if let Some(account) = own_token_accounts.iter().find(|a| holds_wrapped(a))
        && rent > 0
    {
        if rent <= MAX_RENT {
            sol += rent;
            rent_locked.push(Payment { receiver: account.to_string(), lamports: rent as u64 });
        } else if wrapped_out < 0
            && let Some((receiver, landed)) = accounts
                .iter()
                .filter(|a| a["tokenBalanceChanges"].as_array().is_none_or(|c| c.is_empty()))
                .filter_map(|a| Some((a["account"].as_str()?, lamports(&a["nativeBalanceChange"]))))
                .find(|(account, landed)| *account != wallet && !own_token_accounts.contains(account) && !sends_tokens(account) && (rent - MAX_RENT..=rent).contains(landed))
        {
            // The wallet received wrapped SOL as proceeds and its own SOL did not rise by it: another
            // account, one that sends nothing here, gained that much. The proceeds were delivered there.
            sol += landed;
            delivered.push(TokenPayment { receiver: receiver.to_string(), mint: SOL.to_string(), amount: landed as f64 / 1e9 });
        }
    }

    // With SOL as one side of the trade, a small send of wrapped SOL to a sink is a fee paid in SOL:
    // out of the proceeds when SOL came in, out of the input when it went out.
    if wrapped_out != 0 {
        let moved = |to_wallet: bool| -> f64 {
            let side = if to_wallet { "toUserAccount" } else { "fromUserAccount" };
            token_transfers.iter().filter(|t| t["mint"].as_str() == Some(SOL) && t[side].as_str() == Some(wallet)).filter_map(|t| t["tokenAmount"].as_f64()).sum::<f64>() * 1e9
        };
        let limit = moved(true).max(moved(false)) * MAX_TOKEN_CUT;
        for t in token_transfers.iter().filter(|t| t["mint"].as_str() == Some(SOL) && t["fromUserAccount"].as_str() == Some(wallet)) {
            let (Some(receiver), Some(amount)) = (t["toUserAccount"].as_str(), t["tokenAmount"].as_f64()) else { continue };
            let cut = (amount * 1e9).round() as i128;
            if receiver != wallet && !sends_tokens(receiver) && cut as f64 <= limit {
                sol += cut;
                side_payments.push(Payment { receiver: receiver.to_string(), lamports: cut as u64 });
            }
        }
    }

    // The parsed transaction lists a payment but not always its refund (an account opened and closed
    // in one go), so the listed payments can add up to more than the wallet lost. Its balance change
    // is the truth: with no SOL arriving, a surplus means listed payments that came back.
    if sol > 0 && !sol_arrived {
        for list in [&mut side_payments, &mut rent_locked] {
            while sol > 0 && list.last().is_some_and(|p| p.lamports as i128 <= sol) {
                sol -= list.pop().map_or(0, |p| p.lamports as i128);
            }
        }
        if sol <= MAX_RENT {
            sol = 0;
        }
    }

    // A small cut of the proceeds sent on in the token received (a fee account paid in USDC, say).
    // A larger send of that token to a sink is the wallet paying its proceeds onward: still proceeds.
    let mut token_side_payments: Vec<TokenPayment> = Vec::new();
    for (mint, raw, decimals) in changes.iter_mut().filter(|c| c.1 > 0) {
        let scale = 10f64.powi(*decimals as i32);
        for t in token_transfers {
            if t["mint"].as_str() != Some(mint.as_str()) || t["fromUserAccount"].as_str() != Some(wallet) || t["toUserAccount"].as_str() == Some(wallet) {
                continue;
            }
            let (Some(receiver), Some(amount)) = (t["toUserAccount"].as_str(), t["tokenAmount"].as_f64()) else { continue };
            let cut = (amount * scale).round() as i128;
            if cut as f64 <= (*raw + cut) as f64 * MAX_TOKEN_CUT {
                *raw += cut;
                token_side_payments.push(TokenPayment { receiver: receiver.to_string(), mint: mint.clone(), amount });
            } else if !sends_tokens(receiver) {
                *raw += cut;
                delivered.push(TokenPayment { receiver: receiver.to_string(), mint: mint.clone(), amount });
            }
        }
    }

    // The tokens given. A wallet that is down less than half of what it sent out got the rest back:
    // a round trip (an arbitrage loop), not a swap. A small send of the given token to a sink is a
    // fee taken from the input, and comes out of the swap input the way SOL side payments do.
    for (mint, raw, decimals) in changes.iter_mut().filter(|c| c.1 < 0) {
        let scale = 10f64.powi(*decimals as i32);
        let given = -*raw;
        let sends: Vec<(&str, f64)> = token_transfers
            .iter()
            .filter(|t| t["mint"].as_str() == Some(mint.as_str()) && t["fromUserAccount"].as_str() == Some(wallet) && t["toUserAccount"].as_str() != Some(wallet))
            .filter_map(|t| Some((t["toUserAccount"].as_str()?, t["tokenAmount"].as_f64()?)))
            .collect();
        if (given * 2) as f64 <= sends.iter().map(|s| s.1 * scale).sum::<f64>() {
            return None;
        }
        for (receiver, amount) in sends {
            let cut = (amount * scale).round() as i128;
            if !sends_tokens(receiver) && cut as f64 <= given as f64 * MAX_TOKEN_CUT {
                *raw += cut;
                token_side_payments.push(TokenPayment { receiver: receiver.to_string(), mint: mint.clone(), amount });
            }
        }
    }

    let mut gave = Vec::new();
    let mut got = Vec::new();
    let mut put = |mint: &str, raw: i128, decimals: u32| {
        let amount = Amount { mint: mint.to_string(), amount: raw.unsigned_abs() as f64 / 10f64.powi(decimals as i32) };
        if raw < 0 { gave.push(amount) } else if raw > 0 { got.push(amount) }
    };
    put(SOL, sol, 9);
    for (mint, raw, decimals) in &changes {
        put(mint, *raw, *decimals);
    }
    // Proceeds that never rested in the wallet: a token it received in the route and sent on, whole,
    // to an account that sends nothing in this transaction. Smaller sends of that token to other such
    // accounts are cuts of the proceeds.
    if got.is_empty() {
        let mut sent: Vec<(&str, &str, f64)> = Vec::new();
        for t in token_transfers {
            let (Some(mint), Some(to), Some(amount)) = (t["mint"].as_str(), t["toUserAccount"].as_str(), t["tokenAmount"].as_f64()) else { continue };
            let passed_through = mint != SOL
                && !changes.iter().any(|c| c.0 == mint && c.1 != 0)
                && token_transfers.iter().any(|r| r["mint"].as_str() == Some(mint) && r["toUserAccount"].as_str() == Some(wallet));
            if t["fromUserAccount"].as_str() == Some(wallet) && to != wallet && passed_through && !sends_tokens(to) {
                sent.push((mint, to, amount));
            }
        }
        let total: f64 = sent.iter().map(|s| s.2).sum();
        let largest = sent.iter().copied().max_by(|a, b| a.2.total_cmp(&b.2))?;
        if sent.iter().any(|s| s.0 != largest.0) || total - largest.2 > total * MAX_TOKEN_CUT {
            return None;
        }
        for (mint, receiver, amount) in sent.iter().filter(|s| s.1 != largest.1) {
            token_side_payments.push(TokenPayment { receiver: receiver.to_string(), mint: mint.to_string(), amount: *amount });
        }
        got.push(Amount { mint: largest.0.to_string(), amount: total });
        delivered.push(TokenPayment { receiver: largest.1.to_string(), mint: largest.0.to_string(), amount: largest.2 });
    }
    if gave.is_empty() {
        return None;
    }
    Some(Effect {
        signature: tx["signature"].as_str().unwrap_or("").to_string(),
        wallet: wallet.to_string(),
        timestamp: tx["timestamp"].as_i64().unwrap_or(0),
        gave,
        got,
        fee_lamports: fee as u64,
        tips,
        side_payments,
        token_side_payments,
        delivered,
        rent_locked,
        float_returned,
        relayer: tx["feePayer"].as_str().filter(|payer| *payer != wallet).map(str::to_string),
    })
}
