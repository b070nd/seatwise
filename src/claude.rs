//! Reading and writing Claude Code's own files: the signed-in account and the hooks in settings.json.

use crate::config::{Agent, Config, Enforcement, Seat};
use anyhow::Result;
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
    Ok(crate::state::read(seat)?.and_then(|s| s.account()))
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
    // `seat` refuses a word it doesn't know, and the hook fails.
    if words.next().is_some() {
        return None;
    }
    Some((PathBuf::from(exe), kind, seat, contract))
}

/// The same file, also when reached through another path (a symlink such as `~/.local/bin/seat`).
fn same_binary(a: &Path, b: &Path) -> bool {
    a == b || matches!((dunce::canonicalize(a), dunce::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The hook contract a seat's installed hooks were written for (`None`: no hooks, or written before contracts).
pub fn hook_contract(seat: &Seat) -> Option<u32> {
    our_hooks(&crate::settings::read(&seat.hooks_file()).ok()?)
        .iter()
        .filter_map(|h| parse_hook(h.command).and_then(|h| h.3))
        .min()
}

/// The program of a command in the form of seatwise's hooks, also of one edited by hand, say with something put in front.
fn hook_program(command: &str) -> Option<&str> {
    [" hook prompt ", " hook tool "].iter().find_map(|form| {
        let (before, _) = command.split_once(form)?;
        let path = before
            .strip_suffix('"')
            .or_else(|| before.strip_suffix('\''))?;
        Some(path.rsplit(['"', '/', '\\', '\'']).next().unwrap_or(path))
    })
}

/// Only seatwise's own: another program can have hooks of the same form. It goes by the name of the program, so that one
/// at an old path is still known.
fn is_ours(command: &str) -> bool {
    hook_program(command).is_some_and(is_seatwise)
}

/// Whether a program of this name, with or without its path, is seatwise: by the names it is released under, or the one
/// in use.
pub fn is_seatwise(program: &str) -> bool {
    // Only `.exe` goes: in `seat-0.23.1` the rest is the name. A record can come from another system: both separators.
    let plain = |n: &str| {
        let n = n
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(n)
            .to_ascii_lowercase();
        n.strip_suffix(".exe").map(String::from).unwrap_or(n)
    };
    let name = plain(program);
    let me = std::env::current_exe().ok();
    let me = me.as_deref().and_then(Path::file_name);
    ["seat", "seatwise"].contains(&name.as_str())
        || me.is_some_and(|m| plain(&m.to_string_lossy()) == name)
}

/// The programs of hooks in seatwise's form that aren't known to be seatwise's: left alone, and named by `seat doctor`.
pub fn lookalike_hooks(seat: &Seat) -> Vec<String> {
    let Ok(settings) = crate::settings::read(&seat.hooks_file()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = hooks_of(&settings)
        .filter(|h| !is_ours(h.command))
        .filter_map(|h| hook_program(h.command).map(String::from))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Whether a seat's settings.json has seatwise's hooks, and whether they point at this binary and seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookState {
    Missing,
    Current,
    /// Installed by another `seat` binary path or for another seat name: run `seat install-hooks`.
    Stale,
    /// The file that holds them can't be read: why. Not missing, since nothing is known.
    Unknown(String),
}

/// A command hook where it stands in a seat's settings.
struct Hook<'a> {
    event: &'static str,
    group: &'a Value,
    entry: &'a Value,
    command: &'a str,
}

const EVENTS: [&str; 2] = ["UserPromptSubmit", "PreToolUse"];

fn items(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array().into_iter().flatten()
}

/// The hooks for the events seatwise uses, whoever's they are.
fn hooks_of(settings: &Value) -> impl Iterator<Item = Hook<'_>> {
    EVENTS.into_iter().flat_map(move |event| {
        items(&settings["hooks"][event]).flat_map(move |group| {
            items(&group["hooks"]).filter_map(move |entry| {
                let command = entry["command"].as_str()?;
                Some(Hook {
                    event,
                    group,
                    entry,
                    command,
                })
            })
        })
    })
}

fn our_hooks(settings: &Value) -> Vec<Hook<'_>> {
    hooks_of(settings).filter(|h| is_ours(h.command)).collect()
}

/// Current only when each hook stands, as a whole, as [`merge_hooks`] writes it: the right check under the right event,
/// for this seat and binary, with its matcher and what happens when it fails.
pub fn hook_state(cfg: &Config, seat: &Seat, exe: &Path) -> HookState {
    let settings = match crate::settings::read(&seat.hooks_file()) {
        Ok(s) => s,
        Err(e) => return HookState::Unknown(format!("{e:#}")),
    };
    let ours = our_hooks(&settings);
    let off = cfg.enforcement_of(seat) == Enforcement::Off;
    let (matcher, block) = hook_shape(cfg, seat);
    let stands = |event: &str, kind: &str, matcher: Option<&str>| {
        ours.iter().any(|h| {
            let named = parse_hook(h.command).is_some_and(|(e, k, s, c)| {
                k == kind && s == seat.name && c == Some(HOOK_CONTRACT) && same_binary(&e, exe)
            });
            h.event == event
                && named
                && (off
                    || h.group["matcher"].as_str() == matcher
                        && *h.entry == hook_entry(h.command, block))
        })
    };
    match ours.len() {
        0 => HookState::Missing,
        2 if stands(EVENTS[0], "prompt", None) && stands(EVENTS[1], "tool", matcher) => {
            HookState::Current
        }
        _ => HookState::Stale,
    }
}

fn hook_entry(command: &str, block_on_failure: bool) -> Value {
    let mut entry = json!({ "type": "command", "command": command });
    if block_on_failure {
        entry["onFailure"] = json!("block");
    }
    entry
}

/// Remove seatwise's hook entries (and groups and event lists left empty by that), keeping everything else.
pub fn remove_hooks(settings: &mut Value) {
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    for event in EVENTS {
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
    for (event, kind, matcher) in [(EVENTS[0], "prompt", None), (EVENTS[1], "tool", matcher)] {
        let list = hooks
            .as_object_mut()
            .unwrap()
            .entry(event)
            .or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let entry = hook_entry(&hook_command(exe, kind, seat), block_on_failure);
        let mut group = json!({ "hooks": [entry] });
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
    crate::settings::edit(cfg, seat, wanted, |settings| {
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(parse_hook(&format!("{cmd} --more")), None);
    }
}
