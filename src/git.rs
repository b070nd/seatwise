//! git as seatwise runs it itself, outside any session's sandbox: nothing a repository's own settings name is run.
//! A session can write to its repository, so its hooks, content filters and fsmonitor are not to be trusted.

use std::path::Path;
use std::process::Command;

/// Which of the configured content filters are emptied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filters {
    /// Every one: for looking at a checkout.
    All,
    /// Those the repository's own config names: checking files out keeps the person's global ones, such as Git LFS.
    Repository,
}

/// git in `dir`, with the repository's programs switched off.
pub fn command(dir: &Path, filters: Filters) -> Command {
    let mut cmd = bare(dir);
    // Passed in the environment: a filter's name can hold anything, an `=` included.
    let mut n = 0;
    for name in filter_names(dir, filters) {
        for (key, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "false"),
        ] {
            cmd.env(
                format!("GIT_CONFIG_KEY_{n}"),
                format!("filter.{name}.{key}"),
            )
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
            n += 1;
        }
    }
    cmd.env("GIT_CONFIG_COUNT", n.to_string());
    cmd
}

/// What a command that only looks printed, or None when it failed.
pub fn read(dir: &Path, args: &[&str]) -> Option<String> {
    let out = command(dir, Filters::All).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn filter_names(dir: &Path, which: Filters) -> Vec<String> {
    let out = bare(dir)
        .args([
            "config",
            "--null",
            "--show-scope",
            "--name-only",
            "--get-regexp",
            "^filter\\.",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    // Pairs of scope and key.
    let mut fields = out.split('\0');
    let mut names = Vec::new();
    while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
        if which == Filters::Repository && !matches!(scope, "local" | "worktree") {
            continue;
        }
        if let Some((name, _)) = key.strip_prefix("filter.").and_then(|k| k.rsplit_once('.')) {
            names.push(name.to_string());
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

fn bare(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["--no-optional-locks", "--no-pager"])
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "log.showSignature=false",
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::null());
    cmd
}
