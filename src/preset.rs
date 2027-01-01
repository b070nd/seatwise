//! Use-case presets for folder groups, resolved the same way every time.
//!
//! A preset combines usage profiles (in order) and its own settings. A folder group gives a preset to its folders,
//! and the longest matching group path wins, as with seat ownership. The result reaches a session one of two ways:
//! - `session`: passed as `--settings` when seatwise starts it; nothing on disk changes.
//! - `project`: written into the project's `.claude/settings.local.json`, so a plain `claude` gets it too. What it
//!   changed there is on record, and a Claude seat's start in that project takes it back once the preset no longer
//!   applies as `project` to the folder it was written from.
//!
//! Claude Code reads settings from several layers (user, project, local, command line); `explain` shows the result
//! and which layer set each value. A fingerprint of what seatwise adds tells sessions apart in `seat ps`.

use crate::config::{Agent, Apply, Config, Group, NONE, Seat};
use crate::folders::{key, normalize};
use crate::paths;
use crate::settings::Write;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Built-in presets: (name, what it's for, profiles, extra settings).
pub const BUILTIN: [(&str, &str); 5] = [
    (
        "explore",
        "Reading and planning: light profile, plan mode (nothing is edited without asking)",
    ),
    (
        "build",
        "Day-to-day coding: balanced profile, file edits accepted without asking",
    ),
    ("review", "Careful review: heavy profile, plan mode"),
    ("quick", "Small fixes: light profile"),
    (
        "housekeeping",
        "Chores on this computer: light profile, file edits accepted without asking, other commands still ask",
    ),
];

fn builtin(name: &str) -> Option<(Vec<String>, Value)> {
    let (profile, extra) = match name {
        "explore" => ("light", json!({ "permissions": { "defaultMode": "plan" } })),
        "build" => (
            "balanced",
            json!({ "permissions": { "defaultMode": "acceptEdits" } }),
        ),
        "review" => ("heavy", json!({ "permissions": { "defaultMode": "plan" } })),
        "quick" => ("light", json!({})),
        "housekeeping" => (
            "light",
            json!({ "permissions": { "defaultMode": "acceptEdits" } }),
        ),
        _ => return None,
    };
    Some((vec![profile.to_string()], extra))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub name: String,
    pub description: String,
    pub profiles: Vec<String>,
    pub extra: Value,
    pub enabled: bool,
    pub builtin: bool,
}

/// A preset by name: your own `[preset.<name>]` first, then the built-in one.
pub fn get(cfg: &Config, name: &str) -> Option<Preset> {
    if let Some(p) = cfg.presets.get(name) {
        return Some(Preset {
            name: name.into(),
            description: p.description.clone().unwrap_or_default(),
            profiles: p.profiles.clone(),
            extra: serde_json::to_value(&p.settings).unwrap_or_else(|_| json!({})),
            enabled: p.enabled,
            builtin: false,
        });
    }
    let (profiles, extra) = builtin(name)?;
    let description = BUILTIN.iter().find(|(n, _)| *n == name)?.1.to_string();
    Some(Preset {
        name: name.into(),
        description,
        profiles,
        extra,
        enabled: true,
        builtin: true,
    })
}

/// Every preset, built-in ones first (unless replaced), then yours by name.
/// `unknown preset 'x'`, naming the likely one and the presets there are.
pub fn unknown(cfg: &Config, name: &str) -> String {
    let all = all(cfg);
    let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
    crate::suggest::unknown("preset", name, &names)
}

pub fn all(cfg: &Config) -> Vec<Preset> {
    let mut out: Vec<Preset> = BUILTIN
        .iter()
        .filter(|(n, _)| !cfg.presets.contains_key(*n))
        .filter_map(|(n, _)| get(cfg, n))
        .collect();
    out.extend(cfg.presets.keys().filter_map(|n| get(cfg, n)));
    out
}

/// A preset's settings: its profiles merged in order, then its own settings.
pub fn settings(cfg: &Config, p: &Preset) -> Value {
    let mut s = json!({});
    for prof in &p.profiles {
        if let Some(v) = crate::plan::settings_of(cfg, prof) {
            crate::settings::merge(&mut s, &v);
        }
    }
    crate::settings::merge(&mut s, &p.extra);
    s
}

/// The group whose path is the longest match for `dir`; disabled groups are skipped.
pub fn group_for<'a>(cfg: &'a Config, dir: &Path) -> Option<&'a Group> {
    let home = paths::home();
    let dir = key(&normalize(dir, &home));
    cfg.groups
        .iter()
        .filter(|g| g.enabled)
        .flat_map(|g| {
            let home = home.clone();
            g.paths
                .iter()
                .map(move |p| (g, key(&normalize(&paths::expand(p), &home))))
        })
        .filter(|(_, p)| dir.starts_with(p))
        .max_by_key(|(_, p)| p.len())
        .map(|(g, _)| g)
}

/// The project a folder belongs to: the nearest folder up with a `.git`, else the folder itself.
pub fn project_root(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|a| a.join(".git").exists())
        .unwrap_or(dir)
        .to_path_buf()
}

/// What seatwise adds to a session in a folder.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    pub group: Option<String>,
    pub preset: Option<String>,
    pub apply: Apply,
    pub sources: Option<Vec<String>>,
    /// The preset's settings (empty when there is none).
    pub settings: Value,
    /// Why there is no preset, if there is a group.
    pub note: Option<String>,
}

pub fn resolve(cfg: &Config, seat: &Seat, dir: &Path) -> Resolved {
    let mut r = Resolved {
        settings: json!({}),
        apply: cfg.preset_apply,
        ..Resolved::default()
    };
    if seat.agent != Agent::Claude {
        return r;
    }
    let Some(g) = group_for(cfg, dir) else {
        return r;
    };
    r.group = Some(g.name.clone());
    r.apply = g.apply.unwrap_or(cfg.preset_apply);
    r.sources = g.sources.clone();
    if g.preset == NONE {
        r.note = Some(format!("group '{}' sets no preset", g.name));
        return r;
    }
    match get(cfg, &g.preset) {
        Some(p) if p.enabled => {
            r.settings = settings(cfg, &p);
            r.preset = Some(p.name);
        }
        Some(p) => r.note = Some(format!("preset '{}' is disabled", p.name)),
        None => {}
    }
    r
}

/// First 8 hex digits of the SHA-256 of what seatwise adds: same folder, same config → same fingerprint.
pub fn fingerprint(session: &Value, sources: Option<&[String]>) -> String {
    let text = format!(
        "{session}|{}",
        sources.map(|s| s.join(",")).unwrap_or_default()
    );
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Add one hook entry to a session's `--settings`, after any that are already there for the event.
pub fn add_hook(session: &mut Value, event: &str, entry: Value) {
    match session["hooks"][event].as_array_mut() {
        Some(list) => list.push(entry),
        None => session["hooks"][event] = Value::Array(vec![entry]),
    }
}

/// What seatwise's preset changed in one project's `settings.local.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Written {
    /// The folder it was written for: the preset is taken back once it no longer applies there as `project`.
    from: PathBuf,
    /// The config whose preset it is. Another one has nothing to say about it. Not in records of 0.21.1 and before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    config: Option<String>,
    /// Newest first. Two only while a write is under way: if it is cut short, both are taken back.
    writes: Vec<Write>,
}

fn record_file(root: &Path) -> PathBuf {
    let name: String = Sha256::digest(root.as_os_str().as_encoded_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    paths::data_dir()
        .join("preset")
        .join(format!("{name}.json"))
}

impl Written {
    /// Whether another config, which is still there, put it in.
    fn of_another(&self) -> bool {
        self.config
            .as_ref()
            .is_some_and(|c| crate::kept::config(c) == crate::kept::Config::Another)
    }
}

/// What a start did to the project's local settings.
pub enum Change {
    Written(PathBuf),
    TakenBack(PathBuf),
    /// The project has the preset of another config, which was left there.
    Taken {
        file: PathBuf,
        by: String,
    },
}

impl Change {
    /// One line about it; `preset` is the name of the one that applies.
    pub fn note(&self, preset: Option<&str>) -> String {
        let preset = preset.unwrap_or_default();
        match self {
            Change::Written(f) => format!("preset '{preset}' written to {}", paths::contract(f)),
            Change::TakenBack(f) => format!(
                "preset taken back from {}: it no longer applies there",
                paths::contract(f)
            ),
            Change::Taken { file, by } => format!(
                "preset '{preset}' isn't written to {}: the config {} has its own there. Sessions started with \
                 `seat run` get '{preset}' for themselves",
                paths::contract(file),
                paths::contract(Path::new(by))
            ),
        }
    }
}

/// After a config change: write every `apply = "project"` preset into the groups' folders that are git projects now,
/// and take back the ones that no longer apply where they were written. Without this, a preset chosen for the desktop app reached it only after the
/// next `seat run` there. Returns what changed, then what couldn't be done; one folder's failure doesn't stop the rest.
pub fn settle_projects(cfg: &Config) -> (Vec<String>, Vec<String>) {
    let (mut notes, mut failed) = (Vec::new(), Vec::new());
    let mut todo: Vec<(PathBuf, &Seat)> = Vec::new();
    let any_claude = cfg.seats.iter().find(|s| s.agent == Agent::Claude);
    // Taken back first, from seatwise's records of what it wrote: the group that wrote one may be gone.
    let records = paths::data_dir().join("preset");
    match std::fs::read_dir(&records) {
        Ok(entries) => {
            // Each record has a lock file next to it while it is in use: only the records themselves.
            for path in entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
            {
                match crate::store::read_json::<Written>(&path) {
                    // One that doesn't say whose it is counts where this config has a folder.
                    Ok(Some(w))
                        if w.of_another()
                            || (w.config.is_none()
                                && crate::folders::owner_of(cfg, &w.from).is_none()) => {}
                    Ok(Some(w)) => todo.extend(any_claude.map(|seat| (w.from, seat))),
                    Ok(None) => {}
                    Err(e) => failed.push(format!("{e:#}")),
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => failed.push(format!("can't read {}: {e}", records.display())),
    }
    let home = paths::home();
    for g in cfg.groups.iter().filter(|g| g.enabled) {
        for p in &g.paths {
            let dir = normalize(&paths::expand(p), &home);
            // Only where a Claude Code session of this folder's seat could start.
            let seat = match crate::folders::owner_of(cfg, &dir) {
                Some(crate::config::Owner::Seat(s)) => {
                    cfg.seat(s).filter(|s| s.agent == Agent::Claude)
                }
                Some(crate::config::Owner::Nobody) => None,
                _ => any_claude,
            };
            // A project of its own (a git checkout) only: a group for a folder of projects would otherwise leave a
            // settings file in the parent folder that no session reads. Those get it at the next `seat run` there.
            if let Some(seat) = seat
                && dir.join(".git").exists()
            {
                todo.push((dir, seat));
            }
        }
    }
    for (dir, seat) in todo {
        let resolved = resolve(cfg, seat, &dir);
        match settle_project(cfg, seat, &dir, &resolved) {
            Ok(Some(c)) => notes.push(c.note(resolved.preset.as_deref())),
            Ok(None) => {}
            Err(e) => failed.push(format!("preset not settled in {}: {e:#}", dir.display())),
        }
    }
    (notes, failed)
}

/// Bring `<root>/.claude/settings.local.json` in line for a Claude seat starting in `cwd`: write an `apply = "project"`
/// preset into it, or take back one that no longer applies where it was written from.
pub fn settle_project(
    cfg: &Config,
    seat: &Seat,
    cwd: &Path,
    resolved: &Resolved,
) -> Result<Option<Change>> {
    if seat.agent != Agent::Claude {
        return Ok(None);
    }
    let root = project_root(cwd);
    let record = record_file(&root);
    let as_project = |r: &Resolved| r.preset.is_some() && r.apply == Apply::Project;
    if as_project(resolved) {
        return write_project(&root, cwd, &resolved.settings, &record);
    }
    if !record.exists() {
        return Ok(None);
    }
    let _lock = crate::store::lock(&record)?;
    let Some(w) = crate::store::read_json::<Written>(&record)? else {
        return Ok(None);
    };
    if w.of_another() || as_project(&resolve(cfg, seat, &w.from)) {
        return Ok(None);
    }
    undo(&root, &record, &w)
}

/// What a start in `cwd` would do with the project's settings, without doing it: one line, and whether another config's
/// preset there keeps this one out.
pub fn would_settle(
    seat: &Seat,
    cwd: &Path,
    resolved: &Resolved,
) -> Result<(Option<String>, bool)> {
    if seat.agent != Agent::Claude {
        return Ok((None, false));
    }
    let root = project_root(cwd);
    let file = crate::settings::local_file(&root);
    let old: Option<Written> = crate::store::read_json(&record_file(&root))?;
    let wanted = resolved.preset.is_some() && resolved.apply == Apply::Project;
    let others = old.as_ref().is_some_and(Written::of_another);
    let at = paths::contract(&file);
    if wanted && !others && !contained(&crate::settings::read(&file)?, &resolved.settings) {
        return Ok((Some(format!("the start writes the preset to {at}")), false));
    }
    if !wanted && !others && old.is_some() {
        return Ok((
            Some(format!("a preset written to {at} before may be taken back")),
            false,
        ));
    }
    Ok((None, wanted && others))
}

/// Take a preset out of a project's settings, then off the record. The caller holds the record's lock.
fn undo(root: &Path, record: &Path, w: &Written) -> Result<Option<Change>> {
    let path = crate::settings::local_file(root);
    let mut changed = false;
    if path.try_exists()? {
        let mut s = crate::settings::read(&path)?;
        let before = s.clone();
        crate::settings::take_back(&mut s, &w.writes);
        changed = s != before;
        if changed {
            crate::store::write_json(&path, &s)?;
        }
    }
    std::fs::remove_file(record)?;
    Ok(changed.then_some(Change::TakenBack(path)))
}

/// The presets on record as applied into projects.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// This config's, by the record and the project.
    pub ours: Vec<(PathBuf, PathBuf)>,
    /// Other configs that have one.
    pub configs: Vec<String>,
}

pub fn applied(cfg: &Config) -> Result<Applied> {
    let mut out = Applied::default();
    let records = paths::data_dir().join("preset");
    let entries = match std::fs::read_dir(&records) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        r => r.with_context(|| format!("reading {}", records.display()))?,
    };
    for entry in entries {
        let file = entry?.path();
        if file.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(w) = crate::store::read_json::<Written>(&file)? else {
            continue;
        };
        let here = match &w.config {
            Some(c) => crate::kept::config(c) == crate::kept::Config::This,
            // As when settling: one that doesn't say whose it is counts where this config has a folder.
            None => crate::folders::owner_of(cfg, &w.from).is_some(),
        };
        if here {
            out.ours.push((file, project_root(&w.from)));
        } else {
            out.configs.extend(w.config);
        }
    }
    out.ours.sort();
    Ok(out)
}

/// Take a preset of [`Applied::ours`] out of its project.
pub fn take_out((record, root): &(PathBuf, PathBuf)) -> Result<Option<Change>> {
    let _lock = crate::store::lock(record)?;
    match crate::store::read_json::<Written>(record)? {
        Some(w) => undo(root, record, &w),
        None => Ok(None),
    }
}

/// Merge the preset into the project's local settings, from what was there without the last one. Lists get its items
/// added, as Claude Code combines them across layers, so the rules approved in that file stay. Another config's preset
/// stays: each start and config change of the two would undo the other's.
fn write_project(
    root: &Path,
    from: &Path,
    preset: &Value,
    record: &Path,
) -> Result<Option<Change>> {
    let path = crate::settings::local_file(root);
    let _lock = crate::store::lock(record)?;
    let old: Written = crate::store::read_json(record)?.unwrap_or_default();
    if let Some(by) = old.config.clone().filter(|_| old.of_another()) {
        return Ok(Some(Change::Taken { file: path, by }));
    }
    let mut preset = preset.clone();
    if let Some(o) = preset.as_object_mut() {
        o.remove("hooks");
    }
    let save = |writes: &[Write]| -> Result<()> {
        if writes.is_empty() {
            return match std::fs::remove_file(record) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let w = Written {
            from: from.to_path_buf(),
            config: Some(crate::kept::this_config()),
            writes: writes.to_vec(),
        };
        crate::store::write_json(record, &serde_json::to_value(&w)?)
    };
    // The record lock covers the project's file too: no lock file goes into the project's `.claude` folder.
    let (mine, changed) = crate::settings::own_in(&path, &old.writes, &preset, save)?;
    save(&mine)?; // the folder it was last written for
    Ok(changed.then_some(Change::Written(path)))
}

/// Whether every value the preset sets is already in `settings`, a list's items among others (for drift checks).
pub fn contained(settings: &Value, preset: &Value) -> bool {
    match (settings, preset) {
        (Value::Object(s), Value::Object(p)) => p
            .iter()
            .filter(|(k, _)| *k != "hooks")
            .all(|(k, v)| s.get(k).is_some_and(|sv| contained(sv, v))),
        (Value::Array(s), Value::Array(p)) => p.iter().all(|i| s.contains(i)),
        (a, b) => a == b,
    }
}

/// One layer of settings, lowest precedence first.
pub struct Layer {
    pub name: String,
    pub path: Option<PathBuf>,
    pub settings: Value,
}

/// The layers a seatwise-started session in `dir` gets, lowest precedence first (Claude Code: user < project <
/// local < command line). Layers turned off by the group's `sources` are left out. A layer's file that can't be
/// read is an error that names it: what the session runs with is then unknown.
pub fn layers(
    cfg: &Config,
    seat: &Seat,
    dir: &Path,
    with: &[String],
) -> Result<(Resolved, Vec<Layer>)> {
    let r = resolve(cfg, seat, dir);
    let root = project_root(dir);
    let on = |s: &str| r.sources.as_ref().is_none_or(|v| v.iter().any(|x| x == s));
    let mut out = Vec::new();
    let mut file = |name: &str, path: PathBuf| -> Result<()> {
        if on(name) {
            out.push(Layer {
                name: name.into(),
                settings: crate::store::read_json::<Value>(&path)?.unwrap_or_else(|| json!({})),
                path: Some(path),
            });
        }
        Ok(())
    };
    file("user", crate::settings::file(seat))?;
    file("project", crate::settings::project_file(&root))?;
    file("local", crate::settings::local_file(&root))?;
    if let Some(p) = &r.preset {
        let group = r
            .group
            .as_deref()
            .map(|g| format!(", group {g}"))
            .unwrap_or_default();
        match r.apply {
            Apply::Session => match get(cfg, p) {
                // Each of its profiles, then its own settings, so a value is put down to the one that set it.
                Some(def) => {
                    for prof in &def.profiles {
                        if let Some(v) = crate::plan::settings_of(cfg, prof) {
                            out.push(Layer {
                                name: format!("profile {prof} (preset {p}{group})"),
                                path: None,
                                settings: v,
                            });
                        }
                    }
                    out.push(Layer {
                        name: format!("preset {p}{group}"),
                        path: None,
                        settings: def.extra.clone(),
                    });
                }
                None => out.push(Layer {
                    name: format!("preset {p}{group}"),
                    path: None,
                    settings: r.settings.clone(),
                }),
            },
            Apply::Project => {
                // Written into the local file on start; until then, show it where it will land.
                if let Some(local) = out.iter_mut().find(|l| l.name == "local") {
                    crate::settings::add(&mut local.settings, &r.settings);
                    local.name = format!("local (preset {p}{group})");
                }
            }
        }
    }
    for w in with {
        if let Some(v) = crate::plan::settings_of(cfg, w) {
            out.push(Layer {
                name: format!("--with {w} (profile, this session)"),
                path: None,
                settings: v,
            });
        }
    }
    Ok((r, out))
}

/// Effective values as dotted keys with the layer that set them. Lists are combined across layers, as Claude Code
/// does for permission rules.
pub fn effective(layers: &[Layer]) -> Vec<(String, Value, String)> {
    let mut out: std::collections::BTreeMap<String, (Value, String)> = Default::default();
    fn walk(
        prefix: &str,
        v: &Value,
        layer: &str,
        out: &mut std::collections::BTreeMap<String, (Value, String)>,
    ) {
        match v {
            Value::Object(o) if !o.is_empty() => {
                for (k, v) in o {
                    if prefix.is_empty() && k == "hooks" {
                        continue;
                    }
                    let key = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    walk(&key, v, layer, out);
                }
            }
            Value::Array(new) => {
                let entry = out
                    .entry(prefix.to_string())
                    .or_insert((json!([]), String::new()));
                if let Value::Array(old) = &mut entry.0 {
                    for x in new {
                        if !old.contains(x) {
                            old.push(x.clone());
                        }
                    }
                } else {
                    entry.0 = v.clone();
                }
                entry.1 = if entry.1.is_empty() {
                    layer.to_string()
                } else {
                    format!("{} + {layer}", entry.1)
                };
            }
            _ if !prefix.is_empty() => {
                out.insert(prefix.to_string(), (v.clone(), layer.to_string()));
            }
            _ => {}
        }
    }
    for l in layers {
        walk("", &l.settings, &l.name, &mut out);
    }
    out.into_iter().map(|(k, (v, l))| (k, v, l)).collect()
}

/// What [`explain`] says, as data: `seat explain --json` and what asks about one part of it.
#[derive(Serialize)]
pub struct Explained {
    pub seat: String,
    pub agent: &'static str,
    pub project: String,
    /// Only Claude Code seats have presets.
    #[serde(flatten)]
    pub claude: Option<ExplainedClaude>,
}

#[derive(Serialize)]
pub struct ExplainedClaude {
    pub group: Option<String>,
    pub preset: Option<String>,
    pub preset_note: Option<String>,
    pub apply: &'static str,
    pub sources: Option<Vec<String>>,
    pub fingerprint: String,
    pub layers: Vec<ExplainedLayer>,
    pub effective: Vec<Effective>,
    pub defaults: Vec<Unset>,
}

#[derive(Serialize)]
pub struct ExplainedLayer {
    pub name: String,
    pub path: Option<String>,
    pub exists: bool,
}

/// A setting and the layer that set it.
#[derive(Serialize)]
pub struct Effective {
    pub key: String,
    pub value: Value,
    pub layer: String,
}

/// A setting nobody set that Claude Code has a default for.
#[derive(Serialize)]
pub struct Unset {
    pub key: &'static str,
    pub value: Option<&'static str>,
}

/// What a session of `seat` in `dir` would run with.
pub fn explained(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> Result<Explained> {
    let claude = if seat.agent == Agent::Claude {
        let (r, layers) = layers(cfg, seat, dir, with)?;
        let session = session_settings(cfg, &r, with);
        let eff = effective(&layers);
        Some(ExplainedClaude {
            fingerprint: fingerprint(&session, r.sources.as_deref()),
            defaults: crate::catalog::with_defaults()
                .filter(|e| !eff.iter().any(|(k, _, _)| *k == e.name))
                .map(|e| Unset {
                    key: &e.name,
                    value: e.default.as_deref(),
                })
                .collect(),
            effective: eff
                .into_iter()
                .map(|(key, value, layer)| Effective { key, value, layer })
                .collect(),
            layers: layers
                .iter()
                .map(|l| ExplainedLayer {
                    name: l.name.clone(),
                    path: l.path.as_ref().map(|p| p.display().to_string()),
                    exists: l.path.as_ref().is_some_and(|p| p.exists()),
                })
                .collect(),
            group: r.group,
            preset: r.preset,
            preset_note: r.note,
            apply: r.apply.as_str(),
            sources: r.sources,
        })
    } else {
        None
    };
    Ok(Explained {
        seat: seat.name.clone(),
        agent: seat.agent.as_str(),
        project: project_root(dir).display().to_string(),
        claude,
    })
}

/// The settings a session gets at start (`--settings`): the preset when it applies per session, then `--with`.
fn session_settings(cfg: &Config, r: &Resolved, with: &[String]) -> Value {
    let mut session = if r.apply == Apply::Session {
        r.settings.clone()
    } else {
        json!({})
    };
    for w in with {
        if let Some(v) = crate::plan::settings_of(cfg, w) {
            crate::settings::merge(&mut session, &v);
        }
    }
    session
}

/// `seat explain`: what a session in `dir` would run with, and why.
pub fn explain(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> Result<String> {
    let mut s = format!("seat     {}\n", seat.name);
    s += &format!("project  {}\n", paths::contract(&project_root(dir)));
    if seat.agent != Agent::Claude {
        return Ok(s + "presets apply to Claude Code seats only\n");
    }
    let (r, layers) = layers(cfg, seat, dir, with)?;
    s += &format!(
        "group    {}\n",
        r.group
            .as_deref()
            .unwrap_or("- (no group covers this folder)")
    );
    let preset = match (&r.preset, &r.note) {
        (Some(p), _) => format!("{p} (apply: {})", r.apply.as_str()),
        (None, Some(n)) => format!("- ({n})"),
        (None, None) => "-".into(),
    };
    s += &format!("preset   {preset}\n");
    if let Some(src) = &r.sources {
        s += &format!("sources  {} (others ignored)\n", src.join(", "));
    }
    let session = session_settings(cfg, &r, with);
    s += &format!("print    {}\n", fingerprint(&session, r.sources.as_deref()));
    s += "\nlayers (lowest first):\n";
    for l in &layers {
        let path = l
            .path
            .as_deref()
            .map(|p| {
                let mark = if p.exists() { "" } else { " (none)" };
                format!("  {}{mark}", paths::contract(p))
            })
            .unwrap_or_default();
        s += &format!("  {}{path}\n", l.name);
    }
    let eff = effective(&layers);
    s += "\neffective settings:\n";
    if eff.is_empty() {
        s += "  (Claude Code defaults)\n";
    }
    let width = eff.iter().map(|(k, _, _)| k.len()).max().unwrap_or(0);
    let unset: Vec<&crate::catalog::Entry> = crate::catalog::with_defaults()
        .filter(|e| !eff.iter().any(|(k, _, _)| *k == e.name))
        .collect();
    for (k, v, l) in eff {
        s += &format!("  {k:<width$} = {v}   ← {l}\n");
    }
    for e in unset {
        s += &format!(
            "  {} not set: Claude Code's default {} applies\n",
            e.name,
            e.default.as_deref().unwrap_or_default()
        );
    }
    let mut notes = crate::catalog::check(&session, crate::catalog::Target::Session);
    if r.apply == Apply::Project {
        notes.extend(crate::catalog::check(
            &r.settings,
            crate::catalog::Target::Local,
        ));
    }
    if !notes.is_empty() {
        s += "\nfrom the settings catalog (`seat settings show <key>`):\n";
        s += &crate::catalog::report(&notes);
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(extra: &str) -> Config {
        let text = format!("[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n{extra}");
        let c: Config = toml::from_str(&text).unwrap();
        c.validate().unwrap();
        c
    }

    #[test]
    fn housekeeping_is_light_and_accepts_edits_but_not_commands() {
        let c = cfg("");
        let p = get(&c, "housekeeping").unwrap();
        assert!(p.builtin);
        let s = settings(&c, &p);
        assert_eq!(s["permissions"]["defaultMode"], "acceptEdits");
        assert!(
            s["permissions"].get("allow").is_none(),
            "no standing command permission"
        );
        assert!(all(&c).iter().any(|p| p.name == "housekeeping"));
    }

    #[test]
    fn operations_are_logged_only_when_asked_and_a_preset_can_override() {
        assert!(
            !cfg("").logs_operations(Some("housekeeping")),
            "off by default"
        );
        let seat = "[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n";
        let on: Config = toml::from_str(&format!("log_operations = true\n{seat}")).unwrap();
        assert!(on.logs_operations(None));
        let c: Config = toml::from_str(
            "log_operations = true\n[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n[preset.quiet]\nlog_operations = false\n",
        )
        .unwrap();
        assert!(!c.logs_operations(Some("quiet")));
        assert!(c.logs_operations(Some("housekeeping")));
    }

    #[test]
    fn longest_group_wins_and_disabled_groups_fall_back() {
        let c = cfg(r#"
            [[group]]
            name = "all"
            paths = ["~/code"]
            preset = "build"
            [[group]]
            name = "legacy"
            paths = ["~/code/legacy"]
            preset = "none"
            [[group]]
            name = "off"
            paths = ["~/code/off"]
            preset = "review"
            enabled = false
        "#);
        let h = paths::home();
        let seat = &c.seats[0];
        let r = resolve(&c, seat, &h.join("code/app"));
        assert_eq!(r.preset.as_deref(), Some("build"));
        assert_eq!(r.settings["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(r.settings["model"], "opusplan");
        let r = resolve(&c, seat, &h.join("code/legacy/x"));
        assert_eq!((r.group.as_deref(), r.preset), (Some("legacy"), None));
        let r = resolve(&c, seat, &h.join("code/off"));
        assert_eq!(r.group.as_deref(), Some("all"), "disabled group is skipped");
        assert!(
            resolve(&c, seat, &h.join("codex")).group.is_none(),
            "prefix of a name is not a parent"
        );
    }

    #[test]
    fn same_input_same_fingerprint() {
        let a = json!({ "model": "opus", "env": { "A": "1" } });
        let b: Value = serde_json::from_str(r#"{"env":{"A":"1"},"model":"opus"}"#).unwrap();
        assert_eq!(fingerprint(&a, None), fingerprint(&b, None));
        assert_ne!(
            fingerprint(&a, None),
            fingerprint(&a, Some(&["user".into()]))
        );
    }

    #[test]
    fn effective_shows_the_winning_layer_and_combines_lists() {
        let layers = vec![
            Layer {
                name: "user".into(),
                path: None,
                settings: json!({ "model": "sonnet", "permissions": { "allow": ["Read"] }, "hooks": { "x": 1 } }),
            },
            Layer {
                name: "preset review".into(),
                path: None,
                settings: json!({ "model": "opus", "permissions": { "allow": ["Grep"] } }),
            },
        ];
        let eff = effective(&layers);
        assert_eq!(
            eff,
            vec![
                ("model".into(), json!("opus"), "preset review".into()),
                (
                    "permissions.allow".into(),
                    json!(["Read", "Grep"]),
                    "user + preset review".into()
                ),
            ]
        );
    }

    #[test]
    fn contained_detects_drift() {
        let p = json!({ "model": "opus", "permissions": { "defaultMode": "plan" } });
        assert!(contained(
            &json!({ "model": "opus", "x": 1, "permissions": { "defaultMode": "plan", "allow": [] } }),
            &p
        ));
        assert!(!contained(&json!({ "model": "sonnet" }), &p));
    }
}
