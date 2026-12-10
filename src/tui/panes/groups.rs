use super::super::model::{Action, Cmd, Control, Ctx, Field, Item, ItemId, Pane};
use super::super::widgets::{ACCENT, bold, dim, flag, lines};
use crate::config::{Apply, Group, NONE};
use crate::intent::{Intent, Val};
use crate::paths;
use ratatui::style::Color;
use ratatui::text::{Line, Span};

pub struct Groups;

fn group<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Group> {
    match id {
        ItemId::Group(n) => c.cfg.groups.iter().find(|g| g.name == *n),
        _ => None,
    }
}

impl Pane for Groups {
    fn title(&self) -> &'static str {
        "Folder groups"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.cfg
            .groups
            .iter()
            .map(|g| Item {
                id: ItemId::Group(g.name.clone()),
                line: Line::from(vec![
                    Span::raw(format!("{} ", flag(g.enabled))),
                    Span::styled(format!("{:<12}", g.name), bold()),
                    Span::raw(format!(
                        "preset {:<8} apply {}",
                        g.preset,
                        g.apply.unwrap_or(c.cfg.preset_apply).as_str()
                    )),
                    Span::styled(
                        format!(
                            "  sources {}",
                            g.sources.as_ref().map_or("all".into(), |s| s.join(","))
                        ),
                        dim(),
                    ),
                ]),
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from("No groups yet: `seat group add <folder>`.")]
    }

    fn card_title(&self, _c: &Ctx, _id: &ItemId) -> (String, Color) {
        (" what a session there runs with ".into(), ACCENT)
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(g) = group(c, id) else {
            return Vec::new();
        };
        let Some(first) = g.paths.first() else {
            return vec![Line::from("This group has no folders.")];
        };
        let dir = paths::expand(first);
        let seat =
            match crate::folders::owner_of(c.cfg, &crate::folders::normalize(&dir, &paths::home()))
            {
                Some(crate::config::Owner::Seat(s)) => c.cfg.seat(s),
                _ => c.cfg.default_seat.as_deref().and_then(|d| c.cfg.seat(d)),
            };
        match seat {
            Some(s) => lines(
                &crate::preset::explain(c.cfg, s, &dir, &[])
                    .unwrap_or_else(|e| format!("what a session here runs with is unknown: {e:#}")),
            ),
            None => vec![Line::from(format!(
                "{first} belongs to no seat; `seat explain --seat <seat>`"
            ))],
        }
    }

    fn actions(&self, _c: &Ctx, _id: Option<&ItemId>) -> Vec<Action> {
        Vec::new()
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let Some(g) = group(c, id) else {
            return Vec::new();
        };
        let set = |key: &str, value: Option<Val>| {
            Cmd::Do(Intent::Group {
                group: g.name.clone(),
                key: key.into(),
                value,
            })
        };
        let mut presets: Vec<String> = c.snap.presets.iter().map(|p| p.name.clone()).collect();
        presets.push(NONE.into());
        let sources = g
            .sources
            .as_ref()
            .map_or("all".to_string(), |s| s.join(","));
        vec![
            Field::new(
                "enabled",
                if g.enabled { "yes" } else { "no" },
                Control::Toggle {
                    on: g.enabled,
                    cmd: set("enabled", g.enabled.then_some(Val::Bool(false))),
                },
            )
            .key(' '),
            Field::choice(
                "preset",
                g.preset.clone(),
                presets.into_iter().map(|p| {
                    let cmd = set("preset", Some(Val::Str(p.clone())));
                    (p, cmd)
                }),
            )
            .key('p'),
            Field::choice(
                "apply",
                g.apply.map_or("default", Apply::as_str),
                ["default", "session", "project"].map(|a| {
                    (
                        a.to_string(),
                        set("apply", (a != "default").then(|| Val::Str(a.into()))),
                    )
                }),
            )
            .key('a'),
            Field::choice(
                "sources",
                sources,
                ["all", "user,local", "user"].map(|s| {
                    (
                        s.to_string(),
                        set(
                            "sources",
                            (s != "all")
                                .then(|| Val::List(s.split(',').map(String::from).collect())),
                        ),
                    )
                }),
            )
            .key('s'),
        ]
    }
}
