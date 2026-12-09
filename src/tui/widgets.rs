//! Small drawing pieces the tabs share.

use crate::view::{self, Fact, Health, ProjectView};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub const ACCENT: Color = Color::Cyan;

/// A button or a control's value: raised from the background, lit while hovered or in focus; `on` for a switch
/// that is on.
pub fn button(hot: bool, on: bool) -> Style {
    if hot {
        Style::new()
            .fg(Color::Black)
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD)
    } else if on {
        Style::new().fg(Color::Black).bg(Color::Green)
    } else {
        Style::new().fg(Color::White).bg(Color::Indexed(238))
    }
}

pub fn flag(on: bool) -> &'static str {
    if on { "■" } else { "□" }
}

pub fn color(h: Health) -> Color {
    match h {
        Health::Good => Color::Green,
        Health::Notice => Color::Yellow,
        Health::Bad => Color::Red,
        Health::Off => Color::DarkGray,
    }
}

pub fn dot(h: Health) -> Span<'static> {
    Span::styled("● ", Style::new().fg(color(h)))
}

pub fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn fact_line(f: &Fact) -> Line<'static> {
    let value = Style::new().fg(match f.health {
        Health::Good => Color::Reset,
        h => color(h),
    });
    Line::from(vec![
        Span::styled(format!("  {:<11}", f.label), dim()),
        Span::styled(f.value.clone(), value),
    ])
}

pub fn fact(label: &'static str, value: impl Into<String>) -> Line<'static> {
    fact_line(&Fact {
        label,
        value: value.into(),
        health: Health::Good,
    })
}

pub fn section(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {title}"),
        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
    ))
}

pub fn badge(text: &str, bg: Color) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {} ", text.to_uppercase()),
        Style::new()
            .fg(Color::Black)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    ))
}

pub fn hint(text: impl Into<String>) -> Line<'static> {
    Line::from(Span::styled(text.into(), dim()))
}

pub fn bar(pct: f64, width: usize) -> Vec<Span<'static>> {
    let filled = ((pct / 100.0 * width as f64).round() as usize).min(width);
    let c = if pct >= 85.0 {
        Color::Red
    } else if pct >= 60.0 {
        Color::Yellow
    } else {
        Color::Green
    };
    vec![
        Span::styled("━".repeat(filled), Style::new().fg(c)),
        Span::styled("━".repeat(width - filled), dim()),
    ]
}

pub fn project_rows(projects: &[ProjectView], owner: bool) -> Vec<Line<'static>> {
    let mut out = vec![Line::from(Span::styled(
        format!(
            "  {:<30}{}{:<15}{:>8}  {}",
            "path",
            if owner {
                format!("{:<11}", "seat")
            } else {
                String::new()
            },
            "preset",
            "sessions",
            "last used"
        ),
        dim(),
    ))];
    for p in projects {
        out.push(Line::from(vec![
            dot(p.health),
            Span::raw(format!("{:<30}", view::short_path(&p.path, 28))),
            Span::raw(if owner {
                format!("{:<11}", p.owner)
            } else {
                String::new()
            }),
            Span::raw(format!(
                "{:<15}{:>8}  ",
                view::short_path(&p.preset, 14),
                p.sessions
            )),
            Span::styled(p.last_used.clone().unwrap_or_else(|| "-".into()), dim()),
        ]));
    }
    out
}

/// A line as plain text (what the tests read).
pub fn plain(l: &Line) -> String {
    l.spans.iter().map(|s| s.content.as_ref()).collect()
}

pub fn lines(text: &str) -> Vec<Line<'static>> {
    text.lines().map(|l| Line::from(l.to_string())).collect()
}

/// At most `n` characters, with … when cut.
pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}
