//! Application state and input handling. Rendering lives in `crate::ui`.

mod forms;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{Datelike, Days, Local, NaiveDate, NaiveDateTime};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;
use rust_decimal::Decimal;

use crate::db::{Db, SERIES_CDI, SERIES_IPCA};
use crate::domain::calendar;
use crate::domain::fixed_income::{self, Rates, Valuation};
use crate::domain::model::*;
use crate::domain::portfolio::{self, Position, Report};
use crate::import::b3;
use crate::market::{Market, Request, Update};
use crate::ui::form::{Form, Outcome, Target};

const AUTO_REFRESH: Duration = Duration::from_secs(15 * 60);
const STATUS_TTL: Duration = Duration::from_secs(10);
/// How often B3 is asked again for a ticker's declared proventos.
const PROVENTOS_TTL: chrono::TimeDelta = chrono::TimeDelta::hours(12);
/// After a failed fetch, how long to wait before asking B3 again in the same session.
const PROVENTOS_RETRY: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Positions,
    Transactions,
    Dividends,
    FixedIncome,
    Import,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Dashboard,
        Tab::Positions,
        Tab::Transactions,
        Tab::Dividends,
        Tab::FixedIncome,
        Tab::Import,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Dashboard => "Dashboard",
            Tab::Positions => "Positions",
            Tab::Transactions => "Transactions",
            Tab::Dividends => "Dividends",
            Tab::FixedIncome => "Fixed income",
            Tab::Import => "Import",
        }
    }

    fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

/// Everything loaded from the database plus derived numbers.
#[derive(Default)]
pub struct Data {
    pub assets: Vec<Asset>,
    pub txs: Vec<Transaction>,
    pub divs: Vec<Dividend>,
    pub fis: Vec<FixedIncome>,
    pub quotes: HashMap<String, Quote>,
    pub rates: Rates,
    pub report: Report,
    /// Parallel to `fis`.
    pub fi_values: Vec<Valuation>,
    /// Daily closes per ticker, fetched on demand for position charts.
    pub history: HashMap<String, BTreeMap<NaiveDate, Decimal>>,
    /// Proventos declared on B3 for the tickers held, cached.
    pub announced: Vec<AnnouncedProvento>,
    /// When each ticker's declared proventos were last fetched.
    pub provento_checks: HashMap<String, NaiveDateTime>,
    /// Declared proventos not received yet, with what they pay on the shares held.
    pub upcoming: Vec<portfolio::Upcoming>,
}

impl Data {
    pub fn asset(&self, ticker: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.ticker == ticker)
    }

    pub fn last_quote_at(&self) -> Option<NaiveDateTime> {
        self.quotes.values().map(|q| q.fetched_at).max()
    }
}

/// Selection + ticker filter for a table.
#[derive(Default)]
pub struct ListView {
    pub state: TableState,
    pub filter: String,
    pub editing: bool,
}

impl ListView {
    pub fn selected(&self) -> Option<usize> {
        self.state.selected()
    }

    fn clamp(&mut self, len: usize) {
        let sel = match len {
            0 => None,
            n => Some(self.state.selected().unwrap_or(0).min(n - 1)),
        };
        self.state.select(sel);
    }

    fn move_by(&mut self, delta: isize, len: usize) {
        if len == 0 {
            return;
        }
        let cur = self.state.selected().unwrap_or(0) as isize;
        self.state
            .select(Some((cur + delta).clamp(0, len as isize - 1) as usize));
    }

    fn matches(&self, ticker: &str) -> bool {
        self.filter.is_empty() || ticker.contains(&self.filter.to_uppercase())
    }

    /// Handles navigation keys; returns false if the key was not one.
    fn navigate(&mut self, key: KeyCode, len: usize) -> bool {
        match key {
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1, len),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1, len),
            KeyCode::PageDown => self.move_by(15, len),
            KeyCode::PageUp => self.move_by(-15, len),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(-(len as isize), len),
            KeyCode::End | KeyCode::Char('G') => self.move_by(len as isize, len),
            _ => return false,
        }
        true
    }
}

pub enum Delete {
    Transaction(i64),
    Dividend(i64),
    FixedIncome(i64),
}

pub enum Modal {
    Form(Form),
    Confirm { message: String, action: Delete },
    Message { title: String, lines: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosSort {
    Value,
    Class,
    Ticker,
    PnlPct,
    DayPct,
}

impl PosSort {
    fn next(self) -> PosSort {
        match self {
            PosSort::Value => PosSort::Class,
            PosSort::Class => PosSort::Ticker,
            PosSort::Ticker => PosSort::PnlPct,
            PosSort::PnlPct => PosSort::DayPct,
            PosSort::DayPct => PosSort::Value,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PosSort::Value => "value",
            PosSort::Class => "class",
            PosSort::Ticker => "ticker",
            PosSort::PnlPct => "P&L %",
            PosSort::DayPct => "day %",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Error,
}

pub struct Status {
    pub text: String,
    pub level: Level,
    at: Instant,
}

pub struct Preview {
    pub path: PathBuf,
    pub kind: b3::ExportKind,
    pub txs: Vec<Transaction>,
    pub divs: Vec<Dividend>,
    pub duplicates: usize,
    pub skipped: BTreeMap<String, usize>,
    /// Auction payments that price fraction sales imported from earlier files.
    pub auctions: Vec<b3::FractionAuction>,
    pub view: ListView,
}

#[derive(Default)]
pub struct ImportView {
    pub path: String,
    pub editing: bool,
    pub preview: Option<Preview>,
}

pub struct App {
    db: Db,
    market: Market,
    db_path: PathBuf,
    pub data: Data,
    pub tab: Tab,
    pub running: bool,
    pub modal: Option<Modal>,
    status: Option<Status>,

    pub positions: ListView,
    pub pos_sort: PosSort,
    pub show_closed: bool,
    /// Dashboard: group the largest positions by class instead of one ranking.
    pub top_by_class: bool,
    /// Positions: ticker whose detail screen is open.
    pub detail: Option<String>,
    /// Positions: selection in the detail screen's transaction list.
    pub detail_txs: ListView,
    /// Positions: show the chart panel under the table.
    pub show_chart: bool,
    pub txs: ListView,
    pub divs: ListView,
    /// Dividends: year shown in the monthly chart.
    pub div_year: i32,
    /// Dividends: selection in the upcoming proventos list.
    pub upcoming: ListView,
    /// Dividends: keys move through the upcoming list instead of the payments.
    pub upcoming_focus: bool,
    pub fis: ListView,
    pub import: ImportView,

    pub quotes_pending: bool,
    pub rates_pending: bool,
    quote_errors: Vec<String>,
    last_refresh: Option<Instant>,
    history_pending: HashSet<String>,
    /// When history was last requested per ticker, so a gap the source cannot fill
    /// (holidays, tickers listed after the first trade) is not re-requested every tick.
    history_requested: HashMap<String, Instant>,
    history_errors: HashMap<String, String>,
    /// Closed positions whose class was already sent for detection this session.
    classify_requested: HashSet<String>,
    pub proventos_pending: bool,
    /// Tickers whose proventos fetch failed this session, so they aren't retried every refresh.
    proventos_failed: HashMap<String, Instant>,
    provento_errors: Vec<String>,
    /// "TAEE11 → Stock" notes from class detection, shown once the refresh settles.
    reclassified: Vec<String>,
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn expand_tilde(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// Completes a filesystem path as far as it is unambiguous.
fn complete_path(input: &str) -> Option<String> {
    let expanded = expand_tilde(input);
    let (dir, prefix) = if input.ends_with('/') {
        (expanded.clone(), String::new())
    } else {
        let parent = expanded.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = expanded.file_name()?.to_string_lossy().into_owned();
        (
            if parent.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                parent
            },
            name,
        )
    };
    let mut matches: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with(&prefix) && !name.starts_with('.'))
                .then(|| (name, e.file_type().is_ok_and(|t| t.is_dir())))
        })
        .collect();
    matches.sort();
    let first = matches.first()?;
    let common = matches.iter().fold(first.0.clone(), |acc, (n, _)| {
        acc.chars()
            .zip(n.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect()
    });
    let mut completed = common[prefix.len()..].to_string();
    if matches.len() == 1 && first.1 {
        completed.push('/');
    }
    Some(format!("{input}{completed}"))
}

impl App {
    pub fn new(db: Db, db_path: PathBuf, market: Market) -> Result<App> {
        let mut app = App {
            db,
            market,
            db_path,
            data: Data::default(),
            tab: Tab::Dashboard,
            running: true,
            modal: None,
            status: None,
            positions: ListView::default(),
            pos_sort: PosSort::Value,
            show_closed: false,
            top_by_class: false,
            detail: None,
            detail_txs: ListView::default(),
            show_chart: false,
            txs: ListView::default(),
            divs: ListView::default(),
            div_year: today().year(),
            upcoming: ListView::default(),
            upcoming_focus: false,
            fis: ListView::default(),
            import: ImportView::default(),
            quotes_pending: false,
            rates_pending: false,
            quote_errors: Vec::new(),
            last_refresh: None,
            history_pending: HashSet::new(),
            history_requested: HashMap::new(),
            history_errors: HashMap::new(),
            classify_requested: HashSet::new(),
            proventos_pending: false,
            proventos_failed: HashMap::new(),
            provento_errors: Vec::new(),
            reclassified: Vec::new(),
        };
        app.reload()?;
        Ok(app)
    }

    // ---- data ---------------------------------------------------------------------------

    pub fn reload(&mut self) -> Result<()> {
        self.data.assets = self.db.assets()?;
        self.data.txs = self.db.transactions()?;
        self.data.divs = self.db.dividends()?;
        self.data.fis = self.db.fixed_income()?;
        self.data.quotes = self.db.quotes()?;
        self.data.rates = self.db.rates()?;
        self.data.history = self.db.price_history()?;
        self.data.announced = self.db.announced_proventos()?;
        self.data.provento_checks = self.db.provento_checks()?;
        self.recompute();
        Ok(())
    }

    fn recompute(&mut self) {
        let d = &mut self.data;
        d.report = portfolio::compute(&d.assets, &d.txs, &d.divs, &d.quotes);
        d.upcoming = portfolio::upcoming(&d.announced, &d.txs, &d.divs, today());
        let today = today();
        d.fi_values = d
            .fis
            .iter()
            .map(|f| fixed_income::value(f, &d.rates, today))
            .collect();
        let (np, nt, nd, nf) = (
            self.visible_positions().len(),
            self.visible_txs().len(),
            self.visible_divs().len(),
            self.data.fis.len(),
        );
        self.positions.clamp(np);
        self.txs.clamp(nt);
        self.divs.clamp(nd);
        self.fis.clamp(nf);
        let nu = self.visible_upcoming().len();
        self.upcoming.clamp(nu);
        if nu == 0 {
            self.upcoming_focus = false;
        }
        if self.detail_txs.selected().is_some() {
            let n = self.detail_tx_list().len();
            self.detail_txs.clamp(n);
        }
    }

    pub fn visible_positions(&self) -> Vec<&Position> {
        let mut v: Vec<&Position> = self
            .data
            .report
            .positions
            .iter()
            .filter(|p| self.show_closed || p.is_open())
            .collect();
        let desc = |a: Option<rust_decimal::Decimal>, b: Option<rust_decimal::Decimal>| b.cmp(&a);
        match self.pos_sort {
            PosSort::Ticker => {}
            PosSort::Value => v.sort_by_key(|p| std::cmp::Reverse(p.market_value())),
            // Stock, FII, ETF, BDR; biggest first within each class.
            PosSort::Class => v.sort_by_key(|p| {
                let class = AssetClass::ALL.iter().position(|c| *c == p.class);
                (class, std::cmp::Reverse(p.market_value()))
            }),
            PosSort::PnlPct => v.sort_by(|a, b| desc(a.unrealized_pct(), b.unrealized_pct())),
            PosSort::DayPct => v.sort_by(|a, b| desc(a.day_change_pct(), b.day_change_pct())),
        }
        v
    }

    pub fn visible_txs(&self) -> Vec<&Transaction> {
        self.data
            .txs
            .iter()
            .filter(|t| self.txs.matches(&t.ticker))
            .collect()
    }

    /// Declared proventos not received yet, matching the Dividends tab filter.
    pub fn visible_upcoming(&self) -> Vec<&portfolio::Upcoming> {
        self.data
            .upcoming
            .iter()
            .filter(|u| self.divs.matches(&u.provento.ticker))
            .collect()
    }

    pub fn visible_divs(&self) -> Vec<&Dividend> {
        self.data
            .divs
            .iter()
            .filter(|d| self.divs.matches(&d.ticker))
            .collect()
    }

    // ---- status -------------------------------------------------------------------------

    fn set_status(&mut self, level: Level, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            level,
            at: Instant::now(),
        });
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.set_status(Level::Ok, text);
    }

    fn error(&mut self, text: impl Into<String>) {
        self.set_status(Level::Error, text);
    }

    pub fn status(&self) -> Option<&Status> {
        self.status
            .as_ref()
            .filter(|s| s.at.elapsed() < STATUS_TTL || s.level == Level::Error)
    }

    // ---- market data --------------------------------------------------------------------

    /// Asks the worker for quotes of open positions and for any missing CDI/IPCA history.
    pub fn refresh_market(&mut self) {
        self.last_refresh = Some(Instant::now());
        let tickers: Vec<String> = self.data.report.open().map(|p| p.ticker.clone()).collect();
        if !tickers.is_empty() && !self.quotes_pending {
            self.quotes_pending = true;
            self.quote_errors.clear();
            self.market.request(Request::Quotes(tickers));
        }
        self.request_proventos();

        // Closed positions get no quotes; check their guessed class once per session.
        let open: HashSet<&str> = self.data.report.open().map(|p| p.ticker.as_str()).collect();
        let unchecked: Vec<String> = self
            .data
            .assets
            .iter()
            .filter(|a| a.class_source == ClassSource::Guess && !open.contains(a.ticker.as_str()))
            .filter(|a| !self.classify_requested.contains(&a.ticker))
            .map(|a| a.ticker.clone())
            .collect();
        if !unchecked.is_empty() {
            self.classify_requested.extend(unchecked.iter().cloned());
            self.market.request(Request::Classify(unchecked));
        }

        let today = today();
        let mut wanted = Vec::new();
        for (series, indexer) in [(SERIES_CDI, Indexer::Cdi), (SERIES_IPCA, Indexer::Ipca)] {
            let earliest = self
                .data
                .fis
                .iter()
                .filter(|f| {
                    f.indexer == indexer && f.redeemed_on.is_none() && f.manual_value.is_none()
                })
                .map(|f| f.start_date)
                .min();
            let Some(mut start) = earliest else { continue };
            if indexer == Indexer::Ipca {
                start = start.with_day(1).unwrap_or(start);
            }
            let cache = if indexer == Indexer::Cdi {
                &self.data.rates.cdi
            } else {
                &self.data.rates.ipca
            };
            // A cache that starts within a week of `start` covers it (weekends/holidays have no CDI).
            let from = match (cache.first_key_value(), cache.last_key_value()) {
                (Some((first, _)), Some((last, _))) if *first <= start + Days::new(7) => {
                    *last + Days::new(1)
                }
                _ => start,
            };
            if from <= today {
                wanted.push((series, from));
            }
        }
        if !wanted.is_empty() && !self.rates_pending {
            self.rates_pending = true;
            self.market.request(Request::Rates(wanted));
        }
    }

    /// Called every loop iteration: applies worker results and triggers periodic refreshes.
    pub fn tick(&mut self) {
        let mut changed = false;
        while let Ok(update) = self.market.updates.try_recv() {
            changed = true;
            match update {
                Update::Quote(q) => {
                    if let Err(e) = self.db.save_quote(&q) {
                        self.error(format!("saving quote: {e:#}"));
                    }
                    self.data.quotes.insert(q.ticker.clone(), q);
                }
                Update::Classified { ticker, class } => {
                    match self.db.set_detected_class(&ticker, class) {
                        Ok(changed) => {
                            if let Some(a) =
                                self.data.assets.iter_mut().find(|a| a.ticker == ticker)
                                && a.class_source != ClassSource::User
                            {
                                a.class = class;
                                a.class_source = ClassSource::Detected;
                            }
                            if changed.is_some() {
                                self.reclassified
                                    .push(format!("{ticker} → {}", class.label()));
                            }
                        }
                        Err(e) => self.error(format!("saving asset class: {e:#}")),
                    }
                }
                Update::Proventos { ticker, events } => {
                    let now = Local::now().naive_local();
                    if let Err(e) = self.db.save_announced_proventos(&ticker, &events, now) {
                        self.error(format!("saving proventos: {e:#}"));
                    }
                    self.data.announced.retain(|a| a.ticker != ticker);
                    self.data.announced.extend(events);
                    self.data.provento_checks.insert(ticker, now);
                }
                Update::ProventosFailed { ticker, error } => {
                    self.provento_errors.push(format!("{ticker}: {error}"));
                    self.proventos_failed.insert(ticker, Instant::now());
                }
                Update::ProventosDone => {
                    self.proventos_pending = false;
                    if !self.provento_errors.is_empty() {
                        let errors = std::mem::take(&mut self.provento_errors);
                        self.error(format!(
                            "Could not fetch declared proventos from B3 — {}",
                            errors.join("; ")
                        ));
                    }
                }
                Update::QuoteFailed { ticker, error } => {
                    self.quote_errors.push(format!("{ticker}: {error}"))
                }
                Update::QuotesDone { ok, failed } => {
                    self.quotes_pending = false;
                    if failed == 0 {
                        self.ok(format!(
                            "Updated {ok} quote{}",
                            if ok == 1 { "" } else { "s" }
                        ));
                    } else {
                        self.error(format!(
                            "{failed} of {} quotes failed — {}",
                            ok + failed,
                            self.quote_errors.join("; ")
                        ));
                    }
                }
                Update::Rates { series, points } => {
                    if let Err(e) = self.db.save_rates(series, &points) {
                        self.error(format!("saving rates: {e:#}"));
                    }
                    let target = if series == SERIES_CDI {
                        &mut self.data.rates.cdi
                    } else {
                        &mut self.data.rates.ipca
                    };
                    target.extend(points);
                }
                Update::RatesFailed { series, error } => {
                    let name = if series == SERIES_CDI { "CDI" } else { "IPCA" };
                    self.error(format!("Could not fetch {name} rates: {error}"));
                }
                Update::RatesDone => self.rates_pending = false,
                Update::History { ticker, points } => {
                    self.history_pending.remove(&ticker);
                    self.history_errors.remove(&ticker);
                    if let Err(e) = self.db.save_price_history(&ticker, &points) {
                        self.error(format!("saving price history: {e:#}"));
                    }
                    self.data.history.entry(ticker).or_default().extend(points);
                }
                Update::HistoryFailed { ticker, error } => {
                    self.history_pending.remove(&ticker);
                    self.history_errors.insert(ticker, error);
                }
            }
        }
        if changed {
            self.recompute();
        }
        if !self.reclassified.is_empty()
            && !self.quotes_pending
            && self.status.as_ref().is_none_or(|s| s.level != Level::Error)
        {
            let list = std::mem::take(&mut self.reclassified).join(", ");
            self.ok(format!("Class updated from the B3 listing: {list}"));
        }
        self.ensure_history();
        if self.last_refresh.is_none_or(|t| t.elapsed() > AUTO_REFRESH) {
            self.refresh_market();
        }
    }

    /// Asks B3 for the declared proventos of open positions not checked in the last hours.
    fn request_proventos(&mut self) {
        if self.proventos_pending {
            return;
        }
        let now = Local::now().naive_local();
        let class = |t: &str| self.data.asset(t).map(|a| a.class);
        let due: Vec<(String, bool)> = self
            .data
            .report
            .open()
            .filter(|p| p.class != AssetClass::Bdr)
            .filter(|p| {
                self.data
                    .provento_checks
                    .get(&p.ticker)
                    .is_none_or(|at| now - *at > PROVENTOS_TTL)
            })
            .filter(|p| {
                self.proventos_failed
                    .get(&p.ticker)
                    .is_none_or(|at| at.elapsed() > PROVENTOS_RETRY)
            })
            .map(|p| {
                let fund = matches!(class(&p.ticker), Some(AssetClass::Fii | AssetClass::Etf));
                (p.ticker.clone(), fund)
            })
            .collect();
        if !due.is_empty() {
            self.proventos_pending = true;
            self.market.request(Request::Proventos(due));
        }
    }

    // ---- position history ---------------------------------------------------------------

    /// The ticker whose chart is on screen, if any.
    pub fn chart_ticker(&self) -> Option<String> {
        if self.tab != Tab::Positions {
            return None;
        }
        self.detail
            .clone()
            .or_else(|| self.show_chart.then(|| self.selected_position()).flatten())
    }

    fn selected_position(&self) -> Option<String> {
        self.positions
            .selected()
            .and_then(|i| self.visible_positions().get(i).map(|p| p.ticker.clone()))
    }

    /// Requests the daily closes the on-screen chart is missing, at most once per refresh period.
    fn ensure_history(&mut self) {
        let Some(ticker) = self.chart_ticker() else {
            return;
        };
        if self.history_pending.contains(&ticker)
            || self
                .history_requested
                .get(&ticker)
                .is_some_and(|t| t.elapsed() < AUTO_REFRESH)
        {
            return;
        }
        let Some((first, sold_out)) = portfolio::holding_period(&ticker, &self.data.txs) else {
            return;
        };
        let today = today();
        let mut last_session = today - Days::new(1);
        while !calendar::is_business_day(last_session) {
            last_session = last_session - Days::new(1);
        }
        let to = sold_out.map_or(last_session, |d| d.min(last_session));
        let cache = self.data.history.get(&ticker);
        let from = match cache.and_then(|c| Some((*c.first_key_value()?.0, *c.last_key_value()?.0)))
        {
            // Starts within a week of the period: only the tail can be missing.
            Some((lo, hi)) if lo <= first + Days::new(7) => {
                if hi >= to {
                    return;
                }
                hi + Days::new(1)
            }
            _ => first,
        };
        if from > to {
            return;
        }
        self.history_requested
            .insert(ticker.clone(), Instant::now());
        self.history_pending.insert(ticker.clone());
        self.market.request(Request::History { ticker, from, to });
    }

    /// Invested vs. value per day, ending with today's quote.
    pub fn position_timeline(&self, ticker: &str) -> Vec<portfolio::Point> {
        let mut closes = self.data.history.get(ticker).cloned().unwrap_or_default();
        if let Some(q) = self.data.quotes.get(ticker) {
            let day = q.fetched_at.date();
            if closes.last_key_value().is_none_or(|(d, _)| *d < day) {
                closes.insert(day, q.price);
            }
        }
        portfolio::timeline(ticker, &self.data.txs, &closes)
    }

    /// (still loading, last error) for a ticker's price history.
    pub fn history_status(&self, ticker: &str) -> (bool, Option<&str>) {
        (
            self.history_pending.contains(ticker),
            self.history_errors.get(ticker).map(String::as_str),
        )
    }

    // ---- input --------------------------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) {
        self.handle_key(key);
        self.ensure_history();
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.running = false;
            return;
        }
        if let Some(modal) = self.modal.take() {
            self.modal_key(modal, key);
            return;
        }
        if let Some(view) = self.filter_view()
            && view.editing
        {
            match key.code {
                KeyCode::Enter => view.editing = false,
                KeyCode::Esc => {
                    view.editing = false;
                    view.filter.clear();
                }
                KeyCode::Backspace => {
                    view.filter.pop();
                }
                KeyCode::Char(c) if c.is_ascii_alphanumeric() => {
                    view.filter.push(c.to_ascii_uppercase())
                }
                _ => {}
            }
            view.state.select(Some(0));
            self.recompute();
            return;
        }
        if self.tab == Tab::Import && self.import.editing {
            self.import_input_key(key);
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.running = false,
            KeyCode::Char('?') => self.modal = Some(help(&self.db_path)),
            KeyCode::Char(c @ '1'..='6') => self.tab = Tab::ALL[c as usize - '1' as usize],
            KeyCode::Tab => self.tab = Tab::ALL[(self.tab.index() + 1) % Tab::ALL.len()],
            KeyCode::BackTab => {
                self.tab = Tab::ALL[(self.tab.index() + Tab::ALL.len() - 1) % Tab::ALL.len()]
            }
            KeyCode::Char('r') => {
                self.refresh_market();
                if self.quotes_pending || self.rates_pending {
                    self.set_status(Level::Info, "Refreshing market data…");
                }
            }
            _ => self.tab_key(key),
        }
    }

    /// Transactions of the ticker on the detail screen, newest first.
    pub fn detail_tx_list(&self) -> Vec<&Transaction> {
        let ticker = self.detail.as_deref().unwrap_or_default();
        self.data
            .txs
            .iter()
            .filter(|t| t.ticker == ticker)
            .collect()
    }

    fn open_detail(&mut self, ticker: Option<String>) {
        self.detail = ticker;
        self.detail_txs = ListView::default();
    }

    /// Keys on the position detail screen.
    fn detail_key(&mut self, code: KeyCode) {
        let len = self.detail_tx_list().len();
        // The list starts without a selection; the first step down lands on the newest row.
        if self.detail_txs.selected().is_none()
            && matches!(code, KeyCode::Down | KeyCode::Char('j'))
        {
            self.detail_txs.clamp(len);
            return;
        }
        if self.detail_txs.navigate(code, len) {
            return;
        }
        let selected = self
            .detail_txs
            .selected()
            .and_then(|i| self.detail_tx_list().get(i).map(|t| (*t).clone()));
        match code {
            KeyCode::Esc if selected.is_some() => self.detail_txs.state.select(None),
            KeyCode::Esc | KeyCode::Backspace => self.open_detail(None),
            KeyCode::Enter => {
                if let Some(t) = selected {
                    self.edit_transaction(&t);
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(t) = selected {
                    self.confirm_delete_transaction(&t);
                }
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Right | KeyCode::Char('l') => {
                // Step through positions in table order, keeping the table selection in sync.
                let tickers: Vec<String> = self
                    .visible_positions()
                    .iter()
                    .map(|p| p.ticker.clone())
                    .collect();
                let cur = self
                    .detail
                    .as_ref()
                    .and_then(|t| tickers.iter().position(|x| x == t))
                    .unwrap_or(0);
                let next = if matches!(code, KeyCode::Left | KeyCode::Char('h')) {
                    cur.saturating_sub(1)
                } else {
                    (cur + 1).min(tickers.len().saturating_sub(1))
                };
                if let Some(t) = tickers.get(next).cloned() {
                    self.positions.state.select(Some(next));
                    self.open_detail(Some(t));
                }
            }
            _ => {
                let ticker = self.detail.clone();
                self.position_action(code, ticker);
            }
        }
    }

    /// Actions shared by the positions table and the detail screen.
    fn position_action(&mut self, code: KeyCode, ticker: Option<String>) {
        match code {
            KeyCode::Char('a') => self.new_transaction(ticker.as_deref().unwrap_or("")),
            KeyCode::Char('v') => {
                self.modal = Some(Modal::Form(forms::dividend_form(
                    None,
                    ticker.as_deref().unwrap_or(""),
                )))
            }
            KeyCode::Char('e') => {
                if let Some(a) = ticker.and_then(|t| self.data.asset(&t).cloned()) {
                    self.modal = Some(Modal::Form(forms::asset_form(&a)));
                }
            }
            KeyCode::Char('t') => {
                if let Some(t) = ticker {
                    self.txs.filter = t;
                    self.txs.state.select(Some(0));
                    self.tab = Tab::Transactions;
                    self.recompute();
                }
            }
            _ => {}
        }
    }

    fn filter_view(&mut self) -> Option<&mut ListView> {
        match self.tab {
            Tab::Transactions => Some(&mut self.txs),
            Tab::Dividends => Some(&mut self.divs),
            _ => None,
        }
    }

    fn tab_key(&mut self, key: KeyEvent) {
        // Vim-style: l goes in (Enter) and h goes back (Esc), except where h/l already move
        // between positions.
        let code = match key.code {
            _ if self.tab == Tab::Positions && self.detail.is_some() => key.code,
            KeyCode::Char('l') => KeyCode::Enter,
            KeyCode::Char('h') => KeyCode::Esc,
            other => other,
        };
        match self.tab {
            Tab::Dashboard => {
                if code == KeyCode::Char('c') {
                    self.top_by_class = !self.top_by_class;
                }
            }
            Tab::Positions if self.detail.is_some() => self.detail_key(code),
            Tab::Positions => {
                let len = self.visible_positions().len();
                if self.positions.navigate(code, len) {
                    return;
                }
                let selected = self.selected_position();
                match code {
                    KeyCode::Char('s') => {
                        self.pos_sort = self.pos_sort.next();
                        self.recompute();
                    }
                    KeyCode::Char('z') => {
                        self.show_closed = !self.show_closed;
                        self.recompute();
                    }
                    KeyCode::Char('c') => self.show_chart = !self.show_chart,
                    KeyCode::Char('w') => self.show_warnings(),
                    KeyCode::Enter => self.open_detail(selected),
                    _ => self.position_action(code, selected),
                }
            }
            Tab::Transactions => {
                let len = self.visible_txs().len();
                if self.txs.navigate(code, len) {
                    return;
                }
                let selected = self
                    .txs
                    .selected()
                    .and_then(|i| self.visible_txs().get(i).map(|t| (*t).clone()));
                match code {
                    KeyCode::Char('a') => {
                        let ticker = self.txs.filter.clone();
                        self.new_transaction(&ticker);
                    }
                    KeyCode::Char('e') | KeyCode::Enter => {
                        if let Some(t) = selected {
                            self.edit_transaction(&t);
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if let Some(t) = selected {
                            self.confirm_delete_transaction(&t);
                        }
                    }
                    KeyCode::Char('/') => self.txs.editing = true,
                    KeyCode::Esc => {
                        self.txs.filter.clear();
                        self.recompute();
                    }
                    _ => {}
                }
            }
            Tab::Dividends => {
                if matches!(code, KeyCode::Left | KeyCode::Right) {
                    let first = self
                        .data
                        .divs
                        .iter()
                        .map(|d| d.pay_date.year())
                        .min()
                        .unwrap_or(today().year());
                    let step = if code == KeyCode::Left { -1 } else { 1 };
                    self.div_year =
                        (self.div_year + step).clamp(first.min(today().year()), today().year());
                    return;
                }
                if self.upcoming_focus {
                    let len = self.visible_upcoming().len();
                    if !self.upcoming.navigate(code, len)
                        && matches!(code, KeyCode::Char('u') | KeyCode::Esc)
                    {
                        self.upcoming_focus = false;
                    }
                    return;
                }
                if code == KeyCode::Char('u') {
                    let len = self.visible_upcoming().len();
                    if len > 0 {
                        self.upcoming_focus = true;
                        self.upcoming.clamp(len);
                    }
                    return;
                }
                let len = self.visible_divs().len();
                if self.divs.navigate(code, len) {
                    return;
                }
                let selected = self
                    .divs
                    .selected()
                    .and_then(|i| self.visible_divs().get(i).map(|d| (*d).clone()));
                match code {
                    KeyCode::Char('a') => {
                        self.modal = Some(Modal::Form(forms::dividend_form(
                            None,
                            &self.divs.filter.clone(),
                        )))
                    }
                    KeyCode::Char('e') | KeyCode::Enter => {
                        if let Some(d) = selected {
                            self.modal = Some(Modal::Form(forms::dividend_form(Some(&d), "")));
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if let Some(d) = selected {
                            self.modal = Some(Modal::Confirm {
                                message: format!(
                                    "Delete {} {} of {} paid on {}?",
                                    d.ticker,
                                    d.kind.label(),
                                    crate::num::fmt_money(d.gross),
                                    crate::num::fmt_date(d.pay_date)
                                ),
                                action: Delete::Dividend(d.id),
                            });
                        }
                    }
                    KeyCode::Char('/') => self.divs.editing = true,
                    KeyCode::Esc => {
                        self.divs.filter.clear();
                        self.recompute();
                    }
                    _ => {}
                }
            }
            Tab::FixedIncome => {
                let len = self.data.fis.len();
                if self.fis.navigate(code, len) {
                    return;
                }
                let selected = self
                    .fis
                    .selected()
                    .and_then(|i| self.data.fis.get(i).cloned());
                match code {
                    KeyCode::Char('a') => {
                        self.modal = Some(Modal::Form(forms::fixed_income_form(None)))
                    }
                    KeyCode::Char('e') | KeyCode::Enter => {
                        if let Some(f) = selected {
                            let mut form = forms::fixed_income_form(Some(&f));
                            forms::sync_fixed_income_form(&mut form);
                            self.modal = Some(Modal::Form(form));
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if let Some(f) = selected {
                            self.modal = Some(Modal::Confirm {
                                message: format!("Delete {}?", f.name),
                                action: Delete::FixedIncome(f.id),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Tab::Import => match (&mut self.import.preview, code) {
                (Some(_), KeyCode::Enter | KeyCode::Char('c')) => self.commit_import(),
                (Some(_), KeyCode::Esc) => self.import.preview = None,
                (Some(p), _) => {
                    let len = p.txs.len() + p.divs.len();
                    p.view.navigate(code, len);
                }
                (None, KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char('i')) => {
                    self.import.editing = true
                }
                _ => {}
            },
        }
    }

    fn edit_transaction(&mut self, t: &Transaction) {
        let class = self
            .data
            .asset(&t.ticker)
            .map_or(AssetClass::guess(&t.ticker), |a| a.class);
        self.modal = Some(Modal::Form(forms::transaction_form(Some(t), "", class)));
    }

    fn confirm_delete_transaction(&mut self, t: &Transaction) {
        self.modal = Some(Modal::Confirm {
            message: format!(
                "Delete {} of {} {} on {}?",
                t.kind.label().to_lowercase(),
                crate::num::fmt_qty(t.quantity),
                t.ticker,
                crate::num::fmt_date(t.date)
            ),
            action: Delete::Transaction(t.id),
        });
    }

    fn new_transaction(&mut self, ticker: &str) {
        let class = self
            .data
            .asset(ticker)
            .map_or(AssetClass::guess(ticker), |a| a.class);
        self.modal = Some(Modal::Form(forms::transaction_form(None, ticker, class)));
    }

    fn show_warnings(&mut self) {
        let lines = if self.data.report.warnings.is_empty() {
            vec!["No problems found in your history.".to_string()]
        } else {
            self.data.report.warnings.clone()
        };
        self.modal = Some(Modal::Message {
            title: "Data warnings".into(),
            lines,
        });
    }

    fn modal_key(&mut self, modal: Modal, key: KeyEvent) {
        match modal {
            Modal::Form(mut form) => {
                let before = form.clone();
                match form.handle_key(key) {
                    Outcome::Cancel => {}
                    Outcome::Continue => {
                        self.sync_form(&before, &mut form);
                        self.modal = Some(Modal::Form(form));
                    }
                    Outcome::Submit => match self.submit_form(&form) {
                        Ok(msg) => {
                            if let Err(e) = self.reload() {
                                self.error(format!("{e:#}"));
                            } else {
                                self.ok(msg);
                            }
                            // Fetch a price for a ticker we have never quoted.
                            if self
                                .data
                                .report
                                .open()
                                .any(|p| !self.data.quotes.contains_key(&p.ticker))
                            {
                                self.refresh_market();
                            }
                        }
                        Err(e) => {
                            form.error = Some(e);
                            self.modal = Some(Modal::Form(form));
                        }
                    },
                }
            }
            Modal::Confirm { message, action } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.delete(action),
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => {}
                _ => self.modal = Some(Modal::Confirm { message, action }),
            },
            Modal::Message { .. } => {}
        }
    }

    /// Keeps dependent fields consistent after a keystroke in a form.
    fn sync_form(&self, before: &Form, form: &mut Form) {
        match form.target {
            Target::Transaction(_) => {
                let ticker = normalize_ticker(form.get("ticker"));
                if ticker != normalize_ticker(before.get("ticker")) {
                    let class = self
                        .data
                        .asset(&ticker)
                        .map_or(AssetClass::guess(&ticker), |a| a.class);
                    form.field_mut("class").choice = AssetClass::ALL
                        .iter()
                        .position(|c| *c == class)
                        .unwrap_or(0);
                }
            }
            Target::FixedIncome(_) => {
                if form.choice("product") != before.choice("product") {
                    forms::product_changed(form);
                }
                forms::sync_fixed_income_form(form);
            }
            _ => {}
        }
    }

    fn submit_form(&mut self, form: &Form) -> Result<String, String> {
        let db_err = |e: anyhow::Error| format!("{e:#}");
        match form.target {
            Target::Transaction(id) => {
                let hash = self
                    .data
                    .txs
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.import_hash.clone());
                let (tx, class) = forms::read_transaction(form, id, hash)?;
                self.check_history(&tx)?;
                self.db.save_transaction(&tx, class).map_err(db_err)?;
                Ok(format!(
                    "Saved {} {}",
                    tx.kind.label().to_lowercase(),
                    tx.ticker
                ))
            }
            Target::Dividend(id) => {
                let hash = self
                    .data
                    .divs
                    .iter()
                    .find(|d| d.id == id)
                    .and_then(|d| d.import_hash.clone());
                let d = forms::read_dividend(form, id, hash)?;
                self.db.save_dividend(&d).map_err(db_err)?;
                Ok(format!(
                    "Saved {} {}",
                    d.ticker,
                    d.kind.label().to_lowercase()
                ))
            }
            Target::FixedIncome(id) => {
                let f = forms::read_fixed_income(form, id)?;
                self.db.save_fixed_income(&f).map_err(db_err)?;
                Ok(format!("Saved {}", f.name))
            }
            Target::Asset(id) => {
                let (name, class) = forms::read_asset(form);
                self.db.update_asset(id, &name, class).map_err(db_err)?;
                Ok(format!("Updated asset as {}", class.label()))
            }
        }
    }

    /// Rejects a transaction that would make the history inconsistent (e.g. selling more than held).
    fn check_history(&self, tx: &Transaction) -> Result<(), String> {
        let d = &self.data;
        let mut candidate: Vec<Transaction> = d
            .txs
            .iter()
            .filter(|t| t.id != tx.id || tx.id == 0)
            .cloned()
            .collect();
        candidate.push(tx.clone());
        let after = portfolio::compute(&d.assets, &candidate, &d.divs, &d.quotes);
        let existing: HashSet<&String> = d.report.warnings.iter().collect();
        match after
            .warnings_for(&tx.ticker)
            .find(|w| !existing.contains(w))
        {
            Some(w) => Err(format!(
                "Not saved — {}",
                w.split_once(": ").map_or(w.as_str(), |x| x.1)
            )),
            None => Ok(()),
        }
    }

    fn delete(&mut self, action: Delete) {
        let res = match action {
            Delete::Transaction(id) => self.db.delete_transaction(id),
            Delete::Dividend(id) => self.db.delete_dividend(id),
            Delete::FixedIncome(id) => self.db.delete_fixed_income(id),
        }
        .and_then(|_| self.reload());
        match res {
            Ok(()) => self.ok("Deleted"),
            Err(e) => self.error(format!("{e:#}")),
        }
    }

    // ---- import -------------------------------------------------------------------------

    fn import_input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.import.editing = false,
            KeyCode::Enter => {
                self.import.editing = false;
                self.load_preview();
            }
            KeyCode::Tab => {
                if let Some(p) = complete_path(&self.import.path) {
                    self.import.path = p;
                }
            }
            KeyCode::Backspace => {
                self.import.path.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.import.path.clear()
            }
            KeyCode::Char(c) => self.import.path.push(c),
            _ => {}
        }
    }

    fn load_preview(&mut self) {
        let path = expand_tilde(self.import.path.trim());
        let parsed = match b3::read_file(&path).and_then(|s| b3::parse(&s)) {
            Ok(p) => p,
            Err(e) => return self.error(format!("{e:#}")),
        };
        let existing = match self.db.existing_hashes() {
            Ok(h) => h,
            Err(e) => return self.error(format!("{e:#}")),
        };
        let is_new = |h: &Option<String>| h.as_ref().is_none_or(|h| !existing.contains(h));
        let total = parsed.transactions.len() + parsed.dividends.len();
        let txs: Vec<Transaction> = parsed
            .transactions
            .into_iter()
            .filter(|t| is_new(&t.import_hash))
            .collect();
        let divs: Vec<Dividend> = parsed
            .dividends
            .into_iter()
            .filter(|d| is_new(&d.import_hash))
            .collect();
        let duplicates = total - txs.len() - divs.len();
        let mut view = ListView::default();
        view.clamp(txs.len() + divs.len());
        self.import.preview = Some(Preview {
            path,
            kind: parsed.kind.unwrap_or(b3::ExportKind::Negociacao),
            txs,
            divs,
            duplicates,
            skipped: parsed.skipped,
            auctions: parsed.auctions,
            view,
        });
    }

    fn commit_import(&mut self) {
        let Some(p) = self.import.preview.take() else {
            return;
        };
        if p.txs.is_empty() && p.divs.is_empty() && p.auctions.is_empty() {
            return self.set_status(Level::Info, "Nothing new to import");
        }
        let known: HashSet<String> = self.data.assets.iter().map(|a| a.ticker.clone()).collect();
        let new_tickers: HashSet<&String> = p
            .txs
            .iter()
            .map(|t| &t.ticker)
            .chain(p.divs.iter().map(|d| &d.ticker))
            .filter(|t| !known.contains(*t))
            .collect();
        let mut priced = 0;
        let result = self.db.import(&p.txs, &p.divs).and_then(|o| {
            for a in &p.auctions {
                if self
                    .db
                    .price_fraction_sale(&a.ticker, a.quantity, a.price, a.date)?
                {
                    priced += 1;
                }
            }
            self.reload().map(|_| o)
        });
        match result {
            Ok(o) => {
                let mut msg = format!(
                    "Imported {} transactions and {} dividends",
                    o.transactions, o.dividends
                );
                if priced > 0 {
                    msg.push_str(&format!(" · priced {priced} fraction sales"));
                }
                if !new_tickers.is_empty() {
                    msg.push_str(&format!(
                        " · {} new assets with guessed classes — check them in Positions (e)",
                        new_tickers.len()
                    ));
                }
                if !self.data.report.warnings.is_empty() {
                    msg.push_str(&format!(
                        " · {} warnings (Positions → w)",
                        self.data.report.warnings.len()
                    ));
                }
                self.ok(msg);
                self.refresh_market();
            }
            Err(e) => self.error(format!("Import failed, nothing was saved: {e:#}")),
        }
    }
}

fn help(db_path: &Path) -> Modal {
    let lines = [
        "Global",
        "  1-6 / Tab / Shift-Tab   switch tab",
        "  r                       refresh quotes and CDI/IPCA",
        "  ?                       this help        q / Ctrl-C   quit",
        "",
        "Tables",
        "  ↑↓ / j k / PgUp PgDn / g G   move      l / h   same as Enter / Esc",
        "  a add   e edit   d delete   / filter by ticker   Esc clear filter",
        "",
        "Dashboard",
        "  c  largest positions: overall ranking / grouped by class",
        "",
        "Positions",
        "  Enter  details: chart, stats, transactions  c  chart panel under the table",
        "  t  show transactions of the ticker          a  add transaction",
        "  v  add dividend   e  edit asset class/name   s  change sort",
        "  z  show/hide closed positions               w  data warnings",
        "  In details: ←→ previous/next position, Esc back",
        "              j k select a transaction, Enter edit it, d delete it",
        "",
        "Dividends",
        "  ←→  year shown in the monthly chart (bars split by asset class)",
        "  u    move through the upcoming proventos (declared on B3); u/Esc back to payments",
        "",
        "Import",
        "  Enter  type the path to a B3 export (.xlsx or .csv), Tab completes",
        "  Enter  on the preview to import, Esc to discard",
        "  Renamed/merged tickers: add a Ticker change transaction (From ticker = old one)",
        "",
        "Numbers accept 1.234,56 or 1234.56; dates dd/mm/yyyy.",
    ];
    let mut lines: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    lines.push(format!("Database: {}", db_path.display()));
    Modal::Message {
        title: "Help".into(),
        lines,
    }
}
