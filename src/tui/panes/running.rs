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
        None => ("desktop off", Health::Off),
        Some(i) if desktop::problem(c.cfg, s, i, c.exe).is_some() => {
            ("desktop: fix", Health::Notice)
        }
        Some(_) => ("desktop on", Health::Good),
    }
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
                            format!("{n} CLI"),
                            if n == 0 { dim() } else { Style::new() },
                        ),
                    ]),
                }
            })
            .collect()
    }

    fn card_title(&self, c: &Ctx, id: &ItemId) -> (String, Color) {
        (
            seat(c, id).map_or(" running ".into(), |s| format!(" {} · running ", s.name)),
            ACCENT,
        )
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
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
                Action::refuse('x', format!("seat '{name}' desktop isn't running")),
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
