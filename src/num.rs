//! Parsing and formatting of numbers and dates in Brazilian conventions.

use chrono::{Datelike, NaiveDate};
use rust_decimal::{Decimal, RoundingStrategy};
use std::str::FromStr;

/// Parses user or spreadsheet input such as `1.234,56`, `30,5`, `30.5`, `R$ 12,00` or `-3`.
///
/// A comma marks the decimal separator, and then dots are thousand separators. Without a
/// comma, a dot is the decimal separator.
pub fn parse_decimal(input: &str) -> Option<Decimal> {
    let s: String = input
        .trim()
        .trim_start_matches("R$")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{a0}')
        .collect();
    if s.is_empty() || s == "-" {
        return None;
    }
    let normalized = if s.contains(',') {
        s.replace('.', "").replace(',', ".")
    } else {
        s
    };
    Decimal::from_str(&normalized).ok()
}

/// Accepts `dd/mm/yyyy`, `dd/mm/yy` and ISO `yyyy-mm-dd`.
pub fn parse_date(input: &str) -> Option<NaiveDate> {
    let s = input.trim();
    ["%d/%m/%Y", "%Y-%m-%d", "%d/%m/%y", "%d-%m-%Y"]
        .iter()
        .find_map(|f| {
            NaiveDate::parse_from_str(s, f)
                .ok()
                .filter(|d| d.year() >= 1900)
        })
}

pub fn fmt_date(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

fn group_thousands(int_part: &str) -> String {
    let mut out = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// `1234.5` → `1.234,50` (fixed number of decimal places).
pub fn fmt_fixed(d: Decimal, places: u32) -> String {
    let rounded = d.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    let negative = rounded.is_sign_negative() && !rounded.is_zero();
    let s = format!("{:.*}", places as usize, rounded.abs());
    let (int_part, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&group_thousands(int_part));
    if !frac.is_empty() {
        out.push(',');
        out.push_str(frac);
    }
    out
}

pub fn fmt_money(d: Decimal) -> String {
    let n = fmt_fixed(d, 2);
    match n.strip_prefix('-') {
        // Brazilian convention puts the sign before the currency: -R$ 1,00.
        Some(abs) if abs.chars().any(|c| c.is_ascii_digit() && c != '0') => format!("-R$ {abs}"),
        Some(abs) => format!("R$ {abs}"),
        None => format!("R$ {n}"),
    }
}

/// Money with an explicit sign, for P&L columns.
pub fn fmt_signed_money(d: Decimal) -> String {
    if d > Decimal::ZERO {
        format!("+{}", fmt_money(d))
    } else {
        fmt_money(d)
    }
}

pub fn fmt_pct(d: Decimal) -> String {
    let sign = if d > Decimal::ZERO { "+" } else { "" };
    format!("{sign}{}%", fmt_fixed(d, 2))
}

/// Quantities: no trailing zeros, thousands grouped.
pub fn fmt_qty(d: Decimal) -> String {
    let n = d.normalize();
    let places = n.scale();
    fmt_fixed(n, places)
}

/// Value for an input field: plain, pt-BR decimal comma, no grouping.
pub fn fmt_input(d: Decimal) -> String {
    d.normalize().to_string().replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn parses_brazilian_numbers() {
        assert_eq!(parse_decimal("1.234,56"), Some(dec!(1234.56)));
        assert_eq!(parse_decimal("30,5"), Some(dec!(30.5)));
        assert_eq!(parse_decimal("30.5"), Some(dec!(30.5)));
        assert_eq!(parse_decimal("R$ 1.000,00"), Some(dec!(1000.00)));
        assert_eq!(parse_decimal("-3"), Some(dec!(-3)));
        assert_eq!(parse_decimal("-"), None);
        assert_eq!(parse_decimal("abc"), None);
    }

    #[test]
    fn parses_dates() {
        let expected = NaiveDate::from_ymd_opt(2026, 3, 9);
        assert_eq!(parse_date("09/03/2026"), expected);
        assert_eq!(parse_date("2026-03-09"), expected);
        assert_eq!(parse_date("9/3/26"), expected);
        assert_eq!(parse_date("31/02/2026"), None);
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_money(dec!(1234567.891)), "R$ 1.234.567,89");
        assert_eq!(fmt_money(dec!(-0.5)), "-R$ 0,50");
        assert_eq!(fmt_money(dec!(-1234.5)), "-R$ 1.234,50");
        assert_eq!(fmt_money(dec!(-0.001)), "R$ 0,00");
        assert_eq!(fmt_signed_money(dec!(-162)), "-R$ 162,00");
        assert_eq!(fmt_money(dec!(0)), "R$ 0,00");
        assert_eq!(fmt_pct(dec!(12.345)), "+12,35%");
        assert_eq!(fmt_qty(dec!(1500.000)), "1.500");
        assert_eq!(fmt_qty(dec!(0.25)), "0,25");
        assert_eq!(fmt_input(dec!(30.50)), "30,5");
    }
}
