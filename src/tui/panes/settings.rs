//! The Settings tab: the general settings and the presets, each under a heading row. A row does what it did in its
//! own tab; the heading's card says what the section holds.

use super::super::model::{Action, Ctx, Drop, Field, Item, ItemId, Pane, Section};
use super::super::widgets::{ACCENT, dim, hint, section};
use super::{general::General, presets::Presets};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub struct Settings;

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Presets => "Presets",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Section::General => {
                "The sentinel's checks and notifications, how presets apply by default, and the enforcement every seat \
                 starts from."
            }
            Section::Presets => {
                "A preset is a set of session settings for a kind of work (explore, build, review, quick). Turn one \
                 on or off, edit its settings with e, or drag it onto a folder group to use it there."
            }
        }
    }
}

/// The pane a row belongs to.
fn owner(id: &ItemId) -> Option<&'static dyn Pane> {
    match id {
        ItemId::Setting(_) => Some(&General),
        ItemId::Preset(_) => Some(&Presets),
        _ => None,
    }
}

fn heading(s: Section, count: usize) -> Item {
    Item {
        id: ItemId::Section(s),
        line: Line::from(vec![
            Span::styled(
                format!("▾ {}", s.title()),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {count}"), dim()),
        ]),
    }
}

impl Pane for Settings {
    fn title(&self) -> &'static str {
        "Settings"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        let general = General.items(c);
        let presets = Presets.items(c);
        let mut out = vec![heading(Section::General, general.len())];
        out.extend(general);
        out.push(heading(Section::Presets, presets.len()));
        out.extend(presets);
        out
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        match (id, owner(id)) {
            (ItemId::Section(s), _) => (format!(" {} ", s.title().to_lowercase()), ACCENT),
            (_, Some(p)) => p.card_title(c, id),
            _ => (" settings ".into(), ACCENT),
        }
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        match (id, owner(id)) {
            (ItemId::Section(s), _) => vec![
                section(s.title()),
                Line::from(s.about()),
                Line::default(),
                hint("  ↓ to its rows; each row's card has what can be changed"),
            ],
            (_, Some(p)) => p.card(c, id),
            _ => Vec::new(),
        }
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        owner(id).map(|p| p.fields(c, id)).unwrap_or_default()
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        match id.and_then(owner) {
            Some(p) => p.actions(c, id),
            // A heading, or nothing selected: the general section's actions (run the sentinel).
            None => General.actions(c, None),
        }
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        owner(id).map(|p| p.drops(c, id)).unwrap_or_default()
    }
}
