use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Stylize;
use ratatui::widgets::{Cell, Row, Table};

use super::{block, empty, filter_label, right, theme};
use crate::app::App;
use crate::domain::model::TxKind;
use crate::num::{fmt_date, fmt_money, fmt_qty};

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let txs = app.visible_txs();
    let title = format!(
        "Transactions · {}{}",
        txs.len(),
        filter_label(&app.txs.filter, app.txs.editing)
    );
    if txs.is_empty() {
        let hint = if app.txs.filter.is_empty() {
            "No transactions yet. Press a to add one, or import a B3 export in tab 6."
        } else {
            "No transactions match the filter. Press Esc to clear it."
        };
        return empty(f, area, &title, hint);
    }

    let rows: Vec<Row> = txs
        .iter()
        .map(|t| {
            let (kind_style, total) = match t.kind {
                TxKind::Buy => (theme::positive(), Some(t.quantity * t.price + t.fees)),
                TxKind::Sell => (theme::negative(), Some(t.quantity * t.price - t.fees)),
                TxKind::Bonus => (theme::warning(), Some(t.quantity * t.price)),
                TxKind::Split | TxKind::Grouping => (theme::warning(), None),
            };
            let price = match t.kind {
                TxKind::Split | TxKind::Grouping => "—".to_string(),
                _ => fmt_money(t.price),
            };
            Row::new(vec![
                fmt_date(t.date).into(),
                t.ticker.clone().bold().into(),
                Cell::from(t.kind.label()).style(kind_style),
                right(fmt_qty(t.quantity)),
                right(price),
                right(if t.fees.is_zero() {
                    "—".into()
                } else {
                    fmt_money(t.fees)
                }),
                right(total.map_or("—".into(), fmt_money)),
                t.broker.clone().into(),
                Cell::from(t.note.clone()).style(theme::dim()),
            ])
        })
        .collect();

    let header = Row::new(vec![
        "Date".into(),
        "Ticker".into(),
        "Type".into(),
        right("Qty"),
        right("Price"),
        right("Fees"),
        right("Total"),
        "Broker".into(),
        "Note".into(),
    ])
    .style(theme::dim());
    let widths = [
        Constraint::Length(10),
        Constraint::Length(8),
        Constraint::Length(13),
        Constraint::Length(9),
        Constraint::Length(13),
        Constraint::Length(10),
        Constraint::Length(15),
        Constraint::Length(18),
        Constraint::Fill(1),
    ];
    let table = Table::new(rows, widths)
        .header(header)
        .block(block(title))
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    f.render_stateful_widget(table, area, &mut app.txs.state);
}
