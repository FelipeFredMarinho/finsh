//! Parser for the exports of B3's investor area (Área do Investidor → Extratos):
//! - "Negociação": every buy/sell executed on the exchange.
//! - "Movimentação": custody events — dividends, JCP, FII income, splits, bonus shares.
//!
//! Columns are matched by header name (accent/case-insensitive), not position.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use calamine::{Data, DataType, Reader, open_workbook_auto};
use chrono::{Days, NaiveDate};
use rust_decimal::Decimal;

use crate::domain::model::{Dividend, DividendKind, Transaction, TxKind, normalize_ticker};
use crate::num::{parse_date, parse_decimal};

#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    Number(f64),
    Date(NaiveDate),
}

impl Cell {
    fn text(&self) -> String {
        match self {
            Cell::Empty => String::new(),
            Cell::Text(s) => s.trim().to_string(),
            Cell::Number(n) => n.to_string(),
            Cell::Date(d) => d.format("%d/%m/%Y").to_string(),
        }
    }

    fn decimal(&self) -> Option<Decimal> {
        match self {
            // `{}` on f64 prints the shortest round-trip form, so 30.2 stays 30.2.
            Cell::Number(n) => Decimal::from_str(&n.to_string()).ok(),
            Cell::Text(s) => parse_decimal(s),
            _ => None,
        }
    }

    fn date(&self) -> Option<NaiveDate> {
        match self {
            Cell::Date(d) => Some(*d),
            Cell::Text(s) => parse_date(s),
            // Excel serial date.
            Cell::Number(n) if *n > 1.0 => {
                NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_days(Days::new(*n as u64))
            }
            _ => None,
        }
    }
}

pub type Sheet = Vec<Vec<Cell>>;

fn decode(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        // Older exports are Latin-1; every byte maps to the same code point.
        Err(e) => e.into_bytes().iter().map(|&b| b as char).collect(),
    }
}

fn read_csv(path: &Path) -> Result<Sheet> {
    let text = decode(std::fs::read(path).with_context(|| format!("reading {}", path.display()))?);
    let first = text.lines().next().unwrap_or_default();
    let delim = if first.matches(';').count() > first.matches(',').count() {
        b';'
    } else {
        b','
    };
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut sheet = Vec::new();
    for rec in rdr.records() {
        let rec = rec?;
        sheet.push(
            rec.iter()
                .map(|f| {
                    if f.trim().is_empty() {
                        Cell::Empty
                    } else {
                        Cell::Text(f.to_string())
                    }
                })
                .collect(),
        );
    }
    Ok(sheet)
}

fn read_spreadsheet(path: &Path) -> Result<Sheet> {
    let mut wb = open_workbook_auto(path).with_context(|| format!("opening {}", path.display()))?;
    let range = wb
        .worksheet_range_at(0)
        .context("the file has no sheets")??;
    Ok(range
        .rows()
        .map(|row| {
            row.iter()
                .map(|c| match c {
                    Data::Empty => Cell::Empty,
                    Data::String(s) if s.trim().is_empty() => Cell::Empty,
                    Data::String(s) | Data::DateTimeIso(s) => Cell::Text(s.clone()),
                    Data::Int(i) => Cell::Number(*i as f64),
                    Data::Float(f) => Cell::Number(*f),
                    Data::DateTime(_) => c.as_date().map(Cell::Date).unwrap_or(Cell::Empty),
                    other => Cell::Text(other.to_string()),
                })
                .collect()
        })
        .collect())
}

pub fn read_file(path: &Path) -> Result<Sheet> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "csv" | "txt" => read_csv(path),
        "xlsx" | "xlsm" | "xls" | "ods" => read_spreadsheet(path),
        _ => bail!("unsupported file type .{ext}: use the .xlsx or .csv export"),
    }
}

/// Lowercase, accents removed, whitespace collapsed: "Código de Negociação" → "codigo de negociacao".
fn norm(s: &str) -> String {
    let folded: String = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A listed B3 code: four letters and one or two digits (PETR4, HGLG11, AAPL34).
fn is_b3_ticker(t: &str) -> bool {
    let letters = t.chars().take_while(|c| c.is_ascii_uppercase()).count();
    let digits = &t[letters.min(t.len())..];
    letters == 4 && (1..=2).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Negociacao,
    Movimentacao,
}

impl ExportKind {
    pub fn label(self) -> &'static str {
        match self {
            ExportKind::Negociacao => "B3 Negociação (trades)",
            ExportKind::Movimentacao => "B3 Movimentação (proventos & events)",
        }
    }
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub kind: Option<ExportKind>,
    pub transactions: Vec<Transaction>,
    pub dividends: Vec<Dividend>,
    /// Reason → number of rows skipped for it.
    pub skipped: BTreeMap<String, usize>,
}

impl Parsed {
    fn skip(&mut self, reason: impl Into<String>) {
        *self.skipped.entry(reason.into()).or_default() += 1;
    }
}

struct Columns(HashMap<String, usize>);

impl Columns {
    fn get<'a>(&self, row: &'a [Cell], name: &str) -> &'a Cell {
        self.0
            .get(name)
            .and_then(|&i| row.get(i))
            .unwrap_or(&Cell::Empty)
    }
}

/// Builds the import hash. Identical rows inside one file are legitimate (two equal orders on
/// the same day), so an occurrence counter keeps them distinct while staying stable across re-imports.
struct Hasher(HashMap<String, usize>);

impl Hasher {
    fn key(&mut self, base: String) -> String {
        let n = self.0.entry(base.clone()).or_default();
        *n += 1;
        format!("{base}|{n}")
    }
}

pub fn parse(sheet: &Sheet) -> Result<Parsed> {
    let (header_idx, kind) = sheet
        .iter()
        .take(15)
        .enumerate()
        .find_map(|(i, row)| {
            let names: Vec<String> = row.iter().map(|c| norm(&c.text())).collect();
            let has = |n: &str| names.iter().any(|h| h == n);
            if has("codigo de negociacao") && has("tipo de movimentacao") {
                Some((i, ExportKind::Negociacao))
            } else if has("movimentacao") && has("produto") {
                Some((i, ExportKind::Movimentacao))
            } else {
                None
            }
        })
        .context("not a recognized B3 export: expected the Negociação or Movimentação extract")?;

    let cols = Columns(
        sheet[header_idx]
            .iter()
            .enumerate()
            .map(|(i, c)| (norm(&c.text()), i))
            .collect(),
    );
    let rows = sheet[header_idx + 1..]
        .iter()
        .filter(|r| r.iter().any(|c| *c != Cell::Empty));

    let mut out = Parsed {
        kind: Some(kind),
        ..Default::default()
    };
    let mut hasher = Hasher(HashMap::new());
    match kind {
        ExportKind::Negociacao => {
            for row in rows {
                parse_trade(row, &cols, &mut hasher, &mut out);
            }
        }
        ExportKind::Movimentacao => {
            for row in rows {
                parse_event(row, &cols, &mut hasher, &mut out);
            }
        }
    }
    Ok(out)
}

fn parse_trade(row: &[Cell], cols: &Columns, hasher: &mut Hasher, out: &mut Parsed) {
    let market = norm(&cols.get(row, "mercado").text());
    if ["opcao", "termo", "futuro"]
        .iter()
        .any(|m| market.contains(m))
    {
        return out.skip("options/forward/futures trades are not supported");
    }
    let kind = match norm(&cols.get(row, "tipo de movimentacao").text()).as_str() {
        "compra" => TxKind::Buy,
        "venda" => TxKind::Sell,
        _ => return out.skip("unknown trade type"),
    };
    let ticker = normalize_ticker(&cols.get(row, "codigo de negociacao").text());
    if !is_b3_ticker(&ticker) {
        return out.skip("not a listed B3 ticker");
    }
    let (Some(date), Some(quantity), Some(price)) = (
        cols.get(row, "data do negocio").date(),
        cols.get(row, "quantidade").decimal(),
        cols.get(row, "preco").decimal(),
    ) else {
        return out.skip("missing date, quantity or price");
    };
    let broker = cols.get(row, "instituicao").text();
    let hash = hasher.key(format!(
        "neg|{date}|{}|{ticker}|{quantity}|{price}|{broker}",
        kind.as_str()
    ));
    out.transactions.push(Transaction {
        id: 0,
        ticker,
        date,
        kind,
        quantity,
        price,
        fees: Decimal::ZERO,
        broker,
        note: "B3 import".into(),
        import_hash: Some(hash),
    });
}

fn parse_event(row: &[Cell], cols: &Columns, hasher: &mut Hasher, out: &mut Parsed) {
    let event_raw = cols.get(row, "movimentacao").text();
    let event = norm(&event_raw);
    let credit = norm(&cols.get(row, "entrada/saida").text()).starts_with("credito");

    enum Target {
        Div(DividendKind),
        Tx(TxKind),
    }
    let target = match event.as_str() {
        "dividendo" => Target::Div(DividendKind::Dividend),
        "juros sobre capital proprio" => Target::Div(DividendKind::Jcp),
        "rendimento" => Target::Div(DividendKind::Rendimento),
        // B3 has used both names for a stock split.
        "desdobramento" | "desdobro" => Target::Tx(TxKind::Split),
        "bonificacao em ativos" => Target::Tx(TxKind::Bonus),
        "transferencia - liquidacao" | "compra" | "venda" => {
            return out.skip("trade settlements (import the Negociação export instead)");
        }
        _ => return out.skip(format!("unsupported event: {event_raw}")),
    };
    if !credit {
        return out.skip(format!("debit entries for {event_raw}"));
    }

    let product = cols.get(row, "produto").text();
    let ticker = normalize_ticker(product.split(" - ").next().unwrap_or_default());
    if !is_b3_ticker(&ticker) {
        return out.skip("not a listed B3 ticker (fixed income, Tesouro, …)");
    }
    let Some(date) = cols.get(row, "data").date() else {
        return out.skip("missing date");
    };
    let broker = cols.get(row, "instituicao").text();

    match target {
        Target::Div(kind) => {
            let Some(value) = cols.get(row, "valor da operacao").decimal() else {
                return out.skip("missing value");
            };
            let hash = hasher.key(format!(
                "mov|{date}|{}|{ticker}|{value}|{broker}",
                kind.as_str()
            ));
            out.dividends.push(Dividend {
                id: 0,
                ticker,
                pay_date: date,
                kind,
                gross: value,
                tax: Decimal::ZERO,
                import_hash: Some(hash),
            });
        }
        Target::Tx(kind) => {
            let Some(quantity) = cols.get(row, "quantidade").decimal() else {
                return out.skip("missing quantity");
            };
            let price = cols
                .get(row, "preco unitario")
                .decimal()
                .unwrap_or_default();
            let hash = hasher.key(format!(
                "mov|{date}|{}|{ticker}|{quantity}|{broker}",
                kind.as_str()
            ));
            out.transactions.push(Transaction {
                id: 0,
                ticker,
                date,
                kind,
                quantity,
                price,
                fees: Decimal::ZERO,
                broker,
                note: format!("B3 import: {event_raw}"),
                import_hash: Some(hash),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn fixture(name: &str) -> Sheet {
        read_file(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn parses_negociacao() {
        let p = parse(&fixture("negociacao.csv")).unwrap();
        assert_eq!(p.kind, Some(ExportKind::Negociacao));
        assert_eq!(p.transactions.len(), 4);

        let t = &p.transactions[0];
        assert_eq!((t.ticker.as_str(), t.kind), ("PETR4", TxKind::Buy));
        assert_eq!(t.quantity, dec!(100));
        assert_eq!(t.price, dec!(1234.56));
        assert_eq!(t.date, NaiveDate::from_ymd_opt(2026, 3, 9).unwrap());

        // Fractional market code PETR4F is folded into PETR4.
        assert_eq!(p.transactions[1].ticker, "PETR4");
        assert_eq!(p.transactions[3].kind, TxKind::Sell);

        // Two identical orders on the same day stay distinct.
        assert_ne!(p.transactions[1].import_hash, p.transactions[2].import_hash);
        assert_eq!(p.skipped.values().sum::<usize>(), 1);
    }

    #[test]
    fn parses_movimentacao() {
        let p = parse(&fixture("movimentacao.csv")).unwrap();
        assert_eq!(p.kind, Some(ExportKind::Movimentacao));

        let kinds: Vec<_> = p
            .dividends
            .iter()
            .map(|d| (d.ticker.as_str(), d.kind, d.gross))
            .collect();
        assert_eq!(
            kinds,
            [
                ("PETR4", DividendKind::Dividend, dec!(45.10)),
                ("ITSA4", DividendKind::Jcp, dec!(12.75)),
                ("HGLG11", DividendKind::Rendimento, dec!(11)),
            ]
        );
        let events: Vec<_> = p
            .transactions
            .iter()
            .map(|t| (t.ticker.as_str(), t.kind, t.quantity))
            .collect();
        assert_eq!(
            events,
            [
                ("MGLU3", TxKind::Split, dec!(300)),
                ("ITSA4", TxKind::Bonus, dec!(5)),
                ("MGLU3", TxKind::Split, dec!(9)),
            ]
        );

        // Settlement, CDB and an unknown event are skipped with reasons.
        assert_eq!(p.skipped.values().sum::<usize>(), 3);
    }

    #[test]
    fn rejects_unknown_files() {
        let sheet = vec![vec![Cell::Text("foo".into()), Cell::Text("bar".into())]];
        assert!(parse(&sheet).is_err());
    }

    #[test]
    fn ticker_shapes() {
        assert!(is_b3_ticker("PETR4"));
        assert!(is_b3_ticker("HGLG11"));
        assert!(!is_b3_ticker("CDB123456"));
        assert!(!is_b3_ticker("TESOURO"));
    }
}
