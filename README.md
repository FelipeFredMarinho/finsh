# finsh

A terminal app to keep track of your Brazilian investments — buys, sells, dividends and
fixed income — in the spirit of Kinvo / Trademap, with everything stored locally in SQLite.

- **Variable income (B3):** stocks, FIIs, ETFs and BDRs. Average price (preço médio) with fees,
  realized and unrealized P&L, splits, reverse splits and bonus shares.
- **Live quotes** from Yahoo Finance (delayed, no API key), cached for offline use.
- **Position charts:** invested vs. market value over time for each ticker, from daily
  closes fetched on demand and cached.
- **Dividends:** dividends, JCP and FII rendimentos, with a 12-month chart.
- **Fixed income:** CDB, LCI/LCA, Tesouro, debentures — prefixed, % of CDI or IPCA+, valued with
  the official CDI/IPCA series from the Banco Central, with estimated income tax (regressive table).
- **Import from B3:** the *Negociação* and *Movimentação* extracts from the investor area
  (.xlsx or .csv). Re-importing the same file never creates duplicates.

## Install & run

```sh
cargo install --path .
finsh                 # data lives in ~/.local/share/finsh/finsh.db
finsh --db ./test.db  # or FINSH_DB=./test.db finsh
```

Press `?` inside the app for every key binding.

| Tab | What it shows | Keys |
|---|---|---|
| 1 Dashboard | equity, P&L, allocation strip, largest positions (overall or by class), dividends per month | `c` by class/overall · `r` refresh |
| 2 Positions | quantity, average price, price, day %, P&L, weight, dividends | `Enter` details (chart, stats, transactions) · `c` chart panel · `t` transactions · `a` add · `v` dividend · `e` asset class · `s` sort · `z` closed · `w` warnings |
| 3 Transactions | every buy/sell/event | `a` `e` `d` · `/` filter |
| 4 Dividends | proventos received | `a` `e` `d` · `/` filter |
| 5 Fixed income | gross/net value, estimated IR, return | `a` `e` `d` |
| 6 Import | B3 extract import with preview | `Enter` |

Numbers accept `1.234,56` or `1234.56`; dates are `dd/mm/yyyy`.

## How values are computed

- **Average price:** each buy adds `qty × price + fees` to the cost; sells don't change the
  average and realize `qty × (price − average) − fees`. Same-day buys are applied before sells.
- **Corporate events:** *Split* adds shares at zero cost, *Reverse split* removes shares keeping
  the cost, *Bonus* adds shares at the declared unit cost. Quantity is the number of shares
  added/removed (e.g. 100 shares and a 1:2 split → 100).
- **Fixed income:** prefixed `(1 + rate)^(business days / 252)`; CDI compounds each day's
  official rate × your %; IPCA+ compounds monthly IPCA (pro rata) plus the spread. Business days
  use the national holiday calendar. A `~` marks values projected with the last known rate, `M`
  a value you typed in (use *Current value* to match your broker exactly). Fill *Redeemed on* /
  *Amount received* when a bond is sold or paid out.

## Caveats

- B3 exports don't include brokerage fees, and JCP comes as the credited amount — edit entries
  if you want them exact.
- Asset classes of imported tickers are guessed (`…11` → FII, `…34` → BDR); fix ETFs/units with `e`
  in Positions.
- Quotes come from Yahoo's unofficial endpoint and are delayed ~15 minutes.
- Chart history uses Yahoo's daily closes, un-adjusted for splits so they match the share
  counts you held; splits must still be recorded as transactions.

## Development

```sh
cargo test                                         # unit + UI tests (offline)
cargo test -- --ignored live_market_data --nocapture  # hits Yahoo and the Banco Central
cargo clippy --all-targets -- -D warnings
```

Layout: `domain/` (pure calculations), `db/` (SQLite + migrations), `market/` (background
fetch thread), `import/` (B3 parser), `app/` (state, keys, forms), `ui/` (ratatui rendering).
