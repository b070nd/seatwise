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

/// Whether `file` holds a login, in any spelling some file system takes for it.
fn is_login(file: &str) -> bool {
    let file = file.trim_end_matches(['.', ' ']);
    LOGINS.iter().any(|l| l.eq_ignore_ascii_case(file))
}

fn copied(track: &[String]) -> impl Iterator<Item = &String> {
    track.iter().filter(|f| !is_login(f))
}

fn snapshot_dir(seat: &Seat) -> PathBuf {
    paths::data_dir().join("snapshots").join(kept::key(seat))
}

fn history_dir(seat: &Seat) -> PathBuf {
    paths::data_dir().join("history").join(kept::key(seat))
}

/// Take over the copies kept by the seat's name alone (0.21.1 and before), if they are of this seat's files: one of
/// them has to read as the file does now. Others stay where they are and are never restored.
fn take_over(seat: &Seat, track: &[String]) -> Result<()> {
    let ours = |old: &Path| -> Result<bool> {
        for file in copied(track) {
            let live = store::read(&seat.config_dir().join(file))?;
            if live.is_some() && live == store::read(&old.join(file))? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let (snapshots, history) = (
        paths::data_dir().join("snapshots"),
        paths::data_dir().join("history"),
    );
    if snapshot_dir(seat).try_exists()? || !ours(&snapshots.join(&seat.name))? {
        return Ok(());
    }
    // The history first: stopped in between, the snapshots still say whose it is.
    kept::take(&history, seat, "", |_| Ok(true))?;
    kept::take(&snapshots, seat, "", |_| Ok(true))?;
    Ok(())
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
    take_over(seat, track)?;
    for file in track.iter().filter(|f| is_login(f)) {
        notes.push(format!(
            "{file} holds a login, so it isn't snapshotted: take it out of `track` (copies an earlier seatwise made \
             may be in {} and {})",
            paths::contract(&paths::data_dir().join("snapshots")),
            paths::contract(&paths::data_dir().join("history"))
        ));
    }
    for file in copied(track) {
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
    for file in copied(track) {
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
    take_over(seat, track)?;
    let mut notes = Vec::new();
    let dir = history_dir(seat);
    let entries: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(rd) => rd
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<_>>()
            .with_context(|| format!("reading {}", dir.display()))?,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            bail!("no history for seat '{}' yet", seat.name)
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    for file in copied(track) {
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
        bail!("no history for seat '{}' yet", seat.name);
    }
    Ok(notes)
}
