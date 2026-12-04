//! End-to-end UI tests: real `App` + `ui::draw` on an in-memory terminal, driven by key presses.
//! Run with `--nocapture` to see the rendered screens.

use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::domain::calendar;

struct Harness {
    app: App,
    term: Terminal<TestBackend>,
}

impl Harness {
    fn new() -> Harness {
        let db = Db::in_memory().unwrap();
        let app = App::new(db, PathBuf::from(":memory:"), Market::spawn()).unwrap();
        // Pretend we just refreshed so tests never hit the network.
        let mut app = app;
        app.last_refresh = Some(Instant::now());
        Harness {
            app,
            term: Terminal::new(TestBackend::new(160, 40)).unwrap(),
        }
    }

    fn key(&mut self, code: KeyCode) -> &mut Self {
        self.app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        self
    }

    fn ctrl(&mut self, c: char) -> &mut Self {
        self.app
            .on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        self
    }

    fn typ(&mut self, s: &str) -> &mut Self {
        for c in s.chars() {
            self.key(KeyCode::Char(c));
        }
        self
    }

    /// Replace the focused field's content.
    fn set(&mut self, s: &str) -> &mut Self {
        self.ctrl('u').typ(s)
    }

    fn tab(&mut self, n: usize) -> &mut Self {
        for _ in 0..n {
            self.key(KeyCode::Tab);
        }
        self
    }

    fn screen(&mut self) -> String {
        self.term
            .draw(|f| crate::ui::draw(f, &mut self.app))
            .unwrap();
        let buf = self.term.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        println!("{out}");
        out
    }

    /// Seeds a mixed portfolio straight into the database, with quotes.
    fn seed(&mut self) -> &mut Self {
        use rust_decimal::Decimal;
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        let date = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let positions = [
            (
                "PETR4",
                AssetClass::Stock,
                "2025-01-10",
                "300",
                "30",
                "41.79",
            ),
            (
                "ITSA4",
                AssetClass::Stock,
                "2025-03-05",
                "1000",
                "9.8",
                "11.2",
            ),
            (
                "HGLG11",
                AssetClass::Fii,
                "2025-02-01",
                "90",
                "160",
                "158.2",
            ),
            (
                "MXRF11",
                AssetClass::Fii,
                "2025-06-01",
                "1200",
                "10.1",
                "10.5",
            ),
            (
                "BOVA11",
                AssetClass::Etf,
                "2025-04-15",
                "80",
                "125",
                "133.0",
            ),
        ];
        for (ticker, class, day, qty, price, last) in positions {
            let t = Transaction {
                id: 0,
                ticker: ticker.into(),
                date: date(day),
                kind: TxKind::Buy,
                quantity: d(qty),
                price: d(price),
                fees: Decimal::ZERO,
                broker: String::new(),
                note: String::new(),
                import_hash: None,
            };
            self.app.db.save_transaction(&t, class).unwrap();
            // Daily closes drifting linearly from the buy price to the quote, through yesterday,
            // so charts have history and nothing is fetched.
            let (start, end) = (d(price), d(last));
            let days: Vec<NaiveDate> = date(day)
                .iter_days()
                .take_while(|x| *x < Local::now().date_naive())
                .filter(|x| calendar::is_business_day(*x))
                .collect();
            let n = Decimal::from(days.len().max(1));
            let closes: Vec<_> = days
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    (
                        *x,
                        (start + (end - start) * Decimal::from(i) / n).round_dp(2),
                    )
                })
                .collect();
            self.app.db.save_price_history(ticker, &closes).unwrap();
            self.app
                .db
                .save_quote(&Quote {
                    ticker: ticker.into(),
                    price: d(last),
                    prev_close: Some(d(price)),
                    fetched_at: Local::now().naive_local(),
                })
                .unwrap();
        }
        self.app
            .db
            .save_fixed_income(&FixedIncome {
                id: 0,
                name: "CDB X".into(),
                issuer: "Banco X".into(),
                product: FiProduct::Cdb,
                indexer: Indexer::Pre,
                rate: d("12"),
                principal: d("20000"),
                start_date: date("2025-01-02"),
                maturity_date: date("2030-01-02"),
                broker: String::new(),
                tax_exempt: false,
                manual_value: Some(d("22000")),
                redeemed_on: None,
                redeemed_value: None,
            })
            .unwrap();
        self.app.reload().unwrap();
        self
    }

    fn add_trade(
        &mut self,
        ticker: &str,
        sell: bool,
        date: &str,
        qty: &str,
        price: &str,
        fees: &str,
    ) {
        self.key(KeyCode::Char('3')).key(KeyCode::Char('a'));
        self.set(ticker).tab(2);
        if sell {
            self.key(KeyCode::Right);
        }
        self.tab(1)
            .set(date)
            .tab(1)
            .set(qty)
            .tab(1)
            .set(price)
            .tab(1)
            .set(fees);
        self.key(KeyCode::Enter);
    }
}

#[test]
fn trades_positions_and_oversell_guard() {
    let mut h = Harness::new();
    assert!(h.screen().contains("Nothing invested yet"));

    h.add_trade("petr4", false, "09/03/2026", "100", "30,00", "10");
    assert!(h.app.modal.is_none(), "form should close after saving");
    h.add_trade("PETR4", true, "10/03/2026", "40", "35", "0");
    assert!(h.app.modal.is_none());

    h.key(KeyCode::Char('2'));
    let s = h.screen();
    assert!(s.contains("PETR4"));
    assert!(s.contains("R$ 30,10"), "average price includes fees");
    assert!(s.contains("+R$ 196,00"), "realized = 40 × (35 − 30,10)");

    // Selling more than held is rejected and the form stays open with the reason.
    h.add_trade("PETR4", true, "11/03/2026", "100", "35", "0");
    let s = h.screen();
    assert!(s.contains("Not saved"), "oversell must be rejected");
    h.key(KeyCode::Esc);
    assert_eq!(h.app.data.txs.len(), 2);

    // Transactions tab, filter and delete.
    h.key(KeyCode::Char('3'));
    h.key(KeyCode::Char('/')).typ("pet").key(KeyCode::Enter);
    let s = h.screen();
    assert!(s.contains("filter: PET"));
    h.key(KeyCode::Char('d'));
    assert!(h.screen().contains("Delete sell of 40 PETR4"));
    h.key(KeyCode::Char('y'));
    assert_eq!(h.app.data.txs.len(), 1);
}

#[test]
fn dashboard_allocation_strip() {
    let mut h = Harness::new();
    h.seed();
    let s = h.screen();
    assert!(s.contains("Allocation"));
    // Biggest bucket first, every class in the legend with its share.
    assert!(s.contains("■ Fixed income"));
    assert!(s.contains("■ Stock"));
    assert!(s.contains("■ ETF"));
}

#[test]
fn dashboard_largest_positions_by_class() {
    let mut h = Harness::new();
    h.seed();
    h.key(KeyCode::Char('c'));
    let s = h.screen();
    let s = &s[s
        .find("Largest positions · by class")
        .expect("grouped title")..];
    // Group headers carry the class total; items sit under their class.
    let fii = s.find("■ FII").unwrap();
    let hglg = s.find("  HGLG11").unwrap();
    let stock = s.find("■ Stock").unwrap();
    assert!(fii < hglg && hglg < stock, "HGLG11 listed under FII");
    assert!(s.contains("CDB X"), "fixed income has its own group");
    h.key(KeyCode::Char('c'));
    assert!(!h.screen().contains("by class ·"));
}

#[test]
fn positions_sort_by_class() {
    let mut h = Harness::new();
    h.seed();
    h.key(KeyCode::Char('2')).key(KeyCode::Char('s'));
    assert_eq!(h.app.pos_sort, PosSort::Class);
    let order: Vec<&str> = h
        .app
        .visible_positions()
        .iter()
        .map(|p| p.ticker.as_str())
        .collect();
    assert_eq!(order, ["PETR4", "ITSA4", "HGLG11", "MXRF11", "BOVA11"]);
    assert!(h.screen().contains("sorted by class"));
}

#[test]
fn position_detail_screen() {
    let mut h = Harness::new();
    h.seed();
    h.key(KeyCode::Char('2')).key(KeyCode::Enter);
    assert_eq!(
        h.app.detail.as_deref(),
        Some("HGLG11"),
        "largest position first"
    );
    let s = h.screen();
    assert!(s.contains("HGLG11 · invested vs. value"));
    assert!(s.contains("Invested R$ 14.400,00"));
    assert!(s.contains("Value R$ 14.238,00"));
    assert!(s.contains("since 01/02/2025"));
    assert!(s.contains("Transactions · 1"));
    assert!(s.contains("avg price R$ 160,00"));
    assert!(
        h.app.history_pending.is_empty(),
        "seeded history needs no fetch"
    );

    h.key(KeyCode::Right);
    assert_eq!(h.app.detail.as_deref(), Some("MXRF11"));
    assert_eq!(
        h.app.positions.selected(),
        Some(1),
        "table selection follows"
    );
    h.key(KeyCode::Char('t'));
    assert_eq!(h.app.tab, Tab::Transactions);
    assert_eq!(h.app.txs.filter, "MXRF11");
    h.key(KeyCode::Char('2')).key(KeyCode::Esc);
    assert!(h.app.detail.is_none());
}

#[test]
fn position_chart_panel() {
    let mut h = Harness::new();
    h.seed();
    h.key(KeyCode::Char('2')).key(KeyCode::Char('c'));
    let s = h.screen();
    assert!(s.contains("Positions · 5 open"), "table stays on top");
    assert!(s.contains("HGLG11 · invested vs. value"));
    h.key(KeyCode::Down);
    assert!(
        h.screen().contains("MXRF11 · invested vs. value"),
        "follows selection"
    );
    h.key(KeyCode::Char('c'));
    assert!(!h.screen().contains("invested vs. value"));
}

#[test]
fn fixed_income_form_and_valuation() {
    let mut h = Harness::new();
    h.key(KeyCode::Char('5')).key(KeyCode::Char('a'));
    h.typ("CDB Banco X").tab(1).typ("Banco X");
    // Product → LCI flips "tax exempt" on.
    h.tab(1).key(KeyCode::Right);
    h.tab(1); // indexer: % of CDI
    h.tab(1)
        .set("110")
        .tab(1)
        .set("1.000,00")
        .tab(1)
        .set("05/01/2026")
        .tab(1)
        .set("05/01/2028");
    h.key(KeyCode::Enter);
    assert!(
        h.app.modal.is_none(),
        "form error: {:?}",
        match &h.app.modal {
            Some(Modal::Form(f)) => f.error.clone(),
            _ => None,
        }
    );
    let f = &h.app.data.fis[0];
    assert!(f.tax_exempt, "LCI should default to exempt");
    let s = h.screen();
    assert!(s.contains("110% CDI"));
    assert!(s.contains("R$ 1.000,00"));
}

#[test]
fn import_preview_commit_and_reimport() {
    let mut h = Harness::new();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/negociacao.csv");
    h.key(KeyCode::Char('6'))
        .key(KeyCode::Enter)
        .typ(path)
        .key(KeyCode::Enter);
    let s = h.screen();
    assert!(
        s.contains("4 new transactions"),
        "preview should list new rows"
    );
    assert!(s.contains("options/forward/futures"));
    h.key(KeyCode::Enter);
    assert_eq!(h.app.data.txs.len(), 4);
    assert!(h.screen().contains("Imported 4 transactions"));

    h.key(KeyCode::Enter).key(KeyCode::Enter);
    assert!(h.screen().contains("4 already imported"));
    h.key(KeyCode::Enter);
    assert_eq!(h.app.data.txs.len(), 4, "re-import must not duplicate");

    h.key(KeyCode::Char('1'));
    let s = h.screen();
    assert!(s.contains("Stock"));
    h.key(KeyCode::Char('?'));
    assert!(h.screen().contains("Database: :memory:"));
}

/// Hits Yahoo and the Banco Central for real: `cargo test -- --ignored live_market_data --nocapture`.
#[test]
#[ignore]
fn live_market_data() {
    let mut h = Harness::new();
    h.add_trade("PETR4", false, "05/01/2026", "100", "30", "0");
    h.key(KeyCode::Char('5')).key(KeyCode::Char('a'));
    h.typ("CDB live")
        .tab(4)
        .set("100")
        .tab(1)
        .set("10000")
        .tab(1)
        .set("05/01/2026")
        .tab(1)
        .set("05/01/2030");
    h.key(KeyCode::Enter);
    assert!(h.app.modal.is_none());

    // Wait for the worker to finish whatever the saves triggered, then refresh explicitly.
    let deadline = Instant::now() + Duration::from_secs(60);
    h.app.refresh_market();
    while (h.app.quotes_pending || h.app.rates_pending) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        h.app.tick();
    }
    assert!(!h.app.quotes_pending && !h.app.rates_pending, "timed out");

    // Opening the detail screen fetches daily closes since the first trade.
    h.key(KeyCode::Char('2')).key(KeyCode::Enter);
    while h.app.history_status("PETR4").0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        h.app.tick();
    }
    let history = h.app.data.history.get("PETR4").expect("PETR4 history");
    assert!(history.len() > 100, "daily closes since Jan/2026");
    h.screen();
    h.key(KeyCode::Esc);

    let q = h.app.data.quotes.get("PETR4").expect("PETR4 quote");
    assert!(q.price > rust_decimal::Decimal::ZERO);
    assert!(
        h.app.data.rates.cdi.len() > 100,
        "CDI history since Jan/2026"
    );
    let v = &h.app.data.fi_values[0];
    println!(
        "PETR4 = {} · CDB 100% CDI since 05/01/2026: {} gross ({:?})",
        q.price, v.gross, v.source
    );
    // ~11 months of CDI at 13-15% p.a. should add roughly 10-15%.
    assert!(
        v.gross > rust_decimal_macros::dec!(10900) && v.gross < rust_decimal_macros::dec!(11600)
    );
    h.key(KeyCode::Char('1'));
    h.screen();
}
