//! Tasks kept in Kuayle, a self-hosted issue tracker (<https://kuayle.com>), instead of seatwise's own board.
//!
//! Kuayle holds the truth about a task: its title, description and status, whom it is addressed to (label `to:dev`)
//! and which seat has it (label `seat:b`). A task is an issue of one Kuayle team; an issue people make there is a task
//! for the seats, under its identifier (`SW-9`). What only this computer can know stays on the board: which processes
//! a claim rests on, a chain's next steps, the folder to work in.
//!
//! The token is a vault secret, read when seatwise talks to Kuayle and never put where an agent reads.

use crate::board::{Status, Task};
use crate::config::Config;
use crate::error::UserError;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

/// `[tasks]`: where the team's tasks live.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tasks {
    /// "local" (default): seatwise's own board; "kuayle": a Kuayle instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// The instance, e.g. `https://kuayle.example.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The workspace's slug, as in the app's URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The team's key (the prefix of its issues' identifiers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The vault secret holding a personal access token (scopes: teams:read, issues:read, issue:create, issue:update,
    /// labels:read, label:manage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl Tasks {
    pub fn is_local(&self) -> bool {
        *self == Tasks::default()
    }

    pub fn kuayle(&self) -> bool {
        self.store.as_deref() == Some("kuayle")
    }
}

pub fn validate(cfg: &Config) -> Result<()> {
    let t = &cfg.tasks;
    match t.store.as_deref() {
        None | Some("local") => Ok(()),
        Some("kuayle") => {
            for (k, v) in [
                ("url", &t.url),
                ("workspace", &t.workspace),
                ("team", &t.team),
                ("token", &t.token),
            ] {
                if v.as_deref().is_none_or(str::is_empty) {
                    bail!("[tasks] with store = \"kuayle\" needs {k}");
                }
            }
            let token = t.token.as_deref().unwrap_or_default();
            match cfg.vault.get(token) {
                Some(e) if e.kind == crate::vault::Kind::Secret => Ok(()),
                _ => bail!(
                    "[tasks] token '{token}' isn't a secret in the vault: seat vault add {token}, then seat vault set {token}"
                ),
            }
        }
        Some(other) => bail!("[tasks] store is \"local\" or \"kuayle\", not \"{other}\""),
    }
}

/// An issue as seatwise reads it.
#[derive(Debug, Clone, Deserialize)]
pub struct Issue {
    pub identifier: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub status_info: StatusInfo,
    #[serde(default)]
    pub labels: Vec<Label>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusInfo {
    pub category: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    #[serde(default)]
    pub id: String,
    pub name: String,
}

impl Issue {
    fn label(&self, prefix: &str) -> Option<String> {
        self.labels
            .iter()
            .find_map(|l| l.name.strip_prefix(prefix).map(str::to_string))
    }

    fn has(&self, name: &str) -> bool {
        self.labels.iter().any(|l| l.name == name)
    }

    /// The task's status from the issue's status category (a failed task is a cancelled issue marked `failed`).
    pub fn status(&self) -> Status {
        match self.status_info.category.as_str() {
            "started" => Status::Claimed,
            "completed" => Status::Done,
            "cancelled" if self.has(FAILED) => Status::Failed,
            "cancelled" => Status::Cancelled,
            _ => Status::Open,
        }
    }

    /// The issue's truth laid over what this computer knows of the task.
    pub fn onto(&self, t: &mut Task) {
        t.title = self.title.clone();
        t.body = self.description.clone().unwrap_or_default();
        t.status = self.status();
        if let Some(to) = self.label(TO) {
            t.to = to;
        }
        t.owner = match t.status {
            Status::Open => None,
            _ => self.label(SEAT).or(t.owner.take()),
        };
        if t.status != Status::Claimed {
            t.held_by.clear();
        }
        t.remote = Some(self.identifier.clone());
    }

    /// A task for an issue this computer has no record of: made by people in Kuayle.
    pub fn task(&self) -> Task {
        let now = crate::board::now();
        let mut t = Task {
            id: self.identifier.clone(),
            from: "kuayle".into(),
            to: crate::team::ALL.into(),
            title: String::new(),
            body: String::new(),
            project: None,
            then: Vec::new(),
            parent: None,
            status: Status::Open,
            owner: None,
            held_by: Vec::new(),
            lost: None,
            result: None,
            remote: None,
            board: None,
            step_due: false,
            at: now,
            updated: now,
        };
        self.onto(&mut t);
        t
    }
}

const TO: &str = "to:";
const SEAT: &str = "seat:";
const FAILED: &str = "failed";

fn category(s: Status) -> &'static str {
    match s {
        Status::Open => "unstarted",
        Status::Claimed => "started",
        Status::Done => "completed",
        Status::Failed | Status::Cancelled => "cancelled",
    }
}

/// The labels a task carries: its address, its seat, and `failed`.
fn labels_of(t: &Task) -> Vec<String> {
    let mut out = vec![format!("{TO}{}", t.to)];
    if let Some(o) = &t.owner
        && t.status != Status::Open
    {
        out.push(format!("{SEAT}{o}"));
    }
    if t.status == Status::Failed {
        out.push(FAILED.into());
    }
    out
}

/// Whether requests to `url` are encrypted. Without it the token would be readable on the way, so only a server on
/// this computer may do without.
fn encrypted(url: &str) -> Result<bool> {
    let uri = url.parse::<ureq::http::Uri>().ok();
    let host = uri.as_ref().and_then(|u| u.host()).unwrap_or_default();
    let here = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match uri.as_ref().and_then(|u| u.scheme_str()) {
        Some("https") => Ok(true),
        Some("http") if here => Ok(false),
        _ => Err(UserError::new(
            "[tasks] url must start with https://, or the Kuayle token would leave this computer unencrypted",
        )
        .resolution("http:// is only for a server on this computer (localhost)")
        .into()),
    }
}

pub struct Client {
    base: String,
    workspace: String,
    team_key: String,
    token: String,
    agent: ureq::Agent,
}

impl Client {
    /// The client the config asks for; None for seatwise's own board.
    pub fn from_config(cfg: &Config) -> Result<Option<Client>> {
        let t = &cfg.tasks;
        if !t.kuayle() {
            return Ok(None);
        }
        let name = t.token.as_deref().unwrap_or_default();
        let encrypted = encrypted(t.url.as_deref().unwrap_or_default())?;
        let token = crate::vault::shared_secret(name)?.ok_or_else(|| {
            UserError::new(format!("the Kuayle token {name} has no value"))
                .resolution(format!("Set it: seat vault set {name}"))
        })?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            // A redirect doesn't lead off it either.
            .https_only(encrypted)
            .build()
            .into();
        Ok(Some(Client {
            base: t
                .url
                .clone()
                .unwrap_or_default()
                .trim_end_matches('/')
                .into(),
            workspace: t.workspace.clone().unwrap_or_default(),
            team_key: t.team.clone().unwrap_or_default(),
            token,
            agent,
        }))
    }

    /// Which board this is: an identifier means something on its own board only.
    pub fn board(&self) -> String {
        format!(
            "{} {} {}",
            self.base.to_lowercase(),
            self.workspace,
            self.team_key
        )
    }

    /// [`Client::board`], short enough to tell two tasks of one name apart.
    pub fn short(&self) -> String {
        use sha2::{Digest as _, Sha256};
        Sha256::digest(self.board())
            .iter()
            .take(3)
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/workspaces/{}{path}", self.base, self.workspace)
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let url = self.url(path);
        let auth = format!("Bearer {}", self.token);
        let ua = format!("seatwise/{}", env!("CARGO_PKG_VERSION"));
        for attempt in 0..3 {
            let sent = match (method, &body) {
                ("GET", _) => self
                    .agent
                    .get(&url)
                    .header("Authorization", &auth)
                    .header("User-Agent", &ua)
                    .call(),
                ("POST", b) => self
                    .agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .header("User-Agent", &ua)
                    .send_json(b.clone().unwrap_or(json!({}))),
                ("PATCH", b) => self
                    .agent
                    .patch(&url)
                    .header("Authorization", &auth)
                    .header("User-Agent", &ua)
                    .send_json(b.clone().unwrap_or(json!({}))),
                _ => bail!("unsupported method {method}"),
            };
            let mut resp =
                sent.with_context(|| format!("Kuayle at {} can't be reached", self.base))?;
            let status = resp.status().as_u16();
            // Rate limited: wait as asked (a little), then again.
            if status == 429 && attempt < 2 {
                let wait = resp
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(1)
                    .min(5);
                std::thread::sleep(Duration::from_secs(wait));
                continue;
            }
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if (200..300).contains(&status) {
                return Ok(v);
            }
            let said = v["error"]["message"].as_str().unwrap_or("").to_string();
            match status {
                401 => bail!(
                    UserError::new("Kuayle refused the token (expired or revoked)").resolution(
                        "Make a new one in Kuayle (Settings, API Tokens) and seat vault set it"
                    )
                ),
                403 => bail!(UserError::new(format!(
                    "Kuayle: the token may not {method} {path} ({said}); it needs teams:read, issues:read, issue:create, \
                     issue:update, labels:read and label:manage"
                ))),
                _ => bail!("Kuayle answered {status} to {method} {path}: {said}"),
            }
        }
        bail!("Kuayle kept answering 429 (too many requests)")
    }

    fn team_id(&self) -> Result<String> {
        let teams = self.call("GET", "/teams", None)?;
        teams
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["key"].as_str() == Some(&self.team_key))
            .and_then(|t| t["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                UserError::not_found(format!(
                    "Kuayle workspace '{}' has no team '{}' this token can see",
                    self.workspace, self.team_key
                ))
                .into()
            })
    }

    /// The status of a category to move an issue into: the team's first in that category.
    fn status_id(&self, team: &str, category: &str) -> Result<String> {
        let all = self.call("GET", &format!("/teams/{team}/statuses"), None)?;
        let mut found: Vec<&Value> = all
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["category"].as_str() == Some(category))
            .collect();
        found.sort_by_key(|s| s["position"].as_i64().unwrap_or(0));
        found
            .first()
            .and_then(|s| s["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                anyhow::anyhow!("Kuayle team '{}' has no {category} status", self.team_key)
            })
    }

    /// The labels' ids, made when missing.
    fn label_ids(&self, names: &[String]) -> Result<Vec<String>> {
        let have: Vec<Label> =
            serde_json::from_value(self.call("GET", "/labels", None)?).unwrap_or_default();
        let mut out = Vec::new();
        for n in names {
            match have.iter().find(|l| l.name == *n) {
                Some(l) => out.push(l.id.clone()),
                None => {
                    let made = self.call(
                        "POST",
                        "/labels",
                        Some(json!({"name": n, "color": "#6b7280"})),
                    )?;
                    out.push(made["id"].as_str().unwrap_or_default().to_string());
                }
            }
        }
        Ok(out)
    }

    /// Every issue of the team.
    pub fn issues(&self) -> Result<Vec<Issue>> {
        let team = self.team_id()?;
        let mut out = Vec::new();
        for page in 1..=100 {
            let v = self.call(
                "GET",
                &format!("/issues?team={team}&page={page}&per_page=100"),
                None,
            )?;
            let data: Vec<Issue> = serde_json::from_value(v["data"].clone())
                .context("Kuayle's issue list can't be read")?;
            out.extend(data);
            if !v["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        Ok(out)
    }

    /// Put a new task in as an issue; its identifier.
    pub fn create(&self, t: &Task) -> Result<String> {
        let team = self.team_id()?;
        let body = json!({
            "title": t.title,
            "team_id": team,
            "description": t.body,
            "status_id": self.status_id(&team, category(t.status))?,
            "label_ids": self.label_ids(&labels_of(t))?,
        });
        let made = self.call("POST", "/issues", Some(body))?;
        made["identifier"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow::anyhow!("Kuayle made the issue but didn't say its identifier"))
    }

    /// Bring the issue in line with the task: status, title, labels. Labels other than seatwise's stay.
    pub fn update(&self, id: &str, t: &Task, before: Option<&Issue>) -> Result<()> {
        let team = self.team_id()?;
        let mut names = labels_of(t);
        if let Some(b) = before {
            names.extend(
                b.labels
                    .iter()
                    .filter(|l| {
                        !l.name.starts_with(TO) && !l.name.starts_with(SEAT) && l.name != FAILED
                    })
                    .map(|l| l.name.clone()),
            );
        }
        let body = json!({
            "title": t.title,
            "status_id": self.status_id(&team, category(t.status))?,
            "label_ids": self.label_ids(&names)?,
        });
        self.call("PATCH", &format!("/issues/{id}"), Some(body))?;
        Ok(())
    }

    pub fn comment(&self, id: &str, text: &str) -> Result<()> {
        self.call(
            "POST",
            &format!("/issues/{id}/comments"),
            Some(json!({"body": text})),
        )?;
        Ok(())
    }
}
