//! Estimated gross/net value of fixed-income holdings.

use std::collections::BTreeMap;

use chrono::{Datelike, Days, Months, NaiveDate};
use rust_decimal::Decimal;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};

use super::calendar::{business_days, is_business_day};
use super::model::{FixedIncome, Indexer};

/// Index series in percent, as published by the Banco Central SGS API.
#[derive(Debug, Clone, Default)]
pub struct Rates {
    /// Series 12: daily CDI rate (% per day), keyed by business day.
    pub cdi: BTreeMap<NaiveDate, Decimal>,
    /// Series 433: monthly IPCA (% per month), keyed by the first day of the month.
    pub ipca: BTreeMap<NaiveDate, Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Matured,
    Redeemed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Active => "Active",
            Status::Matured => "Matured",
            Status::Redeemed => "Redeemed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Computed from rates.
    Estimated,
    /// Computed, but rate data was missing for part of the period, so the last known rate was used.
    Projected,
    /// The user typed the value in.
    Manual,
    /// Actual redemption amount.
    Redeemed,
}

#[derive(Debug, Clone)]
pub struct Valuation {
    pub gross: Decimal,
    pub income_tax: Decimal,
    pub status: Status,
    pub source: Source,
}

impl Valuation {
    pub fn net(&self) -> Decimal {
        self.gross - self.income_tax
    }
}

fn to_f64(d: Decimal) -> f64 {
    d.to_f64().unwrap_or(0.0)
}

fn from_f64(f: f64) -> Decimal {
    Decimal::from_f64(f).unwrap_or_default()
}

/// Regressive income-tax table for fixed income, by calendar days held.
pub fn ir_rate(days_held: i64) -> Decimal {
    match days_held {
        ..=180 => Decimal::new(225, 3),
        181..=360 => Decimal::new(200, 3),
        361..=720 => Decimal::new(175, 3),
        _ => Decimal::new(150, 3),
    }
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).expect("day 1 exists")
}

/// The BCB publishes each day's CDI with about a one-day lag; this many missing business
/// days is normal and does not mark a value as projected.
const CDI_PUBLICATION_LAG: usize = 2;

/// Accumulated CDI factor over business days in [from, to). Days without a published
/// rate reuse the latest earlier rate (or the earliest known one); the bool reports whether
/// more days were missing than the normal publication lag.
fn cdi_factor(
    rates: &BTreeMap<NaiveDate, Decimal>,
    pct_of_cdi: f64,
    from: NaiveDate,
    to: NaiveDate,
) -> (f64, bool) {
    let mut factor = 1.0;
    let mut missing = 0;
    let mut d = from;
    while d < to {
        if is_business_day(d) {
            let rate = match rates.get(&d) {
                Some(r) => Some(*r),
                None => {
                    missing += 1;
                    rates
                        .range(..d)
                        .next_back()
                        .or_else(|| rates.iter().next())
                        .map(|(_, r)| *r)
                }
            };
            if let Some(r) = rate {
                factor *= 1.0 + to_f64(r) / 100.0 * pct_of_cdi;
            }
        }
        d = d + Days::new(1);
    }
    (factor, missing > CDI_PUBLICATION_LAG)
}

/// Accumulated IPCA factor over [from, to), pro rata by calendar days within each month.
fn ipca_factor(
    rates: &BTreeMap<NaiveDate, Decimal>,
    from: NaiveDate,
    to: NaiveDate,
) -> (f64, bool) {
    let mut factor = 1.0;
    let mut projected = false;
    let mut month = first_of_month(from);
    while month < to {
        let next = month + Months::new(1);
        let days_in_month = (next - month).num_days() as f64;
        let covered = (to.min(next) - from.max(month)).num_days() as f64;
        let rate = match rates.get(&month) {
            Some(r) => Some(*r),
            None => {
                projected = true;
                rates.range(..month).next_back().map(|(_, r)| *r)
            }
        };
        if let Some(r) = rate {
            factor *= (1.0 + to_f64(r) / 100.0).powf(covered / days_in_month);
        }
        month = next;
    }
    (factor, projected)
}

pub fn value(fi: &FixedIncome, rates: &Rates, today: NaiveDate) -> Valuation {
    if fi.redeemed_on.is_some() {
        return Valuation {
            gross: fi.redeemed_value.unwrap_or(fi.principal),
            income_tax: Decimal::ZERO,
            status: Status::Redeemed,
            source: Source::Redeemed,
        };
    }

    let as_of = today.min(fi.maturity_date);
    let status = if today >= fi.maturity_date {
        Status::Matured
    } else {
        Status::Active
    };

    let (gross, source) = if let Some(manual) = fi.manual_value {
        (manual, Source::Manual)
    } else {
        let rate = to_f64(fi.rate) / 100.0;
        let du = business_days(fi.start_date, as_of) as f64;
        let (factor, projected) = match fi.indexer {
            Indexer::Pre => ((1.0 + rate).powf(du / 252.0), false),
            Indexer::Cdi => cdi_factor(&rates.cdi, rate, fi.start_date, as_of),
            Indexer::Ipca => {
                let (inflation, projected) = ipca_factor(&rates.ipca, fi.start_date, as_of);
                (inflation * (1.0 + rate).powf(du / 252.0), projected)
            }
        };
        let source = if projected {
            Source::Projected
        } else {
            Source::Estimated
        };
        ((fi.principal * from_f64(factor)).round_dp(2), source)
    };

    let income_tax = if fi.tax_exempt || gross <= fi.principal {
        Decimal::ZERO
    } else {
        let days = (as_of - fi.start_date).num_days();
        ((gross - fi.principal) * ir_rate(days)).round_dp(2)
    };

    Valuation {
        gross,
        income_tax,
        status,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::FiProduct;
    use rust_decimal_macros::dec;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn fi(indexer: Indexer, rate: Decimal, start: NaiveDate, maturity: NaiveDate) -> FixedIncome {
        FixedIncome {
            id: 1,
            name: "CDB Test".into(),
            issuer: "Bank".into(),
            product: FiProduct::Cdb,
            indexer,
            rate,
            principal: dec!(1000),
            start_date: start,
            maturity_date: maturity,
            broker: String::new(),
            tax_exempt: false,
            manual_value: None,
            redeemed_on: None,
            redeemed_value: None,
        }
    }

    #[test]
    fn prefixed_over_one_business_year() {
        // 2025 has exactly 252 business days.
        let f = fi(Indexer::Pre, dec!(10), d(2025, 1, 1), d(2030, 1, 1));
        let v = value(&f, &Rates::default(), d(2026, 1, 1));
        assert_eq!(v.gross, dec!(1100.00));
        assert_eq!(v.income_tax, dec!(17.50)); // 17.5% after 365 days
        assert_eq!(v.net(), dec!(1082.50));
        assert_eq!(v.status, Status::Active);
    }

    #[test]
    fn cdi_compounds_daily_rates() {
        let mut rates = Rates::default();
        for day in [9, 10, 11] {
            rates.cdi.insert(d(2026, 3, day), dec!(0.05));
        }
        // 100% of CDI from Mon 9 to Thu 12 (exclusive): 3 business days.
        let f = fi(Indexer::Cdi, dec!(100), d(2026, 3, 9), d(2030, 1, 1));
        let v = value(&f, &rates, d(2026, 3, 12));
        assert_eq!(v.gross, dec!(1001.50));
        assert_eq!(v.source, Source::Estimated);

        // 120% of CDI.
        let f = fi(Indexer::Cdi, dec!(120), d(2026, 3, 9), d(2030, 1, 1));
        assert_eq!(value(&f, &rates, d(2026, 3, 12)).gross, dec!(1001.80));
    }

    #[test]
    fn cdi_missing_days_reuse_last_rate() {
        let mut rates = Rates::default();
        rates.cdi.insert(d(2026, 3, 9), dec!(0.05));
        let f = fi(Indexer::Cdi, dec!(100), d(2026, 3, 9), d(2030, 1, 1));
        // Two missing days (10 and 11/03) are within the normal publication lag.
        let v = value(&f, &rates, d(2026, 3, 12));
        assert_eq!(v.gross, dec!(1001.50));
        assert_eq!(v.source, Source::Estimated);
        // A whole week missing is flagged.
        let v = value(&f, &rates, d(2026, 3, 17));
        assert_eq!(v.source, Source::Projected);
    }

    #[test]
    fn ipca_full_months_without_spread() {
        let mut rates = Rates::default();
        rates.ipca.insert(d(2026, 1, 1), dec!(1));
        rates.ipca.insert(d(2026, 2, 1), dec!(1));
        let f = fi(Indexer::Ipca, dec!(0), d(2026, 1, 1), d(2030, 1, 1));
        let v = value(&f, &rates, d(2026, 3, 1));
        assert_eq!(v.gross, dec!(1020.10));
        assert_eq!(v.source, Source::Estimated);
    }

    #[test]
    fn stops_accruing_at_maturity_and_respects_overrides() {
        let f = fi(Indexer::Pre, dec!(10), d(2025, 1, 1), d(2026, 1, 1));
        let v = value(&f, &Rates::default(), d(2027, 6, 1));
        assert_eq!(v.gross, dec!(1100.00));
        assert_eq!(v.status, Status::Matured);

        let mut exempt = f.clone();
        exempt.tax_exempt = true;
        assert_eq!(
            value(&exempt, &Rates::default(), d(2026, 1, 1)).income_tax,
            dec!(0)
        );

        let mut manual = f.clone();
        manual.manual_value = Some(dec!(1234.56));
        assert_eq!(
            value(&manual, &Rates::default(), d(2025, 6, 1)).gross,
            dec!(1234.56)
        );

        let mut redeemed = f;
        redeemed.redeemed_on = Some(d(2025, 6, 1));
        redeemed.redeemed_value = Some(dec!(1040));
        let v = value(&redeemed, &Rates::default(), d(2026, 6, 1));
        assert_eq!((v.gross, v.status), (dec!(1040), Status::Redeemed));
    }

    #[test]
    fn regressive_ir_table() {
        assert_eq!(ir_rate(10), dec!(0.225));
        assert_eq!(ir_rate(181), dec!(0.200));
        assert_eq!(ir_rate(400), dec!(0.175));
        assert_eq!(ir_rate(721), dec!(0.150));
    }
}
