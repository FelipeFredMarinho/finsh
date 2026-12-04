//! Rendering. Every function here reads `App` state and draws; no state changes except table
//! scroll offsets, which ratatui keeps in `TableState`.

mod chart;
mod dashboard;
mod dividends;
mod fixed_income;
pub mod form;
mod import;
mod positions;
pub mod theme;
mod transactions;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Tabs, Wrap};
use rust_decimal::Decimal;

use crate::app::{App, Level, Modal, Tab};

pub fn draw(f: &mut Frame, app: &mut App) {
    let [header, body, status, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    draw_header(f, header, app);
    match app.tab {
        Tab::Dashboard => dashboard::draw(f, body, app),
        Tab::Positions => positions::draw(f, body, app),
        Tab::Transactions => transactions::draw(f, body, app),
        Tab::Dividends => dividends::draw(f, body, app),
        Tab::FixedIncome => fixed_income::draw(f, body, app),
        Tab::Import => import::draw(f, body, app),
    }
    draw_status(f, status, app);
    draw_footer(f, footer, app);

    match &app.modal {
        Some(Modal::Form(form)) => form.render(f),
        Some(Modal::Confirm { message, .. }) => draw_confirm(f, message),
        Some(Modal::Message { title, lines }) => draw_message(f, title, lines),
        None => {}
    }
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let [logo, tabs] = Layout::horizontal([Constraint::Length(8), Constraint::Fill(1)]).areas(area);
    f.render_widget(
        Span::styled(
            " finsh ",
            theme::accent().add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
        logo,
    );
    let titles = Tab::ALL
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{} {}", i + 1, t.title()));
    let selected = Tab::ALL.iter().position(|t| *t == app.tab).unwrap_or(0);
    f.render_widget(
        Tabs::new(titles)
            .select(selected)
            .style(theme::dim())
            .highlight_style(theme::accent().add_modifier(Modifier::BOLD))
            .divider("│"),
        tabs,
    );
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    let market = if app.quotes_pending || app.rates_pending {
        Span::styled("⟳ updating market data… ", theme::warning())
    } else {
        match app.data.last_quote_at() {
            Some(t) => Span::styled(
                format!("quotes as of {} ", t.format("%d/%m %H:%M")),
                theme::dim(),
            ),
            None => Span::styled("no quotes yet ", theme::dim()),
        }
    };
    let [left, right] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(market.width() as u16),
    ])
    .areas(area);
    if let Some(s) = app.status() {
        let style = match s.level {
            Level::Info => theme::accent(),
            Level::Ok => theme::positive(),
            Level::Error => theme::negative(),
        };
        f.render_widget(Span::styled(format!(" {}", s.text), style), left);
    }
    f.render_widget(market, right);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let hints = match app.tab {
        Tab::Dashboard => "c positions by class/overall · r refresh · ? help · q quit",
        Tab::Positions if app.detail.is_some() => {
            "Esc back · ←→ previous/next · t all transactions · a add tx · v add dividend · e edit asset · ? help"
        }
        Tab::Positions => {
            "↵ details · c chart · t transactions · a add tx · v add dividend · e edit asset · s sort · z closed · w warnings"
        }
        Tab::Transactions | Tab::Dividends => {
            "a add · e edit · d delete · / filter · Esc clear filter · ? help"
        }
        Tab::FixedIncome => "a add · e edit/redeem · d delete · r refresh CDI/IPCA · ? help",
        Tab::Import if app.import.preview.is_some() => "↵ import · Esc discard",
        Tab::Import if app.import.editing => "↵ load · Tab complete path · Esc cancel",
        Tab::Import => "↵ enter a file path · ? help",
    };
    f.render_widget(Line::styled(format!(" {hints}"), theme::dim()), area);
}

fn draw_confirm(f: &mut Frame, message: &str) {
    let width = (message.chars().count() as u16 + 6).clamp(30, 90);
    let area = f
        .area()
        .centered(Constraint::Length(width), Constraint::Length(5));
    f.render_widget(Clear, area);
    let text = vec![
        Line::from(message.to_string()),
        Line::default(),
        Line::from(vec![
            "y".bold().fg(ratatui::style::Color::Red),
            " delete   ".into(),
            "n".bold(),
            " cancel".into(),
        ]),
    ];
    f.render_widget(
        Paragraph::new(text).alignment(Alignment::Center).block(
            Block::bordered()
                .title(" Confirm ")
                .border_style(theme::negative()),
        ),
        area,
    );
}

fn draw_message(f: &mut Frame, title: &str, lines: &[String]) {
    let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(20) as u16 + 4;
    let height = lines.len() as u16 + 4;
    let area = f.area().centered(
        Constraint::Length(width.clamp(30, 100)),
        Constraint::Length(height),
    );
    f.render_widget(Clear, area);
    let mut text: Vec<Line> = lines.iter().map(|l| Line::from(l.as_str())).collect();
    text.push(Line::default());
    text.push(Line::styled("press any key to close", theme::dim()));
    f.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(format!(" {title} ").bold())
                .border_style(theme::accent()),
        ),
        area,
    );
}

// ---- shared helpers ---------------------------------------------------------------------

pub(crate) fn right<'a>(s: impl Into<String>) -> Cell<'a> {
    Cell::from(Line::from(s.into()).alignment(Alignment::Right))
}

/// Right-aligned, colored by sign; "—" when unknown.
pub(crate) fn pnl_cell<'a>(v: Option<Decimal>, fmt: fn(Decimal) -> String) -> Cell<'a> {
    let text = v.map_or("—".to_string(), fmt);
    Cell::from(Line::from(text).alignment(Alignment::Right)).style(theme::pnl(v))
}

pub(crate) fn block(title: impl Into<String>) -> Block<'static> {
    Block::bordered()
        .title(Span::styled(format!(" {} ", title.into()), theme::header()))
        .border_style(theme::dim())
}

/// Centered hint shown inside an empty table area.
pub(crate) fn empty(f: &mut Frame, area: Rect, title: &str, hint: &str) {
    let inner = area.centered(Constraint::Percentage(100), Constraint::Length(3));
    f.render_widget(block(title), area);
    f.render_widget(
        Paragraph::new(hint.to_string())
            .alignment(Alignment::Center)
            .style(theme::dim())
            .wrap(Wrap { trim: true }),
        inner.inner(ratatui::layout::Margin::new(2, 0)),
    );
}

/// Title fragment showing the ticker filter, with a cursor while it is being edited.
pub(crate) fn filter_label(filter: &str, editing: bool) -> String {
    match (filter.is_empty(), editing) {
        (_, true) => format!(" · filter: {filter}▏"),
        (false, false) => format!(" · filter: {filter}"),
        (true, false) => String::new(),
    }
}
