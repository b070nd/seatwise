use super::super::input::{Prompt, Then};
use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane, Target};
use super::super::widgets::{badge, bold, dim, fact, hint, section};
use crate::board::{Status, Task};
use crate::intent::Intent;
use crate::view;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Tasks;

fn task<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Task> {
    match id {
        ItemId::Task(n) => c.snap.tasks.iter().find(|t| t.id == *n),
        _ => None,
    }
}

fn status_color(s: Status) -> Color {
    match s {
        Status::Open => Color::Yellow,
        Status::Claimed => Color::Cyan,
        Status::Done => Color::Green,
        Status::Failed => Color::Red,
        Status::Cancelled => Color::DarkGray,
    }
}

fn reassign(id: &str, to: String) -> Cmd {
    Cmd::Do(Intent::Reassign { id: id.into(), to })
}

impl Pane for Tasks {
    fn title(&self) -> &'static str {
        "Tasks"
    }

    fn badge(&self, c: &Ctx) -> Option<usize> {
        let n = c
            .snap
            .tasks
            .iter()
            .filter(|t| t.status == Status::Open)
            .count();
        (n > 0).then_some(n)
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .tasks
            .iter()
            .map(|t| Item {
                id: ItemId::Task(t.id.clone()),
                line: Line::from(vec![
                    Span::styled(
                        format!("{:<9}", t.status.as_str()),
                        Style::new().fg(status_color(t.status)),
                    ),
                    Span::styled(
                        format!(
                            "{:<11}",
                            view::short_path(t.owner.as_ref().unwrap_or(&t.to), 10)
                        ),
                        dim(),
                    ),
                    Span::styled(view::short_path(&t.title, 40), bold()),
                ]),
            })
            .collect()
    }

    fn empty(&self, c: &Ctx) -> Vec<Line<'static>> {
        if let Some(e) = &c.snap.tasks_error {
            return vec![
                Line::from(ratatui::text::Span::styled(
                    "The tasks can't be read, so this is not \"no tasks\":",
                    ratatui::style::Style::new().fg(ratatui::style::Color::Yellow),
                )),
                Line::from(format!("  {e}")),
            ];
        }
        let kuayle = if c.cfg.tasks.kuayle() {
            " They are Kuayle's issues: people add them there too."
        } else {
            ""
        };
        vec![Line::from(format!(
            "No tasks. A seat hands one over with its `task` tool, or you do: seat team assign <to> <title>.{kuayle}"
        ))]
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(t) = task(c, id) else {
            return Vec::new();
        };
        let mut out = vec![
            badge(t.status.as_str(), status_color(t.status)),
            Line::default(),
            Line::from(Span::styled(t.title.clone(), bold())),
            Line::default(),
            fact("id", t.id.clone()),
            fact("from", t.from.clone()),
            fact("to", t.to.clone()),
            fact("owner", t.owner.clone().unwrap_or_else(|| "-".into())),
            fact("folder", t.project.clone().unwrap_or_else(|| "-".into())),
            fact("updated", crate::board::ago(t.updated)),
        ];
        if !t.then.is_empty() {
            out.push(fact("then", t.then.join(" → ")));
        }
        if let Some(p) = &t.parent {
            out.push(fact("after", p.clone()));
        }
        if !t.body.trim().is_empty() {
            out.push(Line::default());
            out.push(section("what to do"));
            out.extend(t.body.lines().map(|l| Line::from(format!("  {l}"))));
        }
        if let Some(r) = &t.result {
            out.push(Line::default());
            out.push(section("result"));
            out.extend(r.lines().map(|l| Line::from(format!("  {l}"))));
        }
        out.push(Line::default());
        out.push(hint(
            "  drag it onto a seat or a role to hand it over, or onto cancel / reopen",
        ));
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(t) = id.and_then(|id| task(c, id)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !t.status.finished() {
            out.push(Action::new(
                'c',
                "cancel",
                Cmd::Do(Intent::TaskOpen {
                    id: t.id.clone(),
                    open: false,
                }),
            ));
        }
        if t.status != Status::Open && t.status != Status::Done {
            out.push(Action::new(
                'o',
                "reopen",
                Cmd::Do(Intent::TaskOpen {
                    id: t.id.clone(),
                    open: true,
                }),
            ));
        }
        out
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let Some(t) = task(c, id) else {
            return Vec::new();
        };
        let status = Field::new("status", t.status.as_str(), Control::Show);
        if t.status == Status::Done {
            return vec![status, Field::new("to", t.to.clone(), Control::Show)];
        }
        let reassign = |to: &str| {
            Cmd::Do(Intent::Reassign {
                id: t.id.clone(),
                to: to.into(),
            })
        };
        let mut options: Vec<(String, Cmd)> = c
            .cfg
            .seats
            .iter()
            .map(|s| s.name.clone())
            .chain(c.cfg.roles.keys().cloned())
            .chain(["*".to_string()])
            .map(|to| {
                let cmd = reassign(&to);
                (to, cmd)
            })
            .collect();
        options.push((
            "other…".into(),
            Cmd::Ask(Prompt::new(
                format!("hand task {} to (a seat, a role, #topic or *)", t.id),
                t.to.clone(),
                Then::Reassign { id: t.id.clone() },
            )),
        ));
        vec![status, Field::choice("to", t.to.clone(), options).key('h')]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let Some(t) = task(c, id) else {
            return Vec::new();
        };
        if t.status == Status::Done {
            return Vec::new();
        }
        let mut out = super::seat_drops(c, |s| Some((s.to_string(), reassign(&t.id, s.into()))));
        out.extend(c.cfg.roles.keys().map(|r| Drop {
            target: Target::Role(r.clone()),
            label: format!("role {r}"),
            cmd: reassign(&t.id, r.clone()),
        }));
        out.push(Drop {
            target: Target::Everyone,
            label: "everyone".into(),
            cmd: reassign(&t.id, "*".into()),
        });
        if !t.status.finished() {
            out.push(Drop {
                target: Target::Cancel,
                label: "cancel".into(),
                cmd: Cmd::Do(Intent::TaskOpen {
                    id: t.id.clone(),
                    open: false,
                }),
            });
        } else {
            out.push(Drop {
                target: Target::Reopen,
                label: "reopen".into(),
                cmd: Cmd::Do(Intent::TaskOpen {
                    id: t.id.clone(),
                    open: true,
                }),
            });
        }
        out
    }
}
