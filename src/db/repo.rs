use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

use anyhow::Result;
use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Row, Transaction as SqlTx, params};
use rust_decimal::Decimal;

use super::{Db, SERIES_CDI, SERIES_IPCA};
use crate::domain::fixed_income::Rates;
use crate::domain::model::*;
use crate::import::b3::FRACTION_NOTE;

const DATE_FMT: &str = "%Y-%m-%d";
const DATETIME_FMT: &str = "%Y-%m-%d %H:%M:%S";

fn conv_err(idx: usize, msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, msg.into())
}

fn dec(row: &Row, idx: usize) -> rusqlite::Result<Decimal> {
    let s: String = row.get(idx)?;
    Decimal::from_str(&s).map_err(|e| conv_err(idx, format!("bad decimal {s:?}: {e}")))
}

fn opt_dec(row: &Row, idx: usize) -> rusqlite::Result<Option<Decimal>> {
    match row.get::<_, Option<String>>(idx)? {
        None => Ok(None),
        Some(_) => dec(row, idx).map(Some),
    }
}

fn date(row: &Row, idx: usize) -> rusqlite::Result<NaiveDate> {
    let s: String = row.get(idx)?;
    NaiveDate::parse_from_str(&s, DATE_FMT)
        .map_err(|e| conv_err(idx, format!("bad date {s:?}: {e}")))
}

fn opt_date(row: &Row, idx: usize) -> rusqlite::Result<Option<NaiveDate>> {
    match row.get::<_, Option<String>>(idx)? {
        None => Ok(None),
        Some(_) => date(row, idx).map(Some),
    }
}

fn enum_col<T>(row: &Row, idx: usize, parse: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let s: String = row.get(idx)?;
    parse(&s).ok_or_else(|| conv_err(idx, format!("unknown value {s:?}")))
}

fn ds(d: NaiveDate) -> String {
    d.format(DATE_FMT).to_string()
}

/// Returns the asset id for `ticker`, creating the asset with `class` if it does not exist.
fn ensure_asset(tx: &SqlTx, ticker: &str, class: AssetClass) -> Result<i64> {
    let existing: Option<i64> = tx
        .query_row("SELECT id FROM assets WHERE ticker = ?1", [ticker], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    tx.execute(
        "INSERT INTO assets (ticker, class) VALUES (?1, ?2)",
        params![ticker, class.as_str()],
    )?;
    Ok(tx.last_insert_rowid())
}

fn insert_or_update_tx(tx: &SqlTx, t: &Transaction, asset_id: i64) -> Result<usize> {
    let p = params![
        asset_id,
        ds(t.date),
        t.kind.as_str(),
        t.quantity.to_string(),
        t.price.to_string(),
        t.fees.to_string(),
        t.broker,
        t.note,
        t.import_hash,
        t.from_ticker,
    ];
    let n = if t.id == 0 {
        tx.execute(
            "INSERT OR IGNORE INTO transactions
             (asset_id, date, kind, quantity, price, fees, broker, note, import_hash, from_ticker)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            p,
        )?
    } else {
        tx.execute(
            "UPDATE transactions SET asset_id=?1, date=?2, kind=?3, quantity=?4, price=?5,
             fees=?6, broker=?7, note=?8, import_hash=?9, from_ticker=?10 WHERE id=?11",
            params![
                asset_id,
                ds(t.date),
                t.kind.as_str(),
                t.quantity.to_string(),
                t.price.to_string(),
                t.fees.to_string(),
                t.broker,
                t.note,
                t.import_hash,
                t.from_ticker,
                t.id
            ],
        )?
    };
    Ok(n)
}

fn insert_or_update_div(tx: &SqlTx, d: &Dividend, asset_id: i64) -> Result<usize> {
    let n = if d.id == 0 {
        tx.execute(
            "INSERT OR IGNORE INTO dividends (asset_id, pay_date, kind, gross, tax, import_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                asset_id,
                ds(d.pay_date),
                d.kind.as_str(),
                d.gross.to_string(),
                d.tax.to_string(),
                d.import_hash
            ],
        )?
    } else {
        tx.execute(
            "UPDATE dividends SET asset_id=?1, pay_date=?2, kind=?3, gross=?4, tax=?5 WHERE id=?6",
            params![
                asset_id,
                ds(d.pay_date),
                d.kind.as_str(),
                d.gross.to_string(),
                d.tax.to_string(),
                d.id
            ],
        )?
    };
    Ok(n)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImportOutcome {
    pub transactions: usize,
    pub dividends: usize,
    pub duplicates: usize,
}

impl Db {
    // ---- assets -------------------------------------------------------------------------

    pub fn assets(&self) -> Result<Vec<Asset>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, ticker, name, class, class_source FROM assets ORDER BY ticker")?;
        let rows = stmt.query_map([], |r| {
            Ok(Asset {
                id: r.get(0)?,
                ticker: r.get(1)?,
                name: r.get(2)?,
                class: enum_col(r, 3, AssetClass::parse)?,
                class_source: enum_col(r, 4, ClassSource::parse)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn update_asset(&self, id: i64, name: &str, class: AssetClass) -> Result<()> {
        self.conn.execute(
            "UPDATE assets SET name = ?1, class = ?2, class_source = 'USER' WHERE id = ?3",
            params![name, class.as_str(), id],
        )?;
        Ok(())
    }

    // ---- transactions -------------------------------------------------------------------

    pub fn transactions(&self) -> Result<Vec<Transaction>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, a.ticker, t.date, t.kind, t.quantity, t.price, t.fees, t.broker, t.note,
                    t.import_hash, t.from_ticker
             FROM transactions t JOIN assets a ON a.id = t.asset_id
             ORDER BY t.date DESC, t.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Transaction {
                id: r.get(0)?,
                ticker: r.get(1)?,
                date: date(r, 2)?,
                kind: enum_col(r, 3, TxKind::parse)?,
                quantity: dec(r, 4)?,
                price: dec(r, 5)?,
                fees: dec(r, 6)?,
                broker: r.get(7)?,
                note: r.get(8)?,
                import_hash: r.get(9)?,
                from_ticker: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Applies the class B3's listing reports unless the user chose one. Returns the previous
    /// class when it changed.
    pub fn set_detected_class(
        &self,
        ticker: &str,
        class: AssetClass,
    ) -> Result<Option<AssetClass>> {
        let old: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT class, class_source FROM assets WHERE ticker = ?1",
                [ticker],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((old, source)) = old else {
            return Ok(None);
        };
        if source == ClassSource::User.as_str() {
            return Ok(None);
        }
        self.conn.execute(
            "UPDATE assets SET class = ?1, class_source = 'DETECTED' WHERE ticker = ?2",
            params![class.as_str(), ticker],
        )?;
        Ok(AssetClass::parse(&old).filter(|o| *o != class))
    }

    /// Inserts (id == 0) or updates a transaction and sets its asset's class (creating the asset if new).
    /// A class that differs from the asset's current one (or, for a new asset, from the ticker
    /// guess) counts as the user's choice.
    pub fn save_transaction(&mut self, t: &Transaction, class: AssetClass) -> Result<()> {
        let tx = self.conn.transaction()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT class FROM assets WHERE ticker = ?1",
                [&t.ticker],
                |r| r.get(0),
            )
            .optional()?;
        let chosen = match current {
            Some(c) => c != class.as_str(),
            None => class != AssetClass::guess(&t.ticker),
        };
        let asset_id = ensure_asset(&tx, &t.ticker, class)?;
        tx.execute(
            "UPDATE assets SET class = ?1,
                    class_source = CASE WHEN ?3 THEN 'USER' ELSE class_source END
             WHERE id = ?2",
            params![class.as_str(), asset_id, chosen],
        )?;
        insert_or_update_tx(&tx, t, asset_id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_transaction(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM transactions WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- dividends ----------------------------------------------------------------------

    pub fn dividends(&self) -> Result<Vec<Dividend>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.id, a.ticker, d.pay_date, d.kind, d.gross, d.tax, d.import_hash
             FROM dividends d JOIN assets a ON a.id = d.asset_id
             ORDER BY d.pay_date DESC, d.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Dividend {
                id: r.get(0)?,
                ticker: r.get(1)?,
                pay_date: date(r, 2)?,
                kind: enum_col(r, 3, DividendKind::parse)?,
                gross: dec(r, 4)?,
                tax: dec(r, 5)?,
                import_hash: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_dividend(&mut self, d: &Dividend) -> Result<()> {
        let tx = self.conn.transaction()?;
        let asset_id = ensure_asset(&tx, &d.ticker, AssetClass::guess(&d.ticker))?;
        insert_or_update_div(&tx, d, asset_id)?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_dividend(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM dividends WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- fixed income -------------------------------------------------------------------

    pub fn fixed_income(&self) -> Result<Vec<FixedIncome>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, issuer, product, indexer, rate, principal, start_date, maturity_date,
                    broker, tax_exempt, manual_value, redeemed_on, redeemed_value
             FROM fixed_income ORDER BY maturity_date, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(FixedIncome {
                id: r.get(0)?,
                name: r.get(1)?,
                issuer: r.get(2)?,
                product: enum_col(r, 3, FiProduct::parse)?,
                indexer: enum_col(r, 4, Indexer::parse)?,
                rate: dec(r, 5)?,
                principal: dec(r, 6)?,
                start_date: date(r, 7)?,
                maturity_date: date(r, 8)?,
                broker: r.get(9)?,
                tax_exempt: r.get(10)?,
                manual_value: opt_dec(r, 11)?,
                redeemed_on: opt_date(r, 12)?,
                redeemed_value: opt_dec(r, 13)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_fixed_income(&self, f: &FixedIncome) -> Result<()> {
        let values = params![
            f.name,
            f.issuer,
            f.product.as_str(),
            f.indexer.as_str(),
            f.rate.to_string(),
            f.principal.to_string(),
            ds(f.start_date),
            ds(f.maturity_date),
            f.broker,
            f.tax_exempt,
            f.manual_value.map(|d| d.to_string()),
            f.redeemed_on.map(ds),
            f.redeemed_value.map(|d| d.to_string()),
            f.id,
        ];
        if f.id == 0 {
            self.conn.execute(
                "INSERT INTO fixed_income (name, issuer, product, indexer, rate, principal,
                 start_date, maturity_date, broker, tax_exempt, manual_value, redeemed_on,
                 redeemed_value) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                &values[..13],
            )?;
        } else {
            self.conn.execute(
                "UPDATE fixed_income SET name=?1, issuer=?2, product=?3, indexer=?4, rate=?5,
                 principal=?6, start_date=?7, maturity_date=?8, broker=?9, tax_exempt=?10,
                 manual_value=?11, redeemed_on=?12, redeemed_value=?13 WHERE id=?14",
                values,
            )?;
        }
        Ok(())
    }

    pub fn delete_fixed_income(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM fixed_income WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- market data cache --------------------------------------------------------------

    pub fn quotes(&self) -> Result<HashMap<String, Quote>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ticker, price, prev_close, fetched_at FROM quote_cache")?;
        let rows = stmt.query_map([], |r| {
            let at: String = r.get(3)?;
            Ok(Quote {
                ticker: r.get(0)?,
                price: dec(r, 1)?,
                prev_close: opt_dec(r, 2)?,
                fetched_at: NaiveDateTime::parse_from_str(&at, DATETIME_FMT)
                    .map_err(|e| conv_err(3, e.to_string()))?,
            })
        })?;
        rows.map(|q| q.map(|q| (q.ticker.clone(), q)).map_err(Into::into))
            .collect()
    }

    pub fn save_quote(&self, q: &Quote) -> Result<()> {
        self.conn.execute(
            "INSERT INTO quote_cache (ticker, price, prev_close, fetched_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(ticker) DO UPDATE SET price=excluded.price, prev_close=excluded.prev_close,
             fetched_at=excluded.fetched_at",
            params![
                q.ticker,
                q.price.to_string(),
                q.prev_close.map(|d| d.to_string()),
                q.fetched_at.format(DATETIME_FMT).to_string()
            ],
        )?;
        Ok(())
    }

    pub fn rates(&self) -> Result<Rates> {
        let mut rates = Rates::default();
        let mut stmt = self
            .conn
            .prepare("SELECT series, date, value FROM index_rates")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, date(r, 1)?, dec(r, 2)?)))?;
        for row in rows {
            let (series, d, v) = row?;
            match series {
                SERIES_CDI => rates.cdi.insert(d, v),
                SERIES_IPCA => rates.ipca.insert(d, v),
                _ => None,
            };
        }
        Ok(rates)
    }

    pub fn save_rates(&mut self, series: i64, points: &[(NaiveDate, Decimal)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO index_rates (series, date, value) VALUES (?1, ?2, ?3)",
            )?;
            for (d, v) in points {
                stmt.execute(params![series, ds(*d), v.to_string()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn price_history(&self) -> Result<HashMap<String, BTreeMap<NaiveDate, Decimal>>> {
        let mut out: HashMap<String, BTreeMap<NaiveDate, Decimal>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT ticker, date, close FROM price_history")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, date(r, 1)?, dec(r, 2)?))
        })?;
        for row in rows {
            let (ticker, d, close) = row?;
            out.entry(ticker).or_default().insert(d, close);
        }
        Ok(out)
    }

    pub fn save_price_history(
        &mut self,
        ticker: &str,
        points: &[(NaiveDate, Decimal)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO price_history (ticker, date, close) VALUES (?1, ?2, ?3)",
            )?;
            for (d, close) in points {
                stmt.execute(params![ticker, ds(*d), close.to_string()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- announced proventos ------------------------------------------------------------

    pub fn announced_proventos(&self) -> Result<Vec<AnnouncedProvento>> {
        let mut stmt = self.conn.prepare(
            "SELECT ticker, kind, record_date, pay_date, rate, related_to
             FROM announced_proventos ORDER BY record_date, ticker",
        )?;
        let rows = stmt.query_map([], |r| {
            let pay: Option<String> = r.get(3)?;
            Ok(AnnouncedProvento {
                ticker: r.get(0)?,
                kind: enum_col(r, 1, DividendKind::parse)?,
                record_date: date(r, 2)?,
                pay_date: pay.and_then(|s| NaiveDate::parse_from_str(&s, DATE_FMT).ok()),
                rate: dec(r, 4)?,
                related_to: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces a ticker's declared proventos with a fresh list from B3 and records the check.
    pub fn save_announced_proventos(
        &mut self,
        ticker: &str,
        events: &[AnnouncedProvento],
        checked_at: NaiveDateTime,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM announced_proventos WHERE ticker = ?1",
            [ticker],
        )?;
        for e in events {
            tx.execute(
                "INSERT INTO announced_proventos
                 (ticker, kind, record_date, pay_date, rate, related_to)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    ticker,
                    e.kind.as_str(),
                    ds(e.record_date),
                    e.pay_date.map(ds),
                    e.rate.to_string(),
                    e.related_to
                ],
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO provento_checks (ticker, checked_at) VALUES (?1, ?2)",
            params![ticker, checked_at.format(DATETIME_FMT).to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// When each ticker's declared proventos were last fetched.
    pub fn provento_checks(&self) -> Result<HashMap<String, NaiveDateTime>> {
        let mut stmt = self
            .conn
            .prepare("SELECT ticker, checked_at FROM provento_checks")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (ticker, at) = row?;
            if let Ok(at) = NaiveDateTime::parse_from_str(&at, DATETIME_FMT) {
                out.insert(ticker, at);
            }
        }
        Ok(out)
    }

    // ---- import -------------------------------------------------------------------------

    /// Prices an earlier fraction sale (imported without a price) from its auction payment.
    /// Returns whether a matching sale was found.
    pub fn price_fraction_sale(
        &mut self,
        ticker: &str,
        quantity: Decimal,
        price: Decimal,
        paid_on: NaiveDate,
    ) -> Result<bool> {
        let candidates: Vec<(i64, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT t.id, t.quantity, t.price FROM transactions t
                 JOIN assets a ON a.id = t.asset_id
                 WHERE a.ticker = ?1 AND t.kind = 'SELL' AND t.date <= ?2 AND t.note LIKE ?3
                 ORDER BY t.date DESC",
            )?;
            stmt.query_map(
                params![ticker, ds(paid_on), format!("{FRACTION_NOTE}%")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
            .collect::<rusqlite::Result<_>>()?
        };
        let dec = |s: &str| s.parse::<Decimal>().unwrap_or_default();
        let Some((id, _, _)) = candidates
            .iter()
            .find(|(_, q, p)| dec(q) == quantity && dec(p).is_zero())
        else {
            return Ok(false);
        };
        self.conn.execute(
            "UPDATE transactions SET price = ?1, note = ?2 WHERE id = ?3",
            params![price.to_string(), FRACTION_NOTE, id],
        )?;
        Ok(true)
    }

    /// Every import hash already stored, in either transactions or dividends.
    pub fn existing_hashes(&self) -> Result<HashSet<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT import_hash FROM transactions WHERE import_hash IS NOT NULL
             UNION SELECT import_hash FROM dividends WHERE import_hash IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Inserts everything in one SQL transaction; rows whose import hash already exists are skipped.
    pub fn import(&mut self, txs: &[Transaction], divs: &[Dividend]) -> Result<ImportOutcome> {
        let tx = self.conn.transaction()?;
        let mut out = ImportOutcome::default();
        for t in txs {
            let asset_id = ensure_asset(&tx, &t.ticker, AssetClass::guess(&t.ticker))?;
            match insert_or_update_tx(&tx, t, asset_id)? {
                0 => out.duplicates += 1,
                _ => out.transactions += 1,
            }
        }
        for d in divs {
            let asset_id = ensure_asset(&tx, &d.ticker, AssetClass::guess(&d.ticker))?;
            match insert_or_update_div(&tx, d, asset_id)? {
                0 => out.duplicates += 1,
                _ => out.dividends += 1,
            }
        }
        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn buy(hash: Option<&str>) -> Transaction {
        Transaction {
            id: 0,
            ticker: "HGLG11".into(),
            date: d(2026, 3, 9),
            kind: TxKind::Buy,
            quantity: dec!(10),
            price: dec!(160.55),
            fees: dec!(0.3),
            broker: "XP".into(),
            note: String::new(),
            import_hash: hash.map(String::from),
            from_ticker: None,
        }
    }

    #[test]
    fn transaction_round_trip_and_edit() {
        let mut db = Db::in_memory().unwrap();
        db.save_transaction(&buy(None), AssetClass::Fii).unwrap();
        let mut stored = db.transactions().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].price, dec!(160.55));
        assert_eq!(db.assets().unwrap()[0].class, AssetClass::Fii);

        stored[0].quantity = dec!(12);
        db.save_transaction(&stored[0], AssetClass::Fii).unwrap();
        assert_eq!(db.transactions().unwrap()[0].quantity, dec!(12));

        db.delete_transaction(stored[0].id).unwrap();
        assert!(db.transactions().unwrap().is_empty());
    }

    #[test]
    fn detected_class_never_overrides_the_users() {
        use AssetClass::*;
        let mut db = Db::in_memory().unwrap();
        let class = |db: &Db, t: &str| {
            let a = db
                .assets()
                .unwrap()
                .into_iter()
                .find(|a| a.ticker == t)
                .unwrap();
            (a.class, a.class_source)
        };
        let mut t = buy(None);
        t.ticker = "TAEE11".into();
        db.save_transaction(&t, Fii).unwrap();
        assert_eq!(class(&db, "TAEE11"), (Fii, ClassSource::Guess));

        assert_eq!(db.set_detected_class("TAEE11", Stock).unwrap(), Some(Fii));
        assert_eq!(
            db.set_detected_class("TAEE11", Stock).unwrap(),
            None,
            "unchanged"
        );
        assert_eq!(class(&db, "TAEE11"), (Stock, ClassSource::Detected));

        let id = db.assets().unwrap()[0].id;
        db.update_asset(id, "", Etf).unwrap();
        assert_eq!(db.set_detected_class("TAEE11", Stock).unwrap(), None);
        assert_eq!(class(&db, "TAEE11"), (Etf, ClassSource::User));

        // Picking something other than the guess in the transaction form is a choice too.
        t.ticker = "KLBN11".into();
        db.save_transaction(&t, Stock).unwrap();
        assert_eq!(class(&db, "KLBN11"), (Stock, ClassSource::User));
        // Saving again with the class it already has keeps a detected class detected.
        t.ticker = "VALE3".into();
        db.save_transaction(&t, Stock).unwrap();
        db.set_detected_class("VALE3", Stock).unwrap();
        db.save_transaction(&t, Stock).unwrap();
        assert_eq!(class(&db, "VALE3"), (Stock, ClassSource::Detected));
    }

    #[test]
    fn auction_payment_prices_an_earlier_fraction_sale() {
        let mut db = Db::in_memory().unwrap();
        let mut sale = buy(None);
        sale.kind = TxKind::Sell;
        sale.quantity = dec!(0.31);
        sale.price = Decimal::ZERO;
        sale.note = format!("{FRACTION_NOTE} — priced when the auction payment is imported");
        db.save_transaction(&sale, AssetClass::Fii).unwrap();
        let day = sale.date;

        assert!(
            !db.price_fraction_sale("HGLG11", dec!(0.5), dec!(68), day)
                .unwrap(),
            "other qty"
        );
        assert!(
            !db.price_fraction_sale("HGLG11", dec!(0.31), dec!(68), day.pred_opt().unwrap())
                .unwrap(),
            "paid before the sale"
        );
        assert!(
            db.price_fraction_sale("HGLG11", dec!(0.31), dec!(67.979), day)
                .unwrap()
        );
        let t = &db.transactions().unwrap()[0];
        assert_eq!((t.price, t.note.as_str()), (dec!(67.979), FRACTION_NOTE));
        assert!(
            !db.price_fraction_sale("HGLG11", dec!(0.31), dec!(67.979), day)
                .unwrap(),
            "already priced"
        );
    }

    #[test]
    fn receipt_proventos_move_to_the_main_ticker() {
        let mut db = Db::in_memory().unwrap();
        let div = |ticker: &str, hash: &str| Dividend {
            id: 0,
            ticker: ticker.into(),
            pay_date: d(2023, 7, 14),
            kind: DividendKind::Rendimento,
            gross: dec!(6.60),
            tax: Decimal::ZERO,
            import_hash: Some(hash.into()),
        };
        db.save_transaction(&buy(None), AssetClass::Fii).unwrap(); // HGLG11
        let rows = [
            ("HGLG14", "mov|2023-07-14|RENDIMENTO|HGLG14|6.60|XP|1"),
            ("HGLG11", "mov|2023-07-14|RENDIMENTO|HGLG11|6.60|XP|1"),
            ("IRIM15", "mov|2023-07-14|RENDIMENTO|IRIM15|6.60|XP|1"),
        ];
        db.import(&[], &rows.map(|(t, h)| div(t, h))).unwrap();

        db.conn
            .execute_batch(include_str!("receipt_dividends.sql"))
            .unwrap();

        let tickers: Vec<String> = db.assets().unwrap().into_iter().map(|a| a.ticker).collect();
        assert_eq!(tickers, ["HGLG11", "IRIM11"], "receipt assets are gone");
        let mut hashes: Vec<(String, String)> = db
            .dividends()
            .unwrap()
            .into_iter()
            .map(|d| (d.ticker, d.import_hash.unwrap()))
            .collect();
        hashes.sort();
        let h = |t: &str, h: &str| (t.to_string(), h.to_string());
        assert_eq!(
            hashes,
            [
                h("HGLG11", "mov|2023-07-14|RENDIMENTO|HGLG11|6.60|XP|1"),
                h(
                    "HGLG11",
                    "mov|2023-07-14|RENDIMENTO|HGLG11|6.60|XP|1|receipt"
                ),
                h("IRIM11", "mov|2023-07-14|RENDIMENTO|IRIM11|6.60|XP|1"),
            ],
            "hashes follow the ticker without colliding"
        );
    }

    #[test]
    fn announced_proventos_are_replaced_per_ticker() {
        let mut db = Db::in_memory().unwrap();
        let e = |ticker: &str, rate| AnnouncedProvento {
            ticker: ticker.into(),
            kind: DividendKind::Jcp,
            record_date: d(2026, 11, 30),
            pay_date: None,
            rate,
            related_to: "4º Trimestre/2026".into(),
        };
        let at = d(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap();
        db.save_announced_proventos("ITSA4", &[e("ITSA4", dec!(0.0242425))], at)
            .unwrap();
        db.save_announced_proventos("HGLG11", &[e("HGLG11", dec!(1.17))], at)
            .unwrap();
        db.save_announced_proventos("ITSA4", &[], at).unwrap();
        assert_eq!(db.announced_proventos().unwrap(), [e("HGLG11", dec!(1.17))]);
        assert_eq!(
            db.provento_checks().unwrap()["ITSA4"],
            at,
            "checked even with nothing declared"
        );
    }

    #[test]
    fn import_is_idempotent() {
        let mut db = Db::in_memory().unwrap();
        let txs = [buy(Some("a")), buy(Some("b"))];
        let first = db.import(&txs, &[]).unwrap();
        assert_eq!(
            first,
            ImportOutcome {
                transactions: 2,
                dividends: 0,
                duplicates: 0
            }
        );
        let second = db.import(&txs, &[]).unwrap();
        assert_eq!(
            second,
            ImportOutcome {
                transactions: 0,
                dividends: 0,
                duplicates: 2
            }
        );
        assert_eq!(db.existing_hashes().unwrap().len(), 2);
    }

    #[test]
    fn fixed_income_and_cache_round_trip() {
        let mut db = Db::in_memory().unwrap();
        let mut f = FixedIncome {
            id: 0,
            name: "CDB Banco X".into(),
            issuer: "Banco X".into(),
            product: FiProduct::Cdb,
            indexer: Indexer::Cdi,
            rate: dec!(110),
            principal: dec!(5000),
            start_date: d(2026, 1, 5),
            maturity_date: d(2028, 1, 5),
            broker: String::new(),
            tax_exempt: false,
            manual_value: None,
            redeemed_on: None,
            redeemed_value: None,
        };
        db.save_fixed_income(&f).unwrap();
        f = db.fixed_income().unwrap().remove(0);
        f.manual_value = Some(dec!(5100.10));
        db.save_fixed_income(&f).unwrap();
        assert_eq!(
            db.fixed_income().unwrap()[0].manual_value,
            Some(dec!(5100.10))
        );

        db.save_rates(SERIES_CDI, &[(d(2026, 1, 5), dec!(0.055))])
            .unwrap();
        assert_eq!(db.rates().unwrap().cdi.len(), 1);
    }
}
