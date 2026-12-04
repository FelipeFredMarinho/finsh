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
    ];
    let n = if t.id == 0 {
        tx.execute(
            "INSERT OR IGNORE INTO transactions
             (asset_id, date, kind, quantity, price, fees, broker, note, import_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            p,
        )?
    } else {
        tx.execute(
            "UPDATE transactions SET asset_id=?1, date=?2, kind=?3, quantity=?4, price=?5,
             fees=?6, broker=?7, note=?8, import_hash=?9 WHERE id=?10",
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
            .prepare("SELECT id, ticker, name, class FROM assets ORDER BY ticker")?;
        let rows = stmt.query_map([], |r| {
            Ok(Asset {
                id: r.get(0)?,
                ticker: r.get(1)?,
                name: r.get(2)?,
                class: enum_col(r, 3, AssetClass::parse)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn update_asset(&self, id: i64, name: &str, class: AssetClass) -> Result<()> {
        self.conn.execute(
            "UPDATE assets SET name = ?1, class = ?2 WHERE id = ?3",
            params![name, class.as_str(), id],
        )?;
        Ok(())
    }

    // ---- transactions -------------------------------------------------------------------

    pub fn transactions(&self) -> Result<Vec<Transaction>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, a.ticker, t.date, t.kind, t.quantity, t.price, t.fees, t.broker, t.note,
                    t.import_hash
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Inserts (id == 0) or updates a transaction and sets its asset's class (creating the asset if new).
    pub fn save_transaction(&mut self, t: &Transaction, class: AssetClass) -> Result<()> {
        let tx = self.conn.transaction()?;
        let asset_id = ensure_asset(&tx, &t.ticker, class)?;
        tx.execute(
            "UPDATE assets SET class = ?1 WHERE id = ?2",
            params![class.as_str(), asset_id],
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

    // ---- import -------------------------------------------------------------------------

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
