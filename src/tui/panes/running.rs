use super::super::model::{Act, Action, Cmd, Ctx, Item, ItemId, Pane};
use super::super::widgets::{ACCENT, bold, color, dim, dot, hint, section};
use crate::config::{Agent, Seat};
use crate::view::Health;
use crate::{desktop, paths, ps};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::path::PathBuf;

pub struct Running;

fn seat<'a>(c: &'a Ctx, id: &ItemId) -> Option<&'a Seat> {
    match id {
        ItemId::Seat(n) => c.cfg.seat(n),
        _ => None,
    }
}

fn desktop_of<'a>(c: &'a Ctx, s: &Seat) -> Option<&'a desktop::Instance> {
    desktop::instance_of(s, &c.snap.desktops)
}

fn sessions_of<'a>(c: &'a Ctx, seat: &'a str) -> impl Iterator<Item = &'a ps::Session> {
    c.snap.sessions.iter().filter(move |x| x.seat == seat)
}

fn desktop_word(c: &Ctx, s: &Seat) -> (&'static str, Health) {
    if s.agent != Agent::Claude {
        return ("no desktop", Health::Off);
    }
    match desktop_of(c, s) {
        None if c.snap.unlisted.is_some() => ("desktop ?", Health::Notice),
        None => ("desktop off", Health::Off),
        Some(i) if desktop::problem(c.cfg, s, i, c.exe).is_some() => {
            ("desktop: fix", Health::Notice)
        }
        Some(_) => ("desktop on", Health::Good),
    }
}

/// What stands where "not running" would, when the process list couldn't be read.
fn unknown(why: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("  unknown: {why}"),
        Style::new().fg(Color::Yellow),
    ))
}

/// Windows of the desktop app that run without a seat: opened from the Dock or Finder, or relaunched by the updater.
fn without_seat<'a>(c: &'a Ctx) -> Vec<&'a desktop::Instance> {
    c.snap
        .desktops
        .iter()
        .filter(|i| i.seat.is_none())
        .collect()
}

/// How many seats' desktop windows run.
fn seats_up(c: &Ctx) -> usize {
    c.cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude && desktop_of(c, s).is_some())
        .count()
}

/// The desktop app's own row: shown when its updater could be read, or a window runs without a seat.
fn app_row(c: &Ctx) -> Option<Item> {
    let unlisted = c.snap.unlisted.is_some();
    if c.snap.updater.is_none() && without_seat(c).is_empty() && !unlisted {
        return None;
    }
    let staged = c.snap.updater.as_ref().and_then(|u| u.staged.clone());
    let plain = without_seat(c).len();
    let (word, health) = if unlisted {
        ("windows unknown".to_string(), Health::Notice)
    } else if plain > 0 {
        (format!("{plain} without a seat"), Health::Notice)
    } else if let Some(v) = &staged {
        (format!("update {v} waits"), Health::Notice)
    } else {
        ("up to date".to_string(), Health::Good)
    };
    let version = c
        .snap
        .updater
        .as_ref()
        .and_then(|u| u.installed.clone())
        .unwrap_or_default();
    Some(Item {
        id: ItemId::App,
        line: Line::from(vec![
            dot(health),
            Span::styled(format!("{:<10}", "app"), bold()),
            Span::styled(format!("{word:<20}"), Style::new().fg(color(health))),
            Span::styled(version, dim()),
        ]),
    })
}

fn app_card(c: &Ctx) -> Vec<Line<'static>> {
    let mut out = vec![section("desktop app")];
    let updater = c.snap.updater.clone();
    match &updater {
        Some(u) => {
            out.push(Line::from(format!("  {}", u.line())));
            out.push(Line::from(match &u.last_install {
                Some(t) => format!("  last update installed {t}"),
                None => "  no update installed yet, as far as the updater's log goes".into(),
            }));
        }
        None => out.push(hint("  the updater's state couldn't be read here")),
    }
    if let Some(why) = &c.snap.unlisted {
        out.push(Line::default());
        out.push(unknown(why));
        return out;
    }
    let up = seats_up(c);
    out.push(Line::from(format!("  {up} seat window(s) running")));
    if updater.as_ref().is_some_and(|u| u.staged.is_some()) {
        out.push(Line::from(Span::styled(
            if up > 1 {
                "  several seats' windows share one updater, so it can't install: from macOS Terminal (not a panel \
                  inside the app), `seat desktop --update --yes` lets one install it alone"
                    .to_string()
            } else {
                "  it installs when the app quits".to_string()
            },
            Style::new().fg(Color::Yellow),
        )));
    }
    out.push(Line::default());
    let plain = without_seat(c);
    out.push(section(&format!(
        "windows without a seat ({})",
        plain.len()
    )));
    if plain.is_empty() {
        out.push(hint("  none"));
    }
    let installed = updater.as_ref().and_then(|u| u.last_install.clone());
    for i in &plain {
        let why = if desktop::relaunched_by_updater(i, installed.as_deref()) {
            "relaunched by the updater after the update"
        } else {
            "opened from the Dock or Finder, or relaunched by the updater"
        };
        out.push(Line::from(format!("  {}", i.label())));
        out.push(Line::from(Span::styled(format!("    {why}"), dim())));
    }
    if !plain.is_empty() {
        out.push(Line::from(Span::styled(
            "  their Code sessions use ~/.claude without a seat, hooks or pinned org: x quits them",
            Style::new().fg(Color::Yellow),
        )));
    }
    out
}

fn app_actions(c: &Ctx) -> Vec<Action> {
    let plain = without_seat(c).len();
    let quit = if plain == 0 {
        Action::refuse('x', "no desktop window runs without a seat")
    } else {
        Action::new(
            'x',
            "quit windows without a seat",
            Cmd::Confirm {
                ask: format!(
                    "quit the {plain} desktop window(s) without a seat? x again or y does it, n doesn't"
                ),
                key: 'x',
                yes: Box::new(Cmd::Run {
                    seat: String::new(),
                    act: Act::QuitWithoutSeat,
                }),
            },
        )
    };
    vec![
        quit,
        Action::new(
            'U',
            "how to update",
            Cmd::Say(
                "from macOS Terminal (not a panel inside the app): `seat desktop --update` says what it would do, \
                 --yes does it"
                    .into(),
            ),
        ),
    ]
}

/// Where a terminal opens for a seat: its most recently used project, else the home folder.
pub fn term_dir(c: &Ctx, seat: &str) -> PathBuf {
    c.snap
        .projects
        .iter()
        .find(|p| p.owner == seat && p.exists)
        .map_or_else(paths::home, |p| paths::expand(&p.path))
}

impl Pane for Running {
    fn title(&self) -> &'static str {
        "Running"
    }

    fn needs_processes(&self) -> bool {
        true
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.cfg
            .seats
            .iter()
            .map(|s| {
                let (word, health) = desktop_word(c, s);
                let n = sessions_of(c, &s.name).count();
                Item {
                    id: ItemId::Seat(s.name.clone()),
                    line: Line::from(vec![
                        dot(health),
                        Span::styled(format!("{:<10}", s.name), bold()),
                        Span::styled(format!("{word:<13}"), Style::new().fg(color(health))),
                        Span::styled(
                            if c.snap.unlisted.is_some() {
                                "? CLI".to_string()
                            } else {
                                format!("{n} CLI")
                            },
                            if n == 0 { dim() } else { Style::new() },
                        ),
                    ]),
                }
            })
            .chain(app_row(c))
            .collect()
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        if *id == ItemId::App {
            return (" desktop app · updates ".into(), ACCENT);
        }
        (
            seat(c, id).map_or(" running ".into(), |s| format!(" {} · running ", s.name)),
            ACCENT,
        )
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        if *id == ItemId::App {
            return app_card(c);
        }
        let Some(s) = seat(c, id) else {
            return Vec::new();
        };
        let mut out = vec![section("desktop app")];
        if s.agent != Agent::Claude {
            out.push(Line::from("  Codex has no desktop app here"));
        } else if !cfg!(target_os = "macos") && c.live {
            out.push(Line::from("  the desktop app is for macOS"));
        } else {
            match desktop_of(c, s) {
                None if c.snap.unlisted.is_some() => {
                    out.extend(c.snap.unlisted.as_deref().map(unknown));
                }
                None => out.push(hint("  not running: d starts it on the seat")),
                Some(i) => {
                    out.push(Line::from(format!("  running: {}", i.label())));
                    if let Some(p) = desktop::problem(c.cfg, s, i, c.exe) {
                        out.push(Line::from(Span::styled(
                            format!("  {p}: R restarts it on the seat"),
                            Style::new().fg(Color::Yellow),
                        )));
                    }
                }
            }
        }
        out.push(Line::default());
        let mine: Vec<&ps::Session> = sessions_of(c, &s.name).collect();
        if let Some(why) = &c.snap.unlisted {
            out.push(section("CLI sessions"));
            out.push(unknown(why));
            return out;
        }
        out.push(section(&format!("CLI sessions ({})", mine.len())));
        if mine.is_empty() {
            out.push(hint("  none running"));
        }
        for x in mine {
            out.push(Line::from(vec![
                Span::raw(format!("  pid {:<7} {:>4}m  ", x.pid, x.minutes)),
                Span::raw(x.cwd.as_deref().map_or_else(|| "?".into(), paths::contract)),
                Span::styled(
                    x.preset
                        .as_deref()
                        .map_or(String::new(), |p| format!("  {p}")),
                    dim(),
                ),
            ]));
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        if id == Some(&ItemId::App) {
            return app_actions(c);
        }
        let Some(s) = id.and_then(|id| seat(c, id)) else {
            return Vec::new();
        };
        let name = s.name.clone();
        let dir = term_dir(c, &name);
        let term = Action::new(
            't',
            format!("terminal in {}", paths::contract(&dir)),
            Cmd::Run {
                seat: name.clone(),
                act: Act::Term(dir),
            },
        );
        if s.agent != Agent::Claude {
            let why = format!("seat '{name}' runs Codex, which has no desktop app here");
            return vec![
                term,
                Action::refuse('d', why.clone()),
                Action::refuse('x', why.clone()),
                Action::refuse('R', why),
            ];
        }
        let run = |act| Cmd::Run {
            seat: name.clone(),
            act,
        };
        let Some(pid) = desktop_of(c, s).map(|d| d.pid) else {
            return vec![
                Action::new('d', "start desktop", run(Act::Desktop)),
                term,
                Action::refuse(
                    'x',
                    if c.snap.unlisted.is_some() {
                        format!("whether seat '{name}' desktop runs is unknown")
                    } else {
                        format!("seat '{name}' desktop isn't running")
                    },
                ),
                // Nothing runs: a restart is a start.
                Action {
                    hidden: true,
                    ..Action::new('R', "restart desktop", run(Act::Desktop))
                },
            ];
        };
        let ask = |verb: &str, key: char, act| Cmd::Confirm {
            ask: format!(
                "{verb} seat '{name}' desktop (pid {pid})? Its Code sessions stop, as with Cmd-Q. {key} again or y \
                 does it, n doesn't"
            ),
            key,
            yes: Box::new(run(act)),
        };
        vec![
            Action::new('d', "start desktop", run(Act::Desktop)),
            term,
            Action::new('x', "quit desktop", ask("quit", 'x', Act::Quit)),
            Action::new('R', "restart desktop", ask("restart", 'R', Act::Restart)),
        ]
    }
}
