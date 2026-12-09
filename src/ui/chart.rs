//! Invested vs. market value chart for one position.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Rect};
use ratatui::style::Style;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Chart, Dataset, GraphType, LegendPosition, Paragraph};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::{block, theme};
use crate::app::App;
use crate::num::{fmt_fixed, fmt_money};

/// Whole reais, for axis labels.
fn reais(v: f64) -> String {
    format!(
        "R$ {}",
        fmt_fixed(Decimal::from_f64_retain(v).unwrap_or_default(), 0)
    )
}

pub fn position_chart(f: &mut Frame, area: Rect, app: &App, ticker: &str) {
    let mut points = app.position_timeline(ticker);
    // A sold-out position ends at zero on the sale day; plotting that would squash the
    // y-axis, so the line stops on the last day held and the footer names the sale date.
    let sold_on = points
        .last()
        .filter(|p| p.quantity.is_zero())
        .map(|p| p.date);
    if sold_on.is_some() {
        points.pop();
    }
    let (loading, error) = app.history_status(ticker);
    let title = format!("{ticker} · invested vs. value");

    if points.len() < 2 {
        let msg = match (loading, error) {
            (true, _) => "Loading price history…".to_string(),
            (_, Some(e)) => format!("Could not load price history: {e}"),
            _ => "Not enough history yet.".to_string(),
        };
        let style = if error.is_some() && !loading {
            theme::negative()
        } else {
            theme::dim()
        };
        f.render_widget(block(title), area);
        f.render_widget(
            Paragraph::new(msg)
                .style(style)
                .alignment(Alignment::Center),
            area.centered(Constraint::Percentage(90), Constraint::Length(1)),
        );
        return;
    }

    let first = points[0].date;
    let x = |d: chrono::NaiveDate| (d - first).num_days() as f64;
    let f64_of = |d: Decimal| d.to_f64().unwrap_or(0.0);
    let invested: Vec<(f64, f64)> = points
        .iter()
        .map(|p| (x(p.date), f64_of(p.invested)))
        .collect();
    let value: Vec<(f64, f64)> = points
        .iter()
        .map(|p| (x(p.date), f64_of(p.value)))
        .collect();

    let (lo, hi) = invested
        .iter()
        .chain(&value)
        .fold((f64::MAX, f64::MIN), |(lo, hi), (_, y)| {
            (lo.min(*y), hi.max(*y))
        });
    let pad = ((hi - lo) * 0.1).max(hi.abs() * 0.005).max(1.0);
    let (lo, hi) = ((lo - pad).max(0.0), hi + pad);
    let x_max = x(points[points.len() - 1].date).max(1.0);

    let last = &points[points.len() - 1];
    let value_style = theme::pnl(Some(last.value - last.invested));
    let value_style = if value_style == Style::new() {
        theme::accent()
    } else {
        value_style
    };
    let datasets = vec![
        Dataset::default()
            .name(format!("Invested {}", fmt_money(last.invested)))
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(theme::warning())
            .data(&invested),
        Dataset::default()
            .name(format!("Value {}", fmt_money(last.value)))
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(value_style)
            .data(&value),
    ];

    let mid_date = first + chrono::Days::new((x_max / 2.0) as u64);
    let date_label =
        |d: chrono::NaiveDate| Span::styled(d.format("%m/%y").to_string(), theme::dim());
    let x_axis = Axis::default()
        .bounds([0.0, x_max])
        .style(theme::dim())
        .labels([
            date_label(first),
            date_label(mid_date),
            date_label(last.date),
        ]);
    let y_axis = Axis::default()
        .bounds([lo, hi])
        .style(theme::dim())
        .labels([
            Span::raw(reais(lo)),
            Span::raw(reais((lo + hi) / 2.0)),
            Span::raw(reais(hi)),
        ]);

    let mut title_spans = vec![Span::styled(format!(" {title} "), theme::header())];
    if loading {
        title_spans.push(Span::styled(" ⟳ loading history ", theme::warning()));
    } else if let Some(e) = error {
        title_spans.push(Span::styled(format!(" history: {e} "), theme::negative()));
    }
    let period = match sold_on {
        Some(d) => format!(
            " held {} – {} · sold out ",
            first.format("%d/%m/%Y"),
            d.format("%d/%m/%Y")
        ),
        None => format!(" since {} ", first.format("%d/%m/%Y")),
    };
    let chart = Chart::new(datasets)
        .block(
            ratatui::widgets::Block::bordered()
                .title(Line::from(title_spans))
                .title_bottom(Line::styled(period, theme::dim()).right_aligned())
                .border_style(theme::dim()),
        )
        .x_axis(x_axis)
        .y_axis(y_axis)
        .legend_position(Some(LegendPosition::TopLeft))
        .hidden_legend_constraints((Constraint::Percentage(100), Constraint::Percentage(100)));
    f.render_widget(chart, area);
}
