use chrono::{Local, Months};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Stylize;
use ratatui::widgets::{Row, Table};
use rust_decimal::Decimal;

use super::{block, empty, filter_label, right, theme};
use crate::app::App;
use crate::num::{fmt_date, fmt_money};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let divs = app.visible_divs();
    let year_ago = Local::now().date_naive() - Months::new(12);
    let total: Decimal = divs.iter().map(|d| d.net()).sum();
    let last_12m: Decimal = divs
        .iter()
        .filter(|d| d.pay_date > year_ago)
        .map(|d| d.net())
        .sum();
    let title = format!(
        "Dividends · {} total · {} last 12 months{}",
        fmt_money(total),
        fmt_money(last_12m),
        filter_label(&app.divs.filter, app.divs.editing)
    );
    if divs.is_empty() {
        let hint = if app.divs.filter.is_empty() {
            "No dividends yet. Press a to add one, or import B3's Movimentação export in tab 6."
        } else {
            "Nothing matches the filter. Press Esc to clear it."
        };
        return empty(f, area, &title, hint);
    }

    let rows: Vec<Row> = divs
        .iter()
        .map(|d| {
            Row::new(vec![
                fmt_date(d.pay_date).into(),
                d.ticker.clone().bold().into(),
                d.kind.label().into(),
                right(fmt_money(d.gross)),
                right(if d.tax.is_zero() {
                    "—".into()
                } else {
                    fmt_money(d.tax)
                }),
                right(fmt_money(d.net())).style(theme::positive()),
            ])
        })
        .collect();
    let header = Row::new(vec![
        "Pay date".into(),
        "Ticker".into(),
        "Type".into(),
        right("Gross"),
        right("Tax"),
        right("Net"),
    ])
    .style(theme::dim());
    let widths = [
        Constraint::Length(10),
        Constraint::Length(8),
        Constraint::Length(11),
        Constraint::Length(14),
        Constraint::Length(12),
        Constraint::Length(14),
    ];
    let table = Table::new(rows, widths)
        .header(header)
        .block(block(title))
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    f.render_stateful_widget(table, area, &mut app.divs.state);
}
