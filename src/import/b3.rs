//! Parser for the exports of B3's investor area (Área do Investidor → Extratos):
//! - "Negociação": every buy/sell executed on the exchange.
//! - "Movimentação": custody events — dividends, JCP, FII income, splits, bonus shares,
//!   subscriptions and fraction sales. Ticker changes and mergers can't be imported: B3 only
//!   lists the new ticker, so they are reported for the user to add as a Ticker change.
//!
//! Columns are matched by header name (accent/case-insensitive), not position.

use std::collections::{BTreeMap, HashMap, HashSet};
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

/// A listed B3 code: a four-character root that starts with a letter and may contain digits
/// (PETR, HGLG, B3SA, B5P2), then one or two digits (PETR4, HGLG11, AAPL34, B3SA3).
fn is_b3_ticker(t: &str) -> bool {
    let b = t.as_bytes();
    (5..=6).contains(&b.len())
        && b[0].is_ascii_uppercase()
        && b[1..4]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && b[4..].iter().all(u8::is_ascii_digit)
}

/// The traded ticker behind a subscription right or receipt code: rights 1/2/12 and receipts
/// 9/10/13/14/15 belong to the ON (3), PN (4) and unit/FII (11) lines.
fn main_ticker(t: &str) -> String {
    let (root, suffix) = t.split_at(4.min(t.len()));
    let main = match suffix {
        "1" | "9" => "3",
        "2" | "10" => "4",
        "12" | "13" | "14" | "15" => "11",
        other => other,
    };
    format!("{root}{main}")
}

/// A fraction-auction payment for a fraction sold in an earlier file: committing the import
/// sets the price of that sale.
#[derive(Debug, Clone, PartialEq)]
pub struct FractionAuction {
    pub ticker: String,
    pub quantity: Decimal,
    pub price: Decimal,
    pub date: NaiveDate,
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
    pub auctions: Vec<FractionAuction>,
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
            let events: Vec<Event> = rows.map(|r| Event::read(r, &cols)).collect();
            let links = Links::scan(&events);
            for (i, e) in events.iter().enumerate() {
                parse_event(i, e, &links, &mut hasher, &mut out);
            }
            out.auctions = links.unmatched_auctions(&events);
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
        from_ticker: None,
    });
}

/// One Movimentação row, read once.
struct Event {
    /// As B3 wrote it, for messages.
    name: String,
    /// Normalized for matching.
    kind: String,
    credit: bool,
    ticker: String,
    date: Option<NaiveDate>,
    quantity: Option<Decimal>,
    price: Option<Decimal>,
    value: Option<Decimal>,
    broker: String,
}

impl Event {
    fn read(row: &[Cell], cols: &Columns) -> Event {
        let name = cols.get(row, "movimentacao").text();
        let product = cols.get(row, "produto").text();
        Event {
            kind: norm(&name),
            name,
            credit: norm(&cols.get(row, "entrada/saida").text()).starts_with("credito"),
            ticker: normalize_ticker(product.split(" - ").next().unwrap_or_default()),
            date: cols.get(row, "data").date(),
            quantity: cols.get(row, "quantidade").decimal(),
            price: cols.get(row, "preco unitario").decimal(),
            value: cols.get(row, "valor da operacao").decimal(),
            broker: cols.get(row, "instituicao").text(),
        }
    }

    fn is(&self, kind: &str) -> bool {
        self.kind == kind
    }

    fn describe(&self) -> String {
        format!(
            "{} {} on {}",
            self.quantity.map_or("?".into(), crate::num::fmt_qty),
            self.ticker,
            self.date.map_or("?".into(), crate::num::fmt_date),
        )
    }
}

/// Rows that complete each other within one file (B3 lists newest first, so a fraction's
/// auction payment comes before the fraction itself).
#[derive(Default)]
struct Links {
    /// Fraction-sale row → price from its auction payment.
    fraction_price: HashMap<usize, Decimal>,
    /// Auction rows already used to price a fraction sale in this file.
    used_auctions: HashSet<usize>,
    /// Subscription-receipt row → price from the exercised-rights row, when B3 included it.
    receipt_price: HashMap<usize, Decimal>,
    /// Tickers (roots) with subscription receipts in this file.
    subscribed_roots: HashSet<String>,
}

impl Links {
    fn scan(events: &[Event]) -> Links {
        let mut links = Links::default();
        let root = |t: &str| t.chars().take(4).collect::<String>();
        for (i, e) in events.iter().enumerate() {
            if e.is("fracao em ativos") && !e.credit {
                let auction = events.iter().enumerate().find(|(j, a)| {
                    a.is("leilao de fracao")
                        && !links.used_auctions.contains(j)
                        && main_ticker(&a.ticker) == main_ticker(&e.ticker)
                        && a.quantity == e.quantity
                        && a.date >= e.date
                        && a.price.is_some()
                });
                if let Some((j, a)) = auction {
                    links.used_auctions.insert(j);
                    links.fraction_price.insert(i, a.price.unwrap_or_default());
                }
            }
            if e.is("recibo de subscricao") && e.credit {
                links.subscribed_roots.insert(root(&e.ticker));
                let exercised = events.iter().find(|x| {
                    x.is("direitos de subscricao - exercido")
                        && root(&x.ticker) == root(&e.ticker)
                        && x.quantity == e.quantity
                        && x.date <= e.date
                        && x.price.is_some_and(|p| !p.is_zero())
                });
                if let Some(x) = exercised {
                    links.receipt_price.insert(i, x.price.unwrap_or_default());
                }
            }
        }
        links
    }

    fn unmatched_auctions(&self, events: &[Event]) -> Vec<FractionAuction> {
        events
            .iter()
            .enumerate()
            .filter(|(j, a)| a.is("leilao de fracao") && !self.used_auctions.contains(j))
            .filter_map(|(_, a)| {
                Some(FractionAuction {
                    ticker: main_ticker(&a.ticker),
                    quantity: a.quantity?,
                    price: a.price?,
                    date: a.date?,
                })
            })
            .collect()
    }
}

fn parse_event(i: usize, e: &Event, links: &Links, hasher: &mut Hasher, out: &mut Parsed) {
    enum Target {
        Div(DividendKind),
        Tx(TxKind),
        Subscription,
        Fraction,
    }
    let target = match e.kind.as_str() {
        "dividendo" => Target::Div(DividendKind::Dividend),
        "juros sobre capital proprio" => Target::Div(DividendKind::Jcp),
        "rendimento" => Target::Div(DividendKind::Rendimento),
        "reembolso" => Target::Div(DividendKind::Reembolso),
        // B3 has used both names for a stock split.
        "desdobramento" | "desdobro" => Target::Tx(TxKind::Split),
        "bonificacao em ativos" => Target::Tx(TxKind::Bonus),
        "recibo de subscricao" if e.credit => Target::Subscription,
        "recibo de subscricao" => {
            return out.skip("subscription receipts moving (counted when first credited)");
        }
        "fracao em ativos" if !e.credit => Target::Fraction,
        "leilao de fracao" => {
            return out.skip("fraction auction payments (they price the fraction sales)");
        }
        "direito de subscricao"
        | "direitos de subscricao - exercido"
        | "direitos de subscricao - nao exercido"
        | "direito sobras de subscricao"
        | "direito sobras de subscricao - nao exercido"
        | "solicitacao de subscricao"
        | "cessao de direitos"
        | "cessao de direitos - solicitada" => {
            return out.skip("subscription rights (subscribed shares come from the receipts)");
        }
        "atualizacao"
            if links
                .subscribed_roots
                .contains(&e.ticker.chars().take(4).collect::<String>()) =>
        {
            return out.skip("Atualização of subscribed shares (counted from the receipts)");
        }
        "atualizacao" => {
            return out.skip(format!(
                "Atualização: {} — usually a position update; if it is a new code for shares \
                 held under another ticker, add a Ticker change",
                e.describe()
            ));
        }
        "incorporacao" => {
            return out.skip(format!(
                "Incorporação: {} — add a Ticker change from the incorporated ticker",
                e.describe()
            ));
        }
        "resgate" => {
            return out.skip(format!(
                "Resgate: {} — if the fund merged into another, add a Ticker change",
                e.describe()
            ));
        }
        "transferencia - liquidacao" | "compra" | "venda" => {
            return out.skip(
                "trade settlements and lending moves (import the Negociação export for trades)",
            );
        }
        "transferencia" => return out.skip("custody transfers between brokers"),
        "emprestimo" => return out.skip("securities lending (aluguel) — not tracked"),
        "dividendo - transferido" | "juros sobre capital proprio - transferido" => {
            return out.skip("proventos moved between brokers");
        }
        _ => return out.skip(format!("unsupported event: {}", e.name)),
    };
    if matches!(target, Target::Div(_) | Target::Tx(_)) && !e.credit {
        return out.skip(format!("debit entries for {}", e.name));
    }

    // Receipts and fractions trade under temporary codes (HGLG14, IRIM15); they and the
    // proventos paid on them belong to the main ticker.
    let ticker = match target {
        Target::Subscription | Target::Fraction | Target::Div(_) => main_ticker(&e.ticker),
        Target::Tx(_) => e.ticker.clone(),
    };
    if !is_b3_ticker(&ticker) {
        return out.skip("not a listed B3 ticker (fixed income, Tesouro, …)");
    }
    let Some(date) = e.date else {
        return out.skip("missing date");
    };
    let broker = e.broker.clone();

    let (kind, price, note) = match target {
        Target::Div(kind) => {
            let Some(value) = e.value else {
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
            return;
        }
        Target::Tx(kind) => (
            kind,
            e.price.unwrap_or_default(),
            format!("B3 import: {}", e.name),
        ),
        Target::Subscription => match links.receipt_price.get(&i) {
            Some(p) => (TxKind::Buy, *p, "B3 import: subscription".to_string()),
            None => (
                TxKind::Buy,
                Decimal::ZERO,
                "B3 import: subscription — B3 doesn't export the price paid; edit it".to_string(),
            ),
        },
        Target::Fraction => match links.fraction_price.get(&i) {
            Some(p) => (TxKind::Sell, *p, FRACTION_NOTE.to_string()),
            None => (
                TxKind::Sell,
                Decimal::ZERO,
                format!("{FRACTION_NOTE} — priced when the auction payment is imported"),
            ),
        },
    };
    let Some(quantity) = e.quantity else {
        return out.skip("missing quantity");
    };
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
        note,
        import_hash: Some(hash),
        from_ticker: None,
    });
}

/// Note on fraction sales, which a later auction payment can price.
pub const FRACTION_NOTE: &str = "B3 import: fraction sold at auction";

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
        // Roots may contain digits.
        assert!(is_b3_ticker("B3SA3"));
        assert!(is_b3_ticker("B5P211"));
        assert!(!is_b3_ticker("3SA34"));
        assert!(!is_b3_ticker("B3SA"));
        assert_eq!(normalize_ticker("B3SA3F"), "B3SA3");
    }

    #[test]
    fn subscription_and_receipt_codes_map_to_the_traded_ticker() {
        assert_eq!(main_ticker("ITSA10"), "ITSA4");
        assert_eq!(main_ticker("ITSA9"), "ITSA3");
        assert_eq!(main_ticker("HGLG13"), "HGLG11");
        assert_eq!(main_ticker("IRIM15"), "IRIM11");
        assert_eq!(main_ticker("PETR4"), "PETR4");
    }

    /// A Movimentação sheet from (in/out, date, event, product, qty, price, value) rows.
    fn movimentacao(rows: &[[&str; 7]]) -> Sheet {
        let header = [
            "Entrada/Saída",
            "Data",
            "Movimentação",
            "Produto",
            "Instituição",
            "Quantidade",
            "Preço unitário",
            "Valor da Operação",
        ];
        let text = |s: &str| {
            if s.is_empty() {
                Cell::Empty
            } else {
                Cell::Text(s.to_string())
            }
        };
        let mut sheet = vec![header.iter().map(|h| text(h)).collect::<Vec<_>>()];
        for [io, date, event, product, qty, price, value] in rows {
            sheet.push(
                [io, date, event, product, &"XP", qty, price, value]
                    .iter()
                    .map(|s| text(s))
                    .collect(),
            );
        }
        sheet
    }

    #[test]
    fn subscriptions_fractions_and_ticker_changes() {
        let sheet = movimentacao(&[
            [
                "Credito",
                "14/01/2026",
                "Leilão de Fração",
                "IRIM15 - IRIDIUM",
                "0,31",
                "67,979",
                "21,27",
            ],
            [
                "Credito",
                "22/12/2025",
                "Reembolso",
                "SLCE3 - SLC AGRICOLA",
                "0",
                "-",
                "86,05",
            ],
            [
                "Credito",
                "14/07/2023",
                "Rendimento",
                "HGLG14 - CSHG LOG",
                "6",
                "1,10",
                "6,60",
            ],
            [
                "Credito",
                "08/01/2025",
                "Juros Sobre Capital Próprio",
                "B3SA3 - B3 S.A.",
                "12",
                "0,064",
                "0,65",
            ],
            [
                "Credito",
                "05/02/2024",
                "Leilão de Fração",
                "ITSA4 - ITAUSA S/A",
                "0,5",
                "10,031",
                "5,01",
            ],
            [
                "Debito",
                "02/01/2024",
                "Fração em Ativos",
                "ITSA4 - ITAUSA S/A",
                "0,5",
                "-",
                "-",
            ],
            [
                "Credito",
                "24/11/2023",
                "Atualização",
                "ITSA4 - ITAUSA S/A",
                "2",
                "-",
                "-",
            ],
            [
                "Credito",
                "02/10/2023",
                "Recibo de Subscrição",
                "ITSA10 - ITAUSA S/A",
                "2",
                "-",
                "-",
            ],
            [
                "Debito",
                "29/09/2023",
                "Direitos de Subscrição - Exercido",
                "ITSA2 - ITAUSA S/A",
                "2",
                "9,5",
                "19",
            ],
            [
                "Credito",
                "16/06/2023",
                "Recibo de Subscrição",
                "HGLG14 - CSHG LOG",
                "6",
                "-",
                "-",
            ],
            [
                "Debito",
                "16/06/2023",
                "Recibo de Subscrição",
                "HGLG14 - CSHG LOG",
                "6",
                "-",
                "-",
            ],
            [
                "Credito",
                "10/02/2023",
                "Atualização",
                "WIZC3 - WIZ SOLUCOES",
                "120",
                "-",
                "-",
            ],
            [
                "Credito",
                "27/12/2022",
                "Incorporação",
                "RDOR3 - REDE DOR",
                "3,06",
                "-",
                "-",
            ],
            [
                "Credito",
                "26/01/2021",
                "Transferência - Liquidação",
                "B3SA3 - B3 S.A.",
                "4",
                "58,53",
                "234,12",
            ],
        ]);
        let p = parse(&sheet).unwrap();
        let txs: Vec<_> = p
            .transactions
            .iter()
            .map(|t| (t.ticker.as_str(), t.kind, t.quantity, t.price))
            .collect();
        assert_eq!(
            txs,
            [
                ("ITSA4", TxKind::Sell, dec!(0.5), dec!(10.031)), // priced by its auction
                ("ITSA4", TxKind::Buy, dec!(2), dec!(9.5)),       // priced by the exercised rights
                ("HGLG11", TxKind::Buy, dec!(6), dec!(0)),        // B3 gave no price
            ]
        );
        assert!(p.transactions[2].note.contains("edit it"));

        let divs: Vec<_> = p
            .dividends
            .iter()
            .map(|d| (d.ticker.as_str(), d.kind, d.gross))
            .collect();
        assert_eq!(
            divs,
            [
                ("SLCE3", DividendKind::Reembolso, dec!(86.05)),
                ("HGLG11", DividendKind::Rendimento, dec!(6.60)), // paid on receipts
                ("B3SA3", DividendKind::Jcp, dec!(0.65)),
            ]
        );

        assert_eq!(
            p.auctions,
            [FractionAuction {
                ticker: "IRIM11".into(),
                quantity: dec!(0.31),
                price: dec!(67.979),
                date: NaiveDate::from_ymd_opt(2026, 1, 14).unwrap(),
            }],
            "an auction for a fraction sold in an earlier file is kept to price it"
        );

        let skipped = |needle: &str| p.skipped.keys().any(|k| k.contains(needle));
        assert!(skipped("Atualização of subscribed shares"));
        assert!(skipped("Atualização: 120 WIZC3 on 10/02/2023"));
        assert!(skipped(
            "Incorporação: 3,06 RDOR3 on 27/12/2022 — add a Ticker change"
        ));
        assert!(skipped("subscription receipts moving"));
    }
}
