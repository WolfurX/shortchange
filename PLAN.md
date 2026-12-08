# Shortchange (Coingecko Long Tail hackathon, AI Agents track, due 2026-12-15 23:59 UTC)

An agent that audits Solana swaps after the fact: what the wallet gave up, what it got, and how that compares
with the market a minute earlier. It keeps a public ledger of what swaps really cost per router and fee account,
and audits any wallet on request, with the evidence laid out for a refund claim when a fill is far off market.

Rizki's decisions (2026-12-08): this idea for the agents slot once struk moves to Seeker; built around
"App ledger plus wallet audit"; name Shortchange. Background, premise tests and the field count:
`~/wiki/pages/projects/shortchange.md` and `coingecko-long-tail.md`.

## What the data can and cannot do (measured 2026-12-08)
- Coingecko's wallet trade rows miss route legs through pools it does not index (fixture `2kyuWhpu`: the wallet
  sent 50.2 USDC, the rows show 11.84). So amounts come from the transaction itself (Solana RPC, wallet balance
  changes), and Coingecko supplies the market reference: the token's minute candles, and SOL in USD from the
  busiest SOL/USDC pool (`Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE`). The token endpoint's candles for SOL
  itself are sparse (35 minutes old in the fixtures), so SOL never uses them.
- The reference is the close of the minute before the swap. A token that moves 20% inside a minute makes the
  shortfall an estimate, so every audit carries the previous minute's low and high as a band, and only costs
  outside the band are called a loss. Explicit costs (network fee, tips, side payments) are facts from the chain.
- App names: side payments of about 1% of the trade are visible, but their receivers are many and unlabelled.
  The ledger groups by router program and by fee account; an app name appears only from a hand-checked
  `labels` file. No guessing.
- Some swaps are paid for by a relayer: the fee payer's balances do not change. The audit subject is the wallet
  asked about; a transaction where it has fewer than two asset changes is not its swap.

## Definitions (v1)
For wallet W and one transaction:
- `gave`: every asset W lost. SOL that went to an account which sends SOL back or takes part in W's token flow
  is swap input (net). SOL to a known tip account is a tip. Any other SOL from W to a third party is a side
  payment, listed with its receiver. The network fee counts when W is the fee payer.
- `got`: every asset W gained.
- Values in USD at the reference: token candle close of the previous minute; SOL from the SOL/USDC pool candle;
  USDC and USDT at 1.00 (stated on the audit).
- `cost_usd = gave_usd - got_usd`, `cost_pct = cost_usd / gave_usd`. Split: network fee, tips, side payments,
  and the rest as execution shortfall (pool fees, price impact, fees taken inside the route, drift).
- No reference candle within 3 minutes before the swap: no verdict.
- Out of scope in v1: token to token with no SOL or stablecoin side, rent for new token accounts (no fixture yet).

## Slices (each with its check)
1. Audit engine and CLI. `shortchange audit <wallet> [--days N]` prints one JSON audit per swap.
   Check: unit tests on the three recorded fixtures give the expected values below; one live run on a public wallet.
2. Sampler and ledger: every few minutes take recent swaps from trending pools, audit them, append to a JSONL
   ledger; aggregate by router program and fee account. Check: a 2-hour run, ledger totals recount from the file.
3. Site: ledger page (cost by router and fee account, worst fills with evidence) and a wallet page.
   Check: screenshots at phone and desktop width, ui-craft pre-flight.
4. Refund evidence file for a far-off fill (the transaction, the candles, the arithmetic). Check: the 2026-12-01
   CASH swap, once its transaction is found through the RPC.
5. Solana use beyond reading: fingerprint of each day's ledger written to Solana as a memo. Deploy, README with the
   required sections, video. Deploys, the public repo and the Earn edit wait on Rizki's word.

## Slice 1: files
`Cargo.toml` (edition 2024; `serde_json` with `float_roundtrip`, `ureq` 3 with `json`; nothing else unless
needed), `src/lib.rs`, `src/tx.rs` (parsed transaction to W's effect: gave, got, network fee, tips, side
payments), `src/audit.rs` (effect plus references to an audit; pure, no network), `src/cg.rs` (token minute
candles, SOL reference candles, a wallet's recent swap signatures), `src/rpc.rs` (Helius parsed transactions by
signature), `src/main.rs` (CLI), `tests/fixtures.rs`, `.env.example` (`COINGECKO_API_KEY`, `HELIUS_API_KEY`).
Keys come from the environment only; never print them, never put them in a URL that is logged.
Fixtures in `fixtures/*.json`: `transaction` is Helius's parsed form, `coingecko_minute_candles` maps a mint to
`[unix, open, high, low, close, volume_usd]` rows fetched with `before_timestamp` = start of the swap minute (the
reference is the last row with a time before that), `sol_reference.candles` the same for SOL.

Known tip accounts (Jito): 96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5, HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe,
Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY, ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49,
DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh, ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt,
DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL, 3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT.

Expected values (worked by hand from the fixture numbers, not from the code; USD, tolerance 0.0001):

| Fixture | gave | of which | got | cost_usd | cost_pct |
|---|---|---|---|---|---|
| `2kyuWhpu` (50.2 USDC for 878.076185964 tokens) | 50.210701 | network fee 0.010701 | 50.354506 | -0.143805 | -0.2864% |
| `5qn9rjGa` (0.25 SOL for 34,397.651353 tokens) | 15.303757 | swap input 15.302594, network fee 0.000906, tip 0.000257 | 15.082510 | 0.221247 | 1.4457% |
| `28ks6t9a` (0.99 SOL for 6,651,619.745127 tokens) | 62.606300 | swap input 61.722336, network fee 0.003149, side payments 0.880815 (four receivers, 14,127,893 lamports) | 62.523288 | 0.083011 | 0.1326% |

References used: SOL 61.40828324227616, 61.2103774985534 and 62.34579385745103; tokens 0.057346397530880756,
0.0004384750042843364 and 0.000009399708714355322.
