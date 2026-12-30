//! Claude Duet, the separate Mac app (`Claude Duet.app`): whether it is installed and open. It updates itself and
//! keeps its own data, so seatwise only looks at the app bundle and the process list, and never touches either.

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

const BUNDLE: &str = "Claude Duet.app";

/// The installed apps: in `/Applications`, or for someone who isn't an administrator in the home folder or its
/// `Applications`. With `SEATWISE_DESKTOP_PS` set (the tests) only the home folder is looked at.
pub fn apps() -> Vec<PathBuf> {
    let home = crate::paths::home();
    let shared = (cfg!(target_os = "macos") && std::env::var_os("SEATWISE_DESKTOP_PS").is_none())
        .then(|| PathBuf::from("/Applications"));
    shared
        .into_iter()
        .chain([home.join("Applications"), home])
        .map(|dir| dir.join(BUNDLE))
        .filter(|p| p.is_dir())
        .collect()
}

/// Whether the app at `app` is open. A process list that can't be read is an error, not a no.
pub fn open(app: &Path) -> Result<bool> {
    let program = format!("{}/Contents/MacOS/", app.display());
    if let Some(file) = std::env::var_os("SEATWISE_DESKTOP_PS") {
        let list = crate::store::read_text(Path::new(&file))?.unwrap_or_default();
        return Ok(list
            .lines()
            .filter_map(|l| l.split('\t').nth(2))
            .any(|c| c.starts_with(&program)));
    }
    let out = std::process::Command::new("/bin/ps")
        .args(["-axww", "-o", "command="])
        .output()?;
    if !out.status.success() {
        bail!("/bin/ps failed ({})", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|c| c.trim_start().starts_with(&program)))
}
