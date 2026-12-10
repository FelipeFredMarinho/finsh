use std::collections::BTreeMap;

use chrono::{Datelike, Local, Months, NaiveDate};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Bar, BarChart, BarGroup, Cell, Paragraph, Row, Table};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::{block, card, col, fill, fit, pick, pnl_cell, right, theme, widths};
use crate::app::App;
use crate::domain::fixed_income::Status;
use crate::domain::model::AssetClass;
use crate::num::{fmt_money, fmt_pct, fmt_qty, fmt_signed_money};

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

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let today = Local::now().date_naive();
    let t = totals(app, today);

    let [cards, alloc, top, chart] = Layout::vertical([
        Constraint::Length(4),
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
        Some({
            let due: Decimal = app
                .data
                .upcoming
                .iter()
                .filter(|u| u.status != crate::domain::portfolio::UpcomingStatus::IfHeld)
                .map(|u| u.net)
                .sum();
            if due.is_zero() {
                "net of tax".into()
            } else {
                format!("{} to receive", fmt_money(due))
            }
        }),
    );

    draw_allocation(f, alloc, app, &t);
    draw_top_positions(f, top, app, t.equity);
    draw_dividend_chart(f, chart, app, today);
}

/// Splits `width` cells among `values` proportionally (largest remainder), giving every
/// non-zero bucket at least one cell so small classes stay visible.
fn split_cells(values: &[f64], width: usize) -> Vec<usize> {
    let total: f64 = values.iter().sum();
    if total <= 0.0 || width == 0 {
        return vec![0; values.len()];
    }
    let exact: Vec<f64> = values.iter().map(|v| v / total * width as f64).collect();
    let mut cells: Vec<usize> = exact
        .iter()
        .map(|e| {
            if *e > 0.0 {
                (e.floor() as usize).max(1)
            } else {
                0
            }
        })
        .collect();
    // Hand out the leftover cells by largest fractional part.
    let mut order: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
    order.sort_by(|&a, &b| (exact[b] - exact[b].floor()).total_cmp(&(exact[a] - exact[a].floor())));
    for &i in order.iter().cycle() {
        if cells.iter().sum::<usize>() >= width {
            break;
        }
        cells[i] += 1;
    }
    while cells.iter().sum::<usize>() > width {
        // Take back from the largest bucket.
        let i = (0..cells.len()).max_by_key(|&i| cells[i]).unwrap_or(0);
        cells[i] -= 1;
    }
    cells
}

fn draw_allocation(f: &mut Frame, area: Rect, app: &App, t: &Totals) {
    let mut buckets: Vec<(String, Decimal, Color)> = AssetClass::ALL
        .iter()
        .map(|c| {
            let v = app
                .data
                .report
                .open()
                .filter(|p| p.class == *c)
                .map(|p| p.market_value())
                .sum();
            (c.label().to_string(), v, theme::class_color(*c))
        })
        .collect();
    buckets.push((
        "Fixed income".into(),
        t.fixed_income,
        theme::fixed_income_color(),
    ));
    buckets.retain(|(_, v, _)| !v.is_zero());
    buckets.sort_by_key(|(_, v, _)| std::cmp::Reverse(*v));

    if buckets.is_empty() {
        let hint = Line::styled(
            "Nothing invested yet — add a transaction (2 → a) or import from B3 (6).",
            theme::dim(),
        );
        f.render_widget(Paragraph::new(hint).block(block("Allocation")), area);
        return;
    }

    let width = area.width.saturating_sub(2) as usize;
    let values: Vec<f64> = buckets
        .iter()
        .map(|(_, v, _)| v.to_f64().unwrap_or(0.0))
        .collect();
    let bar = Line::from(
        buckets
            .iter()
            .zip(split_cells(&values, width))
            .map(|((_, _, color), n)| Span::styled("█".repeat(n), Style::new().fg(*color)))
            .collect::<Vec<_>>(),
    );

    let pct = |v: Decimal| {
        let p = if t.equity.is_zero() {
            Decimal::ZERO
        } else {
            v / t.equity * Decimal::ONE_HUNDRED
        };
        crate::num::fmt_fixed(p, 1) + "%"
    };
    // Legend with amounts when it fits on one line, percentages only otherwise.
    let legend = |with_value: bool| {
        let mut spans = Vec::new();
        for (i, (label, v, color)) in buckets.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw("   "));
            }
            spans.push(Span::styled("■ ", Style::new().fg(*color)));
            spans.push(Span::raw(format!("{label} ")));
            spans.push(Span::styled(pct(*v), Style::new().bold()));
            if with_value {
                spans.push(Span::styled(format!(" {}", fmt_money(*v)), theme::dim()));
            }
        }
        Line::from(spans)
    };
    let full = legend(true);
    let legend = if full.width() <= width {
        full
    } else {
        legend(false)
    };
    f.render_widget(
        Paragraph::new(vec![bar, legend]).block(block("Allocation")),
        area,
    );
}

struct Item {
    name: String,
    /// Shares held; none for fixed income and group totals.
    qty: Option<Decimal>,
    avg: Option<Decimal>,
    price: Option<Decimal>,
    value: Decimal,
    day: Option<Decimal>,
    pnl: Option<Decimal>,
    pnl_pct: Option<Decimal>,
}

impl Item {
    fn of(p: &crate::domain::portfolio::Position) -> Item {
        Item {
            name: p.ticker.clone(),
            qty: Some(p.quantity),
            avg: Some(p.avg_price()),
            price: p.last_price,
            value: p.market_value(),
            day: p.day_change_pct(),
            pnl: p.unrealized(),
            pnl_pct: p.unrealized_pct(),
        }
    }
}

struct Group {
    label: &'static str,
    color: Color,
    value: Decimal,
    items: Vec<Item>,
}

/// Open positions (and active fixed income) grouped by class, biggest group and item first.
fn groups(app: &App) -> Vec<Group> {
    let mut groups: Vec<Group> = AssetClass::ALL
        .iter()
        .map(|c| {
            let items = app
                .data
                .report
                .open()
                .filter(|p| p.class == *c)
                .map(Item::of)
                .collect();
            Group {
                label: c.label(),
                color: theme::class_color(*c),
                value: Decimal::ZERO,
                items,
            }
        })
        .collect();
    let fixed = app
        .data
        .fis
        .iter()
        .zip(&app.data.fi_values)
        .filter(|(_, v)| v.status != Status::Redeemed)
        .map(|(f, v)| Item {
            name: f.name.clone(),
            qty: None,
            avg: None,
            price: None,
            value: v.gross,
            day: None,
            pnl: Some(v.gross - f.principal),
            pnl_pct: (!f.principal.is_zero())
                .then(|| (v.gross - f.principal) / f.principal * Decimal::ONE_HUNDRED),
        })
        .collect();
    groups.push(Group {
        label: "Fixed income",
        color: theme::fixed_income_color(),
        value: Decimal::ZERO,
        items: fixed,
    });
    groups.retain(|g| !g.items.is_empty());
    for g in &mut groups {
        g.items.sort_by_key(|i| std::cmp::Reverse(i.value));
        g.value = g.items.iter().map(|i| i.value).sum();
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.value));
    groups
}

/// Largest `k` such that every group header plus up to `k` items per group fits in `rows`.
fn items_per_group(groups: &[Group], rows: usize) -> usize {
    let most = groups.iter().map(|g| g.items.len()).max().unwrap_or(0);
    (0..=most)
        .rev()
        .find(|&k| {
            groups
                .iter()
                .map(|g| 1 + g.items.len().min(k))
                .sum::<usize>()
                <= rows
        })
        .unwrap_or(0)
}

fn draw_top_positions(f: &mut Frame, area: Rect, app: &App, equity: Decimal) {
    let weight = |v: Decimal| {
        if equity.is_zero() {
            Decimal::ZERO
        } else {
            v / equity * Decimal::ONE_HUNDRED
        }
    };
    // Name, value and P&L always show; on narrow screens the day change, weight and bars go
    // before quantity, average and price.
    const BAR: usize = 6;
    let cols = [
        col(18, 0),
        col(9, 3),
        col(12, 4),
        col(12, 5),
        col(15, 0),
        col(7, 7),
        fill(4, 6),
        col(9, 8),
        col(15, 0),
        col(9, 2),
    ];
    let keep = fit(area.width, &cols);
    // Bars fill the leftover width, the biggest row (a class total when grouped) getting all of
    // it: everything but the other shown columns, their gaps, the borders and a spare cell.
    let others: u16 = cols
        .iter()
        .zip(&keep)
        .enumerate()
        .filter(|(i, (_, k))| **k && *i != BAR)
        .map(|(_, (c, _))| c.min + 1)
        .sum();
    let bar_w = area.width.saturating_sub(others + 3).max(4) as f64;
    let biggest = if app.top_by_class {
        groups(app).first().map(|g| g.value)
    } else {
        app.data.report.open().map(|p| p.market_value()).max()
    }
    .unwrap_or_default();
    let bar = |v: Decimal, color: Color| {
        let ratio = if biggest.is_zero() {
            0.0
        } else {
            (v / biggest).to_f64().unwrap_or(0.0)
        };
        let n = (ratio * bar_w).round() as usize;
        Cell::from(Span::styled("▆".repeat(n), Style::new().fg(color)))
    };
    let row = |name: Cell<'static>, i: &Item, color: Color| {
        Row::new(pick(
            vec![
                name,
                right(i.qty.map_or(String::new(), fmt_qty)),
                right(i.avg.map_or(String::new(), fmt_money)),
                right(i.price.map_or(String::new(), fmt_money)),
                right(fmt_money(i.value)),
                right(crate::num::fmt_fixed(weight(i.value), 1) + "%"),
                bar(i.value, color),
                pnl_cell(i.day, fmt_pct),
                pnl_cell(i.pnl, fmt_signed_money),
                pnl_cell(i.pnl_pct, fmt_pct),
            ],
            &keep,
        ))
    };
    let capacity = area.height.saturating_sub(3) as usize;

    let (title, rows): (&str, Vec<Row>) = if app.top_by_class {
        let groups = groups(app);
        let k = items_per_group(&groups, capacity);
        let mut rows = Vec::new();
        for g in &groups {
            let pnl: Decimal = g.items.iter().filter_map(|i| i.pnl).sum();
            let cost = g.value - pnl;
            let total = Item {
                name: g.label.to_string(),
                qty: None,
                avg: None,
                price: None,
                value: g.value,
                day: None,
                pnl: Some(pnl),
                pnl_pct: (!cost.is_zero()).then(|| pnl / cost * Decimal::ONE_HUNDRED),
            };
            let name = Line::from(vec![
                Span::styled("■ ", Style::new().fg(g.color)),
                Span::raw(g.label),
            ]);
            rows.push(row(name.into(), &total, g.color).bold());
            for i in g.items.iter().take(k) {
                rows.push(row(format!("  {}", i.name).into(), i, g.color));
            }
            if g.items.len() > k {
                rows.push(Row::new(pick(
                    vec![Cell::from(format!("  … {} more", g.items.len() - k)).style(theme::dim())],
                    &keep,
                )));
            }
        }
        rows.truncate(capacity);
        ("Largest positions · by class", rows)
    } else {
        let mut open: Vec<_> = app.data.report.open().collect();
        open.sort_by_key(|p| std::cmp::Reverse(p.market_value()));
        let rows = open
            .iter()
            .take(capacity)
            .map(|p| {
                row(
                    p.ticker.clone().bold().into(),
                    &Item::of(p),
                    theme::class_color(p.class),
                )
            })
            .collect();
        ("Largest positions", rows)
    };

    let header = Row::new(pick(
        vec![
            "Name".into(),
            right("Qty"),
            right("Avg price"),
            right("Price"),
            right("Value"),
            right("Weight"),
            "".into(),
            right("Day"),
            right("P&L"),
            right("P&L %"),
        ],
        &keep,
    ))
    .style(theme::dim());
    let other = if app.top_by_class {
        "overall"
    } else {
        "by class"
    };
    f.render_widget(
        Table::new(rows, widths(&cols, &keep)).header(header).block(
            block(title)
                .title_bottom(Line::styled(format!(" c: {other} "), theme::dim()).right_aligned()),
        ),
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

#[cfg(test)]
mod tests {
    use super::split_cells;

    #[test]
    fn split_cells_fills_width_and_keeps_small_buckets() {
        assert_eq!(split_cells(&[50.0, 50.0], 10), vec![5, 5]);
        let c = split_cells(&[1000.0, 1.0], 20);
        assert_eq!(c.iter().sum::<usize>(), 20);
        assert_eq!(c[1], 1, "tiny bucket still gets a cell");
        assert_eq!(split_cells(&[3.0, 3.0, 3.0], 10).iter().sum::<usize>(), 10);
        assert_eq!(split_cells(&[0.0, 5.0], 8), vec![0, 8]);
    }
}
