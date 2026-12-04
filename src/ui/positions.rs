use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table};
use rust_decimal::Decimal;

use super::{empty, pnl_cell, right, theme};
use crate::app::App;
use crate::domain::model::TxKind;
use crate::num::{fmt_date, fmt_fixed, fmt_money, fmt_pct, fmt_qty, fmt_signed_money};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    if let Some(ticker) = app.detail.clone() {
        return draw_detail(f, area, app, &ticker);
    }
    let area = match app.chart_ticker() {
        Some(ticker) if app.show_chart => {
            // Table sized to its rows (header, footer, borders), capped so the chart keeps room.
            let rows = app.visible_positions().len() as u16 + 5;
            let [table, chart] = Layout::vertical([
                Constraint::Length(rows.min(area.height * 11 / 20)),
                Constraint::Fill(1),
            ])
            .areas(area);
            super::chart::position_chart(f, chart, app, &ticker);
            table
        }
        _ => area,
    };
    draw_table(f, area, app);
}

fn draw_table(f: &mut Frame, area: Rect, app: &mut App) {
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

/// Full-screen view of one position: stats, invested vs. value chart and its transactions.
fn draw_detail(f: &mut Frame, area: Rect, app: &App, ticker: &str) {
    let Some(p) = app
        .data
        .report
        .positions
        .iter()
        .find(|p| p.ticker == ticker)
    else {
        return empty(
            f,
            area,
            ticker,
            "This position no longer exists. Press Esc to go back.",
        );
    };
    let txs: Vec<_> = app.data.txs.iter().filter(|t| t.ticker == ticker).collect();
    let tx_rows = (txs.len() as u16).clamp(1, 8) + 3;
    let [stats, chart, table] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(10),
        Constraint::Length(tx_rows),
    ])
    .areas(area);

    let sep = || Span::styled("  ·  ", theme::dim());
    let label = |s: &str| Span::styled(format!("{s} "), theme::dim());
    let line1 = Line::from(vec![
        Span::styled(
            p.class.label(),
            ratatui::style::Style::new().fg(theme::class_color(p.class)),
        ),
        sep(),
        label("shares"),
        fmt_qty(p.quantity).bold(),
        sep(),
        label("avg price"),
        fmt_money(p.avg_price()).bold(),
        sep(),
        label("price"),
        p.last_price.map_or("—".into(), fmt_money).bold(),
        Span::raw(" "),
        Span::styled(
            p.day_change_pct()
                .map_or(String::new(), |d| format!("({} today)", fmt_pct(d))),
            theme::pnl(p.day_change_pct()),
        ),
    ]);
    let pnl = p.unrealized();
    let line2 = Line::from(vec![
        label("invested"),
        fmt_money(p.total_cost).bold(),
        sep(),
        label("value"),
        fmt_money(p.market_value()).bold(),
        sep(),
        label("P&L"),
        Span::styled(
            match (pnl, p.unrealized_pct()) {
                (Some(v), Some(pct)) => format!("{} ({})", fmt_signed_money(v), fmt_pct(pct)),
                (Some(v), None) => fmt_signed_money(v),
                _ => "—".into(),
            },
            theme::pnl(pnl).bold(),
        ),
        sep(),
        label("realized"),
        Span::styled(fmt_signed_money(p.realized), theme::pnl(Some(p.realized))),
        sep(),
        label("dividends"),
        Span::styled(fmt_money(p.dividends), theme::positive()),
    ]);
    let title = Line::from(vec![
        Span::styled(format!(" {ticker} "), theme::header()),
        Span::styled("← → previous/next · Esc back ", theme::dim()),
    ]);
    f.render_widget(
        ratatui::widgets::Paragraph::new(vec![line1, line2]).block(
            ratatui::widgets::Block::bordered()
                .title(title)
                .border_style(theme::dim()),
        ),
        stats,
    );

    super::chart::position_chart(f, chart, app, ticker);

    let rows: Vec<Row> = txs
        .iter()
        .map(|t| {
            let (style, total) = match t.kind {
                TxKind::Buy => (theme::positive(), Some(t.quantity * t.price + t.fees)),
                TxKind::Sell => (theme::negative(), Some(t.quantity * t.price - t.fees)),
                TxKind::Bonus => (theme::warning(), Some(t.quantity * t.price)),
                TxKind::Split | TxKind::Grouping => (theme::warning(), None),
            };
            let priced = !matches!(t.kind, TxKind::Split | TxKind::Grouping);
            Row::new(vec![
                fmt_date(t.date).into(),
                Cell::from(t.kind.label()).style(style),
                right(fmt_qty(t.quantity)),
                right(if priced {
                    fmt_money(t.price)
                } else {
                    "—".into()
                }),
                right(if t.fees.is_zero() {
                    "—".into()
                } else {
                    fmt_money(t.fees)
                }),
                right(total.map_or("—".into(), fmt_money)),
                t.broker.clone().into(),
            ])
        })
        .collect();
    let header = Row::new(vec![
        "Date".into(),
        "Type".into(),
        right("Qty"),
        right("Price"),
        right("Fees"),
        right("Total"),
        "Broker".into(),
    ])
    .style(theme::dim());
    let widths = [
        Constraint::Length(10),
        Constraint::Length(13),
        Constraint::Length(9),
        Constraint::Length(13),
        Constraint::Length(10),
        Constraint::Length(15),
        Constraint::Fill(1),
    ];
    let more = txs.len().saturating_sub(8);
    let title = if more > 0 {
        format!(
            "Transactions · {} ({more} older not shown, t: all)",
            txs.len()
        )
    } else {
        format!("Transactions · {}", txs.len())
    };
    f.render_widget(
        Table::new(rows, widths)
            .header(header)
            .block(super::block(title)),
        table,
    );
}
