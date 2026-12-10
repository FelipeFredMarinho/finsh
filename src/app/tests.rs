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
                from_ticker: None,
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
    let line = |name: &str| s.lines().find(|l| l.contains(name)).unwrap().to_string();
    let qty_after = |l: &str, name: &str, qty: &str| {
        let rest = &l[l.find(name).unwrap() + name.len()..];
        rest.split_whitespace().next() == Some(qty)
    };
    assert!(
        qty_after(&line("  HGLG11"), "HGLG11", "90"),
        "quantity right after the name"
    );
    assert!(qty_after(&line("  MXRF11"), "MXRF11", "1.200"));
    assert!(
        line("  HGLG11").contains("90    R$ 160,00    R$ 158,20"),
        "average price between quantity and price"
    );
    assert!(
        qty_after(&line("■ FII"), "FII", "R$"),
        "group totals have no quantity"
    );
    h.key(KeyCode::Char('c'));
    assert!(!h.screen().contains("by class ·"));
}

#[test]
fn narrow_terminals_drop_columns_instead_of_cutting_dates() {
    let mut h = Harness::new();
    h.seed();
    h.term = Terminal::new(TestBackend::new(100, 40)).unwrap();

    let s = h.key(KeyCode::Char('3')).screen();
    assert!(s.contains("01/02/2025"), "full date, not 01/02/20");
    assert!(
        s.contains("Total") && !s.contains("Note"),
        "the note column goes first"
    );

    let s = h.key(KeyCode::Char('1')).screen();
    let top = &s[s.find("Largest positions").unwrap()..];
    let header = top.lines().nth(1).unwrap();
    for c in ["Name", "Qty", "Avg price", "Price", "Value", "P&L %"] {
        assert!(
            header.contains(c),
            "{c} still shown at 100 columns: {header}"
        );
    }
    assert!(!header.contains("Day"), "the day change goes first");

    let s = h.key(KeyCode::Char('2')).screen();
    for c in ["Ticker", "Qty", "Value", "P&L"] {
        assert!(s.contains(c));
    }
    // The other tables render without squeezing either.
    h.key(KeyCode::Char('4')).screen();
    h.key(KeyCode::Char('5')).screen();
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

/// A transaction for a seeded ticker, saved straight to the database.
fn save_tx(h: &mut Harness, ticker: &str, day: &str, kind: TxKind, qty: &str, price: &str) {
    let t = Transaction {
        id: 0,
        ticker: ticker.into(),
        date: NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap(),
        kind,
        quantity: qty.parse().unwrap(),
        price: price.parse().unwrap(),
        fees: Decimal::ZERO,
        broker: String::new(),
        note: String::new(),
        import_hash: None,
        from_ticker: None,
    };
    let class = h.app.data.asset(ticker).unwrap().class;
    h.app.db.save_transaction(&t, class).unwrap();
}

#[test]
fn position_detail_transaction_navigation() {
    let mut h = Harness::new();
    h.seed();
    for day in ["2025-03-01", "2025-04-01", "2025-05-01"] {
        save_tx(&mut h, "HGLG11", day, TxKind::Buy, "10", "160");
    }
    h.app.reload().unwrap();
    h.key(KeyCode::Char('2')).key(KeyCode::Enter);
    assert_eq!(h.app.detail.as_deref(), Some("HGLG11"));
    assert_eq!(
        h.app.detail_txs.selected(),
        None,
        "nothing selected at first"
    );
    assert!(h.screen().contains("Transactions · 4 "));

    h.key(KeyCode::Char('j'));
    assert_eq!(
        h.app.detail_txs.selected(),
        Some(0),
        "first j lands on the newest"
    );
    h.key(KeyCode::Char('j')).key(KeyCode::Char('j'));
    let s = h.screen();
    assert!(s.contains("Transactions · 3 of 4"));
    assert!(s.contains("▶ 01/03/2025"));
    assert_eq!(
        h.app.detail.as_deref(),
        Some("HGLG11"),
        "j/k don't change position"
    );

    h.key(KeyCode::Char('k'));
    assert_eq!(h.app.detail_txs.selected(), Some(1));
    h.key(KeyCode::Enter);
    assert!(
        matches!(h.app.modal, Some(Modal::Form(_))),
        "Enter edits the selected transaction"
    );
    h.key(KeyCode::Esc);
    assert!(h.app.modal.is_none());

    h.key(KeyCode::Char('d'));
    assert!(matches!(h.app.modal, Some(Modal::Confirm { .. })));
    h.key(KeyCode::Char('y'));
    assert_eq!(h.app.detail_tx_list().len(), 3, "deleted");
    assert_eq!(h.app.detail_txs.selected(), Some(1));

    h.key(KeyCode::Esc);
    assert_eq!(
        h.app.detail_txs.selected(),
        None,
        "first Esc clears the selection"
    );
    assert!(h.app.detail.is_some());
    h.key(KeyCode::Char('j')).key(KeyCode::Right);
    assert_eq!(h.app.detail.as_deref(), Some("MXRF11"));
    assert_eq!(
        h.app.detail_txs.selected(),
        None,
        "selection resets per position"
    );
    h.key(KeyCode::Esc);
    assert!(h.app.detail.is_none());
}

#[test]
fn closed_position_chart_ends_at_the_sale() {
    let mut h = Harness::new();
    h.seed();
    save_tx(&mut h, "BOVA11", "2025-08-01", TxKind::Sell, "80", "130");
    h.app.reload().unwrap();
    h.app.open_detail(Some("BOVA11".into()));
    h.app.tab = Tab::Positions;
    h.app.ensure_history();
    assert!(
        h.app.history_pending.is_empty(),
        "cached closes cover the held period"
    );

    let t = h.app.position_timeline("BOVA11");
    assert_eq!(t.first().unwrap().date.to_string(), "2025-04-15");
    assert_eq!(t.last().unwrap().date.to_string(), "2025-08-01");
    let s = h.screen();
    assert!(s.contains("held 15/04/2025 – 01/08/2025 · sold out"));
    assert!(
        s.contains("Invested R$ 10.000,00"),
        "legend shows the last day held"
    );
}

#[test]
fn dividends_period_cards() {
    let mut h = Harness::new();
    h.seed();
    let today = Local::now().date_naive();
    for (ticker, date, gross) in [
        ("ITSA4", today, "12.5"),
        ("ITSA4", today - Days::new(800), "100"),
        ("HGLG11", today, "37.5"),
    ] {
        h.app
            .db
            .save_dividend(&Dividend {
                id: 0,
                ticker: ticker.into(),
                pay_date: date,
                kind: DividendKind::Dividend,
                gross: gross.parse().unwrap(),
                tax: Decimal::ZERO,
                import_hash: None,
            })
            .unwrap();
    }
    h.app.reload().unwrap();
    h.key(KeyCode::Char('4'));
    let s = h.screen();
    assert!(s.contains("This month"));
    assert!(s.contains(&format!("YTD {}", today.year())));
    assert!(s.contains("Last 12 months"));
    assert!(s.contains("Since start"));
    assert!(s.contains("R$ 150,00"), "since start total");
    assert!(s.contains("avg R$ 4,17/month"));
    assert!(s.contains("Dividends · 3 payments"));

    // Monthly chart for this year, split by class.
    let year = today.year();
    assert!(s.contains(&format!("Dividends in {year} · R$ 50,00")));
    assert!(s.contains("■ Stock R$ 12,50 (25%)"));
    assert!(s.contains("■ FII R$ 37,50 (75%)"));
    assert!(s.contains(&today.format("%b").to_string()));
    assert!(s.contains("█"), "a bar is drawn");
    assert!(s.contains(" Stock  Dividend"), "class column in the table");

    h.key(KeyCode::Left);
    assert_eq!(h.app.div_year, year - 1);
    assert!(
        h.screen()
            .contains(&format!("No dividends in {}.", year - 1))
    );
    for _ in 0..5 {
        h.key(KeyCode::Left);
    }
    let first = (today - Days::new(800)).year();
    assert_eq!(
        h.app.div_year, first,
        "stops at the first year with dividends"
    );
    for _ in 0..5 {
        h.key(KeyCode::Right);
    }
    assert_eq!(h.app.div_year, year, "stops at the current year");
}

#[test]
fn quote_refresh_corrects_guessed_classes() {
    let (market, updates, requests) = Market::fake();
    let mut app = App::new(Db::in_memory().unwrap(), PathBuf::from(":memory:"), market).unwrap();
    for (ticker, kind, qty) in [
        ("TAEE11", TxKind::Buy, "10"),
        ("KNRI11", TxKind::Buy, "4"),
        ("SANB11", TxKind::Buy, "5"),
        ("SANB11", TxKind::Sell, "5"),
    ] {
        let t = Transaction {
            id: 0,
            ticker: ticker.into(),
            date: NaiveDate::from_ymd_opt(2021, 3, 1).unwrap(),
            kind,
            quantity: qty.parse().unwrap(),
            price: "30".parse().unwrap(),
            fees: Decimal::ZERO,
            broker: String::new(),
            note: String::new(),
            import_hash: None,
            from_ticker: None,
        };
        app.db
            .save_transaction(&t, AssetClass::guess(ticker))
            .unwrap();
    }
    app.reload().unwrap();
    let mut h = Harness {
        app,
        term: Terminal::new(TestBackend::new(160, 40)).unwrap(),
    };
    h.app.refresh_market();
    let sent: Vec<Request> = requests.try_iter().collect();
    assert!(
        sent.iter()
            .any(|r| matches!(r, Request::Classify(t) if t == &["SANB11"])),
        "closed positions with a guessed class are checked without a quote"
    );

    for (ticker, class) in [
        ("TAEE11", AssetClass::Stock),
        ("KNRI11", AssetClass::Fii),
        ("SANB11", AssetClass::Stock),
    ] {
        updates
            .send(Update::Classified {
                ticker: ticker.into(),
                class,
            })
            .unwrap();
    }
    updates
        .send(Update::QuotesDone { ok: 2, failed: 0 })
        .unwrap();
    h.app.tick();
    let class = |h: &Harness, t: &str| h.app.data.asset(t).unwrap().class;
    assert_eq!(class(&h, "TAEE11"), AssetClass::Stock);
    assert_eq!(class(&h, "KNRI11"), AssetClass::Fii);
    assert_eq!(class(&h, "SANB11"), AssetClass::Stock);
    let s = h.key(KeyCode::Char('2')).screen();
    assert!(s.contains("Class updated from the B3 listing: TAEE11 → Stock, SANB11 → Stock"));
    assert!(s.contains("TAEE11") && s.contains("Stock"));

    h.app.last_refresh = None;
    h.app.tick();
    assert!(
        !requests
            .try_iter()
            .any(|r| matches!(r, Request::Classify(_))),
        "detected classes are not checked again"
    );
}

#[test]
fn l_and_h_act_as_enter_and_esc() {
    let mut h = Harness::new();
    h.seed();
    h.key(KeyCode::Char('2')).key(KeyCode::Char('l'));
    assert_eq!(
        h.app.detail.as_deref(),
        Some("HGLG11"),
        "l opens the details"
    );
    h.key(KeyCode::Char('l'));
    assert_eq!(
        h.app.detail.as_deref(),
        Some("MXRF11"),
        "in details l still steps to the next position"
    );
    h.key(KeyCode::Esc);

    h.key(KeyCode::Char('3'))
        .key(KeyCode::Char('/'))
        .typ("hglg")
        .key(KeyCode::Enter);
    assert_eq!(
        h.app.txs.filter, "HGLG",
        "h/l are plain letters while typing a filter"
    );
    h.key(KeyCode::Char('h'));
    assert_eq!(h.app.txs.filter, "", "h clears the filter like Esc");
    h.key(KeyCode::Char('l'));
    assert!(
        matches!(h.app.modal, Some(Modal::Form(_))),
        "l edits like Enter"
    );
}

#[test]
fn upcoming_proventos_on_dividends_and_dashboard() {
    let mut h = Harness::new();
    h.seed();
    let today = Local::now().date_naive();
    let ann = |ticker: &str, kind, record: NaiveDate, pay: Option<NaiveDate>, rate: &str| {
        AnnouncedProvento {
            ticker: ticker.into(),
            kind,
            record_date: record,
            pay_date: pay,
            rate: rate.parse().unwrap(),
            related_to: "4º Trimestre".into(),
        }
    };
    let now = Local::now().naive_local();
    let soon = today + Days::new(20);
    h.app
        .db
        .save_announced_proventos(
            "ITSA4",
            &[ann(
                "ITSA4",
                DividendKind::Jcp,
                today - Days::new(10),
                Some(soon),
                "0.0242425",
            )],
            now,
        )
        .unwrap();
    h.app
        .db
        .save_announced_proventos(
            "HGLG11",
            &[ann(
                "HGLG11",
                DividendKind::Rendimento,
                today + Days::new(5),
                None,
                "1.17",
            )],
            now,
        )
        .unwrap();
    // Already received: not upcoming.
    h.app
        .db
        .save_announced_proventos(
            "PETR4",
            &[ann(
                "PETR4",
                DividendKind::Dividend,
                today - Days::new(30),
                Some(today),
                "1",
            )],
            now,
        )
        .unwrap();
    h.app
        .db
        .save_dividend(&Dividend {
            id: 0,
            ticker: "PETR4".into(),
            pay_date: today,
            kind: DividendKind::Dividend,
            gross: "300".parse().unwrap(),
            tax: Decimal::ZERO,
            import_hash: None,
        })
        .unwrap();
    h.app.reload().unwrap();

    let s = h.key(KeyCode::Char('4')).screen();
    // 1.000 ITSA4 × R$ 0,0242425 = R$ 24,24, less 15% IR on JCP.
    assert!(s.contains("Upcoming · R$ 20,60 to receive"), "{s}");
    assert!(s.contains("R$ 0,0242425"));
    assert!(s.contains("net of 15% IR"));
    assert!(s.contains("to be set"), "HGLG11 has no payment date yet");
    assert!(s.contains("R$ 105,30"), "90 HGLG11 × R$ 1,17 if still held");
    assert!(s.contains("if held at the end of"));
    assert!(
        !s.contains("PETR4    Dividend"),
        "received proventos aren't upcoming"
    );
    let card = &s[s.find("To receive").unwrap()..];
    assert!(
        card.contains("R$ 20,60") && card.contains(&format!("next ITSA4 {}", soon.format("%d/%m")))
    );

    // u moves the keys into the upcoming list.
    h.key(KeyCode::Char('u'));
    assert!(h.app.upcoming_focus);
    assert_eq!(h.app.upcoming.selected(), Some(0));
    h.key(KeyCode::Char('j'));
    let s = h.screen();
    assert!(s.contains("2 of 2 · u / Esc back to payments"), "{s}");
    assert!(
        s.contains("▶ to be set"),
        "HGLG11, with no payment date, is last"
    );
    assert_eq!(
        h.app.divs.selected(),
        Some(0),
        "payments selection untouched"
    );
    h.key(KeyCode::Char('h'));
    assert!(!h.app.upcoming_focus, "h / Esc go back to the payments");

    h.key(KeyCode::Char('/')).typ("hglg").key(KeyCode::Enter);
    assert!(
        h.screen()
            .contains("Upcoming · R$ 0,00 to receive · filter: HGLG")
    );
    h.key(KeyCode::Esc);

    assert!(
        h.key(KeyCode::Char('1'))
            .screen()
            .contains("R$ 20,60 to receive")
    );
}

#[test]
fn proventos_are_fetched_for_open_positions_twice_a_day() {
    let (market, updates, requests) = Market::fake();
    let mut app = App::new(Db::in_memory().unwrap(), PathBuf::from(":memory:"), market).unwrap();
    for (ticker, class) in [
        ("ITSA4", AssetClass::Stock),
        ("HGLG11", AssetClass::Fii),
        ("AAPL34", AssetClass::Bdr),
    ] {
        let t = Transaction {
            id: 0,
            ticker: ticker.into(),
            date: NaiveDate::from_ymd_opt(2025, 3, 1).unwrap(),
            kind: TxKind::Buy,
            quantity: "10".parse().unwrap(),
            price: "10".parse().unwrap(),
            fees: Decimal::ZERO,
            broker: String::new(),
            note: String::new(),
            import_hash: None,
            from_ticker: None,
        };
        app.db.save_transaction(&t, class).unwrap();
    }
    app.reload().unwrap();
    app.refresh_market();
    let asked: Vec<Vec<(String, bool)>> = requests
        .try_iter()
        .filter_map(|r| match r {
            Request::Proventos(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [vec![
            ("HGLG11".to_string(), true),
            ("ITSA4".to_string(), false)
        ]],
        "funds and companies, no BDRs"
    );

    let today = Local::now().date_naive();
    let event = AnnouncedProvento {
        ticker: "ITSA4".into(),
        kind: DividendKind::Dividend,
        record_date: today - Days::new(1),
        pay_date: Some(today + Days::new(9)),
        rate: "0.5".parse().unwrap(),
        related_to: String::new(),
    };
    for u in [
        Update::Proventos {
            ticker: "ITSA4".into(),
            events: vec![event.clone()],
        },
        Update::ProventosFailed {
            ticker: "HGLG11".into(),
            error: "timeout".into(),
        },
        Update::ProventosDone,
    ] {
        updates.send(u).unwrap();
    }
    app.tick();
    assert_eq!(
        app.db.announced_proventos().unwrap(),
        [event],
        "cached for offline use"
    );
    assert_eq!(app.data.upcoming.len(), 1);
    assert_eq!(app.data.upcoming[0].net, "5.00".parse().unwrap());
    assert!(app.status().unwrap().text.contains("HGLG11: timeout"));

    // Checked a moment ago, and the failure isn't retried right away.
    app.last_refresh = None;
    app.tick();
    assert!(
        !requests
            .try_iter()
            .any(|r| matches!(r, Request::Proventos(_))),
        "nothing to ask again"
    );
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
