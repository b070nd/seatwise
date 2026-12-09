use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane};
use super::super::widgets::{ACCENT, bar, color, dim, dot, fact_line, hint, project_rows, section};
use super::running;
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

    fn needs_processes(&self) -> bool {
        true
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.snap
            .seats
            .iter()
            .map(|s| {
                let mut spans = vec![
                    dot(s.health),
                    Span::styled(
                        format!("{:<10}", super::super::widgets::truncate(&s.name, 9)),
                        if s.enabled {
                            Style::new().add_modifier(Modifier::BOLD)
                        } else {
                            dim()
                        },
                    ),
                    Span::styled(
                        format!("{:<12}", super::super::widgets::truncate(&s.status, 11)),
                        Style::new().fg(color(s.health)),
                    ),
                ];
                if let Some(seat) = c.cfg.seat(&s.name) {
                    spans.extend(running::row_tail(c, seat));
                }
                Item {
                    id: ItemId::Seat(s.name.clone()),
                    line: Line::from(spans),
                }
            })
            .chain(running::app_row(c))
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "No seats yet: `seat init`, or `seat add <name>`.",
        )]
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        if *id == ItemId::App {
            return (" desktop app · updates ".into(), ACCENT);
        }
        view(c, id).map_or((" seat ".into(), ACCENT), |s| {
            (format!(" {} · {} ", s.name, s.agent), color(s.health))
        })
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        if *id == ItemId::App {
            return running::app_card(c);
        }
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
        // Whether its desktop app runs is in the running part below, read on the snapshot's clock: the view's own
        // line was read when the config last changed, and could say otherwise.
        out.extend(
            s.facts
                .iter()
                .filter(|f| f.label != "desktop")
                .map(fact_line),
        );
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
            out.push(Line::default());
            out.extend(running::card(c, seat));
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
        if id == Some(&ItemId::App) {
            return running::app_actions(c);
        }
        let Some(ItemId::Seat(name)) = id else {
            return Vec::new();
        };
        let Some(seat) = c.cfg.seat(name) else {
            return Vec::new();
        };
        let mut out = running::actions(c, seat);
        out.push(Action::new('u', "usage", Cmd::Usage(name.clone())));
        out
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        if *id == ItemId::App {
            return running::app_fields(c);
        }
        let ItemId::Seat(name) = id else {
            return Vec::new();
        };
        let Some(seat) = c.cfg.seat(name) else {
            return Vec::new();
        };
        let enforcement = Field::choice(
            "enforcement",
            seat.enforcement.map_or("global", Enforcement::as_str),
            ["global", "off", "warn", "strict"].map(|v| {
                (
                    v.to_string(),
                    Cmd::Do(Intent::Enforcement {
                        seat: name.clone(),
                        level: Enforcement::parse(v),
                    }),
                )
            }),
        )
        .key('e');
        let sandbox_now = seat.sandbox.map_or("off", |l| l.as_str());
        let sandbox = if c.from_session {
            Field::new(
                "sandbox",
                sandbox_now,
                Control::Locked("a seat's sandbox is set by a person, not from a session".into()),
            )
        } else {
            let mut levels: Vec<Option<crate::sandbox::Level>> = vec![None];
            levels.extend(crate::sandbox::LEVELS.iter().copied().map(Some));
            Field::choice(
                "sandbox",
                sandbox_now,
                levels.into_iter().map(|l| {
                    (
                        l.map_or("off", |l| l.as_str()).to_string(),
                        super::sandbox_cmd(c, name, l),
                    )
                }),
            )
        }
        .key('b');
        let run: Vec<Action> = running::actions(c, seat);
        // The same actions as the bar's, named shorter on their buttons.
        let pick = |keys: &[(char, &str)]| -> Vec<Action> {
            keys.iter()
                .filter_map(|(k, label)| {
                    run.iter()
                        .find(|a| a.key == *k && !a.hidden)
                        .map(|a| Action {
                            label: (*label).into(),
                            ..a.clone()
                        })
                })
                .collect()
        };
        let desktop = if seat.agent == crate::config::Agent::Claude {
            let (word, _) = running::desktop_word(c, seat);
            let word = word
                .trim_start_matches("desktop")
                .trim_start_matches(':')
                .trim();
            let up = running::desktop_of(c, seat).is_some();
            Field::new(
                "desktop",
                word,
                Control::Buttons(if up {
                    pick(&[('R', "restart"), ('x', "quit")])
                } else {
                    pick(&[('d', "start")])
                }),
            )
        } else {
            Field::new("desktop", "none for Codex", Control::Show)
        };
        let dir = running::term_dir(c, name);
        vec![
            Field::new(
                "enabled",
                if seat.enabled { "yes" } else { "no" },
                Control::Toggle {
                    on: seat.enabled,
                    cmd: Cmd::Do(Intent::SeatOn {
                        seat: name.clone(),
                        on: !seat.enabled,
                    }),
                },
            )
            .key(' '),
            enforcement,
            sandbox,
            desktop,
            Field::new(
                "terminal",
                crate::paths::contract(&dir),
                Control::Buttons(pick(&[('t', "open")])),
            ),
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
