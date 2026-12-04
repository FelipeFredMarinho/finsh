use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table};
use rust_decimal::Decimal;

use super::{empty, pnl_cell, right, theme};
use crate::app::App;
use crate::num::{fmt_fixed, fmt_money, fmt_pct, fmt_qty, fmt_signed_money};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let positions = app.visible_positions();
    if positions.is_empty() {
        let hint = if app.data.report.positions.is_empty() {
            "No positions yet. Press a to add a transaction, or import a B3 export in tab 6."
        } else {
            "All positions are closed. Press z to show them."
        };
        return empty(f, area, "Positions", hint);
    }

    let total_value: Decimal = positions
        .iter()
        .filter(|p| p.is_open())
        .map(|p| p.market_value())
        .sum();
    let total_cost: Decimal = positions
        .iter()
        .filter(|p| p.is_open())
        .map(|p| p.total_cost)
        .sum();
    let total_divs: Decimal = positions.iter().map(|p| p.dividends).sum();
    let open = positions.iter().filter(|p| p.is_open()).count();

    let rows: Vec<Row> = positions
        .iter()
        .map(|p| {
            let weight = if total_value.is_zero() || !p.is_open() {
                Decimal::ZERO
            } else {
                p.market_value() / total_value * Decimal::ONE_HUNDRED
            };
            let style = if p.is_open() {
                ratatui::style::Style::new()
            } else {
                theme::dim()
            };
            let stale = app.data.report.warnings_for(&p.ticker).next().is_some();
            let ticker = if stale {
                format!("{} ⚠", p.ticker)
            } else {
                p.ticker.clone()
            };
            Row::new(vec![
                ticker.bold().into(),
                Cell::from(p.class.label())
                    .style(ratatui::style::Style::new().fg(theme::class_color(p.class))),
                right(fmt_qty(p.quantity)),
                right(fmt_money(p.avg_price())),
                right(p.last_price.map_or("—".into(), fmt_money)),
                pnl_cell(p.day_change_pct(), fmt_pct),
                right(fmt_money(p.market_value())),
                pnl_cell(p.unrealized(), fmt_signed_money),
                pnl_cell(p.unrealized_pct(), fmt_pct),
                right(fmt_fixed(weight, 1) + "%"),
                pnl_cell(
                    (!p.realized.is_zero()).then_some(p.realized),
                    fmt_signed_money,
                ),
                right(fmt_money(p.dividends)),
            ])
            .style(style)
        })
        .collect();

    let total_pnl = total_value - total_cost;
    let total_pct = (!total_cost.is_zero()).then(|| total_pnl / total_cost * Decimal::ONE_HUNDRED);
    let footer = Row::new(vec![
        "Total".bold().into(),
        "".into(),
        "".into(),
        right(fmt_money(total_cost)).dim(),
        "".into(),
        "".into(),
        right(fmt_money(total_value)).bold(),
        pnl_cell(Some(total_pnl), fmt_signed_money),
        pnl_cell(total_pct, fmt_pct),
        "".into(),
        pnl_cell(Some(app.data.report.realized()), fmt_signed_money),
        right(fmt_money(total_divs)),
    ])
    .top_margin(1);

    let header = Row::new(vec![
        "Ticker".into(),
        "Class".into(),
        right("Qty"),
        right("Avg price"),
        right("Price"),
        right("Day"),
        right("Value"),
        right("P&L"),
        right("P&L %"),
        right("Weight"),
        right("Realized"),
        right("Dividends"),
    ])
    .style(theme::dim());

    let widths = [
        Constraint::Length(9),
        Constraint::Length(6),
        Constraint::Length(8),
        Constraint::Length(13),
        Constraint::Length(12),
        Constraint::Length(8),
        Constraint::Length(15),
        Constraint::Length(15),
        Constraint::Length(9),
        Constraint::Length(7),
        Constraint::Length(14),
        Constraint::Length(13),
    ];

    let warnings = app.data.report.warnings.len();
    let mut title = vec![Span::styled(
        format!(
            " Positions · {open} open · sorted by {} ",
            app.pos_sort.label()
        ),
        theme::header(),
    )];
    if warnings > 0 {
        title.push(Span::styled(
            format!(" ⚠ {warnings} warnings (w) "),
            theme::warning(),
        ));
    }
    let table = Table::new(rows, widths)
        .header(header)
        .footer(footer)
        .block(
            ratatui::widgets::Block::bordered()
                .title(Line::from(title))
                .border_style(theme::dim()),
        )
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    f.render_stateful_widget(table, area, &mut app.positions.state);
}
