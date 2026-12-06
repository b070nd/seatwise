//! The "next seat with headroom" hint: when a seat is near its 5-hour or weekly limit, which other seats may do the
//! same work and still have room. Advice only: seatwise never switches seats.

use crate::config::{Agent, Config, Seat};
use crate::guard::Unassigned;
use crate::usage::{self, Usage};
use crate::{board, claude, folders, guard, paths};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A reading is reused this long: starts stay quick, and an agent's claim is told from what a person's run read.
const FRESH: i64 = 10 * 60;
/// A lookup that failed isn't repeated for this long, so that starts don't each wait for the same failure.
const RETRY: i64 = 2 * 60;

/// Where readings come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A recent one, else ask with the seat's own login.
    Ask,
    /// Only a recent one: nothing reads a login. For what an agent's session triggers.
    Remembered,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    at: i64,
    /// The account it was taken for ([`claude::account_mark`]); records of 0.18.0 and before don't say.
    #[serde(default)]
    account: Option<String>,
    /// `None`: the lookup failed.
    usage: Option<Usage>,
}

fn file(seat: &Seat) -> PathBuf {
    paths::data_dir()
        .join("usage")
        .join(format!("{}.json", seat.name))
}

fn keep(seat: &Seat, account: Option<String>, usage: Option<Usage>) {
    let kept = Kept {
        at: usage::now(),
        account,
        usage,
    };
    let file = file(seat);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(&kept) {
        let _ = crate::store::write(&file, text);
    }
}

/// Keeps a reading (percentages and reset times only) for `FRESH` seconds of reuse.
pub fn remember(seat: &Seat, usage: &Usage) {
    keep(seat, claude::account_mark(seat), Some(usage.clone()));
}

/// What is remembered about the account `seat` is on now. An account that can't be told matches nothing.
fn recall(seat: &Seat) -> Option<Kept> {
    let text = std::fs::read_to_string(file(seat)).ok()?;
    let kept: Kept = serde_json::from_str(&text).ok()?;
    if let Some(then) = &kept.account
        && claude::account_mark(seat).as_ref() != Some(then)
    {
        return None;
    }
    let lasts = if kept.usage.is_some() { FRESH } else { RETRY };
    // One from the future (the clock was wrong when it was kept) is not fresh.
    (0..lasts)
        .contains(&usage::now().saturating_sub(kept.at))
        .then_some(kept)
}

pub fn reading(seat: &Seat, source: Source) -> Option<Usage> {
    if let Some(kept) = recall(seat) {
        return kept.usage;
    }
    if source == Source::Remembered {
        return None;
    }
    // Taken before asking: a sign-in during the lookup must not claim its answer.
    let account = claude::account_mark(seat);
    let usage = usage::fetch(seat).ok();
    keep(seat, account, usage.clone());
    usage
}

/// A 5-hour or weekly window: the limits the hint is about.
fn limit(window: &usage::Window) -> bool {
    matches!(window.name.as_str(), "five_hour" | "seven_day")
}

/// The fuller of the 5-hour and weekly windows still running: its percent, name and reset.
fn fullest(usage: &Usage, now: i64) -> Option<&usage::Window> {
    usage
        .windows
        .iter()
        .filter(|w| limit(w))
        .filter(|w| !w.is_over(now))
        .max_by(|a, b| a.utilization.total_cmp(&b.utilization))
}

/// The window that puts `seat` near its limit, from a reading seatwise still remembers. Reads no login.
pub fn remembered_near(cfg: &Config, seat: &Seat) -> Option<usage::Window> {
    let usage = reading(seat, Source::Remembered)?;
    fullest(&usage, usage::now())
        .filter(|w| w.utilization >= f64::from(cfg.headroom.near))
        .cloned()
}

/// Whether `seat` may work in `dir`: the folder is its own or shared, or nobody's and the seat isn't held to folders.
fn may_work(cfg: &Config, seat: &Seat, dir: &Path) -> bool {
    let dir = folders::normalize(dir, &paths::home());
    guard::may_work(cfg, seat, &dir, Unassigned::ClosedIfEnforced).is_ok()
}

fn signed_in_as_pinned(seat: &Seat) -> bool {
    guard::check_account(seat, None).is_ok()
}

/// The hint for `seat`, if it is near its limit and another seat that passes `may` has room: the first sentence, and
/// the others by name with what they have left, most first. `read` gives a seat's usage.
fn advice(
    cfg: &Config,
    seat: &Seat,
    may: impl Fn(&Seat) -> bool,
    read: &mut dyn FnMut(&Seat) -> Option<Usage>,
) -> Option<(String, Vec<(String, f64)>)> {
    let now = usage::now();
    let near = f64::from(cfg.headroom.near);
    let mine = read(seat)?;
    let full = fullest(&mine, now).filter(|w| w.utilization >= near)?;
    let resets = full
        .resets_at
        .as_deref()
        .map(|t| format!(" (resets {})", usage::short_time(t)))
        .unwrap_or_default();
    let said = format!(
        "{} is at {:.0}% of its {} limit{resets}",
        seat.name,
        full.utilization,
        usage::window_label(&full.name)
    );
    let mut others: Vec<(String, f64)> = cfg
        .seats
        .iter()
        .filter(|s| s.name != seat.name && s.agent == Agent::Claude && cfg.is_enabled(s))
        .filter(|s| may(s) && signed_in_as_pinned(s))
        .filter_map(|s| {
            // A window that has reset leaves everything free; a reading with none says nothing about the room.
            let theirs = read(s)?;
            if !theirs.windows.iter().any(limit) {
                return None;
            }
            let used = fullest(&theirs, now).map_or(0.0, |w| w.utilization);
            (used < near).then(|| (s.name.clone(), 100.0 - used))
        })
        .collect();
    others.sort_by(|a, b| b.1.total_cmp(&a.1));
    (!others.is_empty()).then_some((said, others))
}

fn list(others: &[(String, f64)]) -> String {
    others
        .iter()
        .map(|(name, left)| format!("{name} ({left:.0}% left)"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// For work in a folder (`seat run`, `seat usage`).
pub fn for_folder(
    cfg: &Config,
    seat: &Seat,
    dir: &Path,
    read: &mut dyn FnMut(&Seat) -> Option<Usage>,
) -> Option<String> {
    if seat.agent != Agent::Claude {
        return None;
    }
    let (said, others) = advice(cfg, seat, |s| may_work(cfg, s, dir), read)?;
    Some(format!(
        "{said}; with room and allowed here: {}. To use one: seat run {}",
        list(&others),
        others[0].0
    ))
}

/// For a claimed task: the other seats its address reaches, not paused, and allowed in its project.
pub fn for_task(cfg: &Config, seat: &str, task: &board::Task, source: Source) -> Option<String> {
    if !cfg.headroom.hint {
        return None;
    }
    let seat = cfg.seat(seat).filter(|s| s.agent == Agent::Claude)?;
    let to = crate::team::Address::parse(cfg, &task.to).ok()?;
    let project = task.project.as_deref().map(paths::expand);
    let may = |s: &Seat| {
        to.includes(cfg, &s.name)
            && board::paused(&s.name).is_none()
            && project.as_deref().is_none_or(|dir| may_work(cfg, s, dir))
    };
    let (said, others) = advice(cfg, seat, may, &mut |s| reading(s, source))?;
    Some(format!("{said}; {} can also take this task", list(&others)))
}
