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
use anyhow::Result;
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
            crate::plan::merge(&mut s, &v);
        }
    }
    merge_deep(&mut s, &p.extra);
    s
}

/// Like `plan::merge`, but nested objects (e.g. `permissions`) are merged at every level. Hooks are never touched.
pub fn merge_deep(into: &mut Value, add: &Value) {
    if !into.is_object() {
        *into = json!({});
    }
    let (Some(dst), Some(src)) = (into.as_object_mut(), add.as_object()) else {
        return;
    };
    for (k, v) in src {
        if k == "hooks" {
            continue;
        }
        match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => merge_deep(old, v),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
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

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Add one hook entry to a session's `--settings`, after any that are already there for the event.
pub fn add_hook(session: &mut Value, event: &str, entry: Value) {
    match session["hooks"][event].as_array_mut() {
        Some(list) => list.push(entry),
        None => session["hooks"][event] = Value::Array(vec![entry]),
    }
}

/// One write of a preset into a project's local settings: what it put in, and what was in those places before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Write {
    added: Value,
    before: Value,
}

/// What seatwise's preset changed in one project's `settings.local.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Written {
    /// The folder it was written for: the preset is taken back once it no longer applies there as `project`.
    from: PathBuf,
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

/// What a start did to the project's local settings.
pub enum Change {
    Written(PathBuf),
    TakenBack(PathBuf),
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
            Ok(Some(Change::Written(f))) => notes.push(format!(
                "preset '{}' written to {}",
                resolved.preset.as_deref().unwrap_or_default(),
                paths::contract(&f)
            )),
            Ok(Some(Change::TakenBack(f))) => notes.push(format!(
                "preset taken back from {}: it no longer applies there",
                paths::contract(&f)
            )),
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
        let changed = write_project(&root, cwd, &resolved.settings, &record)?;
        return Ok(changed.map(Change::Written));
    }
    if !record.exists() {
        return Ok(None);
    }
    let _lock = crate::store::lock(&record)?;
    let Some(w) = crate::store::read_json::<Written>(&record)? else {
        return Ok(None);
    };
    if as_project(&resolve(cfg, seat, &w.from)) {
        return Ok(None);
    }
    let path = local_settings(&root);
    let mut changed = false;
    if path.try_exists()? {
        let mut s = crate::store::read_settings(&path)?;
        let before = s.clone();
        take_back(&mut s, &w.writes);
        changed = s != before;
        if changed {
            crate::store::write_json(&path, &s)?;
        }
    }
    std::fs::remove_file(&record)?;
    Ok(changed.then_some(Change::TakenBack(path)))
}

fn local_settings(root: &Path) -> PathBuf {
    root.join(".claude").join("settings.local.json")
}

/// Merge the preset into the project's local settings, from what was there without the last one. Lists get its items
/// added, as Claude Code combines them across layers, so the rules approved in that file stay. Returns the file if it
/// changed.
fn write_project(
    root: &Path,
    from: &Path,
    preset: &Value,
    record: &Path,
) -> Result<Option<PathBuf>> {
    let path = local_settings(root);
    let _lock = crate::store::lock(record)?;
    let old: Written = crate::store::read_json(record)?.unwrap_or_default();
    let now = crate::store::read_settings(&path)?;
    let mut base = now.clone();
    take_back(&mut base, &old.writes);
    let mut preset = preset.clone();
    if let Some(o) = preset.as_object_mut() {
        o.remove("hooks");
    }
    let added = crate::sandbox::missing(&base, &preset);
    let mut s = base.clone();
    crate::sandbox::add(&mut s, &preset);
    let new = (!added.is_null()).then(|| Write {
        before: before_of(&base, &added),
        added,
    });
    let mut w = Written {
        from: from.to_path_buf(),
        writes: new.iter().cloned().collect(),
    };
    let changed = s != now;
    if changed {
        // On record before it is written, together with what it replaces.
        w.writes
            .extend(old.writes.into_iter().filter(|o| Some(o) != new.as_ref()));
        crate::store::write_json(record, &serde_json::to_value(&w)?)?;
        crate::store::write_json(&path, &s)?;
        w.writes.truncate(usize::from(new.is_some()));
    }
    if w.writes.is_empty() {
        match std::fs::remove_file(record) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    } else {
        crate::store::write_json(record, &serde_json::to_value(&w)?)?;
    }
    Ok(changed.then_some(path))
}

/// What `have` holds in the places `added` is about to change.
fn before_of(have: &Value, added: &Value) -> Value {
    let (Some(h), Some(a)) = (have.as_object(), added.as_object()) else {
        return have.clone();
    };
    a.iter()
        .filter_map(|(k, v)| h.get(k).map(|x| (k.clone(), before_of(x, v))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Undo writes, newest first. A value changed since stays as it is.
fn take_back(settings: &mut Value, writes: &[Write]) {
    for w in writes {
        undo(settings, &w.added, &w.before);
    }
}

fn undo(from: &mut Value, added: &Value, before: &Value) {
    let (Some(dst), Some(src)) = (from.as_object_mut(), added.as_object()) else {
        return;
    };
    for (k, a) in src {
        let was = before.get(k);
        let Some(now) = dst.get_mut(k) else {
            continue;
        };
        match (now, a) {
            (now @ Value::Object(_), Value::Object(_)) if was.is_none_or(Value::is_object) => {
                undo(now, a, was.unwrap_or(&Value::Null));
                if was.is_none() && now.as_object().is_some_and(|o| o.is_empty()) {
                    dst.remove(k);
                }
            }
            (Value::Array(now), Value::Array(items)) if was.is_none_or(Value::is_array) => {
                now.retain(|i| !items.contains(i));
                if was.is_none() && now.is_empty() {
                    dst.remove(k);
                }
            }
            (now, a) if now == a => match was {
                Some(v) => *now = v.clone(),
                None => {
                    dst.remove(k);
                }
            },
            _ => {}
        }
    }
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
/// local < command line). Layers turned off by the group's `sources` are left out.
pub fn layers(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> (Resolved, Vec<Layer>) {
    let r = resolve(cfg, seat, dir);
    let root = project_root(dir);
    let on = |s: &str| r.sources.as_ref().is_none_or(|v| v.iter().any(|x| x == s));
    let mut out = Vec::new();
    let mut file = |name: &str, path: PathBuf| {
        if on(name) {
            out.push(Layer {
                name: name.into(),
                settings: read_json(&path).unwrap_or_else(|| json!({})),
                path: Some(path),
            });
        }
    };
    file("user", seat.config_dir().join("settings.json"));
    file("project", root.join(".claude").join("settings.json"));
    file("local", root.join(".claude").join("settings.local.json"));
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
                    crate::sandbox::add(&mut local.settings, &r.settings);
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
    (r, out)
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
pub fn explained(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> Explained {
    let claude = (seat.agent == Agent::Claude).then(|| {
        let (r, layers) = layers(cfg, seat, dir, with);
        let session = session_settings(cfg, &r, with);
        let eff = effective(&layers);
        ExplainedClaude {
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
        }
    });
    Explained {
        seat: seat.name.clone(),
        agent: seat.agent.as_str(),
        project: project_root(dir).display().to_string(),
        claude,
    }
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
            crate::plan::merge(&mut session, &v);
        }
    }
    session
}

/// `seat explain`: what a session in `dir` would run with, and why.
pub fn explain(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> String {
    let (r, layers) = layers(cfg, seat, dir, with);
    let mut s = format!("seat     {}\n", seat.name);
    s += &format!("project  {}\n", paths::contract(&project_root(dir)));
    if seat.agent != Agent::Claude {
        return s + "presets apply to Claude Code seats only\n";
    }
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
    s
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
