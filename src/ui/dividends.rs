use chrono::{Datelike, Local, Months, NaiveDate};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::{block, card, col, empty, fill, filter_label, fit, pick, right, theme};
use crate::app::App;
use crate::domain::model::{AssetClass, Dividend, DividendKind};
use crate::domain::portfolio::{Upcoming, UpcomingStatus};
use crate::num::{fmt_date, fmt_fixed, fmt_money};

/// Net dividends over the windows shown in the summary cards.
#[derive(Debug, Default, PartialEq)]
struct Periods {
    this_month: Decimal,
    last_month: Decimal,
    ytd: Decimal,
    /// Same stretch of the previous year, 1 Jan through today's date a year ago.
    ytd_prev: Decimal,
    last_12m: Decimal,
    prev_year: Decimal,
    prev_year_count: usize,
    total: Decimal,
    first: Option<NaiveDate>,
}

fn periods(divs: &[&Dividend], today: NaiveDate) -> Periods {
    let month_start = today.with_day(1).unwrap_or(today);
    let last_month_start = month_start - Months::new(1);
    let year_start = NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap_or(today);
    let prev_year_start = year_start - Months::new(12);
    let year_ago = today - Months::new(12);
    let mut p = Periods::default();
    for d in divs {
        let (day, net) = (d.pay_date, d.net());
        p.total += net;
        p.first = Some(p.first.map_or(day, |f| f.min(day)));
        if day >= month_start {
            p.this_month += net;
        } else if day >= last_month_start {
            p.last_month += net;
        }
        if day >= year_start {
            p.ytd += net;
        } else if day >= prev_year_start {
            p.prev_year += net;
            p.prev_year_count += 1;
            if day <= year_ago {
                p.ytd_prev += net;
            }
        }
        if day > year_ago {
            p.last_12m += net;
        }
    }
    p
}

/// Net amount still to come from proventos whose record date has passed.
fn to_receive(upcoming: &[&Upcoming]) -> Decimal {
    upcoming
        .iter()
        .filter(|u| u.status != UpcomingStatus::IfHeld)
        .map(|u| u.net)
        .sum()
}

fn draw_summary(
    f: &mut Frame,
    area: Rect,
    divs: &[&Dividend],
    upcoming: &[&Upcoming],
    today: NaiveDate,
) {
    let p = periods(divs, today);
    let prev = today.year() - 1;
    let c: [Rect; 6] = Layout::horizontal([Constraint::Fill(1); 6]).areas(area);
    let next = upcoming
        .iter()
        .find(|u| u.status == UpcomingStatus::Entitled && u.provento.pay_date.is_some());
    let tentative: Decimal = upcoming
        .iter()
        .filter(|u| u.status == UpcomingStatus::IfHeld)
        .map(|u| u.net)
        .sum();
    let sub = match next {
        Some(u) => Some(format!(
            "next {} {}",
            u.provento.ticker,
            u.provento
                .pay_date
                .map_or(String::new(), |d| d.format("%d/%m").to_string())
        )),
        None if !tentative.is_zero() => Some(format!("{} if held", fmt_money(tentative))),
        None => Some("nothing declared".into()),
    };
    card(
        f,
        c[5],
        "To receive",
        fmt_money(to_receive(upcoming)),
        theme::accent(),
        sub,
    );
    let value = theme::positive();
    card(
        f,
        c[0],
        "This month",
        fmt_money(p.this_month),
        value,
        Some(format!("last month {}", fmt_money(p.last_month))),
    );
    card(
        f,
        c[1],
        &format!("YTD {}", today.year()),
        fmt_money(p.ytd),
        value,
        Some(format!("{prev} YTD {}", fmt_money(p.ytd_prev))),
    );
    card(
        f,
        c[2],
        "Last 12 months",
        fmt_money(p.last_12m),
        value,
        Some(format!(
            "avg {}/month",
            fmt_money(p.last_12m / Decimal::from(12))
        )),
    );
    card(
        f,
        c[3],
        &prev.to_string(),
        fmt_money(p.prev_year),
        value,
        Some(format!("{} payments", p.prev_year_count)),
    );
    card(
        f,
        c[4],
        "Since start",
        fmt_money(p.total),
        value,
        p.first
            .map(|d| format!("{} since {}", divs.len(), d.format("%m/%Y"))),
    );
}

/// Net dividends per month of `year`, split by the paying asset's class (in `AssetClass::ALL` order).
fn monthly_by_class(app: &App, divs: &[&Dividend], year: i32) -> [[Decimal; 4]; 12] {
    let mut months = [[Decimal::ZERO; 4]; 12];
    for d in divs.iter().filter(|d| d.pay_date.year() == year) {
        let class = class_of(app, &d.ticker);
        let i = AssetClass::ALL
            .iter()
            .position(|c| *c == class)
            .unwrap_or(0);
        months[d.pay_date.month0() as usize][i] += d.net();
    }
    months
}

fn class_of(app: &App, ticker: &str) -> AssetClass {
    app.data
        .asset(ticker)
        .map_or_else(|| AssetClass::guess(ticker), |a| a.class)
}

const EIGHTHS: [char; 8] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇'];

/// One stacked column, bottom row first: each cell is a glyph, the segment it shows in front
/// and the segment behind it (for cells where one segment ends and the next starts).
/// `bounds` are the cumulative segment tops in eighths of a cell.
fn column_cells(bounds: &[u32], rows: u32) -> Vec<(char, Option<usize>, Option<usize>)> {
    let total = bounds.last().copied().unwrap_or(0);
    let seg_at = |pos: u32| {
        (pos < total)
            .then(|| bounds.iter().position(|b| pos < *b))
            .flatten()
    };
    (0..rows)
        .map(|r| {
            let (bottom, top) = (r * 8, r * 8 + 7);
            match (seg_at(bottom), seg_at(top)) {
                (None, _) => (' ', None, None),
                (Some(lo), hi) if hi == Some(lo) => ('█', Some(lo), None),
                (Some(lo), hi) => {
                    let filled = (bounds[lo] - bottom) as usize;
                    (EIGHTHS[filled], Some(lo), hi)
                }
            }
        })
        .collect()
}

/// Whole reais, shortened to thousands when wide.
fn short_reais(v: Decimal) -> String {
    if v >= Decimal::from(10_000) {
        format!("{}k", fmt_fixed(v / Decimal::from(1000), 0))
    } else {
        fmt_fixed(v, 0)
    }
}

/// Dividends per month of one year as bars stacked by asset class, with a legend of where the
/// year's total came from.
fn draw_year_chart(f: &mut Frame, area: Rect, app: &App, divs: &[&Dividend], year: i32) {
    let months = monthly_by_class(app, divs, year);
    let mut by_class = [Decimal::ZERO; 4];
    for m in &months {
        for (acc, v) in by_class.iter_mut().zip(m) {
            *acc += *v;
        }
    }
    let total: Decimal = by_class.iter().sum();
    let title = Line::from(vec![
        Span::styled(
            format!(" Dividends in {year} · {} ", fmt_money(total)),
            theme::header(),
        ),
        Span::styled("← → year ", theme::dim()),
    ]);
    let outer = ratatui::widgets::Block::bordered()
        .title(title)
        .border_style(theme::dim());
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.height < 5 || inner.width < 24 {
        return;
    }

    let mut legend = Vec::new();
    for (class, v) in AssetClass::ALL.iter().zip(by_class) {
        if v.is_zero() {
            continue;
        }
        let color = theme::class_color(*class);
        legend.push(Span::styled("■ ", Style::new().fg(color)));
        legend.push(Span::raw(format!("{} ", class.label())));
        legend.push(Span::styled(fmt_money(v), Style::new().fg(color).bold()));
        legend.push(Span::styled(
            format!(" ({}%)   ", fmt_fixed(v / total * Decimal::ONE_HUNDRED, 0)),
            theme::dim(),
        ));
    }
    if legend.is_empty() {
        legend.push(Span::styled(
            format!("No dividends in {year}."),
            theme::dim(),
        ));
    }
    let [legend_area, plot, labels] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    f.render_widget(Line::from(legend), legend_area);

    let slot = inner.width / 12;
    let bar_w = slot.saturating_sub(2).clamp(1, 7);
    let left = inner.x + (inner.width - slot * 12) / 2;
    // One row stays free above the tallest bar for its value.
    let rows = plot.height.saturating_sub(1) as u32;
    let max = months
        .iter()
        .map(|m| m.iter().sum::<Decimal>())
        .max()
        .unwrap_or_default();
    let today = Local::now().date_naive();
    let buf: &mut Buffer = f.buffer_mut();
    for (i, m) in months.iter().enumerate() {
        let x = left + slot * i as u16;
        let month = NaiveDate::from_ymd_opt(year, i as u32 + 1, 1).unwrap_or(today);
        let label = month.format("%b").to_string();
        let label_style = if month > today {
            theme::dim()
        } else {
            Style::new()
        };
        let lx = x + slot.saturating_sub(label.len() as u16) / 2;
        buf.set_string(lx, labels.y, &label, label_style);

        let sum: Decimal = m.iter().sum();
        if sum.is_zero() || max.is_zero() {
            continue;
        }
        let scale = |v: Decimal| {
            (v / max * Decimal::from(rows * 8))
                .round()
                .to_u32()
                .unwrap_or(0)
        };
        let mut acc = Decimal::ZERO;
        let mut bounds: Vec<u32> = m
            .iter()
            .map(|v| {
                acc += *v;
                scale(acc)
            })
            .collect();
        // A paid month always shows at least a sliver, in the color of its top class.
        if bounds.last() == Some(&0)
            && let Some(k) = m.iter().rposition(|v| !v.is_zero())
        {
            bounds[k..].fill(1);
        }
        let color = |s: Option<usize>| s.map(|s| theme::class_color(AssetClass::ALL[s]));
        let bx = x + (slot - bar_w) / 2;
        let cells = column_cells(&bounds, rows);
        let mut top_row = None;
        for (r, (glyph, fg, bg)) in cells.into_iter().enumerate() {
            if fg.is_none() {
                continue;
            }
            let y = plot.y + plot.height - 1 - r as u16;
            top_row = Some(y);
            let mut style = Style::new().fg(color(fg).unwrap_or(Color::Reset));
            if let Some(bg) = color(bg) {
                style = style.bg(bg);
            }
            for dx in 0..bar_w {
                buf[(bx + dx, y)].set_char(glyph).set_style(style);
            }
        }
        if let Some(y) = top_row {
            let text = short_reais(sum);
            if text.len() as u16 <= slot {
                let tx = x + (slot - text.len() as u16) / 2;
                buf.set_string(tx, y - 1, &text, theme::positive().bold());
            }
        }
    }
}

/// Value per share with all the decimals B3 declares (R$ 0,0242425), at least two.
fn per_share(rate: Decimal) -> String {
    let rate = rate.normalize();
    format!("R$ {}", fmt_fixed(rate, rate.scale().clamp(2, 8)))
}

/// Most upcoming proventos listed before the rest are summarized.
const UPCOMING_ROWS: usize = 8;

/// Declared proventos still to be paid, with what they pay on the shares held.
/// While focused the list scrolls with the selection; otherwise it shows what fits and counts
/// the rest.
fn upcoming_table(
    area: Rect,
    upcoming: &[&Upcoming],
    filter: &str,
    focus: Option<usize>,
) -> Table<'static> {
    let cols = [
        col(10, 0),
        col(8, 0),
        col(11, 3),
        col(11, 4),
        col(8, 0),
        col(14, 5),
        col(13, 0),
        fill(14, 6),
    ];
    let keep = fit(area.width, &cols);
    let rows: Vec<Row> = upcoming
        .iter()
        .map(|u| {
            let p = &u.provento;
            let (note, style) = match u.status {
                UpcomingStatus::IfHeld => (
                    format!("if held at the end of {}", fmt_date(p.record_date)),
                    theme::dim(),
                ),
                UpcomingStatus::NotImported => {
                    ("paid? import Movimentação".to_string(), theme::warning())
                }
                UpcomingStatus::Entitled if p.kind == DividendKind::Jcp => {
                    ("net of 15% IR".to_string(), Style::new())
                }
                UpcomingStatus::Entitled => (String::new(), Style::new()),
            };
            Row::new(pick(
                vec![
                    p.pay_date.map_or("to be set".into(), fmt_date).into(),
                    p.ticker.clone().bold().into(),
                    p.kind.label().into(),
                    fmt_date(p.record_date).into(),
                    right(crate::num::fmt_qty(u.shares)),
                    right(per_share(p.rate)),
                    right(fmt_money(u.net)).style(theme::positive()),
                    Cell::from(note).style(theme::dim()),
                ],
                &keep,
            ))
            .style(style)
        })
        .collect();
    let header = Row::new(pick(
        vec![
            "Pay date".into(),
            "Ticker".into(),
            "Type".into(),
            "Record date".into(),
            right("Shares"),
            right("Per share"),
            right("Expected"),
            "".into(),
        ],
        &keep,
    ))
    .style(theme::dim());
    let title = format!(
        "Upcoming · {} to receive{}",
        fmt_money(to_receive(upcoming)),
        filter_label(filter, false)
    );
    let total = rows.len();
    let (rows, footer, border) = match focus {
        Some(i) => (
            rows,
            format!(" {} of {total} · u / Esc back to payments ", i + 1),
            theme::accent(),
        ),
        None => {
            let shown = (area.height.saturating_sub(3) as usize).min(total);
            let more = match total - shown {
                0 => String::new(),
                n => format!("{n} more later, u to browse · "),
            };
            (
                rows.into_iter().take(shown).collect(),
                format!(" {more}declared on B3 · checked twice a day "),
                theme::dim(),
            )
        }
    };
    let mut table = Table::new(rows, super::widths(&cols, &keep))
        .header(header)
        .block(
            block(title)
                .border_style(border)
                .title_bottom(Line::styled(footer, theme::dim()).right_aligned()),
        );
    if focus.is_some() {
        table = table
            .row_highlight_style(theme::selected())
            .highlight_symbol("▶ ");
    }
    table
}

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let divs = app.visible_divs();
    let upcoming = app.visible_upcoming();
    let today = Local::now().date_naive();
    // Focused, the list takes up to half the screen.
    let rows = if app.upcoming_focus {
        UPCOMING_ROWS.max(area.height.saturating_sub(4) as usize / 2)
    } else {
        UPCOMING_ROWS
    };
    let upcoming_h = match upcoming.len() {
        0 => 0,
        n => n.min(rows) as u16 + 3,
    };
    let chart_h = 14.min(area.height.saturating_sub(4 + upcoming_h) / 2);
    let [summary, chart, upcoming_area, area] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(chart_h),
        Constraint::Length(upcoming_h),
        Constraint::Fill(1),
    ])
    .areas(area);
    draw_summary(f, summary, &divs, &upcoming, today);
    draw_year_chart(f, chart, app, &divs, app.div_year);
    let upcoming_table = (!upcoming.is_empty()).then(|| {
        let focus = app
            .upcoming_focus
            .then(|| app.upcoming.selected().unwrap_or(0));
        upcoming_table(upcoming_area, &upcoming, &app.divs.filter, focus)
    });
    let title = format!(
        "Dividends · {} payments{}",
        divs.len(),
        filter_label(&app.divs.filter, app.divs.editing)
    );
    if divs.is_empty() {
        let hint = if app.divs.filter.is_empty() {
            "No dividends yet. Press a to add one, or import B3's Movimentação export in tab 6."
        } else {
            "Nothing matches the filter. Press Esc to clear it."
        };
        if let Some(t) = upcoming_table {
            f.render_stateful_widget(t, upcoming_area, &mut app.upcoming.state);
        }
        return empty(f, area, &title, hint);
    }

    let cols = [
        col(10, 0),
        col(8, 0),
        col(6, 4),
        col(11, 3),
        col(14, 2),
        col(12, 5),
        col(14, 0),
    ];
    let keep = fit(area.width, &cols);
    let rows: Vec<Row> = divs
        .iter()
        .map(|d| {
            let class = class_of(app, &d.ticker);
            Row::new(pick(
                vec![
                    fmt_date(d.pay_date).into(),
                    d.ticker.clone().bold().into(),
                    Cell::from(class.label()).style(Style::new().fg(theme::class_color(class))),
                    d.kind.label().into(),
                    right(fmt_money(d.gross)),
                    right(if d.tax.is_zero() {
                        "—".into()
                    } else {
                        fmt_money(d.tax)
                    }),
                    right(fmt_money(d.net())).style(theme::positive()),
                ],
                &keep,
            ))
        })
        .collect();
    let header = Row::new(pick(
        vec![
            "Pay date".into(),
            "Ticker".into(),
            "Class".into(),
            "Type".into(),
            right("Gross"),
            right("Tax"),
            right("Net"),
        ],
        &keep,
    ))
    .style(theme::dim());
    let table = Table::new(rows, super::widths(&cols, &keep))
        .header(header)
        .block(block(title))
        .row_highlight_style(theme::selected())
        .highlight_symbol("▶ ");
    if let Some(t) = upcoming_table {
        f.render_stateful_widget(t, upcoming_area, &mut app.upcoming.state);
    }
    f.render_stateful_widget(table, area, &mut app.divs.state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::DividendKind;
    use rust_decimal_macros::dec;

    fn div(y: i32, m: u32, d: u32, gross: Decimal) -> Dividend {
        Dividend {
            id: 0,
            ticker: "ITSA4".into(),
            pay_date: NaiveDate::from_ymd_opt(y, m, d).unwrap(),
            kind: DividendKind::Dividend,
            gross,
            tax: Decimal::ZERO,
            import_hash: None,
        }
    }

    #[test]
    fn period_totals() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 15).unwrap();
        let divs = [
            div(2026, 3, 2, dec!(1)),   // this month
            div(2026, 2, 27, dec!(2)),  // last month
            div(2026, 1, 1, dec!(4)),   // YTD
            div(2025, 12, 31, dec!(8)), // last year, after the same date
            div(2025, 3, 15, dec!(16)), // last year, same period; a year ago is outside 12m
            div(2024, 6, 1, dec!(32)),  // only since start
        ];
        let refs: Vec<&Dividend> = divs.iter().collect();
        assert_eq!(
            periods(&refs, today),
            Periods {
                this_month: dec!(1),
                last_month: dec!(2),
                ytd: dec!(7),
                ytd_prev: dec!(16),
                last_12m: dec!(15),
                prev_year: dec!(24),
                prev_year_count: 2,
                total: dec!(63),
                first: Some(NaiveDate::from_ymd_opt(2024, 6, 1).unwrap()),
            }
        );
    }

    #[test]
    fn stacked_column_cells() {
        // Two segments over 3 rows: the first fills 1.5 rows, the second ends at 2.25 rows.
        let cells = column_cells(&[12, 18], 3);
        assert_eq!(
            cells,
            [
                ('█', Some(0), None),
                ('▄', Some(0), Some(1)), // lower half segment 0, upper half segment 1
                ('▂', Some(1), None),    // a quarter of segment 1, empty above
            ]
        );
        assert_eq!(
            column_cells(&[0, 0], 2),
            [(' ', None, None), (' ', None, None)]
        );
        // An empty middle segment is skipped.
        assert_eq!(
            column_cells(&[8, 8, 16], 2),
            [('█', Some(0), None), ('█', Some(2), None)]
        );
    }
}
