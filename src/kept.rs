//! Whose a record in the data folder is. A name isn't enough: a seat can be removed and another made under its name,
//! and several configs can use one data folder, each with a seat of the same name. So a record about a seat's files is
//! kept by its name and its folder, and one that a config made says which. Records of 0.21.1 and before have the seat's
//! name alone. That their content fits a seat doesn't prove whose they are, so they are left as they are and not used.

use crate::config::Seat;
use crate::{folders, paths};
use anyhow::{Context, Result};
use sha2::{Digest as _, Sha256};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What stands for a text in a name: long enough that no two texts have the same.
pub fn tag(text: &str) -> String {
    Sha256::digest(text)
        .iter()
        .take(16)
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

/// The seat's record in `dir`.
pub fn file(dir: &Path, seat: &Seat, ext: &str) -> PathBuf {
    dir.join(format!("{}{ext}", key(seat)))
}

/// The seat's record in `dir`, to write. One kept by the name alone gets its new name if `ours` finds that it names
/// this seat's file, not only that it fits.
pub fn take(
    dir: &Path,
    seat: &Seat,
    ext: &str,
    ours: impl FnOnce(&Path) -> Result<bool>,
) -> Result<PathBuf> {
    let new = file(dir, seat, ext);
    let old = dir.join(format!("{}{ext}", seat.name));
    let there = |p: &Path| {
        p.try_exists()
            .with_context(|| format!("looking at {}", p.display()))
    };
    if !there(&new)? && there(&old)? && ours(&old)? {
        match std::fs::rename(&old, &new) {
            // Another start was first.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            r => r.with_context(|| format!("renaming {}", old.display()))?,
        }
    }
    Ok(new)
}

/// Everything kept about the files in a seat's folder: folders, then files.
fn all(seat: &Seat) -> ([PathBuf; 2], [PathBuf; 3]) {
    let data = paths::data_dir();
    (
        ["snapshots", "history"].map(|d| file(&data.join(d), seat, "")),
        [
            data.join("sandbox"),
            data.join("compact"),
            crate::board::dir().join("wired"),
        ]
        .map(|d| file(&d, seat, ".json")),
    )
}

/// Whether anything is kept about the files in a seat's folder.
pub fn any(seat: &Seat) -> bool {
    let (dirs, files) = all(seat);
    dirs.iter()
        .chain(&files)
        .any(|p| !matches!(p.try_exists(), Ok(false)))
}

/// Delete what is kept about the files in a seat's folder, once the folder is gone or before it is made: what comes
/// under the same name in the same place is another seat.
pub fn forget(seat: &Seat) -> Result<()> {
    let gone = |r: std::io::Result<()>, at: &Path| match r {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("deleting {}", at.display()))
        }
        _ => Ok(()),
    };
    let (dirs, files) = all(seat);
    for at in dirs {
        gone(std::fs::remove_dir_all(&at), &at)?;
    }
    for at in files {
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
