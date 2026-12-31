//! Whose a record in the data folder is. A name isn't enough: a seat can be removed and another made under its name,
//! and several configs can use one data folder, each with a seat of the same name. So a record about a seat's files is
//! kept by its name and its folder, and one that a config made says which.

use crate::config::Seat;
use crate::{folders, paths};
use anyhow::{Context, Result};
use sha2::{Digest as _, Sha256};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Eight characters that stand for a text in a file name.
pub fn tag(text: &str) -> String {
    Sha256::digest(text)
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What a seat's records are called: its name and its folder. No seat name has an `@`.
pub fn key(seat: &Seat) -> String {
    let folder = folders::key_string(&seat.config_dir());
    format!("{}@{}", seat.name, tag(&folder))
}

/// The seat's name in a [`key`], or in what records were called before (the name alone).
pub fn name_of(key: &str) -> &str {
    key.split_once('@').map_or(key, |(name, _)| name)
}

/// Where a seat's record in `dir` is and, if it isn't there, the one kept by the name alone up to 0.21.1.
fn places(dir: &Path, seat: &Seat, ext: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{}{ext}", key(seat))),
        dir.join(format!("{}{ext}", seat.name)),
    )
}

/// The seat's record in `dir`, to read. One kept by the name alone counts only if `ours` finds that it is about this
/// seat's files. Changes nothing.
pub fn find(
    dir: &Path,
    seat: &Seat,
    ext: &str,
    ours: impl FnOnce(&Path) -> Result<bool>,
) -> Result<PathBuf> {
    let (new, old) = places(dir, seat, ext);
    let there = |p: &Path| {
        p.try_exists()
            .with_context(|| format!("looking at {}", p.display()))
    };
    if !there(&new)? && there(&old)? && ours(&old)? {
        return Ok(old);
    }
    Ok(new)
}

/// [`find`], to write: a record kept by the name alone that is this seat's gets the new name.
pub fn take(
    dir: &Path,
    seat: &Seat,
    ext: &str,
    ours: impl FnOnce(&Path) -> Result<bool>,
) -> Result<PathBuf> {
    let new = places(dir, seat, ext).0;
    let at = find(dir, seat, ext, ours)?;
    if at != new {
        match std::fs::rename(&at, &new) {
            // Another start was first.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            r => r.with_context(|| format!("renaming {}", at.display()))?,
        }
    }
    Ok(new)
}

/// Delete what is kept about the files in a seat's folder, once the folder is gone or before it is made: what comes
/// under the same name in the same place is another seat.
pub fn forget(seat: &Seat) -> Result<()> {
    let data = paths::data_dir();
    let key = key(seat);
    let gone = |r: std::io::Result<()>, at: &Path| match r {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("deleting {}", at.display()))
        }
        _ => Ok(()),
    };
    for dir in ["snapshots", "history"] {
        let at = data.join(dir).join(&key);
        gone(std::fs::remove_dir_all(&at), &at)?;
    }
    for dir in [
        data.join("sandbox"),
        data.join("compact"),
        crate::board::dir().join("wired"),
    ] {
        let at = dir.join(format!("{key}.json"));
        gone(std::fs::remove_file(&at), &at)?;
    }
    Ok(())
}

/// The config in use, as records name it.
pub fn this_config() -> String {
    folders::normalize(&paths::config_file(), &paths::home())
        .display()
        .to_string()
}

/// A config named in a record, against the one in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Config {
    This,
    Another,
    /// It isn't where it was: moved, deleted, or on a drive that isn't there.
    Gone,
}

pub fn config(named: &str) -> Config {
    let at = Path::new(named);
    if folders::key_string(at) == folders::key_string(&paths::config_file()) {
        Config::This
    } else if matches!(at.try_exists(), Ok(true)) {
        Config::Another
    } else {
        Config::Gone
    }
}
