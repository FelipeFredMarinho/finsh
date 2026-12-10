//! Declared proventos (dividends, JCP, FII rendimentos) from B3's listed-securities pages.
//!
//! These are the JSON endpoints behind B3's public website, without an API key. Companies
//! list their declared cash dividends per ISIN, so ON, PN and units are told apart with the
//! ticker → ISIN table from the company detail; funds list theirs per quota class, where the
//! traded quota is the one with "CTF" in its ISIN (the others are subscription receipts).

use anyhow::{Context, Result, anyhow};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use ureq::Agent;

use crate::domain::model::{AnnouncedProvento, DividendKind};
use crate::num::{parse_date, parse_decimal};

const BASE: &str = "https://sistemaswebb3-listados.b3.com.br";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) finsh";

/// Standard base64, which B3 uses to pass query parameters in the URL path.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn get(agent: &Agent, path: &str, params: Value) -> Result<Value> {
    let url = format!("{BASE}/{path}/{}", base64(params.to_string().as_bytes()));
    Ok(agent
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .call()?
        .body_mut()
        .read_json()?)
}

/// The four-character issuer code shared by a company's or fund's tickers (ITSA for ITSA4).
fn root(ticker: &str) -> String {
    ticker.chars().take(4).collect()
}

fn kind_of(label: &str) -> Option<DividendKind> {
    match label.trim().to_uppercase().as_str() {
        "DIVIDENDO" => Some(DividendKind::Dividend),
        "JRS CAP PROPRIO" | "JUROS SOBRE CAPITAL PROPRIO" => Some(DividendKind::Jcp),
        "RENDIMENTO" => Some(DividendKind::Rendimento),
        // Amortizations and capital returns aren't income.
        _ => None,
    }
}

fn date(v: &Value) -> Option<NaiveDate> {
    v.as_str().and_then(parse_date)
}

/// Cash events of one ISIN from a `cashDividends` list.
fn events(list: &Value, ticker: &str, isin: &dyn Fn(&str) -> bool) -> Vec<AnnouncedProvento> {
    let mut out: Vec<AnnouncedProvento> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["isinCode"].as_str().is_some_and(isin))
        .filter_map(|e| {
            Some(AnnouncedProvento {
                ticker: ticker.to_string(),
                kind: kind_of(e["label"].as_str()?)?,
                record_date: date(&e["lastDatePrior"])?,
                // B3 writes 31/12/9999 while the payment date isn't set.
                pay_date: date(&e["paymentDate"]).filter(|d| d.year() < 9999),
                rate: e["rate"]
                    .as_str()
                    .and_then(parse_decimal)
                    .filter(|r| *r > Decimal::ZERO)?,
                related_to: e["relatedTo"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (a.record_date, a.pay_date, a.kind, a.rate).cmp(&(
            b.record_date,
            b.pay_date,
            b.kind,
            b.rate,
        ))
    });
    out.dedup();
    out
}

/// A company's events for `ticker`, given its supplement (cash dividends per ISIN) and detail
/// (ticker → ISIN) responses.
pub fn parse_company(
    supplement: &Value,
    detail: &Value,
    ticker: &str,
) -> Result<Vec<AnnouncedProvento>> {
    let isin = detail["otherCodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["code"].as_str() == Some(ticker))
        .and_then(|c| c["isin"].as_str())
        .with_context(|| format!("B3 lists no ISIN for {ticker}"))?;
    let company = first(supplement);
    Ok(events(&company["cashDividends"], ticker, &|i| i == isin))
}

/// A fund's events for its traded quota.
pub fn parse_fund(body: &Value, ticker: &str) -> Vec<AnnouncedProvento> {
    let quota = |isin: &str| isin.get(6..9) == Some("CTF");
    events(&first(body)["cashDividends"], ticker, &quota)
}

/// B3 wraps some responses in a one-element array.
fn first(v: &Value) -> &Value {
    match v {
        Value::Array(items) => items.first().unwrap_or(&Value::Null),
        other => other,
    }
}

/// Declared proventos of `ticker`, from the fund or the company pages.
pub fn fetch(agent: &Agent, ticker: &str, fund: bool) -> Result<Vec<AnnouncedProvento>> {
    let root = root(ticker);
    if fund {
        let body = get(
            agent,
            "fundsProxy/fundsCall/GetListedSupplementFunds",
            json!({"cnpj": "0", "identifierFund": root, "typeFund": 7}),
        )?;
        return Ok(parse_fund(&body, ticker));
    }
    let supplement = get(
        agent,
        "listedCompaniesProxy/CompanyCall/GetListedSupplementCompany",
        json!({"issuingCompany": root, "language": "pt-br"}),
    )?;
    let cvm = first(&supplement)["codeCVM"]
        .as_str()
        .ok_or_else(|| anyhow!("B3 has no company {root}"))?
        .to_string();
    let detail = get(
        agent,
        "listedCompaniesProxy/CompanyCall/GetDetail",
        json!({"codeCVM": cvm, "language": "pt-br"}),
    )?;
    parse_company(&supplement, &detail, ticker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(
            base64(br#"{"issuingCompany":"ITSA","language":"pt-br"}"#),
            "eyJpc3N1aW5nQ29tcGFueSI6IklUU0EiLCJsYW5ndWFnZSI6InB0LWJyIn0="
        );
    }

    fn d(day: u32, month: u32, year: i32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn company_events_follow_the_tickers_isin() {
        // Trimmed from real responses for ITSA.
        let supplement = json!([{ "code": "ITSA", "codeCVM": "7617", "cashDividends": [
            {"label": "JRS CAP PROPRIO", "isinCode": "BRITSAACNPR7", "approvedOn": "09/02/2026",
             "lastDatePrior": "30/11/2026", "paymentDate": "04/01/2027",
             "rate": "0,02424250000", "relatedTo": "4º Trimestre/2026"},
            {"label": "JRS CAP PROPRIO", "isinCode": "BRITSAACNOR0", "approvedOn": "09/02/2026",
             "lastDatePrior": "30/11/2026", "paymentDate": "04/01/2027",
             "rate": "0,02424250000", "relatedTo": "4º Trimestre/2026"},
            {"label": "DIVIDENDO", "isinCode": "BRITSAACNPR7", "approvedOn": "01/12/2026",
             "lastDatePrior": "15/12/2026", "paymentDate": "31/12/9999",
             "rate": "0,50000000000", "relatedTo": ""},
            {"label": "AMORTIZACAO", "isinCode": "BRITSAACNPR7", "approvedOn": "01/12/2026",
             "lastDatePrior": "15/12/2026", "paymentDate": "20/12/2026",
             "rate": "1,00000000000", "relatedTo": ""}
        ]}]);
        let detail = json!({"otherCodes": [
            {"code": "ITSA3", "isin": "BRITSAACNOR0"},
            {"code": "ITSA4", "isin": "BRITSAACNPR7"}
        ]});
        let e = parse_company(&supplement, &detail, "ITSA4").unwrap();
        assert_eq!(e.len(), 2, "the ON line and the amortization are left out");
        assert_eq!(
            (e[0].kind, e[0].record_date, e[0].pay_date, e[0].rate),
            (
                DividendKind::Jcp,
                d(30, 11, 2026),
                Some(d(4, 1, 2027)),
                dec!(0.0242425)
            )
        );
        assert_eq!(
            (e[1].kind, e[1].pay_date),
            (DividendKind::Dividend, None),
            "payment date not set yet"
        );
        assert!(parse_company(&supplement, &detail, "ITSA11").is_err());
    }

    #[test]
    fn fund_events_are_the_traded_quotas() {
        let body = json!({"code": "HGLG", "cashDividends": [
            {"assetIssued": "BRHGLGCTF004", "paymentDate": "14/12/2026", "rate": "1,17000000000",
             "relatedTo": "Novembro/2026", "approvedOn": "30/11/2026", "isinCode": "BRHGLGCTF004",
             "label": "RENDIMENTO", "lastDatePrior": "30/11/2026"},
            {"assetIssued": "BRHGLGR26M17", "paymentDate": "14/12/2026", "rate": "1,17000000000",
             "relatedTo": "Novembro/2026", "approvedOn": "30/11/2026", "isinCode": "BRHGLGR26M17",
             "label": "RENDIMENTO", "lastDatePrior": "30/11/2026"}
        ]});
        let e = parse_fund(&body, "HGLG11");
        assert_eq!(e.len(), 1, "receipt quotas are left out");
        assert_eq!(
            (
                e[0].ticker.as_str(),
                e[0].kind,
                e[0].rate,
                e[0].related_to.as_str()
            ),
            (
                "HGLG11",
                DividendKind::Rendimento,
                dec!(1.17),
                "Novembro/2026"
            )
        );
    }

    /// Hits B3. Run with `cargo test -- --ignored live_b3`.
    #[test]
    #[ignore]
    fn live_b3_proventos() {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .build()
            .into();
        let itsa = fetch(&agent, "ITSA4", false).unwrap();
        assert!(!itsa.is_empty(), "Itaúsa always has JCP declared");
        let hglg = fetch(&agent, "HGLG11", true).unwrap();
        assert!(hglg.iter().all(|e| e.kind == DividendKind::Rendimento));
        println!("{itsa:#?}\n{hglg:#?}");
    }
}
