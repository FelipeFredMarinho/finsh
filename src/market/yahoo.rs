//! Delayed B3 quotes from Yahoo Finance's public chart endpoint (no API key).

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, NaiveDate};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use serde_json::Value;
use ureq::Agent;

use crate::domain::model::AssetClass;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) finsh";

#[derive(Debug)]
pub struct Price {
    pub price: Decimal,
    pub prev_close: Option<Decimal>,
    /// The security type B3 lists, when the names tell.
    pub class: Option<AssetClass>,
}

/// Classifies a B3 security from Yahoo's names. The short name is B3's 12-character trading
/// name followed by its specification code: `ON`/`PN` shares, `UNT` units (bundles of ON and
/// PN shares such as TAEE11), `DR…` BDRs and `CI` fund quotas. Funds are ETFs when the long
/// name says index ("índice"); other listed funds (FII, Fiagro, FI-Infra) count as FIIs.
pub fn classify(short_name: &str, long_name: &str) -> Option<AssetClass> {
    let spec: String = short_name.chars().skip(12).collect();
    let spec = spec.split_whitespace().next()?;
    if spec.starts_with("ON") || spec.starts_with("PN") || spec.starts_with("UNT") {
        return Some(AssetClass::Stock);
    }
    if spec.starts_with("DR") {
        return Some(AssetClass::Bdr);
    }
    let long = long_name.to_lowercase();
    if ["índice", "indice", "index"]
        .iter()
        .any(|w| long.contains(w))
    {
        return Some(AssetClass::Etf);
    }
    if spec.starts_with("CI") || long.contains("fundo") || long.contains("fii") {
        return Some(AssetClass::Fii);
    }
    None
}

fn to_dec(v: &Value) -> Option<Decimal> {
    v.as_f64()
        .and_then(Decimal::from_f64)
        .map(|d| d.round_dp(4))
}

pub fn parse_chart(body: &Value) -> Result<Price> {
    if let Some(err) = body["chart"]["error"]["description"].as_str() {
        return Err(anyhow!("{err}"));
    }
    let meta = &body["chart"]["result"][0]["meta"];
    let price = to_dec(&meta["regularMarketPrice"]).context("response has no price")?;
    let prev_close = to_dec(&meta["chartPreviousClose"]).or_else(|| to_dec(&meta["previousClose"]));
    let class = classify(
        meta["shortName"].as_str().unwrap_or_default(),
        meta["longName"].as_str().unwrap_or_default(),
    );
    Ok(Price {
        price,
        prev_close,
        class,
    })
}

fn get(agent: &Agent, ticker: &str, query: &str) -> Result<Value> {
    let url = format!("https://query1.finance.yahoo.com/v8/finance/chart/{ticker}.SA?{query}");
    Ok(agent
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => anyhow!("ticker not found on Yahoo"),
            other => anyhow!(other),
        })?
        .body_mut()
        .read_json()?)
}

pub fn fetch(agent: &Agent, ticker: &str) -> Result<Price> {
    parse_chart(&get(agent, ticker, "range=1d&interval=1d")?)
}

/// Daily closes as they were traded, from a chart response with `events=split`.
///
/// Yahoo adjusts past closes for later splits; we undo that so the closes match the share
/// counts the user actually held (their splits are recorded as transactions).
pub fn parse_history(body: &Value) -> Result<Vec<(NaiveDate, Decimal)>> {
    if let Some(err) = body["chart"]["error"]["description"].as_str() {
        return Err(anyhow!("{err}"));
    }
    let result = &body["chart"]["result"][0];
    let offset = result["meta"]["gmtoffset"].as_i64().unwrap_or(-3 * 3600);
    let day = |ts: i64| DateTime::from_timestamp(ts + offset, 0).map(|t| t.date_naive());

    // (split day, factor to multiply earlier closes by)
    let mut splits: Vec<(NaiveDate, Decimal)> = result["events"]["splits"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|s| {
            let num = to_dec(&s["numerator"])?;
            let den = to_dec(&s["denominator"])?;
            (!num.is_zero() && !den.is_zero()).then_some((day(s["date"].as_i64()?)?, num / den))
        })
        .collect();
    splits.sort_by_key(|(d, _)| *d);

    let timestamps = result["timestamp"].as_array().cloned().unwrap_or_default();
    let closes = &result["indicators"]["quote"][0]["close"];
    let mut out = Vec::with_capacity(timestamps.len());
    for (i, ts) in timestamps.iter().enumerate() {
        let (Some(date), Some(close)) = (ts.as_i64().and_then(day), to_dec(&closes[i])) else {
            continue; // days without trades come back as null
        };
        let factor: Decimal = splits
            .iter()
            .filter(|(d, _)| *d > date)
            .map(|(_, f)| *f)
            .product();
        out.push((date, (close * factor).round_dp(2)));
    }
    Ok(out)
}

/// Daily closes from `from` through `to`, both inclusive.
pub fn fetch_history(
    agent: &Agent,
    ticker: &str,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<(NaiveDate, Decimal)>> {
    let ts = |d: NaiveDate| {
        d.and_hms_opt(0, 0, 0)
            .map_or(0, |t| t.and_utc().timestamp())
    };
    let query = format!(
        "period1={}&period2={}&interval=1d&events=split",
        ts(from),
        ts(to + chrono::Days::new(1))
    );
    let mut points = parse_history(&get(agent, ticker, &query)?)?;
    points.retain(|(d, _)| *d >= from && *d <= to);
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn parses_chart_meta() {
        let body = serde_json::json!({
            "chart": {"result": [{"meta": {
                "symbol": "PETR4.SA", "currency": "BRL",
                "regularMarketPrice": 38.17, "chartPreviousClose": 37.9,
                "shortName": "PETROBRAS   PN      N2",
                "longName": "Petróleo Brasileiro S.A. - Petrobras"
            }}], "error": null}
        });
        let p = parse_chart(&body).unwrap();
        assert_eq!(p.price, dec!(38.17));
        assert_eq!(p.prev_close, Some(dec!(37.9)));
        assert_eq!(p.class, Some(AssetClass::Stock));
    }

    #[test]
    fn classifies_from_b3_names() {
        use AssetClass::*;
        // Real Yahoo names: B3's 12-character trading name, then the specification code.
        let cases = [
            (
                "TAESA       UNT     N2",
                "Transmissora Aliança de Energia Elétrica S.A.",
                Some(Stock),
            ),
            (
                "SANTANDER BRUNT",
                "Banco Santander (Brasil) S.A.",
                Some(Stock),
            ),
            ("IGUATEMI S.AUNT     N1", "Iguatemi S.A.", Some(Stock)),
            ("VALE        ON      NM", "Vale S.A.", Some(Stock)),
            ("ITAUSA      PN  EJ  N1", "Itaúsa S.A.", Some(Stock)),
            ("APPLE       DRN", "Apple Inc.", Some(Bdr)),
            (
                "FII KINEA   CI  ER",
                "Kinea Renda Imobiliária Fundo de Investimento Imobiliário",
                Some(Fii),
            ),
            (
                "FII XP MALLSCI",
                "Xp Malls Fundo Investimentos Imobiliarios",
                Some(Fii),
            ),
            (
                "FIAGRO SUNO CI",
                "Suno Agro - Fiagro-Imobiliario",
                Some(Fii),
            ),
            (
                "ISHARES BOVACI",
                "ISHARES IBOVESPA CLASSE DE ÍNDICE - RESPONSABILIDADE LIMITADA",
                Some(Etf),
            ),
            (
                "IT NOW B5P2 F11",
                "IT NOW IMA-B5 P2 FUNDO DE INDICE RESPONSABILIDADE LIMITADA",
                Some(Etf),
            ),
            (
                "HASHDEX NCI CI",
                "HASHDEX NASDAQ CME CRYPTO INDEX FUNDO DE ÍNDICE",
                Some(Etf),
            ),
            ("PETR4", "", None),
        ];
        for (short, long, want) in cases {
            assert_eq!(classify(short, long), want, "{short}");
        }
    }

    #[test]
    fn reports_api_errors() {
        let body = serde_json::json!({
            "chart": {"result": null, "error": {"code": "Not Found", "description": "No data found, symbol may be delisted"}}
        });
        assert!(
            parse_chart(&body)
                .unwrap_err()
                .to_string()
                .contains("delisted")
        );
    }

    #[test]
    fn history_undoes_split_adjustment() {
        // 2026-03-02 and 2026-03-03 at 13:00 UTC (10:00 in São Paulo); 2:1 split on the 3rd.
        let body = serde_json::json!({
            "chart": {"result": [{
                "meta": {"gmtoffset": -10800},
                "timestamp": [1772456400, 1772542800, 1772629200],
                "events": {"splits": {"1772542800": {
                    "date": 1772542800, "numerator": 2.0, "denominator": 1.0, "splitRatio": "2:1"
                }}},
                "indicators": {"quote": [{"close": [15.5, 15.75, null]}]}
            }], "error": null}
        });
        let h = parse_history(&body).unwrap();
        let d = |day| NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
        assert_eq!(h, vec![(d(2), dec!(31.00)), (d(3), dec!(15.75))]);
    }
}
