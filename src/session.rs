//! Claude Code sessions: which ones the seats have (`seat sessions`), and `seat session move`, a copy of one session's
//! transcript in another seat, so it can be resumed there.
//! Only the transcript and the folder of its subagents and tool results are copied; a seat's login stays where it is.
//! A transcript carries what the session saw, so it crosses to another organization, or to a seat that may not work in
//! the session's folders, only when a person says so.

use crate::config::{Agent, Config, Enforcement, Seat};
use crate::error::{Code, UserError, refused};
use crate::guard::Unassigned;
use crate::{claude, folders, guard, paths, store};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeSet, HashMap};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How many files a session may bring with it.
const MAX_FILES: usize = 20_000;

/// What was copied.
#[derive(Debug)]
pub struct Moved {
    pub id: String,
    pub from: String,
    pub to: String,
    pub files: usize,
    /// The folder the session started in, which is where Claude Code looks for it again.
    pub cwd: Option<PathBuf>,
    /// What `force` went past.
    pub overridden: Vec<String>,
}

/// A session `seat session move` copied, as long as the seat it went to still has it. Only these are resumed without
/// Claude Code's question about another account (see [`crate::start::Mode::ResumeMoved`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Arrived {
    pub id: String,
    pub from: String,
    pub to: String,
    /// The config folder of the seat it went to: another config can have a seat of that name. Not in records of 0.21.1
    /// and before, which are kept and not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The folder the session started in.
    pub cwd: Option<PathBuf>,
    /// When it was copied, in seconds since 1970.
    pub at: u64,
}

fn arrivals_file() -> PathBuf {
    paths::data_dir().join("sessions").join("moved.json")
}

impl Arrived {
    /// Whether it went to this seat, not to another config's of the same name.
    fn is_in(&self, seat: &Seat) -> bool {
        let at = crate::folders::key_string(&seat.config_dir());
        seat.name == self.to
            && self
                .folder
                .as_ref()
                .is_some_and(|f| crate::folders::key_string(f) == at)
    }
}

/// The record of moved sessions, every config's. Nothing is taken out for not being found: its folder may be on a drive
/// that isn't there. A record that can't be read is an error: who moved what is then unknown.
fn arrivals() -> Result<Vec<Arrived>> {
    Ok(store::read_json(&arrivals_file())?.unwrap_or_default())
}

/// Sessions moved with 0.21.1 or before to a seat of this name, as (seat, session): which folder they went to isn't on
/// record.
pub fn moved_before(cfg: &Config) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = arrivals()?
        .into_iter()
        .filter(|a| a.folder.is_none() && cfg.seat(&a.to).is_some())
        .map(|a| (a.to, a.id))
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// The moved session `id` (or a unique start of it) and the seat it is in, `seat` if given; for `seat session resume`.
pub fn arrived(cfg: &Config, id: &str, seat: Option<&str>) -> Result<Arrived> {
    let seat = seat.map(|s| cfg.seat_named(s)).transpose()?;
    let all = arrivals()?;
    let named = |a: &Arrived| a.id.starts_with(id) && seat.is_none_or(|s| s.name == a.to);
    let recorded: Vec<(String, String)> = all
        .iter()
        .filter(|a| a.folder.is_none() && named(a))
        .map(|a| (a.to.clone(), a.id.clone()))
        .collect();
    let mut found: Vec<Arrived> = all
        .into_iter()
        .filter(|a| named(a) && cfg.seats.iter().any(|s| a.is_in(s)))
        .collect();
    if found.iter().any(|a| a.id == id) {
        found.retain(|a| a.id == id);
    }
    if found.len() > 1 {
        let mut list: Vec<String> = found
            .iter()
            .map(|a| format!("{} (seat {})", a.id, a.to))
            .collect();
        list.sort();
        bail!(
            UserError::new(format!(
                "'{id}' names more than one moved session: {}",
                list.join(", ")
            ))
            .resolution("Give more of the id, or the seat with --seat")
        );
    }
    let Some(a) = found.pop() else {
        // Somewhere it may still be, just not by a move: then it is resumed the plain way, with Claude Code's question.
        let mut there: Vec<(String, String)> = cfg
            .seats
            .iter()
            .filter(|s| s.agent == Agent::Claude && seat.is_none_or(|w| w.name == s.name))
            .flat_map(|s| matching(s, id).0)
            .map(|f| (f.seat.name.clone(), f.id))
            .collect();
        // Where an old record says it went comes first: the original is still in the seat it came from.
        let went =
            |seat: &str, id: &str| recorded.iter().any(|(to, moved)| to == seat && moved == id);
        there.sort_by_key(|(seat, id)| (!went(seat, id), seat.clone(), id.clone()));
        let mut e = UserError::not_found(if recorded.is_empty() {
            format!("session '{id}' was not moved by seatwise")
        } else {
            format!(
                "session '{id}' was moved by an earlier seatwise, which didn't record into which folder: another \
                 config can have a seat of that name"
            )
        });
        if let Some((seat, id)) = there.first() {
            e = e.resolution(format!(
                "To resume it where it is: seat run {seat} -- --resume {id}"
            ));
        }
        bail!(e);
    };
    let to = cfg.seat_named(&a.to)?;
    if !resumable(&to.config_dir(), &a.id) {
        bail!(UserError::not_found(format!(
            "session '{}' was moved to seat '{}', which no longer has it: Claude Code deletes transcripts after \
             cleanupPeriodDays",
            a.id, a.to
        )));
    }
    Ok(a)
}

struct Found<'a> {
    seat: &'a Seat,
    /// The project folder's name below `projects`.
    project: std::ffi::OsString,
    id: String,
}

fn not_plain(path: &Path) -> anyhow::Error {
    refused(format!(
        "{} is a link or not a plain file; a session is copied only from plain files",
        paths::contract(path)
    ))
}

fn no_link(path: &Path) -> Result<()> {
    if paths::is_link(path) {
        bail!(refused(format!(
            "{} is a link; copy the session yourself",
            paths::contract(path)
        )));
    }
    Ok(())
}

/// Whether a metadata is that of a file with one name: a hard link can be another name for a login.
fn is_plain(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(m) != 1 {
        return false;
    }
    m.is_file()
}

/// Open a plain file, and make sure that what was opened is what was looked at. `path` must be a resolved one, so a
/// folder above the file that was swapped for a link since is seen too.
fn open_plain(path: &Path) -> Result<std::fs::File> {
    let reading = || format!("reading {}", path.display());
    let seen = std::fs::symlink_metadata(path).with_context(reading)?;
    if !is_plain(&seen) {
        bail!(not_plain(path));
    }
    let file = std::fs::File::open(path).with_context(reading)?;
    let opened = file.metadata().with_context(reading)?;
    if std::fs::canonicalize(path).with_context(reading)? != path {
        bail!(not_plain(path));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Looked at again now that the way there is known to hold no link: a link put back would show here.
        for m in [
            &seen,
            &std::fs::symlink_metadata(path).with_context(reading)?,
        ] {
            if (opened.dev(), opened.ino()) != (m.dev(), m.ino()) {
                bail!(not_plain(path));
            }
        }
    }
    if !is_plain(&opened) {
        bail!(not_plain(path));
    }
    Ok(file)
}

/// The form of the ids Claude Code gives its sessions. Anything else beside them (`memory`, say) isn't one.
fn is_session_id(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The sessions of `seat` whose id starts with `id`, and the folders that couldn't be looked into: they may hold more.
fn matching<'a>(seat: &'a Seat, id: &str) -> (Vec<Found<'a>>, Vec<String>) {
    let mut found = Vec::new();
    let mut unread = Vec::new();
    let mut unlooked = Vec::new();
    let mut entries = |dir: &Path| {
        std::fs::read_dir(dir)
            .and_then(|d| d.collect::<std::io::Result<Vec<_>>>())
            .unwrap_or_else(|e| {
                if e.kind() != std::io::ErrorKind::NotFound {
                    unread.push(format!("{} can't be read ({e})", paths::contract(dir)));
                }
                Vec::new()
            })
    };
    for project in entries(&seat.config_dir().join("projects")) {
        match project.file_type() {
            Ok(t) if t.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                unlooked.push(format!(
                    "{} can't be looked at ({e})",
                    paths::contract(&project.path())
                ));
                continue;
            }
        }
        for file in entries(&project.path()) {
            let name = file.file_name();
            let stem = name.to_str().and_then(|n| n.strip_suffix(".jsonl"));
            if let Some(stem) = stem.filter(|s| s.starts_with(id) && is_session_id(s)) {
                found.push(Found {
                    seat,
                    project: project.file_name(),
                    id: stem.to_string(),
                });
            }
        }
    }
    unread.extend(unlooked);
    (found, unread)
}

/// Whether Claude Code in `config_dir` may still resume `session`: false only once its transcript is plainly gone
/// (`cleanupPeriodDays` deletes them). A folder that can't be read says nothing either way.
pub fn resumable(config_dir: &Path, session: &str) -> bool {
    let name = format!("{session}.jsonl");
    if Path::new(&name).file_name() != Some(name.as_ref()) {
        return false;
    }
    match std::fs::read_dir(config_dir.join("projects")) {
        Ok(mut projects) => {
            projects.any(|p| p.map_or(true, |p| p.path().join(&name).try_exists().unwrap_or(true)))
        }
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// A session a seat has, as `seat sessions` lists it.
#[derive(Debug)]
pub struct Listed {
    pub id: String,
    pub seat: String,
    /// The folder it started in, when its transcript says.
    pub folder: Option<PathBuf>,
    /// When its transcript last changed, in seconds since 1970.
    pub changed: u64,
}

fn only_claude(seat: &Seat, what: &str) -> Result<()> {
    if seat.agent != Agent::Claude {
        bail!(UserError::new(format!(
            "seat '{}' is not a Claude Code seat; only Claude Code sessions are {what}",
            seat.name
        )));
    }
    Ok(())
}

/// The first folder a transcript names, from a plain file. Nothing else in it is kept.
pub(crate) fn started_in(transcript: &Path) -> Option<PathBuf> {
    let reader = std::io::BufReader::new(open_plain(transcript).ok()?);
    reader
        .split(b'\n')
        .map_while(std::result::Result::ok)
        .find_map(|line| serde_json::from_slice::<Line>(&line).ok()?.cwd)
        .map(PathBuf::from)
}

#[derive(serde::Deserialize)]
struct Prompt {
    project: PathBuf,
    timestamp: u64,
}

/// The folders the prompt history in `config_dir` names, each with the newest time it records. Claude Code keeps
/// `history.jsonl` after it has deleted a session's transcript (`cleanupPeriodDays`, 30 days by default). Only an
/// entry's folder and time are read: what was typed is never kept.
pub(crate) fn prompted(config_dir: &Path) -> HashMap<PathBuf, SystemTime> {
    let mut newest = HashMap::new();
    let Some(file) = std::fs::canonicalize(config_dir)
        .ok()
        .and_then(|dir| open_plain(&dir.join("history.jsonl")).ok())
    else {
        return newest;
    };
    for line in std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(std::result::Result::ok)
    {
        if let Ok(p) = serde_json::from_slice::<Prompt>(&line)
            && let Some(at) = UNIX_EPOCH.checked_add(Duration::from_millis(p.timestamp))
        {
            let seen = newest.entry(p.project).or_insert(at);
            *seen = at.max(*seen);
        }
    }
    newest
}

/// The sessions of `seat`, or of every Claude Code seat, the latest first, with a note for each place not looked into.
/// A transcript that `move_to` wouldn't take (a link, not a plain file) isn't listed.
pub fn list(cfg: &Config, seat: Option<&str>) -> Result<(Vec<Listed>, Vec<String>)> {
    let seat = seat.map(|s| cfg.seat_named(s)).transpose()?;
    if let Some(seat) = seat {
        only_claude(seat, "listed")?;
    }
    let mut sessions = Vec::new();
    let mut skipped = Vec::new();
    for seat in cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude)
        .filter(|s| seat.is_none_or(|one| one.name == s.name))
    {
        let projects = seat.config_dir().join("projects");
        if let Err(e) = no_link(&projects) {
            skipped.push(format!("seat '{}': {e}", seat.name));
            continue;
        }
        let (found, unread) = matching(seat, "");
        skipped.extend(unread.iter().map(|u| format!("seat '{}': {u}", seat.name)));
        for found in found {
            let Ok(project) = std::fs::canonicalize(projects.join(&found.project)) else {
                continue;
            };
            let transcript = project.join(format!("{}.jsonl", found.id));
            let Ok(meta) = std::fs::symlink_metadata(&transcript) else {
                continue;
            };
            if !is_plain(&meta) {
                skipped.push(not_plain(&transcript).to_string());
                continue;
            }
            let changed = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            sessions.push(Listed {
                folder: started_in(&transcript),
                id: found.id,
                seat: seat.name.clone(),
                changed,
            });
        }
    }
    sessions.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| a.id.cmp(&b.id)));
    Ok((sessions, skipped))
}

/// The one session `id` names, in `from` or in any seat but `to`.
fn find<'a>(cfg: &'a Config, id: &str, from: Option<&'a Seat>, to: &Seat) -> Result<Found<'a>> {
    let mut found: Vec<Found> = Vec::new();
    let mut unread = Vec::new();
    for s in cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude && s.name != to.name)
        .filter(|s| from.is_none_or(|f| f.name == s.name))
    {
        let (f, u) = matching(s, id);
        found.extend(f);
        unread.extend(u);
    }
    // The start of an id may fit one in there too. A whole one is that session, wherever its copies are.
    if !unread.is_empty() && (found.is_empty() || !is_session_id(id)) {
        bail!(
            UserError::new(format!(
                "which session '{id}' is can't be told: {}",
                unread.join("; ")
            ))
            .resolution("Give the whole id, or the seat it is in with --from")
        );
    }
    // A whole id wins over the longer ones that start with it.
    if found.iter().any(|f| f.id == id) {
        found.retain(|f| f.id == id);
    }
    if found.len() > 1 {
        let mut list: Vec<String> = found
            .iter()
            .map(|f| {
                let project = f.project.to_string_lossy();
                format!("{} (seat {}, project {project})", f.id, f.seat.name)
            })
            .collect();
        list.sort();
        bail!(
            UserError::new(format!(
                "'{id}' names more than one session: {}",
                list.join(", ")
            ))
            .resolution(
                "Give more of the id, or the seat with --from; two copies in one seat need one moved away"
            )
        );
    }
    found.pop().ok_or_else(|| {
        UserError::not_found(format!("no seat but '{}' has a session '{id}'", to.name)).into()
    })
}

/// Every organization a seat is tied to: the one pinned for it and the one it is signed into. `None` when its state
/// file can't be read, so which one that is isn't known.
fn orgs(seat: &Seat) -> Option<BTreeSet<String>> {
    let signed_in = claude::account(seat).ok()?.and_then(|a| a.org_uuid);
    Some(seat.org_uuid.iter().cloned().chain(signed_in).collect())
}

fn same_org(a: &Seat, b: &Seat) -> bool {
    matches!((orgs(a), orgs(b)), (Some(a), Some(b)) if a.len() == 1 && a == b)
}

/// What a session's transcripts say about where it worked.
#[derive(Default)]
struct Worked {
    folders: BTreeSet<PathBuf>,
    /// The first folder its own transcript names.
    started: Option<PathBuf>,
    /// A line that couldn't be read: the folders may not be all of them.
    unread: bool,
}

/// One line of a transcript. Everything else in it is skipped unread, so nothing in it can hide the folder.
#[derive(serde::Deserialize)]
struct Line {
    cwd: Option<String>,
}

/// Read a session's own transcript and those beside it.
fn worked_in(transcript: &Path, beside: &[PathBuf]) -> Result<Worked> {
    let mut worked = Worked::default();
    let others = beside
        .iter()
        .filter(|f| f.extension().is_some_and(|x| x == "jsonl"));
    for file in std::iter::once(transcript).chain(others.map(PathBuf::as_path)) {
        let reader = std::io::BufReader::new(open_plain(file)?);
        for line in reader.split(b'\n') {
            let line = line.with_context(|| format!("reading {}", file.display()))?;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Ok(entry) = serde_json::from_slice::<Line>(&line) else {
                worked.unread = true;
                continue;
            };
            if let Some(cwd) = entry.cwd {
                let cwd = PathBuf::from(cwd);
                if file == transcript {
                    worked.started.get_or_insert_with(|| cwd.clone());
                }
                worked.folders.insert(cwd);
            }
        }
    }
    Ok(worked)
}

/// What keeps the session from `to`, unless a person says otherwise.
fn objections(cfg: &Config, from: &Seat, to: &Seat, worked: &Worked) -> Vec<String> {
    let mut found = Vec::new();
    if !same_org(from, to) {
        found.push(format!(
            "seats '{}' and '{}' aren't shown to be in the same org",
            from.name, to.name
        ));
    }
    if worked.unread {
        found.push(
            "a line of the transcript can't be read, so where it worked isn't certain".into(),
        );
    }
    if worked.folders.is_empty() {
        found.push("the session doesn't say which folders it worked in".to_string());
    }
    let strict = cfg.enforcement_of(to) == Enforcement::Strict;
    for dir in &worked.folders {
        if dir.is_relative() {
            found.push(format!(
                "'{}' is not a folder that can be checked",
                dir.display()
            ));
            continue;
        }
        let dir = folders::normalize(dir, &paths::home());
        // The same line `seat run` and the guard draw: a strict seat works only where it is assigned.
        if let Err(b) = guard::may_work(cfg, to, &dir, Unassigned::ClosedIfStrict) {
            let r = match strict {
                true => b.at_start(to, &dir),
                false => b.on_access(to, &dir),
            };
            found.push(r.message);
        }
    }
    found
}

/// The files of the folder next to a transcript, which must be plain files and folders all the way down.
fn sidecar(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    no_link(dir)?;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        let entries = match std::fs::read_dir(&at) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && at == dir => break,
            Err(e) => return Err(e).with_context(|| format!("reading {}", at.display())),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                todo.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            } else {
                bail!(not_plain(&entry.path()));
            }
            if files.len() + todo.len() > MAX_FILES {
                bail!(refused(format!(
                    "{} holds too much to copy",
                    paths::contract(dir)
                )));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn there_already(path: &Path) -> anyhow::Error {
    refused(format!(
        "{} is there already; nothing is written over",
        paths::contract(path)
    ))
}

/// A new file only its owner can read, with the contents of `from`.
fn copy_new(from: &Path, to: &Path) -> Result<()> {
    let mut source = open_plain(from)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut target = options
        .open(to)
        .with_context(|| format!("writing {}", to.display()))?;
    if let Err(e) = std::io::copy(&mut source, &mut target) {
        drop(target);
        let _ = std::fs::remove_file(to);
        return Err(e).with_context(|| format!("writing {}", to.display()));
    }
    Ok(())
}

/// Put a finished copy in its place, never in the place of a file that appeared meanwhile.
fn publish(staged: &Path, to: &Path) -> Result<()> {
    if store::put_new(staged, to).with_context(|| format!("writing {}", to.display()))? {
        Ok(())
    } else {
        Err(there_already(to))
    }
}

/// Copy the session `id` (or a unique start of it) to the seat `to`. The original stays. `force` goes past the org and
/// folder checks, not past the others.
pub fn move_to(cfg: &Config, id: &str, from: Option<&str>, to: &str, force: bool) -> Result<Moved> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!(UserError::new(format!("'{id}' is not a session id")));
    }
    let to = cfg.seat_named(to)?;
    let from = from.map(|f| cfg.seat_named(f)).transpose()?;
    for seat in [Some(to), from].into_iter().flatten() {
        only_claude(seat, "moved")?;
    }
    let found = find(cfg, id, from, to)?;
    let source = found.seat.config_dir().join("projects");
    let projects = to.config_dir().join("projects");
    // A `projects` that is a link may be another seat's: whose session it is, or who gets it, isn't certain.
    no_link(&source)?;
    no_link(&projects)?;
    let source = source.join(&found.project);
    let source =
        std::fs::canonicalize(&source).with_context(|| format!("reading {}", source.display()))?;
    let target = projects.join(&found.project);
    no_link(&target)?;
    let name = format!("{}.jsonl", found.id);
    let transcript = source.join(&name);
    let beside = source.join(&found.id);
    let extras = sidecar(&beside)?;
    let check = |worked: &Worked| -> Result<Vec<String>> {
        let found_against = objections(cfg, found.seat, to, worked);
        if found_against.is_empty() || force {
            return Ok(found_against);
        }
        Err(UserError::new(format!(
            "not moved: {}",
            found_against.join("; ").replace(".;", ";")
        ))
        .code(Code::Refused)
        .resolution(format!(
            "A transcript carries what the session saw. To move it anyway: seat session move {} --from {} --to {} \
             --force",
            found.id, found.seat.name, to.name
        ))
        .into())
    };
    // Asked before anything is written, and again of the copy: a running session may have gone on in between.
    check(&worked_in(&transcript, &extras)?)?;
    let target_transcript = target.join(&name);
    let target_beside = target.join(&found.id);
    for path in [&target_transcript, &target_beside] {
        if std::fs::symlink_metadata(path).is_ok() {
            bail!(there_already(path));
        }
    }
    std::fs::create_dir_all(&target).with_context(|| format!("creating {}", target.display()))?;
    let target =
        std::fs::canonicalize(&target).with_context(|| format!("reading {}", target.display()))?;
    // Everything is put together first, and the transcript, which makes the session resumable, comes last.
    let record = arrivals_file();
    // Read before anything is copied: a record that can't be read stops the move, so it isn't lost by a write.
    arrivals()?;
    let staging = target.join(format!(".seatwise-{}-{}", found.id, std::process::id()));
    std::fs::create_dir(&staging).with_context(|| format!("creating {}", staging.display()))?;
    let result = (|| -> Result<(Worked, Vec<String>)> {
        let staged_beside = staging.join("beside");
        let mut copies = Vec::new();
        for file in &extras {
            let rest = file
                .strip_prefix(&beside)
                .context("a file outside the session")?;
            let copy = staged_beside.join(rest);
            if let Some(parent) = copy.parent() {
                std::fs::create_dir_all(parent)?;
            }
            copy_new(file, &copy)?;
            copies.push(copy);
        }
        let staged = staging.join(&name);
        copy_new(&transcript, &staged)?;
        let worked = worked_in(&staged, &copies)?;
        let overridden = check(&worked)?;
        // Whatever can still fail comes before the first file is put in place, or takes it out again.
        let _lock = store::lock(&record)?;
        let mut list = arrivals()?;
        if !extras.is_empty() {
            std::fs::rename(&staged_beside, &target_beside)?;
        }
        // Recorded before the transcript is published: a move that is resumable is always on record.
        let before = list.clone();
        list.retain(|a| !(a.id == found.id && a.is_in(to)));
        list.push(Arrived {
            id: found.id.clone(),
            from: found.seat.name.clone(),
            to: to.name.clone(),
            folder: Some(to.config_dir()),
            cwd: worked.started.clone(),
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        });
        let published =
            store::write_json(&record, &list).and_then(|()| publish(&staged, &target_transcript));
        if let Err(e) = published {
            let mut left = Vec::new();
            if !extras.is_empty()
                && let Err(e) = std::fs::remove_dir_all(&target_beside)
            {
                left.push(format!("{} is still there ({e})", target_beside.display()));
            }
            if let Err(e) = store::write_json(&record, &before) {
                left.push(format!("the move is still on record ({e:#})"));
            }
            return Err(if left.is_empty() {
                e
            } else {
                e.context(format!(
                    "the move couldn't be taken back whole: {}",
                    left.join("; ")
                ))
            });
        }
        Ok((worked, overridden))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    let (worked, overridden) = result?;
    Ok(Moved {
        id: found.id,
        from: found.seat.name.clone(),
        to: to.name.clone(),
        files: extras.len() + 1,
        cwd: worked.started,
        overridden,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_file_reached_through_a_linked_folder_is_not_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(home.join("real")).unwrap();
        std::fs::write(home.join("real/x"), "x").unwrap();
        std::os::unix::fs::symlink(home.join("real"), home.join("swapped")).unwrap();
        assert!(open_plain(&home.join("real/x")).is_ok());
        assert!(open_plain(&home.join("swapped/x")).is_err());
    }
}
