use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, Wrap};

use super::{block, col, fill, fit, pick, right, theme, widths};
use crate::app::App;
use crate::num::{fmt_date, fmt_money, fmt_qty};

const INSTRUCTIONS: &[&str] = &[
    "Download your history from B3's investor area (investidor.b3.com.br) → Extratos, as Excel (.xlsx) or CSV:",
    "  • Negociação   — every buy and sell executed on the exchange",
    "  • Movimentação — dividends, JCP, FII income, splits and bonus shares",
    "Importing the same file again is safe: rows already imported are skipped.",
    "B3 exports have no brokerage fees; edit a transaction to add them if you want them in the average price.",
];

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let [info, input, preview] = Layout::vertical([
        Constraint::Length(INSTRUCTIONS.len() as u16 + 2),
        Constraint::Length(3),
        Constraint::Fill(1),
    ])
    .areas(area);

    let lines: Vec<Line> = INSTRUCTIONS.iter().map(|l| Line::from(*l)).collect();
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block("Import from B3")),
        info,
    );

    let imp = &app.import;
    let path_line = if imp.editing {
        Line::from(vec![
            Span::raw(imp.path.clone()),
            Span::styled("▏", theme::accent()),
        ])
    } else if imp.path.is_empty() {
        Line::styled(
            "press Enter and type the path, e.g. ~/Downloads/negociacao-2026.xlsx",
            theme::dim(),
        )
    } else {
        Line::from(imp.path.clone())
    };
    let input_block = block("File").border_style(if imp.editing {
        theme::accent()
    } else {
        theme::dim()
    });
    f.render_widget(Paragraph::new(path_line).block(input_block), input);

    let Some(p) = app.import.preview.as_mut() else {
        return;
    };

    let mut lines = vec![
        Line::from(vec![
            Span::styled(p.kind.label(), theme::accent().bold()),
            Span::styled(format!("  {}", p.path.display()), theme::dim()),
        ]),
        Line::from(vec![
            Span::styled(
                format!("{} new transactions", p.txs.len()),
                theme::positive(),
            ),
            Span::raw(" · "),
            Span::styled(format!("{} new dividends", p.divs.len()), theme::positive()),
            Span::raw(" · "),
            Span::styled(format!("{} already imported", p.duplicates), theme::dim()),
        ]),
    ];
    if !p.auctions.is_empty() {
        lines.push(Line::styled(
            format!(
                "{} fraction auction payments will price fraction sales from earlier files",
                p.auctions.len()
            ),
            theme::accent(),
        ));
    }
    if !p.skipped.is_empty() {
        lines.push(Line::styled("Skipped rows:", theme::warning()));
        for (reason, n) in &p.skipped {
            lines.push(Line::styled(format!("  {n:>4} × {reason}"), theme::dim()));
        }
    }
    let [summary, table] = Layout::vertical([
        Constraint::Length(lines.len() as u16 + 2),
        Constraint::Fill(1),
    ])
    .areas(preview);
    f.render_widget(Paragraph::new(lines).block(block("Preview")), summary);

    let cols = [
        col(10, 0),
        col(8, 0),
        col(13, 0),
        col(9, 0),
        col(14, 0),
        fill(10, 1),
    ];
    let keep = fit(table.width, &cols);
    let tx_rows = p.txs.iter().map(|t| {
        Row::new(pick(
            vec![
                fmt_date(t.date).into(),
                t.ticker.clone().bold().into(),
                t.kind.label().into(),
                right(fmt_qty(t.quantity)),
                right(fmt_money(t.price)),
                Cell::from(t.broker.clone()).style(theme::dim()),
            ],
            &keep,
        ))
    });
    let div_rows = p.divs.iter().map(|d| {
        Row::new(pick(
            vec![
                fmt_date(d.pay_date).into(),
                d.ticker.clone().bold().into(),
                d.kind.label().into(),
                right(""),
                right(fmt_money(d.gross)),
                "".into(),
            ],
            &keep,
        ))
    });
    let rows: Vec<Row> = tx_rows.chain(div_rows).collect();
    let header = Row::new(pick(
        vec![
            "Date".into(),
            "Ticker".into(),
            "Type".into(),
            right("Qty"),
            right("Price / value"),
            "Broker".into(),
        ],
        &keep,
    ))
    .style(theme::dim());
    let title = if rows.is_empty() {
        "Nothing new in this file".to_string()
    } else {
        "Will be imported — Enter to confirm, Esc to discard".to_string()
    };
    let t = Table::new(rows, widths(&cols, &keep))
        .header(header)
        .block(block(title))
        .row_highlight_style(theme::selected());
    f.render_stateful_widget(t, table, &mut p.view.state);
}
