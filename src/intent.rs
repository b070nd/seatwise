//! Intents: every change a person makes from the TUI, the command line or an approved request, named once and
//! made in one place.
//!
//! An intent either changes the config ([`Effect::Config`]: staged in a [`ConfigFile`], written on save) or acts
//! now ([`Effect::Now`]: the board, the keychain). [`edit`] makes a config intent's change, [`now`] carries out the
//! other kind, and [`settle`] brings the seats in line after the config is written (guard hooks, team wiring, shared
//! files, sandboxes). [`prepare_start`] runs the same steps before `seat run` or the desktop app starts a seat.
//! [`commit`] does all of it at once, for the command line.

use crate::config::{Agent, Config, Enforcement, Seat};
use crate::edit::ConfigFile;
use crate::error::UserError;
use crate::sandbox::Level;
use crate::team::Action;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

/// A plain config value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    Str(String),
    Bool(bool),
    List(Vec<String>),
}

impl Val {
    fn toml(&self) -> toml_edit::Value {
        match self {
            Val::Str(s) => s.as_str().into(),
            Val::Bool(b) => (*b).into(),
            Val::List(v) => crate::team::strings(v),
        }
    }
}

/// A secret typed by a person: never printed, not even in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// Grant a vault entry to a seat, a role or "*" (kept once).
    Grant {
        entry: String,
        to: String,
    },
    Revoke {
        entry: String,
        from: String,
    },
    /// Replace an entry's grant list.
    Grants {
        entry: String,
        to: Vec<String>,
    },
    JoinRole {
        seat: String,
        role: String,
    },
    LeaveRole {
        seat: String,
        role: String,
    },
    AddRule {
        from: String,
        to: String,
        action: Action,
    },
    /// What `from` may do to `to`, as one rule in place of every rule between exactly these two; empty removes them.
    Edge {
        from: String,
        to: String,
        allow: Vec<Action>,
    },
    /// Give a folder to a seat ("any" for every seat).
    Link {
        folder: PathBuf,
        owner: String,
    },
    Unlink {
        folder: PathBuf,
    },
    /// A seat's own sandbox level; None takes it off.
    Sandbox {
        seat: String,
        level: Option<Level>,
    },
    SeatOn {
        seat: String,
        on: bool,
    },
    /// The team as a whole on or off.
    TeamOn {
        on: bool,
    },
    RoleOn {
        role: String,
        on: bool,
    },
    /// New roles and rules at once, as `seat team init` drafted them.
    Blueprint(Box<crate::blueprint::Blueprint>),
    Enforcement {
        seat: String,
        level: Option<Enforcement>,
    },
    AgentOn {
        agent: Agent,
        on: bool,
    },
    PresetOn {
        preset: String,
        on: bool,
    },
    /// A group's setting; None goes back to the default.
    Group {
        group: String,
        key: String,
        value: Option<Val>,
    },
    /// A vault entry's plain setting (`kind`, `value`, `export`) or a seat's own placeholder value (`seat`).
    Vault {
        entry: String,
        key: String,
        seat: Option<String>,
        value: Option<Val>,
    },
    /// A new place a vault value can apply to: a seat, a project and an environment.
    Scope(crate::vault::Scope),
    /// The environment a project's sessions get vault values for; None goes back to the default.
    FolderEnv {
        folder: std::path::PathBuf,
        env: Option<String>,
    },
    /// A preset's description, profiles and settings, as the preset editor drafted them.
    Preset(Box<crate::draft::Draft>),
    /// Any other setting: a table path (empty for the top) and a key.
    Set {
        table: Vec<String>,
        key: String,
        value: Option<Val>,
    },
    // What acts now:
    Pause {
        seat: String,
        paused: bool,
    },
    /// Cancel (false) or reopen (true) a task.
    TaskOpen {
        id: String,
        open: bool,
    },
    Reassign {
        id: String,
        to: String,
    },
    /// A secret's shared value (seat None) or a seat's own; None forgets it.
    Secret {
        entry: String,
        seat: Option<String>,
        value: Option<Secret>,
    },
    Decide {
        request: String,
        approve: bool,
        reason: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Changes the config: staged, then written.
    Config,
    /// Acts now (the board, the keychain); a decision also writes the config itself.
    Now,
}

impl Intent {
    pub fn effect(&self) -> Effect {
        match self {
            Intent::Pause { .. }
            | Intent::TaskOpen { .. }
            | Intent::Reassign { .. }
            | Intent::Secret { .. }
            | Intent::Decide { .. } => Effect::Now,
            _ => Effect::Config,
        }
    }

    /// What it does, in a few words.
    pub fn describe(&self) -> String {
        match self {
            Intent::Grant { entry, to } => format!("grant {entry} to {to}"),
            Intent::Revoke { entry, from } => format!("take {entry} back from {from}"),
            Intent::Grants { entry, to } if to.is_empty() => format!("grant {entry} to nobody"),
            Intent::Grants { entry, to } => format!("grant {entry} to {}", to.join(", ")),
            Intent::JoinRole { seat, role } => format!("put seat '{seat}' in role '{role}'"),
            Intent::LeaveRole { seat, role } => format!("take seat '{seat}' out of role '{role}'"),
            Intent::AddRule { from, to, action } => {
                format!("let {from} {} {to}", action.as_str())
            }
            Intent::Edge { from, to, allow } if allow.is_empty() => {
                format!("remove the edge {from} → {to}")
            }
            Intent::Edge { from, to, allow } => format!(
                "let {from} {} {to}",
                allow
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Intent::Link { folder, owner } => {
                format!("give {} to {owner}", crate::paths::contract(folder))
            }
            Intent::Unlink { folder } => format!("unlink {}", crate::paths::contract(folder)),
            Intent::Sandbox { seat, level } => format!(
                "sandbox of seat '{seat}': {}",
                level.map_or("off", |l| l.as_str())
            ),
            Intent::SeatOn { seat, on } => {
                format!("{} seat '{seat}'", if *on { "enable" } else { "disable" })
            }
            Intent::TeamOn { on } => format!("turn the team {}", if *on { "on" } else { "off" }),
            Intent::RoleOn { role, on } => {
                format!("turn role '{role}' {}", if *on { "on" } else { "off" })
            }
            Intent::Blueprint(b) => format!(
                "set up roles {} with {} rule(s)",
                b.roles.keys().cloned().collect::<Vec<_>>().join(", "),
                b.rules.len()
            ),
            Intent::Enforcement { seat, level } => format!(
                "enforcement of seat '{seat}': {}",
                level.map_or("global", |l| l.as_str())
            ),
            Intent::AgentOn { agent, on } => format!(
                "{} {}",
                if *on { "turn on" } else { "turn off" },
                agent.as_str()
            ),
            Intent::PresetOn { preset, on } => format!(
                "{} preset '{preset}'",
                if *on { "turn on" } else { "turn off" }
            ),
            Intent::Group { group, key, value } => {
                format!("group '{group}' {key}: {}", shown(value.as_ref()))
            }
            Intent::Vault {
                entry,
                key,
                seat,
                value,
            } => match seat {
                Some(s) if s.starts_with('#') => {
                    format!("{entry} for scope {s}: {}", shown(value.as_ref()))
                }
                Some(s) => format!("{entry} for seat '{s}': {}", shown(value.as_ref())),
                None => format!("{entry} {key}: {}", shown(value.as_ref())),
            },
            Intent::Scope(x) => format!(
                "scope {}:{}:{} ({})",
                x.seat.as_deref().unwrap_or("*"),
                x.project.as_deref().unwrap_or("*"),
                x.env.as_deref().unwrap_or("*"),
                x.reference
            ),
            Intent::FolderEnv { folder, env } => format!(
                "{} environment: {}",
                crate::paths::contract(folder),
                env.as_deref().unwrap_or(crate::vault::DEFAULT_ENV)
            ),
            Intent::Preset(d) => format!("preset '{}' settings", d.name),
            Intent::Set { table, key, value } => {
                let mut at = table.clone();
                at.push(key.clone());
                format!("{}: {}", at.join("."), shown(value.as_ref()))
            }
            Intent::Pause { seat, paused } => {
                format!("{} seat '{seat}'", if *paused { "pause" } else { "resume" })
            }
            Intent::TaskOpen { id, open } => {
                format!("{} task {id}", if *open { "reopen" } else { "cancel" })
            }
            Intent::Reassign { id, to } => format!("hand task {id} to {to}"),
            Intent::Secret { entry, seat, value } => {
                let whose = seat.as_ref().map_or("shared".to_string(), |s| {
                    if s.starts_with('#') {
                        format!("scope {s}")
                    } else {
                        format!("seat '{s}'")
                    }
                });
                match value {
                    Some(_) => format!("set the {whose} value of {entry}"),
                    None => format!("remove the {whose} value of {entry}"),
                }
            }
            Intent::Decide {
                request, approve, ..
            } => format!(
                "{} request {request}",
                if *approve { "approve" } else { "deny" }
            ),
        }
    }
}

fn shown(v: Option<&Val>) -> String {
    match v {
        None => "default".into(),
        Some(Val::Str(s)) => s.clone(),
        Some(Val::Bool(b)) => b.to_string(),
        Some(Val::List(l)) if l.is_empty() => "none".into(),
        Some(Val::List(l)) => l.join(", "),
    }
}

/// Make a config intent's change in `file`. The result is checked: an intent that would make the config invalid
/// changes nothing and says why. Returns what was done.
pub fn edit(file: &mut ConfigFile, i: &Intent) -> Result<String> {
    if i.effect() != Effect::Config {
        bail!("'{}' acts now; it isn't a config change", i.describe());
    }
    let cfg = file.config()?;
    let mut next = file.clone();
    change(&mut next, &cfg, i)?;
    next.config()?; // still valid?
    *file = next;
    Ok(i.describe())
}

fn entry<'a>(cfg: &'a Config, name: &str) -> Result<&'a crate::vault::Entry> {
    cfg.vault.get(name).ok_or_else(|| {
        let names: Vec<&str> = cfg.vault.keys().map(String::as_str).collect();
        UserError::not_found(crate::suggest::unknown("vault entry", name, &names)).into()
    })
}

fn role_seats(cfg: &Config, role: &str) -> Result<Vec<String>> {
    cfg.roles.get(role).map(|r| r.seats.clone()).ok_or_else(|| {
        let names: Vec<&str> = cfg.roles.keys().map(String::as_str).collect();
        UserError::not_found(crate::suggest::unknown("role", role, &names)).into()
    })
}

/// An intent that is in effect already: nothing to change, and not a failure.
#[derive(Debug)]
pub struct Unchanged(pub String);

impl std::fmt::Display for Unchanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unchanged {}

/// What `edit` said, or `None` when the intent was in effect already (with what `edit` said about that).
pub fn edit_or_same(
    file: &mut ConfigFile,
    i: &Intent,
) -> Result<std::result::Result<String, String>> {
    match edit(file, i) {
        Ok(done) => Ok(Ok(done)),
        Err(e) => match e.downcast_ref::<Unchanged>() {
            Some(u) => Ok(Err(u.0.clone())),
            None => Err(e),
        },
    }
}

fn change(f: &mut ConfigFile, cfg: &Config, i: &Intent) -> Result<()> {
    use crate::team::strings;
    match i {
        Intent::Grant { entry: n, to } => {
            let mut grant = entry(cfg, n)?.grant.clone();
            if grant.contains(to) {
                bail!(Unchanged(format!("{n} is granted to {to} already")));
            }
            grant.push(to.clone());
            f.set(&["vault", n], "grant", Some(strings(&grant)))
        }
        Intent::Revoke { entry: n, from } => {
            let mut grant = entry(cfg, n)?.grant.clone();
            let before = grant.len();
            grant.retain(|g| g != from);
            if grant.len() == before {
                bail!(Unchanged(format!("{n} isn't granted to {from}")));
            }
            f.set(&["vault", n], "grant", Some(strings(&grant)))
        }
        Intent::Grants { entry: n, to } => {
            entry(cfg, n)?;
            let mut list: Vec<String> = Vec::new();
            for t in to {
                if !list.contains(t) {
                    list.push(t.clone());
                }
            }
            f.set(&["vault", n], "grant", Some(strings(&list)))
        }
        Intent::JoinRole { seat, role } => {
            let seat = cfg.seat_named(seat)?.name.clone();
            let mut seats = role_seats(cfg, role)?;
            if crate::team::roles_held(cfg, &seat).contains(&role.as_str()) {
                bail!(Unchanged(format!(
                    "seat '{seat}' has role '{role}' already"
                )));
            }
            seats.push(seat);
            f.set(&["role", role], "seats", Some(strings(&seats)))
        }
        Intent::LeaveRole { seat, role } => {
            let seat = cfg.seat_named(seat)?;
            let mut seats = role_seats(cfg, role)?;
            let before = seats.len();
            seats.retain(|s| s != &seat.name && !seat.aliases.contains(s));
            if seats.len() == before {
                bail!(Unchanged(format!(
                    "seat '{}' isn't in role '{role}'",
                    seat.name
                )));
            }
            f.set(&["role", role], "seats", Some(strings(&seats)))
        }
        Intent::AddRule { from, to, action } => {
            f.add_rule(from, to, &[action.as_str()]);
            Ok(())
        }
        Intent::Edge { from, to, allow } => {
            f.set_edge(
                from,
                to,
                &allow.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
            );
            Ok(())
        }
        Intent::Link { folder, owner } => {
            if owner != "any" && owner != crate::config::NONE {
                cfg.seat_named(owner)?;
            }
            let owner = cfg.seat(owner).map_or(owner.as_str(), |s| s.name.as_str());
            f.link(folder, owner);
            Ok(())
        }
        Intent::Unlink { folder } => {
            if !f.unlink(folder) {
                bail!(UserError::new(format!(
                    "{} isn't linked",
                    crate::paths::contract(folder)
                )));
            }
            Ok(())
        }
        Intent::Sandbox { seat, level } => {
            let seat = cfg.seat_named(seat)?.name.clone();
            f.set_seat_value(&seat, "sandbox", level.map(|l| l.as_str().into()))
        }
        Intent::SeatOn { seat, on } => {
            let seat = cfg.seat_named(seat)?.name.clone();
            f.set_seat_enabled(&seat, *on)
        }
        Intent::TeamOn { on } => {
            if cfg.roles.is_empty() {
                bail!(
                    UserError::new("there is no team yet").resolution("Set one up: seat team init")
                );
            }
            if cfg.team.enabled == *on {
                bail!(Unchanged(format!(
                    "the team is {} already",
                    if *on { "on" } else { "off" }
                )));
            }
            f.set(&["team"], "enabled", (!*on).then(|| false.into()))
        }
        Intent::RoleOn { role, on } => {
            let r = role_seats(cfg, role).map(|_| &cfg.roles[role])?;
            if r.enabled == *on {
                bail!(Unchanged(format!(
                    "role '{role}' is {} already",
                    if *on { "on" } else { "off" }
                )));
            }
            f.set(&["role", role], "enabled", (!*on).then(|| false.into()))
        }
        Intent::Blueprint(b) => {
            b.check(cfg)?;
            for (name, r) in &b.roles {
                f.set(&["role", name], "seats", Some(strings(&r.seats)))?;
                if let Some(i) = &r.instructions {
                    f.set(&["role", name], "instructions", Some(i.as_str().into()))?;
                }
                if !r.topics.is_empty() {
                    f.set(&["role", name], "topics", Some(strings(&r.topics)))?;
                }
            }
            for r in &b.rules {
                let allow: Vec<&str> = r.allow.iter().map(|a| a.as_str()).collect();
                f.add_rule(&r.from, &r.to, &allow);
            }
            Ok(())
        }
        Intent::Enforcement { seat, level } => {
            let seat = cfg.seat_named(seat)?.name.clone();
            f.set_seat_value(&seat, "enforcement", level.map(|l| l.as_str().into()))
        }
        Intent::AgentOn { agent, on } => f.set(
            &["agents"],
            agent.as_str(),
            (!on).then(|| toml_edit::Value::from(false)),
        ),
        Intent::PresetOn { preset, on } => f.set_preset_enabled(cfg, preset, *on),
        Intent::Group { group, key, value } => {
            f.set_group(group, key, value.as_ref().map(Val::toml))
        }
        Intent::Vault {
            entry: n,
            key,
            seat,
            value,
        } => {
            if key != "kind" {
                entry(cfg, n)?;
            }
            match seat {
                Some(s) => {
                    let s = crate::vault::holder_checked(cfg, s)?;
                    f.set(&["vault", n, "values"], &s, value.as_ref().map(Val::toml))
                }
                None => f.set(&["vault", n], key, value.as_ref().map(Val::toml)),
            }
        }
        Intent::Scope(x) => {
            f.add_scope(x);
            Ok(())
        }
        Intent::FolderEnv { folder, env } => {
            f.set_folder(folder, "env", env.as_deref().map(Into::into))
        }
        Intent::Preset(d) => d.save(cfg, f),
        Intent::Set { table, key, value } => {
            let path: Vec<&str> = table.iter().map(String::as_str).collect();
            f.set(&path, key, value.as_ref().map(Val::toml))
        }
        _ => unreachable!("checked by edit"),
    }
}

/// Where an intent acts: the `seat` binary (wiring), and the config file a decision writes.
pub struct Ctx<'a> {
    pub exe: &'a Path,
    pub config: &'a Path,
}

/// Carry out an intent that acts now, as you (never a seat).
pub fn now(cfg: &Config, i: &Intent, ctx: &Ctx) -> Result<String> {
    use crate::team::Caller;
    match i {
        Intent::Pause { seat, paused } => {
            crate::team::set_paused(cfg, &Caller::Owner, seat, *paused, None)
        }
        Intent::TaskOpen { id, open } => crate::team::task_set_open(cfg, &Caller::Owner, id, *open),
        Intent::Reassign { id, to } => crate::team::task_reassign(cfg, id, to),
        Intent::Secret {
            entry: n,
            seat,
            value,
        } => {
            let e = entry(cfg, n)?;
            if e.kind != crate::vault::Kind::Secret {
                bail!(UserError::new(format!("{n} isn't a secret")));
            }
            let seat = match seat {
                Some(s) => Some(crate::vault::holder_checked(cfg, s)?),
                None => None,
            };
            match value {
                Some(v) if v.0.is_empty() => bail!(UserError::new("nothing typed; not set")),
                Some(v) => crate::vault::store(n, seat.as_deref(), &v.0).map(|()| i.describe()),
                None => match crate::vault::forget(n, seat.as_deref(), false)? {
                    crate::vault::Forgot::Nothing => {
                        bail!(UserError::new(format!("{n} has no such value")))
                    }
                    crate::vault::Forgot::Value => Ok(i.describe()),
                    older => Ok(older.note(n)),
                },
            }
        }
        Intent::Decide {
            request,
            approve,
            reason,
        } => crate::team::decide(request, *approve, reason.clone(), ctx.exe, ctx.config),
        _ => bail!("'{}' changes the config; stage it with edit", i.describe()),
    }
}

/// After the config is written: put each seat in line with it (the steps of [`line_up`]), then the presets applied into
/// projects. Returns what changed (a seat that couldn't be brought in line is said too).
pub fn settle(cfg: &Config, exe: &Path) -> Settled {
    let mut out = Settled::default();
    for seat in &cfg.seats {
        let one = settle_seat(cfg, seat, exe);
        out.absorb(one);
    }
    // Presets applied into projects: written now, so the desktop app sees them before the next `seat run`.
    let (notes, failed) = crate::preset::settle_projects(cfg);
    out.absorb(Settled { notes, failed });
    out
}

/// Why a seat is brought in line. The steps are the same; what a failure does differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    /// After a config change, for every seat: a failure is said, and one seat's doesn't stop another's.
    Change,
    /// Before a session or the desktop app starts on the seat. A guarded seat whose hooks can't be put back (strict)
    /// or a seat without its sandbox doesn't start; settings drift since the last start is reported.
    Start,
    /// Before `claude --version` or `--help`, which start no session: a start without the guard hooks and tool
    /// wiring.
    Probe,
}

/// [`settle`] for one seat, after a config change.
pub fn settle_seat(cfg: &Config, seat: &Seat, exe: &Path) -> Settled {
    let mut out = Settled::default();
    let mut notes = Vec::new();
    match line_up(cfg, seat, exe, Occasion::Change, &mut |n| notes.push(n)) {
        Ok(failed) => out.failed = failed,
        Err(e) => out.failed.push(format!("seat '{}': {e:#}", seat.name)),
    }
    out.notes = notes;
    out
}

/// Bring a seat in line before it starts (`seat run`, the desktop app). Each note goes to `say` as it happens, so
/// none is lost when a later step stops the start; an error means the seat must not start.
pub fn prepare_start(
    cfg: &Config,
    seat: &Seat,
    exe: &Path,
    occasion: Occasion,
    say: &mut dyn FnMut(String),
) -> Result<()> {
    debug_assert_ne!(occasion, Occasion::Change);
    line_up(cfg, seat, exe, occasion, say)?;
    if occasion == Occasion::Start
        && let Some(note) = crate::upgrade::note(cfg)
    {
        say(note);
    }
    Ok(())
}

/// The one list of steps that keeps a seat in line with the config. Returns what failed at a change; at a start a
/// failure that matters is the error.
fn line_up(
    cfg: &Config,
    seat: &Seat,
    exe: &Path,
    occasion: Occasion,
    say: &mut dyn FnMut(String),
) -> Result<Vec<String>> {
    let starting = occasion != Occasion::Change;
    let name = &seat.name;
    let mut failed = Vec::new();
    // A step whose failure stops a start, and is said at a change.
    let step = |what: &str,
                r: Result<Vec<String>>,
                say: &mut dyn FnMut(String),
                failed: &mut Vec<String>| {
        match r {
            Ok(notes) => notes.into_iter().for_each(&mut *say),
            Err(e) if starting => return Err(e.context(format!("seat '{name}': {what}"))),
            Err(e) => failed.push(format!("seat '{name}': {what}: {e:#}")),
        }
        Ok(())
    };
    // First, so the writes below aren't taken for hand edits; reported against the last start, so only at one.
    if starting {
        step(
            "settings snapshot not compared",
            crate::sync::reconcile(seat, &cfg.track),
            say,
            &mut failed,
        )?;
    }
    // Copies come before the guard hooks, so the hooks are checked as they will be.
    step(
        "shared files not copied",
        crate::share::apply(cfg, seat),
        say,
        &mut failed,
    )?;
    step(
        "home repo skills not copied",
        crate::home::apply_skills(cfg, seat),
        say,
        &mut failed,
    )?;
    if occasion != Occasion::Probe {
        hooks(cfg, seat, exe, starting, say)?;
        // The team tools and the vault connectors granted to the seat; a failure is said, a start goes on.
        match crate::wiring::ensure(cfg, seat, exe) {
            Ok(notes) => notes.into_iter().for_each(&mut *say),
            Err(e) if starting => say(format!("team wiring not updated: {e:#}")),
            Err(e) => failed.push(format!("seat '{name}': team wiring not updated: {e:#}")),
        }
        // Tools that aren't there or are old are no reason to stop. Ones that work with another seat's or another
        // setup's mail, tasks and secrets are, whoever put them there.
        if starting {
            let file = crate::paths::contract(&seat.config_dir().join("config.toml"));
            let others = crate::wiring::of_others(seat).with_context(|| {
                format!(
                    "seat '{name}': whose tools it would start with can't be told, so not started"
                )
            })?;
            if !others.is_empty() {
                let names: Vec<String> = others.iter().map(|n| format!("'{n}'")).collect();
                bail!(
                    UserError::new(format!(
                        "seat '{name}': its MCP server(s) {} work for another seat, or with another seatwise config \
                         or data folder, so not started",
                        names.join(", ")
                    ))
                    .resolution(match seat.agent {
                        crate::config::Agent::Codex => format!(
                            "Take them out of {file}, or turn them off there (enabled = false)"
                        ),
                        crate::config::Agent::Claude => {
                            "Take out the SEATWISE_ variables in their env, or the servers: claude mcp remove".into()
                        }
                    })
                );
            }
        }
    }
    let file = seat.hooks_file().display().to_string();
    step(
        "compaction window not set",
        crate::compact::enforce(cfg, seat).map(|c| c.map(|c| c.note(&file)).into_iter().collect()),
        say,
        &mut failed,
    )?;
    // A seat that should run sandboxed doesn't start without its sandbox in place (fails closed).
    step(
        if starting {
            "sandbox not set, so not started"
        } else {
            "sandbox not set"
        },
        crate::sandbox::enforce(cfg, seat).map(|n| {
            n.map(|n| format!("seat '{name}': {n}"))
                .into_iter()
                .collect()
        }),
        say,
        &mut failed,
    )?;
    Ok(failed)
}

/// Guard hooks in, refreshed, or out, as the seat's enforcement says. At a start a guarded seat needs them current:
/// if they can't be put back, a strict seat doesn't start and a warned one is told.
fn hooks(
    cfg: &Config,
    seat: &Seat,
    exe: &Path,
    starting: bool,
    say: &mut dyn FnMut(String),
) -> Result<()> {
    use crate::claude::HookState;
    let level = cfg.enforcement_of(seat);
    let before = crate::claude::hook_state(cfg, seat, exe);
    if before == HookState::Current && level != Enforcement::Off {
        return Ok(());
    }
    let done = crate::claude::install_hooks(cfg, seat, exe).and_then(|on| {
        let after = crate::claude::hook_state(cfg, seat, exe);
        if on && after != HookState::Current {
            anyhow::bail!("they still don't match after installing");
        }
        Ok((on, after))
    });
    let why = match done {
        Ok((on, after)) => {
            if after != before {
                let what = match (on, &before) {
                    (false, _) => "removed",
                    (true, HookState::Missing) => "installed",
                    (true, _) => "refreshed",
                };
                say(format!(
                    "seat '{}': guard hooks {what} in {}",
                    seat.name,
                    seat.hooks_file().display()
                ));
            }
            return Ok(());
        }
        Err(e) => format!("{e:#}"),
    };
    if !starting || level == Enforcement::Off {
        // Said, not failed: settling runs after every config change, for every seat, and one seat's damaged
        // settings file must not fail a change to another. A start stays the gate.
        say(format!(
            "seat '{}': guard hooks not updated ({why}); `seat run {}` puts them back or refuses to start",
            seat.name, seat.name
        ));
        return Ok(());
    }
    let refusal = crate::guard::Refusal {
        message: format!(
            "seat '{}' is guarded, but its hooks are {} and couldn't be put back ({why}).",
            seat.name,
            match before {
                HookState::Missing => "missing",
                HookState::Unknown(_) => "unknown",
                _ => "outdated",
            },
        ),
        resolution: Some(format!(
            "Fix {}, then: seat install-hooks {}",
            seat.hooks_file().display(),
            seat.name
        )),
    };
    crate::runlog::line(&format!("guard ({level:?}): {refusal}"));
    if level == Enforcement::Strict {
        return Err(crate::error::UserError::from(refusal).into());
    }
    say(format!("warning: {refusal}"));
    Ok(())
}

/// What settling changed on the seats, and what it couldn't.
#[derive(Debug, Default)]
pub struct Settled {
    pub notes: Vec<String>,
    pub failed: Vec<String>,
}

impl Settled {
    fn absorb(&mut self, other: Settled) {
        self.notes.extend(other.notes);
        self.failed.extend(other.failed);
    }

    /// The notes, or an error naming every seat that couldn't be brought in line.
    pub fn ok(self) -> Result<Vec<String>> {
        if self.failed.is_empty() {
            return Ok(self.notes);
        }
        bail!(
            "the config is written, but {}\nFix that, then run `seat team sync` to settle the seats again.",
            self.failed.join("; ")
        )
    }
}

/// Do an intent now, whatever its kind, on the config file at `config`: a config change is written and settled.
/// Returns what was done, then what changed on the seats.
pub fn commit(i: &Intent, ctx: &Ctx) -> Result<Vec<String>> {
    let mut file = ConfigFile::open_at(ctx.config)?;
    match i.effect() {
        Effect::Config => {
            let said = match edit_or_same(&mut file, i)? {
                Ok(said) => said,
                Err(same) => return Ok(vec![same]),
            };
            file.save()?;
            let mut out = vec![said];
            out.extend(settle(&file.config()?, ctx.exe).ok()?);
            Ok(out)
        }
        Effect::Now => Ok(vec![now(&file.config()?, i, ctx)?]),
    }
}

/// Change the config file with `change`, save it and bring the seats in line, as [`commit`] does for an intent.
/// For the command line's changes that are not (yet) an [`Intent`] of their own. Nothing is written when
/// `change` fails or leaves the config invalid. Returns what `change` returned and what changed on the seats.
pub fn transact<T>(
    ctx: &Ctx,
    change: impl FnOnce(&mut ConfigFile) -> Result<T>,
) -> Result<(T, Vec<String>)> {
    let (value, settled) = transact_then(ctx, change, |_| Ok(()))?;
    Ok((value, settled.ok()?))
}

/// [`transact`] with a follow-up that belongs to the change, run as soon as it is written: a seat that can't be
/// brought in line afterwards doesn't stop it, and its own failure doesn't stop the seats.
pub fn transact_then<T>(
    ctx: &Ctx,
    change: impl FnOnce(&mut ConfigFile) -> Result<T>,
    then: impl FnOnce(&Config) -> Result<()>,
) -> Result<(T, Settled)> {
    let mut file = ConfigFile::open_at(ctx.config)?;
    let value = change(&mut file)?;
    file.save()?;
    let cfg = file.config()?;
    let done = then(&cfg);
    let settled = settle(&cfg, ctx.exe);
    done?;
    Ok((value, settled))
}

/// The change an approved request asks for.
pub fn of_request(cfg: &Config, r: &crate::board::Request) -> Result<Intent> {
    use crate::team::Ask;
    Ok(match r.kind {
        Ask::Role => Intent::JoinRole {
            seat: r.seat.clone(),
            role: r.name.clone(),
        },
        Ask::Grant => Intent::Grant {
            entry: r.name.clone(),
            to: r.seat.clone(),
        },
        Ask::Rule => {
            let (action, to) = crate::team::parse_rule_ask(cfg, &r.name)?;
            Intent::AddRule {
                from: r.seat.clone(),
                to: to.label(),
                action,
            }
        }
        Ask::Sandbox => {
            let level = crate::sandbox::parse(&r.name)?;
            if let Some((cap, role)) = crate::sandbox::role_cap(cfg, &r.seat)
                && cap < level
            {
                bail!(UserError::new(format!(
                    "role '{role}' keeps seat '{}' at {}: change the role's sandbox instead",
                    r.seat,
                    cap.as_str()
                )));
            }
            Intent::Sandbox {
                seat: r.seat.clone(),
                level: Some(level),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: &str = "# mine\n[[seat]]\nname = \"w\"\naliases = [\"work\"]\nconfig_dir = \"~/.cw\"\n\
        [[seat]]\nname = \"p\"\nconfig_dir = \"~/.cp\"\n\
        [role.dev]\nseats = [\"w\"]\n\
        [vault.TOKEN]\ngrant = [\"dev\"]\n";

    fn file() -> (tempfile::TempDir, ConfigFile) {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("config.toml");
        std::fs::write(&p, CFG).unwrap();
        let f = ConfigFile::open_at(&p).unwrap();
        (t, f)
    }

    fn grant(f: &ConfigFile) -> Vec<String> {
        f.config().unwrap().vault["TOKEN"].grant.clone()
    }

    #[test]
    fn grants_are_kept_once_and_taken_back() {
        let (_t, mut f) = file();
        let g = |to: &str| Intent::Grant {
            entry: "TOKEN".into(),
            to: to.into(),
        };
        assert_eq!(edit(&mut f, &g("p")).unwrap(), "grant TOKEN to p");
        assert!(edit(&mut f, &g("p")).is_err(), "not twice");
        assert_eq!(grant(&f), ["dev", "p"]);
        edit(
            &mut f,
            &Intent::Revoke {
                entry: "TOKEN".into(),
                from: "dev".into(),
            },
        )
        .unwrap();
        assert_eq!(grant(&f), ["p"]);
        edit(
            &mut f,
            &Intent::Grants {
                entry: "TOKEN".into(),
                to: vec!["*".into(), "*".into()],
            },
        )
        .unwrap();
        assert_eq!(grant(&f), ["*"]);
        assert!(
            edit(
                &mut f,
                &Intent::Grant {
                    entry: "NOPE".into(),
                    to: "p".into()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn an_invalid_result_changes_nothing() {
        let (_t, mut f) = file();
        let before = f.config().unwrap();
        let bad = Intent::Grant {
            entry: "TOKEN".into(),
            to: "nobody-here".into(),
        };
        assert!(edit(&mut f, &bad).is_err());
        assert_eq!(f.config().unwrap().vault, before.vault);
    }

    #[test]
    fn roles_folders_sandboxes_and_seats() {
        let (_t, mut f) = file();
        edit(
            &mut f,
            &Intent::JoinRole {
                seat: "p".into(),
                role: "dev".into(),
            },
        )
        .unwrap();
        assert!(
            edit(
                &mut f,
                &Intent::JoinRole {
                    seat: "work".into(),
                    role: "dev".into()
                }
            )
            .is_err(),
            "an alias is the same seat"
        );
        edit(
            &mut f,
            &Intent::LeaveRole {
                seat: "work".into(),
                role: "dev".into(),
            },
        )
        .unwrap();
        assert_eq!(f.config().unwrap().roles["dev"].seats, ["p"]);

        let dir = crate::paths::home().join("some/where");
        edit(
            &mut f,
            &Intent::Link {
                folder: dir.clone(),
                owner: "work".into(),
            },
        )
        .unwrap();
        let cfg = f.config().unwrap();
        assert_eq!(
            cfg.folders_of("w"),
            vec![dir.clone()],
            "the alias is written as the seat"
        );
        edit(
            &mut f,
            &Intent::Unlink {
                folder: dir.clone(),
            },
        )
        .unwrap();
        assert!(edit(&mut f, &Intent::Unlink { folder: dir }).is_err());

        edit(
            &mut f,
            &Intent::Sandbox {
                seat: "p".into(),
                level: Some(Level::Read),
            },
        )
        .unwrap();
        assert_eq!(f.config().unwrap().seats[1].sandbox, Some(Level::Read));
        edit(
            &mut f,
            &Intent::Sandbox {
                seat: "p".into(),
                level: None,
            },
        )
        .unwrap();
        assert_eq!(f.config().unwrap().seats[1].sandbox, None);

        edit(
            &mut f,
            &Intent::SeatOn {
                seat: "p".into(),
                on: false,
            },
        )
        .unwrap();
        assert!(!f.config().unwrap().seats[1].enabled);
        assert!(f.config().is_ok());
    }

    #[test]
    fn what_acts_now_isnt_staged() {
        let (_t, mut f) = file();
        let pause = Intent::Pause {
            seat: "w".into(),
            paused: true,
        };
        assert_eq!(pause.effect(), Effect::Now);
        assert!(edit(&mut f, &pause).is_err());
        let secret = Intent::Secret {
            entry: "TOKEN".into(),
            seat: None,
            value: Some(Secret("hunter2".into())),
        };
        assert!(!format!("{secret:?}").contains("hunter2"), "never printed");
        assert_eq!(secret.describe(), "set the shared value of TOKEN");
    }
}
