//! A git worktree of its own for a team task (`seat team work --worktree`), in `<repository>/.worktrees/<task>` on
//! the branch `seat/<task>`. A linked worktree belongs to whoever owns its main checkout ([`crate::folders`]), so the
//! guard treats it like the repository. seatwise never merges or removes one.

use crate::config::{Config, Enforcement, Seat};
use crate::error::{UserError, refused};
use crate::{folders, git, guard, paths};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

const HOLDER: &str = ".worktrees";

/// A task's worktree.
#[derive(Debug)]
pub struct Tree {
    pub root: PathBuf,
    /// Where the session works: the same place below the worktree as the task's folder below the repository.
    pub workdir: PathBuf,
    pub branch: String,
    /// The branch was there before, from an earlier run of the task or made by someone else.
    pub resumed: bool,
    /// Where the branch left the repository's history.
    base: String,
    /// The repository it was made from, and that one's git directory.
    repo: PathBuf,
    common: PathBuf,
}

impl Tree {
    pub(crate) fn full_branch(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    /// git held to this worktree as it is now, which must be one of the repository's own.
    pub(crate) fn pinned(&self) -> Result<git::Pinned, String> {
        let git_dir = git::read(&self.root, &["rev-parse", "--absolute-git-dir"])
            .map(|d| folders::normalize(Path::new(&d), &self.root))
            .ok_or("the worktree has no git directory")?;
        let held = self.common.join("worktrees");
        if git_dir.parent().map(folders::key) != Some(folders::key(&held)) {
            return Err("the folder is not a worktree of the repository".into());
        }
        Ok(git::Pinned {
            work_tree: self.root.clone(),
            git_dir,
            common: self.common.clone(),
        })
    }

    /// What stopped the worktree from being made would still stop it now.
    pub(crate) fn check_owners(&self, cfg: &Config, seat: &Seat) -> Result<()> {
        check_owners(cfg, seat, &self.repo, &self.repo, &self.common)
    }

    /// Where the task's work is, for whoever merges it.
    pub fn report(&self) -> String {
        let range = format!("{}..HEAD", self.base);
        let commits = git::read(&self.root, &["rev-list", "--count", &range]);
        let mut notes = Vec::new();
        match commits.as_deref() {
            Some("0") => notes.push("no new commits".to_string()),
            Some("1") => notes.push("1 new commit".to_string()),
            Some(n) => notes.push(format!("{n} new commits")),
            None => {}
        }
        if git::changes(&self.root).is_some_and(|d| !d.is_empty()) {
            notes.push("uncommitted changes".to_string());
        }
        let notes = match notes.is_empty() {
            true => String::new(),
            false => format!(" ({})", notes.join(", ")),
        };
        format!(
            "branch {} in {}{notes}; merging it is up to you",
            self.branch,
            paths::contract(&self.root)
        )
    }
}

/// What stops a worktree of the repository at `root`, whose git directory belongs to the checkout `store`, for `seat`:
/// it holds the whole repository, and inside it the folder guard sees the repository's owner, not the owners of folders
/// configured below it.
fn check_owners(cfg: &Config, seat: &Seat, dir: &Path, root: &Path, common: &Path) -> Result<()> {
    let level = cfg.enforcement_of(seat);
    if level == Enforcement::Off {
        return Ok(());
    }
    let strict = level == Enforcement::Strict;
    // The checkout the git directory belongs to.
    let store = match common.file_name() {
        Some(n) if n == ".git" => common.parent().unwrap_or(common),
        _ => common,
    };
    if strict {
        for place in [dir, root, store] {
            if let Err(r) = guard::check_start(cfg, seat, place) {
                return Err(refused(r.message));
            }
        }
    }
    for place in stores(&folders::normalize(common, root))? {
        if let Err(r) = guard::check_access(cfg, seat, &place) {
            if strict {
                return Err(refused(r.message));
            }
            crate::errln!("warning: {}", r.message);
        }
    }
    // A linked worktree holds what its main checkout does, so folders below either count.
    let tops = [root, store].map(|p| folders::key(&folders::normalize(p, root)));
    for f in &cfg.folders {
        let path = folders::normalize(&paths::expand(&f.path), &paths::home());
        let key = folders::key(&path);
        let below = tops
            .iter()
            .any(|top| key.len() > top.len() && key.starts_with(top));
        if !below || guard::check_access(cfg, seat, &path).is_ok() {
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

/// How much of a git directory is looked through for links before giving up.
const MOST: usize = 500_000;

/// Not there, or a file where a folder was looked for: nothing can lie in it.
fn absent(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// What it leads to isn't known, so whose repository this is isn't either.
fn unread(path: &Path) -> anyhow::Error {
    refused(format!(
        "{} can't be read, so where the repository keeps its data isn't known",
        paths::contract(path)
    ))
}

/// Where git can be reading and writing besides the git directory `common` itself: what the links in it point at, and
/// the object stores it borrows from, as far as those lead.
fn stores(common: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![common.to_path_buf()];
    let mut looked = 0;
    // Borrowing is written down in the object store, which is this one unless a link says otherwise.
    let mut objects = vec![common.join("objects")];
    while let Some(dir) = todo.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if absent(&e) => continue,
            Err(_) => return Err(unread(&dir)),
        };
        for entry in entries {
            let entry = entry.map_err(|_| unread(&dir))?;
            looked += 1;
            if looked > MOST {
                bail!(refused(format!(
                    "{} has too much in it to look through",
                    paths::contract(common)
                )));
            }
            let kind = entry.file_type().map_err(|_| unread(&entry.path()))?;
            if kind.is_symlink() {
                let target = folders::normalize(&entry.path(), &dir);
                found.push(target.clone());
                todo.push(target);
            } else if kind.is_dir() {
                todo.push(entry.path());
            }
        }
    }
    let mut read = std::collections::HashSet::new();
    while let Some(store) = objects.pop() {
        let store = folders::normalize(&store, common);
        if !read.insert(store.clone()) {
            continue;
        }
        let list = match std::fs::read(store.join("info/alternates")) {
            Ok(l) => l,
            Err(e) if absent(&e) => continue,
            Err(_) => return Err(unread(&store.join("info/alternates"))),
        };
        for line in list.split(|b| *b == b'\n') {
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            let Some(line) = std::str::from_utf8(line)
                .ok()
                .filter(|l| !l.starts_with('"'))
            else {
                bail!(refused(format!(
                    "{} borrows objects from a place that can't be read for certain",
                    paths::contract(common)
                )));
            };
            let other = folders::normalize(Path::new(line), &store);
            found.push(other.clone());
            objects.push(other);
        }
    }
    Ok(found)
}

/// Whether `path` is `top` or lies below it, links followed.
fn within(path: &Path, top: &Path) -> bool {
    let key = |p: &Path| folders::key(&folders::normalize(p, top));
    key(path).starts_with(&key(top))
}

/// The worktree for task `id`, made from the repository `dir` is in, or the one an earlier run of the task left.
pub fn for_task(cfg: &Config, seat: &Seat, dir: &Path, id: &str) -> Result<Tree> {
    // The id comes from the task board, which every seat's session can write to.
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || !id.starts_with("t-") {
        bail!(UserError::new(format!("'{id}' is not a task id")));
    }
    let dir = folders::normalize(dir, &paths::home());
    // Says why git can't be run here, where reading from it would only come back empty.
    git::command(&dir)?;
    let repo = git::read(&dir, &["rev-parse", "--show-toplevel"])
        .with_context(|| format!("{} is not a git repository", paths::contract(&dir)))?;
    let repo = folders::normalize(Path::new(&repo), &dir);
    // A repository's config can say its files are anywhere.
    if !within(&dir, &repo) {
        bail!(refused(format!(
            "{} lies outside the repository git names for it ({})",
            paths::contract(&dir),
            paths::contract(&repo)
        )));
    }
    if git::conditional_includes(&repo)? {
        bail!(refused(format!(
            "the git config of {} has includeIf entries, which can't be checked before the worktree exists",
            paths::contract(&repo)
        )));
    }
    let head = git::read(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .with_context(|| format!("{} has no commit yet", paths::contract(&repo)))?;
    // A `.git` file can say the repository is anywhere: whoever owns it there has a say too.
    let common = git::read(&repo, &["rev-parse", "--git-common-dir"])
        .with_context(|| format!("{} has no git directory", paths::contract(&repo)))?;
    let common = folders::normalize(Path::new(&common), &repo);
    check_owners(cfg, seat, &dir, &repo, &common)?;
    let holder = repo.join(HOLDER);
    let root = holder.join(id);
    let branch = format!("seat/{id}");
    for p in [&holder, &root] {
        if std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()) {
            bail!(refused(format!(
                "{} is not a plain folder",
                paths::contract(p)
            )));
        }
    }
    let full = format!("refs/heads/{branch}");
    let resumed = git::read(&repo, &["rev-parse", "--verify", "--quiet", &full]).is_some();
    if root.exists() {
        // git's own answer: the repository's directory can lie anywhere, as with a submodule.
        let linked = root.join(".git").is_file()
            && git::read(&root, &["rev-parse", "--absolute-git-dir"]).is_some_and(|own| {
                let own = folders::normalize(Path::new(&own), &root);
                own.parent().map(folders::key_string)
                    == Some(folders::key_string(&common.join("worktrees")))
            });
        if !linked || git::read(&root, &["branch", "--show-current"]).as_deref() != Some(&branch) {
            bail!(UserError::new(format!(
                "{} exists and is not the task's worktree",
                paths::contract(&root)
            )));
        }
    } else {
        ignore_holder(&common)?;
        add(&repo, &root, &branch, resumed.then_some(&full), &head)?;
    }
    let base = git::read(&repo, &["merge-base", &head, &full]).unwrap_or(head);
    let below = dir.strip_prefix(&repo).ok().map(|rest| root.join(rest));
    Ok(Tree {
        // A link in the checkout must not take the session somewhere else.
        workdir: below
            .filter(|d| d.is_dir() && within(d, &root))
            .unwrap_or_else(|| root.clone()),
        root,
        branch,
        resumed,
        base,
        repo,
        common,
    })
}

/// Keep the worktrees out of the repository's status, without touching a tracked file.
fn ignore_holder(common: &Path) -> Result<()> {
    let file = common.join("info/exclude");
    let line = format!("/{HOLDER}/");
    // Writing through a link a session left there would change a file somewhere else.
    for p in [file.parent(), Some(file.as_path())].into_iter().flatten() {
        if crate::paths::is_link(p) {
            return Ok(());
        }
    }
    // Bytes: the file need not be UTF-8, and its lines must all stay.
    let mut text = match std::fs::read(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    if text.split(|b| *b == b'\n').any(|l| l == line.as_bytes()) {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend_from_slice(line.as_bytes());
    text.push(b'\n');
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::store::write(&file, text)
}

/// Check the task's branch out at `path`: `kept` when it is there already, else made from `head`.
fn add(repo: &Path, path: &Path, branch: &str, kept: Option<&String>, head: &str) -> Result<()> {
    if kept.is_some() {
        // Forget the registration a deleted worktree left; fails, harmlessly, when there is none.
        let _ = git::command(repo)?
            .args(["worktree", "remove"])
            .arg(path)
            .output();
    }
    let mut cmd = git::command(repo)?;
    cmd.args(["worktree", "add"]);
    if kept.is_some() {
        cmd.arg(path).arg(branch);
    } else {
        cmd.args(["-b", branch]).arg(path).arg(head);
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
