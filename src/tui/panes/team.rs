use super::super::model::{Action, Cmd, Ctx, Drop, Item, ItemId, Pane};
use super::super::widgets::{badge, bold, color, dim, dot, fact, section};
use crate::intent::Intent;
use crate::team::Member;
use crate::view::{self, Health};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Team;

fn member<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Member> {
    match id {
        ItemId::Seat(n) => c.snap.team.iter().find(|m| m.seat == *n),
        _ => None,
    }
}

impl Pane for Team {
    fn title(&self) -> &'static str {
        "Team"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .team
            .iter()
            .map(|m| {
                let health = match m.state {
                    "live" => Health::Good,
                    "paused" => Health::Notice,
                    _ => Health::Off,
                };
                let mut spans = vec![
                    dot(health),
                    Span::styled(format!("{:<10}", m.seat), bold()),
                    Span::styled(
                        format!("{:<14}", view::short_path(&m.roles.join(","), 13)),
                        dim(),
                    ),
                    Span::styled(format!("{:<8}", m.state), Style::new().fg(color(health))),
                ];
                if m.unread + m.open_tasks > 0 {
                    spans.push(Span::raw(format!("✉{} ☐{}", m.unread, m.open_tasks)));
                }
                Item {
                    id: ItemId::Seat(m.seat.clone()),
                    line: Line::from(spans),
                }
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "No team yet: put seats into roles ([role.<name>] seats = [...]) and allow what they may do \
             ([[rule]] from, to, allow). See the README, Teams.",
        )]
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(m) = member(c, id) else {
            return Vec::new();
        };
        let mut out = vec![
            badge(
                m.state,
                match m.state {
                    "live" => Color::Green,
                    "paused" => Color::Yellow,
                    _ => Color::DarkGray,
                },
            ),
            Line::default(),
        ];
        let paused = c.snap.paused.get(&m.seat);
        out.push(fact("roles", m.roles.join(", ")));
        out.push(fact(
            "status",
            format!(
                "{}{}",
                m.status.clone().unwrap_or_else(|| "-".into()),
                m.note
                    .as_ref()
                    .map(|n| format!(": {n}"))
                    .unwrap_or_default()
            ),
        ));
        out.push(fact(
            "sandbox",
            c.cfg
                .seat(&m.seat)
                .map(|s| crate::sandbox::label(c.cfg, s))
                .unwrap_or_else(|| "-".into()),
        ));
        out.push(fact("sessions", m.sessions.to_string()));
        out.push(fact(
            "last seen",
            m.seen
                .map(crate::board::ago)
                .unwrap_or_else(|| "never".into()),
        ));
        out.push(fact("unread", m.unread.to_string()));
        out.push(fact(
            "paused",
            paused
                .map(|p| {
                    format!(
                        "by {} {}{}",
                        p.by,
                        crate::board::ago(p.at),
                        p.reason
                            .as_ref()
                            .map(|r| format!(": {r}"))
                            .unwrap_or_default()
                    )
                })
                .unwrap_or_else(|| "no".into()),
        ));
        out.push(Line::default());
        out.push(section("tasks waiting for it"));
        let tasks: Vec<_> = c
            .snap
            .tasks
            .iter()
            .filter(|t| crate::team::for_seat(c.cfg, t, &m.seat))
            .collect();
        if tasks.is_empty() {
            out.push(Line::from("  none"));
        }
        for t in tasks {
            out.push(Line::from(format!(
                "  {} [{}] {}",
                t.id,
                t.status.as_str(),
                t.title
            )));
        }
        out.push(Line::default());
        out.push(section("may"));
        for action in crate::team::Action::ALL {
            let targets: Vec<&str> = c
                .cfg
                .rules
                .iter()
                .filter(|r| {
                    r.allow.contains(&action) && crate::team::names_seat(c.cfg, &r.from, &m.seat)
                })
                .map(|r| r.to.as_str())
                .collect();
            out.push(Line::from(format!(
                "  {:<8} {}",
                action.as_str(),
                if targets.is_empty() {
                    "-".to_string()
                } else {
                    targets.join(", ")
                }
            )));
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(m) = id.and_then(|id| member(c, id)) else {
            return Vec::new();
        };
        let paused = c.snap.paused.contains_key(&m.seat);
        vec![Action::new(
            'p',
            if paused { "resume" } else { "pause" },
            Cmd::Do(Intent::Pause {
                seat: m.seat.clone(),
                paused: !paused,
            }),
        )]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        match id {
            ItemId::Seat(n) => super::role_drops(c, n),
            _ => Vec::new(),
        }
    }
}
