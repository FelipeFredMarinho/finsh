use std::collections::BTreeMap;

use chrono::{Datelike, Local, Months, NaiveDate};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Bar, BarChart, BarGroup, Paragraph, Row, Table};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::{block, pnl_cell, right, theme};
use crate::app::App;
use crate::domain::fixed_income::Status;
use crate::domain::model::AssetClass;
use crate::num::{fmt_money, fmt_pct, fmt_signed_money};

struct Totals {
    equity: Decimal,
    invested: Decimal,
    realized: Decimal,
    dividends_12m: Decimal,
    fixed_income: Decimal,
}

fn totals(app: &App, today: NaiveDate) -> Totals {
    let d = &app.data;
    let mut fixed_income = Decimal::ZERO;
    let mut fi_cost = Decimal::ZERO;
    let mut fi_realized = Decimal::ZERO;
    for (f, v) in d.fis.iter().zip(&d.fi_values) {
        if v.status == Status::Redeemed {
            fi_realized += v.gross - f.principal;
        } else {
            fixed_income += v.gross;
            fi_cost += f.principal;
        }
    }
    let year_ago = today - Months::new(12);
    Totals {
        equity: d.report.market_value() + fixed_income,
        invested: d.report.invested() + fi_cost,
        realized: d.report.realized() + fi_realized,
        dividends_12m: d
            .divs
            .iter()
            .filter(|x| x.pay_date > year_ago)
            .map(|x| x.net())
            .sum(),
        fixed_income,
    }
}

fn card(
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

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let today = Local::now().date_naive();
    let t = totals(app, today);

    let [cards, middle, chart] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Fill(1),
        Constraint::Length(11),
    ])
    .areas(area);

    let c: [Rect; 4] = Layout::horizontal([Constraint::Fill(1); 4]).areas(cards);
    let gain = t.equity - t.invested;
    let gain_pct = (!t.invested.is_zero()).then(|| gain / t.invested * Decimal::ONE_HUNDRED);
    card(
        f,
        c[0],
        "Equity",
        fmt_money(t.equity),
        theme::accent(),
        Some(format!("invested {}", fmt_money(t.invested))),
    );
    card(
        f,
        c[1],
        "Unrealized P&L",
        fmt_signed_money(gain),
        theme::pnl(Some(gain)),
        gain_pct.map(fmt_pct),
    );
    card(
        f,
        c[2],
        "Realized P&L",
        fmt_signed_money(t.realized),
        theme::pnl(Some(t.realized)),
        Some("sales + redemptions".into()),
    );
    card(
        f,
        c[3],
        "Dividends · 12 months",
        fmt_money(t.dividends_12m),
        theme::positive(),
        Some("net of tax".into()),
    );

    let [alloc, top] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Fill(1)]).areas(middle);
    draw_allocation(f, alloc, app, &t);
    draw_top_positions(f, top, app, t.equity);
    draw_dividend_chart(f, chart, app, today);
}

fn draw_allocation(f: &mut Frame, area: Rect, app: &App, t: &Totals) {
    let mut by_class: Vec<(String, Decimal)> = AssetClass::ALL
        .iter()
        .map(|c| {
            let v = app
                .data
                .report
                .open()
                .filter(|p| p.class == *c)
                .map(|p| p.market_value())
                .sum();
            (c.label().to_string(), v)
        })
        .collect();
    by_class.push(("Fixed income".into(), t.fixed_income));
    by_class.retain(|(_, v)| !v.is_zero());

    let inner_w = area.width.saturating_sub(2) as usize;
    let bar_w = inner_w.saturating_sub(12 + 17 + 8 + 2);
    let lines: Vec<Line> = if by_class.is_empty() {
        vec![Line::styled(
            "Nothing invested yet — add a transaction (2 → a) or import from B3 (6).",
            theme::dim(),
        )]
    } else {
        by_class
            .iter()
            .map(|(label, v)| {
                let pct = if t.equity.is_zero() {
                    Decimal::ZERO
                } else {
                    v / t.equity * Decimal::ONE_HUNDRED
                };
                let filled = (pct.to_f64().unwrap_or(0.0) / 100.0 * bar_w as f64).round() as usize;
                Line::from(vec![
                    Span::raw(format!("{label:<12}")),
                    Span::raw(format!("{:>17}", fmt_money(*v))),
                    Span::styled(
                        format!("{:>7} ", crate::num::fmt_fixed(pct, 1) + "%"),
                        theme::dim(),
                    ),
                    Span::styled("█".repeat(filled), theme::accent()),
                    Span::styled("░".repeat(bar_w.saturating_sub(filled)), theme::dim()),
                ])
            })
            .collect()
    };
    f.render_widget(Paragraph::new(lines).block(block("Allocation")), area);
}

fn draw_top_positions(f: &mut Frame, area: Rect, app: &App, equity: Decimal) {
    let mut open: Vec<_> = app.data.report.open().collect();
    open.sort_by_key(|p| std::cmp::Reverse(p.market_value()));
    let rows = open
        .iter()
        .take(area.height.saturating_sub(3) as usize)
        .map(|p| {
            let weight = if equity.is_zero() {
                Decimal::ZERO
            } else {
                p.market_value() / equity * Decimal::ONE_HUNDRED
            };
            Row::new(vec![
                p.ticker.clone().bold().into(),
                right(fmt_money(p.market_value())),
                right(crate::num::fmt_fixed(weight, 1) + "%"),
                pnl_cell(p.day_change_pct(), fmt_pct),
                pnl_cell(p.unrealized_pct(), fmt_pct),
            ])
        });
    let header = Row::new(vec![
        "Ticker".into(),
        right("Value"),
        right("Weight"),
        right("Day"),
        right("P&L"),
    ])
    .style(theme::dim());
    let widths = [
        Constraint::Length(8),
        Constraint::Fill(1),
        Constraint::Length(7),
        Constraint::Length(8),
        Constraint::Length(9),
    ];
    f.render_widget(
        Table::new(rows, widths)
            .header(header)
            .block(block("Largest positions")),
        area,
    );
}

fn draw_dividend_chart(f: &mut Frame, area: Rect, app: &App, today: NaiveDate) {
    let first =
        NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today) - Months::new(11);
    let mut months: BTreeMap<NaiveDate, Decimal> = (0..12)
        .map(|i| (first + Months::new(i), Decimal::ZERO))
        .collect();
    for d in &app.data.divs {
        if let Some(month) = NaiveDate::from_ymd_opt(d.pay_date.year(), d.pay_date.month(), 1)
            && let Some(v) = months.get_mut(&month)
        {
            *v += d.net();
        }
    }
    let bars: Vec<Bar> = months
        .iter()
        .map(|(m, v)| {
            let reais = v.round().to_u64().unwrap_or(0);
            let text = if reais >= 10_000 {
                format!("{}k", reais / 1000)
            } else {
                reais.to_string()
            };
            Bar::new(reais)
                .label(Line::from(m.format("%m/%y").to_string()))
                .text_value(text)
        })
        .collect();
    let bar_width = (area.width.saturating_sub(2) / 12)
        .saturating_sub(1)
        .clamp(3, 9);
    let chart = BarChart::default()
        .block(block("Dividends per month (R$, net)"))
        .data(BarGroup::new(bars))
        .bar_width(bar_width)
        .bar_gap(1)
        .bar_style(theme::positive())
        .value_style(theme::positive().reversed());
    f.render_widget(chart, area);
}
