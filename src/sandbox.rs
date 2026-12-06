//! Sandboxes: how far a seat's sessions may reach, kept in the agent's own sandbox setting.
//!
//! - `read`   commands and file tools may read, not write (Codex `read-only`)
//! - `write`  commands write in the session's folder and the temp folder only (Codex `workspace-write`)
//! - `full`   no sandbox (Codex `danger-full-access`)
//!
//! `sandbox = "<level>"` sits on a seat, a role (`[role.<name>]`) or both. A role only tightens: the strictest
//! level among the seat and its roles wins, so a seat is never looser than its own setting. A seat with no level
//! anywhere is left alone, and a level removed from the config takes back what seatwise wrote.
//!
//! seatwise writes the level into the seat's settings (Claude Code: the `sandbox` block of its settings.json,
//! with Bash commands running in the sandbox without a prompt and no way out of it; Codex: `sandbox_mode` in
//! its config.toml), so the desktop app and any tool starting the agent get it too, and passes it again with
//! every Claude Code session it starts, where it beats project and local settings. The sandbox itself is the
//! agent's: Claude Code's covers Bash and the commands it starts, and `read` also denies its file-writing tools.

use crate::config::{Agent, Config, Seat};
use crate::error::UserError;
use crate::store;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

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
            Level::Read => "reads, writes nothing",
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

/// Add `add` to `into`: objects merged, list items added once, other values replaced.
pub fn add(into: &mut Value, add: &Value) {
    if !into.is_object() {
        *into = json!({});
    }
    let (Some(dst), Some(src)) = (into.as_object_mut(), add.as_object()) else {
        return;
    };
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => self::add(old, v),
            (Some(Value::Array(old)), Value::Array(items)) => {
                for i in items {
                    if !old.contains(i) {
                        old.push(i.clone());
                    }
                }
            }
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Take back what `add` put in: values still as written are removed, list items too, and objects left empty.
fn take(from: &mut Value, added: &Value) {
    let (Some(dst), Some(src)) = (from.as_object_mut(), added.as_object()) else {
        return;
    };
    for (k, v) in src {
        let gone = match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => {
                take(old, v);
                old.as_object().is_some_and(|o| o.is_empty())
            }
            (Some(Value::Array(old)), Value::Array(items)) => {
                old.retain(|i| !items.contains(i));
                old.is_empty()
            }
            (Some(old), _) => old == v,
            (None, _) => false,
        };
        if gone {
            dst.remove(k);
        }
    }
}

/// What `add(have, want)` would put in that isn't there yet: what seatwise records as its own.
pub(crate) fn missing(have: &Value, want: &Value) -> Value {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => {
            let mut out = serde_json::Map::new();
            for (k, v) in w {
                let m = match h.get(k) {
                    Some(x) => missing(x, v),
                    None => v.clone(),
                };
                if !m.is_null() {
                    out.insert(k.clone(), m);
                }
            }
            if out.is_empty() {
                Value::Null
            } else {
                Value::Object(out)
            }
        }
        (Value::Array(h), Value::Array(w)) => {
            let new: Vec<Value> = w.iter().filter(|i| !h.contains(i)).cloned().collect();
            if new.is_empty() {
                Value::Null
            } else {
                Value::Array(new)
            }
        }
        _ if have == want => Value::Null,
        _ => want.clone(),
    }
}

/// Whether everything in `want` is in `have`.
fn holds(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => {
            w.iter().all(|(k, v)| h.get(k).is_some_and(|x| holds(x, v)))
        }
        (Value::Array(h), Value::Array(w)) => w.iter().all(|i| h.contains(i)),
        _ => have == want,
    }
}

/// What seatwise last wrote for a seat, so a change or removal takes it back exactly.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Applied {
    level: Option<Level>,
    /// The Claude Code settings added.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    claude: Value,
    /// Codex: `sandbox_mode` before seatwise set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_before: Option<String>,
    /// What an earlier change added, while a newer one is being written: taken back too if that was cut short.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier: Vec<Value>,
}

fn record_file(seat: &str) -> PathBuf {
    crate::paths::data_dir()
        .join("sandbox")
        .join(format!("{seat}.json"))
}

fn record(seat: &str) -> Result<Option<Applied>> {
    store::read_json(&record_file(seat))
}

fn codex_file(seat: &Seat) -> PathBuf {
    seat.config_dir().join("config.toml")
}

fn codex_mode(seat: &Seat) -> Option<String> {
    std::fs::read_to_string(codex_file(seat))
        .ok()?
        .parse::<toml::Table>()
        .ok()?
        .get("sandbox_mode")?
        .as_str()
        .map(String::from)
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
    let had = match record(&seat.name) {
        Ok(had) => had,
        Err(e) => return State::Unknown(e.to_string()),
    };
    match want {
        None if had.is_some() => State::Leftover,
        None => State::Current,
        Some(level) => {
            let ok = match seat.agent {
                Agent::Claude => store::read_settings(&seat.hooks_file())
                    .is_ok_and(|s| holds(&s, &claude_settings(cfg, seat, level))),
                Agent::Codex => codex_mode(seat).as_deref() == Some(level.codex_mode()),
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
    let first = record(&seat.name)?;
    let fresh = first.is_none();
    let had = first.unwrap_or_default();
    match seat.agent {
        Agent::Claude => {
            let path = seat.hooks_file();
            let mut settings = store::read_settings(&path)?;
            if !settings.is_object() {
                bail!("{} is not a JSON object", path.display());
            }
            let mut earlier = had.earlier.clone();
            earlier.push(had.claude.clone());
            earlier.retain(|a| !a.is_null());
            earlier.iter().for_each(|a| take(&mut settings, a));
            let want_settings = want
                .as_ref()
                .map(|e| claude_settings(cfg, seat, e.level))
                .unwrap_or(Value::Null);
            let added = missing(&settings, &want_settings);
            add(&mut settings, &want_settings);
            // What is about to be added is on record first: a change cut short can still be taken back.
            save(
                &seat.name,
                Some(Applied {
                    claude: added.clone(),
                    earlier,
                    ..Applied::default()
                }),
            )?;
            store::write_json(&path, &settings)?;
            crate::sync::accept(seat, &cfg.track)?; // our own change is not drift
            save(
                &seat.name,
                want.as_ref().map(|e| Applied {
                    level: Some(e.level),
                    claude: added,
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
            let before = if fresh {
                doc.get("sandbox_mode")
                    .and_then(|v| v.as_str())
                    .map(String::from)
            } else {
                had.codex_before.clone()
            };
            match &want {
                Some(e) => {
                    doc["sandbox_mode"] = toml_edit::value(e.level.codex_mode());
                }
                None => match &before {
                    Some(b) => doc["sandbox_mode"] = toml_edit::value(b.as_str()),
                    None => {
                        doc.remove("sandbox_mode");
                    }
                },
            }
            save(
                &seat.name,
                Some(Applied {
                    codex_before: before.clone(),
                    ..Applied::default()
                }),
            )?;
            store::write(&path, doc.to_string())?;
            save(
                &seat.name,
                want.as_ref().map(|e| Applied {
                    level: Some(e.level),
                    codex_before: before,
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
        None => "sandbox taken back: no level in the config any more".into(),
    }))
}

fn save(seat: &str, a: Option<Applied>) -> Result<()> {
    let path = record_file(seat);
    match a {
        Some(a) => store::write_json(&path, &a),
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        },
    }
}

/// One line for a seat: "read (reads, writes nothing), set by role 'reviewer'" or "not managed".
pub fn label(cfg: &Config, seat: &Seat) -> String {
    match of(cfg, seat) {
        Some(e) => format!(
            "{} ({}), set by {}",
            e.level.as_str(),
            e.level.what(),
            e.from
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

    #[test]
    fn add_and_take_leave_the_users_own_settings() {
        let mut s = json!({
            "model": "x",
            "sandbox": { "network": { "allowedDomains": ["github.com"] } },
            "permissions": { "deny": ["Bash(rm *)"] },
        });
        let before = s.clone();
        let ours = json!({
            "sandbox": { "enabled": true, "filesystem": { "denyWrite": ["/h"] } },
            "permissions": { "deny": ["Edit", "Bash(rm *)"] },
        });
        let added = missing(&s, &ours);
        add(&mut s, &ours);
        assert!(holds(&s, &ours));
        assert_eq!(s["permissions"]["deny"], json!(["Bash(rm *)", "Edit"]));
        // The user's own deny rule was there first, so it isn't seatwise's to take back.
        take(&mut s, &added);
        assert_eq!(s, before);
    }
}
