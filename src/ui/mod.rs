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
    let market = if app.quotes_pending || app.rates_pending || app.proventos_pending {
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
        Tab::Positions if app.detail_txs.selected().is_some() => {
            "↵ edit transaction · d delete · j/k move · Esc unselect · ←→ previous/next position"
        }
        Tab::Positions if app.detail.is_some() => {
            "Esc back · ←→ previous/next · j/k transactions · t all transactions · a add tx · v add dividend · e edit asset"
        }
        Tab::Positions => {
            "↵ details · c chart · t transactions · a add tx · v add dividend · e edit asset · s sort · z closed · w warnings"
        }
        Tab::Transactions => "a add · e edit · d delete · / filter · Esc clear filter · ? help",
        Tab::Dividends if app.upcoming_focus => {
            "j/k move through upcoming · u / Esc back to payments · ←→ chart year · ? help"
        }
        Tab::Dividends => {
            "u upcoming · ←→ chart year · a add · e edit · d delete · / filter · Esc clear filter · ? help"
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

/// A bordered box with one big value and an optional dim line under it.
pub(crate) fn card(
    f: &mut Frame,
    area: Rect,
    title: &str,
    value: String,
    style: ratatui::style::Style,
    sub: Option<String>,
) {
    let mut lines = vec![Line::styled(value, style.bold())];
    if let Some(s) = sub {
        lines.push(Line::styled(s, theme::dim()));
    }
    f.render_widget(Paragraph::new(lines).block(block(title)), area);
}

pub(crate) fn block(title: impl Into<String>) -> Block<'static> {
    Block::bordered()
        .title(Span::styled(format!(" {} ", title.into()), theme::header()))
        .border_style(theme::dim())
}

/// How a transaction shows in tables: type color, price column and total.
pub(crate) fn tx_display(
    t: &crate::domain::model::Transaction,
) -> (ratatui::style::Style, String, Option<Decimal>) {
    use crate::domain::model::TxKind;
    match t.kind {
        TxKind::Buy => (
            theme::positive(),
            crate::num::fmt_money(t.price),
            Some(t.quantity * t.price + t.fees),
        ),
        TxKind::Sell => (
            theme::negative(),
            crate::num::fmt_money(t.price),
            Some(t.quantity * t.price - t.fees),
        ),
        TxKind::Bonus => (
            theme::warning(),
            crate::num::fmt_money(t.price),
            Some(t.quantity * t.price),
        ),
        TxKind::Split | TxKind::Grouping => (theme::warning(), "—".into(), None),
        TxKind::Conversion => (
            theme::accent(),
            format!("← {}", t.from_ticker.as_deref().unwrap_or("?")),
            None,
        ),
    }
}

/// A table column: its width and how early it goes when the table doesn't fit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Col {
    pub width: Constraint,
    /// Narrowest width worth showing (the full width for fixed columns).
    pub min: u16,
    /// Columns go from the highest number down when space runs out; 0 always stays.
    pub drop: u8,
}

/// A fixed-width column.
pub(crate) const fn col(width: u16, drop: u8) -> Col {
    Col {
        width: Constraint::Length(width),
        min: width,
        drop,
    }
}

/// A column that takes the leftover width, shown while it gets at least `min`.
pub(crate) const fn fill(min: u16, drop: u8) -> Col {
    Col {
        width: Constraint::Fill(1),
        min,
        drop,
    }
}

/// Which columns to show in a bordered table `width` cells wide. Rather than letting the layout
/// squeeze every column (which cut dates like 07/06/2022 to 07/06/20), the least important
/// columns are left out until the rest fit at full width.
pub(crate) fn fit(width: u16, cols: &[Col]) -> Vec<bool> {
    // Borders and the "▶ " selection marker.
    const OVERHEAD: u16 = 4;
    let mut keep = vec![true; cols.len()];
    loop {
        let shown: Vec<&Col> = cols
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(c, _)| c)
            .collect();
        let need: u16 = shown.iter().map(|c| c.min).sum::<u16>()
            + shown.len().saturating_sub(1) as u16
            + OVERHEAD;
        if need <= width {
            return keep;
        }
        let next = (0..cols.len())
            .filter(|&i| keep[i] && cols[i].drop > 0)
            .max_by_key(|&i| (cols[i].drop, i));
        match next {
            Some(i) => keep[i] = false,
            None => return keep,
        }
    }
}

/// The items of the columns being shown.
pub(crate) fn pick<T>(items: Vec<T>, keep: &[bool]) -> Vec<T> {
    items
        .into_iter()
        .zip(keep)
        .filter(|(_, k)| **k)
        .map(|(t, _)| t)
        .collect()
}

/// Constraints of the columns being shown.
pub(crate) fn widths(cols: &[Col], keep: &[bool]) -> Vec<Constraint> {
    pick(cols.iter().map(|c| c.width).collect(), keep)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_tables_drop_columns_instead_of_squeezing() {
        let cols = [col(10, 0), col(8, 0), col(15, 2), col(13, 1), fill(10, 3)];
        // 10+8+15+13+10 + 4 gaps + 4 overhead = 64
        assert_eq!(fit(64, &cols), [true; 5]);
        assert_eq!(
            fit(63, &cols),
            [true, true, true, true, false],
            "fill goes first"
        );
        assert_eq!(fit(50, &cols), [true, true, false, true, false]);
        assert_eq!(
            fit(10, &cols),
            [true, true, false, false, false],
            "drop 0 always stays"
        );
        assert_eq!(
            pick(vec!['a', 'b', 'c', 'd', 'e'], &fit(50, &cols)),
            ['a', 'b', 'd']
        );
    }
}
