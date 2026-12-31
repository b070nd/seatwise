//! What happens in a team, kept in seatwise's data folder (`team/`): mailboxes, the task board, heartbeats, paused
//! seats and requests. Any session of any seat may read and write it at the same time, so every item is its own file,
//! written through [`store`], and whoever changes a task or a request holds its lock while reading and writing it.
//! No server.

use crate::{paths, store};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A session whose last beat is older than this is offline.
pub const STALE: u64 = 120;

pub fn dir() -> PathBuf {
    paths::data_dir().join("team")
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A short id that sorts by time: `t-` + seconds and a counter, both in hex, plus the process id.
pub fn new_id(prefix: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let n = N.fetch_add(1, Ordering::SeqCst);
    format!(
        "{prefix}-{:x}{:03x}{:x}",
        now(),
        (nanos >> 20) ^ n,
        std::process::id() % 0xfff
    )
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Whether a name in the board's folders is an entry: a `*.json` file that is not one still being written.
fn entry(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "json")
        && !path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// Every entry in `dir` that can be read, by file name (so by id, so by time).
fn list<T: DeserializeOwned>(dir: &Path) -> Vec<T> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| entry(p))
        .collect();
    files.sort();
    files.iter().filter_map(|p| read_json(p)).collect()
}

/// Why each entry in `dir` that `list` leaves out can't be read; a folder that can't be listed is one entry.
fn broken<T: DeserializeOwned>(dir: &Path) -> Vec<String> {
    match std::fs::read_dir(dir) {
        Ok(found) => found
            .flatten()
            .map(|e| e.path())
            .filter(|p| entry(p))
            .filter_map(|p| store::read_json::<T>(&p).err().map(|e| format!("{e:#}")))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => vec![format!("{} can't be listed ({e})", dir.display())],
    }
}

/// Task, request and unread message files that can't be read, so are on no list.
pub fn damaged() -> Vec<String> {
    let mut out = broken::<Task>(&tasks_dir());
    out.extend(broken::<Request>(&requests_dir()));
    let boxes = std::fs::read_dir(dir().join("mail"))
        .into_iter()
        .flatten()
        .flatten();
    for b in boxes {
        out.extend(broken::<Message>(&b.path().join("new")));
    }
    out.sort();
    out
}

/// Unread messages of one seat that can't be read, so are in no inbox.
pub fn damaged_mail(seat: &str) -> Vec<String> {
    broken::<Message>(&mailbox(seat).join("new"))
}

/// How many those are.
pub fn unreadable() -> usize {
    damaged().len()
}

/// A safe file name from an id or a seat name (they are already plain; this keeps a bad one from escaping).
fn file(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

// ---- messages ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub from: String,
    /// The address as it was written: a seat, a role, "#topic" or "*".
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub body: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

fn mailbox(seat: &str) -> PathBuf {
    dir().join("mail").join(file(seat))
}

/// Put a copy of `msg` into each seat's mailbox.
pub fn deliver(msg: &Message, to: &[String]) -> Result<()> {
    for seat in to {
        store::write_json(
            &mailbox(seat)
                .join("new")
                .join(format!("{}.json", file(&msg.id))),
            msg,
        )?;
    }
    Ok(())
}

/// Whether there is mail for a seat of this name, read or not.
pub fn has_mail(seat: &str) -> Result<bool> {
    for kind in ["new", "read"] {
        let dir = mailbox(seat).join(kind);
        match std::fs::read_dir(&dir) {
            Ok(mut found) => {
                if found.next().is_some() {
                    return Ok(true);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(anyhow::Error::new(e).context(format!("reading {}", dir.display())));
            }
        }
    }
    Ok(false)
}

/// Delete a seat's mailbox.
pub fn drop_mail(seat: &str) -> Result<()> {
    match std::fs::remove_dir_all(mailbox(seat)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(anyhow::Error::new(e).context(format!("deleting the mail of '{seat}'")))
        }
        _ => Ok(()),
    }
}

pub fn unread(seat: &str) -> Vec<Message> {
    list(&mailbox(seat).join("new"))
}

pub fn unread_count(seat: &str) -> usize {
    std::fs::read_dir(mailbox(seat).join("new"))
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

/// Marks `msgs` read. Only for messages that have reached their reader: a message left unread is shown again, one
/// marked too early is lost.
pub fn mark_read(seat: &str, msgs: &[Message]) -> Result<()> {
    let read = mailbox(seat).join("read");
    std::fs::create_dir_all(&read)?;
    for m in msgs {
        let name = format!("{}.json", file(&m.id));
        let _ = std::fs::rename(mailbox(seat).join("new").join(&name), read.join(&name));
    }
    Ok(())
}

/// The last `n` messages already read.
pub fn read_messages(seat: &str, n: usize) -> Vec<Message> {
    let all: Vec<Message> = list(&mailbox(seat).join("read"));
    let skip = all.len().saturating_sub(n);
    all.into_iter().skip(skip).collect()
}

// ---- tasks ----

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Open,
    Claimed,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Claimed => "claimed",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Status::Done | Status::Failed | Status::Cancelled)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    /// Who put it on the board: a seat, or "you".
    pub from: String,
    /// A seat, a role, "#topic" or "*".
    pub to: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// The folder to work in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The chain's next steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub then: Vec<String>,
    /// The step before this one in a chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub status: Status,
    /// The seat that claimed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The processes the claim rests on: a `seat team work` worker and the session it started, or a session's tool
    /// server and its agent. Empty when they couldn't be told, which leaves the claim to people.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by: Vec<Holder>,
    /// The seat whose claim was recorded failed because those processes were gone. It may claim the task again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Its issue in Kuayle, when the tasks are kept there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The Kuayle board that issue is on ([`crate::kuayle::Client::board`]): another board can have one of that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    /// Done, with the chain's next step not on the board yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub step_due: bool,
    /// Kuayle was asked for the issue (no `remote` yet) or to take the result (`result`, whatever the status), and its
    /// answer isn't on record: it may have done it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// What Kuayle was told of the task with `result` (done or failed), while its issue may not say so yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Status>,
    pub at: u64,
    pub updated: u64,
}

/// A process working on a claimed task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Holder {
    /// The seat it claimed the task for.
    pub seat: String,
    pub pid: u32,
    /// When it started: a process id is handed out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
}

impl Holder {
    pub fn of(seat: &str, pid: u32) -> Holder {
        Holder {
            seat: seat.into(),
            pid,
            started: crate::ps::start_time(pid),
        }
    }
}

/// Whether a tool server of the seat runs, by the beats it left and their processes (not by how long ago they beat: a
/// computer that slept beats late). `None` when that can't be told: a beat or the folder can't be read, or the
/// processes can't be listed.
pub fn served(seat: &str) -> Option<bool> {
    let beats = dir().join("beat").join(file(seat));
    let mut unknown = !broken::<Beat>(&beats).is_empty();
    for b in list::<Beat>(&beats) {
        match crate::ps::alive(b.pid, None) {
            Ok(true) => return Some(true),
            Ok(false) => {}
            Err(_) => unknown = true,
        }
    }
    (!unknown).then_some(false)
}

impl Task {
    /// Claimed with no record of its processes (0.18.0 and earlier, or taken while they couldn't be listed), and no
    /// tool server of the seat that holds it runs any more: nothing is left that could finish it.
    pub fn stranded(&self) -> bool {
        self.status == Status::Claimed
            && self.held_by.is_empty()
            && self
                .owner
                .as_deref()
                .is_some_and(|o| served(o) == Some(false))
    }

    /// Claimed, and none of the processes the claim rests on is there any more. A process list that can't be read
    /// proves nothing.
    pub fn abandoned(&self) -> bool {
        self.status == Status::Claimed
            && !self.held_by.is_empty()
            && self.held_by.iter().all(|h| {
                self.owner.as_ref() == Some(&h.seat)
                    && matches!(crate::ps::alive(h.pid, h.started), Ok(false))
            })
    }
}

fn tasks_dir() -> PathBuf {
    dir().join("tasks")
}

fn task_file(id: &str) -> PathBuf {
    tasks_dir().join(format!("{}.json", file(id)))
}

/// The Kuayle client the config asks for, made once per `[tasks]` setting (the token is read then).
fn remote(cfg: &crate::config::Config) -> Result<Option<std::sync::Arc<crate::kuayle::Client>>> {
    use std::sync::{Arc, Mutex};
    type Held = Option<(crate::kuayle::Tasks, Arc<crate::kuayle::Client>)>;
    static CLIENT: Mutex<Held> = Mutex::new(None);
    if !cfg.tasks.kuayle() {
        return Ok(None);
    }
    let mut held = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, c)) = held.as_ref()
        && *t == cfg.tasks
    {
        return Ok(Some(c.clone()));
    }
    let c = Arc::new(crate::kuayle::Client::from_config(cfg)?.expect("kuayle is set"));
    *held = Some((cfg.tasks.clone(), c.clone()));
    Ok(Some(c))
}

/// Keep a task: on the board, and in Kuayle when the tasks are kept there (a new task becomes an issue; a result
/// becomes a comment on it).
pub fn save_task(cfg: &crate::config::Config, t: &Task) -> Result<()> {
    let Some(k) = remote(cfg)? else {
        return store::write_json(&task_file(&t.id), t);
    };
    let mut t = t.clone();
    let record = task_file(&t.id);
    let mut before: Option<Task> = store::read_json(&record)?;
    t.board = Some(k.board());
    // A result that was asked for and not answered stays on record until the task is finished.
    let pending = before
        .as_ref()
        .is_some_and(|b| b.asked && b.remote.is_some());
    t.asked = pending && !matches!(t.status, Status::Done | Status::Failed);
    if t.status != Status::Claimed {
        t.told = None;
    }
    // Each thing asked of Kuayle is on record before, and as done after: whatever fails, or if its answer is lost,
    // asking again goes on from there and doesn't do it twice.
    let id = match &t.remote {
        Some(id) => id.clone(),
        None => {
            let mut first = before.take().unwrap_or_else(|| t.clone());
            first.board = t.board.clone();
            first.asked = true;
            store::write_json(&record, &first)?;
            let id = k.create(&first).with_context(|| {
                format!(
                    "task {} is on record here, but whether Kuayle has it isn't known; don't add it again: \
                     the seat that takes it puts it there if it is missing",
                    t.id
                )
            })?;
            first.remote = Some(id.clone());
            first.asked = false;
            store::write_json(&record, &first)?;
            t.remote = Some(id.clone());
            before = Some(first);
            id
        }
    };
    if matches!(t.status, Status::Done | Status::Failed) {
        let mut told = before.unwrap_or_else(|| t.clone());
        told.remote = t.remote.clone();
        told.board = t.board.clone();
        if let Some(r) = t.result.as_deref().filter(|r| !r.is_empty())
            && (told.asked
                || told.result.as_deref() != Some(r)
                || told.told.is_some_and(|s| s != t.status))
        {
            let text = format!(
                "{} ({}): {r}",
                t.status.as_str(),
                t.owner.as_deref().unwrap_or("?")
            );
            if !(told.asked && k.has_comment(&id, &text)?) {
                told.asked = true;
                told.result = t.result.clone();
                told.told = Some(t.status);
                store::write_json(&record, &told)?;
                k.comment(&id, &text)?;
            }
        }
        // The status last: an issue that is finished can't be finished again to add the result. What is left to do
        // after it is on record before.
        told.asked = false;
        told.result = t.result.clone();
        told.told = Some(t.status);
        told.step_due = t.step_due;
        store::write_json(&record, &told)?;
    }
    let issue = k.issues()?.into_iter().find(|i| i.identifier == id);
    k.update(&id, &t, issue.as_ref())?;
    store::write_json(&record, &t)
}

/// Note that the chain's next step is on the board. Only this computer keeps that.
pub fn step_made(id: &str) -> Result<()> {
    let file = task_file(id);
    if let Some(mut t) = store::read_json::<Task>(&file)? {
        t.step_due = false;
        store::write_json(&file, &t)?;
    }
    Ok(())
}

/// A task as it is, or None; a record that can't be read, or Kuayle out of reach, is None too (see [`read_task`]).
pub fn task(cfg: &crate::config::Config, id: &str) -> Option<Task> {
    read_task(cfg, id).ok().flatten()
}

/// [`task`] that says so when the record is there but can't be read, or Kuayle can't be asked.
pub fn read_task(cfg: &crate::config::Config, id: &str) -> Result<Option<Task>> {
    if remote(cfg)?.is_none() {
        return Ok(store::read_json(&task_file(id))?.filter(of_this_board));
    }
    let mut all = tasks(cfg)?;
    // By its own id, else by what people call the issue.
    let at = all
        .iter()
        .position(|t| t.id == id)
        .or_else(|| all.iter().position(|t| t.remote.as_deref() == Some(id)));
    Ok(at.map(|n| all.swap_remove(n)))
}

/// Whether a record is of seatwise's own board, not what this computer knows of an issue in Kuayle.
fn of_this_board(t: &Task) -> bool {
    t.remote.is_none() && t.board.is_none()
}

/// Every task. With Kuayle, its issues are the tasks (what this computer knows of each laid under them); one deleted
/// there is gone, and Kuayle out of reach is an error, never an empty board.
pub fn tasks(cfg: &crate::config::Config) -> Result<Vec<Task>> {
    let local: Vec<Task> = list(&tasks_dir());
    let Some(k) = remote(cfg)? else {
        return Ok(local.into_iter().filter(of_this_board).collect());
    };
    let issues = k.issues()?;
    // An identifier means something on its own board only. A record from before boards were noted (0.21.1) is this
    // one's if the issue of that name still says what the task does.
    let board = k.board();
    let (mut local, others): (Vec<Task>, Vec<Task>) =
        local
            .into_iter()
            .partition(|t| match (&t.board, &t.remote) {
                (Some(b), _) => *b == board,
                (None, None) => true,
                (None, Some(id)) => issues.iter().any(|i| i.identifier == *id && i.may_be(t)),
            });
    let mut out = Vec::new();
    // An issue it was asked for and whose answer didn't come: the first that names the task. (One copied from it by
    // hand does too.)
    let known = |local: &[Task], id: &str| {
        local
            .iter()
            .any(|t| t.remote.as_deref() == Some(id) || t.id == id)
    };
    for n in 0..local.len() {
        if local[n].asked
            && local[n].remote.is_none()
            && let Some(i) = issues
                .iter()
                .filter(|i| i.is_of(&local[n].id) && !known(&local, &i.identifier))
                .min_by_key(|i| i.number())
        {
            local[n].remote = Some(i.identifier.clone());
        }
    }
    for i in issues {
        match local.iter().position(|t| {
            t.remote.as_deref() == Some(i.identifier.as_str()) || t.id == i.identifier
        }) {
            Some(n) => {
                let mut t = local.remove(n);
                i.onto(&mut t);
                out.push(t);
            }
            None => {
                let mut t = i.task();
                if others.iter().any(|o| o.id == t.id) {
                    t.id = format!("{}-{}", t.id, k.short());
                }
                out.push(t);
            }
        }
    }
    // Tasks from before Kuayle was set up were never put in: they stay as they are.
    out.extend(local.into_iter().filter(|t| t.remote.is_none()));
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

/// The sole right to change a task. Who has it claimed is in the task itself.
pub fn lock_task(id: &str) -> Result<store::Lock> {
    store::lock(&task_file(id))
}

// ---- heartbeats ----

/// A running session of a seat says it is alive (the `seat mcp` of each session beats on its own).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Beat {
    pub seat: String,
    pub pid: u32,
    pub at: u64,
    /// What the session says it is doing ("reviewing", "blocked", ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn beat_file(seat: &str, pid: u32) -> PathBuf {
    dir()
        .join("beat")
        .join(file(seat))
        .join(format!("{pid}.json"))
}

pub fn beat(b: &Beat) -> Result<()> {
    store::write_json(&beat_file(&b.seat, b.pid), b)
}

pub fn my_beat(seat: &str, pid: u32) -> Option<Beat> {
    read_json(&beat_file(seat, pid))
}

/// The session ended.
pub fn end_beat(seat: &str, pid: u32) {
    let _ = std::fs::remove_file(beat_file(seat, pid));
}

/// The sessions of a seat that beat recently.
pub fn live_beats(seat: &str) -> Vec<Beat> {
    let now = now();
    list::<Beat>(&dir().join("beat").join(file(seat)))
        .into_iter()
        .filter(|b| now.saturating_sub(b.at) <= STALE)
        .collect()
}

/// When a seat's sessions last beat, live or not.
pub fn last_seen(seat: &str) -> Option<u64> {
    list::<Beat>(&dir().join("beat").join(file(seat)))
        .iter()
        .map(|b| b.at)
        .max()
}

// ---- paused seats ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pause {
    pub by: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn pause_file(seat: &str) -> PathBuf {
    dir().join("paused").join(format!("{}.json", file(seat)))
}

/// A pause that can't be read still pauses: only no file means the seat is free.
pub fn paused(seat: &str) -> Option<Pause> {
    store::read_json(&pause_file(seat)).unwrap_or_else(|e| {
        Some(Pause {
            by: "seatwise".into(),
            at: now(),
            reason: Some(e.to_string()),
        })
    })
}

pub fn pause(seat: &str, by: &str, reason: Option<String>) -> Result<()> {
    store::write_json(
        &pause_file(seat),
        &Pause {
            by: by.into(),
            at: now(),
            reason,
        },
    )
}

/// True when it was paused. Only a missing file means it wasn't: a pause that can't be removed is an error that names it.
pub fn resume(seat: &str) -> Result<bool> {
    let file = pause_file(seat);
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(anyhow::anyhow!("can't remove {}: {e}", file.display())),
    }
}

// ---- requests ----

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Pending,
    Approved,
    Denied,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Pending => "pending",
            Decision::Approved => "approved",
            Decision::Denied => "denied",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Request {
    pub id: String,
    pub seat: String,
    pub kind: crate::team::Ask,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub at: u64,
    pub status: Decision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<u64>,
}

fn requests_dir() -> PathBuf {
    dir().join("requests")
}

fn request_file(id: &str) -> PathBuf {
    requests_dir().join(format!("{}.json", file(id)))
}

pub fn save_request(r: &Request) -> Result<()> {
    store::write_json(&request_file(&r.id), r)
}

/// A request by id; `None` when there is no such file, an error naming it when it can't be read.
pub fn request(id: &str) -> Result<Option<Request>> {
    store::read_json(&request_file(id))
}

/// The sole right to decide a request.
pub fn lock_request(id: &str) -> Result<store::Lock> {
    store::lock(&request_file(id))
}

pub fn requests() -> Vec<Request> {
    list(&requests_dir())
}

/// "3m ago" for a time in seconds.
pub fn ago(at: u64) -> String {
    format!("{} ago", span(now().saturating_sub(at)))
}

/// "3m" for a number of seconds.
pub fn span(d: u64) -> String {
    match d {
        0..60 => format!("{d}s"),
        60..3600 => format!("{}m", d / 60),
        3600..86400 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}
