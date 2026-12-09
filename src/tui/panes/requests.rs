use super::super::input::{Prompt, Then};
use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane, Target};
use super::super::widgets::{badge, bold, dim, fact, hint};
use crate::board::{Decision, Request};
use crate::intent::Intent;
use crate::team::Ask;
use crate::view;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Requests;

fn request<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Request> {
    match id {
        ItemId::Request(n) => c.snap.requests.iter().find(|r| r.id == *n),
        _ => None,
    }
}

fn approve(c: &Ctx, r: &Request) -> Cmd {
    if c.dirty {
        return Cmd::Say(
            "write (w) or drop your changes first: approving writes the config".into(),
        );
    }
    Cmd::Confirm {
        ask: format!(
            "approve {} for seat '{}' ({} {})? It changes and writes the config. a again or y does it, n doesn't",
            r.id,
            r.seat,
            r.kind.as_str(),
            r.name
        ),
        key: 'a',
        yes: Box::new(Cmd::Do(Intent::Decide {
            request: r.id.clone(),
            approve: true,
            reason: None,
        })),
    }
}

fn deny(r: &Request) -> Cmd {
    Cmd::Ask(Prompt::new(
        format!("deny {} because (optional)", r.id),
        String::new(),
        Then::Deny { id: r.id.clone() },
    ))
}

impl Pane for Requests {
    fn title(&self) -> &'static str {
        "Requests"
    }

    fn badge(&self, c: &Ctx) -> Option<usize> {
        let n = c
            .snap
            .requests
            .iter()
            .filter(|r| r.status == Decision::Pending)
            .count();
        (n > 0).then_some(n)
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .requests
            .iter()
            .map(|r| {
                let (mark, col) = match r.status {
                    Decision::Pending => ("? ", Color::Yellow),
                    Decision::Approved => ("✓ ", Color::Green),
                    Decision::Denied => ("✗ ", Color::DarkGray),
                };
                Item {
                    id: ItemId::Request(r.id.clone()),
                    line: Line::from(vec![
                        Span::styled(mark, Style::new().fg(col)),
                        Span::styled(format!("{:<10}", r.seat), bold()),
                        Span::styled(format!("{:<8}", r.kind.as_str()), dim()),
                        Span::styled(view::short_path(&r.name, 20), Style::new().fg(col)),
                    ]),
                }
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "No requests. A seat files one with its `request` tool when it finds a role, a vault entry, a rule \
             or its sandbox too tight.",
        )]
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(r) = request(c, id) else {
            return Vec::new();
        };
        let mut out = vec![
            badge(
                r.status.as_str(),
                match r.status {
                    Decision::Pending => Color::Yellow,
                    Decision::Approved => Color::Green,
                    Decision::Denied => Color::DarkGray,
                },
            ),
            Line::default(),
        ];
        let what = match r.kind {
            Ask::Role => format!("to fill role '{}'", r.name),
            Ask::Grant => format!("vault entry '{}'", r.name),
            Ask::Rule => format!("a rule: {}", r.name.replacen(':', " to ", 1)),
            Ask::Sandbox => format!("a looser sandbox: {}", r.name),
        };
        out.push(fact("seat", r.seat.clone()));
        out.push(fact("asks for", what));
        out.push(fact("why", r.why.clone().unwrap_or_else(|| "-".into())));
        out.push(fact("asked", crate::board::ago(r.at)));
        out.push(fact("id", r.id.clone()));
        if let Some(d) = r.decided {
            out.push(fact(
                "decided",
                format!(
                    "{}{}",
                    crate::board::ago(d),
                    r.reason
                        .as_ref()
                        .map(|x| format!(": {x}"))
                        .unwrap_or_default()
                ),
            ));
        }
        if r.status == Decision::Pending {
            out.push(Line::default());
            out.push(hint(
                "  a approves it: the config changes and is written, the seat is wired again, and it hears back. \
                 d denies it (you can give a reason). Or drag it onto approve / deny.",
            ));
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(r) = id.and_then(|id| request(c, id)) else {
            return Vec::new();
        };
        if r.status != Decision::Pending {
            let why = format!("request {} is already {}", r.id, r.status.as_str());
            return vec![Action::refuse('a', why.clone()), Action::refuse('d', why)];
        }
        vec![
            Action::new('a', "approve", approve(c, r)),
            Action::new('d', "deny…", deny(r)),
        ]
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let Some(r) = request(c, id) else {
            return Vec::new();
        };
        let control = if r.status == Decision::Pending {
            Control::Buttons(self.actions(c, Some(id)))
        } else {
            Control::Show
        };
        vec![Field::new("decision", r.status.as_str(), control)]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let Some(r) = request(c, id) else {
            return Vec::new();
        };
        if r.status != Decision::Pending {
            return Vec::new();
        }
        vec![
            Drop {
                target: Target::Approve,
                label: "approve".into(),
                cmd: approve(c, r),
            },
            Drop {
                target: Target::Deny,
                label: "deny".into(),
                cmd: deny(r),
            },
        ]
    }
}
