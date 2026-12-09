//! The Team tab: the org chart. The team, its roles in the order work reaches them (the Markov chain of the board,
//! `flow`), each role's seats, and what the chain suggests. Space switches the selected part on or off.

use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane};
use super::super::widgets::{badge, bar, bold, color, dim, dot, fact, hint, section};
use crate::blueprint::{self, Shape};
use crate::flow::{self, Flow, Node};
use crate::intent::Intent;
use crate::view::Health;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Team;

fn flow_of(c: &Ctx) -> Flow {
    let paused: Vec<String> = c.snap.paused.keys().cloned().collect();
    flow::of(c.cfg, &c.snap.tasks, &paused)
}

fn pct(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

fn on_off(on: bool) -> Span<'static> {
    if on {
        Span::styled("on  ", Style::new().fg(Color::Green))
    } else {
        Span::styled("off ", Style::new().fg(Color::DarkGray))
    }
}

/// What a seat's row says: live, paused or offline.
fn seat_state(c: &Ctx, seat: &str) -> (&'static str, Health) {
    if c.snap.paused.contains_key(seat) {
        return ("paused", Health::Notice);
    }
    match c.snap.team.iter().find(|m| m.seat == seat).map(|m| m.state) {
        Some("live") => ("live", Health::Good),
        _ => ("offline", Health::Off),
    }
}

/// The three shapes, each staging a blueprint with the seats dealt round.
fn shapes(c: &Ctx) -> Vec<Action> {
    let seats: Vec<&str> = c
        .cfg
        .seats
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.as_str())
        .collect();
    [
        ('f', Shape::Functional),
        ('d', Shape::Divisional),
        ('o', Shape::Chart),
        ('h', Shape::Chain),
        ('t', Shape::Topologies),
        ('m', Shape::Matrix),
        ('x', Shape::Cross),
    ]
    .into_iter()
    .map(|(key, shape)| {
        let names = shape.roles();
        let roles: Vec<(String, Vec<String>)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let picked = blueprint::default_seats(shape, &seats, i, names.len());
                (
                    n.to_string(),
                    picked.iter().map(|s| s.to_string()).collect(),
                )
            })
            .collect();
        Action::new(
            key,
            shape.about().split(':').next().unwrap_or("").to_string(),
            Cmd::Seq(vec![
                Cmd::Do(Intent::Blueprint(Box::new(blueprint::template(
                    shape, &roles,
                )))),
                Cmd::Select(ItemId::Team),
            ]),
        )
    })
    .collect()
}

impl Pane for Team {
    fn title(&self) -> &'static str {
        "Team"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        if c.cfg.roles.is_empty() {
            return Vec::new();
        }
        let f = flow_of(c);
        let mut head = vec![
            Span::styled("◆ team     ", bold()),
            on_off(c.cfg.team.enabled),
            Span::styled(format!("{} task(s)", f.tasks), dim()),
        ];
        if let Some(p) = f.p_done {
            head.push(Span::styled(format!(" · {} end done", pct(p)), dim()));
        }
        let mut out = vec![Item {
            id: ItemId::Team,
            line: Line::from(head),
        }];
        for n in f.nodes.iter().filter(|n| n.role) {
            let health = match (n.on, n.open > 0 && n.seats == 0) {
                (false, _) => Health::Off,
                (true, true) => Health::Notice,
                _ => Health::Good,
            };
            let mut spans = vec![
                Span::raw("  "),
                dot(health),
                Span::styled(format!("{:<10}", n.name), bold()),
                on_off(n.on),
                Span::styled(format!("{} in {} open", n.arrived, n.open), dim()),
            ];
            if let Some(e) = f.out_of(&n.name).first() {
                spans.push(Span::styled(format!("  → {} {}", e.to, pct(e.p)), dim()));
            }
            out.push(Item {
                id: ItemId::Role(n.name.clone()),
                line: Line::from(spans),
            });
            for seat in &c.cfg.roles[&n.name].seats {
                let (state, h) = seat_state(c, seat);
                out.push(Item {
                    id: ItemId::Member {
                        role: n.name.clone(),
                        seat: seat.clone(),
                    },
                    line: Line::from(vec![
                        Span::raw("      · "),
                        Span::raw(format!("{seat:<10}")),
                        Span::styled(state, Style::new().fg(color(h))),
                    ]),
                });
            }
        }
        for (i, s) in f.suggestions.iter().enumerate() {
            out.push(Item {
                id: ItemId::Suggestion(i),
                line: Line::from(vec![
                    Span::styled(format!("  ★ {} ", i + 1), Style::new().fg(Color::Yellow)),
                    Span::raw(s.text.clone()),
                ]),
            });
        }
        out
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![
            Line::from("No team yet."),
            Line::default(),
            Line::from(
                "i sets one up from a shape: an org chart, a cross-functional team or a chain of experts.",
            ),
            hint(
                "Or describe it and let a seat's agent draft it: seat team init \"a lead, two devs and a reviewer\"",
            ),
        ]
    }

    fn card_title(&self, _c: &Ctx, id: &ItemId) -> (String, Color) {
        let title = match id {
            ItemId::Team => "the team".into(),
            ItemId::Role(r) => format!("role {r}"),
            ItemId::Member { seat, role } => format!("{seat} · {role}"),
            ItemId::Suggestion(i) => format!("suggestion {}", i + 1),
            _ => "details".into(),
        };
        (format!(" {title} "), super::super::widgets::ACCENT)
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let f = flow_of(c);
        match id {
            ItemId::Team => team_card(c, &f),
            ItemId::Role(r) => f.node(r).map(|n| role_card(c, &f, n)).unwrap_or_default(),
            ItemId::Member { role, seat } => member_card(c, role, seat),
            ItemId::Suggestion(i) => f
                .suggestions
                .get(*i)
                .map(|s| {
                    vec![
                        Line::from(s.text.clone()),
                        Line::default(),
                        match &s.does {
                            Some(d) => hint(format!("a applies it: {d}")),
                            None => hint("not one change: do it by hand"),
                        },
                    ]
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        if c.cfg.roles.is_empty() {
            return vec![Action::new('i', "set up a team", Cmd::Choose(shapes(c)))];
        }
        match id {
            Some(ItemId::Member { seat, .. }) => {
                let paused = c.snap.paused.contains_key(seat);
                let label = if paused { "resume" } else { "pause" };
                vec![Action {
                    hidden: true,
                    ..Action::new(
                        'p',
                        label,
                        Cmd::Do(Intent::Pause {
                            seat: seat.clone(),
                            paused: !paused,
                        }),
                    )
                }]
            }
            Some(ItemId::Suggestion(i)) => match flow_of(c)
                .suggestions
                .get(*i)
                .and_then(|s| s.intent.clone())
            {
                Some(intent) => vec![Action::new('a', "apply", Cmd::Do(intent))],
                None => vec![Action::refuse('a', "not one change: do it by hand")],
            },
            _ => Vec::new(),
        }
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        let toggle = |label: &str, on: bool, cmd: Cmd| {
            Field::new(
                label,
                if on { "yes" } else { "no" },
                Control::Toggle { on, cmd },
            )
            .key(' ')
        };
        match id {
            ItemId::Team => {
                let on = c.cfg.team.enabled;
                vec![toggle("enabled", on, Cmd::Do(Intent::TeamOn { on: !on }))]
            }
            ItemId::Role(r) => {
                let on = c.cfg.roles.get(r).is_some_and(|x| x.enabled);
                vec![toggle(
                    "enabled",
                    on,
                    Cmd::Do(Intent::RoleOn {
                        role: r.clone(),
                        on: !on,
                    }),
                )]
            }
            ItemId::Member { seat, .. } => {
                let paused = c.snap.paused.contains_key(seat);
                vec![toggle(
                    "paused",
                    paused,
                    Cmd::Do(Intent::Pause {
                        seat: seat.clone(),
                        paused: !paused,
                    }),
                )]
            }
            ItemId::Suggestion(_) => vec![Field::new(
                "suggestion",
                "",
                Control::Buttons(self.actions(c, Some(id))),
            )],
            _ => Vec::new(),
        }
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        match id {
            ItemId::Member { seat, .. } => super::role_drops(c, seat),
            ItemId::Role(from) => edge_drops(c, from),
            _ => Vec::new(),
        }
    }
}

fn team_card(c: &Ctx, f: &Flow) -> Vec<Line<'static>> {
    let on = c.cfg.team.enabled;
    let roles_on = c
        .cfg
        .roles
        .keys()
        .filter(|r| crate::team::role_on(c.cfg, r))
        .count();
    let mut out = vec![
        badge(
            if on { "on" } else { "off" },
            if on { Color::Green } else { Color::DarkGray },
        ),
        Line::default(),
        fact("roles", format!("{} ({roles_on} on)", c.cfg.roles.len())),
        fact("rules", c.cfg.rules.len().to_string()),
        fact("tasks", f.tasks.to_string()),
        fact("end done", f.p_done.map_or_else(|| "-".into(), pct)),
        fact(
            "steps",
            f.steps
                .map_or_else(|| "-".into(), |s| format!("{s:.1} on average")),
        ),
        Line::default(),
        section("likeliest way"),
    ];
    if f.path.is_empty() {
        out.push(hint(
            "  no work yet: the chain is learned from the board's tasks",
        ));
    } else {
        let path: Vec<String> = f
            .path
            .iter()
            .map(|(s, p)| format!("{s} ({})", pct(*p)))
            .collect();
        out.push(Line::from(format!("  start → {}", path.join(" → "))));
    }
    out.push(Line::default());
    out.push(section("handoffs"));
    let mut edges: Vec<_> = f.edges.iter().collect();
    edges.sort_by_key(|e| std::cmp::Reverse(e.count));
    if edges.is_empty() {
        out.push(Line::from("  none yet"));
    }
    for e in edges.into_iter().take(12) {
        let mut spans = vec![Span::raw(format!("  {:<10} → {:<10} ", e.from, e.to))];
        spans.extend(bar(e.p * 100.0, 10));
        spans.push(Span::styled(format!(" {} ({})", pct(e.p), e.count), dim()));
        out.push(Line::from(spans));
    }
    out
}

fn role_card(c: &Ctx, f: &Flow, n: &Node) -> Vec<Line<'static>> {
    let mut out = vec![
        badge(
            if n.on { "on" } else { "off" },
            if n.on { Color::Green } else { Color::DarkGray },
        ),
        Line::default(),
        fact("seats", format!("{} take its work now", n.seats)),
        fact("tasks in", n.arrived.to_string()),
        fact("open", n.open.to_string()),
        fact(
            "finished",
            format!(
                "{} done, {} failed, {} cancelled",
                n.done, n.failed, n.cancelled
            ),
        ),
        fact("ends done", n.p_done.map_or_else(|| "-".into(), pct)),
        fact("ends failed", n.p_failed.map_or_else(|| "-".into(), pct)),
        fact(
            "visits",
            n.visits
                .map_or_else(|| "-".into(), |v| format!("{v:.2} per task started")),
        ),
        fact(
            "takes",
            n.mean_secs.map_or_else(|| "-".into(), crate::board::span),
        ),
    ];
    if let Some(r) = c.cfg.roles.get(&n.name) {
        if let Some(l) = r.sandbox {
            out.push(fact(
                "sandbox",
                format!("{} (holds even when off)", l.as_str()),
            ));
        }
        if let Some(i) = &r.instructions {
            out.push(Line::default());
            out.push(section("told"));
            out.push(Line::from(format!("  {i}")));
        }
    }
    out.push(Line::default());
    out.push(section("hands on to"));
    let next = f.out_of(&n.name);
    if next.is_empty() {
        out.push(Line::from("  nothing yet"));
    }
    for e in next {
        let mut spans = vec![Span::raw(format!("  {:<10} ", e.to))];
        spans.extend(bar(e.p * 100.0, 10));
        spans.push(Span::styled(format!(" {} ({})", pct(e.p), e.count), dim()));
        out.push(Line::from(spans));
    }
    out.push(Line::default());
    out.push(section("gets work from"));
    let from: Vec<String> = f
        .edges
        .iter()
        .filter(|e| e.to == n.name)
        .map(|e| format!("{} ({})", e.from, e.count))
        .collect();
    out.push(Line::from(format!(
        "  {}",
        if from.is_empty() {
            "-".into()
        } else {
            from.join(", ")
        }
    )));
    out.push(Line::default());
    out.push(section("may"));
    for action in crate::team::Action::ALL {
        let targets: Vec<&str> = c
            .cfg
            .rules
            .iter()
            .filter(|r| r.allow.contains(&action) && r.from == n.name)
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

fn member_card(c: &Ctx, role: &str, seat: &str) -> Vec<Line<'static>> {
    let (state, h) = seat_state(c, seat);
    let m = c.snap.team.iter().find(|m| m.seat == seat);
    let mut out = vec![
        badge(state, color(h)),
        Line::default(),
        fact("role", role.to_string()),
        fact("all roles", crate::team::roles_held(c.cfg, seat).join(", ")),
        fact(
            "sandbox",
            c.cfg
                .seat(seat)
                .map(|s| crate::sandbox::label(c.cfg, s))
                .unwrap_or_else(|| "-".into()),
        ),
    ];
    if let Some(m) = m {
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
        out.push(fact("sessions", m.sessions.to_string()));
        out.push(fact(
            "last seen",
            m.seen
                .map(crate::board::ago)
                .unwrap_or_else(|| "never".into()),
        ));
        out.push(fact("unread", m.unread.to_string()));
    }
    if let Some(p) = c.snap.paused.get(seat) {
        out.push(fact(
            "paused",
            format!(
                "by {} {}{}",
                p.by,
                crate::board::ago(p.at),
                p.reason
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
        ));
    }
    out.push(Line::default());
    out.push(section("tasks waiting for it"));
    let tasks: Vec<_> = c
        .snap
        .tasks
        .iter()
        .filter(|t| crate::team::for_seat(c.cfg, t, seat))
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
    out
}

/// A role dragged onto another adds the next edge from it: message, then task, then manage, then none again.
fn edge_drops(c: &Ctx, from: &str) -> Vec<Drop> {
    use crate::team::Action;
    c.cfg
        .roles
        .keys()
        .filter(|to| to.as_str() != from)
        .map(|to| {
            let mut has: Vec<Action> = Vec::new();
            for r in c.cfg.rules.iter().filter(|r| r.from == from && r.to == *to) {
                for a in &r.allow {
                    if !has.contains(a) {
                        has.push(*a);
                    }
                }
            }
            let next = [Action::Message, Action::Task, Action::Manage]
                .into_iter()
                .find(|a| !has.contains(a));
            let (label, allow) = match next {
                Some(a) if has.is_empty() => (a.as_str().to_string(), vec![a]),
                Some(a) => {
                    let mut allow = has.clone();
                    allow.push(a);
                    (format!("+ {}", a.as_str()), allow)
                }
                None => ("remove".to_string(), Vec::new()),
            };
            Drop {
                target: super::super::model::Target::Role(to.clone()),
                label: format!("→ {to}: {label}"),
                cmd: Cmd::Do(Intent::Edge {
                    from: from.to_string(),
                    to: to.clone(),
                    allow,
                }),
            }
        })
        .collect()
}
