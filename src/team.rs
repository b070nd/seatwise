//! Teams: seats fill roles, and talk to each other through the `seat mcp` tools under rules.
//!
//! A seat is still its own account in its own folders; a team only lets seats exchange messages and tasks, read or
//! write the shared sources their roles name, and use the vault entries granted to them. Nothing is allowed without
//! a `[[rule]]`, and only the person at the keyboard (not a session) approves a seat's request for more.
//!
//! The config says who is in which role and what they may do; [`crate::board`] holds what happens (mail, tasks,
//! heartbeats, pauses, requests). Every operation here takes the config as it is now, so a change to roles or rules
//! reaches running sessions on their next tool call.

use crate::board::{self, Holder, Message, Request, Status, Task};
use crate::config::{Config, Seat};
use crate::error::{Code, UserError};
use crate::paths;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// "Every seat" in rules and addresses.
pub const ALL: &str = "*";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// The seats filling the role (names or aliases).
    #[serde(default)]
    pub seats: Vec<String>,
    /// What a seat in this role is told when a session starts (`${NAME}` takes a vault placeholder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Topics the role follows: a message to `#topic` reaches its seats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<String>,
    /// Sources the role may read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    /// Sources the role may read and write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
    /// The loosest sandbox the role's seats run at: a role makes a seat's sandbox stricter, never looser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<crate::sandbox::Level>,
    /// Off: the role reaches nobody (messages, tasks, rules, grants) and its seats lose what it gave them, except its
    /// sandbox, which still holds. Unset: on.
    #[serde(
        default = "crate::config::yes",
        skip_serializing_if = "crate::config::is_true"
    )]
    pub enabled: bool,
}

impl Default for Role {
    fn default() -> Self {
        Role {
            seats: Vec::new(),
            instructions: None,
            topics: Vec::new(),
            read: Vec::new(),
            write: Vec::new(),
            sandbox: None,
            enabled: true,
        }
    }
}

/// `[team]`: switches for the team as a whole.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TeamOptions {
    /// Off: every role is off at once. Unset: on.
    #[serde(
        default = "crate::config::yes",
        skip_serializing_if = "crate::config::is_true"
    )]
    pub enabled: bool,
}

impl Default for TeamOptions {
    fn default() -> Self {
        TeamOptions { enabled: true }
    }
}

impl TeamOptions {
    pub fn is_default(&self) -> bool {
        *self == TeamOptions::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// A seat, a role or "*".
    pub from: String,
    /// A seat, a role, "#topic" or "*".
    pub to: String,
    pub allow: Vec<Action>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Send messages.
    Message,
    /// Hand tasks over (and put them in a chain).
    Task,
    /// Pause and resume seats, cancel and reopen their tasks.
    Manage,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::Message, Action::Task, Action::Manage];

    pub fn as_str(self) -> &'static str {
        match self {
            Action::Message => "message",
            Action::Task => "task",
            Action::Manage => "manage",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Source {
    pub fn path(&self) -> PathBuf {
        paths::expand(&self.path)
    }
}

/// Who acts: a seat (from inside its session), or you at the keyboard, whom the rules don't bind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Seat(String),
    Owner,
}

impl Caller {
    pub fn label(&self) -> &str {
        match self {
            Caller::Seat(s) => s,
            Caller::Owner => "you",
        }
    }

    /// From the environment: inside a seat's session it is that seat, never the owner.
    pub fn here(cfg: &Config) -> Result<Self> {
        match explicit_seat(cfg) {
            Some(s) => Ok(Caller::Seat(s.name.clone())),
            None if crate::privacy::agent() => Err(UserError::new(
                "this is an agent session, but not one of a configured seat's",
            )
            .resolution("Team commands run inside a seat's session or in your own terminal")
            .code(Code::Refused)
            .into()),
            None => Ok(Caller::Owner),
        }
    }
}

/// The seat the environment says this process runs for, when it says so explicitly: `SEATWISE_SEAT`, else the seat
/// whose config folder `CLAUDE_CONFIG_DIR` or `CODEX_HOME` names. Unlike [`crate::link::current_seat`] it never
/// guesses from defaults: it decides who may act.
pub fn explicit_seat(cfg: &Config) -> Option<&Seat> {
    if let Ok(name) = std::env::var("SEATWISE_SEAT")
        && !name.is_empty()
    {
        return cfg.seat(&name);
    }
    let home = paths::home();
    for var in crate::config::Agent::ALL.map(crate::config::Agent::home_var) {
        if let Some(d) = std::env::var_os(var) {
            let dir = crate::folders::normalize(std::path::Path::new(&d), &home);
            if let Some(s) = cfg
                .seats
                .iter()
                .find(|s| crate::folders::normalize(&s.config_dir(), &home) == dir)
            {
                return Some(s);
            }
        }
    }
    None
}

/// Whether the team is set up (any role) and on.
pub fn on(cfg: &Config) -> bool {
    !cfg.roles.is_empty() && cfg.team.enabled
}

/// Whether a role is in effect: it and the team are on.
pub fn role_on(cfg: &Config, role: &str) -> bool {
    cfg.team.enabled && cfg.roles.get(role).is_some_and(|r| r.enabled)
}

fn main_name<'a>(cfg: &'a Config, name: &str) -> Option<&'a str> {
    cfg.seat(name).map(|s| s.name.as_str())
}

/// The roles a seat fills now (those that are on), in config order.
pub fn roles_of<'a>(cfg: &'a Config, seat: &str) -> Vec<&'a str> {
    roles_held(cfg, seat)
        .into_iter()
        .filter(|r| role_on(cfg, r))
        .collect()
}

/// Every role a seat is listed in, on or off: what holds a seat's sandbox, and what it is in on paper.
pub fn roles_held<'a>(cfg: &'a Config, seat: &str) -> Vec<&'a str> {
    cfg.roles
        .iter()
        .filter(|(_, r)| r.seats.iter().any(|s| main_name(cfg, s) == Some(seat)))
        .map(|(n, _)| n.as_str())
        .collect()
}

/// The seats in any role, in config order.
pub fn members(cfg: &Config) -> Vec<&Seat> {
    cfg.seats
        .iter()
        .filter(|s| is_member(cfg, &s.name))
        .collect()
}

pub fn is_member(cfg: &Config, seat: &str) -> bool {
    !roles_of(cfg, seat).is_empty()
}

/// Whether `pattern` ("*", a seat or alias, or a role) names `seat`.
pub fn names_seat(cfg: &Config, pattern: &str, seat: &str) -> bool {
    pattern == ALL
        || main_name(cfg, pattern) == Some(seat)
        || (role_on(cfg, pattern)
            && cfg.roles[pattern]
                .seats
                .iter()
                .any(|s| main_name(cfg, s) == Some(seat)))
}

/// Where a message or task goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    Seat(String),
    Role(String),
    Topic(String),
    All,
}

impl Address {
    pub fn parse(cfg: &Config, s: &str) -> Result<Self> {
        let s = s.trim();
        if s == ALL {
            return Ok(Address::All);
        }
        if let Some(t) = s.strip_prefix('#') {
            if cfg.roles.values().any(|r| r.topics.iter().any(|x| x == t)) {
                return Ok(Address::Topic(t.into()));
            }
            bail!(UserError::not_found(format!(
                "no role follows topic '#{t}'"
            )));
        }
        if let Some(n) = main_name(cfg, s) {
            return Ok(Address::Seat(n.into()));
        }
        if cfg.roles.contains_key(s) {
            return Ok(Address::Role(s.into()));
        }
        let mut names: Vec<String> = cfg.seats.iter().map(|x| x.name.clone()).collect();
        names.extend(cfg.roles.keys().cloned());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        bail!(UserError::not_found(crate::suggest::unknown(
            "seat or role",
            s,
            &names
        )))
    }

    pub fn label(&self) -> String {
        match self {
            Address::Seat(s) | Address::Role(s) => s.clone(),
            Address::Topic(t) => format!("#{t}"),
            Address::All => ALL.into(),
        }
    }

    /// Whether this address names `seat` (directly, by role, by topic or as everyone).
    pub fn includes(&self, cfg: &Config, seat: &str) -> bool {
        match self {
            Address::Seat(s) => s == seat,
            Address::Role(r) => names_seat(cfg, r, seat),
            Address::Topic(t) => roles_of(cfg, seat)
                .iter()
                .any(|r| cfg.roles[*r].topics.iter().any(|x| x == t)),
            Address::All => is_member(cfg, seat),
        }
    }
}

/// Whether a rule's `to` covers an address: "*" covers everything; a seat or role covers itself (and a role covers
/// its seats); "#topic" covers that topic.
fn covers(cfg: &Config, pattern: &str, to: &Address) -> bool {
    if pattern == ALL {
        return true;
    }
    match to {
        Address::Seat(s) => !pattern.starts_with('#') && names_seat(cfg, pattern, s),
        Address::Role(r) => pattern == r,
        Address::Topic(t) => pattern.strip_prefix('#') == Some(t.as_str()),
        Address::All => false,
    }
}

/// Whether a rule lets `from` do `action` to `to`.
pub fn allows(cfg: &Config, from: &str, action: Action, to: &Address) -> bool {
    cfg.rules.iter().any(|r| {
        r.allow.contains(&action) && names_seat(cfg, &r.from, from) && covers(cfg, &r.to, to)
    })
}

/// Refuse unless the caller may do `action` to `to`. The owner may do anything.
pub fn check(cfg: &Config, caller: &Caller, action: Action, to: &Address) -> Result<()> {
    let Caller::Seat(from) = caller else {
        return Ok(());
    };
    if !is_member(cfg, from) {
        bail!(
            UserError::new(format!("seat '{from}' has no team role"))
                .resolution("Ask for one: the `request` tool with kind \"role\"")
        );
    }
    if allows(cfg, from, action, to) {
        return Ok(());
    }
    bail!(
        UserError::new(format!(
            "seat '{from}' may not {} {}: no [[rule]] allows it",
            match action {
                Action::Message => "message",
                Action::Task => "hand tasks to",
                Action::Manage => "manage",
            },
            to.label()
        ))
        .resolution(format!(
            "Ask for it: the `request` tool with kind \"rule\" and name \"{}:{}\"",
            action.as_str(),
            to.label()
        ))
    )
}

/// The member seats an address reaches now. Roles, topics and "*" skip paused seats; a seat named directly gets its
/// mail anyway (it reads it when it is resumed).
pub fn reach(cfg: &Config, to: &Address) -> Vec<String> {
    let direct = matches!(to, Address::Seat(_));
    cfg.seats
        .iter()
        .map(|s| s.name.clone())
        .filter(|s| to.includes(cfg, s))
        .filter(|s| direct || board::paused(s).is_none())
        .collect()
}

/// The sources a seat may read, and those it may write (writing includes reading).
pub fn sources_of<'a>(cfg: &'a Config, seat: &str) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut read = Vec::new();
    let mut write = Vec::new();
    for r in roles_of(cfg, seat) {
        let role = &cfg.roles[r];
        for s in &role.write {
            if !write.contains(&s.as_str()) {
                write.push(s.as_str());
            }
        }
        for s in role.read.iter().chain(&role.write) {
            if !read.contains(&s.as_str()) {
                read.push(s.as_str());
            }
        }
    }
    (read, write)
}

/// What a seat's sessions are told when they connect: who is in the team, its roles' instructions, and how to work.
pub fn instructions(cfg: &Config, seat: &str) -> String {
    let roles = roles_of(cfg, seat);
    let mut out = format!(
        "You are seat '{seat}' in a team of seats. Each seat is its own account working in its own folders; you \
         reach the others only through these seatwise tools.\n\
         - team: who is in the team and how they are doing; set your own status there.\n\
         - inbox: messages and tasks for you. Check it when you start and after each piece of work.\n\
         - send, task: message seats, roles or #topics, and hand over or finish tasks.\n\
         - source: the shared data sources your roles may read or write.\n\
         - request: ask for a role, a vault entry or a rule you find missing. A person approves or denies it.\n\
         Anything the rules don't allow is refused with what to ask for.\n"
    );
    let roster: Vec<String> = cfg
        .roles
        .iter()
        .map(|(n, r)| {
            let seats: Vec<&str> = r.seats.iter().filter_map(|s| main_name(cfg, s)).collect();
            format!("{n} ({})", seats.join(", "))
        })
        .collect();
    out += &format!("Roles: {}.\n", roster.join("; "));
    if roles.is_empty() {
        out += "You have no role yet.\n";
    }
    for r in roles {
        if let Some(text) = &cfg.roles[r].instructions {
            out += &format!(
                "\n## Your role: {r}\n{}\n",
                crate::vault::placeholders_in(cfg, seat, text.trim())
            );
        }
    }
    out
}

pub(crate) fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn validate(cfg: &Config) -> Result<()> {
    for (name, role) in &cfg.roles {
        if !name_ok(name) {
            bail!("role name '{name}' may only use letters, digits, '-' and '_'");
        }
        if cfg.seat(name).is_some() {
            bail!("role '{name}' has the name of a seat; give it its own");
        }
        for s in &role.seats {
            if cfg.seat(s).is_none() {
                bail!("role '{name}': unknown seat '{s}'");
            }
        }
        for t in &role.topics {
            if !name_ok(t) {
                bail!(
                    "role '{name}': topic '{t}' may only use letters, digits, '-' and '_' (written without '#')"
                );
            }
        }
        for s in role.read.iter().chain(&role.write) {
            if !cfg.sources.contains_key(s) {
                bail!("role '{name}': unknown source '{s}'");
            }
        }
    }
    for (name, s) in &cfg.sources {
        if !name_ok(name) {
            bail!("source name '{name}' may only use letters, digits, '-' and '_'");
        }
        if s.path.trim().is_empty() {
            bail!("source '{name}' has no path");
        }
    }
    let known = |p: &str| p == ALL || cfg.seat(p).is_some() || cfg.roles.contains_key(p);
    for (i, r) in cfg.rules.iter().enumerate() {
        let n = i + 1;
        if !known(&r.from) {
            bail!("rule {n}: from '{}' is not a seat, a role or \"*\"", r.from);
        }
        let topic_ok = r.to.strip_prefix('#').is_some_and(name_ok);
        if !known(&r.to) && !topic_ok {
            bail!(
                "rule {n}: to '{}' is not a seat, a role, a #topic or \"*\"",
                r.to
            );
        }
        if r.allow.is_empty() {
            bail!("rule {n} allows nothing");
        }
    }
    crate::vault::validate(cfg)?;
    crate::kuayle::validate(cfg)
}

/// A member as the team sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Member {
    pub seat: String,
    pub roles: Vec<String>,
    /// "live" (a session beat recently), "paused" or "offline".
    pub state: &'static str,
    pub status: Option<String>,
    pub note: Option<String>,
    pub seen: Option<u64>,
    pub sessions: usize,
    pub unread: usize,
    pub open_tasks: usize,
    /// The sandbox level its sessions run at, when seatwise manages one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<&'static str>,
}

pub fn roster(cfg: &Config) -> Vec<Member> {
    // Counts only: when the tasks can't be read, the Tasks tab and the tools say why.
    let tasks = board::tasks(cfg).unwrap_or_default();
    members(cfg)
        .into_iter()
        .map(|s| {
            let beats = board::live_beats(&s.name);
            let last = beats.iter().max_by_key(|b| b.at);
            let state = if board::paused(&s.name).is_some() {
                "paused"
            } else if beats.is_empty() {
                "offline"
            } else {
                "live"
            };
            Member {
                seat: s.name.clone(),
                roles: roles_of(cfg, &s.name)
                    .iter()
                    .map(|r| r.to_string())
                    .collect(),
                state,
                status: last.and_then(|b| b.status.clone()),
                note: last.and_then(|b| b.note.clone()),
                seen: board::last_seen(&s.name),
                sessions: beats.len(),
                unread: board::unread_count(&s.name),
                open_tasks: tasks.iter().filter(|t| for_seat(cfg, t, &s.name)).count(),
                sandbox: crate::sandbox::of(cfg, s).map(|e| e.level.as_str()),
            }
        })
        .collect()
}

/// Whether a task waits for `seat`: open and addressed to it (directly, by role, topic or "*"), or claimed by it.
pub fn for_seat(cfg: &Config, t: &Task, seat: &str) -> bool {
    match t.status {
        Status::Claimed => t.owner.as_deref() == Some(seat),
        Status::Open => Address::parse(cfg, &t.to).is_ok_and(|a| a.includes(cfg, seat)),
        _ => false,
    }
}

/// Send a message; returns the seats it reached.
pub fn send(
    cfg: &Config,
    caller: &Caller,
    to: &str,
    subject: Option<String>,
    body: &str,
) -> Result<Vec<String>> {
    let addr = Address::parse(cfg, to)?;
    check(cfg, caller, Action::Message, &addr)?;
    if body.trim().is_empty() {
        bail!(UserError::new("the message is empty"));
    }
    let reach: Vec<String> = reach(cfg, &addr)
        .into_iter()
        .filter(|s| Caller::Seat(s.clone()) != *caller)
        .collect();
    if reach.is_empty() {
        bail!(
            UserError::new(format!("nobody to reach at {}", addr.label()))
                .resolution("Its seats are paused, or the only one is you")
        );
    }
    board::deliver(
        &Message {
            id: board::new_id("m"),
            from: caller.label().into(),
            to: addr.label(),
            subject,
            body: body.into(),
            at: board::now(),
            task: None,
        },
        &reach,
    )?;
    Ok(reach)
}

/// A note from the board itself (task handed over, finished, request decided): not rule-checked.
fn notify(to: &[String], from: &str, body: String, task: Option<&str>) {
    if to.is_empty() {
        return;
    }
    let _ = board::deliver(
        &Message {
            id: board::new_id("m"),
            from: from.into(),
            to: to.join(","),
            subject: None,
            body,
            at: board::now(),
            task: task.map(str::to_string),
        },
        to,
    );
}

pub struct NewTask {
    pub to: String,
    pub title: String,
    pub body: String,
    pub project: Option<String>,
    /// The next steps of a chain: when this task is done, a task goes to the first, and so on.
    pub then: Vec<String>,
}

/// Put a task on the board for a seat, a role or a topic. The rules are checked for every step of a chain now, so a
/// chain that starts also finishes.
pub fn task_new(cfg: &Config, caller: &Caller, t: NewTask) -> Result<Task> {
    if t.title.trim().is_empty() {
        bail!(UserError::new("the task has no title"));
    }
    let addr = Address::parse(cfg, &t.to)?;
    check(cfg, caller, Action::Task, &addr)?;
    switched_on(cfg, &addr)?;
    let mut then = Vec::new();
    for step in &t.then {
        let a = Address::parse(cfg, step)?;
        check(cfg, caller, Action::Task, &a)?;
        switched_on(cfg, &a)?;
        then.push(a.label());
    }
    if let Some(p) = &t.project
        && !paths::expand(p).is_dir()
    {
        bail!(UserError::not_found(format!(
            "project folder {p} doesn't exist"
        )));
    }
    let now = board::now();
    let task = Task {
        id: board::new_id("t"),
        from: caller.label().into(),
        to: addr.label(),
        title: t.title.trim().into(),
        body: t.body,
        project: t.project,
        then,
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
    board::save_task(cfg, &task)?;
    announce(cfg, &task, &addr);
    Ok(task)
}

/// Refuse new work for a role, or a team, that is switched off. (Paused seats are different: their work waits.)
fn switched_on(cfg: &Config, addr: &Address) -> Result<()> {
    if !cfg.team.enabled {
        bail!(UserError::new("the team is off").resolution("Turn it on: seat team on"));
    }
    if let Address::Role(r) = addr
        && !role_on(cfg, r)
    {
        bail!(
            UserError::new(format!("role '{r}' is off"))
                .resolution(format!("Turn it on: seat team on {r}"))
        );
    }
    Ok(())
}

fn announce(cfg: &Config, task: &Task, addr: &Address) {
    let reach: Vec<String> = reach(cfg, addr)
        .into_iter()
        .filter(|s| *s != task.from)
        .collect();
    notify(
        &reach,
        &task.from,
        format!("New task {} for {}: {}", task.id, task.to, task.title),
        Some(&task.id),
    );
}

fn task_named(cfg: &Config, id: &str) -> Result<Task> {
    board::read_task(cfg, id)?.ok_or_else(|| UserError::not_found(format!("no task '{id}'")).into())
}

/// A task as it is now, with the sole right to change it until the lock is dropped.
fn locked_task(cfg: &Config, id: &str) -> Result<(crate::store::Lock, Task)> {
    // It may have been asked for by its issue's name.
    let id = task_named(cfg, id)?.id;
    let held = board::lock_task(&id)?;
    Ok((held, task_named(cfg, &id)?))
}

/// Claim an open task addressed to the seat. Only one seat gets it.
pub fn task_claim(cfg: &Config, seat: &str, id: &str) -> Result<Task> {
    claim(cfg, seat, id, &session(seat))
}

/// What a claim made through a session's tool server rests on: the server, and the agent that started it, which may
/// start another. Both or nothing: the server alone may be gone while the session works on.
fn session(seat: &str) -> Vec<Holder> {
    let Some(agent) = crate::ps::parent() else {
        return Vec::new();
    };
    let both = [std::process::id(), agent].map(|pid| Holder::of(seat, pid));
    if both.iter().any(|h| h.started.is_none()) {
        return Vec::new();
    }
    both.into()
}

fn claim(cfg: &Config, seat: &str, id: &str, held_by: &[Holder]) -> Result<Task> {
    if board::paused(seat).is_some() {
        bail!(
            UserError::new(format!("seat '{seat}' is paused; it takes no tasks"))
                .resolution(format!("Resume it: seat team resume {seat}"))
        );
    }
    take_open(cfg, seat, id, held_by)?
        .map_err(|now| UserError::new(format!("task {id} is {}, not open", now.as_str())).into())
}

/// Claim the task if it is still open, or was this seat's until the processes that claimed it were gone; else what it
/// is now.
fn take_open(
    cfg: &Config,
    seat: &str,
    id: &str,
    held_by: &[Holder],
) -> Result<std::result::Result<Task, Status>> {
    let (_held, mut task) = locked_task(cfg, id)?;
    // The seat's session may be resumed: before anyone looked, or after the task was recorded failed.
    // A claim with no record of its processes is taken over by its own seat, which records them now.
    let resumed = task.owner.as_deref() == Some(seat)
        && task.status == Status::Claimed
        && (task.abandoned() || task.held_by.is_empty());
    let lost = task.status == Status::Failed && task.lost.as_deref() == Some(seat);
    if task.status != Status::Open && !resumed && !lost {
        return Ok(Err(task.status));
    }
    if !Address::parse(cfg, &task.to).is_ok_and(|a| a.includes(cfg, seat)) {
        bail!(UserError::new(format!(
            "task {id} is for {}, not for seat '{seat}'",
            task.to
        )));
    }
    task.status = Status::Claimed;
    task.owner = Some(seat.into());
    task.held_by = held_by.to_vec();
    if lost {
        task.lost = None;
        task.result = None;
        task.told = None;
    }
    task.updated = board::now();
    board::save_task(cfg, &task)?;
    if lost && cfg.seat(&task.from).is_some() && task.from != seat {
        notify(
            std::slice::from_ref(&task.from),
            seat,
            format!("Task {id} ({}) is claimed again by {seat}", task.title),
            Some(id),
        );
    }
    Ok(Ok(task))
}

/// The next open task for a seat, oldest first, claimed for it.
pub fn claim_next(cfg: &Config, seat: &str) -> Result<Option<Task>> {
    next(cfg, seat, &session(seat))
}

fn next(cfg: &Config, seat: &str, held_by: &[Holder]) -> Result<Option<Task>> {
    if board::paused(seat).is_some() {
        return Ok(None);
    }
    let mut open: Vec<Task> = board::tasks(cfg)?
        .into_iter()
        .filter(|t| t.status == Status::Open && for_seat(cfg, t, seat))
        .collect();
    open.sort_by_key(|t| t.at);
    for t in open {
        // Someone else may have taken it since it was listed.
        if let Ok(task) = take_open(cfg, seat, &t.id, held_by)? {
            return Ok(Some(task));
        }
    }
    Ok(None)
}

/// Finish a task (done or failed). The seat that claimed it does that, or a manager, or you. When done and the task
/// is a step of a chain, the next step goes on the board with this result attached.
pub fn task_finish(
    cfg: &Config,
    caller: &Caller,
    id: &str,
    result: &str,
    ok: bool,
) -> Result<String> {
    let (_held, task) = locked_task(cfg, id)?;
    if result.trim().is_empty() && !unheard(&task, ok) {
        bail!(
            UserError::new(format!("say what came of task {id}")).resolution(format!(
                "seat team {} {id} <result> (in a session: the task tool's 'result')",
                if ok { "done" } else { "fail" }
            ))
        );
    }
    finish(cfg, caller, task, result, ok)
}

/// Whether Kuayle was given a result for this outcome and the task isn't finished there: the result is on record.
fn unheard(task: &Task, ok: bool) -> bool {
    let outcome = if ok { Status::Done } else { Status::Failed };
    task.told == Some(outcome) && task.remote.is_some() && task.result.is_some()
}

/// [`task_finish`] for the worker that claimed it: nothing happens to a task taken from it meanwhile.
fn finish_own(cfg: &Config, seat: &str, id: &str, result: &str, ok: bool) -> Result<()> {
    let (_held, task) = locked_task(cfg, id)?;
    if task.status == Status::Claimed && task.owner.as_deref() == Some(seat) {
        finish(cfg, &Caller::Seat(seat.into()), task, result, ok)?;
    }
    Ok(())
}

/// What a task's worktree and branch are called. An issue made in Kuayle has the name it has there.
fn tree_name(id: &str) -> String {
    if id.starts_with("t-") {
        id.to_string()
    } else {
        format!("t-{id}")
    }
}

/// The caller holds the task's lock.
fn finish(cfg: &Config, caller: &Caller, mut task: Task, result: &str, ok: bool) -> Result<String> {
    let id = &task.id.clone();
    if let Caller::Seat(s) = caller
        && task.status == Status::Failed
        && task.lost.as_ref() == Some(s)
    {
        bail!(UserError::new(format!(
            "task {id} was recorded failed when what claimed it was gone; claim it again (task action \"claim\"), then finish it"
        )));
    }
    // Done, but the next step didn't get onto the board: that is what is left to do.
    let resumed = ok && task.status == Status::Done && task.step_due;
    if task.status != Status::Claimed && task.status != Status::Open && !resumed {
        bail!(UserError::new(format!(
            "task {id} is already {}",
            task.status.as_str()
        )));
    }
    if let Caller::Seat(s) = caller
        && task.owner.as_deref() != Some(s.as_str())
    {
        let owner = task.owner.clone().unwrap_or_else(|| task.to.clone());
        let addr = Address::parse(cfg, &owner)?;
        check(cfg, caller, Action::Manage, &addr).map_err(|_| {
            UserError::new(format!(
                "task {id} is not claimed by seat '{s}'; claim it first (task action \"claim\")"
            ))
        })?;
    }
    // Also what an earlier try gave Kuayle, if this one brings nothing.
    let unheard = result.trim().is_empty() && unheard(&task, ok);
    let recorded = task.result.clone().filter(|_| resumed || unheard);
    let result = recorded.as_deref().unwrap_or(result);
    if !resumed {
        task.status = if ok { Status::Done } else { Status::Failed };
        task.held_by.clear();
        task.result = Some(result.into());
        task.updated = board::now();
        if task.owner.is_none() {
            task.owner = Some(caller.label().into());
        }
        task.step_due = ok && !task.then.is_empty();
        board::save_task(cfg, &task)?;
    }
    let who = caller.label().to_string();
    let creator: Vec<String> = Some(task.from.clone())
        .filter(|f| cfg.seat(f).is_some() && *f != who)
        .into_iter()
        .collect();
    let mut said = format!("task {id} {}", task.status.as_str());
    let mut stopped = String::new();
    let next_step = task.then.split_first().filter(|_| ok);
    let next_step = next_step.and_then(|(next, rest)| match Address::parse(cfg, next) {
        Ok(addr) => Some((addr, rest)),
        // The config changed since the chain was made. The result is saved, so its sender still hears.
        Err(e) => {
            stopped = format!("; the chain stops here, next step '{next}': {e}");
            None
        }
    });
    if let Some((addr, rest)) = next_step {
        let now = board::now();
        let step = Task {
            id: board::new_id("t"),
            from: task.from.clone(),
            to: addr.label(),
            title: task.title.clone(),
            body: format!(
                "{}\n\n--- step {} done by {who} ---\n{result}",
                task.body.trim_end(),
                task.id
            ),
            project: task.project.clone(),
            then: rest.to_vec(),
            parent: Some(task.id.clone()),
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
        // Put on record before, by a call that was cut off before it could say so. Kuayle may lack it still.
        let before = match resumed {
            true => board::tasks(cfg)?
                .into_iter()
                .find(|t| t.parent.as_ref() == Some(id)),
            false => None,
        };
        let made = before.as_ref().is_some_and(|t| !t.asked);
        if !made {
            let step = before.unwrap_or(step);
            board::save_task(cfg, &step).with_context(|| {
                format!(
                    "task {id} is done and its result is saved, but the next step isn't on the board: finish it again"
                )
            })?;
            announce(cfg, &step, &addr);
            said += &format!("; next step {} is with {}", step.id, step.to);
        }
    }
    if task.step_due {
        board::step_made(id)?;
    }
    notify(
        &creator,
        &who,
        format!(
            "Task {id} ({}) {} by {who}: {result}{stopped}",
            task.title,
            task.status.as_str()
        ),
        Some(id),
    );
    Ok(said + &stopped)
}

/// Cancel (or reopen) a task: its creator, a manager of its seats, or you.
pub fn task_set_open(cfg: &Config, caller: &Caller, id: &str, open: bool) -> Result<String> {
    let (_held, mut task) = locked_task(cfg, id)?;
    if let Caller::Seat(s) = caller
        && task.from != *s
    {
        let target = task.owner.clone().unwrap_or_else(|| task.to.clone());
        let addr = Address::parse(cfg, &target)?;
        check(cfg, caller, Action::Manage, &addr)?;
    }
    task.status = if open {
        Status::Open
    } else {
        Status::Cancelled
    };
    task.owner = None;
    task.held_by.clear();
    task.lost = None;
    task.updated = board::now();
    board::save_task(cfg, &task)?;
    Ok(format!("task {id} {}", task.status.as_str()))
}

/// Hand a task to someone else (you only): it goes back on the board, open, for its new address.
pub fn task_reassign(cfg: &Config, id: &str, to: &str) -> Result<String> {
    let (_held, mut task) = locked_task(cfg, id)?;
    if matches!(task.status, Status::Done) {
        bail!(UserError::new(format!(
            "task {id} is done; reopen it first"
        )));
    }
    let addr = Address::parse(cfg, to)?;
    let reach = reach(cfg, &addr);
    if reach.is_empty() {
        bail!(UserError::new(format!(
            "nobody active is at '{}'",
            addr.label()
        )));
    }
    task.to = addr.label();
    task.status = Status::Open;
    task.owner = None;
    task.held_by.clear();
    task.lost = None;
    task.updated = board::now();
    board::save_task(cfg, &task)?;
    notify(
        &reach,
        "you",
        format!("Task {id} is handed to you: {}", task.title),
        Some(id),
    );
    Ok(format!("task {id} handed to {}", addr.label()))
}

/// Pause or resume a seat: nothing reaches it through roles or topics, and it takes no tasks, until resumed.
pub fn set_paused(
    cfg: &Config,
    caller: &Caller,
    seat: &str,
    paused: bool,
    reason: Option<String>,
) -> Result<String> {
    let seat = cfg.seat_named(seat)?.name.clone();
    check(cfg, caller, Action::Manage, &Address::Seat(seat.clone()))?;
    if paused {
        board::pause(&seat, caller.label(), reason.clone())?;
        let why = reason.map(|r| format!(": {r}")).unwrap_or_default();
        notify(
            std::slice::from_ref(&seat),
            caller.label(),
            format!(
                "You are paused by {}{why}. Finish the step you are on, then stop.",
                caller.label()
            ),
            None,
        );
        Ok(format!("seat '{seat}' paused"))
    } else {
        let was = board::resume(&seat)?;
        if was {
            notify(
                std::slice::from_ref(&seat),
                caller.label(),
                format!("You are resumed by {}.", caller.label()),
                None,
            );
        }
        Ok(format!(
            "seat '{seat}' {}",
            if was { "resumed" } else { "wasn't paused" }
        ))
    }
}

/// What a seat may ask for.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Ask {
    /// To fill a role.
    Role,
    /// A vault entry (placeholder, secret or connector).
    Grant,
    /// A rule: `name` is "action:target", e.g. "task:reviewer".
    Rule,
    /// A looser sandbox: `name` is the level, e.g. "write".
    Sandbox,
}

impl Ask {
    pub fn as_str(self) -> &'static str {
        match self {
            Ask::Role => "role",
            Ask::Grant => "grant",
            Ask::Rule => "rule",
            Ask::Sandbox => "sandbox",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Ask::Role, Ask::Grant, Ask::Rule, Ask::Sandbox]
            .into_iter()
            .find(|a| a.as_str() == s)
    }
}

/// A seat asks for something it found missing. You approve or deny it (`seat tui`, `seat team approve|deny`).
pub fn request(
    cfg: &Config,
    seat: &str,
    kind: Ask,
    name: &str,
    why: Option<String>,
) -> Result<Request> {
    let name = name.trim();
    match kind {
        Ask::Role => {
            if !cfg.roles.contains_key(name) {
                let names: Vec<&str> = cfg.roles.keys().map(String::as_str).collect();
                bail!(UserError::not_found(crate::suggest::unknown(
                    "role", name, &names
                )));
            }
            if roles_of(cfg, seat).contains(&name) {
                bail!(UserError::new(format!(
                    "seat '{seat}' already has role '{name}'"
                )));
            }
        }
        Ask::Grant => {
            let Some(e) = cfg.vault.get(name) else {
                let names: Vec<&str> = cfg.vault.keys().map(String::as_str).collect();
                bail!(UserError::not_found(crate::suggest::unknown(
                    "vault entry",
                    name,
                    &names
                )));
            };
            if crate::vault::granted(cfg, e, seat) {
                bail!(UserError::new(format!(
                    "seat '{seat}' already has '{name}'"
                )));
            }
        }
        Ask::Rule => {
            let (action, to) = parse_rule_ask(cfg, name)?;
            if allows(cfg, seat, action, &to) {
                bail!(UserError::new(format!("seat '{seat}' may already do that")));
            }
        }
        Ask::Sandbox => {
            let level = crate::sandbox::parse(name)?;
            let s = cfg.seat_named(seat)?;
            match crate::sandbox::of(cfg, s) {
                None => bail!(UserError::new(format!(
                    "seat '{seat}' has no sandbox from seatwise; its agent's own setting applies"
                ))),
                Some(e) if e.level >= level => bail!(UserError::new(format!(
                    "seat '{seat}' already runs at {} (set by {})",
                    e.level.as_str(),
                    e.from
                ))),
                Some(_) => {}
            }
            if let Some((cap, role)) = crate::sandbox::role_cap(cfg, seat)
                && cap < level
            {
                bail!(
                    UserError::new(format!(
                        "role '{role}' keeps seat '{seat}' at {}; a request can't go past a role",
                        cap.as_str()
                    ))
                    .resolution(
                        "Ask for work that fits the sandbox, or for a role whose sandbox allows it"
                    )
                );
            }
        }
    }
    let name = if kind == Ask::Sandbox {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    };
    let name = name.as_str();
    if let Some(r) = board::requests().into_iter().find(|r| {
        r.seat == seat && r.kind == kind && r.name == name && r.status == board::Decision::Pending
    }) {
        bail!(UserError::new(format!(
            "seat '{seat}' asked for that already ({})",
            r.id
        )));
    }
    let r = Request {
        id: board::new_id("r"),
        seat: seat.into(),
        kind,
        name: name.into(),
        why,
        at: board::now(),
        status: board::Decision::Pending,
        reason: None,
        decided: None,
    };
    board::save_request(&r)?;
    Ok(r)
}

/// "action:target" for a rule request.
pub fn parse_rule_ask(cfg: &Config, name: &str) -> Result<(Action, Address)> {
    let (a, to) = name.split_once(':').ok_or_else(|| {
        UserError::new(format!(
            "a rule request is \"action:target\", e.g. \"task:reviewer\", not '{name}'"
        ))
    })?;
    let action = Action::parse(a.trim())
        .ok_or_else(|| UserError::new(format!("'{a}' is not message, task or manage")))?;
    Ok((action, Address::parse(cfg, to)?))
}

/// Approve or deny a request: only you, never a session. Approving changes the config file (comments kept) and
/// wires the seat again, so the grant reaches its sessions on their next tool call.
pub fn decide(
    id: &str,
    approve: bool,
    reason: Option<String>,
    exe: &std::path::Path,
    config: &std::path::Path,
) -> Result<String> {
    if crate::privacy::agent() {
        bail!(
            UserError::new("requests are approved or denied by a person, not from a session")
                .resolution("Run it in your own terminal, or press a/d in seat tui")
                .code(Code::Refused)
        );
    }
    let named =
        || -> Result<board::Request> {
            Ok(board::request(id)?
                .ok_or_else(|| UserError::not_found(format!("no request '{id}'")))?)
        };
    named()?;
    let _held = board::lock_request(id)?;
    let mut r = named()?;
    if r.status != board::Decision::Pending {
        bail!(UserError::new(format!(
            "request {id} is already {}",
            r.status.as_str()
        )));
    }
    let mut written = None;
    if approve {
        let mut file = crate::edit::ConfigFile::open_at(config)?;
        let cfg = file.config()?;
        // Granted by hand in the meantime: approving it is still right, and changes nothing.
        if crate::intent::edit_or_same(&mut file, &crate::intent::of_request(&cfg, &r)?)?.is_ok() {
            file.save()?;
            written = Some(file.config()?);
        }
    }
    r.status = if approve {
        board::Decision::Approved
    } else {
        board::Decision::Denied
    };
    r.reason = reason.clone();
    r.decided = Some(board::now());
    board::save_request(&r)?;
    let why = reason.map(|x| format!(": {x}")).unwrap_or_default();
    let said = format!(
        "request {id} ({} {}) for seat '{}' {}{why}",
        r.kind.as_str(),
        r.name,
        r.seat,
        r.status.as_str()
    );
    notify(
        std::slice::from_ref(&r.seat),
        "you",
        format!("Your {said}"),
        None,
    );
    // The grant is in the config from the save on, so the request is decided even if a seat can't take it yet.
    if let Some(cfg) = written {
        let notes = crate::intent::settle(&cfg, exe).ok();
        for note in notes.with_context(|| format!("request {id} is approved"))? {
            crate::runlog::line(&note);
        }
    }
    Ok(said)
}

pub fn strings(v: &[String]) -> toml_edit::Value {
    toml_edit::Value::Array(v.iter().map(String::as_str).collect())
}

/// A seat's requests still waiting for a decision.
pub fn requests_of(seat: &str) -> Vec<Request> {
    board::requests()
        .into_iter()
        .filter(|r| r.seat == seat && r.status == board::Decision::Pending)
        .collect()
}

/// How `seat team work` starts a seat's CLI on a task.
pub struct WorkOptions {
    pub once: bool,
    /// Seconds between looks at the board when nothing waits.
    pub every: u64,
    /// Claude Code's `--permission-mode` for the sessions. None: whatever the seat's settings say.
    pub permission_mode: Option<String>,
    /// More arguments for the agent (a permission mode, a model).
    pub agent_args: Vec<String>,
    /// Each task in a git worktree of its own.
    pub worktree: bool,
    /// seatwise commits what a finished task left in its worktree.
    pub commit: bool,
}

/// Why a task nobody watches would not get to change anything, and what to do about it. None: nothing to say.
pub fn unattended_warning(
    cfg: &Config,
    seat: &crate::config::Seat,
    dir: &std::path::Path,
    opts: &WorkOptions,
) -> Option<String> {
    use crate::sandbox::Level;
    let level = crate::sandbox::of(cfg, seat).map(|e| e.level);
    if level == Some(Level::Read) {
        return Some(
            "its sandbox is read, so nothing can be written whatever the permission mode".into(),
        );
    }
    let given = |flags: &[&str]| {
        opts.agent_args.iter().any(|a| {
            flags
                .iter()
                .any(|f| a == f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
        })
    };
    match seat.agent {
        crate::config::Agent::Claude => {
            if given(&["--dangerously-skip-permissions"]) {
                return None;
            }
            // What is passed on by hand comes after seatwise's own flag, so the last one counts.
            let asked = opts
                .agent_args
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, a)| match a.strip_prefix("--permission-mode")? {
                    "" => opts.agent_args.get(i + 1).cloned(),
                    rest => rest.strip_prefix('=').map(String::from),
                })
                .or_else(|| opts.permission_mode.clone());
            let mode = match &asked {
                Some(m) => Some(m.clone()),
                None => match crate::preset::explained(cfg, seat, dir, &[]) {
                    Ok(x) => x.claude.and_then(|c| {
                        c.effective
                            .into_iter()
                            .find(|e| e.key == "permissions.defaultMode")
                            .and_then(|e| e.value.as_str().map(String::from))
                    }),
                    Err(e) => {
                        return Some(format!(
                            "whether a permission mode is set is unknown: {e:#}. Pass --permission-mode acceptEdits, \
                             or fix the file"
                        ));
                    }
                },
            };
            if matches!(
                mode.as_deref(),
                Some("acceptEdits" | "auto" | "bypassPermissions")
            ) {
                return None;
            }
            let (what, fix) = match asked {
                Some(m) => (
                    format!("permission mode {m}"),
                    "Use --permission-mode acceptEdits",
                ),
                None => (
                    "no permission mode".into(),
                    "Add --permission-mode acceptEdits, or set permissions.defaultMode in a preset",
                ),
            };
            Some(format!(
                "{what}: nobody is there to approve, so edits and most commands will be refused. {fix}"
            ))
        }
        crate::config::Agent::Codex => {
            if level.is_some()
                || given(&[
                    "--sandbox",
                    "-s",
                    "--full-auto",
                    "--dangerously-bypass-approvals-and-sandbox",
                ])
            {
                return None;
            }
            match crate::sandbox::codex_mode(seat) {
                Ok(Some(_)) => return None,
                Ok(None) => {}
                Err(e) => {
                    return Some(format!(
                        "whether the seat sets a sandbox mode is unknown: {e:#}"
                    ));
                }
            }
            Some(
                "no sandbox mode: `codex exec` only reads unless told otherwise, so edits will fail. \
                 Add -- --sandbox workspace-write, or give the seat sandbox = \"write\""
                    .into(),
            )
        }
    }
}

/// What the folder guard would stop for a task with a project: one line per seat that gets it (any step of its chain)
/// and couldn't start there. Only seats under strict enforcement are stopped.
pub fn blocked_in(cfg: &Config, task: &Task) -> Vec<String> {
    let Some(project) = &task.project else {
        return Vec::new();
    };
    let dir = crate::folders::normalize(&paths::expand(project), &paths::home());
    let mut out: Vec<String> = Vec::new();
    for step in std::iter::once(&task.to).chain(&task.then) {
        let Ok(addr) = Address::parse(cfg, step) else {
            continue;
        };
        for name in reach(cfg, &addr) {
            let Some(seat) = cfg.seat(&name) else {
                continue;
            };
            if cfg.enforcement_of(seat) != crate::config::Enforcement::Strict {
                continue;
            }
            if let Err(r) = crate::guard::check_start(cfg, seat, &dir) {
                let line = format!(
                    "seat '{name}' can't start in {}: {} (seat link changes who may)",
                    dir.display(),
                    r.message.trim_end_matches('.')
                );
                if !out.contains(&line) {
                    out.push(line);
                }
            }
        }
    }
    out
}

/// The prompt a worker session starts with.
pub fn work_prompt(t: &Task, sandbox: Option<crate::sandbox::Level>) -> String {
    let fence = match sandbox {
        Some(l) if l != crate::sandbox::Level::Full => format!(
            "\n\nYour sandbox is {} ({}). If the task needs more, don't work around it: call the seatwise \
             `request` tool with kind \"sandbox\" and say why, then fail the task with what is blocked.",
            l.as_str(),
            l.what()
        ),
        _ => String::new(),
    };
    format!(
        "Team task {id} from {from}: {title}\n\n{body}\n\nDo it in this folder. Look at your seatwise inbox first. \
         When you are finished, call the seatwise `task` tool with action \"done\" (or \"fail\" if it can't be done), \
         id \"{id}\" and your result: what you did, what changed and where, and what is left.{fence}",
        id = t.id,
        from = t.from,
        title = t.title,
        body = t.body.trim(),
    )
}

/// Fail the tasks whose claiming processes are all gone (or, with no record of them, whose seat has no tool server
/// running), as a session that leaves its task unfinished does: the one who handed it over hears back, and can reopen
/// it.
pub fn settle_abandoned(cfg: &Config) -> Result<()> {
    let gone = |t: &Task| t.abandoned() || t.stranded();
    for t in board::tasks(cfg)?.iter().filter(|t| gone(t)) {
        let (_held, mut task) = locked_task(cfg, &t.id)?;
        // It may have been finished, or claimed anew, since it was listed.
        if let Some(owner) = task.owner.clone().filter(|_| gone(&task)) {
            let result = format!(
                "what claimed it is gone (stopped, or the computer restarted) and the task wasn't finished; seat '{owner}' can claim it again"
            );
            task.lost = Some(owner.clone());
            finish(cfg, &Caller::Seat(owner), task, &result, false)?;
        }
    }
    Ok(())
}

/// Note the session a worker started, which may work on if the worker dies.
fn hold(cfg: &Config, seat: &str, id: &str, pid: u32) -> Result<()> {
    let session = Holder::of(seat, pid);
    let (_held, mut task) = locked_task(cfg, id)?;
    if task.status == Status::Claimed && task.owner.as_deref() == Some(seat) {
        task.held_by.push(session);
        board::save_task(cfg, &task)?;
    }
    Ok(())
}

/// `seat team work <seat>`: claim the seat's waiting tasks one at a time and run its CLI on each, non-interactively,
/// in the task's folder (else the seat's home repo or first folder). A task its session leaves unfinished fails, so
/// the one who handed it over hears back. Pausing the seat stops it taking more.
pub fn work(cfg_seat: &str, opts: &WorkOptions, exe: &std::path::Path) -> Result<i32> {
    let seat = worker(&Config::load()?, cfg_seat, opts)?;
    loop {
        let cfg = Config::load()?;
        settle_abandoned(&cfg)?;
        let task = if board::paused(&seat.name).is_some() {
            None
        } else {
            next(
                &cfg,
                &seat.name,
                &[Holder::of(&seat.name, std::process::id())],
            )?
        };
        let Some(task) = task else {
            if opts.once {
                crate::outln!("seat '{}': no task waits", seat.name);
                return Ok(0);
            }
            std::thread::sleep(std::time::Duration::from_secs(opts.every.max(5)));
            continue;
        };
        if let Some(hint) =
            crate::headroom::for_task(&cfg, &seat.name, &task, crate::headroom::Source::Ask)
        {
            crate::outln!("{hint}");
        }
        run_task(&cfg, &seat, &task, opts, exe)?;
        if opts.once {
            return Ok(0);
        }
    }
}

/// Claim one task by id and run the seat's CLI on it. Whether it ended done.
pub fn work_one(
    cfg_seat: &str,
    id: &str,
    opts: &WorkOptions,
    exe: &std::path::Path,
) -> Result<bool> {
    let cfg = Config::load()?;
    let seat = worker(&cfg, cfg_seat, opts)?;
    let task = claim(
        &cfg,
        &seat.name,
        id,
        &[Holder::of(&seat.name, std::process::id())],
    )?;
    run_task(&cfg, &seat, &task, opts, exe)
}

fn worker(cfg: &Config, name: &str, opts: &WorkOptions) -> Result<crate::config::Seat> {
    let seat = cfg.seat_named(name)?.clone();
    if !is_member(cfg, &seat.name) {
        bail!(
            UserError::new(format!("seat '{}' has no team role", seat.name))
                .resolution("Add it to a [role.<name>] seats list")
        );
    }
    if seat.agent == crate::config::Agent::Codex && opts.permission_mode.is_some() {
        bail!(
            UserError::new(format!(
                "seat '{}' runs Codex, which has no permission mode",
                seat.name
            ))
            .resolution("Use -- --sandbox workspace-write")
        );
    }
    Ok(seat)
}

fn run_task(
    cfg: &Config,
    seat: &crate::config::Seat,
    task: &Task,
    opts: &WorkOptions,
    exe: &std::path::Path,
) -> Result<bool> {
    let dir = task
        .project
        .as_deref()
        .map(paths::expand)
        .or_else(|| seat.home())
        .or_else(|| cfg.folders_of(&seat.name).into_iter().find(|p| p.is_dir()));
    let Some(dir) = dir else {
        finish_own(
            cfg,
            &seat.name,
            &task.id,
            "no folder to work in: give the task a project, or the seat a folder",
            false,
        )?;
        return Ok(false);
    };
    crate::outln!(
        "seat '{}': working on {} ({})",
        seat.name,
        task.id,
        task.title
    );
    let tree = match opts
        .worktree
        .then(|| crate::worktree::for_task(cfg, seat, &dir, &tree_name(&task.id)))
        .transpose()
    {
        Ok(tree) => tree,
        Err(e) => {
            let why = format!("no worktree: {e:#}");
            finish_own(cfg, &seat.name, &task.id, &why, false)?;
            crate::outln!("seat '{}': {} failed: {why}", seat.name, task.id);
            return Ok(false);
        }
    };
    if let Some(t) = tree.as_ref().filter(|t| t.resumed) {
        crate::outln!(
            "seat '{}': {}: branch {} was already there; going on from it",
            seat.name,
            task.id,
            t.branch
        );
    }
    let dir = tree.as_ref().map_or(dir, |t| t.workdir.clone());
    let warning = unattended_warning(cfg, seat, &dir, opts);
    if let Some(w) = &warning {
        crate::errln!("warning: seat '{}': {w}", seat.name);
    }
    let mut prompt = work_prompt(task, crate::sandbox::of(cfg, seat).map(|e| e.level));
    // Read now: the session can change the repository's settings.
    let before = tree
        .as_ref()
        .filter(|_| opts.commit)
        .map(crate::commit::before);
    if let Some(t) = &tree {
        let commit = if opts.commit {
            "Don't commit: seatwise commits what you leave there once the task is done. Name the branch"
        } else {
            "Commit your work there, name the branch"
        };
        prompt.push_str(&format!(
            "\n\nThis folder is a git worktree made for this task, on branch {}. {commit} in your task result, and \
             don't merge it: that is left to a person.",
            t.branch
        ));
    }
    let mut args = crate::start::run_line(
        seat,
        &crate::start::Mode::Unattended {
            prompt,
            limit: crate::start::Limit::Task {
                permission_mode: opts.permission_mode.clone(),
            },
        },
    );
    args.extend(opts.agent_args.iter().cloned());
    let status = std::process::Command::new(exe)
        .args(&args)
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .spawn()
        .and_then(|mut session| {
            if let Err(e) = hold(cfg, &seat.name, &task.id, session.id()) {
                crate::errln!("warning: seat '{}': {e:#}", seat.name);
            }
            session.wait()
        });
    let code = status
        .as_ref()
        .ok()
        .and_then(std::process::ExitStatus::code);
    // Only what is still this worker's: it may have been cancelled, or handed to someone else, meanwhile.
    let after =
        board::read_task(cfg, &task.id)?.filter(|t| t.owner.as_deref() == Some(seat.name.as_str()));
    if after.as_ref().is_some_and(|t| t.status == Status::Claimed) {
        let mut why = match code {
            Some(c) => format!("the session ended (exit {c}) without finishing the task"),
            None => "the session didn't start or was stopped".to_string(),
        };
        if let Some(w) = &warning {
            why.push_str(&format!(" ({w})"));
        }
        finish_own(&Config::load()?, &seat.name, &task.id, &why, false)?;
        crate::outln!("seat '{}': {} failed: {why}", seat.name, task.id);
    } else if after.is_none() {
        crate::outln!(
            "seat '{}': {} was taken from it; left as it is",
            seat.name,
            task.id
        );
    } else {
        crate::outln!("seat '{}': {} finished", seat.name, task.id);
    }
    let done = after.as_ref().is_some_and(|t| t.status == Status::Done);
    if let Some(t) = &tree {
        let committed = before.map(|before| {
            let ended = if !done {
                Err("the task did not end done".to_string())
            } else if code != Some(0) {
                Err(match code {
                    Some(c) => format!("the session ended with exit {c}"),
                    None => "the session was stopped".to_string(),
                })
            } else {
                Ok(())
            };
            ended
                .and(before)
                .and_then(|b| {
                    let title: String = task
                        .title
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .collect();
                    let message =
                        format!("{title}\n\nTeam task {}, committed by seatwise.", task.id);
                    b.commit(
                        &Config::load().map_err(|e| format!("{e:#}"))?,
                        seat,
                        t,
                        &message,
                    )
                })
                .unwrap_or_else(|why| format!("not committed: {why}"))
        });
        report_branch(cfg, seat, &task.id, t, committed.as_deref())?;
    }
    Ok(done)
}

/// Say where a task's work is: here, in the task's result, and to the seat that handed it over.
fn report_branch(
    cfg: &Config,
    seat: &crate::config::Seat,
    id: &str,
    tree: &crate::worktree::Tree,
    committed: Option<&str>,
) -> Result<()> {
    let mut report = tree.report();
    if let Some(c) = committed {
        report = format!("{report}. {c}");
    }
    crate::outln!("seat '{}': {id}: {report}", seat.name);
    if board::read_task(cfg, id)?.is_none() {
        return Ok(());
    }
    let (_held, mut task) = locked_task(cfg, id)?;
    let note = format!("[{report}]");
    task.result = Some(match task.result.take() {
        Some(r) => format!("{r}\n{note}"),
        None => note,
    });
    board::save_task(cfg, &task)?;
    if cfg.seat(&task.from).is_some() && task.from != seat.name {
        notify(
            std::slice::from_ref(&task.from),
            &seat.name,
            format!("Task {id}: {report}"),
            Some(id),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::parse(
            r##"
            [[seat]]
            name = "lead"
            config_dir = "/tmp/x-lead"
            [[seat]]
            name = "a"
            config_dir = "/tmp/x-a"
            [[seat]]
            name = "b"
            config_dir = "/tmp/x-b"
            [role.boss]
            seats = ["lead"]
            [role.dev]
            seats = ["a", "b"]
            topics = ["builds"]
            [[rule]]
            from = "boss"
            to = "*"
            allow = ["message", "task", "manage"]
            [[rule]]
            from = "dev"
            to = "boss"
            allow = ["message"]
            [[rule]]
            from = "a"
            to = "#builds"
            allow = ["message"]
            "##,
        )
        .unwrap()
    }

    #[test]
    fn rules_cover_seats_roles_topics_and_everyone() {
        let c = cfg();
        let addr = |s: &str| Address::parse(&c, s).unwrap();
        assert!(allows(&c, "lead", Action::Task, &addr("dev")));
        assert!(allows(&c, "lead", Action::Manage, &addr("a")));
        assert!(allows(&c, "lead", Action::Message, &addr("*")));
        assert!(allows(&c, "a", Action::Message, &addr("lead")));
        assert!(allows(&c, "a", Action::Message, &addr("boss")));
        assert!(!allows(&c, "a", Action::Task, &addr("lead")));
        assert!(!allows(&c, "a", Action::Message, &addr("b")));
        assert!(!allows(&c, "a", Action::Message, &addr("*")));
        assert!(allows(&c, "a", Action::Message, &addr("#builds")));
        assert!(!allows(&c, "b", Action::Message, &addr("#builds")));
        assert!(Address::parse(&c, "#nope").is_err());
        assert!(Address::parse(&c, "nobody").is_err());
    }

    #[test]
    fn an_off_role_or_team_reaches_nobody_but_keeps_its_sandbox() {
        let mut c = cfg();
        c.roles.get_mut("dev").unwrap().enabled = false;
        c.roles.get_mut("dev").unwrap().sandbox = Some(crate::sandbox::Level::Read);
        let dev = Address::parse(&c, "dev").unwrap();
        assert!(reach(&c, &dev).is_empty());
        assert!(!is_member(&c, "a") && is_member(&c, "lead"));
        assert!(!allows(
            &c,
            "a",
            Action::Message,
            &Address::parse(&c, "boss").unwrap()
        ));
        assert_eq!(roles_held(&c, "a"), ["dev"]);
        let a = c.seat("a").unwrap().clone();
        assert_eq!(
            crate::sandbox::of(&c, &a).map(|e| e.level),
            Some(crate::sandbox::Level::Read),
            "an off role still holds its sandbox"
        );
        c.roles.get_mut("dev").unwrap().enabled = true;
        c.team.enabled = false;
        assert!(!on(&c) && !is_member(&c, "lead") && reach(&c, &dev).is_empty());
        assert_eq!(
            crate::sandbox::of(&c, &a).map(|e| e.level),
            Some(crate::sandbox::Level::Read)
        );
    }

    #[test]
    fn addresses_include_their_seats() {
        let c = cfg();
        let addr = |s: &str| Address::parse(&c, s).unwrap();
        assert!(addr("dev").includes(&c, "a"));
        assert!(!addr("dev").includes(&c, "lead"));
        assert!(addr("#builds").includes(&c, "b"));
        assert!(addr("*").includes(&c, "lead"));
        assert_eq!(roles_of(&c, "a"), ["dev"]);
        assert!(check(&c, &Caller::Owner, Action::Manage, &addr("*")).is_ok());
    }

    #[test]
    fn bad_team_config_is_refused() {
        let base = "[[seat]]\nname = \"a\"\nconfig_dir = \"/tmp/x-a\"\n";
        for (extra, says) in [
            ("[role.a]\nseats = [\"a\"]", "name of a seat"),
            ("[role.r]\nseats = [\"zz\"]", "unknown seat"),
            ("[role.r]\nread = [\"docs\"]", "unknown source"),
            (
                "[[rule]]\nfrom = \"x\"\nto = \"*\"\nallow = [\"message\"]",
                "not a seat",
            ),
            (
                "[[rule]]\nfrom = \"a\"\nto = \"*\"\nallow = []",
                "allows nothing",
            ),
        ] {
            let e = Config::parse(&format!("{base}{extra}")).unwrap_err();
            assert!(format!("{e:#}").contains(says), "{extra}: {e:#}");
        }
    }

    #[test]
    fn a_codex_config_it_cannot_read_leaves_the_sandbox_mode_unknown() {
        let t = tempfile::tempdir().unwrap();
        let seat = crate::config::Seat {
            name: "c".into(),
            agent: crate::config::Agent::Codex,
            config_dir: t.path().display().to_string(),
            ..Default::default()
        };
        let cfg = Config {
            seats: vec![seat.clone()],
            ..Config::default()
        };
        let opts = WorkOptions {
            once: true,
            every: 0,
            permission_mode: None,
            agent_args: vec![],
            worktree: false,
            commit: false,
        };
        let warn =
            |cfg: &Config| unattended_warning(cfg, &seat, t.path(), &opts).unwrap_or_default();
        assert!(warn(&cfg).contains("no sandbox mode"), "{}", warn(&cfg));
        std::fs::write(t.path().join("config.toml"), "sandbox_mode = ").unwrap();
        let w = warn(&cfg);
        assert!(w.contains("is unknown") && w.contains("config.toml"), "{w}");
        assert!(!w.contains("no sandbox mode"), "{w}");
        std::fs::write(
            t.path().join("config.toml"),
            "sandbox_mode = \"workspace-write\"\n",
        )
        .unwrap();
        assert_eq!(unattended_warning(&cfg, &seat, t.path(), &opts), None);
    }
}
