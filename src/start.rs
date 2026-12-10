//! How a seat's agent is started: the arguments and the environment of one start, by what the start is for. Every
//! start goes through here, so a terminal session, a desktop app instance, a team task, a drafted blueprint and a
//! session resumed after a move are given the same seat, and one rule about another account's session holds for all.
//!
//! The host's own environment is not this module's: [`crate::launch`] decides which of it passes, then lays this on top.

use crate::config::{Agent, Link, Seat};
use std::path::Path;

/// What a start is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Mode {
    /// A person's session, in a terminal or the desktop app.
    #[default]
    Interactive,
    /// One prompt answered without a person (`claude -p`, `codex exec`).
    Unattended { prompt: String, limit: Limit },
    /// A Claude Code session that `seat session move` copied into this seat from another one.
    ResumeMoved { id: String },
}

/// What an unattended start may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Limit {
    /// Read and answer: nothing that changes files or runs commands.
    ReadOnly,
    /// A team task: the team tools, and what the permission mode allows.
    Task { permission_mode: Option<String> },
}

/// Claude Code (2.1.339) asks before a conversation goes on with another account, and `claude -p` (2.1.341) stops
/// there unless told to go on. Set only for a session seatwise moved: the person chose that account when moving it.
/// The variable rather than `--allow-account-switch`, which an older Claude Code would refuse as unknown.
pub const ACCOUNT_DIALOG_OFF: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";

/// The agent's arguments for the mode, before any the person adds.
pub fn args(agent: Agent, mode: &Mode) -> Vec<String> {
    let s = |x: &str| x.to_string();
    match (agent, mode) {
        (_, Mode::Interactive) => Vec::new(),
        (Agent::Claude, Mode::Unattended { prompt, limit }) => {
            let mut a = vec![s("-p"), prompt.clone()];
            match limit {
                Limit::ReadOnly => {
                    a.extend(["--disallowedTools", "Bash", "Edit", "Write", "NotebookEdit"].map(s))
                }
                Limit::Task { permission_mode } => {
                    a.extend([s("--allowedTools"), s("mcp__seatwise")]);
                    if let Some(m) = permission_mode {
                        a.extend([s("--permission-mode"), m.clone()]);
                    }
                }
            }
            a
        }
        (Agent::Codex, Mode::Unattended { prompt, limit }) => match limit {
            Limit::ReadOnly => vec![s("exec"), s("--sandbox"), s("read-only"), prompt.clone()],
            Limit::Task { .. } => vec![s("exec"), prompt.clone()],
        },
        (Agent::Claude, Mode::ResumeMoved { id }) => vec![s("--resume"), id.clone()],
        (Agent::Codex, Mode::ResumeMoved { id }) => vec![s("resume"), id.clone()],
    }
}

/// `seat run <seat> -- <args>`: the command line, after the `seat` program, of an unattended start that goes through
/// every check a person's start does.
pub fn run_line(seat: &Seat, mode: &Mode) -> Vec<String> {
    let mut a = vec!["run".to_string(), seat.name.clone(), "--".to_string()];
    a.extend(args(seat.agent, mode));
    a
}

/// The variable that points the agent at the seat's config folder: set, or removed for the agent's own default
/// folder. Also for tools that read a seat's files the agent's way (ccusage).
pub fn home(seat: &Seat) -> (&'static str, Option<String>) {
    let var = seat.agent.home_var();
    if seat.is_default_location() {
        (var, None)
    } else {
        (var, Some(seat.config_dir().display().to_string()))
    }
}

/// The variables a start sets (`Some`) or removes (`None`); one not listed is left as the host has it. `exe` is the
/// `seat` program, which opens the seat's links.
pub fn env(seat: &Seat, mode: &Mode, exe: &Path) -> Vec<(&'static str, Option<String>)> {
    let mut env = vec![home(seat)];
    env.push(("SEATWISE_SEAT", Some(seat.name.clone())));
    // Claude Code opens links with `$BROWSER <url>`; they go through `seat <url>` unless the seat uses the system
    // browser, in which case the person's own BROWSER, if any, is left alone.
    if seat.link() != Link::System {
        env.push(("BROWSER", Some(exe.display().to_string())));
    }
    if seat.agent == Agent::Claude && matches!(mode, Mode::ResumeMoved { .. }) {
        env.push((ACCOUNT_DIALOG_OFF, Some("1".into())));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn cfg() -> Config {
        Config::parse(
            r#"
            [[seat]]
            name = "a"
            config_dir = "/tmp/seat-a"
            link = "copy"
            [[seat]]
            name = "x"
            agent = "codex"
            config_dir = "/tmp/seat-x"
            "#,
        )
        .unwrap()
    }

    fn set(env: &[(&str, Option<String>)], k: &str) -> Option<String> {
        env.iter()
            .find(|(n, _)| *n == k)
            .and_then(|(_, v)| v.clone())
    }

    #[test]
    fn only_a_moved_session_skips_the_account_question() {
        let cfg = cfg();
        let a = cfg.seat("a").unwrap();
        let exe = Path::new("/bin/seat");
        let unattended = Mode::Unattended {
            prompt: "hi".into(),
            limit: Limit::ReadOnly,
        };
        let moved = Mode::ResumeMoved { id: "s".into() };
        let base = env(a, &Mode::Interactive, exe);
        assert_eq!(env(a, &unattended, exe), base);
        let resumed = env(a, &moved, exe);
        assert_eq!(set(&resumed, ACCOUNT_DIALOG_OFF).as_deref(), Some("1"));
        assert_eq!(&resumed[..base.len()], &base[..]);
        assert_eq!(set(&base, ACCOUNT_DIALOG_OFF), None);
        assert_eq!(
            set(&base, "CLAUDE_CONFIG_DIR").as_deref(),
            Some("/tmp/seat-a")
        );
        assert_eq!(set(&base, "SEATWISE_SEAT").as_deref(), Some("a"));
        assert_eq!(set(&base, "BROWSER").as_deref(), Some("/bin/seat"));
        // Codex has no such question, and its own home variable.
        let x = cfg.seat("x").unwrap();
        let codex = env(x, &moved, exe);
        assert_eq!(set(&codex, "CODEX_HOME").as_deref(), Some("/tmp/seat-x"));
        assert_eq!(set(&codex, ACCOUNT_DIALOG_OFF), None);
        assert!(!codex.iter().any(|(k, _)| *k == "BROWSER"), "{codex:?}");
    }

    #[test]
    fn each_mode_has_its_arguments() {
        let task = Mode::Unattended {
            prompt: "do".into(),
            limit: Limit::Task {
                permission_mode: Some("acceptEdits".into()),
            },
        };
        assert_eq!(
            args(Agent::Claude, &task).join(" "),
            "-p do --allowedTools mcp__seatwise --permission-mode acceptEdits"
        );
        assert_eq!(args(Agent::Codex, &task).join(" "), "exec do");
        let read = Mode::Unattended {
            prompt: "ask".into(),
            limit: Limit::ReadOnly,
        };
        assert_eq!(
            args(Agent::Claude, &read).join(" "),
            "-p ask --disallowedTools Bash Edit Write NotebookEdit"
        );
        assert_eq!(
            args(Agent::Codex, &read).join(" "),
            "exec --sandbox read-only ask"
        );
        let moved = Mode::ResumeMoved { id: "s".into() };
        assert_eq!(args(Agent::Claude, &moved).join(" "), "--resume s");
        assert!(args(Agent::Claude, &Mode::Interactive).is_empty());
        let cfg = cfg();
        assert_eq!(
            run_line(cfg.seat("a").unwrap(), &read).join(" "),
            "run a -- -p ask --disallowedTools Bash Edit Write NotebookEdit"
        );
    }
}
