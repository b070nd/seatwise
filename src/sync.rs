//! Settings snapshots (opt-in: config `track`, e.g. `["settings.json", "CLAUDE.md"]`). Each start compares a
//! seat's tracked files with the last known copy: a change is adopted (the old copy goes to history, so nothing
//! is lost), a deleted file is restored. Copies, not symlinks, so it works the same on every OS. They are kept by the
//! seat's name and folder ([`kept`]): a seat never gets the files of another one. A login is never copied.

use crate::config::Seat;
use crate::{kept, paths, store};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Files that hold a login, Claude Code's and Codex's: a copy would bring back one that was ended, or give it away.
const LOGINS: [&str; 3] = [".credentials.json", ".claude.json", "auth.json"];

/// Whether `file` is the name of a login file, in any spelling some file system takes for it.
pub fn login_name(file: &str) -> bool {
    let file = file.trim_end_matches(['.', ' ']);
    LOGINS.iter().any(|l| l.eq_ignore_ascii_case(file))
}

/// Whether two paths lead to one file, under whatever names. Windows has no such test in the standard library.
fn one_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        id(a).is_some() && id(a) == id(b)
    }
    #[cfg(not(unix))]
    {
        let real = |p: &Path| fs::canonicalize(p).ok();
        real(a).is_some() && real(a) == real(b)
    }
}

/// Whether the seat's `file` holds a login: by its name, by a link that leads to one, or because the login file leads
/// to it or is the same one.
fn is_login(seat: &Seat, file: &str) -> bool {
    if login_name(file) {
        return true;
    }
    let dir = seat.config_dir();
    let mut at = dir.join(file);
    if LOGINS.iter().any(|l| one_file(&at, &dir.join(l))) {
        return true;
    }
    // Link by link, as the last one may lead to a login that isn't there now.
    for _ in 0..40 {
        let Ok(to) = fs::read_link(&at) else { break };
        at = at.parent().unwrap_or(&dir).join(to);
        if at
            .file_name()
            .is_some_and(|n| login_name(&n.to_string_lossy()))
        {
            return true;
        }
    }
    false
}

fn copied<'a>(seat: &'a Seat, track: &'a [String]) -> impl Iterator<Item = &'a String> {
    track.iter().filter(|f| !is_login(seat, f))
}

fn snapshot_dir(seat: &Seat) -> PathBuf {
    paths::data_dir().join("snapshots").join(kept::key(seat))
}

fn history_dir(seat: &Seat) -> PathBuf {
    paths::data_dir().join("history").join(kept::key(seat))
}

/// "No history", and where the copies are that 0.21.1 and before kept by the seat's name alone, if there are any: they
/// can be those of another seat, so only a person can say.
fn no_history(seat: &Seat) -> anyhow::Error {
    let said = format!("no history for seat '{}' yet", seat.name);
    let old = paths::data_dir().join("history").join(&seat.name);
    if !old.is_dir() {
        return anyhow::anyhow!(said);
    }
    crate::error::UserError::new(said)
        .resolution(format!(
            "An earlier seatwise kept copies in {}, for any seat called '{}'. If they are this one's, copy what you \
             need from there yourself",
            paths::contract(&old),
            seat.name
        ))
        .into()
}

/// What an earlier seatwise kept of a seat's files, by its name alone. Nothing uses it.
pub struct OldCopies {
    pub dir: PathBuf,
    /// The copies of login files in it.
    pub logins: Vec<PathBuf>,
}

/// What is in `dir`, a folder of records, under a seat's name alone, sorted.
pub fn old_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = read_dir(dir)?;
    out.retain(|p| {
        p.file_name()
            .is_some_and(|n| !n.to_string_lossy().contains('@'))
    });
    Ok(out)
}

fn read_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    let why = || format!("reading {}", dir.display());
    let found = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        r => r.with_context(why)?,
    };
    let mut out = found
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(why)?;
    out.sort();
    Ok(out)
}

pub fn old_copies() -> Result<Vec<OldCopies>> {
    let mut out = Vec::new();
    for kind in ["snapshots", "history"] {
        for dir in old_in(&paths::data_dir().join(kind))? {
            if !dir.is_dir() || dir.is_symlink() {
                continue;
            }
            let mut logins = read_dir(&dir)?;
            logins.retain(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                let of = if kind == "history" { entry_of(p) } else { name };
                of.is_some_and(|n| login_name(&n))
            });
            out.push(OldCopies { dir, logins });
        }
    }
    Ok(out)
}

/// Keep `data` as the newest history entry for `file`.
fn keep(seat: &Seat, file: &str, data: &[u8]) -> Result<PathBuf> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let mut n = 0;
    loop {
        let path = history_dir(seat).join(format!("{secs:012}-{n:03}-{file}"));
        if !path.exists() {
            store::write_private(&path, data)?;
            return Ok(path);
        }
        n += 1;
    }
}

/// The file a history entry is of: what follows its time and number.
fn entry_of(entry: &Path) -> Option<String> {
    let name = entry.file_name()?.to_string_lossy();
    let mut parts = name.splitn(3, '-');
    let number = |s: Option<&str>| s.is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()));
    if !number(parts.next()) || !number(parts.next()) {
        return None;
    }
    parts.next().map(str::to_string)
}

/// Compare with the last snapshot; returns notes for the user.
pub fn reconcile(seat: &Seat, track: &[String]) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for file in track.iter().filter(|f| is_login(seat, f)) {
        notes.push(format!(
            "{file} holds a login, so it isn't snapshotted: take it out of `track` (copies an earlier seatwise made \
             may be in {} and {})",
            paths::contract(&paths::data_dir().join("snapshots")),
            paths::contract(&paths::data_dir().join("history"))
        ));
    }
    for file in copied(seat, track) {
        let live = seat.config_dir().join(file);
        let snap = snapshot_dir(seat).join(file);
        // A file that can't be read is not a deleted one: restoring the old copy over it would lose the newer.
        match (store::read(&live)?, store::read(&snap)?) {
            (Some(l), None) => store::write_private(&snap, &l)?,
            (Some(l), Some(s)) if l != s => {
                let kept = keep(seat, file, &s)?;
                store::write_private(&snap, &l)?;
                notes.push(format!(
                    "{file} of seat '{}' changed since the last start; the previous version is kept at {} (undo: seat sync restore {})",
                    seat.name,
                    kept.display(),
                    seat.name
                ));
            }
            (None, Some(s)) => {
                store::write_private(&live, &s)?;
                notes.push(format!(
                    "{file} of seat '{}' was missing; restored the last known version",
                    seat.name
                ));
            }
            _ => {}
        }
    }
    Ok(notes)
}

/// Take the current files as the snapshot without a note (after seatwise itself changed them).
pub fn accept(seat: &Seat, track: &[String]) -> Result<()> {
    for file in copied(seat, track) {
        if let Some(data) = store::read(&seat.config_dir().join(file))? {
            store::write_private(&snapshot_dir(seat).join(file), &data)?;
        }
    }
    Ok(())
}

/// Swap each tracked file back to its newest history entry (the current one goes to history, so running it again undoes it).
pub fn restore(seat: &Seat, track: &[String]) -> Result<Vec<String>> {
    if track.is_empty() {
        bail!("no files are tracked; set track = [\"settings.json\", ...] in the config");
    }
    let mut notes = Vec::new();
    let dir = history_dir(seat);
    let entries: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(rd) => rd
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<_>>()
            .with_context(|| format!("reading {}", dir.display()))?,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(no_history(seat));
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    for file in copied(seat, track) {
        let Some(newest) = entries
            .iter()
            .filter(|p| entry_of(p).as_ref() == Some(file))
            .max()
        else {
            continue;
        };
        let live = seat.config_dir().join(file);
        let old = fs::read(newest).with_context(|| format!("reading {}", newest.display()))?;
        if let Some(current) = store::read(&live)? {
            keep(seat, file, &current)?;
        }
        store::write(&live, &old)?;
        store::write_private(&snapshot_dir(seat).join(file), &old)?;
        fs::remove_file(newest)?;
        notes.push(format!("restored {file} of seat '{}'", seat.name));
    }
    if notes.is_empty() {
        return Err(no_history(seat));
    }
    Ok(notes)
}
