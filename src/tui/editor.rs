//! The preset editor: a draft, a search over what it can take, and an optional value being typed. It is a mode
//! on the stack; what it saves goes through the same intent as every other change.

use super::App;
use super::hit::Region;
use super::input::Mode;
use super::widgets::ACCENT;
use crate::draft::{Choice, Draft};
use crate::intent::Intent;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, List, ListItem, ListState, Paragraph, Wrap};

pub struct Editor {
    pub draft: Draft,
    pub query: String,
    pub sel: usize,
    pub experimental: bool,
    /// A value being typed for the selected setting.
    pub input: Option<String>,
    pub note: String,
    /// The first setting shown (the list scrolls).
    pub offset: usize,
    /// A costly value (`key`, `value`) shown once with its warning; entering it again sets it.
    pub confirm: Option<(String, String)>,
}

impl Editor {
    pub fn new(draft: Draft) -> Self {
        Self {
            draft,
            query: String::new(),
            sel: 0,
            experimental: false,
            input: None,
            note: String::new(),
            offset: 0,
            confirm: None,
        }
    }
}

fn shown(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl App {
    pub fn editor(&self) -> Option<&Editor> {
        self.modes.iter().rev().find_map(|m| match m {
            Mode::Editor(e) => Some(e),
            _ => None,
        })
    }

    fn editor_mut(&mut self) -> Option<&mut Editor> {
        self.modes.iter_mut().rev().find_map(|m| match m {
            Mode::Editor(e) => Some(e),
            _ => None,
        })
    }

    /// The settings the editor offers now.
    pub fn editor_options(&self) -> Vec<Choice> {
        self.editor()
            .map(|e| e.draft.options(&self.cfg, &e.query, e.experimental))
            .unwrap_or_default()
    }

    pub(super) fn open_editor(&mut self, name: &str) {
        match Draft::from_preset(&self.cfg, name, name) {
            Ok(draft) => {
                self.modes.push(Mode::Editor(Editor::new(draft)));
                self.msg = "editing: type to search, ↑/↓ pick, enter set, del remove, tab experimental, esc done"
                    .into();
            }
            Err(e) => self.msg = format!("{e:#}"),
        }
    }

    pub(super) fn editor_key(&mut self, k: KeyCode) {
        let options = self.editor_options();
        let Some(ed) = self.editor_mut() else {
            return;
        };
        if let Some(text) = ed.input.as_mut() {
            match k {
                KeyCode::Char(c) => text.push(c),
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Esc => {
                    ed.input = None;
                    ed.confirm = None;
                }
                KeyCode::Enter => {
                    let raw = text.clone();
                    ed.input = None;
                    if let Some(o) = options.get(ed.sel) {
                        let name = o.entry.name.clone();
                        self.editor_set(&name, &raw);
                    }
                }
                _ => {}
            }
            return;
        }
        match k {
            KeyCode::Esc => {
                self.modes.retain(|m| !matches!(m, Mode::Editor(_)));
                self.msg = "editor closed (w writes the config)".into();
            }
            KeyCode::Char(c) => {
                ed.query.push(c);
                ed.sel = 0;
            }
            KeyCode::Backspace => {
                ed.query.pop();
                ed.sel = 0;
            }
            KeyCode::Tab => {
                ed.experimental = !ed.experimental;
                ed.sel = 0;
            }
            KeyCode::Down if !options.is_empty() => ed.sel = (ed.sel + 1).min(options.len() - 1),
            KeyCode::Up => ed.sel = ed.sel.saturating_sub(1),
            KeyCode::Delete => {
                if let Some(o) = options.get(ed.sel) {
                    let name = o.entry.name.clone();
                    let mut d = ed.draft.clone();
                    if d.unset(&name) {
                        self.editor_save(d, format!("{name} removed"));
                    }
                }
            }
            KeyCode::Enter => {
                let Some(o) = options.get(ed.sel) else { return };
                if let Some(b) = &o.blocked {
                    ed.note = format!("not now: {b}");
                    return;
                }
                if o.values.is_empty() {
                    ed.input = Some(o.current.as_ref().map(shown).unwrap_or_default());
                } else {
                    // Cycle to the next value.
                    let now = o.current.as_ref().map(shown);
                    let next = match now.and_then(|n| o.values.iter().position(|v| *v == n)) {
                        Some(i) => o.values[(i + 1) % o.values.len()].clone(),
                        None => o.values[0].clone(),
                    };
                    let name = o.entry.name.clone();
                    self.editor_set(&name, &next);
                }
            }
            _ => {}
        }
    }

    fn editor_set(&mut self, key: &str, raw: &str) {
        let cfg = self.cfg.clone();
        let Some(ed) = self.editor_mut() else {
            return;
        };
        // A valid but costly number: say what it costs and wait for the same value again.
        let entry = crate::catalog::lookup(key);
        let cost = entry.and_then(|e| {
            let v = crate::draft::parse_value(e, raw).ok()?;
            let n = crate::catalog::number_of(e, &v)?;
            (!e.out_of_range(n)).then(|| e.cost(n)).flatten()
        });
        let pending = (key.to_string(), raw.trim().to_string());
        if let Some(c) = cost
            && ed.confirm.as_ref() != Some(&pending)
        {
            ed.note = format!("{c}. Enter sets it anyway, esc keeps it as it was");
            ed.input = Some(pending.1.clone());
            ed.confirm = Some(pending);
            return;
        }
        ed.confirm = None;
        let mut d = ed.draft.clone();
        match d.set(&cfg, key, raw) {
            Ok(notes) => {
                let mut note = format!("{key} = {raw}");
                if let Some(n) = notes.first() {
                    note += &format!("  ({})", n.message);
                }
                self.editor_save(d, note);
            }
            Err(e) => ed.note = format!("{e:#}"),
        }
    }

    /// Put an edited draft into the config (not written until `w`).
    fn editor_save(&mut self, d: Draft, note: String) {
        let ok = self.stage(&Intent::Preset(Box::new(d.clone())));
        let msg = self.msg.clone();
        if let Some(ed) = self.editor_mut() {
            if ok {
                ed.draft = d;
                ed.note = note;
            } else {
                ed.note = msg;
            }
        }
    }

    pub(super) fn draw_editor(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let options = self.editor_options();
        let Some(ed) = self.editor() else {
            return;
        };
        let [head, list, foot] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(8),
        ])
        .areas(area);
        let search = Line::from(vec![
            Span::styled(" search ", Style::new().fg(Color::DarkGray)),
            Span::styled(
                format!("{}▏", ed.query),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if ed.experimental {
                    "   experimental only (tab)"
                } else {
                    "   all (tab: experimental)"
                },
                Style::new().fg(Color::Magenta),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(vec![
                search,
                Line::from(Span::styled(
                    format!(
                        " applied in {}; only what Claude Code honors there is offered",
                        ed.draft.target.label()
                    ),
                    Style::new().fg(Color::DarkGray),
                )),
            ])
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(Color::Magenta))
                    .title(format!(" editing preset {} ", ed.draft.name)),
            ),
            head,
        );
        let inner_h = list.height.saturating_sub(2) as usize;
        let sel = ed.sel.min(options.len().saturating_sub(1));
        let mut offset = ed.offset.min(sel);
        if inner_h > 0 && sel >= offset + inner_h {
            offset = sel + 1 - inner_h;
        }
        let items: Vec<ListItem> = options
            .iter()
            .map(|o| {
                let mut spans = vec![Span::styled(
                    format!("{:<44}", o.entry.name),
                    if o.blocked.is_some() {
                        Style::new().fg(Color::DarkGray)
                    } else {
                        Style::new()
                    },
                )];
                if let Some(v) = &o.current {
                    spans.push(Span::styled(
                        format!(" = {v}"),
                        Style::new().fg(Color::Green),
                    ));
                }
                if o.entry.experimental() {
                    spans.push(Span::styled("  exp", Style::new().fg(Color::Magenta)));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let mut state = ListState::default()
            .with_offset(offset)
            .with_selected((!options.is_empty()).then_some(sel));
        let mut info = Vec::new();
        if let Some(o) = options.get(sel) {
            info.push(Line::from(Span::styled(
                o.entry.meaning.clone(),
                Style::new().add_modifier(Modifier::ITALIC),
            )));
            let mut values = if o.values.is_empty() {
                o.entry.type_label()
            } else {
                o.values.join(" · ")
            };
            if !o.entry.suggest.is_empty() {
                values += &format!("; try {}", o.entry.suggest.join(" · "));
            }
            info.push(Line::from(vec![
                Span::styled("values ", Style::new().fg(Color::DarkGray)),
                Span::raw(values),
            ]));
            if let Some(h) = o.entry.high_text() {
                info.push(Line::from(Span::styled(
                    format!("warns {h}"),
                    Style::new().fg(Color::Yellow),
                )));
            }
            if let Some(b) = &o.blocked {
                info.push(Line::from(Span::styled(
                    format!("not now: {b}"),
                    Style::new().fg(Color::Yellow),
                )));
            }
        }
        if let Some(text) = &ed.input {
            info.push(Line::from(vec![
                Span::styled("value: ", Style::new().fg(Color::Magenta)),
                Span::styled(
                    format!("{text}▏"),
                    Style::new().add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "  enter sets, esc cancels",
                    Style::new().fg(Color::DarkGray),
                ),
            ]));
            if ed.confirm.is_some() {
                info.push(Line::from(Span::styled(
                    ed.note.clone(),
                    Style::new().fg(Color::Yellow),
                )));
            }
        } else if !ed.note.is_empty() {
            info.push(Line::from(Span::styled(
                ed.note.clone(),
                Style::new().fg(ACCENT),
            )));
        }
        frame.render_stateful_widget(
            List::new(items)
                .highlight_style(
                    Style::new()
                        .bg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD),
                )
                .block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .title(format!(" {} setting(s) ", options.len())),
                ),
            list,
            &mut state,
        );
        frame.render_widget(
            Paragraph::new(info)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().border_type(BorderType::Rounded)),
            foot,
        );
        let offset = state.offset();
        for row in 0..inner_h.min(options.len().saturating_sub(offset)) {
            self.hits.add(
                Rect::new(
                    list.x + 1,
                    list.y + 1 + row as u16,
                    list.width.saturating_sub(2),
                    1,
                ),
                Region::EditorRow(offset + row),
            );
        }
        if let Some(ed) = self.editor_mut() {
            ed.offset = offset;
            ed.sel = sel;
        }
    }
}
