//! A small modal form: text/number/date inputs and choice fields.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::theme;

#[derive(Debug, Clone)]
pub enum FieldKind {
    Text,
    /// Text forced to uppercase (tickers).
    Upper,
    Number,
    Date,
    Choice(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub value: String,
    pub choice: usize,
    pub hint: String,
}

impl Field {
    fn new(key: &'static str, label: &'static str, kind: FieldKind) -> Field {
        Field {
            key,
            label,
            kind,
            value: String::new(),
            choice: 0,
            hint: String::new(),
        }
    }

    pub fn text(key: &'static str, label: &'static str) -> Field {
        Field::new(key, label, FieldKind::Text)
    }

    pub fn upper(key: &'static str, label: &'static str) -> Field {
        Field::new(key, label, FieldKind::Upper)
    }

    pub fn number(key: &'static str, label: &'static str) -> Field {
        Field::new(key, label, FieldKind::Number)
    }

    pub fn date(key: &'static str, label: &'static str) -> Field {
        Field::new(key, label, FieldKind::Date)
    }

    pub fn choice(key: &'static str, label: &'static str, options: &[&str]) -> Field {
        Field::new(
            key,
            label,
            FieldKind::Choice(options.iter().map(|s| s.to_string()).collect()),
        )
    }

    pub fn value(mut self, v: impl Into<String>) -> Field {
        self.value = v.into();
        self
    }

    pub fn selected(mut self, i: usize) -> Field {
        self.choice = i;
        self
    }

    pub fn hint(mut self, h: impl Into<String>) -> Field {
        self.hint = h.into();
        self
    }

    fn accepts(&self, c: char) -> bool {
        match self.kind {
            FieldKind::Number => c.is_ascii_digit() || matches!(c, ',' | '.' | '-'),
            FieldKind::Date => c.is_ascii_digit() || matches!(c, '/' | '-'),
            FieldKind::Choice(_) => false,
            FieldKind::Text | FieldKind::Upper => !c.is_control(),
        }
    }
}

/// What a form edits when submitted. `0` ids mean "create new".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Transaction(i64),
    Dividend(i64),
    FixedIncome(i64),
    Asset(i64),
}

#[derive(Debug, Clone)]
pub struct Form {
    pub title: String,
    pub target: Target,
    pub fields: Vec<Field>,
    pub focus: usize,
    pub error: Option<String>,
}

pub enum Outcome {
    Continue,
    Submit,
    Cancel,
}

impl Form {
    pub fn new(title: impl Into<String>, target: Target, fields: Vec<Field>) -> Form {
        Form {
            title: title.into(),
            target,
            fields,
            focus: 0,
            error: None,
        }
    }

    fn field(&self, key: &str) -> &Field {
        self.fields
            .iter()
            .find(|f| f.key == key)
            .unwrap_or_else(|| panic!("form has no field {key}"))
    }

    pub fn field_mut(&mut self, key: &str) -> &mut Field {
        self.fields
            .iter_mut()
            .find(|f| f.key == key)
            .unwrap_or_else(|| panic!("form has no field {key}"))
    }

    pub fn get(&self, key: &str) -> &str {
        self.field(key).value.trim()
    }

    pub fn choice(&self, key: &str) -> usize {
        self.field(key).choice
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let field = &mut self.fields[self.focus];
        match key.code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Enter => return Outcome::Submit,
            KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Outcome::Submit;
            }
            KeyCode::Tab | KeyCode::Down => self.focus = (self.focus + 1) % self.fields.len(),
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = (self.focus + self.fields.len() - 1) % self.fields.len()
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                if matches!(field.kind, FieldKind::Choice(_)) =>
            {
                if let FieldKind::Choice(opts) = &field.kind {
                    let n = opts.len();
                    field.choice = if key.code == KeyCode::Left {
                        (field.choice + n - 1) % n
                    } else {
                        (field.choice + 1) % n
                    };
                }
            }
            KeyCode::Backspace => {
                field.value.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                field.value.clear()
            }
            KeyCode::Char(c)
                if field.accepts(c) && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if matches!(field.kind, FieldKind::Upper) {
                    field.value.extend(c.to_uppercase());
                } else {
                    field.value.push(c);
                }
            }
            _ => {}
        }
        Outcome::Continue
    }

    pub fn render(&self, f: &mut Frame) {
        let label_w = self
            .fields
            .iter()
            .map(|x| x.label.chars().count())
            .max()
            .unwrap_or(10) as u16;
        let height = self.fields.len() as u16 + 6;
        let area = f
            .area()
            .centered(Constraint::Max(76), Constraint::Length(height));
        f.render_widget(Clear, area);

        let mut lines: Vec<Line> = Vec::with_capacity(self.fields.len() + 4);
        for (i, field) in self.fields.iter().enumerate() {
            let focused = i == self.focus;
            let label = format!("{:>w$}  ", field.label, w = label_w as usize);
            let label_style = if focused {
                theme::accent().add_modifier(Modifier::BOLD)
            } else {
                theme::dim()
            };
            let mut spans = vec![Span::styled(label, label_style)];
            match &field.kind {
                FieldKind::Choice(opts) => {
                    let text = format!("‹ {} ›", opts[field.choice]);
                    spans.push(if focused {
                        text.reversed()
                    } else {
                        text.into()
                    });
                }
                _ => {
                    spans.push(Span::raw(field.value.clone()));
                    if focused {
                        spans.push(Span::styled(" ", Style::new().bg(Color::Gray)));
                    }
                }
            }
            if focused && !field.hint.is_empty() {
                spans.push(Span::styled(format!("   {}", field.hint), theme::dim()));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::default());
        match &self.error {
            Some(e) => lines.push(Line::styled(e.clone(), theme::negative())),
            None => lines.push(Line::default()),
        }
        lines.push(Line::styled(
            "Enter save · Tab/↑↓ move · ←→/Space choose · Ctrl-U clear · Esc cancel",
            theme::dim(),
        ));

        let block = Block::bordered()
            .title(format!(" {} ", self.title).bold())
            .border_style(theme::accent());
        f.render_widget(Paragraph::new(lines).block(block), area);
    }
}
