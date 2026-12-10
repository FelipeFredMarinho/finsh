use chrono::NaiveDate;
use rust_decimal::Decimal;

/// Declares a C-like enum that round-trips to a stable DB string and has a display label.
macro_rules! str_enum {
    ($name:ident { $($var:ident => $s:literal, $label:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name { $($var),+ }

        impl $name {
            #[allow(dead_code)] // not every enum is offered as a choice
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $s),+ }
            }

            pub fn label(self) -> &'static str {
                match self { $($name::$var => $label),+ }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some($name::$var),)+ _ => None }
            }
        }
    };
}

str_enum!(AssetClass {
    Stock => "STOCK", "Stock",
    Fii => "FII", "FII",
    Etf => "ETF", "ETF",
    Bdr => "BDR", "BDR",
});

str_enum!(ClassSource {
    Guess => "GUESS", "guessed from the ticker",
    Detected => "DETECTED", "from the B3 listing",
    User => "USER", "set by you",
});

str_enum!(TxKind {
    Buy => "BUY", "Buy",
    Sell => "SELL", "Sell",
    Split => "SPLIT", "Split",
    Grouping => "GROUPING", "Reverse split",
    Bonus => "BONUS", "Bonus shares",
    Conversion => "CONVERSION", "Ticker change",
});

str_enum!(DividendKind {
    Dividend => "DIVIDEND", "Dividend",
    Jcp => "JCP", "JCP",
    Rendimento => "RENDIMENTO", "Rendimento",
    // Proventos on lent shares, paid back by the borrower.
    Reembolso => "REEMBOLSO", "Reembolso",
});

str_enum!(FiProduct {
    Cdb => "CDB", "CDB",
    Lci => "LCI", "LCI",
    Lca => "LCA", "LCA",
    Tesouro => "TESOURO", "Tesouro",
    Debenture => "DEBENTURE", "Debenture",
    Other => "OTHER", "Other",
});

str_enum!(Indexer {
    Pre => "PRE", "Prefixed",
    Cdi => "CDI", "% of CDI",
    Ipca => "IPCA", "IPCA +",
});

impl AssetClass {
    /// Best-effort guess from a B3 ticker: most ending in 11 are FIIs (but ETFs and units such
    /// as TAEE11 share the suffix), 32-35 are BDRs. The quote refresh corrects it from B3's
    /// listing, and the user can override it.
    pub fn guess(ticker: &str) -> AssetClass {
        let digits: String = ticker
            .chars()
            .skip_while(|c| c.is_ascii_alphabetic())
            .collect();
        match digits.as_str() {
            "11" => AssetClass::Fii,
            "32" | "33" | "34" | "35" => AssetClass::Bdr,
            _ => AssetClass::Stock,
        }
    }
}

impl Indexer {
    pub fn rate_hint(self) -> &'static str {
        match self {
            Indexer::Pre => "% p.a., e.g. 12,5",
            Indexer::Cdi => "% of CDI, e.g. 110",
            Indexer::Ipca => "spread % p.a. over IPCA, e.g. 6,2",
        }
    }
}

/// Uppercases and folds the fractional-market code into the round-lot one (`petr4f` → `PETR4`).
pub fn normalize_ticker(raw: &str) -> String {
    let t = raw.trim().to_uppercase();
    let bytes = t.as_bytes();
    if bytes.len() > 4 && bytes.ends_with(b"F") && bytes[bytes.len() - 2].is_ascii_digit() {
        t[..t.len() - 1].to_string()
    } else {
        t
    }
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub id: i64,
    pub ticker: String,
    pub name: String,
    pub class: AssetClass,
    pub class_source: ClassSource,
}

/// A buy/sell or a corporate event.
///
/// Semantics of `quantity`/`price` by kind:
/// - Buy/Sell: shares traded at `price`, plus `fees`.
/// - Split: `quantity` new shares received at no cost (e.g. 100 shares, 1:2 split → 100).
/// - Grouping: `quantity` shares removed, total cost unchanged.
/// - Bonus: `quantity` shares received, each with cost basis `price`.
/// - Conversion (ticker change, merger, incorporation): `quantity` shares of `ticker` received
///   for the whole position in `from_ticker`, whose cost basis carries over.
#[derive(Debug, Clone)]
pub struct Transaction {
    pub id: i64,
    pub ticker: String,
    pub date: NaiveDate,
    pub kind: TxKind,
    pub quantity: Decimal,
    pub price: Decimal,
    pub fees: Decimal,
    pub broker: String,
    pub note: String,
    pub import_hash: Option<String>,
    pub from_ticker: Option<String>,
}

/// A provento a company or fund has declared, per share of `ticker`. Whoever holds shares at
/// the end of `record_date` (data com) is paid on `pay_date`, which may not be set yet.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnouncedProvento {
    pub ticker: String,
    pub kind: DividendKind,
    pub record_date: NaiveDate,
    pub pay_date: Option<NaiveDate>,
    pub rate: Decimal,
    /// Period it refers to, as B3 writes it ("Novembro/2026", "4º Trimestre/2026").
    pub related_to: String,
}

#[derive(Debug, Clone)]
pub struct Dividend {
    pub id: i64,
    pub ticker: String,
    pub pay_date: NaiveDate,
    pub kind: DividendKind,
    pub gross: Decimal,
    pub tax: Decimal,
    pub import_hash: Option<String>,
}

impl Dividend {
    pub fn net(&self) -> Decimal {
        self.gross - self.tax
    }
}

#[derive(Debug, Clone)]
pub struct FixedIncome {
    pub id: i64,
    pub name: String,
    pub issuer: String,
    pub product: FiProduct,
    pub indexer: Indexer,
    /// Meaning depends on `indexer`, always in percent (see `Indexer::rate_hint`).
    pub rate: Decimal,
    pub principal: Decimal,
    pub start_date: NaiveDate,
    pub maturity_date: NaiveDate,
    pub broker: String,
    pub tax_exempt: bool,
    pub manual_value: Option<Decimal>,
    pub redeemed_on: Option<NaiveDate>,
    pub redeemed_value: Option<Decimal>,
}

#[derive(Debug, Clone)]
pub struct Quote {
    pub ticker: String,
    pub price: Decimal,
    pub prev_close: Option<Decimal>,
    pub fetched_at: chrono::NaiveDateTime,
}
