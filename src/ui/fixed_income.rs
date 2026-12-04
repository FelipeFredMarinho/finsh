use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Cell, Row, Table};
use rust_decimal::Decimal;

use super::{block, empty, pnl_cell, right, theme};
use crate::app::App;
use crate::domain::fixed_income::{Source, Status};
use crate::domain::model::{FixedIncome, Indexer};
use crate::num::{fmt_date, fmt_fixed, fmt_money, fmt_pct};

fn rate_label(f: &FixedIncome) -> String {
    let r = fmt_fixed(f.rate.normalize(), f.rate.normalize().scale().min(2));
    match f.indexer {
        Indexer::Pre => format!("{r}% p.a."),
        Indexer::Cdi => format!("{r}% CDI"),
        Indexer::Ipca => format!("IPCA + {r}%"),
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let d = &app.data;
    if d.fis.is_empty() {
        return empty(
            f,
            area,
            "Fixed income",
            "No fixed income yet. Press a to add a CDB, LCI/LCA, Tesouro or debenture.",
        );
    }

    let (mut gross_sum, mut net_sum, mut cost_sum) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    let rows: Vec<Row> = d
        .fis
        .iter()
        .zip(&d.fi_values)
        .map(|(fi, v)| {
            let active = v.status != Status::Redeemed;
            if active {
                gross_sum += v.gross;
                net_sum += v.net();
                cost_sum += fi.principal;
            }
            let ret = (!fi.principal.is_zero())
                .then(|| (v.net() - fi.principal) / fi.principal * Decimal::ONE_HUNDRED);
            let marker = match v.source {
                Source::Projected => " ~",
                Source::Manual => " M",
                Source::Estimated | Source::Redeemed => "",
            };
            let status_style = match v.status {
                Status::Active => theme::positive(),
                Status::Matured => theme::warning(),
                Status::Redeemed => theme::dim(),
            };
            Row::new(vec![
                Cell::from(fi.name.clone()).bold(),
                fi.product.label().into(),
                rate_label(fi).into(),
                right(fmt_money(fi.principal)),
                fmt_date(fi.start_date).into(),
                fmt_date(fi.maturity_date).into(),
                right(format!("{}{marker}", fmt_money(v.gross))),
                right(if v.income_tax.is_zero() {
                    "—".into()
                } else {
                    fmt_money(v.income_tax)
                }),
                right(fmt_money(v.net())),
                pnl_cell(ret, fmt_pct),
                Cell::from(v.status.label()).style(status_style),
            ])
            .style(if active {
                ratatui::style::Style::new()
            } else {
                theme::dim()
            })
        })
        .collect();

    let total_ret =
        (!cost_sum.is_zero()).then(|| (net_sum - cost_sum) / cost_sum * Decimal::ONE_HUNDRED);
    let footer = Row::new(vec![
        "Total (not redeemed)".bold().into(),
        "".into(),
        "".into(),
        right(fmt_money(cost_sum)),
        "".into(),
        "".into(),
        right(fmt_money(gross_sum)).bold(),
        right(fmt_money(gross_sum - net_sum)),
        right(fmt_money(net_sum)).bold(),
        pnl_cell(total_ret, fmt_pct),
        "".into(),
    ])
    .top_margin(1);

    let header = Row::new(vec![
        "Name".into(),
        "Product".into(),
        "Rate".into(),
        right("Invested"),
        "Start".into(),
        "Maturity".into(),
        right("Gross value"),
        right("Est. IR"),
        right("Net value"),
        right("Return"),
        "Status".into(),
    ])
    .style(theme::dim());
    let widths = [
        Constraint::Fill(1),
        Constraint::Length(9),
        Constraint::Length(13),
        Constraint::Length(14),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(16),
        Constraint::Length(12),
        Constraint::Length(14),
        Constraint::Length(9),
        Constraint::Length(8),
    ];

    let cdi_until = d.rates.cdi.keys().next_back().map(|d| fmt_date(*d));
    let note = format!(
        " ~ projected with the last known rate · M manual value · CDI data until {} ",
        cdi_until.unwrap_or_else(|| "— (press r)".into())
    );
    let table = Table::new(rows, widths)
        .header(header)
        .footer(footer)
        .block(block("Fixed income").title_bottom(Line::styled(note, theme::dim())))
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    f.render_stateful_widget(table, area, &mut app.fis.state);
}
