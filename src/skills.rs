//! The seatwise skillset: skills that let a session (in the desktop app or the CLI) set up the command line next to
//! it, open a terminal for the project, report the seat's status and usage, and work from the seat's home repo.
//!
//! Claude Code seats get them as the `seatwise` plugin, so they are invoked as `/seatwise:hybrid`, `/seatwise:terminal`,
//! `/seatwise:status` and `/seatwise:home`. The plugin lives in a small marketplace inside the seat's config folder
//! (`seatwise-plugins/`), is listed in the seat's settings.json (`extraKnownMarketplaces`, `enabledPlugins`) and
//! registered with Claude Code's own `claude plugin` commands. Claude Code reads it in place, so a reinstall takes
//! effect at the next session (or `/reload-plugins`). Codex has no plugins: its seats get loose `seat-<name>` skills.
//!
//! [`state`] says what a seat has; [`install`] brings it up to date, removing the loose skills of seatwise 0.3 and
//! earlier from Claude seats.

use crate::config::{Agent, Config, Seat};
use crate::paths;
use crate::quote;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The plugin, and so the namespace of its skills: `/seatwise:<skill>`.
pub const PLUGIN: &str = "seatwise";
/// The marketplace seatwise writes into each Claude seat.
pub const MARKETPLACE: &str = "seatwise";
/// Plugins earlier versions shipped the skills as (0.4.0: `b070nd`); [`install`] removes them.
const RETIRED: [&str; 1] = ["b070nd"];

pub const SKILLS: [(&str, &str); 5] = [
    ("hybrid", include_str!("../skills/hybrid/SKILL.md")),
    ("terminal", include_str!("../skills/terminal/SKILL.md")),
    ("status", include_str!("../skills/status/SKILL.md")),
    ("home", include_str!("../skills/home/SKILL.md")),
    ("handoff", include_str!("../skills/handoff/SKILL.md")),
];

/// `seatwise@seatwise`: how Claude Code names the installed plugin.
pub fn plugin_id() -> String {
    format!("{PLUGIN}@{MARKETPLACE}")
}

/// What a user types: `/seatwise:hybrid` on a Claude seat, `$seat-hybrid` on a Codex one.
pub fn invocation(agent: Agent, name: &str) -> String {
    match agent {
        Agent::Claude => format!("/{PLUGIN}:{name}"),
        Agent::Codex => format!("$seat-{name}"),
    }
}

/// The skill's name in its frontmatter: Claude Code prefixes the plugin, Codex has no namespace.
fn skill_name(agent: Agent, name: &str) -> String {
    match agent {
        Agent::Claude => name.to_owned(),
        Agent::Codex => format!("seat-{name}"),
    }
}

/// A skill as installed: its name and the path of this `seat` binary filled in.
pub fn render(agent: Agent, name: &str, text: &str, exe: &Path) -> String {
    let exe = exe.display().to_string();
    text.replace("{{name}}", &skill_name(agent, name))
        // The skills write it in double quotes; a path those don't protect gets other ones.
        .replace("\"{{seat}}\"", &quote::program(&exe))
        .replace("{{seat}}", &exe)
}

/// The folder that holds the skill folders.
pub fn target(seat: &Seat) -> PathBuf {
    match seat.agent {
        Agent::Claude => marketplace_dir(seat)
            .join("plugins")
            .join(PLUGIN)
            .join("skills"),
        // Codex has no per-account skills folder: the seat's home repo (`.agents/skills`), or else
        // `~/.agents/skills`, which every Codex seat shares.
        Agent::Codex => match seat.home() {
            Some(h) => h.join(".agents").join("skills"),
            None => paths::home().join(".agents").join("skills"),
        },
    }
}

fn marketplace_dir(seat: &Seat) -> PathBuf {
    seat.config_dir().join(PLUGINS_DIR)
}

const PLUGINS_DIR: &str = "seatwise-plugins";

fn marketplace_file(root: &Path) -> PathBuf {
    root.join(".claude-plugin").join("marketplace.json")
}

/// The marketplace as every version since 0.4.0 has written it.
fn marketplace() -> Value {
    json!({
        "name": MARKETPLACE,
        "owner": { "name": "seatwise" },
        "plugins": [{
            "name": PLUGIN,
            "source": format!("./plugins/{PLUGIN}"),
            "description": "seatwise: hybrid desktop + CLI work, terminals, seat status and home repos",
        }],
    })
}

/// Every file seatwise writes for a seat, with its content.
fn files(seat: &Seat, exe: &Path) -> Vec<(PathBuf, String)> {
    let skills = target(seat);
    let mut out: Vec<(PathBuf, String)> = SKILLS
        .iter()
        .map(|(name, text)| {
            (
                skills.join(skill_name(seat.agent, name)).join("SKILL.md"),
                render(seat.agent, name, text, exe),
            )
        })
        .collect();
    if seat.agent == Agent::Claude {
        let root = marketplace_dir(seat);
        let version = env!("CARGO_PKG_VERSION");
        let plugin = json!({
            "name": PLUGIN,
            "version": version,
            "description": "seatwise skills: /seatwise:hybrid, /seatwise:terminal, /seatwise:status, /seatwise:home",
            "homepage": "https://github.com/b070nd/seatwise",
            "license": "MIT",
        });
        out.push((marketplace_file(&root), pretty(&marketplace())));
        out.push((
            root.join("plugins")
                .join(PLUGIN)
                .join(".claude-plugin")
                .join("plugin.json"),
            pretty(&plugin),
        ));
    }
    out
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).expect("json") + "\n"
}

/// What a seat has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// Skills missing or different from this binary's (by name).
    pub outdated: Vec<String>,
    /// Claude: settings.json lists the marketplace and enables the plugin. Codex: always true.
    pub listed: bool,
    /// Claude: Claude Code has the plugin installed (`claude plugin install` ran). Codex: always true.
    pub registered: bool,
    /// Loose skills from seatwise 0.3 and earlier, still in a Claude seat's `skills/` folder.
    pub legacy: Vec<PathBuf>,
    /// Plugins of earlier versions still enabled, installed or on disk (by id).
    pub retired: Vec<String>,
    /// Why settings.json or Claude Code's plugin record can't be read: then whether the plugin is enabled or
    /// registered is unknown, not "no".
    pub unreadable: Option<String>,
    /// The person turned the plugin off in settings.json: it stays so until `seat skills install` is asked for.
    pub off: bool,
    /// Another marketplace has the name seatwise's would have: where that one leads. Then nothing is installed.
    pub taken: Option<String>,
}

impl State {
    pub fn current(&self) -> bool {
        self.unreadable.is_none()
            && self.taken.is_none()
            && self.outdated.is_empty()
            && self.listed
            && self.registered
            && self.legacy.is_empty()
            && self.retired.is_empty()
    }

    /// One line for `seat hybrid` and `seat doctor`.
    pub fn summary(&self) -> String {
        if let Some(at) = &self.taken {
            return format!("can't be installed: {}", taken_by(at));
        }
        if self.current() {
            return if self.off {
                "up to date, and turned off in settings.json".into()
            } else {
                "up to date".into()
            };
        }
        let mut parts = Vec::new();
        if let Some(why) = &self.unreadable {
            parts.push(format!("unknown: {why}"));
        }
        if !self.outdated.is_empty() {
            parts.push(format!("missing or outdated: {}", self.outdated.join(", ")));
        }
        if !self.listed {
            parts.push(format!("{} not enabled in settings.json", plugin_id()));
        }
        if self.listed && !self.registered {
            parts.push("plugin not registered with Claude Code yet".into());
        }
        if !self.retired.is_empty() {
            parts.push(format!("old plugin to remove: {}", self.retired.join(", ")));
        }
        if !self.legacy.is_empty() {
            parts.push(format!(
                "{} old loose skill(s) to remove",
                self.legacy.len()
            ));
        }
        parts.join("; ")
    }
}

/// Whether seatwise has put skills there, so that being behind is worth saying. Codex seats may share their skills
/// folder with other tools, so only a file of ours counts for them.
pub fn installed(seat: &Seat, exe: &Path, state: &State) -> bool {
    match seat.agent {
        Agent::Claude => {
            !state.legacy.is_empty()
                || !state.retired.is_empty()
                || state.listed
                || state.registered
                || target(seat).exists()
        }
        Agent::Codex => files(seat, exe).iter().any(|(path, _)| path.exists()),
    }
}

pub fn state(seat: &Seat, exe: &Path) -> State {
    let wanted = files(seat, exe);
    let skills = target(seat);
    let mut outdated: Vec<String> = Vec::new();
    for (path, text) in &wanted {
        if std::fs::read_to_string(path).ok().as_deref() == Some(text.as_str()) {
            continue;
        }
        let name = if path.starts_with(&skills) {
            path.parent()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            "plugin manifest".into()
        };
        if !outdated.contains(&name) {
            outdated.push(name);
        }
    }
    match seat.agent {
        Agent::Codex => State {
            outdated,
            listed: true,
            registered: true,
            legacy: Vec::new(),
            retired: Vec::new(),
            unreadable: None,
            off: false,
            taken: None,
        },
        Agent::Claude => {
            let mut unreadable = None;
            let mut known = |read: Result<Value>| {
                read.unwrap_or_else(|e| {
                    unreadable.get_or_insert(format!("{e:#}"));
                    Value::Null
                })
            };
            let settings = known(read_json(&seat.hooks_file()));
            let installed = known(installed_plugins(seat));
            let markets = known(read_json(&markets_file(seat)));
            let taken = taken(seat, &settings, &markets).unwrap_or_else(|e| {
                unreadable.get_or_insert(format!("{e:#}"));
                None
            });
            let off = taken.is_none() && off(&settings);
            // By their names alone these could be the other marketplace's.
            let ours = taken.is_none();
            State {
                outdated,
                listed: ours && (off || listed(&settings, seat)),
                registered: ours && (off || is_installed(&installed, &plugin_id())),
                legacy: legacy(seat),
                retired: retired(seat, &settings, &installed)
                    .into_iter()
                    .filter(|_| ours)
                    .map(|(id, _)| id)
                    .collect(),
                unreadable,
                off,
                taken,
            }
        }
    }
}

/// A JSON file of the agent's: `Null` only when it is missing; one that can't be read is an error that names it.
fn read_json(path: &Path) -> Result<Value> {
    Ok(crate::store::read_json(path)?.unwrap_or(Value::Null))
}

/// Where Claude Code records the plugins it has installed.
fn installed_file(seat: &Seat) -> PathBuf {
    seat.config_dir()
        .join("plugins")
        .join("installed_plugins.json")
}

/// Where Claude Code records the marketplaces it knows.
fn markets_file(seat: &Seat) -> PathBuf {
    seat.config_dir().join("plugins/known_marketplaces.json")
}

/// Where a marketplace of seatwise's name leads that isn't seatwise's, if the settings or Claude Code's own list have
/// one, or one lies where seatwise's would.
fn taken(seat: &Seat, settings: &Value, markets: &Value) -> Result<Option<String>> {
    for list in [&settings["extraKnownMarketplaces"], markets] {
        let entry = &list[MARKETPLACE];
        if entry.is_null() {
            continue;
        }
        let source = &entry["source"];
        if source["source"] == "directory"
            && let Some(folder) = source["path"].as_str()
            && written_by_us(seat, Path::new(folder))?
        {
            continue;
        }
        // An address can have a login in it.
        let at = source["path"].as_str().or(source["repo"].as_str());
        return Ok(Some(at.unwrap_or("another address").to_string()));
    }
    let own = marketplace_dir(seat);
    Ok((!written_by_us(seat, &own)?).then(|| own.display().to_string()))
}

/// Whether a marketplace's folder is this seat's, or known to be one seatwise wrote: the seat's folder was moved, or its
/// settings copied from another seat. What lies there now comes first; the place and the record only count where nothing
/// does. That it is called like one says nothing.
fn written_by_us(seat: &Seat, folder: &Path) -> Result<bool> {
    let own =
        crate::folders::key_string(folder) == crate::folders::key_string(&marketplace_dir(seat));
    let now = read_json(&marketplace_file(folder))?;
    if own {
        return Ok(now.is_null() || is_marketplace(&now));
    }
    if folder.file_name().is_none_or(|n| n != PLUGINS_DIR) {
        return Ok(false);
    }
    if !now.is_null() {
        return Ok(now == marketplace());
    }
    let written: BTreeMap<String, String> = crate::store::read_json(&record())?.unwrap_or_default();
    Ok(written.keys().any(|f| Path::new(f).starts_with(folder)))
}

/// Whether a manifest in the seat's own folder is still seatwise's, also when someone edited it: its name, its owner and
/// its plugin.
fn is_marketplace(manifest: &Value) -> bool {
    manifest["name"] == MARKETPLACE
        && manifest["owner"]["name"] == "seatwise"
        && manifest["plugins"].as_array().is_some_and(|all| {
            [PLUGIN, RETIRED[0]].iter().any(|name| {
                let source = format!("./plugins/{name}");
                all.iter()
                    .any(|p| p["name"] == *name && p["source"] == source)
            })
        })
}

fn taken_by(at: &str) -> String {
    format!("the seat has a plugin marketplace of its own called '{MARKETPLACE}' ({at})")
}

/// Whether the person turned seatwise's plugin off.
fn off(settings: &Value) -> bool {
    settings["enabledPlugins"][plugin_id()] == json!(false)
}

/// The plugins Claude Code has on record for the seat, by id. A record in a form seatwise doesn't know is an error: it
/// doesn't say that nothing is installed.
fn installed_plugins(seat: &Seat) -> Result<Value> {
    let file = installed_file(seat);
    let mut record = read_json(&file)?;
    match record.get_mut("plugins").map(Value::take) {
        Some(plugins)
            if plugins.as_object().is_some_and(|all| {
                let ours = |id: &String| id.ends_with(&format!("@{MARKETPLACE}"));
                let install = |v: &Value| v["scope"].is_string() || v["installPath"].is_string();
                let known = |v: &Value| {
                    v.is_null()
                        || install(v)
                        || v.as_array().is_some_and(|all| all.iter().all(install))
                };
                all.iter().all(|(id, v)| !ours(id) || known(v))
            }) =>
        {
            Ok(plugins)
        }
        None if record.is_null() || record.as_object().is_some_and(|o| o.is_empty()) => {
            Ok(Value::Null)
        }
        _ => anyhow::bail!(
            "{} doesn't list plugins in a form seatwise knows",
            file.display()
        ),
    }
}

/// Whether `id` is in what [`installed_plugins`] gave, for the seat wherever it works. One that is there for a project
/// only isn't. Older records name no scope.
fn is_installed(plugins: &Value, id: &str) -> bool {
    let everywhere = |v: &Value| v["scope"].is_null() || v["scope"] == "user";
    installs(plugins, id).iter().any(everywhere)
}

/// The installations of `id`: a list, or one by itself.
fn installs<'a>(plugins: &'a Value, id: &str) -> &'a [Value] {
    match &plugins[id] {
        Value::Null => &[],
        Value::Array(all) => all,
        one => std::slice::from_ref(one),
    }
}

/// Retired plugins this seat still has: enabled in settings.json, installed (by [`installed_plugins`]), or on disk.
fn retired(seat: &Seat, settings: &Value, installed: &Value) -> Vec<(String, &'static str)> {
    RETIRED
        .into_iter()
        .map(|old| (format!("{old}@{MARKETPLACE}"), old))
        .filter(|(id, old)| {
            !settings["enabledPlugins"][id.as_str()].is_null()
                || is_installed(installed, id)
                || marketplace_dir(seat).join("plugins").join(old).exists()
        })
        .collect()
}

fn listed(settings: &Value, seat: &Seat) -> bool {
    let dir = marketplace_dir(seat).display().to_string();
    settings["extraKnownMarketplaces"][MARKETPLACE]["source"]
        == json!({"source": "directory", "path": dir})
        && settings["enabledPlugins"][plugin_id()] == json!(true)
}

/// Loose skills seatwise 0.3 and earlier wrote into a Claude seat's `skills/`: a folder holding only a SKILL.md
/// whose frontmatter names it `seat-<skill>`. Anything else there is the user's and is left alone.
fn legacy(seat: &Seat) -> Vec<PathBuf> {
    let skills = seat.config_dir().join("skills");
    SKILLS
        .iter()
        .map(|(name, _)| skills.join(format!("seat-{name}")))
        .filter(|dir| {
            let only_skill = std::fs::read_dir(dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name())
                        .eq([std::ffi::OsString::from("SKILL.md")])
                })
                .unwrap_or(false);
            only_skill
                && std::fs::read_to_string(dir.join("SKILL.md")).is_ok_and(|t| {
                    let name = dir.file_name().unwrap_or_default().to_string_lossy();
                    t.starts_with(&format!("---\nname: {name}\ndescription: "))
                })
        })
        .collect()
}

/// What [`install`] did.
#[derive(Debug, Default)]
pub struct Installed {
    /// The folder that holds the skill folders.
    pub dir: PathBuf,
    /// Left as they are: edited, or not known to be seatwise's own.
    pub kept: Vec<PathBuf>,
    /// Old loose skills removed.
    pub removed: Vec<PathBuf>,
    /// Claude: `claude plugin` registered the plugin now (false: it registers at the next session start).
    pub registered: bool,
    /// Plugins of earlier versions removed (by id).
    pub retired: Vec<String>,
    /// The plugin is turned off in the settings, and stays so.
    pub off: bool,
    /// Why registering (or removing an old plugin) failed, if it did.
    pub note: Option<String>,
}

/// What an install does with a file that isn't as seatwise last wrote it, or that it has no record of writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edited {
    /// Leave it, and say so: a repair, or a step of something else.
    Keep,
    /// Write over it: someone asked for the skills.
    Replace,
}

/// What seatwise last wrote into each skill file: its path and the SHA-256 of the text.
fn record() -> PathBuf {
    paths::data_dir().join("skills.json")
}

/// The versions released with today's manifest that kept no record of what they wrote.
const WITHOUT_RECORD: [&str; 37] = [
    "0.4.1", "0.4.2", "0.4.3", "0.4.4", "0.4.5", "0.5.0", "0.6.0", "0.7.0", "0.8.0", "0.8.1",
    "0.8.2", "0.8.3", "0.8.4", "0.9.0", "0.9.1", "0.9.2", "0.10.0", "0.11.0", "0.12.0", "0.13.0",
    "0.13.1", "0.14.0", "0.15.0", "0.15.1", "0.16.0", "0.16.1", "0.16.2", "0.16.3", "0.16.4",
    "0.16.5", "0.17.0", "0.18.0", "0.18.1", "0.19.0", "0.20.0", "0.21.0", "0.21.1",
];

/// Whether `now`, what lies at `path`, is as seatwise wrote it: by the record, or, for a plugin's manifest without one,
/// by being what is written today (`text`) with the number of a version in [`WITHOUT_RECORD`].
fn ours(written: &BTreeMap<String, String>, path: &Path, now: &[u8], text: &str) -> bool {
    if let Some(as_written) = written.get(&path.display().to_string()) {
        return *as_written == crate::store::digest(now);
    }
    if !path.ends_with(".claude-plugin/plugin.json") {
        return false;
    }
    let version = |v: &str| format!("\"version\": {}", json!(v));
    serde_json::from_slice::<Value>(now)
        .ok()
        .and_then(|v| Some(v["version"].as_str()?.to_string()))
        .filter(|v| WITHOUT_RECORD.contains(&v.as_str()))
        .map(|v| version(&v))
        .is_some_and(|then| {
            text.replacen(&version(env!("CARGO_PKG_VERSION")), &then, 1)
                .as_bytes()
                == now
        })
}

/// Whether an install with [`Edited::Keep`] would bring a seat in this `state` further. Not when all that is out of
/// date is what it leaves alone.
pub fn repairable(seat: &Seat, exe: &Path, state: &State) -> Result<bool> {
    if state.taken.is_some() {
        return Ok(false);
    }
    if state.unreadable.is_some() || !state.listed || !state.registered {
        return Ok(true);
    }
    for id in &state.retired {
        let old = id.split('@').next().unwrap_or(id);
        if !crate::store::there(&marketplace_dir(seat).join("plugins").join(old))? {
            return Ok(true);
        }
    }
    let written = crate::store::read_json(&record())?.unwrap_or_default();
    for (path, text) in files(seat, exe) {
        match crate::store::read(&path)? {
            Some(now) if now == text.as_bytes() => {}
            Some(now) if !ours(&written, &path, &now, &text) => {}
            None if paths::is_link(&path) => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// The command that brings a seat in this `state` up to date.
pub fn remedy(seat: &Seat, exe: &Path, state: &State) -> String {
    let install = format!("seat skills install {}", seat.name);
    if state.taken.is_some() {
        return format!("left alone; take that one out or give it another name, then `{install}`");
    }
    match repairable(seat, exe, state) {
        Ok(false) => format!(
            "left alone, as edited or not known to be seatwise's own; `{install} --replace-edited` replaces or removes it"
        ),
        // What can't be read is named by the install.
        Ok(true) | Err(_) => format!("`{install}`"),
    }
}

/// Write `files`, but with [`Edited::Keep`] none that someone may have edited; returns those left.
fn write_files(
    record: &Path,
    files: Vec<(PathBuf, String)>,
    edited: Edited,
) -> Result<Vec<PathBuf>> {
    let _lock = crate::store::lock(record)?;
    let was: BTreeMap<String, String> = crate::store::read_json(record)?.unwrap_or_default();
    // Files that are gone (a removed seat's) need no record.
    let mut written = was.clone();
    written.retain(|path, _| !matches!(Path::new(path).try_exists(), Ok(false)));
    let mut kept = Vec::new();
    for (path, text) in files {
        let key = path.display().to_string();
        let now = crate::store::read(&path)?;
        if now.as_deref() != Some(text.as_bytes()) {
            // A link to nothing is somebody's too: written through, it would make a file elsewhere.
            let astray = now.is_none() && paths::is_link(&path);
            let ours = now
                .as_deref()
                .map_or(!astray, |now| ours(&written, &path, now, &text));
            if !ours && edited == Edited::Keep {
                kept.push(path);
                continue;
            }
            if astray {
                std::fs::remove_file(&path)
                    .with_context(|| format!("removing {}", path.display()))?;
            }
            crate::store::write(&path, &text)?;
        }
        written.insert(key, crate::store::digest(text.as_bytes()));
    }
    // Cut short before this, a file just written counts as edited: it is left alone, not lost.
    if written != was {
        crate::store::write_json(record, &written)?;
    }
    Ok(kept)
}

/// Turn the plugin on again where the person turned it off: they asked for the skills by name.
pub fn turn_on(cfg: &Config, seat: &Seat) -> Result<()> {
    let settings = crate::settings::read(&crate::settings::file(seat))?;
    if seat.agent != Agent::Claude
        || !off(&settings)
        || taken(seat, &settings, &read_json(&markets_file(seat))?)?.is_some()
    {
        return Ok(());
    }
    crate::settings::edit(cfg, seat, true, |settings| {
        if off(settings) {
            settings["enabledPlugins"][plugin_id()] = json!(true);
        }
        Ok(())
    })?;
    Ok(())
}

/// Write the skills (and, for Claude, the plugin, its marketplace and the settings that enable it), remove old loose
/// skills, and register the plugin with Claude Code.
pub fn install(cfg: &Config, seat: &Seat, exe: &Path, edited: Edited) -> Result<Installed> {
    install_with(cfg, seat, exe, edited, &record(), claude)
}

fn install_with(
    cfg: &Config,
    seat: &Seat,
    exe: &Path,
    edited: Edited,
    record: &Path,
    claude: impl Fn(&Seat, &[String]) -> Result<()>,
) -> Result<Installed> {
    if seat.agent == Agent::Claude {
        let settings = crate::settings::read(&crate::settings::file(seat))?;
        if let Some(at) = taken(seat, &settings, &read_json(&markets_file(seat))?)? {
            anyhow::bail!(
                crate::error::UserError::new(format!("seat '{}': {}", seat.name, taken_by(&at)))
                    .resolution(format!(
                        "Take that one out or give it another name, then: seat skills install {}",
                        seat.name
                    ))
            );
        }
    }
    let mut done = Installed {
        dir: target(seat),
        kept: write_files(record, files(seat, exe), edited)?,
        registered: true,
        ..Installed::default()
    };
    if seat.agent == Agent::Codex {
        return Ok(done);
    }
    for dir in legacy(seat) {
        // Known by its name and first lines alone.
        if edited == Edited::Keep {
            done.kept.push(dir);
            continue;
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        done.removed.push(dir);
    }
    // Uninstalling a plugin rewrites the settings, so they are read again, under the lock, for seatwise's own change.
    let settings = crate::settings::read(&crate::settings::file(seat))?;
    let mut notes: Vec<String> = Vec::new();
    // Plugins of earlier versions: uninstall, disable, delete.
    let installed = installed_plugins(seat)?;
    for (id, old) in retired(seat, &settings, &installed) {
        let dir = marketplace_dir(seat).join("plugins").join(old);
        // What is in there now isn't known to be seatwise's alone. Kept whole, installed and enabled as it was.
        if edited == Edited::Keep && crate::store::there(&dir)? {
            done.kept.push(dir);
            continue;
        }
        if is_installed(&installed, &id)
            && let Err(e) = uninstall(seat, &id, &claude)
        {
            notes.push(format!("the old plugin {id} stays: {e:#}"));
            continue;
        }
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        }
        done.retired.push(id);
    }
    crate::settings::edit(cfg, seat, true, |settings| {
        if let Some(enabled) = settings
            .get_mut("enabledPlugins")
            .and_then(Value::as_object_mut)
        {
            for id in &done.retired {
                enabled.remove(id);
            }
        }
        done.off = off(settings);
        if done.off || listed(settings, seat) {
            return Ok(());
        }
        let obj = settings
            .as_object_mut()
            .context("settings::edit hands over an object")?;
        let dir = marketplace_dir(seat).display().to_string();
        obj.entry("extraKnownMarketplaces")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("extraKnownMarketplaces is not an object")?
            .insert(
                MARKETPLACE.into(),
                json!({"source": {"source": "directory", "path": dir}}),
            );
        obj.entry("enabledPlugins")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("enabledPlugins is not an object")?
            .insert(plugin_id(), json!(true));
        Ok(())
    })?;
    if !state(seat, exe).registered {
        let ran = register(seat, &claude);
        // What Claude Code has on record counts, not how its command ended.
        done.registered = state(seat, exe).registered;
        if !done.registered {
            notes.push(match ran {
                Err(e) => format!("{e:#}"),
                Ok(()) => "`claude plugin install` ended well, and it isn't installed".into(),
            });
        }
    }
    if !notes.is_empty() {
        done.note = Some(notes.join("; "));
    }
    Ok(done)
}

/// Run `claude <args>` in the seat's own config folder.
fn claude(seat: &Seat, args: &[String]) -> Result<()> {
    let out = crate::launch::seat_command(seat)?
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .context("running claude")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!(
            "`claude {}` failed: {}",
            args.iter().take(2).cloned().collect::<Vec<_>>().join(" "),
            err.lines().last().unwrap_or("").trim()
        );
    }
    Ok(())
}

/// Uninstall a plugin, and see that it is gone.
fn uninstall(seat: &Seat, id: &str, claude: impl Fn(&Seat, &[String]) -> Result<()>) -> Result<()> {
    let ran = claude(seat, &["plugin".into(), "uninstall".into(), id.into()]);
    crate::launch::confirm(
        ran,
        || Ok(!is_installed(&installed_plugins(seat)?, id)),
        || format!("`claude plugin uninstall` ended well, and the plugin {id} is still installed"),
    )
}

/// Take the skills out of a seat's files again, with the plugin and its marketplace. A skill someone edited stays, and
/// is named. `cfg` is the config without the seat. Safe to repeat.
pub fn remove(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<String>> {
    // Codex seats can share the folder: another one still uses them.
    if seat.agent == Agent::Codex && cfg.seats.iter().any(|s| target(s) == target(seat)) {
        return Ok(Vec::new());
    }
    let mut notes = Vec::new();
    let root = marketplace_dir(seat);
    if seat.agent == Agent::Claude {
        let here = Some(root.to_str().context("the seat's folder isn't text")?);
        let of_ours = |v: &Value| v["source"]["path"].as_str() == here;
        let settings = crate::settings::read(&crate::settings::file(seat))?;
        let markets = read_json(&markets_file(seat))?;
        let known = of_ours(&markets[MARKETPLACE]);
        let listed = of_ours(&settings["extraKnownMarketplaces"][MARKETPLACE]);
        let theirs = match taken(seat, &settings, &markets) {
            Ok(at) => at,
            Err(e) => {
                notes.push(format!(
                    "kept: the seat's plugin marketplace '{MARKETPLACE}' and its plugins, since whose it is isn't \
                     known: {e:#}"
                ));
                return Ok(notes);
            }
        };
        if let Some(at) = &theirs {
            notes.push(format!("kept: {}, and its plugins", taken_by(at)));
            // Where seatwise's would be: everything in there is part of it.
            if !written_by_us(seat, &root)? {
                return Ok(notes);
            }
        } else {
            let sure = known || listed || root.exists();
            let installed = match installed_plugins(seat) {
                Err(e) if !sure => {
                    notes.push(format!(
                        "whether an old plugin is installed isn't known: {e:#}"
                    ));
                    Value::Null
                }
                r => r?,
            };
            let old = RETIRED.map(|old| format!("{old}@{MARKETPLACE}"));
            for id in std::iter::once(plugin_id()).chain(old) {
                if !is_installed(&installed, &id) {
                    continue;
                }
                // By its name alone it could be someone else's. The retired ones had names only seatwise used.
                if !sure && id == plugin_id() {
                    notes.push(format!(
                        "kept: the plugin {id}, which isn't known to be seatwise's"
                    ));
                    continue;
                }
                uninstall(seat, &id, claude)?;
            }
            if known {
                let args = ["plugin", "marketplace", "remove", MARKETPLACE];
                crate::launch::confirm(
                    claude(seat, &args.map(String::from)),
                    || Ok(!of_ours(&read_json(&markets_file(seat))?[MARKETPLACE])),
                    || {
                        "`claude plugin marketplace remove` ended well, and the marketplace is still there"
                            .into()
                    },
                )?;
            }
            // For a project: with the marketplace Claude Code takes these out too.
            let left = installed_plugins(seat).unwrap_or_default();
            if sure && !installs(&left, &plugin_id()).is_empty() {
                notes.push(format!(
                    "kept: the plugin {}, where it was installed for a project",
                    plugin_id()
                ));
            }
        }
        // What is left of it when Claude Code never registered the plugin.
        crate::settings::edit(cfg, seat, false, |settings| {
            let Some(top) = settings.as_object_mut() else {
                return Ok(());
            };
            let mut take = |key: &str, name: &str, ours: &dyn Fn(&Value) -> bool| {
                let Some(list) = top.get_mut(key).and_then(Value::as_object_mut) else {
                    return false;
                };
                let taken = list.get(name).is_some_and(ours) && list.remove(name).is_some();
                if list.is_empty() {
                    top.remove(key);
                }
                taken
            };
            if take("extraKnownMarketplaces", MARKETPLACE, &of_ours)
                || theirs.is_none() && root.exists()
            {
                take("enabledPlugins", &plugin_id(), &|_| true);
            }
            if theirs.is_none() {
                for old in RETIRED {
                    take("enabledPlugins", &format!("{old}@{MARKETPLACE}"), &|_| true);
                }
            }
            Ok(())
        })?;
    }
    let (removed, kept) = remove_files(&record(), files(seat, exe))?;
    for (file, _) in files(seat, exe) {
        // Each folder that is empty by now, up to the seat's own. One that isn't stays.
        let top = match seat.agent {
            Agent::Claude => seat.config_dir(),
            Agent::Codex => target(seat),
        };
        for dir in file.ancestors().skip(1).take_while(|d| *d != top) {
            if std::fs::remove_dir(dir).is_err() {
                break;
            }
        }
    }
    if removed {
        notes.push(format!(
            "skills taken out of {}",
            paths::contract(&target(seat))
        ));
    }
    let old: Vec<PathBuf> = match seat.agent {
        Agent::Claude => RETIRED
            .iter()
            .map(|old| root.join("plugins").join(old))
            .filter(|d| d.exists())
            .collect(),
        Agent::Codex => Vec::new(),
    };
    notes.extend(kept.iter().chain(&legacy(seat)).chain(&old).map(|f| {
        format!(
            "kept: {}, which was edited or isn't known to be seatwise's; delete it if you don't need it",
            paths::contract(f)
        )
    }));
    Ok(notes)
}

/// Delete the files that are as seatwise wrote them. Whether any was, and those left.
fn remove_files(record: &Path, files: Vec<(PathBuf, String)>) -> Result<(bool, Vec<PathBuf>)> {
    let _lock = crate::store::lock(record)?;
    let was: BTreeMap<String, String> = crate::store::read_json(record)?.unwrap_or_default();
    let mut written = was.clone();
    let (mut removed, mut kept) = (false, Vec::new());
    for (path, text) in files {
        let Some(now) = crate::store::read(&path)? else {
            if paths::is_link(&path) {
                kept.push(path);
            }
            continue;
        };
        let key = path.display().to_string();
        if now != text.as_bytes() && !ours(&was, &path, &now, &text) {
            kept.push(path);
            continue;
        }
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        written.remove(&key);
        removed = true;
    }
    if written != was {
        crate::store::write_json(record, &written)?;
    }
    Ok((removed, kept))
}

/// `claude plugin marketplace add` + `claude plugin install`, in the seat's own config folder.
fn register(seat: &Seat, claude: impl Fn(&Seat, &[String]) -> Result<()>) -> Result<()> {
    let dir = marketplace_dir(seat);
    let steps: [Vec<String>; 2] = [
        vec![
            "plugin".into(),
            "marketplace".into(),
            "add".into(),
            dir.display().to_string(),
        ],
        vec![
            "plugin".into(),
            "install".into(),
            plugin_id(),
            "--scope".into(),
            "user".into(),
        ],
    ];
    let [add, install] = steps;
    let added = claude(seat, &add);
    let ours = json!(dir.display().to_string());
    if read_json(&markets_file(seat))?[MARKETPLACE]["source"]["path"] != ours {
        added?;
    }
    claude(seat, &install)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(dir: &Path, agent: &str) -> Seat {
        let cfg: Config = toml::from_str(&format!(
            "[[seat]]\nname = \"s\"\nagent = \"{agent}\"\nconfig_dir = '{}'\nhome = '{}'\n",
            dir.display(),
            dir.join("home").display()
        ))
        .unwrap();
        cfg.seats[0].clone()
    }

    #[test]
    fn skills_have_frontmatter_and_the_binary_path() {
        for (name, text) in SKILLS {
            assert!(
                text.starts_with("---\nname: {{name}}\ndescription: "),
                "{name}"
            );
            let out = render(Agent::Claude, name, text, Path::new("/x/seat"));
            assert!(out.starts_with(&format!("---\nname: {name}\n")), "{name}");
            assert!(out.contains("\"/x/seat\"") && !out.contains("{{"), "{name}");
            let codex = render(Agent::Codex, name, text, Path::new("/x/seat"));
            assert!(
                codex.starts_with(&format!("---\nname: seat-{name}\n")),
                "{name}"
            );
        }
    }

    #[test]
    fn a_claude_seat_gets_the_plugin_and_loses_the_old_loose_skills() {
        let t = tempfile::tempdir().unwrap();
        let s = seat(t.path(), "claude");
        let exe = Path::new("/x/seat");
        // seatwise 0.3 left these; the user's own skill next to them stays.
        let old = t.path().join("skills/seat-hybrid");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("SKILL.md"),
            "---\nname: seat-hybrid\ndescription: seat hybrid\n---\n",
        )
        .unwrap();
        let mine = t.path().join("skills/seat-status");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("SKILL.md"), "---\nname: seat-status\n---\n").unwrap();
        std::fs::write(mine.join("notes.md"), "mine").unwrap();
        std::fs::write(t.path().join("settings.json"), "{\"model\": \"opus\"}").unwrap();

        let before = state(&s, exe);
        assert_eq!(before.outdated.len(), 6, "{before:?}"); // five skills and the manifests
        assert!(!before.listed && before.legacy == vec![old.clone()]);

        // Registering fails (no claude here); the settings still enable it for the next start.
        let cfg: Config = toml::from_str("").unwrap();
        let done = install_with(
            &cfg,
            &s,
            exe,
            Edited::Replace,
            &t.path().join("record.json"),
            |_, _| anyhow::bail!("no claude"),
        )
        .unwrap();
        assert_eq!(done.removed, vec![old.clone()]);
        assert!(!done.registered && done.note.is_some());
        assert!(!old.exists() && mine.join("notes.md").exists());

        let after = state(&s, exe);
        assert!(
            after.outdated.is_empty() && after.listed && after.legacy.is_empty(),
            "{after:?}"
        );
        assert!(!after.registered);
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(t.path().join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["model"], "opus");
        assert_eq!(settings["enabledPlugins"]["seatwise@seatwise"], true);
        let skill = t
            .path()
            .join("seatwise-plugins/plugins/seatwise/skills/hybrid/SKILL.md");
        assert!(
            std::fs::read_to_string(skill)
                .unwrap()
                .starts_with("---\nname: hybrid\n")
        );

        // What `claude plugin install` records.
        std::fs::create_dir_all(t.path().join("plugins")).unwrap();
        std::fs::write(
            t.path().join("plugins/installed_plugins.json"),
            "{\"plugins\": {\"seatwise@seatwise\": [{\"scope\": \"user\"}]}}",
        )
        .unwrap();
        assert!(state(&s, exe).current());
    }

    #[test]
    fn the_0_4_0_b070nd_plugin_is_uninstalled_and_disabled() {
        let t = tempfile::tempdir().unwrap();
        let s = seat(t.path(), "claude");
        let exe = Path::new("/x/seat");
        let old = t
            .path()
            .join("seatwise-plugins/plugins/b070nd/skills/hybrid");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            t.path().join("settings.json"),
            "{\"enabledPlugins\": {\"b070nd@seatwise\": true, \"other@x\": true}}",
        )
        .unwrap();
        std::fs::create_dir_all(t.path().join("plugins")).unwrap();
        let installed = t.path().join("plugins/installed_plugins.json");
        std::fs::write(
            &installed,
            "{\"plugins\": {\"b070nd@seatwise\": [{\"scope\": \"user\"}]}}",
        )
        .unwrap();
        assert_eq!(state(&s, exe).retired, ["b070nd@seatwise"]);

        // A stand-in for `claude plugin ...` that records what it is asked, the way Claude Code does.
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let cfg: Config = toml::from_str("").unwrap();
        let done = install_with(
            &cfg,
            &s,
            exe,
            Edited::Replace,
            &t.path().join("record.json"),
            |_, args| {
                calls.borrow_mut().push(args.join(" "));
                match args[1].as_str() {
                    "uninstall" => std::fs::write(&installed, "{\"plugins\": {}}")?,
                    "install" => std::fs::write(
                        &installed,
                        "{\"plugins\": {\"seatwise@seatwise\": [{\"scope\": \"user\"}]}}",
                    )?,
                    _ => {}
                }
                Ok(())
            },
        )
        .unwrap();
        let calls = calls.into_inner();
        assert_eq!(calls[0], "plugin uninstall b070nd@seatwise", "{calls:?}");
        assert!(
            calls
                .last()
                .unwrap()
                .starts_with("plugin install seatwise@seatwise")
        );
        assert_eq!(done.retired, ["b070nd@seatwise"]);
        assert!(!t.path().join("seatwise-plugins/plugins/b070nd").exists());
        let settings = std::fs::read_to_string(t.path().join("settings.json")).unwrap();
        assert!(
            !settings.contains("b070nd") && settings.contains("other@x"),
            "{settings}"
        );
        assert!(state(&s, exe).current(), "{:?}", state(&s, exe));
        assert_eq!(invocation(Agent::Claude, "hybrid"), "/seatwise:hybrid");
    }

    #[test]
    fn a_codex_seat_gets_loose_skills() {
        let t = tempfile::tempdir().unwrap();
        let s = seat(t.path(), "codex");
        assert!(!state(&s, Path::new("/x/seat")).current());
        let cfg: Config = toml::from_str("").unwrap();
        let done = install_with(
            &cfg,
            &s,
            Path::new("/x/seat"),
            Edited::Keep,
            &t.path().join("record.json"),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert!(done.dir.join("seat-terminal/SKILL.md").exists());
        assert!(state(&s, Path::new("/x/seat")).current());
    }
}
