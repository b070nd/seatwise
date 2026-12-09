use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane, Target};
use super::super::widgets::{ACCENT, bold, dim, flag, hint, section};
use crate::catalog;
use crate::draft::Draft;
use crate::intent::{Intent, Val};
use crate::preset::Preset;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub struct Presets;

fn preset<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Preset> {
    match id {
        ItemId::Preset(n) => c.snap.presets.iter().find(|p| p.name == *n),
        _ => None,
    }
}

pub fn has_experimental(settings: &serde_json::Value) -> bool {
    catalog::check(settings, catalog::Target::Session)
        .iter()
        .any(|p| p.level == catalog::Level::Info && p.message.contains("experimental"))
}

impl Pane for Presets {
    fn title(&self) -> &'static str {
        "Presets"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .presets
            .iter()
            .map(|p| {
                let exp = has_experimental(&crate::preset::settings(c.cfg, p));
                Item {
                    id: ItemId::Preset(p.name.clone()),
                    line: Line::from(vec![
                        Span::raw(format!("{} ", flag(p.enabled))),
                        // One space at least after the name, however long: "housekeeping" is 12.
                        Span::styled(format!("{:<13}", p.name), bold()),
                        Span::styled(format!("{:<10}", p.profiles.join("+")), dim()),
                        Span::styled(
                            if exp { "exp" } else { "" },
                            Style::new().fg(Color::Magenta),
                        ),
                        Span::styled(
                            if p.builtin { "" } else { " yours" },
                            Style::new().fg(ACCENT),
                        ),
                    ]),
                }
            })
            .collect()
    }

    fn card_title(&self, _c: &Ctx, id: &ItemId) -> (String, Color) {
        match id {
            ItemId::Preset(n) => (format!(" preset {n} "), ACCENT),
            _ => (" preset ".into(), ACCENT),
        }
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(p) = preset(c, id) else {
            return Vec::new();
        };
        let d = Draft::from_preset(c.cfg, &p.name, &p.name).unwrap_or_else(|_| Draft::new(&p.name));
        let mut out = vec![Line::from(Span::styled(
            p.description.clone(),
            Style::new().add_modifier(Modifier::ITALIC),
        ))];
        out.push(Line::default());
        out.push(section("own settings"));
        out.extend(
            d.summary()
                .lines()
                .skip(1)
                .map(|l| Line::from(l.to_string())),
        );
        out.push(Line::default());
        out.push(section("what a session gets"));
        let merged = serde_json::to_string_pretty(&d.preview(c.cfg)).unwrap_or_default();
        out.extend(merged.lines().map(|l| Line::from(format!("  {l}"))));
        let notes = d.problems(c.cfg);
        if !notes.is_empty() {
            out.push(Line::default());
            out.push(section("settings catalog"));
            out.extend(notes.iter().map(|n| {
                let col = match n.level {
                    catalog::Level::Error => Color::Red,
                    catalog::Level::Warn => Color::Yellow,
                    catalog::Level::Info => Color::Magenta,
                };
                Line::from(Span::styled(
                    format!("  {}", n.message),
                    Style::new().fg(col),
                ))
            }));
        }
        out.push(Line::default());
        out.push(hint(
            "  e edits these settings; drag it onto a folder group to use it there",
        ));
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(p) = id.and_then(|id| preset(c, id)) else {
            return Vec::new();
        };
        vec![Action::new(
            'e',
            "edit settings",
            Cmd::EditPreset(p.name.clone()),
        )]
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let Some(p) = preset(c, id) else {
            return Vec::new();
        };
        vec![
            Field::new(
                "enabled",
                if p.enabled { "yes" } else { "no" },
                Control::Toggle {
                    on: p.enabled,
                    cmd: Cmd::Do(Intent::PresetOn {
                        preset: p.name.clone(),
                        on: !p.enabled,
                    }),
                },
            )
            .key(' '),
            Field::new(
                "settings",
                if p.profiles.is_empty() {
                    "own settings".to_string()
                } else {
                    format!("profiles {}", p.profiles.join(", "))
                },
                Control::Buttons(vec![Action::new(
                    'e',
                    "edit",
                    Cmd::EditPreset(p.name.clone()),
                )]),
            ),
        ]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let Some(p) = preset(c, id) else {
            return Vec::new();
        };
        c.cfg
            .groups
            .iter()
            .filter(|g| g.preset != p.name)
            .map(|g| Drop {
                target: Target::Group(g.name.clone()),
                label: format!("group {}", g.name),
                cmd: Cmd::Do(Intent::Group {
                    group: g.name.clone(),
                    key: "preset".into(),
                    value: Some(Val::Str(p.name.clone())),
                }),
            })
            .collect()
    }
}
