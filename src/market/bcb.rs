//! Index series from the Banco Central do Brasil SGS API (no API key).

use anyhow::{Context, Result, anyhow};
use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::Deserialize;
use ureq::Agent;

use crate::num::{parse_date, parse_decimal};

#[derive(Deserialize)]
struct Point {
    data: String,
    valor: String,
}

pub fn parse(body: &str) -> Result<Vec<(NaiveDate, Decimal)>> {
    let points: Vec<Point> = serde_json::from_str(body).context("unexpected BCB response")?;
    points
        .into_iter()
        .map(|p| {
            let d = parse_date(&p.data).with_context(|| format!("bad date {:?}", p.data))?;
            let v = parse_decimal(&p.valor).with_context(|| format!("bad value {:?}", p.valor))?;
            Ok((d, v))
        })
        .collect()
}

/// Fetches `series` between `from` and `to` (inclusive). Daily series are limited to
/// 10-year windows by the API, so the range is requested in 5-year chunks.
pub fn fetch(
    agent: &Agent,
    series: i64,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<(NaiveDate, Decimal)>> {
    let mut out = Vec::new();
    let mut start = from;
    while start <= to {
        let end = (start + Months::new(60)).min(to);
        let url = format!(
            "https://api.bcb.gov.br/dados/serie/bcdata.sgs.{series}/dados?formato=json&dataInicial={}&dataFinal={}",
            start.format("%d/%m/%Y"),
            end.format("%d/%m/%Y"),
        );
        match agent.get(&url).header("Accept", "application/json").call() {
            Ok(mut resp) => out.extend(parse(&resp.body_mut().read_to_string()?)?),
            // The API answers 404 when the window has no data yet (e.g. current month's IPCA).
            Err(ureq::Error::StatusCode(404)) => {}
            Err(e) => return Err(anyhow!(e)).context(format!("BCB series {series}")),
        }
        start = end + chrono::Days::new(1);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn parses_sgs_json() {
        let body = r#"[{"data":"02/01/2026","valor":"0.055131"},{"data":"05/01/2026","valor":"0.055131"}]"#;
        let pts = parse(body).unwrap();
        assert_eq!(pts.len(), 2);
        assert_eq!(
            pts[0],
            (NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(), dec!(0.055131))
        );
    }
}
