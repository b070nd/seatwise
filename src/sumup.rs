//! `seat sumup`: where things stand, from what seatwise itself keeps. It only reads: no logins, transcripts or
//! network. Inside a seat's session it shows only what concerns that seat.

use crate::board::{self, Task};
use crate::config::{Config, Seat};
use crate::error::{Code, UserError};
use crate::handoff::{self, Handoff, State};
use crate::{doctor, headroom, ps, sentinel, team, usage};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Entries listed under a heading; the command it names has the rest.
const SHOWN: usize = 3;

#[derive(Serialize)]
struct Tasks {
    waiting: Vec<Task>,
    running: Vec<Task>,
    failed: Vec<Task>,
}

#[derive(Serialize)]
struct Running {
    seat: String,
    count: usize,
}

#[derive(Serialize)]
struct Near {
    seat: String,
    window: String,
    percent: f64,
    resets_at: Option<String>,
}

pub struct Sumup {
    /// The seat of the session asking; none for a person.
    seat: Option<String>,
    handoffs: Vec<Handoff>,
    tasks: Tasks,
    requests: Vec<board::Request>,
    /// Board files that can't be read: what they hold is in none of the lists above.
    unreadable: usize,
    /// None when the process list couldn't be read.
    sessions: Option<Vec<Running>>,
    doctor: Option<doctor::Remembered>,
    sentinel: Option<sentinel::Counted>,
    usage: Vec<Near>,
}

/// The seat asking, by the same rule as the team commands: a session sees its own seat's matters only, and one that is
/// no configured seat's is refused.
fn asking(cfg: &Config) -> Result<Option<&Seat>> {
    match handoff::here(cfg) {
        Some(s) => Ok(Some(s)),
        None if crate::privacy::agent() => Err(UserError::new(
            "this is an agent session, but not one of a configured seat's",
        )
        .resolution("Run seat sumup inside a seat's session or in your own terminal")
        .code(Code::Refused)
        .into()),
        None => Ok(None),
    }
}

/// Whether a task is the seat's business: it put it on the board, took it, or is among those it is for.
fn concerns(cfg: &Config, task: &Task, seat: &str) -> bool {
    task.from == seat
        || task.owner.as_deref() == Some(seat)
        || team::Address::parse(cfg, &task.to).is_ok_and(|to| to.includes(cfg, seat))
}

fn running(sessions: Vec<ps::Session>, only: Option<&str>) -> Vec<Running> {
    let mut count = BTreeMap::<String, usize>::new();
    for s in sessions {
        if only.is_none_or(|seat| seat == s.seat) {
            *count.entry(s.seat).or_default() += 1;
        }
    }
    count
        .into_iter()
        .map(|(seat, count)| Running { seat, count })
        .collect()
}

pub fn gather(cfg: &Config) -> Result<Sumup> {
    let seat = asking(cfg)?;
    let only = seat.map(|s| s.name.as_str());
    let handoffs = handoff::visible(cfg)
        .into_iter()
        .filter(|h| !h.status.state.ended())
        .map(|mut h| {
            // Shown as `seat handoff list` would record it; nothing is written here.
            if h.status.pid.is_some() && matches!(handoff::live(&h), Ok(false)) {
                h.status.state = State::Stopped;
            }
            h
        })
        .collect();
    let mut tasks = Tasks {
        waiting: Vec::new(),
        running: Vec::new(),
        failed: Vec::new(),
    };
    for t in board::tasks(cfg)? {
        if only.is_some_and(|s| !concerns(cfg, &t, s)) {
            continue;
        }
        match t.status {
            board::Status::Open => tasks.waiting.push(t),
            board::Status::Claimed => tasks.running.push(t),
            board::Status::Failed => tasks.failed.push(t),
            board::Status::Done | board::Status::Cancelled => {}
        }
    }
    let requests = board::requests()
        .into_iter()
        .filter(|r| r.status == board::Decision::Pending)
        .filter(|r| only.is_none_or(|s| s == r.seat))
        .collect();
    let usage = cfg
        .seats
        .iter()
        .filter(|s| only.is_none_or(|o| o == s.name))
        .filter_map(|s| {
            let w = headroom::remembered_near(cfg, s)?;
            Some(Near {
                seat: s.name.clone(),
                window: w.name,
                percent: w.utilization,
                resets_at: w.resets_at,
            })
        })
        .collect();
    Ok(Sumup {
        handoffs,
        tasks,
        requests,
        unreadable: board::unreadable(),
        sessions: ps::sessions(cfg).ok().map(|s| running(s, only)),
        doctor: doctor::remembered(cfg, only),
        sentinel: sentinel::counted(only),
        usage,
        seat: only.map(String::from),
    })
}

/// A heading line, with up to [`SHOWN`] entries under it.
fn section(out: &mut String, name: &str, summary: &str, entries: Vec<String>) {
    out.push_str(&format!("{name:<10} {summary}\n"));
    for e in entries.iter().take(SHOWN) {
        out.push_str(&format!("             {e}\n"));
    }
    if entries.len() > SHOWN {
        out.push_str(&format!(
            "             and {} more\n",
            entries.len() - SHOWN
        ));
    }
}

fn task_line(t: &Task) -> String {
    format!(
        "{}  {:<7}  {}  {}",
        t.id,
        t.status.as_str(),
        t.owner.as_deref().unwrap_or(&t.to),
        t.title
    )
}

pub fn text(s: &Sumup) -> String {
    let mut out = String::new();
    if !s.handoffs.is_empty() {
        section(
            &mut out,
            "handoffs",
            &format!("{} open (`seat handoff list`)", s.handoffs.len()),
            s.handoffs.iter().map(handoff::line).collect(),
        );
    }
    let Tasks {
        waiting,
        running,
        failed,
    } = &s.tasks;
    if !(waiting.is_empty() && running.is_empty() && failed.is_empty()) {
        // Failed tasks are finished ones: only `--all` lists them.
        let command = if failed.is_empty() {
            "seat team tasks"
        } else {
            "seat team tasks --all"
        };
        section(
            &mut out,
            "tasks",
            &format!(
                "{} waiting, {} running, {} failed (`{command}`)",
                waiting.len(),
                running.len(),
                failed.len()
            ),
            // The newest failures first: they are what a catch-up is most likely about.
            failed
                .iter()
                .rev()
                .chain(running)
                .chain(waiting)
                .map(task_line)
                .collect(),
        );
    }
    if !s.requests.is_empty() {
        let n = s.requests.len();
        let who = match &s.seat {
            Some(_) => "pending",
            None if n == 1 => "waits for you",
            None => "wait for you",
        };
        section(
            &mut out,
            "requests",
            &format!("{n} {who} (`seat team requests`)"),
            s.requests
                .iter()
                .map(|r| format!("{}  {}  {} {}", r.id, r.seat, r.kind.as_str(), r.name))
                .collect(),
        );
    }
    if s.unreadable > 0 {
        section(
            &mut out,
            "board",
            &format!(
                "{} board file(s) couldn't be read, so the lists may be short",
                s.unreadable
            ),
            Vec::new(),
        );
    }
    if out.is_empty() {
        out.push_str("nothing waits: no open handoffs, team tasks or requests\n");
    }
    match &s.sessions {
        Some(running) if !running.is_empty() => {
            let total: usize = running.iter().map(|r| r.count).sum();
            let by: Vec<String> = running
                .iter()
                .map(|r| format!("{} {}", r.seat, r.count))
                .collect();
            section(
                &mut out,
                "sessions",
                &format!("{total} running: {} (`seat ps`)", by.join(", ")),
                Vec::new(),
            );
        }
        Some(_) => {}
        None => section(
            &mut out,
            "sessions",
            "the process list couldn't be read (`seat ps`)",
            Vec::new(),
        ),
    }
    let doctor = match &s.doctor {
        Some(d) if d.errors == 0 && d.warnings == 0 => {
            format!("nothing to fix {} (`seat doctor`)", board::ago(d.at))
        }
        Some(d) => format!(
            "{} error(s), {} warning(s) {} (`seat doctor`)",
            d.errors,
            d.warnings,
            board::ago(d.at)
        ),
        None => "not looked at since the config or an account last changed (`seat doctor`)".into(),
    };
    section(&mut out, "doctor", &doctor, Vec::new());
    if let Some(r) = s.sentinel.as_ref().filter(|r| r.findings > 0) {
        section(
            &mut out,
            "sentinel",
            &format!(
                "{} suggestion(s) in the report from {} (`seat sentinel`)",
                r.findings,
                board::ago(r.at)
            ),
            Vec::new(),
        );
    }
    for n in &s.usage {
        let resets = n
            .resets_at
            .as_deref()
            .map(|t| format!(" (resets {})", usage::short_time(t)))
            .unwrap_or_default();
        section(
            &mut out,
            "usage",
            &format!(
                "{} is at {:.0}% of its {} limit{resets} (`seat usage {}`)",
                n.seat,
                n.percent,
                usage::window_label(&n.window),
                n.seat
            ),
            Vec::new(),
        );
    }
    out
}

pub fn json_doc(s: &Sumup) -> Value {
    let handoffs: Vec<Value> = s.handoffs.iter().map(handoff::to_json).collect();
    json!({
        "schema": crate::machine::SCHEMA,
        "seat": s.seat,
        "handoffs": handoffs,
        "tasks": s.tasks,
        "requests": s.requests,
        "unreadable": s.unreadable,
        "sessions": s.sessions,
        "doctor": s.doctor,
        "sentinel": s.sentinel,
        "usage": s.usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_sessions_are_counted_by_seat_and_a_session_counts_only_its_own() {
        let session = |pid, seat: &str| ps::Session {
            unplaced: false,
            pid,
            seat: seat.into(),
            cwd: None,
            minutes: 1,
            preset: None,
        };
        let all = || vec![session(1, "a"), session(2, "b"), session(3, "a")];
        let counted = |only| {
            running(all(), only)
                .into_iter()
                .map(|r| (r.seat, r.count))
                .collect::<Vec<_>>()
        };
        assert_eq!(counted(None), [("a".into(), 2), ("b".into(), 1)]);
        assert_eq!(counted(Some("b")), [("b".into(), 1)]);
    }
}
