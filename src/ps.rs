//! `seat ps`: the Claude Code sessions running right now, and which seat each one is on.

use crate::config::{Agent, Config, Seat};
use crate::folders::key_string;
use crate::paths;
use std::path::{Path, PathBuf};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub struct Session {
    pub pid: u32,
    /// The seat, or how the config folder was found when it isn't a configured seat.
    pub seat: String,
    /// Our own session whose environment couldn't be read: it may be on any seat.
    pub unplaced: bool,
    pub cwd: Option<PathBuf>,
    pub minutes: u64,
    /// `preset@fingerprint` when seatwise started it.
    pub preset: Option<String>,
}

/// A Claude Code CLI process: the native `claude` binary, or Node running the `claude-code` package.
fn is_claude_code(name: &str, cmd: &[String]) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name.trim_end_matches(".exe");
    stem == "claude"
        || stem == "codex"
        || ((stem == "node" || stem == "bun")
            && cmd.iter().any(|a| {
                a.contains("claude-code") || a.ends_with("/claude") || a.contains("@openai/codex")
            }))
}

fn seat_for<'a>(cfg: &'a Config, env: &[(String, String)]) -> Result<&'a Seat, String> {
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // Another config can have a seat of the same name: then only the folder says whether it is one of these.
    let ours = get("SEATWISE_CONFIG")
        .is_none_or(|c| key_string(Path::new(c)) == key_string(&paths::config_file()));
    if ours && let Some(s) = get("SEATWISE_SEAT").and_then(|s| cfg.seat(s)) {
        return Ok(s);
    }
    let (claude, codex) = (Agent::Claude.home_var(), Agent::Codex.home_var());
    let agent = if get(codex).is_some() && get(claude).is_none() {
        Agent::Codex
    } else {
        Agent::Claude
    };
    let dir = get(claude)
        .or_else(|| get(codex))
        .map(PathBuf::from)
        .unwrap_or_else(|| paths::home().join(agent.default_dir()));
    let key = key_string(&dir);
    cfg.seats
        .iter()
        .find(|s| key_string(&s.config_dir()) == key)
        .ok_or_else(|| format!("({})", paths::contract(&dir)))
}

/// Whether a process is known to be someone else's. An owner that can't be told counts as us.
fn another_users<T: PartialEq>(theirs: Option<&T>, ours: Option<&T>) -> bool {
    matches!((theirs, ours), (Some(a), Some(b)) if a != b)
}

/// The value of `SEATWISE_PS_UNREADABLE` that hides only the environments.
const HIDDEN: &str = "environment";

/// The processes asked for. A listing that couldn't be read is an error, never an empty one: sysinfo reports a
/// failed listing as no processes, so one without this very process wasn't read.
fn processes(which: ProcessesToUpdate<'_>, what: ProcessRefreshKind) -> anyhow::Result<System> {
    // `SEATWISE_PS_UNREADABLE` stands for a listing that fails (the tests). It can only make seatwise hold back.
    if std::env::var_os("SEATWISE_PS_UNREADABLE").is_some_and(|v| v != HIDDEN) {
        anyhow::bail!("reading the process list failed");
    }
    let mut sys = System::new().map_err(|e| anyhow::anyhow!("reading the process list: {e:?}"))?;
    sys.refresh_processes_specifics(which, true, what);
    if sys.process(Pid::from_u32(std::process::id())).is_none() {
        anyhow::bail!("reading the process list failed");
    }
    Ok(sys)
}

/// When process `pid` started, in seconds since 1970; `None` when that can't be told.
pub fn start_time(pid: u32) -> Option<u64> {
    let pid = Pid::from_u32(pid);
    let sys = processes(
        ProcessesToUpdate::Some(&[pid, Pid::from_u32(std::process::id())]),
        ProcessRefreshKind::nothing(),
    )
    .ok()?;
    sys.process(pid).map(|p| p.start_time()).filter(|t| *t > 0)
}

/// The process that started this one; `None` when that can't be told, or it is the system's first process, which
/// adopts the orphaned.
pub fn parent() -> Option<u32> {
    let me = Pid::from_u32(std::process::id());
    let sys = processes(
        ProcessesToUpdate::Some(&[me]),
        ProcessRefreshKind::nothing(),
    )
    .ok()?;
    sys.process(me)?
        .parent()
        .map(Pid::as_u32)
        .filter(|p| *p > 1)
}

/// Whether the process that had `pid` and began at `started` (see [`start_time`]) is still there. Without
/// `started`, any process with the id counts.
pub fn alive(pid: u32, started: Option<u64>) -> anyhow::Result<bool> {
    let pid = Pid::from_u32(pid);
    let sys = processes(
        ProcessesToUpdate::Some(&[pid, Pid::from_u32(std::process::id())]),
        ProcessRefreshKind::nothing(),
    )?;
    Ok(sys.process(pid).is_some_and(|p| {
        // Two readings of one start time can differ by a second.
        started.is_none_or(|s| p.start_time() == 0 || p.start_time().abs_diff(s) <= 2)
    }))
}

/// Whether process `pid` still runs an agent session started with `argument`: it names the argument, or it is
/// Claude Code (which may rename its process) and started when that session's process did. A process id is handed
/// out again, so another agent that has it now started at another time. Without a recorded `started`, any agent
/// process with the id counts.
pub fn runs(pid: u32, argument: &str, started: Option<u64>) -> anyhow::Result<bool> {
    let pid = Pid::from_u32(pid);
    let sys = processes(
        ProcessesToUpdate::Some(&[pid, Pid::from_u32(std::process::id())]),
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    )?;
    Ok(sys.process(pid).is_some_and(|p| {
        let cmd: Vec<String> = p
            .cmd()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        // Two readings of one start time can differ by a second.
        let since =
            || started.is_none_or(|s| p.start_time() == 0 || p.start_time().abs_diff(s) <= 2);
        cmd.iter().any(|a| a == argument)
            || (is_claude_code(&p.name().to_string_lossy(), &cmd) && since())
    }))
}

pub fn sessions(cfg: &Config) -> anyhow::Result<Vec<Session>> {
    let sys = processes(
        ProcessesToUpdate::All,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_user(UpdateKind::Always),
    )?;
    let me = sys
        .process(Pid::from_u32(std::process::id()))
        .and_then(|p| p.user_id());
    let claude: std::collections::HashSet<Pid> = sys
        .processes()
        .iter()
        .filter(|(_, p)| {
            let cmd: Vec<String> = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            is_claude_code(&p.name().to_string_lossy(), &cmd)
        })
        .map(|(pid, _)| *pid)
        .collect();
    let mut out: Vec<Session> = claude
        .iter()
        .filter_map(|pid| {
            let p = sys.process(*pid)?;
            // A child of another Claude Code process is part of that session.
            if p.parent().is_some_and(|pp| claude.contains(&pp)) {
                return None;
            }
            let hidden = std::env::var_os("SEATWISE_PS_UNREADABLE").is_some_and(|v| v == HIDDEN);
            let env: Vec<(String, String)> = p
                .environ()
                .iter()
                .filter(|_| !hidden)
                .filter_map(|kv| {
                    let kv = kv.to_string_lossy();
                    kv.split_once('=')
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                })
                .collect();
            // An environment that couldn't be read comes back empty, which is not the same as one that names no
            // config folder: it says nothing about the seat.
            let theirs = env.is_empty() && another_users(p.user_id(), me);
            let unplaced = env.is_empty() && !theirs;
            Some(Session {
                pid: pid.as_u32(),
                seat: if theirs {
                    "(another user)".into()
                } else if unplaced {
                    "(unknown)".into()
                } else {
                    match seat_for(cfg, &env) {
                        Ok(s) => s.name.clone(),
                        Err(dir) => dir,
                    }
                },
                unplaced,
                cwd: p.cwd().map(PathBuf::from),
                minutes: p.run_time() / 60,
                preset: env
                    .iter()
                    .find(|(k, _)| k == "SEATWISE_PRESET")
                    .map(|(_, v)| v.clone()),
            })
        })
        .collect();
    out.sort_by(|a, b| a.seat.cmp(&b.seat).then(a.pid.cmp(&b.pid)));
    Ok(out)
}

pub fn list(cfg: &Config) -> anyhow::Result<String> {
    let sessions = sessions(cfg)?;
    if sessions.is_empty() {
        return Ok("no Claude Code sessions running\n".into());
    }
    let mut rows = vec![
        ["SEAT", "PID", "AGE", "PRESET", "FOLDER"]
            .map(String::from)
            .to_vec(),
    ];
    for s in sessions {
        rows.push(vec![
            s.seat,
            s.pid.to_string(),
            format!("{}m", s.minutes),
            s.preset.unwrap_or_else(|| "-".into()),
            s.cwd
                .map(|c| paths::contract(&c))
                .unwrap_or_else(|| "?".into()),
        ]);
    }
    Ok(crate::status::table(&rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_other_owner_is_another_user() {
        assert!(another_users(Some(&1), Some(&2)));
        assert!(!another_users(Some(&1), Some(&1)));
        assert!(!another_users(None, Some(&1)));
        assert!(!another_users(Some(&1), None));
    }

    #[test]
    fn recognizes_claude_code() {
        let cmd = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_claude_code("claude", &[]));
        assert!(is_claude_code("claude.exe", &[]));
        assert!(is_claude_code("codex", &[]));
        assert!(is_claude_code(
            "node",
            &cmd(&[
                "node",
                "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ])
        ));
        assert!(!is_claude_code("node", &cmd(&["node", "server.js"])));
        assert!(
            !is_claude_code("Claude Helper", &[]),
            "desktop app helpers are not CLI sessions"
        );
    }
}
