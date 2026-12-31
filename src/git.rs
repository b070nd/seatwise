//! git as seatwise runs it itself, outside any session's sandbox: no hook, content filter, fsmonitor or transport
//! runs. A session can write to its repository and its config, so nothing they name is to be trusted.

use crate::error::{Code, UserError};
use crate::paths;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// git in `dir`, with the programs a config can name switched off. Filters of the person's own, such as Git LFS, are
/// off too: they read the repository's settings, which can name programs of their own. Fails when it can't be told for
/// certain what to switch off.
pub fn command(dir: &Path) -> Result<Command> {
    command_reaching(dir, &[])
}

/// [`command`] for one that also runs git inside the checkouts `also`, which can have config of their own.
pub fn command_reaching(dir: &Path, also: &[&Path]) -> Result<Command> {
    switched_off(dir, also, None)
}

/// A linked worktree held to what it was found to be. git then takes neither its `.git` file nor a setting in the
/// repository's config for where the files, the index or the repository are.
#[derive(Debug, Clone)]
pub struct Pinned {
    pub work_tree: PathBuf,
    pub git_dir: PathBuf,
    pub common: PathBuf,
}

impl Pinned {
    /// [`command`] in the pinned worktree.
    pub fn command(&self) -> Result<Command> {
        switched_off(&self.work_tree, &[], Some(self))
    }

    /// [`conditional_includes`] for the pinned worktree.
    pub fn conditional_includes(&self) -> Result<bool> {
        includes(&self.work_tree, Some(self))
    }
}

fn switched_off(dir: &Path, also: &[&Path], pin: Option<&Pinned>) -> Result<Command> {
    let mut cmd = bare_pinned(dir, pin)?;
    // Passed in the environment: a name can hold anything, an `=` included.
    let mut n = 0;
    let mut set = |cmd: &mut Command, key: String, value: &str| {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), key)
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
        n += 1;
        cmd.env("GIT_CONFIG_COUNT", n.to_string());
    };
    cmd.env("GIT_CONFIG_COUNT", "0");
    let mut found = Vec::new();
    for place in std::iter::once(&dir).chain(also) {
        found.extend(keys(place, &["filter", "hook"], pin)?);
    }
    for (_, key) in found {
        let Some((section, (name, _))) = key
            .split_once('.')
            .and_then(|(s, rest)| Some((s, rest.rsplit_once('.')?)))
        else {
            continue;
        };
        if section == "filter" {
            for (k, v) in [
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ] {
                set(&mut cmd, format!("filter.{name}.{k}"), v);
            }
        } else {
            set(&mut cmd, format!("hook.{name}.enabled"), "false");
        }
    }
    Ok(cmd)
}

/// What a command printed, or None when it failed.
pub fn read(dir: &Path, args: &[&str]) -> Option<String> {
    let out = command(dir).ok()?.args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The uncommitted changes in the checkout at `dir`, one per line.
pub fn changes(dir: &Path) -> Option<String> {
    // A submodule's own tree isn't looked into: git would run the programs its config names.
    // Untracked files count even where the git config says not to show them.
    read(
        dir,
        &[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
    )
}

/// Whether the repository's own config applies other files on a condition, such as the branch or the worktree. What
/// those hold can't be seen from outside the place they apply in.
pub fn conditional_includes(dir: &Path) -> Result<bool> {
    includes(dir, None)
}

fn includes(dir: &Path, pin: Option<&Pinned>) -> Result<bool> {
    Ok(keys(dir, &["includeif"], pin)?
        .iter()
        .any(|(scope, _)| matches!(scope.as_str(), "local" | "worktree")))
}

/// The configured keys of the `sections`, each with its scope.
fn keys(dir: &Path, sections: &[&str], pin: Option<&Pinned>) -> Result<Vec<(String, String)>> {
    // Everything is listed and picked out here: git's own pattern matching passes over a name that isn't text.
    let out = bare_pinned(dir, pin)?
        .args(["config", "--null", "--show-scope", "--name-only", "--list"])
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(UserError::new(format!(
            "git couldn't list the config that applies in {}",
            paths::contract(dir)
        )));
    }
    let mut fields = out.stdout.split(|b| *b == 0);
    let mut found = Vec::new();
    while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
        let section = key.split(|b| *b == b'.').next().unwrap_or_default();
        if !sections.iter().any(|s| s.as_bytes() == section) {
            continue;
        }
        // A name read loosely would be switched off under another name than its own.
        let Ok(key) = std::str::from_utf8(key) else {
            bail!(
                UserError::new(format!(
                    "the git config that applies in {} has a name that is not UTF-8",
                    paths::contract(dir)
                ))
                .code(Code::Refused)
            );
        };
        found.push((String::from_utf8_lossy(scope).into_owned(), key.to_string()));
    }
    Ok(found)
}

fn bare_pinned(dir: &Path, pin: Option<&Pinned>) -> Result<Command> {
    let mut cmd = bare(dir)?;
    if let Some(p) = pin {
        cmd.env("GIT_DIR", &p.git_dir)
            .env("GIT_COMMON_DIR", &p.common)
            .env("GIT_WORK_TREE", &p.work_tree)
            // Objects are what they are, whatever a replace ref says.
            .env("GIT_NO_REPLACE_OBJECTS", "1");
    }
    Ok(cmd)
}

fn bare(dir: &Path) -> Result<Command> {
    // A place no hook can be found in. Windows has no `/dev/null`, and a relative name would be looked for in the
    // repository; below a file, such as this program, there is nothing.
    let none = if cfg!(windows) {
        std::env::current_exe().context("finding seatwise's own path")?
    } else {
        "/dev/null".into()
    };
    let mut hooks = std::ffi::OsString::from("core.hooksPath=");
    hooks.push(none);
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["--no-optional-locks", "--no-pager"])
        .args(["-c", "core.fsmonitor=false", "-c"])
        .arg(hooks)
        .args([
            "-c",
            "log.showSignature=false",
            "-c",
            "submodule.recurse=false",
        ])
        // No transport at all, not even to fetch an object a partial clone lacks.
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(std::process::Stdio::null());
    // What makes git look at another repository than the one `dir` is in (`git rev-parse --local-env-vars`).
    for var in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        cmd.env_remove(var);
    }
    Ok(cmd)
}
