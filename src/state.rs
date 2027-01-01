//! A seat's state file: Claude Code's `.claude.json` (`~/.claude.json` for the default config folder, else inside
//! the config folder) and Codex's `auth.json`. The agent writes it; seatwise reads three facts from it: the account
//! signed in, the tool servers (`mcpServers`) and the projects the seat knows (`projects`).
//!
//! One error policy for all three. Only a missing file says "nothing": signed out, no servers, no projects. A file
//! that can't be read, isn't JSON or isn't a JSON object, or a fact of the wrong shape, is an error that names the
//! file, and the file stays as it is. (The account is the exception inside a readable file: an `oauthAccount` or a
//! Codex token that can't be made sense of reads as signed out, as it always has.)
//!
//! Nothing writes it yet. Claude Code rewrites the whole file from its own copy while a session runs and doesn't
//! honour seatwise's lock, so a writer added here (folder trust, `projects["<path>"].hasTrustDialogAccepted`) must
//! change only its own key on a fresh read, replace the file at once (`store::write`), read it back and redo the
//! change when the agent replaced the file in between, and still expect a running session to write its older copy
//! over it later.

use crate::claude::{API_KEY, Account};
use crate::config::{Agent, Seat};
use anyhow::{Result, bail};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The state file of the agent's config folder `dir`.
pub fn file_in(dir: &Path, agent: Agent) -> PathBuf {
    let home = crate::paths::home();
    match agent {
        Agent::Codex => dir.join("auth.json"),
        Agent::Claude if dir == home.join(agent.default_dir()) => home.join(".claude.json"),
        Agent::Claude => dir.join(".claude.json"),
    }
}

/// The seat's state file.
pub fn file(seat: &Seat) -> PathBuf {
    file_in(&seat.config_dir(), seat.agent)
}

/// A state file as read.
#[derive(Debug, Clone)]
pub struct State {
    file: PathBuf,
    agent: Agent,
    value: Map<String, Value>,
}

/// The seat's state file. `Ok(None)`: there is none.
pub fn read(seat: &Seat) -> Result<Option<State>> {
    read_at(&file(seat), seat.agent)
}

/// The state file at `file`, kept by `agent`. `Ok(None)`: there is none.
pub fn read_at(file: &Path, agent: Agent) -> Result<Option<State>> {
    let Some(value) = crate::store::read_json::<Value>(file)? else {
        return Ok(None);
    };
    let Value::Object(value) = value else {
        bail!(
            "{} is not a JSON object; leaving it as it is",
            file.display()
        );
    };
    Ok(Some(State {
        file: file.to_path_buf(),
        agent,
        value,
    }))
}

impl State {
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The account signed in. None: signed out (or nothing seatwise can make sense of).
    pub fn account(&self) -> Option<Account> {
        match self.agent {
            Agent::Claude => claude_account(&self.value),
            Agent::Codex => codex_account(&self.value),
        }
    }

    /// The tool servers Claude Code keeps for the seat (`mcpServers`), by name.
    pub fn servers(&self) -> Result<Map<String, Value>> {
        match self.value.get("mcpServers") {
            None | Some(Value::Null) => Ok(Map::new()),
            Some(Value::Object(m)) => Ok(m.clone()),
            Some(_) => bail!("{}: mcpServers is not an object", self.file.display()),
        }
    }

    /// The project folders the seat knows (`projects`), as Claude Code spells them.
    pub fn projects(&self) -> Result<Vec<PathBuf>> {
        match self.value.get("projects") {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Object(m)) => Ok(m.keys().map(PathBuf::from).collect()),
            Some(_) => bail!("{}: projects is not an object", self.file.display()),
        }
    }
}

/// What a field says; an empty one says nothing.
fn text(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn claude_account(state: &Map<String, Value>) -> Option<Account> {
    let account = state.get("oauthAccount")?;
    let field = |k: &str| text(&account[k]);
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

/// A Codex login (`$CODEX_HOME/auth.json`): the ChatGPT account from the `id_token`'s claims. The file's layout is
/// not documented, so anything unexpected inside it reads as "no account". An API-key login (`OPENAI_API_KEY` set, or
/// `auth_mode` naming an API key) is an account without an email or org, with the plan [`API_KEY`]. The key itself
/// is only checked for being there, never kept.
fn codex_account(auth: &Map<String, Value>) -> Option<Account> {
    let at = |k: &str| auth.get(k).unwrap_or(&Value::Null);
    let Some(token) = at("tokens")["id_token"].as_str() else {
        let has_key = at("OPENAI_API_KEY")
            .as_str()
            .is_some_and(|k| !k.trim().is_empty());
        let mode = at("auth_mode")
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
    let s = text;
    Some(Account {
        account_uuid: s(&claims["sub"]),
        email: s(&claims["email"]),
        org_uuid: s(&openai["chatgpt_account_id"]).or_else(|| s(&at("tokens")["account_id"])),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_account_from_the_id_token() {
        let t = tempfile::tempdir().unwrap();
        // {"sub":"u1","email":"me@example.org","https://api.openai.com/auth":{"chatgpt_plan_type":"plus","chatgpt_account_id":"acc-1"}}
        let payload = "eyJzdWIiOiJ1MSIsImVtYWlsIjoibWVAZXhhbXBsZS5vcmciLCJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9wbGFuX3R5cGUiOiJwbHVzIiwiY2hhdGdwdF9hY2NvdW50X2lkIjoiYWNjLTEifX0";
        let file = t.path().join("auth.json");
        let account = || read_at(&file, Agent::Codex).unwrap().unwrap().account();
        std::fs::write(
            &file,
            json!({ "tokens": { "id_token": format!("h.{payload}.s"), "account_id": "acc-1" } })
                .to_string(),
        )
        .unwrap();
        let a = account().unwrap();
        assert_eq!(a.email.as_deref(), Some("me@example.org"));
        assert_eq!(a.org_uuid.as_deref(), Some("acc-1"));
        assert_eq!(a.org_type.as_deref(), Some("chatgpt_plus"));
        std::fs::write(&file, r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x"}"#).unwrap();
        let a = account().unwrap();
        assert_eq!(a.org_type.as_deref(), Some(API_KEY), "API-key login");
        assert_eq!((a.email, a.org_uuid), (None, None));
        std::fs::write(&file, r#"{"OPENAI_API_KEY":null}"#).unwrap();
        assert_eq!(account(), None, "no key, no tokens: signed out");
    }

    #[test]
    fn only_a_missing_file_says_nothing() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join(".claude.json");
        assert!(read_at(&file, Agent::Claude).unwrap().is_none());
        for damaged in ["{", "[]", "null"] {
            std::fs::write(&file, damaged).unwrap();
            let e = read_at(&file, Agent::Claude).unwrap_err();
            assert!(
                format!("{e:#}").contains(".claude.json"),
                "{damaged}: {e:#}"
            );
        }
        std::fs::write(&file, r#"{"mcpServers": [], "projects": "x"}"#).unwrap();
        let s = read_at(&file, Agent::Claude).unwrap().unwrap();
        assert!(s.servers().is_err() && s.projects().is_err());
        assert_eq!(s.account(), None);
        std::fs::write(&file, r#"{"projects": {"/p": {}}}"#).unwrap();
        let s = read_at(&file, Agent::Claude).unwrap().unwrap();
        assert_eq!(s.projects().unwrap(), vec![PathBuf::from("/p")]);
        assert!(s.servers().unwrap().is_empty());
    }
}
