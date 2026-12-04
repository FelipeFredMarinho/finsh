use ratatui::style::{Color, Modifier, Style};
use rust_decimal::Decimal;

pub fn accent() -> Style {
    Style::new().fg(Color::Cyan)
}

pub fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn header() -> Style {
    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)
}

pub fn selected() -> Style {
    Style::new()
        .bg(Color::Rgb(40, 44, 60))
        .add_modifier(Modifier::BOLD)
}

pub fn positive() -> Style {
    Style::new().fg(Color::Green)
}

pub fn negative() -> Style {
    Style::new().fg(Color::Red)
}

pub fn warning() -> Style {
    Style::new().fg(Color::Yellow)
}

/// Green for gains, red for losses, default for zero/unknown.
pub fn pnl(d: Option<Decimal>) -> Style {
    match d {
        Some(v) if v > Decimal::ZERO => positive(),
        Some(v) if v < Decimal::ZERO => negative(),
        _ => Style::new(),
    }
}

/// One color per allocation bucket, shared by the dashboard strip and class headers.
pub fn class_color(class: crate::domain::model::AssetClass) -> Color {
    use crate::domain::model::AssetClass::*;
    match class {
        Stock => Color::Blue,
        Fii => Color::Magenta,
        Etf => Color::Cyan,
        Bdr => Color::Yellow,
    }
}

pub fn fixed_income_color() -> Color {
    Color::Green
}
