//! What happens in a team, kept in seatwise's data folder (`team/`): mailboxes, the task board, heartbeats, paused
//! seats and requests. Any session of any seat may read and write it at the same time, so every item is its own file,
//! written under a temporary name and renamed into place (readers never see half a file), and a task is claimed by
//! creating its claim file, which only one seat can do. No lock, no server.

use crate::paths;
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

/// Write `value` as JSON at `path` atomically.
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("x"),
        std::process::id()
    ));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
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

/// How many of the entries in `dir` `list` leaves out because they can't be read; a folder that can't be listed counts
/// as one.
fn broken<T: DeserializeOwned>(dir: &Path) -> usize {
    match std::fs::read_dir(dir) {
        Ok(found) => found
            .flatten()
            .map(|e| e.path())
            .filter(|p| entry(p) && read_json::<T>(p).is_none())
            .count(),
        Err(e) => usize::from(e.kind() != std::io::ErrorKind::NotFound),
    }
}

/// Task and request files that can't be read, so are on no list.
pub fn unreadable() -> usize {
    broken::<Task>(&tasks_dir()) + broken::<Request>(&requests_dir())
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
        write_json(
            &mailbox(seat)
                .join("new")
                .join(format!("{}.json", file(&msg.id))),
            msg,
        )?;
    }
    Ok(())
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

/// The unread messages, now marked read.
pub fn take(seat: &str) -> Result<Vec<Message>> {
    let msgs = unread(seat);
    let read = mailbox(seat).join("read");
    std::fs::create_dir_all(&read)?;
    for m in &msgs {
        let name = format!("{}.json", file(&m.id));
        let _ = std::fs::rename(mailbox(seat).join("new").join(&name), read.join(&name));
    }
    Ok(msgs)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    pub at: u64,
    pub updated: u64,
}

fn tasks_dir() -> PathBuf {
    dir().join("tasks")
}

pub fn save_task(t: &Task) -> Result<()> {
    write_json(&tasks_dir().join(format!("{}.json", file(&t.id))), t)
}

pub fn task(id: &str) -> Option<Task> {
    read_json(&tasks_dir().join(format!("{}.json", file(id))))
}

pub fn tasks() -> Vec<Task> {
    list(&tasks_dir())
}

/// Claim a task for `seat`: true when this call got it.
pub fn claim(id: &str, seat: &str) -> Result<bool> {
    std::fs::create_dir_all(tasks_dir())?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tasks_dir().join(format!("{}.claim", file(id))))
    {
        Ok(mut f) => {
            use std::io::Write;
            let _ = f.write_all(seat.as_bytes());
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Let a task be claimed again.
pub fn release(id: &str) {
    let _ = std::fs::remove_file(tasks_dir().join(format!("{}.claim", file(id))));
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
    write_json(&beat_file(&b.seat, b.pid), b)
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

pub fn paused(seat: &str) -> Option<Pause> {
    read_json(&pause_file(seat))
}

pub fn pause(seat: &str, by: &str, reason: Option<String>) -> Result<()> {
    write_json(
        &pause_file(seat),
        &Pause {
            by: by.into(),
            at: now(),
            reason,
        },
    )
}

/// True when it was paused.
pub fn resume(seat: &str) -> bool {
    std::fs::remove_file(pause_file(seat)).is_ok()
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

pub fn save_request(r: &Request) -> Result<()> {
    write_json(&requests_dir().join(format!("{}.json", file(&r.id))), r)
}

pub fn request(id: &str) -> Option<Request> {
    read_json(&requests_dir().join(format!("{}.json", file(id))))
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
