# finsh

A terminal app to keep track of your Brazilian investments — buys, sells, dividends and
fixed income — in the spirit of Kinvo / Trademap, with everything stored locally in SQLite.

- **Variable income (B3):** stocks, FIIs, ETFs and BDRs. Average price (preço médio) with fees,
  realized and unrealized P&L, splits, reverse splits and bonus shares.
- **Live quotes** from Yahoo Finance (delayed, no API key), cached for offline use.
- **Position charts:** invested vs. market value over each ticker's latest holding period
  (ending on the sale for closed positions), from daily closes fetched on demand and cached.
- **Dividends:** dividends, JCP and FII rendimentos, with totals for this month, YTD, last 12
  months, last year and since the first payment, and a month-by-month chart of each year with
  bars split by asset class (stocks, FIIs, ETFs, BDRs).
- **Upcoming proventos:** dividends, JCP and FII rendimentos declared on B3 for what you hold,
  with the amount each pays on your shares at the record date (JCP net of 15% IR), until the
  payment shows up in an import.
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

Press `?` inside the app for every key binding. Tables move with `j`/`k`; `l` works as `Enter`
and `h` as `Esc` (in position details they step to the next/previous position).

| Tab | What it shows | Keys |
|---|---|---|
| 1 Dashboard | equity, P&L, allocation strip, largest positions (overall or by class), dividends per month | `c` by class/overall · `r` refresh |
| 2 Positions | quantity, average price, price, day %, P&L, weight, dividends | `Enter` details (chart, stats, transactions; `j`/`k` select a transaction, `Enter` edit, `d` delete) · `c` chart panel · `t` transactions · `a` add · `v` dividend · `e` asset class · `s` sort · `z` closed · `w` warnings |
| 3 Transactions | every buy/sell/event | `a` `e` `d` · `/` filter |
| 4 Dividends | proventos received, totals by period, monthly chart by class | `←`/`→` chart year · `a` `e` `d` · `/` filter |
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

## Corporate events

Movimentação is imported as follows:

- **Splits and bonus shares** (*Desdobro*, *Bonificação em Ativos*) add shares.
- **Subscriptions** (*Recibo de Subscrição*) become buys of the traded ticker (HGLG14 → HGLG11,
  ITSA10 → ITSA4). B3 rarely includes the price paid, so these come in at R$ 0 with a warning
  (Positions → `w`); edit them with the subscription price.
- **Fractions** (*Fração em Ativos*) become sales, priced by the *Leilão de Fração* payment —
  also when the payment is in the next year's file, as long as files are imported oldest first.
- **Reembolso** (proventos on lent shares, paid by the borrower) counts as a dividend.

Some events can't be imported because B3 only lists the new ticker:

- **Ticker changes, incorporations and fund mergers** (WIZS3 → WIZC3, SULA11 → RDOR3,
  IRDM11 → IRIM11). Add a *Ticker change* transaction on the new ticker with *From ticker* set
  to the old one and the quantity of new shares received. The old position closes, its cost
  basis carries over, and nothing is realized. The import preview lists the *Atualização*,
  *Incorporação* and *Resgate* rows that may need one.
- **Bonuses or splits on lent shares (aluguel).** Shares on loan get no *Bonificação* row; the
  loan simply comes back larger. Add the difference as a Bonus.

## Caveats

- B3 exports don't include brokerage fees, and JCP comes as the credited amount — edit entries
  if you want them exact.
- Asset classes start as a guess from the ticker (`…11` → FII, `…34` → BDR) and are corrected
  from B3's listing when quotes refresh, so units like TAEE11 or SANB11 become stocks and ETFs
  become ETFs. A class you set with `e` in Positions is never overridden.
- Quotes come from Yahoo's unofficial endpoint and are delayed ~15 minutes.
- Declared proventos come from the JSON behind B3's listed-companies and funds pages (no API
  key, not a documented API), checked at most twice a day per ticker. BDRs aren't covered. A
  provento counts as received when an imported payment for the ticker falls on its payment
  date; shares lent out on the record date are still counted (the borrower pays a Reembolso).
- Chart history uses Yahoo's daily closes, un-adjusted for splits so they match the share
  counts you held; splits must still be recorded as transactions. B3 dates a split on the day
  the shares are credited, usually a couple of days after the ex-date, so the chart can dip
  for those days; edit the split's date to the ex-date to smooth it out.

## Development

```sh
cargo test                                         # unit + UI tests (offline)
cargo test -- --ignored live_market_data --nocapture  # hits Yahoo and the Banco Central
cargo clippy --all-targets -- -D warnings
```

Layout: `domain/` (pure calculations), `db/` (SQLite + migrations), `market/` (background
fetch thread), `import/` (B3 parser), `app/` (state, keys, forms), `ui/` (ratatui rendering).
