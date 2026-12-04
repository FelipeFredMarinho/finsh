//! Delayed B3 quotes from Yahoo Finance's public chart endpoint (no API key).

use anyhow::{Context, Result, anyhow};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use serde_json::Value;
use ureq::Agent;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) finsh";

#[derive(Debug)]
pub struct Price {
    pub price: Decimal,
    pub prev_close: Option<Decimal>,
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
    Ok(Price { price, prev_close })
}

pub fn fetch(agent: &Agent, ticker: &str) -> Result<Price> {
    let url = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{ticker}.SA?range=1d&interval=1d"
    );
    let body: Value = agent
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => anyhow!("ticker not found on Yahoo"),
            other => anyhow!(other),
        })?
        .body_mut()
        .read_json()?;
    parse_chart(&body)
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
                "regularMarketPrice": 38.17, "chartPreviousClose": 37.9
            }}], "error": null}
        });
        let p = parse_chart(&body).unwrap();
        assert_eq!(p.price, dec!(38.17));
        assert_eq!(p.prev_close, Some(dec!(37.9)));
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
}
