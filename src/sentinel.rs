//! The sentinel: fixed, explainable checks for settings that cost more than they need to. It only reports; it never
//! changes anything. The same files give the same findings, each with its rule, its scope (a seat, or one project),
//! the evidence and the change that would fix it. Rules can be silenced (`sentinel.ignore`).
//!
//! It runs when a seat starts (at most once per `sentinel.interval` for each seat and project, when
//! `sentinel.enabled`), on demand with
//! `seat sentinel`, and on a schedule if you install one (`seat sentinel install`: launchd, systemd or Task Scheduler).

use crate::config::{Agent, Apply, Config, Seat, parse_interval};
use crate::errln;
use crate::folders::{self, key_string};
use crate::plan::Plan;
use crate::quote;
use crate::{paths, preset};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Instruction files over this many characters are flagged (they are loaded into every session).
pub const INSTRUCTIONS_LIMIT: usize = 40_000;
/// Allow lists longer than this are flagged.
pub const ALLOW_LIMIT: usize = 40;
/// How many of a project's newest sessions are read to see which MCP servers are used.
const RECENT_SESSIONS: usize = 20;
/// MCP servers are only judged unused after at least this many sessions.
const MIN_SESSIONS: usize = 3;

pub const RULES: [(&str, &str); 7] = [
    (
        "plan-fit",
        "a seat's settings or a group's preset uses Opus on a plan with small limits",
    ),
    (
        "instructions-size",
        "CLAUDE.md files large enough to cost context on every turn",
    ),
    (
        "mcp-unused",
        "project MCP servers no recent session used (each one adds tools to every prompt)",
    ),
    (
        "allow-list",
        "permission allow lists that are long or repeat rules",
    ),
    (
        "preset-drift",
        "project settings that differ from the folder group's preset",
    ),
    (
        "skill-listing-budget",
        "Skill descriptions that likely don't fit the Skill listing's share of the context, a share set unusually \
         high, or a skillListingBudgetFraction that isn't valid",
    ),
    (
        "unreadable",
        "a settings file, .mcp.json or the plugin list that a check reads but can't be parsed (the checks that read \
         it are skipped)",
    ),
];

/// What the sentinel says about a Skill listing budget: an invalid value, a costly one, or a listing that likely
/// doesn't fit. `set_in` names where the value is written; `raise` is the command that would change it.
fn skill_budget(
    budget: &crate::listing::Budget,
    check_value: bool,
    set_in: &str,
    skills: Option<&[crate::listing::Skill]>,
    desc_cap: Option<usize>,
    scope: Scope,
    raise: &dyn Fn(f64) -> String,
) -> Vec<Finding> {
    use crate::listing::{Budget, HIGH, KEY};
    let mut out = Vec::new();
    match budget {
        _ if !check_value => {}
        Budget::Invalid(v) => out.push(Finding {
            rule: "skill-listing-budget",
            scope: scope.clone(),
            message: format!(
                "{set_in} sets {KEY} = {v}, which is not a number greater than 0 and at most 1; Claude Code falls back \
                 to its default"
            ),
            fix: format!("set a valid share, e.g. {}, or remove the key", raise(0.02)),
        }),
        Budget::Set(n) if *n > HIGH => out.push(Finding {
            rule: "skill-listing-budget",
            scope: scope.clone(),
            message: format!(
                "{set_in} sets {KEY} = {n}: this reserves {}% of the context for Skill metadata and may reduce the space \
                 available for conversation and code",
                (n * 1000.0).round() / 10.0
            ),
            fix: format!(
                "lower it to 0.02 or 0.03 ({}), or keep it if your Skills need the room",
                raise(0.03)
            ),
        }),
        _ => {}
    }
    if let Some(skills) = skills {
        let fit = crate::listing::fit(skills, budget.fraction(), desc_cap);
        if fit.over() {
            let more = match fit.enough() {
                Some(f) => format!(
                    "Skill descriptions are being truncated. Consider {}",
                    raise(f)
                ),
                None => "Even 5% would not hold them all; turn off the Skills you don't use".into(),
            };
            out.push(Finding {
                rule: "skill-listing-budget",
                scope,
                message: format!(
                    "{} Skills need about {} characters for their names and descriptions, against a listing budget of about {} \
                     at {KEY} = {}: Skill descriptions are likely being truncated, so Claude picks those Skills less often by itself",
                    fit.skills,
                    fit.needed,
                    fit.budget,
                    budget.fraction()
                ),
                fix: format!("{more}, or disable unused Skills with /skills"),
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Seat(String),
    Project(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    pub scope: Scope,
    pub message: String,
    pub fix: String,
}

impl Finding {
    /// What `seat sentinel ignore` takes to silence this one: `rule@<folder>` or `rule@<seat>`.
    pub fn ignore_key(&self) -> String {
        match &self.scope {
            Scope::Seat(s) => format!("{}@{s}", self.rule),
            Scope::Project(p) => format!("{}@{}", self.rule, paths::contract(p)),
        }
    }

    pub fn line(&self) -> String {
        format!(
            "[{}] {}: {}\n    → {}",
            self.rule,
            self.scope.name(),
            self.message,
            self.fix
        )
    }
}

impl Scope {
    /// How a finding names it.
    fn name(&self) -> String {
        match self {
            Scope::Seat(s) => format!("seat {s}"),
            Scope::Project(p) => paths::contract(p),
        }
    }
}

/// A file a check reads that can't be read or parsed: named, and the checks that read it are skipped. Judging it as
/// empty would only guess (a preset drifted, servers already turned off unused).
fn unreadable(scope: Scope, e: &anyhow::Error) -> Finding {
    Finding {
        rule: "unreadable",
        scope,
        message: format!("{e:#}"),
        fix: "the checks that read it are skipped until it can be read".into(),
    }
}

/// Opus as the main model (not `opusplan`, which only plans with it).
fn heavy(settings: &Value) -> bool {
    settings["model"]
        .as_str()
        .is_some_and(|m| m.contains("opus") && m != "opusplan")
}

fn small_plan(seat: &Seat) -> Option<Plan> {
    let plan = crate::claude::read_account(seat)
        .as_ref()
        .and_then(Plan::of)?;
    matches!(plan, Plan::Pro | Plan::TeamStandard).then_some(plan)
}

/// Seat-wide checks.
pub fn check_seat(cfg: &Config, seat: &Seat) -> Vec<Finding> {
    let mut out = Vec::new();
    if seat.agent != Agent::Claude {
        return out;
    }
    let n = &seat.name;
    let path = crate::settings::file(seat);
    // Unreadable: `seat doctor` names it; judging an empty file instead would only guess.
    let Ok(user) = crate::settings::read(&path) else {
        return out;
    };
    let shown = paths::contract(&path);
    if let Some(plan) = small_plan(seat) {
        if heavy(&user) {
            out.push(Finding {
                rule: "plan-fit",
                scope: Scope::Seat(n.clone()),
                message: format!(
                    "settings.json makes {} the main model on a {} plan, which uses the limits up fastest",
                    user["model"].as_str().unwrap_or_default(),
                    plan.label()
                ),
                fix: format!("seat profile {n} light (or balanced)"),
            });
        }
        for g in cfg.groups.iter().filter(|g| g.enabled) {
            let owned = g.paths.iter().any(|p| {
                crate::folders::owner_of(
                    cfg,
                    &crate::folders::normalize(&paths::expand(p), &paths::home()),
                ) == Some(crate::config::Owner::Seat(&seat.name))
            });
            if let Some(p) = preset::get(cfg, &g.preset).filter(|p| p.enabled)
                && owned
                && heavy(&preset::settings(cfg, &p))
            {
                out.push(Finding {
                    rule: "plan-fit",
                    scope: Scope::Seat(n.clone()),
                    message: format!(
                        "group '{}' uses preset '{}' (Opus) in this seat's folders on a {} plan",
                        g.name,
                        p.name,
                        plan.label()
                    ),
                    fix: format!("give group '{}' a lighter preset (explore, quick)", g.name),
                });
            }
        }
    }
    out.extend(allow_list(&user, Scope::Seat(n.clone()), &shown));
    let skills = match crate::listing::skills(&seat.config_dir(), None) {
        Ok(s) => Some(s),
        Err(e) => {
            out.push(unreadable(Scope::Seat(n.clone()), &e));
            None
        }
    };
    out.extend(skill_budget(
        &crate::listing::Budget::of(&user),
        true,
        &shown,
        skills.as_deref(),
        crate::listing::desc_cap(&user),
        Scope::Seat(n.clone()),
        &|f| match crate::plan::skill_profile(f) {
            Some(p) => format!(
                "{} = {f} in {} (or `seat run --with {p} {n}` for one session)",
                crate::listing::KEY,
                shown
            ),
            None => format!("{} = {f} in {}", crate::listing::KEY, shown),
        },
    ));
    out
}

/// A Bash permission rule for one exact command, an answer given once. A `*` anywhere makes the rule a pattern
/// (`Bash(cargo test:*)`, `Bash(ls*)`, `Bash(git * main)`), also one meant as a file glob: dropping a rule someone
/// wrote costs more than keeping one that piled up.
pub fn exact_bash(rule: &str) -> bool {
    let Some(inner) = rule.strip_prefix("Bash(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    !inner.contains('*')
}

fn allow_list(settings: &Value, scope: Scope, file: &str) -> Vec<Finding> {
    let Some(allow) = settings["permissions"]["allow"].as_array() else {
        return vec![];
    };
    let mut seen = std::collections::HashSet::new();
    let dups = allow.iter().filter(|r| !seen.insert(r.to_string())).count();
    let mut out = Vec::new();
    if dups > 0 {
        out.push(Finding {
            rule: "allow-list",
            scope: scope.clone(),
            message: format!("{file} repeats {dups} permission rule(s)"),
            fix: "remove the repeated entries from permissions.allow".into(),
        });
    }
    if allow.len() > ALLOW_LIMIT {
        let exact = allow
            .iter()
            .filter_map(Value::as_str)
            .filter(|r| exact_bash(r))
            .count();
        out.push(Finding {
            rule: "allow-list",
            scope,
            message: format!(
                "{file} allows {} rules ({exact} exact Bash commands), usually one-off answers that piled up",
                allow.len()
            ),
            fix: "replace the exact commands with a few prefix rules, e.g. Bash(cargo test:*)".into(),
        });
    }
    out
}

/// How Claude Code names a project's session folder: every character other than a letter or digit becomes '-'.
pub fn sessions_dir(seat: &Seat, project: &Path) -> PathBuf {
    let name: String = project
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    seat.config_dir().join("projects").join(name)
}

/// The text of a project's newest sessions (bounded).
fn recent_sessions(seat: &Seat, project: &Path) -> Vec<String> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> =
        std::fs::read_dir(sessions_dir(seat, project))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    files
        .into_iter()
        .take(RECENT_SESSIONS)
        .filter_map(|(_, p)| {
            use std::io::Read;
            let mut s = String::new();
            std::fs::File::open(p)
                .ok()?
                .take(8 << 20)
                .read_to_string(&mut s)
                .ok()?;
            Some(s)
        })
        .collect()
}

/// The Skill listing in one project: its value where something other than the seat's settings.json sets it (that
/// one is checked per seat), and the fit when the project brings Skills of its own or changes the value.
fn project_skill_budget(
    cfg: &Config,
    seat: &Seat,
    root: &Path,
    r: &preset::Resolved,
) -> Vec<Finding> {
    use crate::listing::{Budget, KEY};
    // Can't be read: `unreadable` names the file, and the fit is left unjudged here.
    let Ok((_, layers)) = preset::layers(cfg, seat, root, &[]) else {
        return vec![];
    };
    let eff = preset::effective(&layers);
    let get = |k: &str| eff.iter().find(|(key, _, _)| key == k);
    let (budget, from) = match get(KEY) {
        Some((_, v, layer)) => (
            Budget::of(&serde_json::json!({ KEY: v })),
            Some(layer.clone()),
        ),
        None => (Budget::Default, None),
    };
    let desc_cap = get("skillListingMaxDescChars")
        .and_then(|(_, v, _)| v.as_u64())
        .map(|n| n as usize);
    let own_skills =
        std::fs::read_dir(root.join(".claude/skills")).is_ok_and(|mut d| d.next().is_some());
    let by_project = from.as_deref().is_some_and(|l| l != "user");
    if !own_skills && !by_project {
        return vec![];
    }
    // Can't be read: `check_seat` or `check_project` names the file, and the fit is left unjudged here.
    let skills = crate::listing::skills(&seat.config_dir(), Some(root)).ok();
    let set_in = match &from {
        Some(l) => format!("the {l} layer"),
        None => "nothing".into(),
    };
    let name = seat.name.clone();
    let raise = |f: f64| match &r.preset {
        Some(p) => format!("`seat preset set {p} {KEY} {f}`"),
        None => match crate::plan::skill_profile(f) {
            Some(p) => format!(
                "`seat run --with {p} {name}`, or {KEY} = {f} in .claude/settings.local.json"
            ),
            None => format!("{KEY} = {f} in .claude/settings.local.json"),
        },
    };
    // A value from the seat's settings.json is checked per seat; here only how the project's listing fits it.
    skill_budget(
        &budget,
        by_project,
        &set_in,
        skills.as_deref(),
        desc_cap,
        Scope::Project(root.to_path_buf()),
        &raise,
    )
}

/// Checks for one project, as used by `seat`.
pub fn check_project(cfg: &Config, seat: &Seat, root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    if seat.agent != Agent::Claude {
        return out;
    }
    let scope = || Scope::Project(root.to_path_buf());

    let size: usize = ["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(root.join(f)).ok())
        .map(|t| t.chars().count())
        .sum();
    if size > INSTRUCTIONS_LIMIT {
        out.push(Finding {
            rule: "instructions-size",
            scope: scope(),
            message: format!(
                "CLAUDE.md files hold {size} characters, loaded into every session here (limit {INSTRUCTIONS_LIMIT})"
            ),
            fix: "move reference material into docs/ or a skill, and keep CLAUDE.md to what every task needs".into(),
        });
    }

    let read =
        |f: &str| crate::store::read_json::<Value>(&root.join(f)).map(Option::unwrap_or_default);
    let local = read(".claude/settings.local.json");
    let shared = read(".claude/settings.json");
    let mcp = read(".mcp.json");
    for e in [&local, &shared, &mcp]
        .into_iter()
        .filter_map(|r| r.as_ref().err())
    {
        out.push(unreadable(scope(), e));
    }
    if let (Ok(local), Ok(mcp)) = (&local, &mcp)
        && let Some(servers) = mcp["mcpServers"]
            .as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>())
    {
        let disabled: Vec<&str> = local["disabledMcpjsonServers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let sessions = recent_sessions(seat, root);
        if sessions.len() >= MIN_SESSIONS {
            let unused: Vec<&String> = servers
                .iter()
                .filter(|s| !disabled.contains(&s.as_str()))
                .filter(|s| {
                    let mark = format!("mcp__{s}__");
                    !sessions.iter().any(|t| t.contains(&mark))
                })
                .collect();
            if !unused.is_empty() {
                let names: Vec<&str> = unused.iter().map(|s| s.as_str()).collect();
                out.push(Finding {
                    rule: "mcp-unused",
                    scope: scope(),
                    message: format!(
                        "MCP server(s) {} were not used in the newest {} sessions still on disk for seat '{}'",
                        names.join(", "),
                        sessions.len(),
                        seat.name
                    ),
                    fix: format!(
                        "add {:?} to disabledMcpjsonServers in .claude/settings.local.json",
                        names
                    ),
                });
            }
        }
    }

    let (Ok(local), Ok(shared)) = (local, shared) else {
        return out;
    };
    out.extend(allow_list(&local, scope(), ".claude/settings.local.json"));

    let r = preset::resolve(cfg, seat, root);
    out.extend(project_skill_budget(cfg, seat, root, &r));
    if let Some(name) = &r.preset {
        match r.apply {
            Apply::Project if !preset::contained(&local, &r.settings) => out.push(Finding {
                rule: "preset-drift",
                scope: scope(),
                message: format!(
                    "settings.local.json no longer matches preset '{name}' of group '{}'",
                    r.group.as_deref().unwrap_or_default()
                ),
                fix: format!(
                    "the next `seat run {}` here writes it back; or change the group's preset",
                    seat.name
                ),
            }),
            Apply::Session => {
                let mut on_disk = shared.clone();
                crate::settings::merge(&mut on_disk, &local);
                let differ: Vec<String> = preset::effective(&[preset::Layer {
                    name: String::new(),
                    path: None,
                    settings: r.settings.clone(),
                }])
                .into_iter()
                .filter(|(k, v, _)| {
                    let disk = k.split('.').fold(&on_disk, |v, part| &v[part]);
                    !disk.is_null() && disk != v
                })
                .map(|(k, _, _)| k)
                .collect();
                if !differ.is_empty() {
                    out.push(Finding {
                        rule: "preset-drift",
                        scope: scope(),
                        message: format!(
                            "the project's own settings set {} differently from preset '{name}': a plain `claude` here runs another way than `seat run`",
                            differ.join(", ")
                        ),
                        fix: format!(
                            "remove them from the project's settings, or set apply = \"project\" on group '{}'",
                            r.group.as_deref().unwrap_or_default()
                        ),
                    });
                }
            }
            Apply::Project => {}
        }
    }
    out
}

/// Projects a seat works in: its git repos, and its groups' projects.
pub fn projects(cfg: &Config, seat: &Seat) -> Vec<PathBuf> {
    let mut out = crate::home::repos(cfg, seat);
    if let Some(h) = seat.home()
        && h.is_dir()
    {
        out.push(h);
    }
    out.sort();
    out.dedup();
    out
}

fn ignored(cfg: &Config, f: &Finding) -> bool {
    cfg.sentinel.ignore.iter().any(|i| match i.split_once('@') {
        None => i == f.rule,
        Some((rule, path)) => {
            rule == f.rule
                && match &f.scope {
                    Scope::Project(p) => key_string(&paths::expand(path)) == key_string(p),
                    Scope::Seat(s) => s == path,
                }
        }
    })
}

fn transcripts(folder: &Path) -> impl Iterator<Item = (std::time::SystemTime, PathBuf)> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
}

/// The newest session `seat` has in project `dir` or in a folder below it, if any.
fn last_session(seat: &Seat, dir: &Path) -> Option<std::time::SystemTime> {
    let own = sessions_dir(seat, dir);
    let newest = transcripts(&own).map(|(t, _)| t).max();
    let (Some(projects), Some(name)) = (own.parent(), own.file_name()) else {
        return newest;
    };
    let prefix = format!("{}-", name.to_string_lossy());
    let root = project_key(dir);
    // `proj-old` beside `proj` is named like a folder below it: only the folder a transcript names tells them apart.
    let is_below = |transcript: &Path| {
        transcript
            .canonicalize()
            .ok()
            .and_then(|t| crate::session::started_in(&t))
            .is_some_and(|cwd| project_key(&cwd).starts_with(&root))
    };
    let below = std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| {
            let mut files: Vec<_> = transcripts(&e.path()).collect();
            files.sort_by(|a, b| b.cmp(a));
            // Bounded: one folder's sessions share a working folder, bar names that happen to collide.
            files
                .into_iter()
                .take(RECENT_SESSIONS)
                .find(|(_, f)| is_below(f))
                .map(|(t, _)| t)
        })
        .max();
    newest.max(below)
}

fn project_key(dir: &Path) -> Vec<String> {
    folders::key(&folders::normalize(dir, &paths::home()))
}

/// Every folder a Claude Code seat's prompt history names, with the newest time. It reaches further back than the
/// transcripts, which Claude Code deletes (`cleanupPeriodDays`).
fn prompts(cfg: &Config) -> Vec<(Vec<String>, SystemTime)> {
    cfg.seats
        .iter()
        .filter(|s| s.agent == Agent::Claude)
        .flat_map(|s| crate::session::prompted(&s.config_dir()))
        .map(|(dir, at)| (project_key(&dir), at))
        .collect()
}

/// Whether nothing on record puts a seat in project `dir`, or a folder below it, within `sentinel.idle_days`: no
/// transcript and no entry in a prompt history (`prompts`). A project with neither counts as idle.
fn idle(cfg: &Config, prompts: &[(Vec<String>, SystemTime)], dir: &Path) -> bool {
    let days = cfg.sentinel.idle_days;
    if days == 0 {
        return false;
    }
    let root = project_key(dir);
    let typed = prompts
        .iter()
        .filter(|(p, _)| p.starts_with(&root))
        .map(|(_, at)| *at);
    let newest = cfg
        .seats
        .iter()
        .filter_map(|s| last_session(s, dir))
        .chain(typed)
        .max();
    newest.is_none_or(|t| {
        t.elapsed()
            .is_ok_and(|age| age.as_secs() > u64::from(days) * 86_400)
    })
}

/// What a full run found, and the projects it left out as idle.
#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub idle: Vec<PathBuf>,
}

/// `seat sentinel`: every check for the enabled seats (`only`: just these seats), now; the report is kept for
/// `seat tui`.
pub fn run(cfg: &Config, only: &[&Seat]) -> Report {
    let mut out = Vec::new();
    let mut idle_projects = Vec::new();
    let prompts = prompts(cfg);
    for seat in cfg.seats.iter().filter(|s| cfg.is_enabled(s)) {
        if !only.is_empty() && !only.iter().any(|o| o.name == seat.name) {
            continue;
        }
        out.extend(check_seat(cfg, seat));
        // Only Claude Code seats have project checks, so no other seat's project is left out either.
        if seat.agent != Agent::Claude {
            continue;
        }
        for p in projects(cfg, seat) {
            if idle(cfg, &prompts, &p) {
                idle_projects.push(p);
                continue;
            }
            out.extend(check_project(cfg, seat, &p));
        }
    }
    out.retain(|f| !ignored(cfg, f));
    out.dedup();
    idle_projects.sort();
    idle_projects.dedup();
    if only.is_empty() {
        save_report(&out);
    } else {
        let checked: Vec<Scope> = only
            .iter()
            .filter(|s| cfg.is_enabled(s))
            .flat_map(|s| scopes(s, &projects(cfg, s)))
            .collect();
        merge_report(&checked, &out);
    }
    Report {
        findings: out,
        idle: idle_projects,
    }
}

/// One seat in one folder: what a start checks.
pub fn check_here(cfg: &Config, seat: &Seat, dir: &Path) -> Vec<Finding> {
    let mut out = check_seat(cfg, seat);
    out.extend(check_project(cfg, seat, &preset::project_root(dir)));
    out.retain(|f| !ignored(cfg, f));
    out
}

fn dir() -> PathBuf {
    paths::data_dir().join("sentinel")
}

/// The last report, for `seat tui`.
pub fn last_report() -> Option<String> {
    std::fs::read_to_string(dir().join("report.txt")).ok()
}

#[derive(Debug, serde::Serialize)]
pub struct Counted {
    pub findings: usize,
    pub at: u64,
}

/// How many suggestions the saved report holds, and when it was written: all, or those about `seat` itself.
pub fn counted(seat: Option<&str>) -> Option<Counted> {
    let at = std::fs::metadata(dir().join("report.txt"))
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let mine = seat.map(|s| format!("] seat {s}: "));
    let findings = last_report()?
        .lines()
        .filter(|l| l.starts_with('['))
        .filter(|l| mine.as_ref().is_none_or(|m| l.contains(m)))
        .count();
    Some(Counted { findings, at })
}

fn report_file() -> PathBuf {
    dir().join("report.txt")
}

fn lines(findings: &[Finding]) -> String {
    findings.iter().map(|f| f.line() + "\n").collect()
}

/// Whether a text is a report as [`lines`] makes it: each finding has a line of its own, and then what to do.
pub fn is_report(text: &str) -> bool {
    let mut lines = text.lines();
    let rule = lines
        .next()
        .map(|l| l.strip_prefix('[').and_then(|l| l.split_once("] ")));
    match rule {
        None => true,
        Some(None) => false,
        Some(Some((rule, _))) => {
            rule.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && lines.next().is_some_and(|l| l.starts_with("    → "))
        }
    }
}

/// A run of every seat: its findings are the whole report.
fn save_report(findings: &[Finding]) {
    let Ok(_lock) = crate::store::lock(&report_file()) else {
        return;
    };
    let _ = crate::store::write(&report_file(), lines(findings));
}

/// What a check of `seat` in `projects` covers. Only Claude Code seats have checks, so a check of another covers
/// nothing.
fn scopes(seat: &Seat, projects: &[PathBuf]) -> Vec<Scope> {
    if seat.agent != Agent::Claude {
        return Vec::new();
    }
    let mut out = vec![Scope::Seat(seat.name.clone())];
    out.extend(projects.iter().cloned().map(Scope::Project));
    out
}

/// A run of part of it: replaces what the report says about `checked` and keeps the rest. The report keeps the age of
/// its oldest part, so it never looks newer than what it holds.
fn merge_report(checked: &[Scope], findings: &[Finding]) {
    if checked.is_empty() {
        return;
    }
    let file = report_file();
    let Ok(_lock) = crate::store::lock(&file) else {
        return;
    };
    let since = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
    let heads: Vec<String> = checked.iter().map(|s| format!("{}: ", s.name())).collect();
    let mut keep = false;
    let mut text = String::new();
    // A finding is a line that starts with its rule, and the lines up to the next one.
    for line in last_report().unwrap_or_default().lines() {
        if let Some((_, about)) = line.strip_prefix('[').and_then(|l| l.split_once("] ")) {
            keep = !heads.iter().any(|h| about.starts_with(h.as_str()));
        }
        if keep {
            text.push_str(line);
            text.push('\n');
        }
    }
    let kept = !text.is_empty();
    text.push_str(&lines(findings));
    if crate::store::write(&file, text).is_ok()
        && kept
        && let Some(since) = since
    {
        let _ = std::fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|f| f.set_modified(since));
    }
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// When each seat was last checked in each project, by [`stamp_key`]. Losing it only checks again, so a damaged file
/// reads as empty.
fn stamps_file() -> PathBuf {
    dir().join("checked.json")
}

fn stamps() -> BTreeMap<String, u64> {
    std::fs::read(stamps_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn stamp_key(seat: &Seat, root: &Path) -> String {
    format!("{}@{}", seat.name, key_string(root))
}

/// Whether a check stamped `last` still counts. A stamp ahead of the clock (it was set back) doesn't.
fn fresh(cfg: &Config, last: u64) -> bool {
    let every = parse_interval(&cfg.sentinel.interval).unwrap_or(86400);
    now().checked_sub(last).is_some_and(|age| age < every)
}

/// Records that a check ran, and drops the stamps that no longer count.
fn mark(cfg: &Config, key: String) {
    let file = stamps_file();
    let Ok(_lock) = crate::store::lock(&file) else {
        return;
    };
    let mut all = stamps();
    all.retain(|_, at| fresh(cfg, *at));
    all.insert(key, now());
    let _ = crate::store::write_json(&file, &all);
}

pub fn notify(findings: &[Finding]) {
    if findings.is_empty() {
        return;
    }
    let body = findings
        .iter()
        .take(3)
        .map(|f| format!("{}: {}", f.rule, f.message))
        .collect::<Vec<_>>()
        .join("\n");
    let _ = notify_rust::Notification::new()
        .summary(&format!("seatwise: {} suggestion(s)", findings.len()))
        .body(&body)
        .show();
}

/// On `seat run`: check this seat and project when enabled and not checked within the interval. Never fails the start.
pub fn on_start(cfg: &Config, seat: &Seat, cwd: &Path) {
    if !cfg.sentinel.enabled {
        return;
    }
    let root = preset::project_root(cwd);
    let key = stamp_key(seat, &root);
    if stamps().get(&key).is_some_and(|at| fresh(cfg, *at)) {
        return;
    }
    let findings = check_here(cfg, seat, cwd);
    merge_report(&scopes(seat, &[root]), &findings);
    // Stamped once the check has run: a start cut off before this is checked again.
    mark(cfg, key);
    if findings.is_empty() {
        return;
    }
    errln!("seat: sentinel: {} suggestion(s):", findings.len());
    for f in findings.iter().take(5) {
        errln!("  {}", f.line().replace('\n', "\n  "));
    }
    errln!(
        "  (all: `seat sentinel`; silence one with `seat sentinel ignore <rule>@<folder or seat>`)"
    );
    if cfg.sentinel.notify {
        notify(&findings);
    }
}

/// The `sentinel.ignore` entry for `entry` (`rule`, `rule@<folder>` or `rule@<seat>`), checked and spelled the way
/// the config keeps it: a folder as `~/...`, a relative one resolved against `cwd`, where it was typed.
pub fn ignore_entry(cfg: &Config, entry: &str, cwd: &Path) -> Result<String> {
    let (rule, at) = match entry.split_once('@') {
        Some((r, a)) => (r.trim(), Some(a.trim())),
        None => (entry.trim(), None),
    };
    if !RULES.iter().any(|(r, _)| *r == rule) {
        let names: Vec<&str> = RULES.iter().map(|(r, _)| *r).collect();
        anyhow::bail!(
            "no sentinel rule '{rule}'; the rules are: {}",
            names.join(", ")
        );
    }
    Ok(match at {
        None => rule.to_string(),
        Some("") => anyhow::bail!("'{entry}': name a folder or a seat after @"),
        Some(a) if cfg.seat(a).is_some() => {
            format!("{rule}@{}", cfg.seat(a).expect("checked").name)
        }
        Some(a) => format!("{rule}@{}", spelled(&paths::expand(a), cwd)),
    })
}

fn spelled(folder: &Path, cwd: &Path) -> String {
    if folder.is_absolute() {
        return paths::contract(folder);
    }
    // Stored as typed it would be read against the home folder, wherever `seat` runs next.
    let at = folders::normalize(folder, cwd);
    match at.strip_prefix(folders::normalize(&paths::home(), cwd)) {
        Ok(rest) => paths::contract(&paths::home().join(rest)),
        Err(_) => paths::contract(&at),
    }
}

/// Whether two `sentinel.ignore` entries name the same thing.
pub fn same_ignore(a: &str, b: &str) -> bool {
    let norm = |e: &str| match e.split_once('@') {
        Some((r, at)) => (r.to_string(), Some(key_string(&paths::expand(at)))),
        None => (e.to_string(), None),
    };
    norm(a) == norm(b)
}

// ---- scheduler ----------------------------------------------------------------------------------------------

const LABEL: &str = "io.github.seatwise.sentinel";
const TASK: &str = "seatwise-sentinel";
const TIMER: &str = "seatwise-sentinel.timer";
/// What the job runs `seat` with.
const RUNS: &str = "sentinel --notify --quiet";

/// What `seat sentinel install` writes and runs, so `--dry-run` can show it.
pub struct Schedule {
    pub files: Vec<(PathBuf, String)>,
    pub commands: Vec<Vec<String>>,
}

/// How the job's definition gives a variable, whole.
fn setting(k: &str, v: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("    <key>{}</key><string>{}</string>\n", xml(k), xml(v))
    } else {
        format!("Environment={}\n", quote::systemd(&format!("{k}={v}")))
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn schedule(cfg: &Config, exe: &Path) -> Result<Schedule> {
    let secs = parse_interval(&cfg.sentinel.interval).context("bad sentinel.interval")?;
    let exe_s = exe.display().to_string();
    if cfg!(windows) {
        let minutes = (secs / 60).max(1);
        let (sc, mo) = if minutes < 1440 {
            ("MINUTE", minutes)
        } else {
            ("DAILY", minutes / 1440)
        };
        return Ok(Schedule {
            files: vec![],
            commands: vec![vec![
                "schtasks".into(),
                "/Create".into(),
                "/F".into(),
                "/SC".into(),
                sc.into(),
                "/MO".into(),
                mo.to_string(),
                "/TN".into(),
                TASK.into(),
                "/TR".into(),
                format!("{} {RUNS}", quote::cmd(&exe_s)),
            ]],
        });
    }
    let env: String = paths::chosen().iter().map(|(k, v)| setting(k, v)).collect();
    let files = definitions(&exe_s, &secs.to_string(), &cfg.sentinel.interval, &env);
    if cfg!(target_os = "macos") {
        let domain = format!("gui/{}", uid());
        let plist = files[0].0.display().to_string();
        return Ok(Schedule {
            commands: vec![
                vec![
                    "launchctl".into(),
                    "bootout".into(),
                    domain.clone(),
                    plist.clone(),
                ],
                vec!["launchctl".into(), "bootstrap".into(), domain, plist],
            ],
            files,
        });
    }
    Ok(Schedule {
        files,
        commands: vec![
            vec!["systemctl".into(), "--user".into(), "daemon-reload".into()],
            vec![
                "systemctl".into(),
                "--user".into(),
                "enable".into(),
                "--now".into(),
                TIMER.into(),
            ],
        ],
    })
}

/// The files that define the job on macOS and Linux: for the program `exe`, every `secs` seconds (`every`, as the config
/// says it), with the settings `env`.
fn definitions(exe: &str, secs: &str, every: &str, env: &str) -> Vec<(PathBuf, String)> {
    let home = paths::home();
    if cfg!(target_os = "macos") {
        let plist = home
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"));
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n<dict>\n\
             \x20 <key>Label</key><string>{LABEL}</string>\n\
             \x20 <key>ProgramArguments</key>\n  <array><string>{}</string><string>sentinel</string><string>--notify</string><string>--quiet</string></array>\n\
             \x20 <key>StartInterval</key><integer>{secs}</integer>\n\
             \x20 <key>EnvironmentVariables</key>\n  <dict>\n{env}  </dict>\n\
             </dict>\n</plist>\n",
            xml(exe)
        );
        return vec![(plist, text)];
    }
    let dir = home.join(".config/systemd/user");
    vec![
        (
            dir.join("seatwise-sentinel.service"),
            format!(
                "[Unit]\nDescription=seatwise sentinel\n\n[Service]\nType=oneshot\n{env}ExecStart={} {RUNS}\n",
                quote::systemd_exec(exe)
            ),
        ),
        (
            dir.join(TIMER),
            format!(
                "[Unit]\nDescription=seatwise sentinel every {every}\n\n[Timer]\nOnBootSec=5min\nOnUnitActiveSec={secs}s\n\n[Install]\nWantedBy=timers.target\n",
            ),
        ),
    ]
}

/// Stands for what differs from one job to another.
const ANY: &str = "\u{1}";

/// What `line` has in the place of [`ANY`] in `form`; nothing when it reads otherwise.
fn filled<'a>(line: &'a str, form: &str) -> Option<&'a str> {
    match form.split_once(ANY) {
        Some((start, end)) => {
            let value = line.strip_prefix(start)?.strip_suffix(end)?;
            // One value: a second one on the line, such as a program that gets `seat` to run, ends the first.
            let bare = value.replace(r"\\", "").replace(r#"\""#, "");
            let ends = if cfg!(target_os = "macos") { '<' } else { '"' };
            (!bare.contains(ends)).then_some(value)
        }
        None => (line == form).then_some(""),
    }
}

/// Whether a definition reads as seatwise writes it (`form`, with [`ANY`] in it), for a `seat` anywhere, at any interval
/// and for any config.
fn is_ours(text: &str, form: &str) -> bool {
    let settings = [&paths::PLACES[..], &["SEATWISE_NO_KEYCHAIN"]].concat();
    let is_setting = |l: &str| {
        settings
            .iter()
            .any(|k| filled(l, setting(k, ANY).trim_end()).is_some())
    };
    let lines: Vec<&str> = text.lines().filter(|l| !is_setting(l)).collect();
    lines.len() == form.lines().count()
        && lines.iter().zip(form.lines()).all(|(l, f)| {
            filled(l, f).is_some_and(|v| {
                if f.contains("--notify") {
                    crate::claude::is_seatwise(v)
                } else {
                    !f.contains(ANY) || !v.is_empty()
                }
            })
        })
}

/// The reverse of `schedule`.
pub fn unschedule() -> Schedule {
    let home = paths::home();
    if cfg!(target_os = "macos") {
        let plist = home
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"));
        return Schedule {
            commands: vec![vec![
                "launchctl".into(),
                "bootout".into(),
                format!("gui/{}", uid()),
                plist.display().to_string(),
            ]],
            files: vec![(plist, String::new())],
        };
    }
    if cfg!(windows) {
        return Schedule {
            files: vec![],
            commands: vec![vec![
                "schtasks".into(),
                "/Delete".into(),
                "/F".into(),
                "/TN".into(),
                TASK.into(),
            ]],
        };
    }
    let dir = home.join(".config/systemd/user");
    Schedule {
        commands: vec![vec![
            "systemctl".into(),
            "--user".into(),
            "disable".into(),
            "--now".into(),
            TIMER.into(),
        ]],
        files: vec![
            (dir.join("seatwise-sentinel.service"), String::new()),
            (dir.join(TIMER), String::new()),
        ],
    }
}

/// The background job, as far as it can be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    None,
    Here,
    /// It isn't known to run for this config and data folder.
    Elsewhere,
    /// It has the sentinel's name and isn't as seatwise writes it.
    Foreign,
}

/// What to say of a [`Job::Foreign`].
pub fn foreign() -> String {
    let files: Vec<String> = unschedule()
        .files
        .iter()
        .filter(|(f, _)| f.exists() || paths::is_link(f))
        .map(|(f, _)| paths::contract(f))
        .collect();
    let what = match files.is_empty() {
        true => format!("the task {TASK}"),
        false => files.join(" and "),
    };
    format!(
        "a background job under the sentinel's name that isn't seatwise's as it writes it ({what}). If you don't need it, \
         stop and delete it yourself"
    )
}

/// Nothing of somebody else's under the job's name is replaced, stopped or removed.
pub fn refuse_foreign() -> Result<()> {
    anyhow::ensure!(job()? != Job::Foreign, "there is {}", foreign());
    Ok(())
}

pub fn job() -> Result<Job> {
    let here = paths::chosen();
    if cfg!(windows) {
        if !there()? {
            return Ok(Job::None);
        }
        let o = ask("schtasks", &["/Query", "/XML", "/TN", TASK])?;
        anyhow::ensure!(
            o.status.success() && !o.stdout.is_empty(),
            "whose the background job is isn't known: `schtasks /Query /XML` failed"
        );
        return Ok(task(&o.stdout, &here));
    }
    let mut text = String::new();
    for (file, form) in definitions(ANY, ANY, ANY, "") {
        // seatwise makes no link there, and where one leads, even to nothing, isn't its to write.
        if paths::is_link(&file) {
            return Ok(Job::Foreign);
        }
        let Some(have) = crate::store::read(&file)? else {
            continue;
        };
        let have = String::from_utf8_lossy(&have);
        if !is_ours(&have, &form) {
            return Ok(Job::Foreign);
        }
        text.push_str(&have);
    }
    if text.is_empty() {
        return Ok(Job::None);
    }
    // One value can start like another, so each is compared with all that belongs to it.
    let same = paths::PLACES
        .iter()
        .all(|k| match here.iter().find(|(h, _)| h == k) {
            None => !text.contains(k),
            Some((_, v)) => text.contains(&setting(k, v)) && text.matches(k).count() == 1,
        });
    Ok(if same { Job::Here } else { Job::Elsewhere })
}

/// The job by its definition on Windows. It can't say which config it runs for, so it runs for the usual one, whoever set
/// it up.
fn task(definition: &[u8], here: &[(&str, String)]) -> Job {
    // It calls itself UTF-16 and comes in the console's encoding: what is compared is ASCII in both.
    let bytes: Vec<u8> = definition.iter().copied().filter(|b| *b != 0).collect();
    let text = String::from_utf8_lossy(&bytes);
    let only = |tag: &str| {
        let (_, rest) = text.split_once(&format!("<{tag}>"))?;
        let (value, rest) = rest.split_once(&format!("</{tag}>"))?;
        (!rest.contains(&format!("<{tag}>"))).then(|| value.trim().replace("&quot;", "\""))
    };
    let runs_seat = only("Exec").is_some()
        && !text.contains("<ComHandler")
        && only("Command").is_some_and(|c| crate::claude::is_seatwise(c.trim_matches('"')))
        && only("Arguments").is_some_and(|a| a == RUNS);
    if !runs_seat {
        Job::Foreign
    } else if here.iter().any(|(k, _)| paths::PLACES.contains(k)) {
        Job::Elsewhere
    } else {
        Job::Here
    }
}

/// Whether the list of all tasks on Windows has the job. Only a list that came whole can say that it hasn't.
fn in_list(whole: bool, list: &[u8]) -> Result<bool> {
    let has = String::from_utf8_lossy(list).contains(&format!("\"\\{TASK}\""));
    anyhow::ensure!(
        has || whole && !list.is_empty(),
        "whether the job is there isn't known: `schtasks /Query` failed, or lists nothing"
    );
    Ok(has)
}

fn ask(program: &str, args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("whether the job is there isn't known: running {program}"))
}

/// Whether the system has the job, by asking it. An answer that says neither is an error.
fn there() -> Result<bool> {
    if cfg!(target_os = "macos") {
        let o = ask("launchctl", &["print", &format!("gui/{}/{LABEL}", uid())])?;
        return match o.status.code() {
            Some(0) => Ok(true),
            // No such job, and nobody is logged in for it to run for.
            Some(113 | 112) => Ok(false),
            _ => anyhow::bail!("whether the job is there isn't known: `launchctl print` failed"),
        };
    }
    if cfg!(windows) {
        if ask("schtasks", &["/Query", "/TN", TASK])?.status.success() {
            return Ok(true);
        }
        // That fails for any reason, and says which in the computer's language. The list of all tasks tells.
        let all = ask("schtasks", &["/Query", "/FO", "CSV", "/NH"])?;
        return in_list(all.status.success(), &all.stdout);
    }
    let show = ["--user", "show", "-p", "ActiveState", "-p", "UnitFileState"];
    let o = ask("systemctl", &[&show[..], &[TIMER]].concat())?;
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    let value = |k: &str| said.lines().find_map(|l| l.strip_prefix(k));
    match value("ActiveState=") {
        Some(active) if o.status.success() => Ok(!["inactive", "failed"].contains(&active)
            || value("UnitFileState=").is_some_and(|s| s.starts_with("enabled"))),
        _ => anyhow::bail!("whether the job is there isn't known: `systemctl --user show` failed"),
    }
}

fn uid() -> String {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "501".into())
}

fn command(argv: &[String]) -> Result<()> {
    let done = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|st| st.success());
    anyhow::ensure!(done, "`{}` failed", argv.join(" "));
    Ok(())
}

/// Write the files and run the commands, or run them and remove the files. The first command of an install (unloading
/// an old job) may fail; the rest may not. The files of a job that isn't seen to be gone stay: the system finds the job
/// to stop by them.
pub fn carry_out(s: &Schedule, install: bool) -> Result<()> {
    refuse_foreign()?;
    if install {
        for (path, text) in &s.files {
            std::fs::create_dir_all(path.parent().expect("has parent"))?;
            crate::store::write(path, text)?;
        }
        for (i, argv) in s.commands.iter().enumerate() {
            let ran = command(argv);
            if i > 0 || s.commands.len() == 1 {
                ran?;
            }
        }
        return Ok(());
    }
    let ran = s.commands.iter().try_for_each(|argv| command(argv));
    let gone = || {
        // It can take a moment to end.
        for _ in 0..20 {
            if !there()? {
                return Ok(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(false)
    };
    crate::launch::confirm(ran, gone, || {
        format!(
            "`{}` ended well, and the job is still there",
            s.commands[0].join(" ")
        )
    })
    .map_err(|e| {
        let files: Vec<String> = s
            .files
            .iter()
            .filter(|(f, _)| f.exists())
            .map(|(f, _)| paths::contract(f))
            .collect();
        match files.is_empty() {
            true => e,
            false => anyhow::anyhow!(
                "{e:#}. If you know that it doesn't run, delete {} yourself and do this again",
                files.join(" and ")
            ),
        }
    })?;
    for (path, _) in &s.files {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("removing {}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_whole_list_of_tasks_says_that_the_job_isnt_there() {
        let other = b"\"\\Other\",\"N/A\",\"Ready\"\r\n";
        let with =
            b"\"\\Other\",\"N/A\",\"Ready\"\r\n\"\\seatwise-sentinel\",\"N/A\",\"Ready\"\r\n";
        assert!(!in_list(true, other).unwrap());
        assert!(in_list(true, with).unwrap());
        assert!(in_list(false, with).unwrap());
        assert!(in_list(false, other).is_err());
        assert!(in_list(true, b"").is_err());
    }

    #[test]
    fn a_windows_task_is_seatwises_by_what_it_runs_and_the_usual_configs_by_where_the_setup_is() {
        let of = |command: &str, arguments: &str| {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task>\r\n  <Actions Context=\"Author\">\r\n    <Exec>\r\n      \
                 <Command>{command}</Command>\r\n      <Arguments>{arguments}</Arguments>\r\n    </Exec>\r\n  </Actions>\r\n</Task>"
            )
        };
        let ours = of(r#""C:\Program Files\x\seat.exe""#, RUNS);
        let no_keychain = [("SEATWISE_NO_KEYCHAIN", "1".to_string())];
        let config = [("SEATWISE_CONFIG", r"C:\c.toml".to_string())];
        assert_eq!(task(ours.as_bytes(), &[]), Job::Here);
        assert_eq!(task(ours.as_bytes(), &no_keychain), Job::Here);
        assert_eq!(task(ours.as_bytes(), &config), Job::Elsewhere);
        let wide: Vec<u8> = ours.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(task(&wide, &[]), Job::Here);
        let escaped = of(r"&quot;C:\x y\seat.exe&quot;", RUNS);
        assert_eq!(task(escaped.as_bytes(), &[]), Job::Here);

        let one = "<Exec>\r\n      <Command>";
        for theirs in [
            of(r"C:\mine\backup.exe", RUNS),
            of(r"C:\x\seat.exe", "sentinel --notify"),
            ours.replace(
                one,
                &format!("<Exec><Command>mine.exe</Command></Exec>{one}"),
            ),
            "no task".into(),
            String::new(),
        ] {
            assert_eq!(task(theirs.as_bytes(), &[]), Job::Foreign, "{theirs}");
            assert_eq!(task(theirs.as_bytes(), &config), Job::Foreign, "{theirs}");
        }
    }

    #[test]
    fn allow_list_flags_repeats_and_piles() {
        let mut allow: Vec<String> = (0..45).map(|i| format!("Bash(echo {i})")).collect();
        allow.push("Bash(echo 1)".into());
        let f = allow_list(
            &json!({ "permissions": { "allow": allow } }),
            Scope::Seat("w".into()),
            "x",
        );
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(
            f[1].message.contains("46 rules (46 exact"),
            "{}",
            f[1].message
        );
        assert!(allow_list(&json!({}), Scope::Seat("w".into()), "x").is_empty());
    }

    #[test]
    fn sessions_dir_follows_claude_code() {
        let seat = Seat {
            name: "w".into(),
            config_dir: "/c".into(),
            ..Seat::default()
        };
        assert_eq!(
            sessions_dir(&seat, Path::new("/Users/me/my.app")),
            Path::new("/c/projects/-Users-me-my-app")
        );
    }

    #[test]
    fn heavy_means_opus_as_the_main_model() {
        assert!(heavy(&json!({ "model": "opus" })));
        assert!(heavy(&json!({ "model": "claude-opus-4-1" })));
        assert!(!heavy(&json!({ "model": "opusplan" })));
        assert!(!heavy(&json!({})));
    }

    #[test]
    fn ignore_entries_are_checked_and_spelled_one_way() {
        let cwd = Path::new(".");
        let cfg = Config::parse("[[seat]]\nname = \"work\"\nconfig_dir = \"~/.w\"\n").unwrap();
        assert_eq!(ignore_entry(&cfg, "mcp-unused", cwd).unwrap(), "mcp-unused");
        assert_eq!(
            ignore_entry(&cfg, "plan-fit@work", cwd).unwrap(),
            "plan-fit@work"
        );
        let home = paths::home().join("code/old").display().to_string();
        assert_eq!(
            ignore_entry(&cfg, &format!("allow-list@{home}"), cwd).unwrap(),
            "allow-list@~/code/old"
        );
        assert!(ignore_entry(&cfg, "nope", cwd).is_err());
        assert!(ignore_entry(&cfg, "allow-list@", cwd).is_err());
        assert!(same_ignore(
            "allow-list@~/code/old",
            &format!("allow-list@{home}")
        ));
        assert!(!same_ignore(
            "allow-list@~/code/old",
            "allow-list@~/code/new"
        ));
        assert!(!same_ignore("allow-list", "allow-list@~/code/old"));
    }

    #[test]
    fn a_bash_rule_with_a_wildcard_is_not_exact() {
        for rule in [
            "Bash(ls*)",
            "Bash(npm run test*)",
            "Bash(git * main)",
            "Bash(* --version)",
            "Bash(grep -n x internal/model/*.go)",
        ] {
            assert!(!exact_bash(rule), "{rule}");
        }
        assert!(!exact_bash("Bash(cargo test:*)"));
        assert!(!exact_bash("Bash(go test *)"));
        assert!(!exact_bash("Bash(*)"));
        assert!(!exact_bash("Read(**)"));
        assert!(exact_bash("Bash(git status)"));
    }
}
