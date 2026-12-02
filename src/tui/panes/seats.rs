use super::super::model::{Action, Cmd, Ctx, Drop, Item, ItemId, Pane};
use super::super::widgets::{ACCENT, bar, color, dim, dot, fact_line, hint, project_rows, section};
use crate::config::Enforcement;
use crate::intent::Intent;
use crate::view::SeatView;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub struct Seats;

fn view<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a SeatView> {
    match id {
        ItemId::Seat(n) => c.snap.seats.iter().find(|s| s.name == *n),
        _ => None,
    }
}

impl Pane for Seats {
    fn title(&self) -> &'static str {
        "Seats"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .seats
            .iter()
            .map(|s| Item {
                id: ItemId::Seat(s.name.clone()),
                line: Line::from(vec![
                    dot(s.health),
                    Span::styled(
                        format!("{:<12}", s.name),
                        if s.enabled {
                            Style::new().add_modifier(Modifier::BOLD)
                        } else {
                            dim()
                        },
                    ),
                    Span::styled(format!("{:<7}", s.agent), dim()),
                    Span::styled(s.status.clone(), Style::new().fg(color(s.health))),
                ]),
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "No seats yet: `seat init`, or `seat add <name>`.",
        )]
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        view(c, id).map_or((" seat ".into(), ACCENT), |s| {
            (format!(" {} · {} ", s.name, s.agent), color(s.health))
        })
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some(s) = view(c, id) else {
            return Vec::new();
        };
        let mut head = vec![
            Span::styled(
                format!(" {} ", s.status.to_uppercase()),
                Style::new()
                    .fg(Color::Black)
                    .bg(color(s.health))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
        ];
        if !s.aliases.is_empty() {
            head.push(Span::styled(
                format!("also {}", s.aliases.join(", ")),
                dim(),
            ));
        }
        let mut out: Vec<Line> = vec![Line::from(head), Line::default()];
        out.extend(s.facts.iter().map(fact_line));
        if let Some(seat) = c.cfg.seat(&s.name) {
            out.push(super::super::widgets::fact(
                "sandbox",
                crate::sandbox::label(c.cfg, seat),
            ));
            if seat.agent == crate::config::Agent::Claude {
                out.push(super::super::widgets::fact(
                    "skill list",
                    crate::listing::label(&seat.config_dir()),
                ));
            }
        }
        out.push(Line::default());
        out.push(section("usage"));
        match c.usage.get(&s.name) {
            None => out.push(hint(
                "  u loads this seat's limits (asks the vendor's usage endpoint)",
            )),
            Some(Err(e)) => out.push(Line::from(Span::styled(
                format!("  {e}"),
                Style::new().fg(Color::Yellow),
            ))),
            Some(Ok(u)) if u.windows.is_empty() => out.push(Line::from("  no limits reported")),
            Some(Ok(u)) => {
                for w in &u.windows {
                    let mut spans = vec![Span::raw(format!(
                        "  {:<9}",
                        crate::usage::window_label(&w.name)
                    ))];
                    spans.extend(bar(w.utilization, 24));
                    spans.push(Span::raw(format!(" {:>4.0}%", w.utilization)));
                    if let Some(r) = &w.resets_at {
                        spans.push(Span::styled(
                            format!("  resets {}", crate::usage::short_time(r)),
                            dim(),
                        ));
                    }
                    if let Some(p) = crate::usage::pace(w, crate::usage::now()) {
                        spans.push(Span::styled(format!("  {}", p.text()), dim()));
                    }
                    out.push(Line::from(spans));
                }
            }
        }
        out.push(Line::default());
        out.push(section(&format!("projects ({})", s.projects.len())));
        if s.projects.is_empty() {
            out.push(hint(format!(
                "  none yet: drag a project here from the Projects tab, or `seat link {} <folder>`",
                s.name
            )));
        } else {
            out.extend(project_rows(&s.projects, false));
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(ItemId::Seat(name)) = id else {
            return Vec::new();
        };
        let Some(seat) = c.cfg.seat(name) else {
            return Vec::new();
        };
        let now = seat.enforcement.map_or("global", Enforcement::as_str);
        let next = super::super::widgets::cycle(&["global", "off", "warn", "strict"], now);
        let sandbox_now = seat.sandbox.map_or("off", |l| l.as_str());
        let sandbox_next =
            super::super::widgets::cycle(&["off", "read", "write", "full"], sandbox_now);
        vec![
            Action::new(
                ' ',
                if seat.enabled { "disable" } else { "enable" },
                Cmd::Do(Intent::SeatOn {
                    seat: name.clone(),
                    on: !seat.enabled,
                }),
            ),
            Action::new(
                'e',
                format!("enforcement → {next}"),
                Cmd::Do(Intent::Enforcement {
                    seat: name.clone(),
                    level: Enforcement::parse(next),
                }),
            ),
            Action::new(
                'b',
                format!("sandbox → {sandbox_next}"),
                super::sandbox_cmd(c, name, crate::sandbox::Level::parse(sandbox_next)),
            ),
            Action::new('u', "usage", Cmd::Usage(name.clone())),
        ]
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let ItemId::Seat(name) = id else {
            return Vec::new();
        };
        let mut out = super::role_drops(c, name);
        out.extend(super::sandbox_drops(c, name));
        out
    }
}
