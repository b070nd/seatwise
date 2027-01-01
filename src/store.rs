//! How seatwise reads and writes its own state.
//!
//! Three rules, for every file whose content decides something:
//! - Only a file that is not there reads as empty. One that cannot be read or parsed is an error naming it.
//! - A write replaces the whole file at once, so a reader or a crash never leaves half of it.
//! - A read followed by a write holds [`lock`], so two processes cannot undo each other's change.

use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The content of `path`; `None` only when there is no such file.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// [`read`] for a text file.
pub fn read_text(path: &Path) -> Result<Option<String>> {
    read(path)?
        .map(|b| String::from_utf8(b).map_err(|_| damaged(path, "it is not text")))
        .transpose()
}

/// The JSON record in `path`; `None` only when there is no such file.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    read(path)?
        .map(|b| serde_json::from_slice(&b).map_err(|e| damaged(path, &e.to_string())))
        .transpose()
}

fn damaged(path: &Path, why: &str) -> anyhow::Error {
    anyhow!(
        "{} is damaged ({why}). It was left as it is: fix it, or delete it to start over",
        path.display()
    )
}

/// Replace `path` with `data`. A link is followed, an existing file keeps its permissions, and a read-only one is
/// refused.
pub fn write(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    replace(path, data.as_ref(), false)
}

/// [`write`] for a file only its owner may read.
pub fn write_private(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    replace(path, data.as_ref(), true)
}

/// An agent's settings file (JSON), the user's as much as seatwise's: empty only when there is no such file.
pub fn read_settings(path: &Path) -> Result<serde_json::Value> {
    match read(path)? {
        None => Ok(serde_json::json!({})),
        Some(b) => serde_json::from_slice(&b)
            .with_context(|| format!("{} is not valid JSON; fix it first", path.display())),
    }
}

/// [`write`] a record as indented JSON.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut text = serde_json::to_vec_pretty(value)?;
    text.push(b'\n');
    write(path, text)
}

/// The SHA-256 of what seatwise wrote, for its records: whether it is still that.
pub fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether anything is at `path`, a dangling link included. One that can't be looked at is an error, not "nothing".
pub fn there(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(anyhow::Error::new(e).context(format!("looking at {}", path.display()))),
    }
}

/// The file a write to `path` has to replace: where its links lead, whether or not that exists yet.
pub(crate) fn target(path: &Path) -> PathBuf {
    let mut at = path.to_path_buf();
    for _ in 0..32 {
        let Ok(to) = fs::read_link(&at) else { break };
        at = at.parent().unwrap_or(Path::new("")).join(to);
    }
    at
}

fn parent(path: &Path) -> Result<&Path> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn replace(path: &Path, data: &[u8], private: bool) -> Result<()> {
    let tmp = beside(&target(path))?;
    replace_from(path, data, private, &tmp)
}

/// [`write_private`] with the unfinished file at `staged`, on the same drive, instead of next to `path`. A file that is
/// there already is somebody's: an error.
pub fn write_private_from(path: &Path, data: impl AsRef<[u8]>, staged: &Path) -> Result<()> {
    replace_from(path, data.as_ref(), true, staged)
}

/// Everything about [`write`] that can fail before the file is replaced, done: what is left is the renaming. Dropped
/// instead, it leaves nothing behind.
pub fn stage(path: &Path, data: impl AsRef<[u8]>) -> Result<Staged> {
    let tmp = beside(&target(path))?;
    stage_at(path, data.as_ref(), false, &tmp)
}

/// Write a file that isn't there yet, whole at once. False, with nothing written, when there is one by now.
pub fn write_new(path: &Path, data: impl AsRef<[u8]>) -> Result<bool> {
    new_file(path, data.as_ref(), false)
}

/// [`write_new`] for a file only its owner may read.
pub fn write_new_private(path: &Path, data: impl AsRef<[u8]>) -> Result<bool> {
    new_file(path, data.as_ref(), true)
}

fn new_file(path: &Path, data: &[u8], private: bool) -> Result<bool> {
    let tmp = beside(path)?;
    // For the unfinished file alone: nothing at `path` gives it its permissions.
    let _staged = stage_at(&tmp, data, private, &tmp)?;
    put_new(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

/// Give the file `from` the name `to` as well, unless that is taken (false).
pub fn put_new(from: &Path, to: &Path) -> std::io::Result<bool> {
    // A link, unlike a rename, refuses an existing file. Where there are no hard links, a new file does too.
    let done = match fs::hard_link(from, to) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => copy_new(from, to),
        r => r,
    };
    match done {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Copy `from` to a file that isn't there yet, for no one else to read than `from` is.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut old = fs::File::open(from)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(old.metadata()?.permissions().mode() & 0o777);
    }
    let mut new = options.open(to)?;
    let copy = std::io::copy(&mut old, &mut new);
    if copy.is_err() {
        let _ = fs::remove_file(to);
    }
    copy.map(|_| ())
}

/// A name of its own next to `path` for the file while it is written.
fn beside(path: &Path) -> Result<PathBuf> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let dir = parent(path)?;
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("{} is not a file", path.display()))?;
    Ok(dir.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )))
}

fn replace_from(path: &Path, data: &[u8], private: bool, tmp: &Path) -> Result<()> {
    stage_at(path, data, private, tmp)?.put()
}

/// A file written in full under another name, that only has to take its place.
pub struct Staged {
    tmp: PathBuf,
    path: PathBuf,
}

impl Staged {
    pub fn put(self) -> Result<()> {
        fs::rename(&self.tmp, &self.path)
            .with_context(|| format!("writing {}", self.path.display()))
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Once it is in its place, there is none under this name.
        let _ = fs::remove_file(&self.tmp);
    }
}

fn stage_at(path: &Path, data: &[u8], private: bool, tmp: &Path) -> Result<Staged> {
    let path = target(path);
    let written = (|| -> std::io::Result<Staged> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let old = fs::metadata(&path).ok().filter(|_| !private);
        let made = options.open(tmp)?;
        // From here on the file is ours to remove, once it is closed: `file` is dropped first.
        let staged = Staged {
            tmp: tmp.to_path_buf(),
            path: path.clone(),
        };
        let mut file = made;
        if let Some(old) = old {
            // A rename would go straight through the protection someone put on the file.
            if old.permissions().readonly() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            file.set_permissions(old.permissions())?;
        }
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        Ok(staged)
    })();
    written.with_context(|| format!("writing {}", path.display()))
}

/// Held until dropped. Not re-entrant: never take the lock of a path twice in one call chain.
#[must_use]
pub struct Lock(#[allow(dead_code)] fs::File);

/// [`lock`] without waiting: `None` while another process holds it.
pub fn try_lock(path: &Path) -> Result<Option<Lock>> {
    let (name, file) = lock_file(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Lock(file))),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => {
            Err(e).with_context(|| format!("locking {}", name.display()))
        }
    }
}

/// Wait for the sole right to change `path`, among seatwise processes. Taken on `<name>.lock` next to it.
pub fn lock(path: &Path) -> Result<Lock> {
    let (name, file) = lock_file(path)?;
    file.lock()
        .with_context(|| format!("locking {}", name.display()))?;
    Ok(Lock(file))
}

/// Like `lock`, but the lock file is kept in seatwise's data folder: for files in folders seatwise doesn't own
/// (a seat's config folder, a user's repo), where a `.lock` file next to them would be the user's clutter.
pub fn lock_away(path: &Path) -> Result<Lock> {
    use sha2::{Digest, Sha256};
    let name: String = Sha256::digest(path.as_os_str().as_encoded_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    // Unit tests run without a data folder of their own: keep their locks out of the user's.
    let dir = if cfg!(test) {
        std::env::temp_dir().join("seatwise-test-locks")
    } else {
        crate::paths::data_dir().join("locks")
    };
    lock(&dir.join(name))
}

/// The lock file of `path`. It stays once made, so while it is missing nobody holds the lock.
pub fn lock_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

fn lock_file(path: &Path) -> Result<(PathBuf, fs::File)> {
    // Next to the path as given: a linked config puts no lock file into the folder the link leads to.
    parent(path)?;
    let name = lock_name(path);
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&name)
        .with_context(|| format!("locking {}", name.display()))?;
    Ok((name, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_never_goes_over_one_that_came_meanwhile() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("settings.json");
        assert!(write_new(&file, "mine").unwrap());
        assert!(!write_new(&file, "again").unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
    }

    /// What [`put_new`] does on a drive without hard links.
    #[cfg(unix)]
    #[test]
    fn a_private_file_stays_private_when_it_is_copied() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("from"), t.path().join("to"));
        write_private(&from, "secret").unwrap();
        copy_new(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "secret");
        assert_eq!(
            fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let taken = copy_new(&from, &to).unwrap_err();
        assert_eq!(taken.kind(), ErrorKind::AlreadyExists);
    }

    #[test]
    fn only_a_missing_file_reads_as_nothing() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("list.json");
        assert!(read_json::<Vec<String>>(&p).unwrap().is_none());
        fs::write(&p, "[\"a\"").unwrap();
        let err = read_json::<Vec<String>>(&p).unwrap_err().to_string();
        assert!(err.contains("list.json is damaged"), "{err}");
        // A folder where the file belongs: not readable, and not nothing.
        assert!(read(t.path()).is_err());
    }

    #[test]
    fn a_write_makes_the_folder_and_leaves_no_temporary_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("deep/er/x.json");
        write_json(&p, &vec!["a"]).unwrap();
        assert_eq!(read_json::<Vec<String>>(&p).unwrap().unwrap(), ["a"]);
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_write_keeps_links_and_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("dotfiles/config.toml");
        let link = t.path().join("config.toml");
        symlink("dotfiles/config.toml", &link).unwrap();
        // Through a link to a file that is not there yet, then over it.
        write(&link, "one").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        write(&link, "two").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "two");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
        fs::set_permissions(&real, fs::Permissions::from_mode(0o440)).unwrap();
        assert!(write(&link, "three").is_err(), "read-only stays");
        assert_eq!(fs::read_to_string(&real).unwrap(), "two");
        let secret = t.path().join("secrets.json");
        write_private(&secret, "x").unwrap();
        assert_eq!(
            fs::metadata(&secret).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_lock_makes_the_second_change_wait() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("n");
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let _held = lock(&p).unwrap();
                    let n: u32 = read_text(&p).unwrap().map_or(0, |t| t.parse().unwrap());
                    std::thread::yield_now();
                    write(&p, (n + 1).to_string()).unwrap();
                });
            }
        });
        assert_eq!(fs::read_to_string(&p).unwrap(), "8");
    }
}
