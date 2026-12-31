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
    /// comments:read, labels:read, label:manage).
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

    /// Whether this is the issue the task of that id was put in as: it says so itself.
    pub fn is_of(&self, id: &str) -> bool {
        marker(self.description.as_deref().unwrap_or_default()).is_some_and(|m| m.task == id)
    }

    /// Whether this can be the issue of a record that doesn't say on which board it is: the title and the text are
    /// still the task's. Another board has issues of the same names.
    pub fn may_be(&self, t: &Task) -> bool {
        let body = unmarked(self.description.as_deref().unwrap_or_default());
        same_text(&self.title, &t.title) && same_text(&body, &t.body)
    }

    /// The number in its name: a copy of an issue has a higher one.
    pub fn number(&self) -> u64 {
        let (_, n) = self.identifier.rsplit_once('-').unwrap_or_default();
        n.parse().unwrap_or(u64::MAX)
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
        t.body = unmarked(self.description.as_deref().unwrap_or_default());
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
            asked: false,
            told: None,
            at: now,
            updated: now,
        };
        self.onto(&mut t);
        t
    }
}

/// What an issue's text ends with, so that it is known again when Kuayle's answer to its making was lost: Kuayle takes
/// no key of ours for a request, and people write the same words twice.
fn marked(t: &Task) -> String {
    format!("{}\n\n(seatwise task {})", t.body.trim_end(), t.id)
        .trim_start()
        .into()
}

/// The line [`marked`] put into an issue's text.
struct Marker {
    task: String,
    /// Where it starts and ends.
    at: std::ops::Range<usize>,
}

/// Find it: on a line or in a paragraph of its own, or at the text's end. Elsewhere people write about a task. It comes
/// back as Markdown, maybe with backslashes, or as HTML.
fn marker(text: &str) -> Option<Marker> {
    const START: &str = "(seatwise task ";
    text.rmatch_indices(START).find_map(|(at, _)| {
        let rest = &text[at + START.len()..];
        let close = rest.find(')')?;
        let task = rest[..close].replace('\\', "");
        if task.is_empty()
            || !task
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        {
            return None;
        }
        let end = at + START.len() + close + 1;
        let start = text[..at].trim_end_matches('\\').len();
        let (before, after) = (
            text[..start].trim_end_matches([' ', '\t']),
            text[end..].trim_start_matches([' ', '\t', '\r']),
        );
        let alone = (before.is_empty() || before.ends_with(['\n', '>']))
            && (after.is_empty() || after.starts_with(['\n', '<']));
        let last = plain(after).trim().is_empty();
        (alone || last).then_some(Marker {
            task,
            at: start..end,
        })
    })
}

/// An issue's text without that line. What people wrote below it stays.
fn unmarked(text: &str) -> String {
    let Some(m) = marker(text) else {
        return text.into();
    };
    let (mut before, mut after) = (text[..m.at.start].trim_end(), text[m.at.end..].trim_start());
    // In the editor's HTML it is a paragraph.
    let paragraph = before.strip_suffix("<p>").zip(after.strip_prefix("</p>"));
    let html = paragraph.is_some();
    if let Some((b, a)) = paragraph {
        (before, after) = (b.trim_end(), a.trim_start());
    }
    let between = if html || before.is_empty() || after.is_empty() {
        ""
    } else {
        "\n\n"
    };
    format!("{before}{between}{after}")
}

/// A text without anything that looks like a tag.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        out.push(' ');
        match rest[at..].find('>') {
            Some(end) => rest = &rest[at + end + 1..],
            None => rest = &rest[at + 1..],
        }
    }
    out.push_str(rest);
    out
}

/// Whether two texts say the same. Kuayle takes Markdown or HTML and sanitizes it, and doesn't say what comes back: so
/// only letters and digits count, outside anything that looks like a tag.
fn same_text(a: &str, b: &str) -> bool {
    let bare = |s: &str| -> String { plain(s).chars().filter(|c| c.is_alphanumeric()).collect() };
    bare(a) == bare(b)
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
        // The server's name has no case; what follows it does.
        let host = self.base.find("://").map_or(0, |n| n + 3);
        let path = self.base[host..]
            .find('/')
            .map_or(self.base.len(), |n| host + n);
        format!(
            "{}{} {} {}",
            self.base[..path].to_lowercase(),
            &self.base[path..],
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
        let (status, v) = self.send(method, path, body)?;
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
                 issue:update, comments:read, labels:read and label:manage"
            ))),
            _ => bail!("Kuayle answered {status} to {method} {path}: {said}"),
        }
    }

    /// A request, and the status and body of the answer to it.
    fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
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
            return Ok((status, v));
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
        for page in 1..=1000 {
            let v = self.call(
                "GET",
                &format!("/issues?team={team}&page={page}&per_page=100"),
                None,
            )?;
            let data: Vec<Issue> = serde_json::from_value(v["data"].clone())
                .context("Kuayle's issue list can't be read")?;
            out.extend(data);
            match v["has_more"].as_bool() {
                Some(true) => {}
                Some(false) => return Ok(out),
                None => bail!("Kuayle's issue list doesn't say whether there is more of it"),
            }
        }
        bail!("Kuayle's issue list doesn't end: over 100,000 issues")
    }

    /// Put a new task in as an issue; its identifier.
    pub fn create(&self, t: &Task) -> Result<String> {
        let team = self.team_id()?;
        let body = json!({
            "title": t.title,
            "team_id": team,
            "description": marked(t),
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

    /// Whether the issue has this comment. A token that may not read comments can't tell: then no, as a result that is
    /// there twice is better than one that is missing.
    pub fn has_comment(&self, id: &str, text: &str) -> Result<bool> {
        let path = format!("/issues/{id}/comments");
        if self.send("GET", &path, None)?.0 == 403 {
            return Ok(false);
        }
        let all = self.call("GET", &path, None)?;
        let all = all.as_array().context("Kuayle's comments can't be read")?;
        Ok(all
            .iter()
            .any(|c| c["body"].as_str().is_some_and(|b| same_text(b, text))))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_is_known_by_the_task_it_names() {
        let mut t: Task = serde_json::from_value(json!({
            "id": "t-6b36", "from": "a", "to": "dev", "title": "x", "body": "do it", "status": "open", "at": 0,
            "updated": 0
        }))
        .unwrap();
        let issue = |text: &str| -> Issue {
            serde_json::from_value(json!({
                "id": "i", "identifier": "SW-1", "title": "x", "description": text,
                "status_info": { "category": "unstarted" }, "labels": []
            }))
            .unwrap()
        };
        for text in [
            marked(&t),
            "<p>do it</p><p>(seatwise task t-6b36)</p>".into(),
            "do it\n\n\\(seatwise task t-6b36\\)".into(),
        ] {
            let i = issue(&text);
            assert!(i.is_of("t-6b36"), "{text}");
            assert!(!i.is_of("t-6b3") && !i.is_of("t-6b361"), "{text}");
        }
        assert!(!issue("do it").is_of("t-6b36"));
        issue(&marked(&t)).onto(&mut t);
        assert_eq!(t.body, "do it");
        assert_eq!(
            unmarked("<p>do it</p><p>(seatwise task t-6b36)</p>"),
            "<p>do it</p>"
        );
        t.body.clear();
        assert_eq!(unmarked(&marked(&t)), "");
    }

    #[test]
    fn the_same_text_is_known_in_the_form_a_server_gives_it_back() {
        assert!(same_text(
            "done (b): **x** in\nout/",
            "<p>done (b): <strong>x</strong> in<br>out/</p>"
        ));
        assert!(!same_text("done (b): x", "failed (b): x"));
        assert!(same_text("a < b", "a < b"));
    }

    #[test]
    fn a_board_is_told_apart_by_the_case_of_its_path_but_not_of_its_server() {
        let board = |base: &str| {
            Client {
                base: base.into(),
                workspace: "w".into(),
                team_key: "SW".into(),
                token: String::new(),
                agent: ureq::Agent::new_with_defaults(),
            }
            .board()
        };
        assert_eq!(board("https://K.example/a"), board("https://k.example/a"));
        assert_ne!(board("https://k.example/A"), board("https://k.example/a"));
        assert_eq!(board("https://K.example"), board("https://k.example"));
    }
}
