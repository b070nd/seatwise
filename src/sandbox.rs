//! Sandboxes: how far a seat's sessions may reach, kept in the agent's own sandbox setting.
//!
//! - `read`   commands and file tools may read, not write (Codex `read-only`)
//! - `write`  commands write in the session's folder and the temp folder only (Codex `workspace-write`)
//! - `full`   no sandbox (Codex `danger-full-access`)
//!
//! `sandbox = "<level>"` sits on a seat, a role (`[role.<name>]`) or both. A role only tightens: the strictest
//! level among the seat and its roles wins, so a seat is never looser than its own setting. A seat with no level
//! anywhere is left alone, and a level removed from the config takes back what seatwise wrote: values it
//! replaced come back, unless they were changed since.
//!
//! seatwise writes the level into the seat's settings (Claude Code: the `sandbox` block of its settings.json,
//! with Bash commands running in the sandbox without a prompt and no way out of it; Codex: `sandbox_mode` in
//! its config.toml), so the desktop app and any tool starting the agent get it too, and passes it again with
//! every Claude Code session it starts, where it beats project and local settings. The sandbox itself is the
//! agent's: Claude Code's covers Bash and the commands it starts, and `read` also denies its file-writing tools.

use crate::config::{Agent, Config, Seat};
use crate::error::UserError;
use crate::settings::Write;
use crate::store;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A sandbox level, strictest first: `Read < Write < Full`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Read,
    Write,
    Full,
}

pub const LEVELS: [Level; 3] = [Level::Read, Level::Write, Level::Full];

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Read => "read",
            Level::Write => "write",
            Level::Full => "full",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        LEVELS.into_iter().find(|l| l.as_str() == s)
    }

    /// What the level lets a session do.
    pub fn what(self) -> &'static str {
        match self {
            Level::Read => "no writing outside temporary files",
            Level::Write => "writes in its folder and the temp folder only",
            Level::Full => "no sandbox",
        }
    }

    /// Codex's `sandbox_mode` for the level.
    pub fn codex_mode(self) -> &'static str {
        match self {
            Level::Read => "read-only",
            Level::Write => "workspace-write",
            Level::Full => "danger-full-access",
        }
    }
}

/// A level from the command line or a request, with a helpful refusal.
pub fn parse(s: &str) -> Result<Level> {
    Level::parse(s).ok_or_else(|| {
        UserError::new(format!(
            "'{s}' is not a sandbox level: use read, write or full"
        ))
        .into()
    })
}

/// The level a seat runs at and what set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub level: Level,
    /// "the seat" or "role 'reviewer'".
    pub from: String,
}

/// The strictest level among the seat's own and its roles'. None: not managed.
pub fn of(cfg: &Config, seat: &Seat) -> Option<Effective> {
    let mut best = seat.sandbox.map(|level| Effective {
        level,
        from: "the seat".into(),
    });
    // An off role's sandbox still holds: turning a role off never loosens a seat.
    for r in crate::team::roles_held(cfg, &seat.name) {
        if let Some(level) = cfg.roles.get(r).and_then(|x| x.sandbox)
            && best.as_ref().is_none_or(|b| level < b.level)
        {
            best = Some(Effective {
                level,
                from: format!("role '{r}'"),
            });
        }
    }
    best
}

/// The strictest level a seat's roles allow (what a request can't go past). None: no role sets one.
pub fn role_cap(cfg: &Config, seat: &str) -> Option<(Level, String)> {
    crate::team::roles_held(cfg, seat)
        .into_iter()
        .filter_map(|r| cfg.roles.get(r)?.sandbox.map(|l| (l, r.to_string())))
        .min_by_key(|(l, _)| *l)
}

/// The Claude Code settings for a level. `read` keeps commands out of the home folder and the seat's folders,
/// and denies the file-writing tools.
pub fn claude_settings(cfg: &Config, seat: &Seat, level: Level) -> Value {
    match level {
        Level::Full => json!({ "sandbox": { "enabled": false } }),
        Level::Write => json!({ "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": true,
            "allowUnsandboxedCommands": false,
        }}),
        Level::Read => {
            let home = crate::paths::home();
            let mut deny = vec![home.display().to_string()];
            for f in cfg.folders_of(&seat.name) {
                if !f.starts_with(&home) {
                    deny.push(f.display().to_string());
                }
            }
            json!({
                "sandbox": {
                    "enabled": true,
                    "autoAllowBashIfSandboxed": true,
                    "allowUnsandboxedCommands": false,
                    "filesystem": { "denyWrite": deny },
                },
                "permissions": { "deny": ["Edit", "Write", "NotebookEdit"] },
            })
        }
    }
}

/// What seatwise last wrote for a seat, so a change or removal takes it back exactly.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Applied {
    level: Option<Level>,
    /// Claude Code: seatwise's writes into the seat's settings, newest first; while a new one is being written, the
    /// old ones too (a change cut short can still be taken back).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writes: Vec<Write>,
    /// Codex: `sandbox_mode` before seatwise set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_before: Option<String>,
    /// Codex: what seatwise set it to; while a new level is being written, the old one too. Another value is the user's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    codex_wrote: Vec<String>,
    /// Records from before `writes`: the settings added, and what earlier changes added.
    #[serde(default, skip_serializing)]
    claude: Value,
    #[serde(default, skip_serializing)]
    earlier: Vec<Value>,
}

impl Applied {
    /// The values of `sandbox_mode` that are seatwise's, an older record's included.
    fn codex_wrote(&self) -> Vec<String> {
        if !self.codex_wrote.is_empty() {
            return self.codex_wrote.clone();
        }
        let level = self.level.map(|l| l.codex_mode().to_string());
        level.into_iter().collect()
    }

    /// The Claude Code writes on record, an older record's included (it kept no values from before).
    fn claude_writes(&self) -> Vec<Write> {
        if !self.writes.is_empty() {
            return self.writes.clone();
        }
        std::iter::once(&self.claude)
            .chain(self.earlier.iter().rev())
            .filter(|a| !a.is_null())
            .map(|a| Write {
                added: a.clone(),
                before: Value::Null,
            })
            .collect()
    }
}

fn records() -> PathBuf {
    crate::paths::data_dir().join("sandbox")
}

fn record_file(seat: &Seat) -> PathBuf {
    crate::kept::file(&records(), seat, ".json")
}

fn codex_file(seat: &Seat) -> PathBuf {
    seat.config_dir().join("config.toml")
}

/// The `sandbox_mode` a Codex seat's config.toml sets. A missing file sets none; one that can't be read or parsed is
/// an error that names it.
pub fn codex_mode(seat: &Seat) -> Result<Option<String>> {
    let path = codex_file(seat);
    let Some(text) = store::read_text(&path)? else {
        return Ok(None);
    };
    let table = text
        .parse::<toml::Table>()
        .with_context(|| format!("{} is not valid TOML", path.display()))?;
    Ok(table
        .get("sandbox_mode")
        .and_then(|v| v.as_str())
        .map(String::from))
}

/// How a seat's files stand against its level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nothing to do (also: not managed and nothing written).
    Current,
    /// The level isn't in the seat's settings (new, changed, or edited away).
    Differs(Level),
    /// No level any more, but what seatwise wrote is still there.
    Leftover,
    /// The record of what seatwise wrote can't be read, so it can change nothing.
    Unknown(String),
}

pub fn state(cfg: &Config, seat: &Seat) -> State {
    let want = of(cfg, seat).map(|e| e.level);
    let had = match store::read_json::<Applied>(&record_file(seat)) {
        Ok(had) => had,
        Err(e) => return State::Unknown(format!("{e:#}")),
    };
    match want {
        None if had.is_some() => State::Leftover,
        None => State::Current,
        Some(level) => {
            let ok = match seat.agent {
                Agent::Claude => crate::settings::read(&crate::settings::file(seat))
                    .map(|s| crate::settings::holds(&s, &claude_settings(cfg, seat, level))),
                Agent::Codex => codex_mode(seat).map(|m| m.as_deref() == Some(level.codex_mode())),
            };
            // Settings that can't be read say nothing either way: unknown, not "differs".
            let ok = match ok {
                Ok(ok) => ok,
                Err(e) => return State::Unknown(format!("{e:#}")),
            };
            let recorded = had.is_some_and(|a| a.level == Some(level));
            if ok && recorded {
                State::Current
            } else {
                State::Differs(level)
            }
        }
    }
}

/// Bring the seat's settings to its level, taking back an earlier one. A note when it changed something.
pub fn enforce(cfg: &Config, seat: &Seat) -> Result<Option<String>> {
    if state(cfg, seat) == State::Current {
        return Ok(None);
    }
    let want = of(cfg, seat);
    let file = record_file(seat);
    let _lock = store::lock(&file)?;
    let had: Applied = store::read_json(&file)?.unwrap_or_default();
    match seat.agent {
        Agent::Claude => {
            let want_settings = want
                .as_ref()
                .map(|e| claude_settings(cfg, seat, e.level))
                .unwrap_or(Value::Null);
            let (writes, _) =
                crate::settings::own(cfg, seat, &had.claude_writes(), &want_settings, |w| {
                    save(
                        &file,
                        Some(Applied {
                            writes: w.to_vec(),
                            ..Applied::default()
                        }),
                    )
                })?;
            save(
                &file,
                want.as_ref().map(|e| Applied {
                    level: Some(e.level),
                    writes,
                    ..Applied::default()
                }),
            )?;
        }
        Agent::Codex => {
            let path = codex_file(seat);
            let text = store::read_text(&path)?.unwrap_or_default();
            let mut doc: toml_edit::DocumentMut = text
                .parse()
                .with_context(|| format!("{} is not valid TOML; fix it first", path.display()))?;
            let now = doc
                .get("sandbox_mode")
                .and_then(|v| v.as_str())
                .map(String::from);
            // A value that isn't the one seatwise wrote is the user's, and what a level is taken back to.
            let wrote = had.codex_wrote();
            let ours = now.as_ref().is_some_and(|n| wrote.contains(n));
            let before = if ours { had.codex_before } else { now };
            let level = want.as_ref().map(|e| e.level.codex_mode().to_string());
            match level.as_ref().or(before.as_ref()) {
                Some(mode) => doc["sandbox_mode"] = toml_edit::value(mode.as_str()),
                None => {
                    doc.remove("sandbox_mode");
                }
            }
            save(
                &file,
                Some(Applied {
                    codex_before: before.clone(),
                    codex_wrote: wrote.into_iter().chain(level.clone()).collect(),
                    ..Applied::default()
                }),
            )?;
            if doc.to_string() != text {
                store::write(&path, doc.to_string())?;
            }
            save(
                &file,
                want.as_ref().map(|e| Applied {
                    level: Some(e.level),
                    codex_before: before,
                    codex_wrote: level.into_iter().collect(),
                    ..Applied::default()
                }),
            )?;
        }
    }
    Ok(Some(match want {
        Some(e) => format!(
            "sandbox {} ({}) set by {}",
            e.level.as_str(),
            e.level.what(),
            e.from
        ),
        None => format!(
            "sandbox taken back: no level in the config any more{}",
            stays(seat)?.map_or_else(String::new, |s| format!("; {s}"))
        ),
    }))
}

/// Whether seatwise 0.21.1 or before has a level on record for a seat of this name, which isn't used.
pub fn recorded_before(seat: &Seat) -> Result<bool> {
    let file = records().join(format!("{}.json", seat.name));
    file.try_exists()
        .with_context(|| format!("looking for {}", file.display()))
}

/// What the seat's own settings still say about a sandbox once no level is set: values from before it, or ones an
/// earlier seatwise wrote whose record isn't told apart from another seat's.
pub fn stays(seat: &Seat) -> Result<Option<String>> {
    Ok(match seat.agent {
        Agent::Claude => {
            let file = crate::settings::file(seat);
            match crate::settings::read(&file)?.get("sandbox") {
                Some(v) if !v.is_null() => Some(format!(
                    "{} still has sandbox settings that seatwise has no record of writing",
                    crate::paths::contract(&file)
                )),
                _ => None,
            }
        }
        Agent::Codex => codex_mode(seat)?.map(|m| {
            format!(
                "{} says sandbox_mode = \"{m}\"",
                crate::paths::contract(&codex_file(seat))
            )
        }),
    })
}

fn save(record: &Path, a: Option<Applied>) -> Result<()> {
    match a {
        Some(a) => store::write_json(record, &a),
        None => match std::fs::remove_file(record) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        },
    }
}

/// One line for a seat: "read (no writing outside temporary files), set by role 'reviewer'" or "not managed".
pub fn label(cfg: &Config, seat: &Seat) -> String {
    match of(cfg, seat) {
        Some(e) => format!(
            "{} ({}), set by {}{}",
            e.level.as_str(),
            e.level.what(),
            e.from,
            if cfg!(windows) && seat.agent == Agent::Claude && e.level != Level::Full {
                "; Claude Code has no sandbox on Windows itself, only its permission rules hold"
            } else {
                ""
            }
        ),
        None => "not managed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_order_from_strictest() {
        assert!(Level::Read < Level::Write && Level::Write < Level::Full);
        assert_eq!(Level::parse(" Write "), Some(Level::Write));
        assert!(parse("none").is_err());
    }
}
