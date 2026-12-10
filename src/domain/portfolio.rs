//! Position calculation using the Brazilian average-cost method (preço médio).

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::model::{
    AnnouncedProvento, Asset, AssetClass, Dividend, DividendKind, Quote, Transaction, TxKind,
};

#[derive(Debug, Clone)]
pub struct Position {
    pub ticker: String,
    pub class: AssetClass,
    pub quantity: Decimal,
    /// Cost basis of the shares currently held, fees included.
    pub total_cost: Decimal,
    pub realized: Decimal,
    pub dividends: Decimal,
    pub last_price: Option<Decimal>,
    pub prev_close: Option<Decimal>,
}

impl Position {
    fn new(ticker: &str, class: AssetClass) -> Self {
        Position {
            ticker: ticker.to_string(),
            class,
            quantity: Decimal::ZERO,
            total_cost: Decimal::ZERO,
            realized: Decimal::ZERO,
            dividends: Decimal::ZERO,
            last_price: None,
            prev_close: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.quantity > Decimal::ZERO
    }

    pub fn avg_price(&self) -> Decimal {
        if self.quantity.is_zero() {
            Decimal::ZERO
        } else {
            self.total_cost / self.quantity
        }
    }

    /// Market value, falling back to cost when there is no quote yet.
    pub fn market_value(&self) -> Decimal {
        match self.last_price {
            Some(p) => p * self.quantity,
            None => self.total_cost,
        }
    }

    pub fn unrealized(&self) -> Option<Decimal> {
        self.last_price.map(|p| p * self.quantity - self.total_cost)
    }

    pub fn unrealized_pct(&self) -> Option<Decimal> {
        let u = self.unrealized()?;
        (!self.total_cost.is_zero()).then(|| u / self.total_cost * Decimal::ONE_HUNDRED)
    }

    pub fn day_change_pct(&self) -> Option<Decimal> {
        let (p, prev) = (self.last_price?, self.prev_close?);
        (!prev.is_zero()).then(|| (p - prev) / prev * Decimal::ONE_HUNDRED)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Every ticker with any history, sorted by ticker. Closed positions have quantity 0.
    pub positions: Vec<Position>,
    /// Data problems found while replaying history (e.g. selling more than held).
    pub warnings: Vec<String>,
}

impl Report {
    pub fn open(&self) -> impl Iterator<Item = &Position> {
        self.positions.iter().filter(|p| p.is_open())
    }

    pub fn invested(&self) -> Decimal {
        self.open().map(|p| p.total_cost).sum()
    }

    pub fn market_value(&self) -> Decimal {
        self.open().map(|p| p.market_value()).sum()
    }

    pub fn realized(&self) -> Decimal {
        self.positions.iter().map(|p| p.realized).sum()
    }

    pub fn warnings_for(&self, ticker: &str) -> impl Iterator<Item = &String> {
        let prefix = format!("{ticker}:");
        self.warnings.iter().filter(move |w| w.starts_with(&prefix))
    }
}

/// Ordering of same-day entries: corporate events, then buys, then sells.
/// Putting buys first keeps day trades from looking like oversells.
fn same_day_rank(kind: TxKind) -> u8 {
    match kind {
        TxKind::Split | TxKind::Grouping | TxKind::Bonus | TxKind::Conversion => 0,
        TxKind::Buy => 1,
        TxKind::Sell => 2,
    }
}

/// Applies one transaction to a position, recording data problems in `warnings`.
/// Ticker changes involve two positions and go through [`replay`].
fn apply(pos: &mut Position, tx: &Transaction, warnings: &mut Vec<String>) {
    if matches!(tx.kind, TxKind::Buy | TxKind::Sell) && tx.price.is_zero() {
        warnings.push(format!(
            "{}: {} of {} on {} has no price — B3's export leaves out subscription and \
             fraction-auction prices; edit it in Transactions",
            tx.ticker,
            tx.kind.label().to_lowercase(),
            tx.quantity.normalize(),
            tx.date.format("%d/%m/%Y"),
        ));
    }
    match tx.kind {
        TxKind::Buy => {
            pos.total_cost += tx.quantity * tx.price + tx.fees;
            pos.quantity += tx.quantity;
        }
        TxKind::Sell => {
            let mut qty = tx.quantity;
            if qty > pos.quantity {
                warnings.push(format!(
                    "{}: sell of {} on {} exceeds the {} held",
                    tx.ticker,
                    qty.normalize(),
                    tx.date.format("%d/%m/%Y"),
                    pos.quantity.normalize()
                ));
                qty = pos.quantity;
            }
            let avg = pos.avg_price();
            // Fees are charged on the whole order even when it had to be clamped.
            pos.realized += qty * (tx.price - avg) - tx.fees;
            pos.quantity -= qty;
            pos.total_cost = if pos.quantity.is_zero() {
                Decimal::ZERO
            } else {
                pos.quantity * avg
            };
        }
        TxKind::Split => pos.quantity += tx.quantity,
        TxKind::Grouping => {
            if tx.quantity >= pos.quantity {
                warnings.push(format!(
                    "{}: reverse split on {} removes {} of only {} held",
                    tx.ticker,
                    tx.date.format("%d/%m/%Y"),
                    tx.quantity.normalize(),
                    pos.quantity.normalize()
                ));
            } else {
                pos.quantity -= tx.quantity;
            }
        }
        TxKind::Bonus => {
            pos.quantity += tx.quantity;
            pos.total_cost += tx.quantity * tx.price;
        }
        // Only the receiving side; `replay` moves the cost from the old ticker.
        TxKind::Conversion => pos.quantity += tx.quantity,
    }
}

/// Applies one transaction to the positions it touches. A ticker change closes the old
/// position without realizing anything and carries its cost basis to the new ticker.
fn replay(
    positions: &mut BTreeMap<String, Position>,
    tx: &Transaction,
    warnings: &mut Vec<String>,
    class: &dyn Fn(&str) -> AssetClass,
) {
    fn entry<'a>(
        positions: &'a mut BTreeMap<String, Position>,
        t: &str,
        class: &dyn Fn(&str) -> AssetClass,
    ) -> &'a mut Position {
        positions
            .entry(t.to_string())
            .or_insert_with(|| Position::new(t, class(t)))
    }
    let from = tx.from_ticker.as_deref().filter(|f| *f != tx.ticker);
    match (tx.kind, from) {
        (TxKind::Conversion, Some(from)) => {
            let old = entry(positions, from, class);
            if old.quantity.is_zero() {
                warnings.push(format!(
                    "{}: ticker change on {} from {from}, which had no shares then",
                    tx.ticker,
                    tx.date.format("%d/%m/%Y"),
                ));
            }
            let cost = std::mem::take(&mut old.total_cost);
            old.quantity = Decimal::ZERO;
            let new = entry(positions, &tx.ticker, class);
            new.quantity += tx.quantity;
            new.total_cost += cost;
        }
        _ => apply(entry(positions, &tx.ticker, class), tx, warnings),
    }
}

/// The transactions that shape `ticker`'s position, in replay order: its own, those of the
/// tickers it came from through ticker changes, and the changes that moved it elsewhere.
fn related<'a>(ticker: &str, txs: &'a [Transaction]) -> Vec<&'a Transaction> {
    let mut set: HashSet<&str> = HashSet::from([ticker]);
    loop {
        let before = set.len();
        for t in txs {
            if t.kind == TxKind::Conversion
                && set.contains(t.ticker.as_str())
                && let Some(from) = t.from_ticker.as_deref()
            {
                set.insert(from);
            }
        }
        if set.len() == before {
            break;
        }
    }
    let mut mine: Vec<&Transaction> = txs
        .iter()
        .filter(|t| {
            set.contains(t.ticker.as_str())
                || t.from_ticker.as_deref().is_some_and(|f| set.contains(f))
        })
        .collect();
    mine.sort_by_key(|t| (t.date, same_day_rank(t.kind), t.id));
    mine
}

pub fn compute(
    assets: &[Asset],
    txs: &[Transaction],
    dividends: &[Dividend],
    quotes: &HashMap<String, Quote>,
) -> Report {
    let class_of: HashMap<&str, AssetClass> = assets
        .iter()
        .map(|a| (a.ticker.as_str(), a.class))
        .collect();
    let class = |t: &str| {
        class_of
            .get(t)
            .copied()
            .unwrap_or_else(|| AssetClass::guess(t))
    };

    let mut sorted: Vec<&Transaction> = txs.iter().collect();
    sorted.sort_by_key(|t| (t.date, same_day_rank(t.kind), t.id));

    let mut positions: BTreeMap<String, Position> = BTreeMap::new();
    let mut warnings = Vec::new();

    for tx in sorted {
        replay(&mut positions, tx, &mut warnings, &class);
    }

    for d in dividends {
        positions
            .entry(d.ticker.clone())
            .or_insert_with(|| Position::new(&d.ticker, class(&d.ticker)))
            .dividends += d.net();
    }

    for pos in positions.values_mut() {
        if let Some(q) = quotes.get(&pos.ticker) {
            pos.last_price = Some(q.price);
            pos.prev_close = q.prev_close;
        }
    }

    Report {
        positions: positions.into_values().collect(),
        warnings,
    }
}

/// One day of a position's history.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub date: NaiveDate,
    /// Shares held at the end of the day.
    pub quantity: Decimal,
    /// Cost basis of the shares held at the end of the day.
    pub invested: Decimal,
    /// Shares held × that day's close.
    pub value: Decimal,
}

/// Replays the related transactions of `ticker`, calling `at_close` with its position after the
/// last transaction of each day that has any.
fn replay_days(ticker: &str, txs: &[Transaction], mut at_close: impl FnMut(NaiveDate, &Position)) {
    let mine = related(ticker, txs);
    let mut positions = BTreeMap::new();
    let mut warnings = Vec::new();
    let class = |t: &str| AssetClass::guess(t);
    for (i, tx) in mine.iter().enumerate() {
        replay(&mut positions, tx, &mut warnings, &class);
        if mine.get(i + 1).is_some_and(|next| next.date == tx.date) {
            continue;
        }
        if let Some(p) = positions.get(ticker) {
            at_close(tx.date, p);
        }
    }
}

/// Where a declared provento stands for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpcomingStatus {
    /// Shares were held at the end of the record date; the payment is ahead.
    Entitled,
    /// The record date is still ahead: the amount assumes today's shares are kept.
    IfHeld,
    /// The payment date passed but no matching payment has been imported yet.
    NotImported,
}

/// A declared provento and what it pays on the user's shares.
#[derive(Debug, Clone, PartialEq)]
pub struct Upcoming {
    pub provento: AnnouncedProvento,
    pub shares: Decimal,
    pub gross: Decimal,
    pub net: Decimal,
    pub status: UpcomingStatus,
}

/// What reaches the account: JCP has 15% income tax withheld; dividends and FII rendimentos
/// are exempt for individuals.
pub fn net_of_tax(kind: DividendKind, gross: Decimal) -> Decimal {
    match kind {
        DividendKind::Jcp => (gross * Decimal::new(85, 2)).round_dp(2),
        _ => gross,
    }
}

/// How long after its payment date a provento that wasn't imported is still listed.
const NOT_IMPORTED_DAYS: u64 = 31;

/// Declared proventos the user is (or would be) paid and hasn't received yet, by payment date.
/// A provento counts as received when an imported payment for the ticker falls on its payment
/// date.
pub fn upcoming(
    announced: &[AnnouncedProvento],
    txs: &[Transaction],
    received: &[Dividend],
    today: NaiveDate,
) -> Vec<Upcoming> {
    let mut held: HashMap<&str, BTreeMap<NaiveDate, Decimal>> = HashMap::new();
    let mut out: Vec<Upcoming> = announced
        .iter()
        .filter_map(|a| {
            let paid_before = |days| {
                a.pay_date
                    .is_some_and(|p| p < today - chrono::Days::new(days))
            };
            if paid_before(NOT_IMPORTED_DAYS) {
                return None;
            }
            let got = received
                .iter()
                .any(|d| d.ticker == a.ticker && Some(d.pay_date) == a.pay_date);
            if got {
                return None;
            }
            let states = held.entry(a.ticker.as_str()).or_insert_with(|| {
                let mut s = BTreeMap::new();
                replay_days(&a.ticker, txs, |date, pos| {
                    s.insert(date, pos.quantity);
                });
                s
            });
            let on = |date: NaiveDate| {
                states
                    .range(..=date)
                    .next_back()
                    .map(|(_, q)| *q)
                    .unwrap_or_default()
            };
            let (shares, status) = if a.record_date > today {
                (on(today), UpcomingStatus::IfHeld)
            } else if paid_before(0) {
                (on(a.record_date), UpcomingStatus::NotImported)
            } else {
                (on(a.record_date), UpcomingStatus::Entitled)
            };
            if shares <= Decimal::ZERO {
                return None;
            }
            let gross = (shares * a.rate).round_dp(2);
            Some(Upcoming {
                provento: a.clone(),
                shares,
                gross,
                net: net_of_tax(a.kind, gross),
                status,
            })
        })
        .collect();
    out.sort_by(|x, y| {
        let key = |u: &Upcoming| {
            (
                u.provento.pay_date.is_none(),
                u.provento.pay_date,
                u.provento.ticker.clone(),
            )
        };
        key(x).cmp(&key(y))
    });
    out
}

/// The latest stretch in which the ticker was held at the end of the day: the first such day,
/// and the day it was sold out (`None` while still held). Round trips closed within one day
/// don't count; a ticker change counts as the old ticker selling out and the new one opening.
pub fn holding_period(ticker: &str, txs: &[Transaction]) -> Option<(NaiveDate, Option<NaiveDate>)> {
    let mut period = None;
    replay_days(ticker, txs, |date, pos| {
        period = match (pos.quantity > Decimal::ZERO, period) {
            (true, None | Some((_, Some(_)))) => Some((date, None)),
            (false, Some((start, None))) => Some((start, Some(date))),
            (_, p) => p,
        };
    });
    period
}

/// Invested vs. market value of one ticker over its latest holding period: through the last
/// close while held, or through the day it was sold out.
pub fn timeline(
    ticker: &str,
    txs: &[Transaction],
    closes: &BTreeMap<NaiveDate, Decimal>,
) -> Vec<Point> {
    let Some((start, end)) = holding_period(ticker, txs) else {
        return Vec::new();
    };
    let end = end.unwrap_or(NaiveDate::MAX);

    // End-of-day state on each day something happened.
    let mut states: BTreeMap<NaiveDate, (Decimal, Decimal)> = BTreeMap::new();
    replay_days(ticker, txs, |date, pos| {
        states.insert(date, (pos.quantity, pos.total_cost));
    });
    let mut trade_prices: BTreeMap<NaiveDate, Decimal> = BTreeMap::new();
    for t in txs.iter().filter(|t| t.ticker == ticker) {
        if matches!(t.kind, TxKind::Buy | TxKind::Sell) && !t.price.is_zero() {
            trade_prices.insert(t.date, t.price);
        }
    }

    let mut dates: Vec<NaiveDate> = closes.range(start..=end).map(|(d, _)| *d).collect();
    dates.extend(states.range(start..=end).map(|(d, _)| *d));
    dates.sort();
    dates.dedup();

    dates
        .into_iter()
        .map(|date| {
            let (quantity, invested) = states
                .range(..=date)
                .next_back()
                .map(|(_, s)| *s)
                .unwrap_or_default();
            let price = closes
                .range(..=date)
                .next_back()
                .or_else(|| trade_prices.range(..=date).next_back())
                .map(|(_, p)| *p)
                .unwrap_or_default();
            Point {
                date,
                quantity,
                invested,
                value: quantity * price,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;
    use rust_decimal_macros::dec;

    fn tx(
        id: i64,
        day: u32,
        kind: TxKind,
        qty: Decimal,
        price: Decimal,
        fees: Decimal,
    ) -> Transaction {
        Transaction {
            id,
            ticker: "PETR4".into(),
            date: NaiveDate::from_ymd_opt(2026, 1, day).unwrap(),
            kind,
            quantity: qty,
            price,
            fees,
            broker: String::new(),
            note: String::new(),
            import_hash: None,
            from_ticker: None,
        }
    }

    fn run(txs: &[Transaction]) -> Report {
        compute(&[], txs, &[], &HashMap::new())
    }

    #[test]
    fn buys_average_including_fees() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(100), dec!(30), dec!(5)),
            tx(2, 3, TxKind::Buy, dec!(100), dec!(32), dec!(5)),
        ]);
        let p = &r.positions[0];
        assert_eq!(p.quantity, dec!(200));
        assert_eq!(p.total_cost, dec!(6210));
        assert_eq!(p.avg_price(), dec!(31.05));
    }

    #[test]
    fn partial_sell_keeps_average_and_realizes_gain() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(100), dec!(30), dec!(0)),
            tx(2, 5, TxKind::Sell, dec!(40), dec!(35), dec!(2)),
        ]);
        let p = &r.positions[0];
        assert_eq!(p.quantity, dec!(60));
        assert_eq!(p.avg_price(), dec!(30));
        assert_eq!(p.realized, dec!(198)); // 40*5 - 2
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn sell_all_then_rebuy_resets_average() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(10), dec!(30), dec!(0)),
            tx(2, 3, TxKind::Sell, dec!(10), dec!(25), dec!(0)),
            tx(3, 4, TxKind::Buy, dec!(10), dec!(20), dec!(0)),
        ]);
        let p = &r.positions[0];
        assert_eq!(p.realized, dec!(-50));
        assert_eq!(p.avg_price(), dec!(20));
    }

    #[test]
    fn same_day_buy_is_applied_before_sell() {
        let r = run(&[
            tx(1, 2, TxKind::Sell, dec!(10), dec!(31), dec!(0)),
            tx(2, 2, TxKind::Buy, dec!(10), dec!(30), dec!(0)),
        ]);
        assert!(r.warnings.is_empty());
        assert_eq!(r.positions[0].realized, dec!(10));
    }

    #[test]
    fn split_and_grouping_keep_cost() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(100), dec!(30), dec!(0)),
            tx(2, 3, TxKind::Split, dec!(100), dec!(0), dec!(0)),
        ]);
        assert_eq!(r.positions[0].quantity, dec!(200));
        assert_eq!(r.positions[0].avg_price(), dec!(15));

        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(100), dec!(1), dec!(0)),
            tx(2, 3, TxKind::Grouping, dec!(90), dec!(0), dec!(0)),
        ]);
        assert_eq!(r.positions[0].quantity, dec!(10));
        assert_eq!(r.positions[0].avg_price(), dec!(10));
    }

    #[test]
    fn bonus_adds_cost_basis() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(100), dec!(10), dec!(0)),
            tx(2, 3, TxKind::Bonus, dec!(10), dec!(5), dec!(0)),
        ]);
        assert_eq!(r.positions[0].quantity, dec!(110));
        assert_eq!(r.positions[0].total_cost, dec!(1050));
    }

    #[test]
    fn oversell_is_reported_and_clamped() {
        let r = run(&[
            tx(1, 2, TxKind::Buy, dec!(10), dec!(30), dec!(0)),
            tx(2, 3, TxKind::Sell, dec!(15), dec!(30), dec!(0)),
        ]);
        assert_eq!(r.warnings.len(), 1);
        assert_eq!(r.warnings_for("PETR4").count(), 1);
        assert_eq!(r.positions[0].quantity, dec!(0));
    }

    #[test]
    fn quotes_give_unrealized_pnl() {
        let mut quotes = HashMap::new();
        quotes.insert(
            "PETR4".to_string(),
            Quote {
                ticker: "PETR4".into(),
                price: dec!(36),
                prev_close: Some(dec!(40)),
                fetched_at: chrono::NaiveDateTime::default(),
            },
        );
        let r = compute(
            &[],
            &[tx(1, 2, TxKind::Buy, dec!(10), dec!(30), dec!(0))],
            &[],
            &quotes,
        );
        let p = &r.positions[0];
        assert_eq!(p.unrealized(), Some(dec!(60)));
        assert_eq!(p.unrealized_pct(), Some(dec!(20)));
        assert_eq!(p.day_change_pct(), Some(dec!(-10)));
    }

    #[test]
    fn timeline_tracks_invested_and_value() {
        let d = |day| NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
        let txs = [
            tx(1, 5, TxKind::Buy, dec!(100), dec!(30), dec!(0)),
            tx(2, 7, TxKind::Sell, dec!(50), dec!(33), dec!(0)),
            tx(3, 9, TxKind::Split, dec!(50), dec!(0), dec!(0)),
        ];
        // No close on the 5th (bought before data starts) and none on the 8th (holiday).
        let closes: BTreeMap<_, _> = [
            (d(2), dec!(29)),
            (d(6), dec!(31)),
            (d(7), dec!(33)),
            (d(9), dec!(17)),
        ]
        .into();
        let t = timeline("PETR4", &txs, &closes);
        let got: Vec<_> = t
            .iter()
            .map(|p| (p.date.day(), p.invested, p.value))
            .collect();
        assert_eq!(
            got,
            [
                (5, dec!(3000), dec!(2900)), // carries the close from the 2nd
                (6, dec!(3000), dec!(3100)),
                (7, dec!(1500), dec!(1650)), // sold half at 33
                (9, dec!(1500), dec!(1700)), // 2:1 split, cost unchanged
            ]
        );
        assert!(timeline("VALE3", &txs, &closes).is_empty());
    }

    fn conversion(id: i64, day: u32, to: &str, from: &str, qty: Decimal) -> Transaction {
        Transaction {
            ticker: to.into(),
            from_ticker: Some(from.into()),
            ..tx(id, day, TxKind::Conversion, qty, dec!(0), dec!(0))
        }
    }

    fn on(t: Transaction, ticker: &str) -> Transaction {
        Transaction {
            ticker: ticker.into(),
            ..t
        }
    }

    #[test]
    fn ticker_change_carries_shares_and_cost() {
        let txs = [
            on(tx(1, 2, TxKind::Buy, dec!(120), dec!(6), dec!(0)), "WIZS3"),
            conversion(2, 10, "WIZC3", "WIZS3", dec!(120)),
            on(tx(3, 12, TxKind::Buy, dec!(80), dec!(5), dec!(0)), "WIZC3"),
            // A merger at a ratio, then the fraction sold at auction.
            on(tx(4, 3, TxKind::Buy, dec!(4), dec!(30), dec!(0)), "SULA11"),
            conversion(5, 20, "RDOR3", "SULA11", dec!(3.06)),
            on(
                tx(6, 21, TxKind::Sell, dec!(0.06), dec!(40), dec!(0)),
                "RDOR3",
            ),
        ];
        let r = compute(&[], &txs, &[], &HashMap::new());
        let pos = |t: &str| r.positions.iter().find(|p| p.ticker == t).unwrap();
        assert_eq!(
            (pos("WIZS3").quantity, pos("WIZS3").total_cost),
            (dec!(0), dec!(0))
        );
        assert_eq!(
            pos("WIZS3").realized,
            dec!(0),
            "a ticker change realizes nothing"
        );
        assert_eq!(
            (pos("WIZC3").quantity, pos("WIZC3").total_cost),
            (dec!(200), dec!(1120))
        );
        assert_eq!(pos("RDOR3").quantity, dec!(3));
        assert_eq!(pos("RDOR3").total_cost.round_dp(2), dec!(117.65));
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);

        // Charts follow the shares through the change.
        assert_eq!(holding_period("WIZS3", &txs).unwrap().1.unwrap().day(), 10);
        let closes: BTreeMap<_, _> = (2..=25)
            .map(|d| (NaiveDate::from_ymd_opt(2026, 1, d).unwrap(), dec!(6)))
            .collect();
        let t = timeline("WIZC3", &txs, &closes);
        assert_eq!(t[0].date.day(), 10);
        assert_eq!((t[0].quantity, t[0].invested), (dec!(120), dec!(720)));
        assert_eq!(t.last().unwrap().invested, dec!(1120));
    }

    #[test]
    fn warns_about_missing_prices_and_empty_ticker_changes() {
        let txs = [
            tx(1, 2, TxKind::Buy, dec!(6), dec!(0), dec!(0)),
            conversion(2, 3, "XPTO11", "NADA11", dec!(5)),
        ];
        let r = compute(&[], &txs, &[], &HashMap::new());
        assert!(r.warnings[0].starts_with("PETR4: buy of 6 on 02/01/2026 has no price"));
        assert!(r.warnings[1].contains("from NADA11, which had no shares"));
    }

    #[test]
    fn timeline_covers_the_latest_holding_period() {
        let d = |day| NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
        let closes: BTreeMap<_, _> = (2..=20).map(|day| (d(day), dec!(10))).collect();
        let span = |txs: &[Transaction]| {
            let t = timeline("PETR4", txs, &closes);
            (
                t.first().map(|p| p.date.day()),
                t.last().map(|p| p.date.day()),
            )
        };

        // Sold out on the 8th: the chart stops there instead of running on to the 20th.
        let closed = [
            tx(1, 5, TxKind::Buy, dec!(10), dec!(10), dec!(0)),
            tx(2, 8, TxKind::Sell, dec!(10), dec!(11), dec!(0)),
        ];
        assert_eq!(span(&closed), (Some(5), Some(8)));
        assert_eq!(holding_period("PETR4", &closed), Some((d(5), Some(d(8)))));

        // Bought back on the 12th: only the current stretch is shown.
        let mut reopened = closed.to_vec();
        reopened.push(tx(3, 12, TxKind::Buy, dec!(5), dec!(10), dec!(0)));
        assert_eq!(span(&reopened), (Some(12), Some(20)));
        assert_eq!(timeline("PETR4", &reopened, &closes)[0].invested, dec!(50));

        // A day trade on the 15th never leaves shares at the close, so it opens no period.
        let mut day_trade = closed.to_vec();
        day_trade.push(tx(4, 15, TxKind::Buy, dec!(5), dec!(10), dec!(0)));
        day_trade.push(tx(5, 15, TxKind::Sell, dec!(5), dec!(10), dec!(0)));
        assert_eq!(span(&day_trade), (Some(5), Some(8)));
    }

    #[test]
    fn upcoming_proventos_use_the_shares_on_the_record_date() {
        let d = |day| NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
        let txs = [
            tx(1, 2, TxKind::Buy, dec!(100), dec!(30), dec!(0)),
            tx(2, 10, TxKind::Buy, dec!(50), dec!(30), dec!(0)),
        ];
        let ann = |kind, record: u32, pay: Option<u32>, rate| AnnouncedProvento {
            ticker: "PETR4".into(),
            kind,
            record_date: d(record),
            pay_date: pay.map(d),
            rate,
            related_to: String::new(),
        };
        let announced = [
            ann(DividendKind::Jcp, 5, Some(25), dec!(0.10)), // held 100 then
            ann(DividendKind::Dividend, 20, None, dec!(0.50)), // record date ahead: today's 150
            ann(DividendKind::Dividend, 3, Some(12), dec!(1)), // paid, not imported
            ann(DividendKind::Dividend, 4, Some(13), dec!(2)), // paid and imported
            ann(DividendKind::Dividend, 1, Some(14), dec!(3)), // before the first buy
        ];
        let received = [Dividend {
            id: 1,
            ticker: "PETR4".into(),
            pay_date: d(13),
            kind: DividendKind::Dividend,
            gross: dec!(200),
            tax: Decimal::ZERO,
            import_hash: None,
        }];
        let up = upcoming(&announced, &txs, &received, d(15));
        let got: Vec<_> = up
            .iter()
            .map(|u| {
                (
                    u.provento.record_date.day(),
                    u.shares,
                    u.gross,
                    u.net,
                    u.status,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    3,
                    dec!(100),
                    dec!(100.00),
                    dec!(100.00),
                    UpcomingStatus::NotImported
                ),
                (
                    5,
                    dec!(100),
                    dec!(10.00),
                    dec!(8.50),
                    UpcomingStatus::Entitled
                ), // JCP net of 15%
                (
                    20,
                    dec!(150),
                    dec!(75.00),
                    dec!(75.00),
                    UpcomingStatus::IfHeld
                ), // no pay date: last
            ]
        );
        // A month after its payment date, an unimported provento stops being listed.
        let later = upcoming(&announced[2..3], &txs, &[], d(12) + chrono::Days::new(40));
        assert!(later.is_empty());
    }
}
