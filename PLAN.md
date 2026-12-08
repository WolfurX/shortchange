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
- SOL sent to the wallet's own token account is rent it gets back on closing the account: listed as `rent_locked`,
  never a cost. The wallet's token accounts are those in its balance changes and those named beside it in the
  token transfers (temporary accounts end at zero and have no balance change). My first table counted two such
  rents in `28ks6t9a` as side payments; the review of slice 1 and a live run caught them.
- SOL wrapped into the wallet's own account and sent on is the swap input, and SOL that arrives wrapped and is
  unwrapped to the wallet is the proceeds; neither is a payment. (The first build dropped such sales as "not the
  wallet's swap": 16 of 52 transactions in a live run.)
- A cut of the proceeds sent on in the token received (at most 5% of them) is a side payment in that token, and
  `got` counts the proceeds gross. Cuts taken from a token the wallet only passed through stay in the shortfall.
- Out of scope in v1: token to token with no SOL or stablecoin side.

## Found while checking slice 1 (2026-12-08)
- Live run on three public wallets, 3 days: 52 swaps, all parsed, 44 with a reference. Median cost 0.41% of what
  the wallet gave; 1.32% of 5,201 USD in total, of which side payments 0.60% and execution shortfall 0.72%;
  network fees under 0.01%.
- The previous-minute close alone misjudges fast tokens: three swaps came out at +17%, +31% and -40% on coins
  that moved that much within minutes. So a fill is called far off market only when it is worse than the market
  both the minute before and the minute after (the price came back, as in the 2026-12-01 CASH swaps); a cost
  that the next minute confirms is drift and is labelled so. This goes in with slice 2, because the ledger's
  "worst fills" list is noise without it. Swaps younger than three minutes wait for their after-candle.

## Slices (each with its check)
1. Audit engine and CLI. `shortchange audit <wallet> [--days N]` prints one JSON audit per swap.
   Check: unit tests on the six recorded fixtures give the expected values below; one live run on a public wallet.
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
| `28ks6t9a` (0.99 SOL for 6,651,619.745127 tokens) | 62.414686 | swap input 61.722336, network fee 0.003149, side payments 0.689201 (two receivers, 11,054,493 lamports); rent of 1,513,840 and 1,559,560 lamports to the wallet's own new token accounts left out | 62.523288 | -0.108602 | -0.1740% |
| `xxqZjQeN` (0.199 SOL, wrapped first, for 26,641.691196 tokens) | 12.298797 | swap input 12.234119, network fee 0.002585, side payments 0.062093 (10,000 and 1,000,000 lamports) | 12.234588 | 0.064208 | 0.5221% |
| `ffSXtqqE` (407,518.457198 tokens for 107.146641 USDC gross) | 108.908019 | swap input 108.288748, network fee 0.025268, side payments 0.594003 (985,203 lamports and 0.535733 USDC out of the proceeds) | 107.146641 | 1.761378 | 1.6173% |
| `2M8TSiZ5` (1,670,007.994777 tokens for 7.754996641 SOL, received wrapped) | 480.436387 | swap input 475.727375, network fee 0.005217, side payments 4.703794 (1,916,862 lamports, and 77,549,966 lamports which is 1.00% of the proceeds) | 459.033160 | 21.403227 | 4.4550% |

References used, in table order: SOL 61.40828324227616, 61.2103774985534, 62.34579385745103, 61.47798477229396,
59.14477413405406, 59.19192245379129; tokens 0.057346397530880756, 0.0004384750042843364, 0.000009399708714355322,
0.00045922716986971404, 0.0002657272220520391, 0.00028486532811696923.
