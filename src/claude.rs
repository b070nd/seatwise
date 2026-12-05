//! Reading and writing Claude Code's own files: the signed-in account and the hooks in settings.json.

use crate::config::{Agent, Config, Enforcement, Seat};
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    pub account_uuid: Option<String>,
    pub email: Option<String>,
    pub org_uuid: Option<String>,
    pub org_name: Option<String>,
    /// `organizationType`, e.g. `claude_pro`, `claude_max`, `claude_team`, `claude_enterprise`.
    pub org_type: Option<String>,
    /// `organizationRateLimitTier`, e.g. `default_claude_max_20x`.
    pub rate_tier: Option<String>,
    /// `seatTier` on team plans, e.g. `team_standard`, `team_premium`.
    pub seat_tier: Option<String>,
    /// Usage beyond the plan is billed (`hasExtraUsageEnabled`).
    pub extra_usage: bool,
    /// `claudeCodeTrialEndsAt`, as given.
    pub trial_ends: Option<String>,
}

/// `org_type` of a login by API key (billed per use, no plan).
pub const API_KEY: &str = "api_key";

/// The account a seat is signed into, from the agent's state file. `Ok(None)` is a sign-out: no file, or one that
/// records no account. A file that can't be read or isn't JSON says nothing, and is an error that names it.
pub fn account(seat: &Seat) -> Result<Option<Account>> {
    let Some(state) = read_state(&seat.state_file())? else {
        return Ok(None);
    };
    Ok(match seat.agent {
        Agent::Claude => claude_account(&state),
        Agent::Codex => codex_account(&state),
    })
}

/// Which account a seat is on, for telling whether something remembered is still about it: a digest, so that what
/// is kept names nobody. A sign-out is an account of its own; `None` is an account file that can't be read.
pub fn account_mark(seat: &Seat) -> Option<String> {
    let Some(a) = account(seat).ok()? else {
        return Some("none".into());
    };
    let who = format!("{:?}", (a.account_uuid, a.org_uuid, a.email));
    Some(
        Sha256::digest(who.as_bytes())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// [`account`] for display and for hiding identifiers, where "none to show" is all that's left to say. Anything that
/// allows or refuses asks [`account`].
pub fn read_account(seat: &Seat) -> Option<Account> {
    account(seat).ok().flatten()
}

fn read_state(path: &Path) -> Result<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))
        .map(Some)
}

/// A Codex login (`$CODEX_HOME/auth.json`): the ChatGPT account from the `id_token`'s claims. The file's layout is
/// not documented, so anything unexpected reads as "no account". An API-key login (`OPENAI_API_KEY` set, or
/// `auth_mode` naming an API key) is an account without an email or org, with the plan [`API_KEY`]. The key itself
/// is only checked for being there, never kept.
pub fn read_codex_account(auth_file: &Path) -> Option<Account> {
    codex_account(&read_state(auth_file).ok()??)
}

fn codex_account(auth: &Value) -> Option<Account> {
    let Some(token) = auth["tokens"]["id_token"].as_str() else {
        let has_key = auth["OPENAI_API_KEY"]
            .as_str()
            .is_some_and(|k| !k.trim().is_empty());
        let mode = auth["auth_mode"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let key_mode = mode.replace(['_', '-'], "") == "apikey";
        return (has_key || key_mode).then(|| Account {
            org_type: Some(API_KEY.into()),
            ..Account::default()
        });
    };
    let payload = token.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&base64url(payload)?).ok()?;
    let openai = &claims["https://api.openai.com/auth"];
    let s = |v: &Value| v.as_str().map(str::to_owned);
    Some(Account {
        account_uuid: s(&claims["sub"]),
        email: s(&claims["email"]),
        org_uuid: s(&openai["chatgpt_account_id"]).or_else(|| s(&auth["tokens"]["account_id"])),
        org_type: s(&openai["chatgpt_plan_type"]).map(|p| format!("chatgpt_{p}")),
        ..Account::default()
    })
}

/// Decode unpadded base64url (JWT segments).
fn base64url(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The account in a Claude Code state file (`.claude.json`).
pub fn read_account_from(state_file: &Path) -> Option<Account> {
    claude_account(&read_state(state_file).ok()??)
}

fn claude_account(state: &Value) -> Option<Account> {
    let account = state.get("oauthAccount")?;
    let field = |k: &str| account[k].as_str().map(str::to_owned);
    Some(Account {
        account_uuid: field("accountUuid"),
        email: field("emailAddress"),
        org_uuid: field("organizationUuid"),
        org_name: field("organizationName"),
        org_type: field("organizationType"),
        rate_tier: field("organizationRateLimitTier"),
        seat_tier: field("seatTier"),
        extra_usage: account["hasExtraUsageEnabled"].as_bool().unwrap_or(false),
        trial_ends: field("claudeCodeTrialEndsAt"),
    })
}

/// Tools whose input is checked against the folder assignments (config `tool_matcher` overrides): Claude Code's file
/// and shell tools, and every MCP tool.
pub const TOOL_MATCHER: &str =
    "^(Read|Edit|Write|MultiEdit|NotebookEdit|Glob|Grep|LS|Bash|PowerShell)$|^mcp__.*";

/// What seatwise's hooks on `seat` carry beside their command: the tool hook's matcher, and whether a hook that fails
/// to run is to block (`onFailure`, Claude Code 2.1.295 and later). Codex names its tools differently and has no such
/// field: every call is checked.
fn hook_shape<'a>(cfg: &'a Config, seat: &Seat) -> (Option<&'a str>, bool) {
    match seat.agent {
        Agent::Claude => (
            Some(cfg.tool_matcher.as_deref().unwrap_or(TOOL_MATCHER)),
            cfg.enforcement_of(seat) == Enforcement::Strict,
        ),
        Agent::Codex => (None, false),
    }
}

/// The version of what seatwise's hooks expect from the host and promise to it: the hook events and their input
/// fields, exit 2 to block, the JSON for a warning. It is stamped into each hook command (`--contract N`), so
/// `seat doctor` and the launcher can tell hooks written for another contract. Raise it when that changes.
pub const HOOK_CONTRACT: u32 = 1;

fn hook_command(exe: &Path, kind: &str, seat: &str) -> String {
    let exe = crate::quote::program(&exe.display().to_string());
    format!("{exe} hook {kind} {seat} --contract {HOOK_CONTRACT}")
}

/// A seatwise hook command taken apart: binary, kind (`prompt`/`tool`), seat, contract (none before 0.8.0).
fn parse_hook(command: &str) -> Option<(PathBuf, &str, &str, Option<u32>)> {
    let (exe, rest) = crate::quote::split_program(command, " hook ")?;
    let mut words = rest.split_whitespace();
    let kind = words.next()?;
    let seat = words.next()?;
    let contract = match (words.next(), words.next()) {
        (Some("--contract"), Some(n)) => Some(n.parse().ok()?),
        (None, _) => None,
        _ => return None,
    };
    Some((PathBuf::from(exe), kind, seat, contract))
}

/// The same file, also when reached through another path (a symlink such as `~/.local/bin/seat`).
fn same_binary(a: &Path, b: &Path) -> bool {
    a == b || matches!((dunce::canonicalize(a), dunce::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The hook contract a seat's installed hooks were written for (`None`: no hooks, or written before contracts).
pub fn hook_contract(seat: &Seat) -> Option<u32> {
    our_hooks(seat)?
        .iter()
        .filter_map(|c| parse_hook(c).and_then(|h| h.3))
        .min()
}

fn is_ours(command: &str) -> bool {
    parse_hook(command).is_some_and(|h| matches!(h.1, "prompt" | "tool"))
        // Also one edited by hand, say with something put in front.
        || command.contains("\" hook prompt ")
        || command.contains("\" hook tool ")
}

/// Whether a seat's settings.json has seatwise's hooks, and whether they point at this binary and seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    Missing,
    Current,
    /// Installed by another `seat` binary path or for another seat name: run `seat install-hooks`.
    Stale,
}

/// The commands of seatwise's hooks in a seat's settings.json (`None` when it can't be read).
fn our_hooks(seat: &Seat) -> Option<Vec<String>> {
    let settings = std::fs::read_to_string(seat.hooks_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())?;
    let mut ours = Vec::new();
    for event in ["UserPromptSubmit", "PreToolUse"] {
        for group in settings["hooks"][event].as_array().into_iter().flatten() {
            for h in group["hooks"].as_array().into_iter().flatten() {
                if let Some(c) = h["command"].as_str().filter(|c| is_ours(c)) {
                    ours.push(c.to_string());
                }
            }
        }
    }
    Some(ours)
}

pub fn hook_state(cfg: &Config, seat: &Seat, exe: &Path) -> HookState {
    let Some(ours) = our_hooks(seat) else {
        return HookState::Missing;
    };
    let current = |kind: &str| {
        ours.iter()
            .filter_map(|c| parse_hook(c))
            .any(|(e, k, s, c)| {
                k == kind && s == seat.name && c == Some(HOOK_CONTRACT) && same_binary(&e, exe)
            })
    };
    match ours.len() {
        0 => HookState::Missing,
        2 if current("prompt") && current("tool") && shaped(cfg, seat) => HookState::Current,
        _ => HookState::Stale,
    }
}

/// Whether the installed hooks have the matcher and failure handling the config calls for (see [`hook_shape`]).
fn shaped(cfg: &Config, seat: &Seat) -> bool {
    if cfg.enforcement_of(seat) == Enforcement::Off {
        return true;
    }
    let (matcher, block) = hook_shape(cfg, seat);
    let Some(settings) = std::fs::read_to_string(seat.hooks_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return false;
    };
    [("UserPromptSubmit", None), ("PreToolUse", matcher)]
        .iter()
        .all(|(event, matcher)| {
            settings["hooks"][event]
                .as_array()
                .into_iter()
                .flatten()
                .any(|g| {
                    g["matcher"].as_str() == *matcher
                        && g["hooks"].as_array().into_iter().flatten().any(|h| {
                            h["command"].as_str().is_some_and(is_ours)
                                && (h["onFailure"] == "block") == block
                        })
                })
        })
}

/// Remove seatwise's hook entries (and groups and event lists left empty by that), keeping everything else.
pub fn remove_hooks(settings: &mut Value) {
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    for event in ["UserPromptSubmit", "PreToolUse"] {
        let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
            continue;
        };
        groups.retain_mut(
            |group| match group.get_mut("hooks").and_then(Value::as_array_mut) {
                Some(entries) => {
                    let before = entries.len();
                    entries.retain(|h| !h["command"].as_str().is_some_and(is_ours));
                    before == 0 || !entries.is_empty()
                }
                None => true,
            },
        );
        if groups.is_empty() {
            hooks.remove(event);
        }
    }
    if hooks.is_empty() {
        settings.as_object_mut().unwrap().remove("hooks");
    }
}

/// Put seatwise's two hooks into `settings`, replacing earlier seatwise entries and keeping everything else.
pub fn merge_hooks(
    settings: &mut Value,
    exe: &Path,
    seat: &str,
    matcher: Option<&str>,
    block_on_failure: bool,
) {
    if !settings.is_object() {
        *settings = json!({});
    }
    if !settings["hooks"].is_object() {
        settings["hooks"] = json!({});
    }
    remove_hooks(settings);
    let hooks = settings
        .as_object_mut()
        .unwrap()
        .entry("hooks")
        .or_insert_with(|| json!({}));
    for (event, kind, matcher) in [
        ("UserPromptSubmit", "prompt", None),
        ("PreToolUse", "tool", matcher),
    ] {
        let list = hooks
            .as_object_mut()
            .unwrap()
            .entry(event)
            .or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let mut group =
            json!({ "hooks": [{ "type": "command", "command": hook_command(exe, kind, seat) }] });
        if block_on_failure {
            group["hooks"][0]["onFailure"] = json!("block");
        }
        if let Some(m) = matcher {
            group["matcher"] = json!(m);
        }
        list.as_array_mut().unwrap().push(group);
    }
}

/// Install, refresh or (when the seat's enforcement is off) remove the guard hooks in a seat's settings.json.
/// Returns whether hooks are now installed.
pub fn install_hooks(cfg: &Config, seat: &Seat, exe: &Path) -> Result<bool> {
    let wanted = cfg.enforcement_of(seat) != Enforcement::Off;
    edit_settings(cfg, seat, wanted, |settings| {
        if wanted {
            let (matcher, block) = hook_shape(cfg, seat);
            merge_hooks(settings, exe, &seat.name, matcher, block);
        } else {
            remove_hooks(settings);
        }
        Ok(())
    })?;
    Ok(wanted)
}

/// Change the file that holds a seat's hooks (Claude Code: settings.json) and keep everything else in it. A missing
/// file is only made when `create` is set. The file is written only if `change` changed something.
pub fn edit_settings(
    cfg: &Config,
    seat: &Seat,
    create: bool,
    change: impl FnOnce(&mut Value) -> Result<()>,
) -> Result<()> {
    let path = seat.hooks_file();
    if !create && matches!(path.try_exists(), Ok(false)) {
        return Ok(());
    }
    let mut settings = crate::store::read_settings(&path)?;
    let before = settings.clone();
    change(&mut settings)?;
    if settings != before {
        crate::store::write_json(&path, &settings)?;
        crate::sync::accept(seat, &cfg.track)?; // our own change is not drift
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_account_from_the_id_token() {
        let t = tempfile::tempdir().unwrap();
        // {"sub":"u1","email":"me@example.org","https://api.openai.com/auth":{"chatgpt_plan_type":"plus","chatgpt_account_id":"acc-1"}}
        let payload = "eyJzdWIiOiJ1MSIsImVtYWlsIjoibWVAZXhhbXBsZS5vcmciLCJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9wbGFuX3R5cGUiOiJwbHVzIiwiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjLTEifX0";
        let file = t.path().join("auth.json");
        std::fs::write(
            &file,
            json!({ "tokens": { "id_token": format!("h.{payload}.s"), "account_id": "acc-1" } })
                .to_string(),
        )
        .unwrap();
        let a = read_codex_account(&file).unwrap();
        assert_eq!(a.email.as_deref(), Some("me@example.org"));
        assert_eq!(a.org_uuid.as_deref(), Some("acc-1"));
        assert_eq!(a.org_type.as_deref(), Some("chatgpt_plus"));
        std::fs::write(&file, r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x"}"#).unwrap();
        let a = read_codex_account(&file).unwrap();
        assert_eq!(a.org_type.as_deref(), Some(API_KEY), "API-key login");
        assert_eq!((a.email, a.org_uuid), (None, None));
        std::fs::write(&file, r#"{"OPENAI_API_KEY":null}"#).unwrap();
        assert_eq!(
            read_codex_account(&file),
            None,
            "no key, no tokens: signed out"
        );
    }

    #[test]
    fn merge_is_idempotent_and_keeps_user_settings() {
        let mut s = json!({
            "model": "x",
            "hooks": { "PreToolUse": [
                { "matcher": "Bash", "hooks": [{ "type": "command", "command": "my-linter" }] },
                { "matcher": "Read", "hooks": [{ "type": "command", "command": "\"/old/seat\" hook tool w" }] }
            ]}
        });
        merge_hooks(
            &mut s,
            Path::new("/bin/seat"),
            "w",
            Some(TOOL_MATCHER),
            false,
        );
        merge_hooks(
            &mut s,
            Path::new("/bin/seat"),
            "w",
            Some(TOOL_MATCHER),
            false,
        );
        assert_eq!(s["model"], "x");
        let pre = s["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(
            pre.len(),
            2,
            "user group kept, old seatwise group replaced: {pre:?}"
        );
        assert_eq!(pre[0]["hooks"][0]["command"], "my-linter");
        assert_eq!(
            pre[1]["hooks"][0]["command"],
            format!("\"/bin/seat\" hook tool w --contract {HOOK_CONTRACT}")
        );
        assert_eq!(pre[1]["matcher"], TOOL_MATCHER);
        assert_eq!(s["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);

        remove_hooks(&mut s);
        assert_eq!(
            s,
            json!({
                "model": "x",
                "hooks": { "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "my-linter" }] }
                ]}
            }),
            "only the user's own hook is left"
        );
        let mut only_ours = json!({});
        merge_hooks(
            &mut only_ours,
            Path::new("/bin/seat"),
            "w",
            Some("Read"),
            true,
        );
        remove_hooks(&mut only_ours);
        assert_eq!(only_ours, json!({}), "no empty leftovers");
    }

    #[test]
    fn hook_commands_carry_the_contract() {
        let cmd = hook_command(Path::new("/my dir/seat"), "prompt", "w");
        assert_eq!(
            parse_hook(&cmd),
            Some((
                PathBuf::from("/my dir/seat"),
                "prompt",
                "w",
                Some(HOOK_CONTRACT)
            ))
        );
        assert_eq!(
            parse_hook("\"/old/seat\" hook tool w"),
            Some((PathBuf::from("/old/seat"), "tool", "w", None)),
            "hooks from before contracts"
        );
        assert_eq!(parse_hook("my-linter"), None);
    }
}
