//! A `claude` command on PATH that runs `seat run auto`, so tools that start `claude` themselves (IDE terminals,
//! JetBrains, scripts) get the seat that owns the folder too. It lives in its own folder, which the launcher
//! skips when it looks for the real `claude`.

use crate::paths;
use crate::quote;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// The folder that holds the shim (`<data dir>/bin`).
pub fn dir() -> PathBuf {
    paths::data_dir().join("bin")
}

pub fn file() -> PathBuf {
    dir().join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    })
}

pub fn script(exe: &Path) -> String {
    let exe = exe.display().to_string();
    if cfg!(windows) {
        format!(
            "@echo off\r\nrem seatwise shim: picks the seat that owns the current folder\r\n{} run auto %*\r\n",
            quote::cmd_script(&exe)
        )
    } else {
        format!(
            "#!/bin/sh\n# seatwise shim: picks the seat that owns the current folder\nexec {} run auto \"$@\"\n",
            quote::sh(&exe)
        )
    }
}

/// What is in the shim's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shim {
    None,
    Ours,
    /// Somebody's own, or it can't be read.
    Other,
}

pub fn there() -> Shim {
    let f = file();
    match f.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Shim::None,
        Ok(m) if m.is_file() && std::fs::read_to_string(&f).is_ok_and(|t| is_ours(&t)) => {
            Shim::Ours
        }
        _ => Shim::Other,
    }
}

/// Whether it reads as [`script`] writes it, for a `seat` anywhere.
pub fn is_ours(text: &str) -> bool {
    program(text).is_some_and(|p| crate::claude::is_seatwise(&p))
}

/// The one program a text in the form of [`script`] runs.
fn program(text: &str) -> Option<String> {
    let (start, end) = parts()?;
    let quoted = text
        .strip_prefix(start.as_str())?
        .strip_suffix(end.as_str())?;
    if quoted.contains('\n') {
        return None;
    }
    if cfg!(windows) {
        return (!quoted.contains('"')).then(|| quoted.into());
    }
    match quote::split_program(&format!("'{quoted}'"), "")? {
        (program, "") => Some(program),
        _ => None,
    }
}

/// Whether it is the start of one, cut off at the latest in the line with the program.
pub fn is_start(text: &str) -> bool {
    parts().is_some_and(|(start, _)| {
        start.starts_with(text) || text.strip_prefix(&start).is_some_and(|t| !t.contains('\n'))
    })
}

/// What [`script`] writes before and after the program.
fn parts() -> Option<(String, String)> {
    let any = script(Path::new("?"));
    let (start, end) = any.split_once('?')?;
    Some((start.into(), end.into()))
}

/// Nothing of somebody else's is written over or removed.
fn refuse_other() -> Result<()> {
    anyhow::ensure!(
        there() != Shim::Other,
        "{} isn't known to be seatwise's shim, so it stays. If you don't need it, delete or move it yourself, then \
         do this again",
        file().display()
    );
    Ok(())
}

pub fn install(exe: &Path) -> Result<PathBuf> {
    refuse_other()?;
    let f = file();
    std::fs::create_dir_all(dir())?;
    crate::store::write(&f, script(exe))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(f)
}

pub fn uninstall() -> Result<bool> {
    refuse_other()?;
    match std::fs::remove_file(file()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whether a fresh login shell finds the shim first: what a new terminal (or a tool starting one) would get.
/// `None` when that can't be told (Windows, no `$SHELL`, the shell didn't answer in time).
pub fn first_in_login_shell() -> Option<bool> {
    if cfg!(windows) {
        return None;
    }
    let shell = std::env::var_os("SHELL")?;
    let mut child = std::process::Command::new(shell)
        .args(["-lic", "printf '%s' \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait().ok()? {
            Some(_) => break,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                return None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    // The last line: an interactive shell may print a banner first.
    Some(first_in(std::ffi::OsStr::new(out.lines().last()?.trim())))
}

/// Whether the shim folder comes before every other folder with a `claude` on PATH.
pub fn first_on_path() -> bool {
    first_in(&std::env::var_os("PATH").unwrap_or_default())
}

fn first_in(path: &std::ffi::OsStr) -> bool {
    let shim = crate::folders::key_string(&dir());
    for d in std::env::split_paths(path) {
        if crate::folders::key_string(&d) == shim {
            return true;
        }
        if ["claude", "claude.exe", "claude.cmd"]
            .iter()
            .any(|n| d.join(n).is_file())
        {
            return false;
        }
    }
    false
}
