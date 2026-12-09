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
- Out of scope in v1: token to token with no SOL or stablecoin side (verdict `token_for_token`, no figures).
- The wallet's SOL balance change is the truth. The parsed transaction lists payments but not always their
  refund (an account opened and closed in one go), so when no SOL reached the wallet and the listed payments
  add up to more than it lost, the surplus is payments that came back and they are dropped.
- Proceeds that never rest in the wallet (a token received in the route and sent on whole to an account that
  sends nothing) still count as `got`, with `delivered_to` naming the account.
- A wallet that gave nothing is not a swap (arbitrage round trips, fee claims).
- Found on the first 1,900 ledger lines, each now a fixture: `47v1fjqx` (delivered proceeds, read before as a
  100% loss), `5kMsxv5Y` (token for token with two refunded payments read as SOL income), `3Pyar3DT` (arbitrage).
- Open: a token whose Coingecko price does not match what it trades at (`HkRQ6Q...`, 2.4 times apart, steady
  candles with volume). After the resample, count what is left beyond 50% and decide a guard.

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

## Slice 2: the after-reference, the sampler and the ledger

### 2a. After-reference and verdict (`src/audit.rs`, `src/cg.rs`, `src/main.rs`, `tests/fixtures.rs`)
- The after-reference of an asset is the close of the first candle that opens after the swap minute
  (`start < ts <= start + 180`). The fixtures now hold those rows in the same candle lists.
- `cost_after_usd` and `cost_after_pct`: the same sum as the before figures with every asset (SOL for the fee,
  tips and side payments included) valued at its after-reference; stablecoins at 1.00.
- `floor_pct` = the smaller of `cost_pct` and `cost_after_pct`: what the swap cost against whichever side of it
  is kinder to the venue.
- `verdict` (a string, replacing the boolean): `no_reference` (no before-reference: no costs at all),
  `one_sided` (before only: costs, no after figures, no floor), `off_market` (`floor_pct >= 3.0`), `in_line`.
- Each tip and side payment in the JSON gains `usd` (at the before-reference) when the audit has costs.
- The Coingecko client fetches candles once per asset and swap: `before_timestamp = start + 180`, `limit = 7`.
  The CLI's `audit` keeps its output shape apart from the fields above.
- Limit, stated on the page later: on a token with a single pool, a swap's own lasting price impact shows as
  the after-price and so reads as in line.

Expected after-values (by hand, same tolerance as the table above):

| Fixture | gave (after) | got (after) | cost_after_usd | cost_after_pct | floor_pct | verdict |
|---|---|---|---|---|---|---|
| `2kyuWhpu` | 50.210713 | 51.941672 | -1.730959 | -3.4474 | -3.4474 | in_line |
| `5qn9rjGa` | 15.343096 | 14.805373 | 0.537723 | 3.5047 | 1.4457 | in_line |
| `28ks6t9a` | 62.356199 | 69.820886 | -7.464688 | -11.9710 | -11.9710 | in_line |
| `xxqZjQeN` | 12.325439 | 12.136818 | 0.188621 | 1.5303 | 0.5221 | in_line |
| `ffSXtqqE` | 111.384801 | 107.146641 | 4.238160 | 3.8050 | 1.6173 | in_line |
| `2M8TSiZ5` | 472.220833 | 457.835322 | 14.385511 | 3.0464 | 3.0464 | off_market |

After-references, same order: SOL 61.47735020576691, 61.36771983642207, 62.287371196771616, 61.6111646084276,
59.120291476818096, 59.037462357828524; tokens 0.05915394731878091, 0.00043041814136886,
0.000010496824709655098, 0.000455557351790626, 0.0002718050258151605, 0.0002799532163748617.
A fixture with its after rows removed gives `one_sided`.

### 2b. Sampler (`src/sample.rs`, `src/cg.rs`, `src/main.rs`)
`shortchange sample [--pools N] [--per-pool M] [--ledger PATH]` (defaults 10, 10, `data/ledger.jsonl`):
- Pools: `GET /onchain/networks/solana/trending_pools?page=1`, `data[].attributes.address`, first N.
- Trades of a pool: `GET /onchain/networks/solana/pools/{pool}/trades` (last 24 hours, up to 300 rows),
  `data[].attributes`: `block_timestamp` ("2026-12-08T02:17:05Z"), `tx_hash`, `tx_from_address`,
  `volume_in_usd` (a string). Take the newest M per pool that are at least 240 seconds old, at least 10 USD, and
  whose `tx_hash` is not already in the ledger file or picked earlier in this run.
- Parse them through Helius in batches; skip a transaction with a non-null `transactionError`; the audit subject
  is `tx_from_address`; `tx::effect` returning `None` counts as skipped.
- Candles are cached within the run by (mint, swap minute start).
- Each audit is appended to the ledger as one JSON line: the audit's JSON plus `pool`, `source` (Helius's
  `source`), `programs` (the distinct `instructions[].programId` values, in order) and `sampled_at` (unix).
  The file and its directory are created when missing. One summary line to stderr.

### 2c. Ledger (`src/ledger.rs`, `src/main.rs`, `labels.json`, `tests/ledger.rs`)
`shortchange ledger [--ledger PATH] [--min-wallets K]` (default K = 3) prints one JSON object:
- `totals` and `routers[]`, each with: `swaps`, `wallets` (distinct), `volume_usd` (sum of `gave_usd`),
  `median_cost_pct`, `cost_share_pct` (sum of `cost_usd` over volume), `side_payment_share_pct`,
  `shortfall_share_pct`, `off_market`. Only records judged `in_line` or `off_market` count (since the third
  round below; before it every record with costs counted and a `two_sided` field said how many had a floor).
- A swap's router is the first of its `programs` that is not infrastructure (System
  `11111111111111111111111111111111`, `ComputeBudget111111111111111111111111111111`,
  `ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`, `TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA`,
  `TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb`). Each router row carries `program` and `name`; the name comes
  from `labels.json` (`programs`, compiled in with `include_str!`), otherwise it is null. Routers sort by swaps.
- `fee_accounts[]`: every receiver of a side payment (SOL or token) seen from at least K distinct wallets, with
  `receiver`, `name` (from `labels.json` `fee_accounts`, else null), `swaps`, `wallets`, `total_usd`,
  `median_share_pct` (the payment's USD over that swap's `gave_usd`). Sorted by swaps.
- `tests/ledger.rs` builds the six fixture audits in memory (programs from each fixture's transaction) and checks,
  with K = 1: totals swaps 6, wallets 3, volume 729.572347; router "Jupiter v6" swaps 1, volume 50.210701;
  router `FLASHX8DrLbgeR8FcfNV1F5krxYcYMUdBkrP1EPBtxB9` (name null) swaps 2, wallets 1, volume 542.851073,
  off_market 1; router `B3111yJCeHBcA1bizdJjUFPALfhAfSRnAbJzGUtnt56A` (name null) swaps 3, wallets 1, volume
  136.510573; fee account `8Xn4YW9vTrW3MXkLdT2vbxd3ykcpMQK5iy9RuD146H6y` swaps 2, wallets 1, total_usd 0.597211,
  median_share_pct 0.4959 (tolerance 0.001). With K = 2 the fee account list is empty.

### Slice 2 result (2026-12-08)
- One run over 20 trending pools: 380 swaps picked, 275 audited, 250 with costs (184 wallets, 34,197 USD), 25
  without a reference, 8 one-sided, 12 off market of 242 two-sided. Median cost 1.31%, 1.61% of volume (side
  payments 0.20%, shortfall 1.40%). The ledger's totals match a recount of the file done outside the code.
- 105 of 380 (28%) are skipped as `not_the_senders_swap`: the address Coingecko gives as sender has fewer than
  two asset changes (relayed or program-held funds). Skips are written to the ledger with the reason so a later
  run does not pick them again. Finding the real owner in those transactions is open.
- Routers seen: Jupiter v6 96 swaps (cost 1.13% of volume), `DF1ow4ts...` 27 (1.90%, side payments 0.41%),
  `6Vo3245e...` 25, `proVF4pM...` 19, `pAMMBay6...` 15, `B3111yJC...` 8, `FLASHX8D...` 8 (side payments 1.17%).
  Fee accounts seen from 3+ wallets: five that take between 0.33% and 0.50% of the trade.

## Slice 3: the site (`src/serve.rs`, `src/main.rs`, `src/lib.rs`, `src/ledger.rs`, `Cargo.toml`, `site/index.html`, `site/worst.json`, `tests/serve.rs`)

`shortchange serve [--port P] [--ledger PATH]` (defaults 8795, `data/ledger.jsonl`), on `tiny_http`, binds
127.0.0.1. Routes:
- `GET /` and `GET /w/<wallet>`: `site/index.html` (compiled in with `include_str!`; one file, CSS and JS inline,
  no build step, no CDN script). The page reads the path and shows the ledger or a wallet's audit.
- `GET /api/ledger`: `ledger::summary` with K = 3, plus `sample` (`lines`, `counted`, `unsteady_market`, `skipped`,
  `no_reference`, `first_swap_ts`, `last_swap_ts`, the swap timestamps) and `worst`: the off-market records sorted
  by the floor cost in USD (`floor_pct / 100 * gave_usd`), largest first, at most 20, each the full ledger record
  plus `router` (`program`, `name`) and `floor_usd`. The file is read on every request (it grows while the
  sampler runs).
- `GET /api/audit?wallet=<address>`: the wallet's swaps of the last 7 days through the same path as the CLI
  (at most the 60 newest signatures), as `{wallet, days, swaps: [audit...], totals: {the ledger row fields},
  skipped}`. The address must be 32 to 44 base58 characters, else 400 with `{error}`. One audit runs at a time
  (a mutex; a second request waits), and a wallet's result is kept in memory for 10 minutes. Upstream failures
  give 502 with `{error}` and never carry a key.
- Anything else: 404.
- `tests/serve.rs` (no network): the worst list built from the six fixture audits holds exactly `2M8TSiZ5` with
  `floor_usd` 14.6360 (tolerance 0.001; 3.0464% of 480.436387), and the address check accepts the fixture
  wallets and rejects `abc`, a 45-character string and one holding `0`, `O`, `I` or `l`.

The page (design read; the build follows `~/wiki/skills/ui-craft/SKILL.md`, steps 2 to 6):
- Kind and audience: a public ledger with a lookup, for people who swap on Solana from wallet apps and trading
  bots; judges second. Light theme, mobile first.
- Character: blunt, exact, a little dry. World: the weights and measures office, the inspector who checks that a
  kilo is a kilo (cool paper neutrals, ink, one accent the colour of an inspector's stamp). Not a receipt, till
  roll or torn paper: two of Rizki's other projects own that object.
- Signature object, the one place colour goes: the short bar. A full-width bar is what the wallet gave; the part
  that never came back is cut from its end and hatched in the accent, split into what was taken openly (side
  payments, tips, network fee) and the shortfall. Every router row, the totals, and each audited swap use it.
  A negative cost (the wallet came out ahead) is a plain bar with the figure, no cut.
- Ledger view, top to bottom: one headline in the reader's words and a wallet field with a "Check wallet"
  button; the totals as one sentence with real figures and the short bar; routers ranked by swaps (name, or the
  shortened program address marked as unnamed; swaps, wallets, volume, cost share with its bar, off-market
  count); fee accounts (shortened address, swaps, wallets, median share of the trade); the worst fills, each
  opening to its evidence (what was given and got, both reference prices with their times, the side payments
  with receivers, the arithmetic, a link to the transaction on Solscan); a closed `<details>` at the end on how
  it is measured, with the limits (single-pool tokens, relayed swaps skipped, names only where verified).
- Wallet view: the address, one verdict sentence (N swaps, cost in USD and percent, how many far off market),
  the short bar, then each swap as a row that opens to the same evidence block. States: loading (a wait of
  seconds: indicator per the skill's loading rule), no swaps found, upstream error, invalid address.
- Figures: USD with two decimals, percentages with two, through `Intl.NumberFormat`; tabular numerals;
  addresses middle-truncated with the full value on tap. No count-up, no draw-in on charts; motion only where
  the Motion gate keeps it.
- Dev fixture: `?data=worst` makes the page read `site/worst.json` (served only when the binary runs with
  `--dev`), built per the skill's worst-case reference: long names, a ten-digit percentage, zero routers, one
  router, an empty wallet. The hook stays out of a release without `--dev`.

## Third parser round and the reference guard (2026-12-08)

The second ledger (760 lines) still held 22 swaps beyond 20% either way and a router with a negative
total. Read by hand, two causes and three gaps:

- **Unsteady market.** 39 of 462 two-sided swaps sat in a window where the token's reference moved more
  than 10% from the candle before the swap minute to the one after (`HaPNBJ...` and `4it4au...` mostly): the
  before-cost read -20% to -69% and the after-cost about 0. Rule: `reference_move_pct` is the largest move of
  any reference between its before and after candle; past `STEADY_PCT` = 10 the verdict is `unsteady_market`
  (checked before `off_market`), and the ledger counts only `in_line` and `off_market`. One-sided swaps are out
  of the ledger too, since their steadiness cannot be checked. Fixture `28ks6t9a` moved 11.6718% and is now
  `unsteady_market`; the ledger test counts 5 swaps, 667.157661 USD (729.572347 less its 62.414686).
- **Round trip.** `64Yg13QN`: an arbitrage loop that sent 23.737914 USDC out and got 23.632077 back read as a
  swap of 0.19 USD at 90% cost. Rule: a wallet whose net loss of a mint is at most half of what it sent out of
  that mint is not in a swap (`None`).
- **Gas float.** `5dFWZkra`: `6TeBJ1...` sends the wallet 0.05 SOL in the transaction before and the swap
  sends back what is left (48,479,423 lamports) plus 0.091149 USDC. Read as a cost this made a 1.04% swap look
  like 8.46%. A single transaction cannot see the loan, so the rule is a proxy: SOL sent to an account that sends
  no tokens and is paid a token fee by the wallet in the same transaction is `float_returned`, neither trade nor
  cost. SOL to an account that sends tokens stays in the trade; SOL to any other sink is a side payment. Known
  limit: a sponsor that takes no token fee reads as a side payment.
- **Fee from the token given.** A send of the given token to an account that sends no tokens, at most 5% of
  what was given, is a token side payment and comes out of `gave` (as SOL side payments do): 3.72 USDC of 372
  in `3ouzzq92`, 0.091149 USDC in `5dFWZkra`, 120 of 60,000 `HkRQ6Q` in `5kMsxv5Y`.
- **Wrap account passed through.** `3ouzzq92`: the route crossed the wallet's wrap account with nothing net
  and left it open; its 1,488,440 lamports read as SOL given. The rent rule now needs a wrap account, not a
  net wrapped flow.

Hand-worked (before / after): `5dFWZkra` gave 35.442307 (fee 0.000416, side 0.441890 = 0.091149 USDC +
18.55618 `Ai66LH`), got 35.074124, cost 0.368183, 1.0388% / 0.411923, 1.1622%, floor 1.0388, move 0.126%.
`3ouzzq92` gave 372.079899 (swap 368.28, fee 0.020610, side 3.779289 = 3.72 USDC + 1,000,000 lamports), got
360.744858, cost 11.335041, 3.0464% / 6.787261, 1.8241%, floor 1.8241, age 120, move 1.2607%.

Cut list: a receiver is listed only when its median take is at least 0.05% of the swap (14 of 31 were dust
at 0.001% to 0.012%). `shortchange reaudit --from OLD [--ledger NEW]` audits an older file's swaps again.

Result on the same 760 sampled swaps, recounted outside the code and equal to `shortchange ledger`: 421
counted (398 in line, 23 off market), 310 wallets, 60,169.84 USD, median cost 1.1801%, cost 1.5682% of volume
(side payments 0.3052%, shortfall 1.2548%), range -8.47% to 13.61%; 39 unsteady, 19 one-sided, 46 without a
reference, 36 token for token, 199 skipped. Two of the top fills checked by hand against the transaction:
`4NXCr7XL` (149.87 USDC bought 2.19968 SOL, 68.13 USD per SOL against 59.3) and `5GDSaWuZ` (2.5% fee in USDC
and a 7% worse token price).

## Relayed swaps and proceeds paid onward (2026-12-09)

Of the 760 sampled transactions 199 were skipped because the sender had no swap of its own. Read by hand
(24 of them): two kinds.

- **Relayed swap.** A relayer sends the transaction and pays the network fee, tips and account rent; the owner
  of the funds co-signs. The RPC form of the transaction (`getTransaction`, json encoding,
  `maxSupportedTransactionVersion` 1: version 1 transactions exist) lists the signers as the first
  `numRequiredSignatures` account keys. A pool cannot sign, so the one co-signer with a swap is the owner.
  `tx::signers`, `tx::relayed`, `rpc::Client::signers` (batches of 25). The audit is the owner's: `wallet` is the
  owner, `relayer` the fee payer, network fee 0. `relayer` is set on every effect whose wallet is not the fee
  payer (Coingecko's `tx_from_address` is sometimes the owner already).
- **Arbitrage loop.** One signer, tokens only move between pools, the sender keeps a few cents. Nobody's swap;
  stays `not_the_senders_swap`.

Coingecko lists a wallet's trades by sender, so a wallet check on a relayed wallet found nothing. The check now
also reads the wallet's newest 100 transactions from Helius (`rpc::Client::history`) and takes the swaps another
account sent (`serve::relayed_swaps`); the newest 60 swaps in total are audited.

That turned up a false alarm: a wallet sold 0.101106035 SOL for 6.058087 USDC and paid 5.931182 of it onward in
the same transaction; read by its net change it had lost 98%. Rule: a send of the received token from the wallet
to an account that sends no tokens, larger than the 5% cut limit, is proceeds paid onward. It is added back to
`got` and listed in `delivered` (which replaces `delivered_to`).

Not handled: a relayer's rent for the owner's temporary wrap account can end in the owner's wallet when the
account closes (1,488,440 lamports in `2YRR4tv5`); it is not counted as proceeds.

Expected values, worked outside the code from the fixture numbers (USD):

| Fixture | gave | of which | got | cost_usd | cost_pct | after: gave, got, cost, pct | floor |
|---|---|---|---|---|---|---|---|
| `2YRR4tv5` (relayer `FHpcNS...`, owner `EFdZKp...`: 25.648606 USDC for 78,548.328612 tokens) | 25.648606 | swap input 25.353304, side payments 0.295302 (0.114605 USDC to `KfHbT5...`, 0.180697 USDC to the relayer) | 25.512514 | 0.136092 | 0.5306% | 25.648606, 25.285248, 0.363358, 1.4167% | 0.5306 |
| `3Xvo78UZ` (relayer `AgmLJB...`, owner `EMk3KN...`: 16 USDC for 55,476.825234 tokens) | 16.000000 | swap input 15.68, side payment 0.32 USDC to `R4rNJH...` | 16.336272 | -0.336272 | -2.1017% | 16.0, 15.558709, 0.441291, 2.7581% | -2.1017 |
| `vzBDrFV8` (owner `EFdZKp...`: 0.101106035 SOL for 6.058087 USDC, 5.931182 paid on to `5Zs2Gi...`) | 6.037902 | swap input 6.033849, side payment 0.004053 USDC to the relayer | 6.058087 | -0.020185 | -0.3343% | 6.053968, 6.058087, -0.004119, -0.0680% | -0.3343 |

References: `2YRR4tv5` token 0.000324800211276386 before, 0.0003219068833103174 after (move 0.8908%);
`3Xvo78UZ` 0.00029447020587026443 and 0.0002804542065958734 (4.7597%); `vzBDrFV8` SOL 59.67842281864169 and
59.83733214269402. `5CLKgYQn` is the arbitrage loop: one signer, no swap.

Result on the same 760 transactions, recounted outside the code and equal to `shortchange ledger`: 481 counted
(454 in line, 27 off market), 360 wallets, 71,170.49 USD, median cost 1.3367%, cost 1.7374% of volume (side
payments 0.3272%); 127 still skipped (arbitrage loops), 52 no reference, 43 unsteady, 37 token for token, 20
one-sided. Relayed: 130 swaps, median 2.19%, cost 2.89% of volume, 14 off market. Sent by the wallet itself: 351
swaps, median 0.92%, cost 1.29%, 13 off market. Relayers: `AgmLJBMD...` 93 swaps (fee to `R4rNJH...`),
`FHpcNSe6...` 21 (takes a USDC fee itself in each, about its own SOL outlay, plus `KfHbT5...`). Costliest fill
`5rHvzNXW` (17.0%, floor 14.7%): its route swapped 0.0013497 cbBTC for 0.00115664 of the bitcoin token
`3NZ9JM...`, 14% under par, where other routes get 0.999. Wallet check on the relayed wallet: 60 swaps in 9.9 s.

## Slice 4: one swap by signature, the evidence text, the 2026-12-01 CASH swap (2026-12-09, cd82d80)
- `shortchange swap <signature> [--claim]`, `/api/swap?signature=`, page `/s/<signature>`; `src/claim.rs` writes
  the evidence as plain text for a fill far off the market.
- Fixture `qiJibTZr` (2026-12-01 12:59:30 UTC, Jupiter v6): 30,127.624793 CASH for 244.392565808 SOL. Hand-worked:
  gave 30308.402220, got 18090.877946, cost 12217.524275 (40.3107%); after 28860.317157 / 18040.589363 / 10819.727793
  (37.4900%). Found by `getBlockTime` binary search and a `getBlock` scan of the Orca CASH/SOL pool's minute.
- Two parser rules it needed. SOL proceeds delivered to another account: the wallet received wrapped SOL, its own
  SOL did not rise, and an account with no token changes gained the amount (within `MAX_RENT`): counted as proceeds
  and listed in `delivered`. Fee in wrapped SOL: with SOL as one side, a wSOL send from the wallet to an account that
  sends no tokens, at most 5% of the larger wSOL leg, is a side payment (this surfaced a 0.5% fee in `5qn9rjGa`).
- The floor in USD is the cost on the side with the smaller percentage, on the page and in `ledger::worst`.

## Slice 5: for agents and for a public box (2026-12-09)
- MCP endpoint `/mcp` (`src/mcp.rs`, `tests/mcp.rs`): `audit_swap`, `audit_wallet`, `swap_cost_ledger`. Plain JSON
  answers, no session, no stream; answers `initialize` (2025-03-26 to 2025-11-25) and `server/discover`
  (2026-07-28, which dropped the handshake, sessions, ping and the GET stream). Shapes read from the specification.
  Checked with Claude Code as the client: it called `audit_swap` and reported the hand-worked CASH figures.
  Not done from the 2026-07-28 revision: the `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name` header checks.
- Names (`labels.json`, with a `sources` map): each address was read in the cited file by me, not taken from the
  research report. A swap sent by a named relayer is filed under the app (`kind: relayer`), since FOMO sends through
  the OKX router and DFlow. Lighthouse is infrastructure. Left unnamed for want of a source that is the project's
  own or two independent ones: `GMGNreQc`, `term9YPb`, `hydHwdP5`, `58PMEdUA`, relayer `FHpcNSe6`, fee accounts
  `8Xn4YW9v`, `Af35pWcC`, `9yj3zv`, and FOMO's helper program `6JM5ERw7` (not a router).
- `serve --sample-every MINUTES [--pools 20] [--per-pool 5]`: the sampler runs inside the server.
- Memory: the ledger page read the whole file per request, 809 MB at 69,000 lines (one day at 20 by 20 every
  10 minutes). `ledger::read_slim` keeps whole records only for fills far off the market; the answer is cached
  until the file grows, one computation at a time. 176 MB at 69,000 lines; same output as the full read on the
  real ledger. `ledger::read` skips a line still being appended.
- Spend guards (`src/guard.rs`): 10,000 Coingecko calls and 1,500 Helius requests per UTC day in the server (the
  key allows 500,000 Coingecko calls a month), the sampler pauses at 6,000, 20 audits per client address in
  10 minutes (the address is the peer, or the last `X-Forwarded-For` entry when the peer is loopback). The caps
  are in memory: a restart starts the day's count again. Probed on a dummy-key instance: 429 at request 21,
  a second address has its own count, `/.env`, `/.git/HEAD`, `/data/ledger.jsonl` and the dev route give 404.
- Attribution: "Data by Coingecko API" linked to coingecko.com/en/api/, the name spelled as the brand guide spells it.

## Slice 6: the ledger's fingerprint on Solana (2026-12-09)
Rizki's answers (2026-12-09): deploy on struk's box behind a new Pages project; memos signed by struk's anchor
wallet `6iEXfU...`; repo private now, public with the submission; Earn edit after he sees the draft.
- `src/anchor.rs` (lifted from struk's): once a UTC day, before the day's first sampling round, the SHA-256 of the
  ledger file up to its last whole line goes out as a memo `shortchange:v1:<day>:<lines>:<bytes>:<sha256>`, recorded
  in `anchors.jsonl` beside the ledger. The file is append-only, so `fingerprint --bytes N` checks any earlier memo.
  A re-audit that rewrites the ledger breaks that for older memos; it is done before the deployed ledger starts.
- `/ledger.jsonl` streams the file (counted by the per-address limit); `/api/ledger` carries the newest 5 anchors.
- Checked: fingerprint equals `sha256sum` on the real file; one memo sent on mainnet from a scratch copy
  (`chCv2g8XxHtb...`, slot 479232622, fee 5,000 lamports, the memo in the program log).

## The above-market guard (2026-12-09, 6677010)
The first full re-audit (2,878 lines) put DFlow at a cost of -12.5% of volume. Three records came back far above the
market on both sides: `2VsDfzNK` (243.90 USDC for a token worth 2,241 USD at Coingecko's price: a receipt token
minted for a deposit, 9 times its issue price), `4ApKKwyq` (three other accounts sent the wallet 4 SOL in the same
transaction, so it netted 5 SOL out for 9 SOL of tokens) and `2WWnmp57` (`HkRQ6Q`, the reference 0.72 of the traded
price with steady candles). Rule: `max(cost_pct, cost_after_pct) <= -10` is verdict `above_market`, not counted.
Six records between -3% and -10% on both sides stay judged. The mirror case (a transaction that holds more than a
swap and so reads as far off the market) is not caught by a rule; the evidence lists every receiver so a reader sees it.

## SOL proceeds the seller sends on (2026-12-09)
The largest flag of the re-audited ledger, `2YkEho1N` (50% short, 366.76 USD), was false: the wallet sold for
6.106122357 SOL and sent 6.038942678 SOL of it to another account in the same transaction, read as a side payment.
Rule: a SOL send to an account outside the swap that exceeds half of the SOL the swap paid the wallet (wrapped SOL
received plus SOL from third parties) is proceeds paid onward, listed in `delivered`. The line is at half, not at the
5% used for tokens, because tips and fees on small swaps run to tens of percent of the SOL leg (measured on the ledger:
22 sends between 5% and 50%, all under 1 USD; only this one above 50% with real money). By hand: gave 370.783151,
got 365.977486, cost 4.805665 (1.2961%); after 370.204572 / 366.132760 / 4.071812 (1.0999%).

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
