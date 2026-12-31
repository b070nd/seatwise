use super::super::model::{Act, Action, Cmd, Ctx, Drop, Field, Item, ItemId, Pane, Target};
use super::super::widgets::{ACCENT, bold, color, dim, dot, fact_line, section};
use crate::intent::Intent;
use crate::paths;
use crate::view::{self, Fact, Health, ProjectView};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Projects;

fn project<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a ProjectView> {
    match id {
        ItemId::Folder(p) => c
            .snap
            .projects
            .iter()
            .find(|x| paths::expand(&x.path) == *p),
        _ => None,
    }
}

impl Pane for Projects {
    fn title(&self) -> &'static str {
        "Projects"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .projects
            .iter()
            .map(|p| Item {
                id: ItemId::Folder(paths::expand(&p.path)),
                line: Line::from(vec![
                    dot(p.health),
                    Span::raw(format!("{:<30}", view::short_path(&p.path, 29))),
                    Span::styled(p.owner.clone(), dim()),
                ]),
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "No project folders yet: `seat link <seat> <folder>`.",
        )]
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        (
            " project ".into(),
            project(c, id).map_or(ACCENT, |p| color(p.health)),
        )
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(p) = project(c, id) else {
            return Vec::new();
        };
        let preset = if p.preset == "-" {
            "-".to_string()
        } else {
            format!("{} (apply: {})", p.preset, p.apply)
        };
        let mut facts = vec![
            Fact {
                label: "seat",
                value: p.owner.clone(),
                health: Health::Good,
            },
            Fact {
                label: "group",
                value: p.group.clone().unwrap_or_else(|| "-".into()),
                health: Health::Good,
            },
            Fact {
                label: "preset",
                value: preset,
                health: if p.preset_problems.is_empty() {
                    Health::Good
                } else {
                    Health::Bad
                },
            },
            Fact {
                label: "sessions",
                value: p.sessions.to_string(),
                health: Health::Good,
            },
            Fact {
                label: "last used",
                value: p.last_used.clone().unwrap_or_else(|| "-".into()),
                health: Health::Good,
            },
        ];
        if !p.exists {
            facts.push(Fact {
                label: "folder",
                value: "doesn't exist (`seat unlink --missing`)".into(),
                health: Health::Notice,
            });
        }
        let mut out: Vec<Line> = vec![Line::from(Span::styled(p.path.clone(), bold()))];
        out.extend(facts.iter().map(fact_line));
        for m in &p.preset_problems {
            out.push(Line::from(Span::styled(
                format!("  {m}"),
                Style::new().fg(Color::Red),
            )));
        }
        if let Some(seat) = c.cfg.seat(&p.owner) {
            out.push(Line::default());
            out.push(section("what a session here runs with"));
            match crate::preset::explain(c.cfg, seat, &paths::expand(&p.path), &[]) {
                Ok(text) => {
                    out.extend(text.lines().skip(2).map(|l| Line::from(format!("  {l}"))));
                }
                Err(e) => out.push(Line::from(format!("  unknown: {e:#}"))),
            }
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(p) = id.and_then(|id| project(c, id)) else {
            return Vec::new();
        };
        let dir = paths::expand(&p.path);
        let term = match c.cfg.seat(&p.owner) {
            Some(s) => Action::new(
                't',
                "terminal here",
                Cmd::Run {
                    seat: s.name.clone(),
                    act: Act::Term(dir.clone()),
                },
            ),
            None => Action::refuse(
                't',
                format!("no seat owns {}; open it from the Seats tab", p.path),
            ),
        };
        vec![
            term,
            Action::new('X', "unlink", Cmd::Do(Intent::Unlink { folder: dir })),
        ]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let Some(p) = project(c, id) else {
            return Vec::new();
        };
        let dir = paths::expand(&p.path);
        let link = |owner: &str| {
            Cmd::Do(Intent::Link {
                folder: dir.clone(),
                owner: owner.into(),
            })
        };
        let mut out = super::seat_drops(c, |s| (s != p.owner).then(|| (s.to_string(), link(s))));
        if p.owner != "any" {
            out.push(Drop {
                target: Target::Any,
                label: "any seat".into(),
                cmd: link("any"),
            });
        }
        out.push(Drop {
            target: Target::Unlink,
            label: "unlink".into(),
            cmd: Cmd::Do(Intent::Unlink { folder: dir }),
        });
        out
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let Some(p) = project(c, id) else {
            return Vec::new();
        };
        let folder = paths::expand(&p.path);
        let mut owners: Vec<String> = c.cfg.seats.iter().map(|s| s.name.clone()).collect();
        owners.push(crate::config::ANY.into());
        owners.push(crate::config::NONE.into());
        vec![
            Field::choice(
                "seat",
                p.owner.clone(),
                owners.into_iter().map(|o| {
                    let cmd = Cmd::Do(Intent::Link {
                        folder: folder.clone(),
                        owner: o.clone(),
                    });
                    (o, cmd)
                }),
            )
            .key('l'),
            // The environment its sessions get vault values for.
            Field::choice(
                "environment",
                c.cfg
                    .folders
                    .iter()
                    .find(|f| paths::from_home(&f.path) == folder)
                    .map_or(crate::vault::DEFAULT_ENV, crate::vault::env_of)
                    .to_string(),
                crate::vault::environments(c.cfg).into_iter().map(|env| {
                    let cmd = Cmd::Do(Intent::FolderEnv {
                        folder: folder.clone(),
                        env: (env != crate::vault::DEFAULT_ENV).then(|| env.clone()),
                    });
                    (env, cmd)
                }),
            ),
        ]
    }
}
