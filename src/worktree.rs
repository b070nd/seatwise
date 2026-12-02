//! A git worktree of its own for a team task (`seat team work --worktree`), in `<repository>/.worktrees/<task>` on
//! the branch `seat/<task>`. A linked worktree belongs to whoever owns its main checkout ([`crate::folders`]), so the
//! guard treats it like the repository. seatwise never merges or removes one.

use crate::config::{Config, Enforcement, Owner, Seat};
use crate::error::{Code, UserError};
use crate::git::{self, Filters};
use crate::{folders, guard, paths};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

const HOLDER: &str = ".worktrees";

/// A task's worktree.
#[derive(Debug)]
pub struct Tree {
    pub path: PathBuf,
    /// Where the session works: the same place below the worktree as the task's folder below the repository.
    pub dir: PathBuf,
    pub branch: String,
    /// The commit the repository was on when the worktree was asked for.
    base: String,
}

impl Tree {
    /// Where the task's work is, for whoever merges it.
    pub fn report(&self) -> String {
        let range = format!("{}..HEAD", self.base);
        let commits = git::read(&self.path, &["rev-list", "--count", &range]);
        let dirty = git::read(
            &self.path,
            &["status", "--porcelain", "--ignore-submodules=dirty"],
        );
        let mut notes = Vec::new();
        match commits.as_deref() {
            Some("1") => notes.push("1 new commit".to_string()),
            Some(n) => notes.push(format!("{n} new commits")),
            None => {}
        }
        if dirty.is_some_and(|d| !d.is_empty()) {
            notes.push("uncommitted changes".to_string());
        }
        let notes = match notes.is_empty() {
            true => String::new(),
            false => format!(" ({})", notes.join(", ")),
        };
        format!(
            "branch {} in {}{notes}; merging it is up to you",
            self.branch,
            paths::contract(&self.path)
        )
    }
}

fn refused(message: String) -> anyhow::Error {
    UserError::new(message).code(Code::Refused).into()
}

/// What stops a worktree of the repository at `root` for `seat`: it holds the whole repository, and inside it the
/// folder guard sees the repository's owner, not the owners of folders configured below it.
fn check_owners(cfg: &Config, seat: &Seat, dir: &Path, root: &Path) -> Result<()> {
    let level = cfg.enforcement_of(seat);
    if level == Enforcement::Off {
        return Ok(());
    }
    let strict = level == Enforcement::Strict;
    if strict {
        for place in [dir, root] {
            if let Err(r) = guard::check_start(cfg, seat, place) {
                return Err(refused(r.message));
            }
        }
    }
    let top = folders::key(root);
    for f in &cfg.folders {
        let path = folders::normalize(&paths::expand(&f.path), &paths::home());
        let key = folders::key(&path);
        let ours = match f.owner() {
            Owner::Any => true,
            Owner::Seat(s) => s == seat.name,
            Owner::Nobody => false,
        };
        if ours || key.len() <= top.len() || !key.starts_with(&top) {
            continue;
        }
        let message = format!(
            "a worktree of {} would hold {}, which isn't seat '{}''s to read",
            paths::contract(root),
            paths::contract(&path),
            seat.name
        );
        if strict {
            return Err(refused(message));
        }
        crate::errln!("warning: {message}");
    }
    Ok(())
}

/// The worktree for task `id`, made from the repository `dir` is in, or the one an earlier run of the task left.
pub fn for_task(cfg: &Config, seat: &Seat, dir: &Path, id: &str) -> Result<Tree> {
    // The id comes from the task board, which every seat's session can write to.
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || !id.starts_with("t-") {
        bail!(UserError::new(format!("'{id}' is not a task id")));
    }
    let dir = folders::normalize(dir, &paths::home());
    let root = git::read(&dir, &["rev-parse", "--show-toplevel"])
        .with_context(|| format!("{} is not a git repository", paths::contract(&dir)))?;
    let root = folders::normalize(Path::new(&root), &dir);
    let base = git::read(&root, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .with_context(|| format!("{} has no commit yet", paths::contract(&root)))?;
    check_owners(cfg, seat, &dir, &root)?;
    let holder = root.join(HOLDER);
    let path = holder.join(id);
    let branch = format!("seat/{id}");
    for p in [&holder, &path] {
        if std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()) {
            bail!(refused(format!(
                "{} is not a plain folder",
                paths::contract(p)
            )));
        }
    }
    if path.exists() {
        let main = |p: &Path| folders::worktree_main(p).map(|m| folders::key_string(&m));
        let ours = main(&path) == main(&root).or_else(|| Some(folders::key_string(&root)))
            && git::read(&path, &["branch", "--show-current"]).as_deref() == Some(&branch);
        if !ours {
            bail!(UserError::new(format!(
                "{} exists and is not the task's worktree",
                paths::contract(&path)
            )));
        }
    } else {
        ignore_holder(&root)?;
        add(&root, &path, &branch, &base)?;
    }
    let below = dir.strip_prefix(&root).ok().map(|rest| path.join(rest));
    Ok(Tree {
        dir: below.filter(|d| d.is_dir()).unwrap_or_else(|| path.clone()),
        path,
        branch,
        base,
    })
}

/// Keep the worktrees out of the repository's status, without touching a tracked file.
fn ignore_holder(root: &Path) -> Result<()> {
    let Some(common) = git::read(root, &["rev-parse", "--git-common-dir"]) else {
        return Ok(());
    };
    let file = root.join(common).join("info/exclude");
    let line = format!("/{HOLDER}/");
    // Writing through a link a session left there would change a file somewhere else.
    for p in [file.parent(), Some(file.as_path())].into_iter().flatten() {
        if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()) {
            return Ok(());
        }
    }
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|l| l == line) {
        return Ok(());
    }
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&file, format!("{text}{gap}{line}\n"))
        .with_context(|| format!("writing {}", file.display()))
}

fn add(root: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    let full = format!("refs/heads/{branch}");
    // A branch an earlier worktree of the task left is picked up where it was.
    let kept = git::read(root, &["rev-parse", "--verify", "--quiet", &full]).is_some();
    let mut cmd = git::command(root, Filters::Repository);
    cmd.args(["worktree", "add"]);
    if kept {
        cmd.arg(path).arg(branch);
    } else {
        cmd.args(["-b", branch]).arg(path).arg(base);
    }
    let out = cmd.output().context("running git")?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!(UserError::new(format!(
            "git couldn't add the worktree: {}",
            said.trim().lines().last().unwrap_or("no reason given")
        )));
    }
    Ok(())
}
