//! `seat team work --worktree --commit`: seatwise commits what a task's session left on the task's branch. The session
//! had the whole run to change the worktree and the repository's own settings, so nothing in them is taken at its
//! word: what is read before the session started is what counts, git is pinned to it, and anything in doubt leaves the
//! work uncommitted.

use crate::config::{Config, Seat};
use crate::worktree::Tree;
use crate::{folders, git, paths};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How many files a result names.
const NAMED: usize = 200;

/// What was known of a task's worktree before its session started.
pub struct Before {
    at: git::Pinned,
    /// The branch's commit then.
    start: String,
    author: Identity,
    committer: Identity,
}

struct Identity {
    name: String,
    email: String,
}

/// Read what a later commit goes by. Err: why there can be none.
pub fn before(tree: &Tree) -> Result<Before, String> {
    let at = tree.pinned()?;
    let start = said(&at, &["rev-parse", "--verify", &tree.full_branch()])?;
    Ok(Before {
        author: identity(&at, "GIT_AUTHOR_IDENT")?,
        committer: identity(&at, "GIT_COMMITTER_IDENT")?,
        start,
        at,
    })
}

/// Who git says is committing: the person's own settings, never a guess from the machine's names.
fn identity(at: &git::Pinned, which: &str) -> Result<Identity, String> {
    let line = said(at, &["-c", "user.useConfigOnly=true", "var", which])
        .map_err(|_| "git has no identity (set user.name and user.email)".to_string())?;
    line.rsplit_once('>')
        .and_then(|(who, _)| who.split_once(" <"))
        .map(|(name, email)| Identity {
            name: name.into(),
            email: email.into(),
        })
        .ok_or_else(|| "git's identity can't be read".into())
}

impl Before {
    /// Commit what the session left, and say which files. Err: why the work was left uncommitted.
    pub fn commit(
        &self,
        cfg: &Config,
        seat: &Seat,
        tree: &Tree,
        message: &str,
    ) -> Result<String, String> {
        let at = &self.at;
        still_there(tree, at)?;
        no_links(at, &tree.full_branch())?;
        tree.check_owners(cfg, seat).map_err(|e| format!("{e:#}"))?;
        if at.conditional_includes().map_err(|e| format!("{e:#}"))? {
            return Err("the repository's git config has includeIf entries now".into());
        }
        let branch = tree.full_branch();
        // A branch that points at a branch would take the commit there.
        if said(at, &["symbolic-ref", "--quiet", &branch]).is_ok() {
            return Err("the task's branch was made a pointer to another".into());
        }
        if said(at, &["symbolic-ref", "--quiet", "HEAD"])
            .ok()
            .as_deref()
            != Some(&branch)
        {
            return Err("another branch is checked out".into());
        }
        let under_way = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
        ];
        if under_way
            .iter()
            .any(|n| fs::symlink_metadata(at.git_dir.join(n)).is_ok())
            || !bytes(at, None, &["ls-files", "-z", "--unmerged"])?.is_empty()
        {
            return Err("a merge, rebase, cherry-pick, revert or bisect is under way".into());
        }
        let head = said(at, &["rev-parse", "--verify", &branch])?;
        if said(at, &["merge-base", "--is-ancestor", &self.start, &head]).is_err() {
            return Err("the branch's history was rewritten during the session".into());
        }

        // git's own lock on the index, held until the new one is in place.
        let lock = Lock::take(&at.git_dir)?;
        // Staged in a copy outside the repository, so that nothing changes unless everything is in order.
        let scratch = Scratch::new()?;
        let index = scratch.0.join("index");
        match copy_index(&at.git_dir.join("index"), &index) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("copying the index: {e}")),
        }
        let index = Some(index.as_path());
        nothing_hidden(at, index)?;
        let others = bytes(
            at,
            index,
            &["ls-files", "-z", "--others", "--exclude-standard"],
        )?;
        if let Some(p) = fields(&others).find(|p| p.ends_with(b"/")) {
            return Err(format!("a nested repository was added ({})", shown(p)));
        }
        submodules_untouched(at, index)?;
        bytes(at, index, &["add", "--all"])?;
        let raw = bytes(
            at,
            index,
            &[
                "diff-index",
                "--cached",
                "--raw",
                "-z",
                "--no-renames",
                "--ignore-submodules=dirty",
                &head,
            ],
        )?;
        let mut changed = Vec::new();
        let mut parts = fields(&raw);
        while let (Some(meta), Some(path)) = (parts.next(), parts.next()) {
            let meta: Vec<&[u8]> = meta.split(|b| *b == b' ').collect();
            if meta.get(1) == Some(&&b"160000"[..]) {
                return Err(format!("a nested repository was added ({})", shown(path)));
            }
            let kind = meta.get(4).and_then(|s| s.first()).copied();
            changed.push((path.to_vec(), kind));
        }
        if changed.is_empty() {
            return Ok("seatwise: nothing to commit".into());
        }
        unfiltered(at, index, &changed)?;
        let tree_id = said_with(at, index, &["write-tree"])?;
        let made = {
            let mut cmd = command(at, index)?;
            cmd.args([
                "commit-tree",
                "--no-gpg-sign",
                &tree_id,
                "-p",
                &head,
                "-m",
                message,
            ])
            .env("GIT_AUTHOR_NAME", &self.author.name)
            .env("GIT_AUTHOR_EMAIL", &self.author.email)
            .env("GIT_COMMITTER_NAME", &self.committer.name)
            .env("GIT_COMMITTER_EMAIL", &self.committer.email);
            text(run(cmd, "commit-tree")?)
        };
        // Moves the branch only if it is still where it was read, and never through a pointer.
        bytes(
            at,
            None,
            &[
                "update-ref",
                "--no-deref",
                "-m",
                "seat team work --commit",
                &branch,
                &made,
                &head,
            ],
        )?;
        let mut note = listed(&changed);
        let staged = scratch.0.join("index");
        if let Err(e) = lock.replace(&staged) {
            note.push_str(&format!(
                "; the worktree's index couldn't be updated ({e}), run `git reset` there"
            ));
        }
        Ok(note)
    }
}

/// The worktree's folder and its link to the repository are what they were.
fn still_there(tree: &Tree, at: &git::Pinned) -> Result<(), String> {
    let gone = || "the folder is no longer the task's worktree".to_string();
    let plain_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let link = at.work_tree.join(".git");
    if !at.work_tree.parent().is_some_and(plain_dir)
        || !plain_dir(&at.work_tree)
        || !plain_dir(&at.git_dir)
        || !fs::symlink_metadata(&link).is_ok_and(|m| m.is_file())
    {
        return Err(gone());
    }
    let same = |a: &Path, b: &Path| folders::key(a) == folders::key(b);
    let points = |file: &Path, prefix: &str, from: &Path| {
        let text = fs::read_to_string(file).ok()?;
        let to = text.strip_prefix(prefix)?.trim_end_matches(['\r', '\n']);
        Some(folders::normalize(Path::new(to), from))
    };
    let dir = points(&link, "gitdir: ", &tree.root).ok_or_else(gone)?;
    let common = points(&at.git_dir.join("commondir"), "", &at.git_dir).ok_or_else(gone)?;
    let back = points(&at.git_dir.join("gitdir"), "", &at.git_dir).ok_or_else(gone)?;
    if !same(&dir, &at.git_dir) || !same(&common, &at.common) || !same(&back, &link) {
        return Err(gone());
    }
    Ok(())
}

/// git appends to a log and writes objects wherever a link in their place leads, outside the sandbox the session was
/// in, so none of what the commit writes to may be one.
fn no_links(at: &git::Pinned, branch: &str) -> Result<(), String> {
    let mut places = Vec::new();
    for top in [at.common.clone(), at.common.join("logs")] {
        let mut place = top;
        for part in branch.split('/') {
            place.push(part);
            places.push(place.clone());
        }
    }
    places.push(at.common.join("logs"));
    places.push(at.git_dir.join("logs"));
    places.push(at.git_dir.join("logs/HEAD"));
    let objects = at.common.join("objects");
    places.extend(["pack", "info"].map(|d| objects.join(d)));
    places.extend((0..=255u8).map(|n| objects.join(format!("{n:02x}"))));
    places.push(objects);
    for place in places {
        let Ok(found) = fs::symlink_metadata(&place) else {
            continue;
        };
        #[cfg(unix)]
        let shared = std::os::unix::fs::MetadataExt::nlink(&found) > 1;
        #[cfg(not(unix))]
        let shared = false;
        if paths::is_link(&place) || (found.is_file() && shared) {
            return Err(format!(
                "{} in the repository's git directory is a link",
                paths::contract(&place)
            ));
        }
    }
    Ok(())
}

/// No entry of the index tells git to look past what is on disk. The task's worktree started with none such, except
/// for the files a sparse checkout leaves out.
fn nothing_hidden(at: &git::Pinned, index: Option<&Path>) -> Result<(), String> {
    let listed = bytes(at, index, &["ls-files", "-z", "-v"])?;
    let sparse = said(at, &["config", "--bool", "core.sparseCheckout"]).is_ok_and(|v| v == "true");
    for entry in fields(&listed) {
        let (Some(&tag), Some(path)) = (entry.first(), entry.get(2..)) else {
            continue;
        };
        let left_out = tag.eq_ignore_ascii_case(&b'S')
            && sparse
            && fs::symlink_metadata(at.work_tree.join(native(path))).is_err();
        if tag.is_ascii_lowercase() || (tag == b'S' && !left_out) {
            return Err(format!(
                "{} is marked assume-unchanged or skip-worktree, so an edit to it would be missed",
                shown(path)
            ));
        }
    }
    Ok(())
}

/// A submodule that isn't checked out is an empty folder: git would look into a checked out one, and run what its
/// settings name, and passes over files written into one that isn't.
fn submodules_untouched(at: &git::Pinned, index: Option<&Path>) -> Result<(), String> {
    let staged = bytes(at, index, &["ls-files", "-z", "--stage"])?;
    for entry in fields(&staged).filter(|e| e.starts_with(b"160000 ")) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let path = &entry[tab + 1..];
        let dir = at.work_tree.join(native(path));
        if fs::symlink_metadata(dir.join(".git")).is_ok() {
            return Err(format!(
                "a submodule or nested repository is checked out ({})",
                shown(path)
            ));
        }
        if fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
            return Err(format!(
                "files were written into the submodule {}, which isn't checked out",
                shown(path)
            ));
        }
    }
    Ok(())
}

/// A path as git printed it, byte for byte where the system allows.
fn native(path: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path));
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(path).into_owned())
}

/// No file with new content has a content filter: with filters off, its raw content would be committed.
fn unfiltered(
    at: &git::Pinned,
    index: Option<&Path>,
    changed: &[(Vec<u8>, Option<u8>)],
) -> Result<(), String> {
    let mut list = Vec::new();
    let mut asked = 0;
    // A deleted file has no content to filter.
    for (path, _) in changed.iter().filter(|(_, kind)| *kind != Some(b'D')) {
        list.extend_from_slice(path);
        list.push(0);
        asked += 1;
    }
    let mut cmd = command(at, index)?;
    cmd.args(["check-attr", "-z", "--stdin", "filter"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let failed = |e: std::io::Error| format!("git check-attr failed: {e}");
    let mut child = cmd.spawn().map_err(failed)?;
    let stdin = child.stdin.take();
    // Written from the side: git answers while it is still being asked.
    let out = std::thread::scope(|s| {
        s.spawn(move || stdin.map(|mut i| i.write_all(&list)));
        child.wait_with_output()
    })
    .map_err(failed)?;
    if !out.status.success() {
        return Err("git check-attr failed".into());
    }
    let mut parts = fields(&out.stdout);
    let mut answered = 0;
    while let (Some(path), Some(_), Some(value)) = (parts.next(), parts.next(), parts.next()) {
        answered += 1;
        if value != b"unspecified" && value != b"unset" {
            return Err(format!(
                "{} has a content filter (such as Git LFS), which seatwise doesn't run",
                shown(path)
            ));
        }
    }
    if answered != asked {
        return Err("git check-attr didn't answer for every file".into());
    }
    Ok(())
}

fn listed(changed: &[(Vec<u8>, Option<u8>)]) -> String {
    let files: BTreeSet<String> = changed
        .iter()
        .take(NAMED)
        .map(|(path, kind)| {
            let mark = match kind {
                Some(b'A') => " (new)",
                Some(b'D') => " (deleted)",
                _ => "",
            };
            format!("{}{mark}", shown(path))
        })
        .collect();
    let mut out = format!(
        "seatwise committed {} {} (hooks didn't run): {}",
        changed.len(),
        if changed.len() == 1 { "file" } else { "files" },
        files.into_iter().collect::<Vec<_>>().join(", ")
    );
    if changed.len() > NAMED {
        out.push_str(&format!(", and {} more", changed.len() - NAMED));
    }
    out
}

/// A file name as it is shown: the session chose it, so nothing in it may pass for text of seatwise's own.
fn shown(path: &[u8]) -> String {
    let name = String::from_utf8_lossy(path);
    match name.chars().any(|c| c.is_control() || c == '[' || c == ']') {
        true => format!("{name:?}"),
        false => name.into_owned(),
    }
}

fn fields(out: &[u8]) -> impl Iterator<Item = &[u8]> {
    out.split(|b| *b == 0).filter(|f| !f.is_empty())
}

fn command(at: &git::Pinned, index: Option<&Path>) -> Result<Command, String> {
    let mut cmd = at.command().map_err(|e| format!("{e:#}"))?;
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    Ok(cmd)
}

/// Run a git step; `step` names it when it fails.
fn run(mut cmd: Command, step: &str) -> Result<Vec<u8>, String> {
    let out = cmd.output().map_err(|e| format!("running git: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        // git's reason, not the advice it may add after it.
        let why = said
            .lines()
            .find(|l| l.starts_with("error:") || l.starts_with("fatal:"))
            .or_else(|| said.lines().find(|l| !l.starts_with("hint:")));
        return Err(format!(
            "git {step} failed: {}",
            why.unwrap_or("no reason given")
        ));
    }
    Ok(out.stdout)
}

fn bytes(at: &git::Pinned, index: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = command(at, index)?;
    cmd.args(args);
    run(cmd, args.first().copied().unwrap_or_default())
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim_end().to_string()
}

fn said_with(at: &git::Pinned, index: Option<&Path>, args: &[&str]) -> Result<String, String> {
    bytes(at, index, args).map(text)
}

fn said(at: &git::Pinned, args: &[&str]) -> Result<String, String> {
    said_with(at, None, args)
}

/// A copy of an index that keeps its time: git reads a file again when it is no older than the index that lists it,
/// so a newer copy would hide an edit made within the same moment.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    copy_into(from, &mut fs::File::create(to)?)
}

fn copy_into(from: &Path, to: &mut fs::File) -> std::io::Result<()> {
    let mut source = fs::File::open(from)?;
    let written = source.metadata()?.modified()?;
    std::io::copy(&mut source, to)?;
    to.set_modified(written)
}

/// `index.lock` in a git directory, taken only if nobody holds it.
struct Lock {
    dir: PathBuf,
    file: Option<fs::File>,
}

impl Lock {
    fn take(dir: &Path) -> Result<Lock, String> {
        // `create_new` follows no link a session left in its place.
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join("index.lock"))
            .map_err(|e| {
                format!(
                    "git's index in {} is locked or can't be written: {e}",
                    paths::contract(dir)
                )
            })?;
        Ok(Lock {
            dir: dir.to_path_buf(),
            file: Some(file),
        })
    }

    /// Put the index at `from` in place of the index, which releases the lock.
    fn replace(mut self, from: &Path) -> std::io::Result<()> {
        if let Some(mut file) = self.file.take() {
            let done = copy_into(from, &mut file);
            drop(file);
            let lock = self.dir.join("index.lock");
            if let Err(e) = done.and_then(|()| fs::rename(&lock, self.dir.join("index"))) {
                let _ = fs::remove_file(lock);
                return Err(e);
            }
        }
        Ok(())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(self.dir.join("index.lock"));
        }
    }
}

/// A folder of seatwise's own for the copy of the index, removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, String> {
        let base = paths::data_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = base.join(format!("commit-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&base)
            .and_then(|()| fs::create_dir(&dir))
            .map_err(|e| format!("making a scratch folder: {e}"))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
