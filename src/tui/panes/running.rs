//! What runs on a seat (its desktop app, its CLI sessions) and the desktop app itself, for the Seats tab.

use super::super::model::{Act, Action, Cmd, Control, Ctx, Field, Item, ItemId};
use super::super::widgets::{bold, color, dim, dot, hint, section};
use crate::config::{Agent, Seat};
use crate::view::Health;
use crate::{desktop, paths, ps};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::path::PathBuf;

pub fn desktop_of<'a>(c: &'a Ctx, s: &Seat) -> Option<&'a desktop::Instance> {
    desktop::instance_of(s, &c.snap.desktops)
}

pub fn sessions_of<'a>(c: &'a Ctx, seat: &'a str) -> impl Iterator<Item = &'a ps::Session> {
    c.snap.sessions.iter().filter(move |x| x.seat == seat)
}

pub fn desktop_word(c: &Ctx, s: &Seat) -> (&'static str, Health) {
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
pub fn app_row(c: &Ctx) -> Option<Item> {
    let unlisted = c.snap.unlisted.is_some();
    if c.snap.updater.is_none() && without_seat(c).is_empty() && !unlisted {
        return None;
    }
    let staged = c.snap.updater.as_ref().and_then(|u| u.staged.clone());
    let plain = without_seat(c).len();
    let (word, health) = if c.running_job {
        ("updating…".to_string(), Health::Notice)
    } else if unlisted {
        ("windows unknown".to_string(), Health::Notice)
    } else if plain > 0 {
        (format!("{plain} without a seat"), Health::Notice)
    } else if let Some(v) = &staged {
        (format!("update {v} waits"), Health::Notice)
    } else {
        // What the updater has downloaded: nothing here asks for the latest version.
        ("no update downloaded".to_string(), Health::Good)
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
            Span::styled(format!("{word:<22}"), Style::new().fg(color(health))),
            Span::styled(version, dim()),
        ]),
    })
}

pub fn app_card(c: &Ctx) -> Vec<Line<'static>> {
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
    out.push(hint(
        "  seatwise reads what the app's updater has downloaded; it doesn't ask for the latest version",
    ));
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
                "  several seats' windows share one updater, so it can't install: U lets one install it alone, \
                  or `seat desktop --update --yes` from macOS Terminal (not a panel inside the app; c copies it)"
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
    if c.running_job || !c.run_log.is_empty() {
        out.push(Line::default());
        out.push(section(if c.running_job {
            "update running"
        } else {
            "last update"
        }));
        out.extend(c.run_log.iter().map(|l| Line::from(format!("  {l}"))));
        if c.run_log.is_empty() {
            out.push(hint("  started; nothing said yet"));
        }
    }
    out
}

/// What `U` would do, or why it can't.
fn update_action(c: &Ctx) -> Action {
    let staged = c.snap.updater.as_ref().and_then(|u| u.staged.clone());
    let refuse = |why: &str| Action::refuse('U', why);
    if c.running_job {
        return refuse("the desktop update is running");
    }
    if c.from_session {
        return refuse("updating the desktop apps is done by a person, not from a session");
    }
    match c.inside_app {
        None => {
            return refuse(
                "can't tell whether this screen runs inside the desktop app, which the update quits: from macOS \
                 Terminal, `seat desktop --update --yes` (c copies it)",
            );
        }
        Some(true) => {
            return refuse(
                "this screen runs inside the desktop app, which the update quits: run `seat tui` from macOS \
                 Terminal, or `seat desktop --update --yes` there (c copies it)",
            );
        }
        Some(false) => {}
    }
    if !without_seat(c).is_empty() {
        return refuse("quit the windows without a seat first (x): they share the updater too");
    }
    let (label, ask) = match &staged {
        Some(v) => (
            format!("install update {v}"),
            format!(
                "install {v}? Every seat's desktop window quits, one seat runs alone until the app is on {v} (up \
                 to 10 min), then the others start again. y does it, n doesn't"
            ),
        ),
        None => (
            "fetch an update".to_string(),
            "nothing is downloaded: let the app fetch an update? Every seat's desktop window quits and one seat \
             runs alone so the app can download and install one (up to 10 min), then the others start again. y \
             does it, n doesn't"
                .to_string(),
        ),
    };
    Action::new(
        'U',
        &label,
        Cmd::Confirm {
            ask,
            key: 'U',
            yes: Box::new(Cmd::Run {
                seat: String::new(),
                act: Act::Update { staged },
            }),
        },
    )
}

const UPDATE_COMMAND: &str = "seat desktop --update --yes";

/// The app's card at the top: the update, done here or copied for a terminal.
pub fn app_fields(c: &Ctx) -> Vec<Field> {
    let staged = c.snap.updater.as_ref().and_then(|u| u.staged.clone());
    let value = if c.running_job {
        "running…".to_string()
    } else {
        staged
            .as_ref()
            .map_or("none downloaded".to_string(), |v| format!("{v} downloaded"))
    };
    let update = Action {
        label: if staged.is_some() { "install" } else { "fetch" }.into(),
        // A refused one is shown all the same: pressing it says why not.
        hidden: false,
        ..update_action(c)
    };
    let buttons = if c.running_job {
        vec![copy_action()]
    } else {
        vec![update, copy_action()]
    };
    vec![Field::new("update", value, Control::Buttons(buttons))]
}

fn copy_action() -> Action {
    Action::new('c', "copy command", Cmd::Copy(UPDATE_COMMAND.into()))
}

pub fn app_actions(c: &Ctx) -> Vec<Action> {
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
    vec![quit, update_action(c), copy_action()]
}

/// Where a terminal opens for a seat: its most recently used project, else the home folder.
pub fn term_dir(c: &Ctx, seat: &str) -> PathBuf {
    c.snap
        .projects
        .iter()
        .find(|p| p.owner == seat && p.exists)
        .map_or_else(paths::home, |p| paths::expand(&p.path))
}

/// The seat's row, after its own columns: whether its desktop app and CLI sessions run.
pub fn row_tail(c: &Ctx, s: &Seat) -> Vec<Span<'static>> {
    let (word, health) = desktop_word(c, s);
    let n = sessions_of(c, &s.name).count();
    vec![
        Span::styled(format!("{word:<13}"), Style::new().fg(color(health))),
        Span::styled(
            if c.snap.unlisted.is_some() {
                "? CLI".to_string()
            } else {
                format!("{n} CLI")
            },
            if n == 0 { dim() } else { Style::new() },
        ),
    ]
}

/// What runs on the seat, as card lines.
pub fn card(c: &Ctx, s: &Seat) -> Vec<Line<'static>> {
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

/// Starting, stopping and opening what runs on the seat. The first is the default.
pub fn actions(c: &Ctx, s: &Seat) -> Vec<Action> {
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
