//! git as seatwise runs it itself, outside any session's sandbox: no hook, content filter, fsmonitor or transport
//! runs. A session can write to its repository and its config, so nothing they name is to be trusted.

use std::path::Path;
use std::process::Command;

/// git in `dir`, with the programs a config can name switched off. Filters of the person's own, such as Git LFS, are
/// off too: they read the repository's settings, which can name programs of their own.
pub fn command(dir: &Path) -> Command {
    let mut cmd = bare(dir);
    // Passed in the environment: a name can hold anything, an `=` included.
    let mut n = 0;
    let mut set = |cmd: &mut Command, key: String, value: &str| {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), key)
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
        n += 1;
        cmd.env("GIT_CONFIG_COUNT", n.to_string());
    };
    cmd.env("GIT_CONFIG_COUNT", "0");
    for (_, key) in keys(dir, "^(filter|hook)\\.") {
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
    cmd
}

/// What a command printed, or None when it failed.
pub fn read(dir: &Path, args: &[&str]) -> Option<String> {
    let out = command(dir).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The uncommitted changes in the checkout at `dir`, one per line.
pub fn changes(dir: &Path) -> Option<String> {
    // A submodule's own tree isn't looked into: git would run the programs its config names.
    read(dir, &["status", "--porcelain", "--ignore-submodules=dirty"])
}

/// Whether the repository's own config applies other files on a condition, such as the branch or the worktree. What
/// those hold can't be seen from outside the place they apply in.
pub fn conditional_includes(dir: &Path) -> bool {
    keys(dir, "^includeif\\.")
        .iter()
        .any(|(scope, _)| matches!(scope.as_str(), "local" | "worktree"))
}

/// The configured keys matching `pattern`, each with its scope.
fn keys(dir: &Path, pattern: &str) -> Vec<(String, String)> {
    let out = bare(dir)
        .args([
            "config",
            "--null",
            "--show-scope",
            "--name-only",
            "--get-regexp",
            pattern,
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut fields = out.split('\0');
    let mut found = Vec::new();
    while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
        found.push((scope.to_string(), key.to_string()));
    }
    found
}

fn bare(dir: &Path) -> Command {
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["--no-optional-locks", "--no-pager"])
        .args(["-c", "core.fsmonitor=false", "-c", hooks])
        .args([
            "-c",
            "log.showSignature=false",
            "-c",
            "submodule.recurse=false",
        ])
        // No transport at all, not even to fetch an object a partial clone lacks.
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::null());
    cmd
}
