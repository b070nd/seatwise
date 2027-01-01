//! The machine-readable interface: `--json` on `owner`, `list`, `ps`, `explain`, `doctor` and `check`
//! (which is built in `check`), for orchestrators (IDEs,
//! CI, agent frameworks) that need to ask "which seat?" before they start an agent.
//!
//! Every document is a JSON object with `"schema": SCHEMA`. Within a schema version fields are only ever added;
//! renaming or removing one, or changing its meaning, raises the version. Account identifiers (org UUIDs and names,
//! emails, account ids) are never part of it, and the usual redaction applies on top.

use crate::claude::{self, HookState};
use crate::config::{Config, Enforcement, Owner, Seat};
use crate::status::{Identity, SeatStatus};
use crate::{doctor, folders, paths, preset, ps};
use serde_json::{Value, json};
use std::path::Path;

/// The version of the JSON documents below.
pub const SCHEMA: u32 = 1;

fn hooks(state: &HookState) -> &'static str {
    match state {
        HookState::Missing => "missing",
        HookState::Current => "current",
        HookState::Stale => "outdated",
        HookState::Unknown(_) => "unknown",
    }
}

/// `seat owner --json`: who owns a folder and which seat `seat run auto` would start there.
pub fn owner(cfg: &Config, path: &Path) -> Value {
    let (kind, owner) = match folders::owner_of(cfg, path) {
        Some(Owner::Seat(s)) => ("seat", Some(s.to_string())),
        Some(Owner::Any) => ("any", None),
        Some(Owner::Nobody) => ("none", None),
        None => ("unassigned", None),
    };
    let run = crate::launch::auto_seat(cfg, path);
    json!({
        "schema": SCHEMA,
        "path": path.display().to_string(),
        "kind": kind,
        "owner": owner,
        "run_seat": run.map(|s| s.name.clone()),
        "run_agent": run.map(|s| s.agent.as_str()),
        "enforcement": run.map(|s| cfg.enforcement_of(s).as_str()),
    })
}

/// `seat list --json`: every seat's state.
pub fn seats(cfg: &Config, exe: &Path) -> Value {
    let seats: Vec<Value> = cfg
        .seats
        .iter()
        .map(|seat| seat_doc(cfg, seat, exe))
        .collect();
    json!({ "schema": SCHEMA, "seats": seats })
}

fn seat_doc(cfg: &Config, seat: &Seat, exe: &Path) -> Value {
    let st = SeatStatus::of(cfg, seat, exe);
    let identity = match st.identity {
        Identity::SignedOut => "signed_out",
        Identity::LoggedOut => "logged_out",
        Identity::Unpinned => "unpinned",
        Identity::Ok => "ok",
        Identity::Wrong(_) => "wrong",
        Identity::Unreadable(_) => "unknown",
    };
    let folders: Vec<String> = cfg
        .folders_of(&seat.name)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    json!({
        "name": seat.name,
        "aliases": seat.aliases,
        "agent": seat.agent.as_str(),
        "enabled": cfg.is_enabled(seat),
        "config_dir": seat.config_dir().display().to_string(),
        "signed_in": st.account.is_some() && st.identity != Identity::LoggedOut,
        "identity": identity,
        "desktop_account": st.desktop.as_ref().map(|d| d.as_str()),
        "desktop_account_seen": st.desktop.as_ref().and_then(|d| d.seen()),
        "pinned": seat.org_uuid.is_some() || seat.email.is_some(),
        "plan": st.plan_label(),
        "enforcement": st.enforcement.as_str(),
        "guard_configured": st.enforcement != Enforcement::Off && st.hooks_ok(),
        "hooks": hooks(&st.hooks),
        "hook_contract": claude::hook_contract(seat),
        "link": st.link_label(),
        "profile": seat.profile,
        "folders": folders,
    })
}

/// `seat ps --json`: the agent sessions running now.
pub fn sessions(cfg: &Config) -> anyhow::Result<Value> {
    let list: Vec<Value> = ps::sessions(cfg)?
        .into_iter()
        .map(|s| session_doc(&s))
        .collect();
    Ok(json!({ "schema": SCHEMA, "sessions": list }))
}

fn session_doc(s: &ps::Session) -> Value {
    json!({
        "seat": s.seat,
        "pid": s.pid,
        "minutes": s.minutes,
        "preset": s.preset,
        "cwd": s.cwd.as_ref().map(|c| c.display().to_string()),
    })
}

/// `seat explain --json`: what a session in a folder would run with.
pub fn explain(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> anyhow::Result<Value> {
    let mut doc = json!(preset::explained(cfg, seat, dir, with)?);
    doc["schema"] = json!(SCHEMA);
    Ok(doc)
}

/// `seat doctor --json`: the findings; `ok` is false when one is an error (the exit code is 1 then, too).
///
/// `repaired` is whether every repair that was tried helped; `None` when none was asked for.
pub fn doctor(findings: &[doctor::Finding], repaired: Option<bool>) -> Value {
    let list: Vec<Value> = findings
        .iter()
        .map(|f| {
            json!({
                "level": match f.level {
                    doctor::Level::Error => "error",
                    doctor::Level::Warn => "warn",
                    doctor::Level::Info => "info",
                },
                "message": f.message,
                "fixable": f.fix.is_some(),
            })
        })
        .collect();
    json!({
        "schema": SCHEMA,
        "ok": !findings.iter().any(|f| f.level == doctor::Level::Error),
        "repaired": repaired,
        "config": paths::config_file().display().to_string(),
        "config_format": crate::config::CONFIG_VERSION,
        "hook_contract": claude::HOOK_CONTRACT,
        "findings": list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/stability.md promises these. The other documents are held by `tests/cli.rs`; what runs on this computer
    /// isn't a test's to read.
    #[test]
    fn a_running_session_keeps_its_fields() {
        let doc = session_doc(&ps::Session {
            pid: 7,
            seat: "a".into(),
            unplaced: false,
            cwd: Some("/w".into()),
            minutes: 3,
            preset: None,
        });
        assert_eq!(
            doc,
            json!({ "seat": "a", "pid": 7, "minutes": 3, "preset": null, "cwd": "/w" })
        );
    }
}
