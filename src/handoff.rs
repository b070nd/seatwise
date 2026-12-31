//! `seat handoff`: work handed from a dialog (the desktop app, or any session) to a terminal session on the **same
//! seat**, and the result read back. Pull-first: nothing depends on messaging between sessions.
//!
//! A handoff is a folder, `<data dir>/handoff/<id>/`: `brief.md` (what to do; `brief-2.md`, ... are replies),
//! `meta.json`, `status.json`, `last.md` (the terminal session's last message) and `summary.md` (earlier rounds are
//! `summary-1.md`, ...). The terminal session is started with `seat run --handoff <id>`, so every folder and identity
//! check of `seat run` applies, and only that session gets the hooks that call [`hook`]. What people or the agent
//! write there passes through the redactor first. `meta.json` and `status.json` also hold folder paths and the
//! terminal's session id as they are; the id is never printed.

use crate::config::{Agent, Config, Enforcement, Owner, Seat, Worktree};
use crate::error::{Code, UserError, refused};
use crate::guard::{self, Barred, Unassigned};
use crate::{folders, git, link, paths, runlog, store};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// A brief larger than this is refused: it becomes part of a system prompt.
const BRIEF_BYTES: usize = 64 * 1024;
/// Characters of the brief put back after compaction (Claude Code caps a hook's added context).
const CONTEXT_CHARS: usize = 9_500;
const LAST_CHARS: usize = 20_000;
const HEAD_CHARS: usize = 200;
const GIT_LINES: usize = 50;
const TITLES: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub schema: u32,
    pub id: String,
    pub seat: String,
    pub agent: Agent,
    pub goal: String,
    /// The folder the terminal session starts in (the repository root, when there is one).
    pub project: PathBuf,
    /// Whether the session works in its own git worktree.
    pub worktree: bool,
    /// The commit the work starts from.
    pub base: Option<String>,
    pub created: u64,
    /// The terminal session's id, as its hooks report it. Never printed.
    pub terminal_session: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Written, and no session has reported yet.
    #[default]
    Open,
    Working,
    /// The last turn has ended and the session waits.
    Idle,
    /// The session is gone and never said goodbye.
    Stopped,
    Done,
    Closed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Working => "working",
            State::Idle => "idle",
            State::Stopped => "stopped",
            State::Done => "done",
            State::Closed => "closed",
        }
    }

    /// Nothing more happens by itself.
    pub fn ended(self) -> bool {
        matches!(self, State::Stopped | State::Done | State::Closed)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub state: State,
    pub turns: u32,
    pub last_turn_at: Option<u64>,
    /// The start of the last message.
    pub head: String,
    /// The folder the session runs in.
    pub dir: Option<PathBuf>,
    /// The process `seat run --handoff` became.
    pub pid: Option<u32>,
    /// When that process started: what tells it from a later process with the same id.
    pub pid_started: Option<u64>,
    pub reason: Option<String>,
    pub ended_at: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Handoff {
    pub meta: Meta,
    pub status: Status,
}

impl Handoff {
    /// Whether a session was ever started with it: `seat run` records its process, and its hooks move the state.
    pub fn started(&self) -> bool {
        self.status.pid.is_some() || self.status.state != State::Open
    }
}

pub fn root() -> PathBuf {
    paths::data_dir().join("handoff")
}

/// Ids are `h-MMDD-slug`; anything else (a path, say) is not one.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with("h-")
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn folder(id: &str) -> PathBuf {
    root().join(id)
}

/// Whether `path` (normalized) is a text a session of `seat` is pointed at: a brief, a follow-up or a summary of one
/// of the seat's own handoffs.
pub fn own_text(seat: &Seat, path: &Path) -> bool {
    let root = folders::normalize(&root(), &paths::home());
    let Ok(rest) = path.strip_prefix(&root) else {
        return false;
    };
    let mut parts = rest.components().map(|c| c.as_os_str().to_str());
    let (Some(Some(id)), Some(Some(name)), None) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    name.ends_with(".md")
        && ["brief", "summary", "last"]
            .iter()
            .any(|p| name.starts_with(p))
        && load(id).is_ok_and(|h| h.meta.seat == seat.name)
}

pub fn brief_file(id: &str) -> PathBuf {
    folder(id).join("brief.md")
}

pub fn summary_file(id: &str) -> PathBuf {
    folder(id).join("summary.md")
}

fn now() -> u64 {
    crate::board::now()
}

pub fn load(id: &str) -> Result<Handoff> {
    let missing =
        || crate::error::UserError::not_found(format!("no handoff '{id}' (`seat handoff list`)"));
    if !valid_id(id) {
        return Err(missing().into());
    }
    let meta: Meta = store::read_json(&folder(id).join("meta.json"))?.ok_or_else(missing)?;
    if meta.id != id {
        return Err(missing().into());
    }
    let file = folder(id).join("status.json");
    // Written before the record: without it, nobody knows whether the work was started, finished or taken back.
    let status = store::read_json(&file)?.ok_or_else(|| {
        anyhow::anyhow!(
            "handoff {id} is incomplete: {} is missing, so what became of it isn't known",
            paths::contract(&file)
        )
    })?;
    Ok(Handoff { meta, status })
}

/// Every handoff, oldest first.
/// The handoffs recorded for a seat of this name, whatever state they are in.
pub fn ids_of(seat: &str) -> Result<Vec<String>> {
    let found = match std::fs::read_dir(root()) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(anyhow::Error::new(e).context("reading the handoffs")),
    };
    let mut out: Vec<String> = found
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| valid_id(id))
        // One whose record can't be read is nobody's: it can't be opened either, and `seat doctor` names it.
        .filter(|id| {
            store::read_json::<Meta>(&folder(id).join("meta.json"))
                .is_ok_and(|m| m.is_some_and(|m| m.seat == seat))
        })
        .collect();
    out.sort();
    Ok(out)
}

/// Delete a handoff's records. Its worktree stays.
pub fn delete(id: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("'{id}' is not a handoff id");
    }
    std::fs::remove_dir_all(folder(id)).with_context(|| format!("deleting handoff {id}"))
}

pub fn all() -> Vec<Handoff> {
    let mut out: Vec<Handoff> = std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| load(e.file_name().to_str()?).ok())
        .collect();
    out.sort_by(|a, b| (a.meta.created, &a.meta.id).cmp(&(b.meta.created, &b.meta.id)));
    out
}

/// Handoffs whose records can't be read, so are on no list. Inside a seat's session, only that seat's.
pub fn damaged(cfg: &Config) -> Vec<String> {
    let here = here(cfg).map(|s| s.name.as_str());
    let mut out: Vec<String> = std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok().filter(|id| valid_id(id))?;
            let why = load(&id).err()?;
            // A folder without a record is one being made.
            if why.downcast_ref::<UserError>().is_some() {
                return None;
            }
            let meta: Option<Meta> = store::read_json(&folder(&id).join("meta.json"))
                .ok()
                .flatten();
            let theirs = here.is_some_and(|s| meta.is_none_or(|m| m.seat != s));
            (!theirs).then(|| format!("{why:#}"))
        })
        .collect();
    out.sort();
    out
}

/// The seat of the session asking. A plain terminal is no seat's, even when one lives in Claude Code's default
/// folder; inside a session that names none, that folder's seat is meant.
pub(crate) fn here(cfg: &Config) -> Option<&Seat> {
    if std::env::var_os("CLAUDECODE").is_some() {
        link::current_seat(cfg)
    } else {
        link::named_seat(cfg)
    }
}

/// The handoffs the caller may see: inside a seat's session, that seat's only.
pub fn visible(cfg: &Config) -> Vec<Handoff> {
    let here = here(cfg).map(|s| s.name.clone());
    all()
        .into_iter()
        .filter(|h| here.as_ref().is_none_or(|s| *s == h.meta.seat))
        .collect()
}

/// A handoff by id, refused from a session of another seat.
pub fn open_for(cfg: &Config, id: &str) -> Result<Handoff> {
    let h = load(id)?;
    if let Some(here) = here(cfg)
        && here.name != h.meta.seat
    {
        return Err(refused(format!(
            "handoff {id} belongs to seat '{}'; this session is on '{}'",
            h.meta.seat, here.name
        )));
    }
    Ok(h)
}

fn save(h: &Handoff) -> Result<()> {
    save_status(h)?;
    store::write_json(&folder(&h.meta.id).join("meta.json"), &h.meta)
}

fn save_status(h: &Handoff) -> Result<()> {
    store::write_json(&folder(&h.meta.id).join("status.json"), &h.status)
}

/// The seat a handoff from `dir` runs on: `--seat`, else the session's, else the folder's owner. From inside a
/// session it is that session's seat or nothing.
fn pick_seat<'a>(cfg: &'a Config, wanted: Option<&str>, dir: &Path) -> Result<&'a Seat> {
    let here = here(cfg);
    let seat = match wanted {
        Some(name) => cfg.seat_named(name)?,
        None => match (here, folders::owner_of(cfg, dir)) {
            (Some(s), _) => s,
            (None, Some(Owner::Seat(name))) => cfg.seat_named(name)?,
            _ => bail!("no seat owns this folder; name one with --seat"),
        },
    };
    if let Some(here) = here
        && here.name != seat.name
    {
        return Err(refused(format!(
            "a handoff stays on one seat: this session is on '{}', not '{}'",
            here.name, seat.name
        )));
    }
    if !cfg.is_enabled(seat) {
        bail!(
            "seat '{}' is disabled (`seat enable {}`)",
            seat.name,
            seat.name
        );
    }
    Ok(seat)
}

fn check_folder(cfg: &Config, seat: &Seat, dir: &Path) -> Result<()> {
    match guard::may_work(cfg, seat, dir, Unassigned::Open) {
        Err(Barred::Owned(other)) => Err(refused(format!(
            "{} belongs to seat '{other}', not '{}'",
            paths::contract(dir),
            seat.name
        ))),
        Err(Barred::Nobody) => Err(refused(format!(
            "{} is closed to every seat (owner \"none\")",
            paths::contract(dir)
        ))),
        Err(Barred::Worktree { repo, owner }) => Err(refused(match owner {
            Some(other) => format!(
                "{} is a worktree of {}, which belongs to seat '{other}', not '{}'",
                paths::contract(dir),
                paths::contract(&repo),
                seat.name
            ),
            None => format!(
                "{} is a worktree of {}, which is closed to every seat",
                paths::contract(dir),
                paths::contract(&repo)
            ),
        })),
        // Unknown, not someone else's: only a strict seat is held to it.
        Err(Barred::Unknown(file)) if cfg.enforcement_of(seat) == Enforcement::Strict => {
            Err(refused(format!(
                "{} can't be read or names no git directory, so whose repository {} is in can't be told",
                paths::contract(&file),
                paths::contract(dir)
            )))
        }
        Ok(()) | Err(Barred::Unassigned) | Err(Barred::Unknown(_)) => Ok(()),
    }
}

fn head_of(dir: &Path) -> Option<String> {
    git::read(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
}

fn slug(goal: &str) -> String {
    let mut out = String::new();
    for word in goal
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(4)
    {
        if !out.is_empty() {
            if out.len() + 1 + word.len() > 24 {
                break;
            }
            out.push('-');
        }
        out.extend(word.chars().take(24));
    }
    if out.is_empty() { "work".into() } else { out }
}

/// A new folder for a handoff about `goal`, and its id.
fn new_folder(goal: &str) -> Result<String> {
    let date = runlog::date(now());
    let day = format!("{}{}", &date[5..7], &date[8..10]);
    let base = format!("h-{day}-{}", slug(goal));
    std::fs::create_dir_all(root()).with_context(|| format!("creating {}", root().display()))?;
    for n in 1..1000 {
        let id = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        match std::fs::create_dir(folder(&id)) {
            Ok(()) => return Ok(id),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("creating {}", folder(&id).display())),
        }
    }
    bail!("too many handoffs named {base}")
}

const REPORT_FORMAT: &str = "## Report format\nYour last message is what the dialog reads. End with it under these headings:\n\n\
    ## What I did\n## Commits\n## Open questions\n";

fn has_heading(text: &str, title: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with('#') && l.trim_start_matches('#').trim().eq_ignore_ascii_case(title))
}

/// The brief: the given text, completed with a goal and a report format; without one, the whole template.
fn brief(id: &str, seat: &str, goal: &str, given: Option<&str>) -> String {
    let mut out = format!(
        "# Handoff {id}\n\nYou are the terminal side of a handoff from a dialog on seat '{seat}'. Work on this brief \
         only, and stay on this seat.\n\n"
    );
    match given.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => {
            if !has_heading(text, "Goal") {
                let _ = write!(out, "## Goal\n{goal}\n\n");
            }
            let _ = writeln!(out, "{text}\n");
            if !has_heading(text, "Report format") {
                out += REPORT_FORMAT;
            }
        }
        None => {
            let _ = write!(out, "## Goal\n{goal}\n\n");
            for h in [
                "Findings",
                "Plan",
                "Files in scope",
                "Constraints",
                "Done when",
                "Out of scope",
            ] {
                let _ = write!(out, "## {h}\n(none given)\n\n");
            }
            out += REPORT_FORMAT;
        }
    }
    out
}

fn bounded(text: &str) -> Result<String> {
    if text.len() > BRIEF_BYTES {
        bail!(
            "the brief is over {} KiB; keep it short",
            BRIEF_BYTES / 1024
        );
    }
    Ok(crate::output::scrub(text))
}

pub struct Start<'a> {
    pub seat: Option<&'a str>,
    pub goal: &'a str,
    pub brief: Option<&'a str>,
    pub worktree: Option<Worktree>,
    /// The project folder.
    pub dir: &'a Path,
}

/// Write a new handoff. Returns it, with a note when the wanted worktree can't be had.
pub fn start(cfg: &Config, s: &Start) -> Result<(Handoff, Option<String>)> {
    let dir = folders::normalize(s.dir, &std::env::current_dir()?);
    if !dir.is_dir() {
        bail!("{} is not a folder", paths::contract(&dir));
    }
    let seat = pick_seat(cfg, s.seat, &dir)?;
    let project = crate::preset::project_root(&dir);
    check_folder(cfg, seat, &dir)?;
    check_folder(cfg, seat, &project)?;
    let goal = bounded(&s.goal.split_whitespace().collect::<Vec<_>>().join(" "))?;
    if goal.is_empty() {
        bail!("say what to do with --goal");
    }
    let given = s.brief.map(bounded).transpose()?;
    prune(cfg.handoff.keep_days);

    let base = head_of(&project);
    let mode = s.worktree.unwrap_or(cfg.handoff.worktree);
    let wanted = match mode {
        Worktree::Never => false,
        Worktree::Always => true,
        Worktree::Auto => git::changes(&project).is_some_and(|t| !t.is_empty()),
    };
    let mut note = None;
    let worktree = wanted && seat.agent == Agent::Claude && base.is_some();
    if wanted && !worktree {
        note = Some(if seat.agent == Agent::Codex {
            "no worktree: Codex has no option for one".to_string()
        } else {
            format!(
                "no worktree: {} is not a git repository with a commit",
                paths::contract(&project)
            )
        });
    }
    let id = new_folder(&goal)?;
    let h = Handoff {
        meta: Meta {
            schema: 1,
            id: id.clone(),
            seat: seat.name.clone(),
            agent: seat.agent,
            goal: goal.clone(),
            project,
            worktree,
            base,
            created: now(),
            terminal_session: None,
        },
        status: Status::default(),
    };
    store::write(
        &brief_file(&id),
        brief(&id, &seat.name, &goal, given.as_deref()).as_bytes(),
    )?;
    save(&h)?;
    Ok((h, note))
}

/// What the agent is started with.
pub fn agent_args(h: &Handoff) -> Vec<String> {
    let id = &h.meta.id;
    let file = brief_file(id);
    match h.meta.agent {
        // Codex has neither session names nor these hooks: `seat run` makes the brief its first prompt.
        Agent::Codex => Vec::new(),
        Agent::Claude => {
            let mut a = vec!["-n".to_string(), id.clone()];
            if h.meta.worktree {
                a.extend(["-w".to_string(), id.clone()]);
            }
            a.extend([
                "--append-system-prompt-file".to_string(),
                file.display().to_string(),
                format!("Handoff {id}: follow the brief in your instructions; start with step 1."),
            ]);
            a
        }
    }
}

/// The first prompt `seat run --handoff` adds when it was given none: on Codex, the brief.
pub fn first_prompt(h: &Handoff) -> Result<Option<String>> {
    if h.meta.agent != Agent::Codex {
        return Ok(None);
    }
    let file = brief_file(&h.meta.id);
    std::fs::read_to_string(&file)
        .map(Some)
        .with_context(|| format!("reading {}", file.display()))
}

/// The handoff's own checkout: where the session reported from, else its worktree, else the project. None when
/// its worktree isn't there: the project's checkout holds someone else's work.
fn checkout(h: &Handoff) -> Option<PathBuf> {
    h.status.dir.clone().filter(|d| d.is_dir()).or_else(|| {
        if h.meta.worktree {
            Some(worktree_of(&h.meta)).filter(|d| d.is_dir())
        } else {
            Some(h.meta.project.clone())
        }
    })
}

/// The folder to continue the work in.
pub fn work_dir(h: &Handoff) -> PathBuf {
    checkout(h).unwrap_or_else(|| h.meta.project.clone())
}

/// Whether a folder a hook reports is the handoff's: the project's checkout or its worktree, not a repository
/// elsewhere or nested inside.
fn own_folder(meta: &Meta, dir: &Path) -> bool {
    let dir = folders::normalize(dir, &meta.project);
    let root = crate::preset::project_root(&dir);
    dir.starts_with(&meta.project)
        && (root == meta.project || root == worktree_of(meta) || !root.join(".git").exists())
}

/// Where Claude Code puts the worktree it makes for the handoff's session.
fn worktree_of(meta: &Meta) -> PathBuf {
    meta.project
        .join(".claude")
        .join("worktrees")
        .join(&meta.id)
}

/// `seat run --handoff <id>` on `seat`: the handoff must be that seat's.
pub fn for_run(seat: &Seat, id: &str) -> Result<Handoff> {
    let h = load(id)?;
    if h.meta.seat != seat.name || h.meta.agent != seat.agent {
        bail!(
            "handoff {id} belongs to seat '{}', not '{}'",
            h.meta.seat,
            seat.name
        );
    }
    if h.status.state == State::Closed {
        bail!("handoff {id} is closed");
    }
    Ok(h)
}

/// Remember the process that is about to become the session. One session at a time: asked under the lock, since the
/// handoff may have been started or closed after [`for_run`] read it.
pub fn started(h: &Handoff, pid: u32) -> Result<()> {
    let id = &h.meta.id;
    let _lock = lock(id)?;
    let mut h = load(id)?;
    if h.status.state == State::Closed {
        bail!("handoff {id} is closed");
    }
    if h.status.pid != Some(pid) && live(&h)? {
        bail!("handoff {id}'s session is already running; end it first");
    }
    h.status.pid = Some(pid);
    h.status.pid_started = crate::ps::start_time(pid);
    h.status.reason = None;
    h.status.ended_at = None;
    if h.status.state.ended() {
        h.status.state = State::Open;
    }
    save_status(&h)
}

/// The hooks of a handoff session, added to its `--settings` next to any that are there.
pub fn add_to_session(session: &mut Value, exe: &Path, id: &str, timeout: u64) {
    let exe = crate::quote::program(&exe.display().to_string());
    let command = |event: &str| format!("{exe} hook handoff {id} {event}");
    for (name, hook) in [
        (
            "SessionStart",
            json!({ "type": "command", "command": command("start") }),
        ),
        (
            "Stop",
            json!({ "type": "command", "command": command("stop"), "async": true }),
        ),
        (
            "SessionEnd",
            json!({ "type": "command", "command": command("end"), "timeout": timeout }),
        ),
    ] {
        crate::preset::add_hook(session, name, json!({ "hooks": [hook] }));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Start,
    Stop,
    End,
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// A long report keeps its start and its end: the open questions come last.
fn cut_middle(text: &str, chars: usize) -> String {
    let all = text.chars().count();
    if all <= chars {
        return text.to_string();
    }
    let head: String = text.chars().take(chars / 2).collect();
    let tail: String = text.chars().skip(all - chars / 2).collect();
    format!("{head}…\n\n(the middle was left out)\n\n…{tail}")
}

/// Keep the summary of an earlier round under its number.
fn archive_summary(id: &str) {
    let current = summary_file(id);
    if !current.is_file() {
        return;
    }
    if let Some(free) = (1..1000)
        .map(|n| folder(id).join(format!("summary-{n}.md")))
        .find(|p| !p.exists())
    {
        let _ = std::fs::rename(current, free);
    }
}

/// Held while a handoff's state is read and written back: its hooks can run at the same time.
fn lock(id: &str) -> Result<std::fs::File> {
    let path = folder(id).join("lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    file.lock()
        .with_context(|| format!("locking {}", path.display()))?;
    Ok(file)
}

/// The brief as it is put back after compaction, the follow-ups included.
fn context(id: &str) -> String {
    let replies = follow_ups(id);
    let brief = std::fs::read_to_string(brief_file(id)).unwrap_or_default();
    format!(
        "This session is handoff {id}. Its brief, again (full text: {}):\n\n{}{replies}",
        brief_file(id).display(),
        cut(&brief, CONTEXT_CHARS - replies.chars().count())
    )
}

/// The follow-ups that fit in half the room, the newest first in line for it; the older ones are named.
fn follow_ups(id: &str) -> String {
    let written: Vec<(PathBuf, String)> = reply_files(id)
        .map_while(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            Some((p, text))
        })
        .collect();
    let mut room = CONTEXT_CHARS / 2;
    let mut shown = Vec::new();
    let mut older = written.len();
    for (p, text) in written.iter().rev() {
        // Too little room left to say anything with.
        if room < 500 {
            break;
        }
        let text = cut(text, room);
        room = room.saturating_sub(text.chars().count());
        shown.push(format!("\n\nFollow-up ({}):\n{text}", p.display()));
        older -= 1;
    }
    shown.reverse();
    let name = |(p, _): &(PathBuf, String)| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let earlier = match &written[..older] {
        [] => String::new(),
        [one] => format!("\n\nAn earlier follow-up, beside the brief: {}", name(one)),
        [first, .., last] => format!(
            "\n\n{older} earlier follow-ups, beside the brief: {} to {}",
            name(first),
            name(last)
        ),
    };
    earlier + &shown.concat()
}

/// A hook of the terminal session. Returns what the hook prints, if anything.
pub fn hook(id: &str, event: Event, input: &Value) -> Result<Option<String>> {
    load(id)?;
    let _lock = lock(id)?;
    let mut h = load(id)?;
    if h.status.state == State::Closed {
        return Ok(None);
    }
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .filter(|d| own_folder(&h.meta, d));
    match event {
        Event::Start => {
            let source = input["source"].as_str().unwrap_or("startup");
            if source == "startup" && h.meta.terminal_session.is_none() {
                // The worktree may start from another commit than the project's checkout was on.
                if let Some(head) = cwd.as_deref().and_then(head_of) {
                    h.meta.base = Some(head);
                }
            }
            if let Some(s) = input["session_id"].as_str() {
                h.meta.terminal_session = Some(s.to_string());
            }
            if source == "resume" {
                archive_summary(id);
            }
            h.status.dir = cwd.or(h.status.dir.take());
            h.status.state = State::Working;
            h.status.reason = None;
            h.status.ended_at = None;
            save(&h)?;
            if source == "compact" {
                return Ok(Some(
                    json!({ "hookSpecificOutput": {
                        "hookEventName": "SessionStart",
                        "additionalContext": context(id),
                    }})
                    .to_string(),
                ));
            }
        }
        Event::Stop => {
            if let Some(message) = input["last_assistant_message"].as_str() {
                let message = crate::output::scrub(message.trim());
                let file = folder(id).join("last.md");
                // A turn a Stop hook asked to go on (`comments = "callback"` does) ends with a second message, often
                // only an answer to the hook. The report written before it stays, and so does the start shown.
                let report = (input["stop_hook_active"].as_bool() == Some(true))
                    .then(|| std::fs::read_to_string(&file).ok())
                    .flatten()
                    .filter(|r| !r.trim().is_empty());
                let text = match &report {
                    // Under a heading of its own, so it isn't read as part of the report's last section.
                    Some(r) => format!("{r}\n\n## After a Stop hook\n{message}"),
                    None => {
                        h.status.head = cut(
                            &message.split_whitespace().collect::<Vec<_>>().join(" "),
                            HEAD_CHARS,
                        );
                        message
                    }
                };
                store::write(&file, cut_middle(&text, LAST_CHARS).as_bytes())?;
            }
            h.status.turns += 1;
            h.status.last_turn_at = Some(now());
            // It runs on its own, so it can arrive after the end: the message counts, the session stays ended.
            if h.status.state == State::Done {
                save_status(&h)?;
                write_summary(&h)?;
            } else {
                h.status.state = State::Idle;
                save_status(&h)?;
            }
        }
        Event::End => {
            let reason = input["reason"].as_str().unwrap_or("other").to_string();
            // `/clear` and `/resume` end a conversation, not the terminal session.
            if matches!(reason.as_str(), "clear" | "resume") {
                return Ok(None);
            }
            h.status.dir = h.status.dir.take().or(cwd);
            h.status.state = State::Done;
            h.status.reason = Some(crate::output::scrub(&reason));
            h.status.ended_at = Some(now());
            // The state first: if building the summary is cut short, `status` still builds it.
            save_status(&h)?;
            write_summary(&h)?;
        }
    }
    Ok(None)
}

/// The titles of this handoff's tool calls in the operation log, oldest first, each once.
pub fn titles(id: &str) -> Vec<String> {
    let tag = format!("handoff={id}");
    let mut out: Vec<String> = Vec::new();
    for name in ["operations.log.1", "operations.log"] {
        let text = std::fs::read_to_string(runlog::dir().join(name)).unwrap_or_default();
        let mut ours = false;
        for line in text.lines() {
            if !line.starts_with(' ') {
                // `<date> <time> seat=<s> handoff=<id> ...`
                ours = line.split(' ').nth(3) == Some(tag.as_str());
            } else if ours && let Some(t) = line.strip_prefix("  title: ") {
                out.retain(|o| o != t);
                out.push(t.to_string());
            }
        }
    }
    out
}

fn section(text: &str, title: &str) -> Option<String> {
    let mut lines = text.lines().skip_while(|l| !has_heading(l, title));
    lines.next()?;
    let body: Vec<&str> = lines.take_while(|l| !l.starts_with('#')).collect();
    Some(body.join("\n").trim().to_string())
}

fn limited(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= GIT_LINES {
        return text.to_string();
    }
    format!(
        "{}\n... {} more lines",
        lines[..GIT_LINES].join("\n"),
        lines.len() - GIT_LINES
    )
}

fn or_none(text: Option<String>, none: &str) -> String {
    match text {
        Some(t) if !t.trim().is_empty() => limited(&t),
        Some(_) => none.to_string(),
        None => "unavailable".to_string(),
    }
}

/// How long it ran, and what it is now.
fn headline(h: &Handoff) -> String {
    let s = &h.status;
    let end = s.ended_at.unwrap_or_else(|| {
        if matches!(s.state, State::Working | State::Idle) {
            now()
        } else {
            s.last_turn_at.unwrap_or(h.meta.created)
        }
    });
    let reason = s
        .reason
        .as_ref()
        .map_or_else(String::new, |r| format!(" ({r})"));
    format!(
        "{} — {}{reason} · seat {} · {} min · {} turns",
        h.meta.id,
        s.state.label(),
        h.meta.seat,
        end.saturating_sub(h.meta.created) / 60,
        s.turns
    )
}

/// The summary, built from facts: the last message, git, and the operation log.
pub fn summary(h: &Handoff) -> String {
    let id = &h.meta.id;
    let facts = checkout(h);
    let dir = work_dir(h);
    let last = std::fs::read_to_string(folder(id).join("last.md")).unwrap_or_default();
    let mut out = format!("# {}\n\nGoal: {}\n", headline(h), h.meta.goal);
    // The message's own headings go below this document's.
    let report: Vec<String> = last
        .lines()
        .map(|l| {
            if l.starts_with('#') {
                format!("##{l}")
            } else {
                l.to_string()
            }
        })
        .collect();
    let report = if last.trim().is_empty() {
        "no message recorded".to_string()
    } else {
        report.join("\n")
    };
    let _ = write!(out, "\n## Report\n{report}\n");
    let range = h.meta.base.as_ref().map(|b| format!("{b}..HEAD"));
    let _ = write!(out, "\n## Commits\n{}\n", or_none(commits(h), "none"));
    let stat = facts.as_deref().zip(range.as_deref()).and_then(|(d, r)| {
        git::read(
            d,
            &[
                "diff",
                "--stat",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=dirty",
                r,
                "--",
            ],
        )
    });
    let loose = facts.as_deref().and_then(git::changes);
    let _ = write!(
        out,
        "\n## Changes\n{}\n\nUncommitted:\n{}\n",
        or_none(stat, "no committed changes"),
        or_none(loose, "nothing")
    );
    let titles = titles(id);
    let skipped = titles.len().saturating_sub(TITLES);
    let mut ran: Vec<String> = titles[skipped..].iter().map(|t| format!("- {t}")).collect();
    if skipped > 0 {
        ran.insert(0, format!("({skipped} earlier)"));
    }
    if ran.is_empty() {
        ran.push("none recorded".into());
    }
    let _ = write!(out, "\n## Commands run\n{}\n", ran.join("\n"));
    let open = section(&last, "Open questions")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "none stated".into());
    let _ = write!(out, "\n## Open questions\n{open}\n");
    let _ = write!(out, "\n## Continue\n- Folder: {}\n", paths::contract(&dir));
    if h.meta.worktree && facts.is_none() {
        out += "- Its worktree is gone, so its commits and changes can't be read; the folder is the project's own\n";
    }
    if h.meta.worktree
        && let Some(branch) = facts
            .as_deref()
            .and_then(|d| git::read(d, &["rev-parse", "--abbrev-ref", "HEAD"]))
    {
        let _ = writeln!(out, "- Branch: {branch} (merging is yours)");
    }
    let _ = write!(
        out,
        "- Another round: `seat handoff reply {id} \"...\"`\n- Finished: `seat handoff close {id}{}`\n",
        if h.meta.worktree {
            " [--remove-worktree]"
        } else {
            ""
        }
    );
    crate::output::scrub(&out)
}

fn write_summary(h: &Handoff) -> Result<()> {
    store::write(&summary_file(&h.meta.id), summary(h).as_bytes())
}

/// A session without hooks ended: the process that started it saw it exit with `code`.
pub fn exited(id: &str, code: i32) -> Result<()> {
    let _lock = lock(id)?;
    let mut h = load(id)?;
    if h.status.state == State::Closed {
        return Ok(());
    }
    (h.status.state, h.status.reason) = match code {
        0 => (State::Done, None),
        n => (State::Stopped, Some(format!("the session exited with {n}"))),
    };
    h.status.ended_at = Some(now());
    save_status(&h)?;
    // The summary of an earlier round keeps its own file.
    archive_summary(id);
    write_summary(&h)
}

/// Whether the session's process still runs. An error means it can't be told.
pub fn live(h: &Handoff) -> Result<bool> {
    let Some(pid) = h.status.pid else {
        return Ok(false);
    };
    if h.status.state.ended() {
        return Ok(false);
    }
    crate::ps::runs(pid, &h.meta.id, h.status.pid_started)
}

/// A session that is gone without its end hook: say so, and build the summary it didn't write.
pub fn refresh(h: Handoff) -> Result<Handoff> {
    let _lock = lock(&h.meta.id)?;
    let mut h = load(&h.meta.id)?;
    // Only a session `seat run` started has a process to look for.
    if !h.status.state.ended() && h.status.pid.is_some() && matches!(live(&h), Ok(false)) {
        h.status.state = State::Stopped;
        h.status.reason = Some("no end recorded".into());
        h.status.ended_at = h.status.last_turn_at;
        save_status(&h)?;
        write_summary(&h)?;
    } else if h.status.state == State::Done && !summary_file(&h.meta.id).is_file() {
        write_summary(&h)?;
    }
    Ok(h)
}

/// What `seat handoff show` prints.
pub fn show(h: &Handoff) -> String {
    if h.status.state.ended()
        && let Ok(text) = std::fs::read_to_string(summary_file(&h.meta.id))
    {
        return text;
    }
    if h.status.state == State::Open && h.status.turns == 0 {
        return format!(
            "# {}\n\nGoal: {}\nNothing reported yet. Brief: {}\n",
            headline(h),
            h.meta.goal,
            paths::contract(&brief_file(&h.meta.id))
        );
    }
    // Still going: as it stands now.
    summary(h)
}

/// What `seat handoff status <id>` prints.
pub fn status_text(h: &Handoff) -> String {
    let mut out = format!("{}\nGoal: {}\n", headline(h), h.meta.goal);
    if !h.status.head.is_empty() {
        let _ = writeln!(out, "Last message: {}", h.status.head);
    }
    let commits = commits(h);
    let _ = writeln!(out, "Commits:\n{}", or_none(commits, "none"));
    let titles = titles(&h.meta.id);
    if !titles.is_empty() {
        out += "Latest calls:\n";
        for t in &titles[titles.len().saturating_sub(3)..] {
            let _ = writeln!(out, "- {t}");
        }
    }
    let _ = writeln!(out, "Summary: `seat handoff show {}`", h.meta.id);
    crate::output::scrub(&out)
}

fn commits(h: &Handoff) -> Option<String> {
    let range = format!("{}..HEAD", h.meta.base.as_deref()?);
    git::read(
        &checkout(h)?,
        &["log", "--oneline", "--no-decorate", &range, "--"],
    )
}

/// One line per handoff, for `list` and `status`.
pub fn line(h: &Handoff) -> String {
    format!(
        "{}  {:<7}  {}  {}  {}",
        h.meta.id,
        h.status.state.label(),
        h.meta.seat,
        paths::contract(&h.meta.project),
        cut(&h.meta.goal, 60)
    )
}

pub fn to_json(h: &Handoff) -> Value {
    let id = &h.meta.id;
    let summary = summary_file(id);
    let path = |p: &Path| p.display().to_string();
    json!({
        "id": id,
        "seat": h.meta.seat,
        "agent": h.meta.agent,
        "goal": h.meta.goal,
        "state": h.status.state,
        "reason": h.status.reason,
        "live": live(h).ok(),
        "turns": h.status.turns,
        "created": h.meta.created,
        "last_turn_at": h.status.last_turn_at,
        "head": h.status.head,
        "project": path(&h.meta.project),
        "folder": path(&work_dir(h)),
        "worktree": h.meta.worktree,
        "brief": path(&brief_file(id)),
        "summary": summary.is_file().then(|| path(&summary)),
    })
}

/// The names a handoff's follow-ups take, in order, written or not.
fn reply_files(id: &str) -> impl Iterator<Item = PathBuf> {
    let dir = folder(id);
    (2..1000).map(move |n| dir.join(format!("brief-{n}.md")))
}

/// Write a follow-up as `brief-N.md`.
pub fn reply(h: &Handoff, text: &str) -> Result<PathBuf> {
    if h.status.state == State::Closed {
        bail!("handoff {} is closed", h.meta.id);
    }
    if text.trim().is_empty() {
        bail!("the reply is empty");
    }
    let text = bounded(text.trim())?;
    // Two replies at once must not take the same name.
    let _lock = lock(&h.meta.id)?;
    let file = reply_files(&h.meta.id)
        .find(|p| !p.exists())
        .context("too many replies")?;
    store::write(&file, format!("{text}\n").as_bytes())?;
    Ok(file)
}

/// Whether the session that last reported can't be resumed any more: the seat has no transcript of it.
pub fn forgotten(h: &Handoff, seat: &Seat) -> bool {
    h.meta.agent == Agent::Claude
        && h.meta
            .terminal_session
            .as_deref()
            .is_some_and(|s| !crate::session::resumable(&seat.config_dir(), s))
}

/// The agent's arguments to continue a handoff with a reply.
pub fn resume_args(h: &Handoff, seat: &Seat, reply: &Path) -> Vec<String> {
    match h.meta.agent {
        // There is no session to resume, so one starts with the brief and the follow-ups.
        Agent::Claude if h.meta.terminal_session.is_none() || forgotten(h, seat) => {
            let mut a = agent_args(h);
            // An existing worktree is where the terminal opens; asking for it again is not needed.
            if worktree_of(&h.meta).is_dir()
                && let Some(at) = a.iter().position(|w| w == "-w")
            {
                a.drain(at..at + 2);
            }
            if let Some(prompt) = a.last_mut() {
                let replies: Vec<String> = reply_files(&h.meta.id)
                    .take_while(|p| p.exists())
                    .map(|p| p.display().to_string())
                    .collect();
                let _ = write!(prompt, " Then read {}.", replies.join(", "));
            }
            a
        }
        Agent::Claude => vec![
            "--resume".into(),
            h.meta.id.clone(),
            format!("Read {} and continue the handoff.", reply.display()),
        ],
        Agent::Codex => vec![format!(
            "Read {} and {}, then continue the handoff.",
            brief_file(&h.meta.id).display(),
            reply.display()
        )],
    }
}

/// Close a handoff; on request, remove its worktree too (git refuses while it has changes). Its branch stays.
pub fn close(h: Handoff, remove_worktree: bool) -> Result<Vec<String>> {
    let id = h.meta.id;
    // Held to the end, and read again under it: a session may have started since the caller looked.
    let _lock = lock(&id)?;
    let mut h = load(&id)?;
    if live(&h)? {
        bail!("handoff {id}'s session is still running; end it first");
    }
    let mut out = Vec::new();
    if remove_worktree {
        let tree = worktree_of(&h.meta);
        if !tree.exists() {
            out.push("no worktree to remove".to_string());
        } else {
            // git removes whatever a link in the worktree's place points at.
            for p in tree.ancestors().take(3) {
                if paths::is_link(p) {
                    bail!(
                        UserError::new(format!(
                            "{} is a link; remove the worktree yourself",
                            paths::contract(p)
                        ))
                        .code(Code::Refused)
                    );
                }
            }
            // git looks over the worktree before removing it, with the config that applies there.
            if git::conditional_includes(&tree)? {
                bail!(
                    UserError::new(format!(
                        "the git config of {} has includeIf entries; remove the worktree yourself",
                        paths::contract(&tree)
                    ))
                    .code(Code::Refused)
                );
            }
            let done = git::command_reaching(&h.meta.project, &[&tree])?
                // git removes untracked files without a word where its config says not to show them.
                .args(["-c", "status.showUntrackedFiles=normal"])
                .args(["worktree", "remove"])
                .arg(&tree)
                .output()
                .context("running git")?;
            if !done.status.success() {
                bail!(
                    "git kept the worktree: {}",
                    String::from_utf8_lossy(&done.stderr).trim()
                );
            }
            out.push(format!(
                "removed the worktree {} (its branch stays)",
                paths::contract(&tree)
            ));
        }
    }
    if h.status.state != State::Closed {
        if !summary_file(&id).is_file() && h.status.state != State::Open {
            write_summary(&h)?;
        }
        h.status.state = State::Closed;
        h.status.pid = None;
        h.status.pid_started = None;
        save_status(&h)?;
    }
    out.push(format!("handoff {id} closed"));
    Ok(out)
}

/// Forget finished handoffs older than `days` (0: keep them all). Worktrees are not touched.
fn prune(days: u64) {
    if days == 0 {
        return;
    }
    let limit = now().saturating_sub(days.saturating_mul(86_400));
    for h in all() {
        let last = h.status.last_turn_at.unwrap_or(h.meta.created);
        if h.status.state.ended() && last < limit {
            let _ = std::fs::remove_dir_all(folder(&h.meta.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_a_few_plain_words() {
        assert_eq!(slug("Auth retry: back off!"), "auth-retry-back-off");
        assert_eq!(slug("../.."), "work");
        assert_eq!(
            slug("internationalisation everywhere please"),
            "internationalisation"
        );
        assert!(valid_id("h-1202-auth-2"));
        assert!(!valid_id("h-../x") && !valid_id("x-1202"));
    }

    #[test]
    fn handoff_hooks_join_the_ones_a_session_has() {
        let mut s = json!({});
        crate::oplog::add_to_session(&mut s, Path::new("/x/seat"), "w");
        add_to_session(&mut s, Path::new("/x/seat"), "h-1202-a", 7);
        assert_eq!(s["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
        assert_eq!(s["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 7);
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["async"], true);
    }

    #[test]
    fn a_section_ends_at_the_next_heading() {
        let text = "## What I did\na\n\n## Open questions\n- b\n\n## Commits\nc\n";
        assert_eq!(section(text, "open questions").unwrap(), "- b");
        assert_eq!(section("nothing", "Open questions"), None);
    }
}
