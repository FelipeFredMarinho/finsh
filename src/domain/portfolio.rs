//! Position calculation using the Brazilian average-cost method (preço médio).

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::model::{Asset, AssetClass, Dividend, Quote, Transaction, TxKind};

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
        TxKind::Split | TxKind::Grouping | TxKind::Bonus => 0,
        TxKind::Buy => 1,
        TxKind::Sell => 2,
    }
}

/// Applies one transaction to a position, recording data problems in `warnings`.
fn apply(pos: &mut Position, tx: &Transaction, warnings: &mut Vec<String>) {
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
    }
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
        let pos = positions
            .entry(tx.ticker.clone())
            .or_insert_with(|| Position::new(&tx.ticker, class(&tx.ticker)));
        apply(pos, tx, &mut warnings);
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
    /// Cost basis of the shares held at the end of the day.
    pub invested: Decimal,
    /// Shares held × that day's close.
    pub value: Decimal,
}

/// Invested vs. market value of one ticker, from its first transaction through the last close.
///
/// Values use each day's close, carried forward over days without one; before the first known
/// close, the last trade price stands in. `txs` may hold other tickers; they are ignored.
pub fn timeline(
    ticker: &str,
    txs: &[Transaction],
    closes: &BTreeMap<NaiveDate, Decimal>,
) -> Vec<Point> {
    let mut mine: Vec<&Transaction> = txs.iter().filter(|t| t.ticker == ticker).collect();
    mine.sort_by_key(|t| (t.date, same_day_rank(t.kind), t.id));
    let Some(first) = mine.first().map(|t| t.date) else {
        return Vec::new();
    };

    let mut dates: Vec<NaiveDate> = closes.range(first..).map(|(d, _)| *d).collect();
    dates.extend(mine.iter().map(|t| t.date));
    dates.sort();
    dates.dedup();

    let mut pos = Position::new(ticker, AssetClass::guess(ticker));
    let mut warnings = Vec::new();
    let mut pending = mine.into_iter().peekable();
    let mut last_trade_price = None;
    let mut out = Vec::with_capacity(dates.len());
    for date in dates {
        while let Some(tx) = pending.next_if(|t| t.date <= date) {
            if matches!(tx.kind, TxKind::Buy | TxKind::Sell) {
                last_trade_price = Some(tx.price);
            }
            apply(&mut pos, tx, &mut warnings);
        }
        let price = closes
            .range(..=date)
            .next_back()
            .map(|(_, p)| *p)
            .or(last_trade_price)
            .unwrap_or_default();
        out.push(Point {
            date,
            invested: pos.total_cost,
            value: pos.quantity * price,
        });
    }
    out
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
}
