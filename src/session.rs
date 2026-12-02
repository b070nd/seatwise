//! `seat session move`: a copy of one Claude Code session's transcript in another seat, so it can be resumed there.
//! The transcript and the folder of its subagents and tool results are all that is read and written; a seat's login
//! stays where it is. A transcript carries what the session saw, so it crosses to another organization, or to a seat
//! that may not work in the session's folders, only when a person says so.

use crate::config::{Agent, Config, Enforcement, Seat};
use crate::error::{Code, UserError};
use crate::{claude, folders, guard, paths};
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// How many files a session may bring with it.
const MOST: usize = 20_000;

/// What was copied.
#[derive(Debug)]
pub struct Moved {
    pub id: String,
    pub from: String,
    pub to: String,
    pub files: usize,
    /// The folder the session last worked in.
    pub cwd: Option<PathBuf>,
    /// What `force` went past.
    pub overridden: Vec<String>,
}

struct Found<'a> {
    seat: &'a Seat,
    /// The project folder's name below `projects`.
    project: std::ffi::OsString,
    id: String,
}

fn refused(message: String) -> anyhow::Error {
    UserError::new(message).code(Code::Refused).into()
}

fn linked(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink())
}

fn no_link(path: &Path) -> Result<()> {
    if linked(path) {
        bail!(refused(format!(
            "{} is a link; copy the session yourself",
            paths::contract(path)
        )));
    }
    Ok(())
}

/// The sessions of `seat` whose id starts with `id`.
fn matching<'a>(seat: &'a Seat, id: &str) -> Vec<Found<'a>> {
    let projects = seat.config_dir().join("projects");
    let mut found = Vec::new();
    for project in std::fs::read_dir(projects).into_iter().flatten().flatten() {
        if !project.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for file in std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let stem = name.to_str().and_then(|n| n.strip_suffix(".jsonl"));
            if let Some(stem) = stem.filter(|s| s.starts_with(id)) {
                found.push(Found {
                    seat,
                    project: project.file_name(),
                    id: stem.to_string(),
                });
            }
        }
    }
    found
}

/// The one session `id` names, in `from` or in any seat but `to`.
fn find<'a>(cfg: &'a Config, id: &str, from: Option<&'a Seat>, to: &Seat) -> Result<Found<'a>> {
    let mut found: Vec<Found> = cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude && s.name != to.name)
        .filter(|s| from.is_none_or(|f| f.name == s.name))
        .flat_map(|s| matching(s, id))
        .collect();
    // A whole id wins over the longer ones that start with it.
    if found.iter().any(|f| f.id == id) {
        found.retain(|f| f.id == id);
    }
    if found.len() > 1 {
        let mut list: Vec<String> = found
            .iter()
            .map(|f| format!("{} (seat {})", f.id, f.seat.name))
            .collect();
        list.sort();
        bail!(
            UserError::new(format!(
                "'{id}' names more than one session: {}",
                list.join(", ")
            ))
            .resolution("Give more of the id, or the seat with --from")
        );
    }
    found.pop().ok_or_else(|| {
        UserError::not_found(format!("no seat but '{}' has a session '{id}'", to.name)).into()
    })
}

/// Every organization a seat is tied to: the one pinned for it and the one it is signed into.
fn orgs(seat: &Seat) -> BTreeSet<String> {
    let signed_in = claude::read_account(seat).and_then(|a| a.org_uuid);
    seat.org_uuid.iter().cloned().chain(signed_in).collect()
}

fn same_org(a: &Seat, b: &Seat) -> bool {
    let (a, b) = (orgs(a), orgs(b));
    a.len() == 1 && a == b
}

/// The folders a transcript says its session worked in, and the last of them.
fn worked_in(files: &[PathBuf]) -> Result<(BTreeSet<PathBuf>, Option<PathBuf>)> {
    let mut all = BTreeSet::new();
    let mut last = None;
    // The session's own transcript comes first in the list, so read it last.
    for file in files.iter().rev() {
        if file.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let reader = std::io::BufReader::new(
            std::fs::File::open(file).with_context(|| format!("reading {}", file.display()))?,
        );
        for line in reader.split(b'\n') {
            let line = line.with_context(|| format!("reading {}", file.display()))?;
            let Ok(entry) = serde_json::from_slice::<serde_json::Value>(&line) else {
                continue;
            };
            if let Some(cwd) = entry["cwd"].as_str() {
                let cwd = PathBuf::from(cwd);
                last = Some(cwd.clone());
                all.insert(cwd);
            }
        }
    }
    Ok((all, last))
}

/// What keeps the session from `to`, unless a person says otherwise.
fn objections(
    cfg: &Config,
    from: &Seat,
    to: &Seat,
    folders_seen: &BTreeSet<PathBuf>,
) -> Vec<String> {
    let mut found = Vec::new();
    if !same_org(from, to) {
        found.push(format!(
            "seats '{}' and '{}' aren't shown to be in the same org",
            from.name, to.name
        ));
    }
    if folders_seen.is_empty() {
        found.push("the session doesn't say which folders it worked in".to_string());
    }
    let strict = cfg.enforcement_of(to) == Enforcement::Strict;
    for dir in folders_seen {
        if dir.is_relative() {
            found.push(format!(
                "'{}' is not a folder that can be checked",
                dir.display()
            ));
            continue;
        }
        let dir = folders::normalize(dir, &paths::home());
        // The same line `seat run` and the guard draw: a strict seat works only where it is assigned.
        let check = match strict {
            true => guard::check_start(cfg, to, &dir),
            false => guard::check_access(cfg, to, &dir),
        };
        if let Err(r) = check {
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
                bail!(refused(format!(
                    "{} is a link or not a plain file; a session is copied only from plain files",
                    paths::contract(&entry.path())
                )));
            }
            if files.len() + todo.len() > MOST {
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

/// A new file only its owner can read, with the contents of `from`.
fn copy_new(from: &Path, to: &Path) -> Result<()> {
    let mut source =
        std::fs::File::open(from).with_context(|| format!("reading {}", from.display()))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut target = options
        .open(to)
        .with_context(|| format!("writing {}", to.display()))?;
    std::io::copy(&mut source, &mut target).with_context(|| format!("writing {}", to.display()))?;
    Ok(())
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
        if seat.agent != Agent::Claude {
            bail!(UserError::new(format!(
                "seat '{}' is not a Claude Code seat; only Claude Code sessions are moved",
                seat.name
            )));
        }
    }
    let found = find(cfg, id, from, to)?;
    let source = found.seat.config_dir().join("projects");
    let projects = to.config_dir().join("projects");
    // A `projects` that is a link may be another seat's: whose session it is, or who gets it, isn't certain.
    no_link(&source)?;
    no_link(&projects)?;
    let source = source.join(&found.project);
    let target = projects.join(&found.project);
    no_link(&target)?;
    let name = format!("{}.jsonl", found.id);
    let transcript = source.join(&name);
    if !std::fs::symlink_metadata(&transcript).is_ok_and(|m| m.is_file()) {
        bail!(refused(format!(
            "{} is a link or not a plain file; a session is copied only from plain files",
            paths::contract(&transcript)
        )));
    }
    let extras = sidecar(&source.join(&found.id))?;
    let mut all = vec![transcript.clone()];
    all.extend(extras.iter().cloned());
    let (seen, cwd) = worked_in(&all)?;
    let overridden = objections(cfg, found.seat, to, &seen);
    if !overridden.is_empty() && !force {
        bail!(
            UserError::new(format!("not moved: {}", overridden.join("; ").replace(".;", ";")))
                .code(Code::Refused)
                .resolution(format!(
                    "A transcript carries what the session saw. To move it anyway: seat session move {} --from {} \
                     --to {} --force",
                    found.id, found.seat.name, to.name
                ))
        );
    }
    let (done, beside) = (target.join(&name), target.join(&found.id));
    for path in [&done, &beside] {
        if std::fs::symlink_metadata(path).is_ok() {
            bail!(refused(format!(
                "{} is there already; nothing is written over",
                paths::contract(path)
            )));
        }
    }
    std::fs::create_dir_all(&target).with_context(|| format!("creating {}", target.display()))?;
    // Everything is put together first, and the transcript, which makes the session resumable, comes last.
    let staging = target.join(format!(".seatwise-{}-{}", found.id, std::process::id()));
    std::fs::create_dir(&staging).with_context(|| format!("creating {}", staging.display()))?;
    let result = (|| -> Result<()> {
        let base = source.join(&found.id);
        for file in &extras {
            let rest = file
                .strip_prefix(&base)
                .context("a file outside the session")?;
            let copy = staging.join("beside").join(rest);
            if let Some(parent) = copy.parent() {
                std::fs::create_dir_all(parent)?;
            }
            copy_new(file, &copy)?;
        }
        copy_new(&transcript, &staging.join(&name))?;
        if !extras.is_empty() {
            std::fs::rename(staging.join("beside"), &beside)?;
        }
        std::fs::rename(staging.join(&name), &done)?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(Moved {
        id: found.id,
        from: found.seat.name.clone(),
        to: to.name.clone(),
        files: extras.len() + 1,
        cwd,
        overridden,
    })
}
