//! Which seat owns a path: the longest configured folder that contains it.

use crate::config::{Config, Owner};
use crate::paths;
use std::path::{Component, Path, PathBuf};

/// Absolute path with `.`/`..` removed and symlinks resolved on the deepest part that exists
/// (the rest may not exist yet, e.g. a file about to be written).
pub fn normalize(p: &Path, cwd: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    let mut clean = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                // Unix follows a link before it goes up; Windows takes `..` off the path as written.
                if cfg!(unix)
                    && clean.is_symlink()
                    && let Ok(target) = std::fs::canonicalize(&clean)
                {
                    clean = target;
                }
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    let mut existing = clean;
    let mut missing = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        missing.push(name);
        existing.pop();
    }
    let mut out = short_spelling(dunce::canonicalize(&existing).unwrap_or(existing));
    out.extend(missing.into_iter().rev());
    out
}

/// macOS shows the data volume's folders twice, as `/Users/…` and as `/System/Volumes/Data/Users/…` (a firmlink,
/// which `canonicalize` leaves as written). Folders are configured by the short spelling, so that is the one compared.
fn short_spelling(p: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        let mut rest = p.components();
        let on_data_volume = ["/", "System", "Volumes", "Data"].iter().all(|want| {
            rest.next()
                .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(want))
        });
        if on_data_volume {
            let short = Path::new("/").join(rest.as_path());
            let id = |p: &Path| std::fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
            // Only where both spellings are the very same folder: not everything on the volume is linked.
            if id(&short).is_some() && id(&short) == id(&p) {
                return short;
            }
        }
    }
    p
}

/// Comparable form: components, case-folded where the usual file systems ignore case.
pub(crate) fn key(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy();
            if cfg!(any(target_os = "macos", windows)) {
                s.to_lowercase()
            } else {
                s.into_owned()
            }
        })
        .collect()
}

/// Whether a folder is gone for certain: not merely unreadable, or behind a link to a disk that isn't there.
pub fn gone(dir: &Path) -> bool {
    if dir.symlink_metadata().is_ok() {
        return false;
    }
    for at in dir.ancestors() {
        match at.symlink_metadata() {
            Ok(m) if m.is_symlink() && !at.exists() => return false,
            Ok(_) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    false
}

/// A string that is equal for two paths exactly when they name the same folder (after normalizing).
pub fn key_string(p: &Path) -> String {
    key(&normalize(p, &paths::home())).join("/")
}

/// The main checkout of the git worktree `path` lies in, when the worktree is a linked one (`git worktree add`,
/// which Claude Code and agent tools use for isolated threads). Reads `.git` files only; runs no git.
pub fn worktree_main(path: &Path) -> Option<PathBuf> {
    match git_link(path) {
        // The folder around the git directory: the main checkout (around `.git`), or the folder holding a bare
        // repository.
        GitLink::Linked(common) => common.parent().map(Path::to_path_buf),
        GitLink::None | GitLink::Unknown(_) => None,
    }
}

/// What the nearest `.git` around a path says about the repository it is in.
#[derive(Debug, PartialEq, Eq)]
pub enum GitLink {
    /// No `.git`, a repository's own `.git` folder, or a `.git` file of something other than a linked worktree (a
    /// submodule's).
    None,
    /// A linked worktree: the git directory of the repository it belongs to (`<main>/.git`, or a bare `repo.git`).
    Linked(PathBuf),
    /// A `.git` that can't be looked at or read, isn't a file or folder (a pipe, socket or device), or a `.git` file
    /// that doesn't name a git directory.
    Unknown(PathBuf),
}

/// The nearest `.git` around `path`, read. Runs no git.
pub fn git_link(path: &Path) -> GitLink {
    for dir in path.ancestors() {
        let dot_git = dir.join(".git");
        let meta = match std::fs::metadata(&dot_git) {
            Ok(meta) => meta,
            // Not there (or the path runs through a file): look further up. A link to nowhere is there.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) && std::fs::symlink_metadata(&dot_git).is_err() =>
            {
                continue;
            }
            // A folder that can't be searched: whether there is one can't be told.
            Err(_) => return GitLink::Unknown(dot_git),
        };
        if meta.is_dir() {
            return GitLink::None; // a main checkout (or a plain clone)
        }
        // A pipe, socket or device is never read: opening one can block.
        if !meta.is_file() {
            return GitLink::Unknown(dot_git);
        }
        let Ok(text) = std::fs::read_to_string(&dot_git) else {
            return GitLink::Unknown(dot_git);
        };
        let Some(gitdir) = text
            .trim()
            .strip_prefix("gitdir:")
            .map(str::trim)
            .filter(|g| !g.is_empty())
        else {
            return GitLink::Unknown(dot_git);
        };
        let gitdir = normalize(Path::new(gitdir), dir);
        // <common>/worktrees/<name>; the folder name is what makes it a linked worktree.
        return match gitdir
            .parent()
            .filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))
            .and_then(Path::parent)
        {
            Some(common) => GitLink::Linked(common.to_path_buf()),
            None => GitLink::None,
        };
    }
    GitLink::None
}

/// Owner of an already-normalized path, or `None` if no configured folder contains it: the innermost folder entry
/// that contains it. A linked git worktree outside every configured folder belongs to whoever owns its main checkout.
///
/// A scratch workspace the desktop app made for a session started without a folder belongs to the seat whose app data
/// holds it: the app makes a new one for every such session, so it can't be linked. Only a folder inside
/// `scratch-workspaces` directly in the app data folder counts, where the app documents it, and only when exactly one
/// Claude Code seat uses that app data folder. That `scratch-workspaces` folder then counts as one more folder entry
/// for the seat: an entry inside it, or at it, decides instead; one around it does not. It also comes before the main
/// checkout of a linked worktree made inside it.
pub fn owner_of<'a>(cfg: &'a Config, path: &Path) -> Option<Owner<'a>> {
    match resolve(cfg, path)? {
        Decider::Scratch(seat) => Some(Owner::Seat(&seat.name)),
        Decider::Folder(f) => Some(f.owner()),
    }
}

/// What decides about a path: a seat's scratch workspaces or a configured folder.
enum Decider<'a> {
    Scratch(&'a crate::config::Seat),
    Folder(&'a crate::config::Folder),
}

/// What decides about an already-normalized path, by the rules [`owner_of`] gives; the guard and the vault both ask
/// here.
fn resolve<'a>(cfg: &'a Config, path: &Path) -> Option<Decider<'a>> {
    let folder = folder_in(cfg, path);
    if let Some((anchor, seat)) = scratch_seat(cfg, path)
        && folder.is_none_or(|(depth, _)| depth < anchor)
    {
        return Some(Decider::Scratch(seat));
    }
    match folder {
        Some((_, f)) => Some(Decider::Folder(f)),
        None => in_main_checkout(cfg, path).map(Decider::Folder),
    }
}

/// The seat whose desktop app data holds `path` in one of its scratch workspaces (`<app data>/scratch-workspaces/…`),
/// with the depth of that `scratch-workspaces` folder.
fn scratch_seat<'a>(cfg: &'a Config, path: &Path) -> Option<(usize, &'a crate::config::Seat)> {
    let target = key(path);
    let home = paths::home();
    let mut holders = cfg
        .seats
        .iter()
        .filter(|s| s.agent == crate::config::Agent::Claude)
        .filter_map(|s| {
            let data = key(&normalize(&crate::desktop::data_dir_or_default(s), &home));
            let inner = target.strip_prefix(&data[..])?;
            // `key` has already folded the case where the file system ignores it. Something inside the folder, not the
            // folder that holds them all.
            (inner.len() > 1 && inner[0] == "scratch-workspaces").then_some((data.len() + 1, s))
        });
    let first = holders.next()?;
    holders.next().is_none().then_some(first)
}

/// The configured folder that decides about an already-normalized path, as [`owner_of`] finds it: the innermost one it
/// is in, or else the one its linked worktree's main checkout is in. `None` where a seat's scratch workspaces decide:
/// they are no project.
pub fn folder_of<'a>(cfg: &'a Config, path: &Path) -> Option<&'a crate::config::Folder> {
    match resolve(cfg, path)? {
        Decider::Scratch(_) => None,
        Decider::Folder(f) => Some(f),
    }
}

/// The configured folder the main checkout of the linked worktree `path` is in.
fn in_main_checkout<'a>(cfg: &'a Config, path: &Path) -> Option<&'a crate::config::Folder> {
    let main = worktree_main(path)?;
    folder_in(cfg, &normalize(&main, &paths::home())).map(|(_, f)| f)
}

/// The innermost configured folder that contains `path`, with its depth.
fn folder_in<'a>(cfg: &'a Config, path: &Path) -> Option<(usize, &'a crate::config::Folder)> {
    let target = key(path);
    let home = paths::home();
    cfg.folders
        .iter()
        .map(|f| (key(&normalize(&paths::expand(&f.path), &home)), f))
        .filter(|(folder, _)| target.starts_with(folder))
        .max_by_key(|(folder, _)| folder.len())
        .map(|(folder, f)| (folder.len(), f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Folder;

    fn cfg(entries: &[(&Path, &str)]) -> Config {
        Config {
            folders: entries
                .iter()
                .map(|(p, o)| Folder {
                    path: p.to_string_lossy().into(),
                    owner: o.to_string(),
                    env: None,
                })
                .collect(),
            ..Config::default()
        }
    }

    #[test]
    fn longest_folder_wins() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        let (a, nested) = (root.join("a"), root.join("a/b/c"));
        std::fs::create_dir_all(&nested).unwrap();
        let c = cfg(&[(&root, "none"), (&a, "work"), (&nested, "other")]);
        let own = |p: &Path| owner_of(&c, &normalize(p, &root));
        assert_eq!(own(&root.join("x")), Some(Owner::Nobody));
        assert_eq!(own(&a.join("b")), Some(Owner::Seat("work")));
        assert_eq!(
            own(&nested.join("new-file.txt")),
            Some(Owner::Seat("other"))
        );
        assert_eq!(
            own(Path::new("a/b/c/../x")),
            Some(Owner::Seat("work")),
            "relative + .."
        );
        assert_eq!(
            own(&root.join("ab")),
            Some(Owner::Nobody),
            "prefix match is per component"
        );
        assert_eq!(owner_of(&c, Path::new("/elsewhere")), None);
    }

    #[test]
    fn a_linked_worktree_outside_every_folder_follows_its_main_checkout() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        let main = root.join("owned/repo");
        let wt = root.join("elsewhere/thread/repo");
        std::fs::create_dir_all(main.join(".git/worktrees/thread")).unwrap();
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", main.join(".git/worktrees/thread").display()),
        )
        .unwrap();
        let loose = root.join("elsewhere/plain");
        std::fs::create_dir_all(loose.join(".git")).unwrap();
        let c = cfg(&[(&root.join("owned"), "work")]);
        assert_eq!(
            owner_of(&c, &normalize(&wt.join("src/new.rs"), &root)),
            Some(Owner::Seat("work"))
        );
        assert_eq!(owner_of(&c, &normalize(&loose, &root)), None, "plain clone");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_resolve_to_the_real_folder() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        std::fs::create_dir_all(root.join("real/proj")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let c = cfg(&[(&root.join("link/proj"), "work")]);
        assert_eq!(
            owner_of(&c, &normalize(&root.join("real/proj/f"), &root)),
            Some(Owner::Seat("work"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_accented_name_is_the_same_folder_however_it_is_composed() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        std::fs::create_dir(root.join("caf\u{e9}")).unwrap();
        let c = cfg(&[(&root.join("caf\u{e9}"), "work")]);
        assert_eq!(
            owner_of(&c, &normalize(&root.join("cafe\u{301}/new"), &root)),
            Some(Owner::Seat("work"))
        );
    }

    /// Many spellings of one file, built from the detours a path can take. A fixed seed, so a failure repeats.
    #[cfg(unix)]
    #[test]
    fn no_detour_in_a_path_changes_its_owner() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        for dir in ["a/in", "b/in"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::os::unix::fs::symlink(root.join("b/in"), root.join("a/over")).unwrap();
        let c = cfg(&[(&root.join("a"), "one"), (&root.join("b"), "two")]);
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut roll = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..500 {
            let (file, owner) = [("a/in/f", "one"), ("b/in/f", "two")][roll(2)];
            let (top, rest) = file.split_at(1);
            let mut path = root.display().to_string();
            // Wander: each detour ends where it started.
            for _ in 0..roll(4) {
                path += ["/.", "//.", "/a/..", "/b/in/../..", "/a/over/../../b/.."][roll(5)];
            }
            // Reach the owner's folder straight, or for "two" through the link that sits in "one"'s folder.
            let top = if top == "b" && roll(2) == 0 {
                format!("a/over/../../{top}")
            } else {
                top.to_string()
            };
            path += &format!("/{top}{rest}");
            assert_eq!(
                owner_of(&c, &normalize(Path::new(&path), &root)),
                Some(Owner::Seat(owner)),
                "{path}"
            );
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn case_is_ignored_where_the_file_system_ignores_it() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        let c = cfg(&[(&root.join("Proj"), "work")]);
        assert_eq!(
            owner_of(&c, &normalize(&root.join("PROJ/x"), &root)),
            Some(Owner::Seat("work"))
        );
    }
}
