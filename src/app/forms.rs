//! Builds forms for each entity and turns submitted forms back into validated entities.

use chrono::{Local, NaiveDate};
use rust_decimal::Decimal;

use crate::domain::model::*;
use crate::num::{fmt_date, fmt_input, parse_date, parse_decimal};
use crate::ui::form::{Field, Form, Target};

fn index_of<T: PartialEq + Copy>(all: &[T], v: T) -> usize {
    all.iter().position(|x| *x == v).unwrap_or(0)
}

fn labels<T: Copy>(all: &[T], label: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|x| label(*x)).collect()
}

fn today() -> String {
    fmt_date(Local::now().date_naive())
}

fn opt_decimal(form: &Form, key: &str, label: &str) -> Result<Option<Decimal>, String> {
    let raw = form.get(key);
    if raw.is_empty() {
        return Ok(None);
    }
    parse_decimal(raw)
        .map(Some)
        .ok_or_else(|| format!("{label}: “{raw}” is not a number"))
}

fn decimal(form: &Form, key: &str, label: &str) -> Result<Decimal, String> {
    opt_decimal(form, key, label)?.ok_or_else(|| format!("{label} is required"))
}

fn opt_date(form: &Form, key: &str, label: &str) -> Result<Option<NaiveDate>, String> {
    let raw = form.get(key);
    if raw.is_empty() {
        return Ok(None);
    }
    parse_date(raw)
        .map(Some)
        .ok_or_else(|| format!("{label}: “{raw}” is not a date (dd/mm/yyyy)"))
}

fn date(form: &Form, key: &str, label: &str) -> Result<NaiveDate, String> {
    opt_date(form, key, label)?.ok_or_else(|| format!("{label} is required"))
}

fn ticker(form: &Form) -> Result<String, String> {
    ticker_field(form, "ticker", "Ticker")
}

fn ticker_field(form: &Form, key: &str, label: &str) -> Result<String, String> {
    let t = normalize_ticker(form.get(key));
    if t.is_empty() {
        return Err(format!("{label} is required"));
    }
    if !t.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!(
            "Ticker “{t}” should only contain letters and digits"
        ));
    }
    Ok(t)
}

// ---- transactions -----------------------------------------------------------------------

pub fn transaction_form(existing: Option<&Transaction>, ticker: &str, class: AssetClass) -> Form {
    let kind = existing.map_or(TxKind::Buy, |t| t.kind);
    let fields = vec![
        Field::upper("ticker", "Ticker")
            .value(existing.map_or(ticker.to_string(), |t| t.ticker.clone())),
        Field::choice(
            "class",
            "Class",
            &labels(AssetClass::ALL, AssetClass::label),
        )
        .selected(index_of(AssetClass::ALL, class))
        .hint("applies to the whole asset"),
        Field::choice("kind", "Type", &labels(TxKind::ALL, TxKind::label))
            .selected(index_of(TxKind::ALL, kind))
            .hint("Split/Reverse split: quantity = shares added/removed · Ticker change: see From ticker"),
        Field::date("date", "Date").value(existing.map_or_else(today, |t| fmt_date(t.date))),
        Field::number("quantity", "Quantity")
            .value(existing.map(|t| fmt_input(t.quantity)).unwrap_or_default()),
        Field::number("price", "Unit price")
            .value(existing.map(|t| fmt_input(t.price)).unwrap_or_default())
            .hint("Bonus: cost per share; ignored for splits"),
        Field::number("fees", "Fees")
            .value(existing.map_or("0".into(), |t| fmt_input(t.fees)))
            .hint("brokerage + B3 fees for the whole order"),
        Field::text("broker", "Broker")
            .value(existing.map(|t| t.broker.clone()).unwrap_or_default()),
        Field::text("note", "Note").value(existing.map(|t| t.note.clone()).unwrap_or_default()),
        Field::upper("from", "From ticker")
            .value(
                existing
                    .and_then(|t| t.from_ticker.clone())
                    .unwrap_or_default(),
            )
            .hint("Ticker change only: the old ticker; quantity = new shares received"),
    ];
    let id = existing.map_or(0, |t| t.id);
    let title = if id == 0 {
        "New transaction"
    } else {
        "Edit transaction"
    };
    let mut form = Form::new(title, Target::Transaction(id), fields);
    if !ticker.is_empty() && existing.is_none() {
        form.focus = 2;
    }
    form
}

pub fn read_transaction(
    form: &Form,
    id: i64,
    import_hash: Option<String>,
) -> Result<(Transaction, AssetClass), String> {
    let kind = TxKind::ALL[form.choice("kind")];
    let class = AssetClass::ALL[form.choice("class")];
    let quantity = decimal(form, "quantity", "Quantity")?;
    if quantity <= Decimal::ZERO {
        return Err("Quantity must be positive".into());
    }
    let from_ticker = match kind {
        TxKind::Conversion => {
            let from = ticker_field(form, "from", "From ticker")?;
            if from == normalize_ticker(form.get("ticker")) {
                return Err("From ticker must differ from the new ticker".into());
            }
            Some(from)
        }
        _ => None,
    };
    let price = match kind {
        TxKind::Split | TxKind::Grouping | TxKind::Conversion => {
            opt_decimal(form, "price", "Unit price")?.unwrap_or_default()
        }
        TxKind::Bonus => decimal(form, "price", "Unit price")?,
        TxKind::Buy | TxKind::Sell => {
            let p = decimal(form, "price", "Unit price")?;
            if p <= Decimal::ZERO {
                return Err("Unit price must be positive".into());
            }
            p
        }
    };
    let fees = opt_decimal(form, "fees", "Fees")?.unwrap_or_default();
    if fees < Decimal::ZERO || price < Decimal::ZERO {
        return Err("Price and fees cannot be negative".into());
    }
    let tx = Transaction {
        id,
        ticker: ticker(form)?,
        date: date(form, "date", "Date")?,
        kind,
        quantity,
        price,
        fees,
        broker: form.get("broker").to_string(),
        note: form.get("note").to_string(),
        import_hash,
        from_ticker,
    };
    Ok((tx, class))
}

// ---- dividends --------------------------------------------------------------------------

pub fn dividend_form(existing: Option<&Dividend>, ticker: &str) -> Form {
    let kind = existing.map_or(DividendKind::Dividend, |d| d.kind);
    let fields = vec![
        Field::upper("ticker", "Ticker")
            .value(existing.map_or(ticker.to_string(), |d| d.ticker.clone())),
        Field::choice(
            "kind",
            "Type",
            &labels(DividendKind::ALL, DividendKind::label),
        )
        .selected(index_of(DividendKind::ALL, kind)),
        Field::date("date", "Pay date")
            .value(existing.map_or_else(today, |d| fmt_date(d.pay_date))),
        Field::number("gross", "Gross amount")
            .value(existing.map(|d| fmt_input(d.gross)).unwrap_or_default())
            .hint("total received, not per share"),
        Field::number("tax", "Tax withheld")
            .value(existing.map_or("0".into(), |d| fmt_input(d.tax)))
            .hint("JCP usually has 15% withheld"),
    ];
    let id = existing.map_or(0, |d| d.id);
    Form::new(
        if id == 0 {
            "New dividend"
        } else {
            "Edit dividend"
        },
        Target::Dividend(id),
        fields,
    )
}

pub fn read_dividend(
    form: &Form,
    id: i64,
    import_hash: Option<String>,
) -> Result<Dividend, String> {
    let gross = decimal(form, "gross", "Gross amount")?;
    let tax = opt_decimal(form, "tax", "Tax withheld")?.unwrap_or_default();
    if gross <= Decimal::ZERO {
        return Err("Gross amount must be positive".into());
    }
    if tax < Decimal::ZERO || tax > gross {
        return Err("Tax must be between 0 and the gross amount".into());
    }
    Ok(Dividend {
        id,
        ticker: ticker(form)?,
        pay_date: date(form, "date", "Pay date")?,
        kind: DividendKind::ALL[form.choice("kind")],
        gross,
        tax,
        import_hash,
    })
}

// ---- fixed income -----------------------------------------------------------------------

const YES_NO: &[&str] = &["No", "Yes"];

pub fn fixed_income_form(existing: Option<&FixedIncome>) -> Form {
    let e = existing;
    let indexer = e.map_or(Indexer::Cdi, |f| f.indexer);
    let text = |v: Option<String>| v.unwrap_or_default();
    let fields = vec![
        Field::text("name", "Name")
            .value(text(e.map(|f| f.name.clone())))
            .hint("e.g. CDB Banco X 2028"),
        Field::text("issuer", "Issuer").value(text(e.map(|f| f.issuer.clone()))),
        Field::choice(
            "product",
            "Product",
            &labels(FiProduct::ALL, FiProduct::label),
        )
        .selected(index_of(
            FiProduct::ALL,
            e.map_or(FiProduct::Cdb, |f| f.product),
        ))
        .hint("LCI/LCA are income-tax exempt"),
        Field::choice("indexer", "Indexer", &labels(Indexer::ALL, Indexer::label))
            .selected(index_of(Indexer::ALL, indexer)),
        Field::number("rate", "Rate")
            .value(text(e.map(|f| fmt_input(f.rate))))
            .hint(indexer.rate_hint()),
        Field::number("principal", "Amount invested")
            .value(text(e.map(|f| fmt_input(f.principal)))),
        Field::date("start", "Start date").value(e.map_or_else(today, |f| fmt_date(f.start_date))),
        Field::date("maturity", "Maturity").value(text(e.map(|f| fmt_date(f.maturity_date)))),
        Field::text("broker", "Broker").value(text(e.map(|f| f.broker.clone()))),
        Field::choice("exempt", "Tax exempt", YES_NO)
            .selected(usize::from(e.is_some_and(|f| f.tax_exempt))),
        Field::number("manual", "Current value")
            .value(text(e.and_then(|f| f.manual_value).map(fmt_input)))
            .hint("optional: overrides the estimate (gross, from your broker)"),
        Field::date("redeemed_on", "Redeemed on")
            .value(text(e.and_then(|f| f.redeemed_on).map(fmt_date)))
            .hint("optional: fill when sold or matured and paid"),
        Field::number("redeemed_value", "Amount received")
            .value(text(e.and_then(|f| f.redeemed_value).map(fmt_input)))
            .hint("net amount credited at redemption"),
    ];
    let id = e.map_or(0, |f| f.id);
    Form::new(
        if id == 0 {
            "New fixed income"
        } else {
            "Edit fixed income"
        },
        Target::FixedIncome(id),
        fields,
    )
}

/// Keeps dependent fields in sync as the user edits the form.
pub fn sync_fixed_income_form(form: &mut Form) {
    let indexer = Indexer::ALL[form.choice("indexer")];
    form.field_mut("rate").hint = indexer.rate_hint().to_string();
}

/// Called when the product choice changes: LCI/LCA default to exempt.
pub fn product_changed(form: &mut Form) {
    let product = FiProduct::ALL[form.choice("product")];
    form.field_mut("exempt").choice =
        usize::from(matches!(product, FiProduct::Lci | FiProduct::Lca));
}

pub fn read_fixed_income(form: &Form, id: i64) -> Result<FixedIncome, String> {
    let name = form.get("name").to_string();
    if name.is_empty() {
        return Err("Name is required".into());
    }
    let indexer = Indexer::ALL[form.choice("indexer")];
    let rate = decimal(form, "rate", "Rate")?;
    if rate < Decimal::ZERO || (indexer == Indexer::Cdi && rate.is_zero()) {
        return Err("Rate must be positive".into());
    }
    let principal = decimal(form, "principal", "Amount invested")?;
    if principal <= Decimal::ZERO {
        return Err("Amount invested must be positive".into());
    }
    let start_date = date(form, "start", "Start date")?;
    let maturity_date = date(form, "maturity", "Maturity")?;
    if maturity_date <= start_date {
        return Err("Maturity must be after the start date".into());
    }
    let redeemed_on = opt_date(form, "redeemed_on", "Redeemed on")?;
    let redeemed_value = opt_decimal(form, "redeemed_value", "Amount received")?;
    if redeemed_on.is_some() != redeemed_value.is_some() {
        return Err("Fill both “Redeemed on” and “Amount received”, or neither".into());
    }
    if redeemed_on.is_some_and(|d| d < start_date) {
        return Err("Redemption cannot be before the start date".into());
    }
    Ok(FixedIncome {
        id,
        name,
        issuer: form.get("issuer").to_string(),
        product: FiProduct::ALL[form.choice("product")],
        indexer,
        rate,
        principal,
        start_date,
        maturity_date,
        broker: form.get("broker").to_string(),
        tax_exempt: form.choice("exempt") == 1,
        manual_value: opt_decimal(form, "manual", "Current value")?,
        redeemed_on,
        redeemed_value,
    })
}

// ---- assets -----------------------------------------------------------------------------

pub fn asset_form(a: &Asset) -> Form {
    let fields = vec![
        Field::text("name", "Name")
            .value(a.name.clone())
            .hint("optional description"),
        Field::choice(
            "class",
            "Class",
            &labels(AssetClass::ALL, AssetClass::label),
        )
        .selected(index_of(AssetClass::ALL, a.class))
        .hint(match a.class_source {
            ClassSource::User => "set by you".to_string(),
            s => format!("{}; saving makes it your choice", s.label()),
        }),
    ];
    Form::new(format!("Edit {}", a.ticker), Target::Asset(a.id), fields)
}

pub fn read_asset(form: &Form) -> (String, AssetClass) {
    (
        form.get("name").to_string(),
        AssetClass::ALL[form.choice("class")],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn transaction_form_round_trip() {
        let mut form = transaction_form(None, "", AssetClass::Stock);
        form.field_mut("ticker").value = "petr4f".into();
        form.field_mut("date").value = "09/03/2026".into();
        form.field_mut("quantity").value = "100".into();
        form.field_mut("price").value = "38,50".into();
        form.field_mut("fees").value = "4,9".into();
        let (tx, class) = read_transaction(&form, 0, None).unwrap();
        assert_eq!(tx.ticker, "PETR4");
        assert_eq!(
            (tx.quantity, tx.price, tx.fees),
            (dec!(100), dec!(38.50), dec!(4.9))
        );
        assert_eq!((tx.kind, class), (TxKind::Buy, AssetClass::Stock));

        let again = transaction_form(Some(&tx), "", class);
        assert_eq!(again.get("price"), "38,5");
    }

    #[test]
    fn ticker_change_form() {
        let mut form = transaction_form(None, "WIZC3", AssetClass::Stock);
        form.field_mut("kind").choice = index_of(TxKind::ALL, TxKind::Conversion);
        form.field_mut("date").value = "10/02/2023".into();
        form.field_mut("quantity").value = "120".into();
        assert!(
            read_transaction(&form, 0, None)
                .unwrap_err()
                .contains("From ticker is required")
        );
        form.field_mut("from").value = "wizc3".into();
        assert!(
            read_transaction(&form, 0, None)
                .unwrap_err()
                .contains("differ")
        );
        form.field_mut("from").value = "wizs3".into();
        let (tx, _) = read_transaction(&form, 0, None).unwrap();
        assert_eq!(
            (tx.kind, tx.from_ticker.as_deref(), tx.price),
            (TxKind::Conversion, Some("WIZS3"), Decimal::ZERO)
        );
        assert_eq!(
            transaction_form(Some(&tx), "", AssetClass::Stock).get("from"),
            "WIZS3"
        );

        // Other kinds never keep a stray From ticker.
        form.field_mut("kind").choice = index_of(TxKind::ALL, TxKind::Buy);
        form.field_mut("price").value = "6".into();
        assert_eq!(
            read_transaction(&form, 0, None).unwrap().0.from_ticker,
            None
        );
    }

    #[test]
    fn transaction_validation() {
        let mut form = transaction_form(None, "PETR4", AssetClass::Stock);
        form.field_mut("quantity").value = "0".into();
        form.field_mut("price").value = "10".into();
        assert!(
            read_transaction(&form, 0, None)
                .unwrap_err()
                .contains("Quantity")
        );
        form.field_mut("quantity").value = "10".into();
        form.field_mut("price").value = "abc".into();
        assert!(
            read_transaction(&form, 0, None)
                .unwrap_err()
                .contains("not a number")
        );
    }

    #[test]
    fn fixed_income_validation() {
        let mut form = fixed_income_form(None);
        form.field_mut("name").value = "CDB X".into();
        form.field_mut("rate").value = "110".into();
        form.field_mut("principal").value = "1.000,00".into();
        form.field_mut("start").value = "01/01/2026".into();
        form.field_mut("maturity").value = "01/01/2025".into();
        assert!(
            read_fixed_income(&form, 0)
                .unwrap_err()
                .contains("Maturity")
        );
        form.field_mut("maturity").value = "01/01/2028".into();
        form.field_mut("redeemed_on").value = "01/06/2026".into();
        assert!(read_fixed_income(&form, 0).unwrap_err().contains("both"));
        form.field_mut("redeemed_value").value = "1050".into();
        let f = read_fixed_income(&form, 0).unwrap();
        assert_eq!(f.principal, dec!(1000.00));
        assert_eq!(f.indexer, Indexer::Cdi);
    }
}
