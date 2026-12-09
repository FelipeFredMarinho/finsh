use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::widgets::{Cell, Row, Table};

use super::{block, col, empty, fill, filter_label, fit, pick, right, theme, widths};
use crate::app::App;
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

    // Date, ticker, type, quantity and total always show; the rest go as the screen narrows.
    let cols = [
        col(10, 0),
        col(8, 0),
        col(13, 0),
        col(9, 0),
        col(13, 3),
        col(10, 4),
        col(15, 0),
        fill(12, 5),
        fill(12, 6),
    ];
    let keep = fit(area.width, &cols);
    let rows: Vec<Row> = txs
        .iter()
        .map(|t| {
            let (kind_style, price, total) = super::tx_display(t);
            Row::new(pick(
                vec![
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
                ],
                &keep,
            ))
        })
        .collect();

    let header = Row::new(pick(
        vec![
            "Date".into(),
            "Ticker".into(),
            "Type".into(),
            right("Qty"),
            right("Price"),
            right("Fees"),
            right("Total"),
            "Broker".into(),
            "Note".into(),
        ],
        &keep,
    ))
    .style(theme::dim());
    let table = Table::new(rows, widths(&cols, &keep))
        .header(header)
        .block(block(title))
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    f.render_stateful_widget(table, area, &mut app.txs.state);
}
