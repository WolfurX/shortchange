# Shortchange

**Closed on 2026-12-23.** The live app and its MCP endpoint at shortchange.pages.dev were shut down
after the hackathon, so the links below no longer answer. The code, the method and the tests stay here.

An agent that audits Solana swaps after they land. It reads what a wallet gave and got from the
transaction itself, prices both sides at the Coingecko minute candle before the swap and again at the
one after, and says how much never came back. It samples Coingecko's trending Solana pools on its own
and keeps a public ledger of what swaps cost per app, router and fee account. Any wallet or single
swap can be checked on request, by a person on the page or by another AI agent over MCP.

Live: https://shortchange.pages.dev (agents: `https://shortchange.pages.dev/mcp`)

Demo video (2:49): https://youtu.be/XM4Y2MnYEyI

Built for the Coingecko Long Tail hackathon, AI Agents track.

![The ledger: cost by app and router, accounts that take a cut, fills furthest off the market](docs/ledger.png)

## What it answers

- **How much did this swap cost me?** `gave` is everything that left the wallet: the swap input, the
  network fee, tips, and side payments with their receivers. `got` is what came back. The cost is one
  less the other, in USD and as a share of what went in.
- **Was it the market or the fill?** A fast token can move more than the cost inside a minute, so each
  swap is priced twice: at the candle before it and at the candle after it. A fill is called far off
  the market only when it is 3% or more short on both sides.
- **Who took what?** The ledger groups sampled swaps by the app or router program that sent them and
  by the accounts that received side payments from 3 or more wallets.
- **What do I send to get it back?** For a fill far off the market, the swap page gives the evidence
  as plain text: amounts, reference prices with their candle times, the arithmetic and the
  transaction link.

One real case, found and audited by the agent: on 2026-12-01 a wallet swapped 30,127.62 CASH (a
dollar token, worth 30,154.01 USD) and received 244.39 SOL worth 18,090.88 USD. Short by 12,217.52 USD,
40.31% of what went in, and still 37.49% short at the price one minute later.

```
shortchange swap qiJibTZrP7RMcYN3ps4ba4ArZ252H1ENnr92ou9MseKZtciobrPJNsgaPf3UFNjGDmWuCFznZzymmxeDfoEjMeo --claim
```

![One swap, audited](docs/swap.png)

## Run it

Needs Rust 1.88 or newer, a Coingecko pro API key (the onchain endpoints) and a Helius API key.

```
cp .env.example .env          # then put the two keys in it
set -a; . ./.env; set +a
cargo build --release
./target/release/shortchange serve --sample-every 10
```

Open http://127.0.0.1:8795. The ledger fills as the agent samples: 20 trending pools by 5 swaps
every 10 minutes, into `data/ledger.jsonl` (`--pools` and `--per-pool` change the size). Paste a
wallet address or a transaction signature to audit it.

The server keeps its own spending in check: at most 10,000 Coingecko calls and 1,500 Helius requests
per UTC day, of which the sampler may use 6,000 Coingecko calls, and 20 audits per client address in
10 minutes. Past a limit it refuses and says so.

Other commands:

```
shortchange swap <signature> [--claim]     audit one transaction; --claim prints the evidence text
shortchange audit <wallet> [--days 7]      audit a wallet's swaps, one JSON line each
shortchange sample                         one sampling round into the ledger
shortchange ledger                         the ledger's totals as JSON
shortchange reaudit --from OLD.jsonl       audit an older ledger again after a rule change
shortchange fingerprint [--bytes N]        lines, bytes and SHA-256 of the ledger, to check a memo against
shortchange anchor                         send today's fingerprint as a memo (needs SHORTCHANGE_KEYPAIR)
cargo test                                 55 tests, no network
```

## For other agents (MCP)

The server speaks the Model Context Protocol at `/mcp` (JSON-RPC over HTTP, one request per POST, no
session). An agent that trades can call it after every swap and learn what the swap cost.

| Tool | Input | Returns |
|---|---|---|
| `audit_swap` | `signature` | the full audit of one transaction, with the evidence text when it is far off the market |
| `audit_wallet` | `wallet` | totals and one line per swap for the wallet's newest swaps of the last 7 days |
| `swap_cost_ledger` | none | the ledger: cost per app, router and fee account, and the worst fills |

Client configuration:

```json
{"mcpServers": {"shortchange": {"type": "http", "url": "http://127.0.0.1:8795/mcp"}}}
```

It answers both the `initialize` handshake (protocol revisions 2025-03-26 to 2025-11-25) and
`server/discover` (2026-07-28). Tested with Claude Code as the client.

## How Coingecko API is used

Every price in an audit is a Coingecko onchain candle, and the agent's sample comes from Coingecko's
trending pools. All calls go to `pro-api.coingecko.com/api/v3/onchain/networks/solana`:

| Endpoint | Used for |
|---|---|
| `/tokens/{mint}/ohlcv/minute` | the token's reference price: close of the minute candle before the swap, its low and high, and the close of the first candle after it |
| `/pools/{pool}/ohlcv/minute` | SOL in USD from the busiest SOL/USDC pool, for the same two candles |
| `/trending_pools` | which pools the agent samples each round |
| `/pools/{pool}/trades` | recent swaps of a trending pool: the signatures to audit |
| `/wallets/{address}/trades` | a wallet's recent swaps for the wallet check |

Coingecko's trade rows are used to find swaps, never for amounts: a route through a pool that is not
indexed is missing from the rows, so amounts always come from the transaction.

## How Solana is used

- Amounts come from the transaction's balance changes for the wallet: SOL, wrapped SOL and every
  token account it owns, plus the network fee and tips. Read through Helius (parsed transactions and
  the `getTransaction` RPC method).
- Swaps sent by an app's relayer are audited for the wallet that owned the funds, found among the
  transaction's signers. Arbitrage loops (one signer, tokens only moving between pools) are skipped.
- Side payments are attributed to their receiving accounts, which is how the ledger shows what each
  fee account takes.
- Once a UTC day the agent writes the ledger's fingerprint to Solana as a memo transaction, built
  and signed by hand (no SDK): `shortchange:v1:<day>:<lines>:<bytes>:<sha256>`. The ledger file only
  grows, so its first `<bytes>` bytes hash to every earlier memo. Download `/ledger.jsonl` from the
  site and check with `shortchange fingerprint --ledger ledger.jsonl --bytes <bytes>` or
  `head -c <bytes> ledger.jsonl | sha256sum`. The page links the newest memo.
- Rent locked in the wallet's own token accounts is listed apart and never counted as a cost.
- Program, relayer and fee account names come from `labels.json`, each with a public source that
  shows the address. Everything else is shown by address.

## Method and limits

- Reference before: the close of the last minute candle that started before the swap's minute, at
  most 3 minutes old. Reference after: the first candle after it, within 3 minutes. USDC and USDT are
  taken at 1.00. With no candle in range there is no verdict.
- When a reference moved more than 10% between the two candles, the fill is not judged.
- A transaction that came back 10% or more above the market on both sides is not judged either: it
  holds more than a swap (a deposit from elsewhere, a receipt token minted for a deposit), or the
  reference is not the price it traded at.
- Token for token swaps with no SOL or dollar side are not judged.
- On a token with a single pool, a swap's own lasting price impact shows up as the price after it,
  so the fill reads as in line.
- A wallet check reads the newest 60 swaps of the last 7 days; swaps a relayer sent for the wallet
  are found only among its newest 100 transactions.
- The ledger is a sample of trending pools, not of all Solana swaps.

The expected values in `tests/` were worked by hand from the fixtures in `fixtures/`, which are real
transactions and candles saved from the two APIs.

![The swap page on a phone](docs/swap-phone.png)

Data by [Coingecko API](https://www.coingecko.com/en/api/). Transactions read from Solana.

MIT license, see [LICENSE](LICENSE).
