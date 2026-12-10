//! The Skill listing budget (`skillListingBudgetFraction`): the share of the context window Claude Code gives to the
//! names and descriptions of the Skills it can pick by itself. This module finds the value that applies, the Skills
//! a session would list, and estimates whether they fit. It only reads; nothing here writes a settings file.
//!
//! The estimate is deliberately simple and errs low: it counts the seat's own Skills, its enabled plugins' Skills
//! and the project's, each as its name plus its description (capped at `skillListingMaxDescChars`), against the
//! budget of a 200K-token window at about four characters a token. Claude Code's bundled Skills and commands also
//! take room, so a listing estimated over the budget is very likely cut short.

use crate::catalog;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const KEY: &str = "skillListingBudgetFraction";
/// Claude Code's default share.
pub const DEFAULT: f64 = 0.01;
/// Above this the sentinel warns about the context it takes.
pub const HIGH: f64 = 0.05;
/// The window the estimate assumes, in tokens, and characters per token.
const WINDOW_TOKENS: f64 = 200_000.0;
const CHARS_PER_TOKEN: f64 = 4.0;
/// Claude Code's default cap on one description (`skillListingMaxDescChars`).
const DESC_CHARS: usize = 1536;
/// Per Skill: the line's punctuation and spacing.
const OVERHEAD: usize = 8;
/// Bounds on what is read.
const MAX_SKILLS: usize = 1000;
const MAX_READ: u64 = 16 << 10;

/// One Skill as the listing would show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description_chars: usize,
}

/// The value as written somewhere, checked.
#[derive(Debug, Clone, PartialEq)]
pub enum Budget {
    /// Not set: Claude Code's default.
    Default,
    Set(f64),
    /// Set, but not a number greater than 0 and at most 1: the text says what it is.
    Invalid(String),
}

impl Budget {
    pub fn of(settings: &Value) -> Budget {
        match settings.get(KEY) {
            None | Some(Value::Null) => Budget::Default,
            Some(v) => {
                let entry = catalog::lookup(KEY).expect("in the catalog");
                match catalog::number_of(entry, v) {
                    Some(n) if !entry.out_of_range(n) => Budget::Set(n),
                    _ => Budget::Invalid(v.to_string()),
                }
            }
        }
    }

    /// The share that applies (the default when unset or invalid: Claude Code ignores a bad value).
    pub fn fraction(&self) -> f64 {
        match self {
            Budget::Set(n) => *n,
            _ => DEFAULT,
        }
    }
}

/// The characters the listing gets at this share.
pub fn budget_chars(fraction: f64) -> usize {
    (fraction * WINDOW_TOKENS * CHARS_PER_TOKEN) as usize
}

/// The characters these Skills take in the listing.
pub fn listing_chars(skills: &[Skill], desc_cap: usize) -> usize {
    skills
        .iter()
        .map(|s| s.name.chars().count() + s.description_chars.min(desc_cap) + OVERHEAD)
        .sum()
}

/// `description:` from a SKILL.md front matter (a plain value, or a `>`/`|` block), and the `name:` if given.
fn front_matter(text: &str) -> (Option<String>, usize) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, 0);
    }
    let mut name = None;
    let mut desc = 0usize;
    let mut block = false;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if block {
            if line.starts_with([' ', '\t']) || line.trim().is_empty() {
                desc += line.trim().chars().count() + 1;
                continue;
            }
            block = false;
        }
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().trim_matches(['"', '\'']).to_string());
        } else if let Some(v) = line.strip_prefix("description:") {
            let v = v.trim();
            if matches!(v, ">" | "|" | ">-" | "|-" | "") {
                block = true;
            } else {
                desc = v.trim_matches(['"', '\'']).chars().count();
            }
        }
    }
    (name, desc)
}

/// Every SKILL.md under `dir`, down to three folders deep (plugins group their Skills in folders).
fn skill_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if out.len() >= MAX_SKILLS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            let file = p.join("SKILL.md");
            if file.is_file() {
                out.push(file);
            } else if depth > 1 {
                skill_files(&p, depth - 1, out);
            }
        }
    }
}

fn read_skill(file: &Path) -> Option<Skill> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(MAX_READ)
        .read_to_string(&mut text)
        .ok()?;
    let (name, description_chars) = front_matter(&text);
    let name = name.filter(|n| !n.is_empty()).or_else(|| {
        file.parent()?
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    })?;
    Some(Skill {
        name,
        description_chars,
    })
}

/// A JSON file the listing depends on: missing reads as nothing, one that can't be read or parsed is an error that
/// names it (a listing counted from an empty file would only guess).
fn read_json(path: &Path) -> anyhow::Result<Value> {
    Ok(crate::store::read_json(path)?.unwrap_or_default())
}

/// The install folders of the plugins `settings` turn on (`enabledPlugins`), from the seat's plugin list.
fn plugin_dirs(config_dir: &Path, enabled: &[&Value]) -> anyhow::Result<Vec<PathBuf>> {
    let list = read_json(&config_dir.join("plugins/installed_plugins.json"))?;
    let on = |id: &str| {
        let mut state = None;
        for e in enabled {
            if let Some(b) = e.get(id).and_then(Value::as_bool) {
                state = Some(b);
            }
        }
        state == Some(true)
    };
    let mut out = Vec::new();
    for (id, installs) in list["plugins"].as_object().into_iter().flatten() {
        if !on(id) {
            continue;
        }
        // Several installs of one plugin (other scopes or projects): the listing has it once.
        if let Some(path) = installs
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|i| i["installPath"].as_str())
        {
            out.push(PathBuf::from(path));
        }
    }
    Ok(out)
}

/// The Skills a session of this seat would list in `project` (or anywhere, without one): the seat's own, its
/// enabled plugins', and the project's. A settings file or the plugin list that can't be read is an error naming it.
pub fn skills(config_dir: &Path, project: Option<&Path>) -> anyhow::Result<Vec<Skill>> {
    let user = read_json(&crate::settings::in_config(config_dir))?;
    let mut enabled = vec![&user["enabledPlugins"]];
    let (shared, local) = match project {
        Some(root) => (
            read_json(&crate::settings::project_file(root))?,
            read_json(&crate::settings::local_file(root))?,
        ),
        None => (Value::Null, Value::Null),
    };
    enabled.push(&shared["enabledPlugins"]);
    enabled.push(&local["enabledPlugins"]);
    let mut files = Vec::new();
    skill_files(&config_dir.join("skills"), 1, &mut files);
    for dir in plugin_dirs(config_dir, &enabled)? {
        skill_files(&dir.join("skills"), 3, &mut files);
    }
    if let Some(root) = project {
        skill_files(&root.join(".claude/skills"), 1, &mut files);
    }
    let mut out: Vec<Skill> = files.iter().filter_map(|f| read_skill(f)).collect();
    out.truncate(MAX_SKILLS);
    Ok(out)
}

/// The seat's own value as a person reads it: `0.02 of the context (settings.json)`, or Claude Code's default.
pub fn label(config_dir: &Path) -> String {
    let user = match read_json(&crate::settings::in_config(config_dir)) {
        Ok(v) => v,
        Err(e) => return format!("unknown: {e:#}"),
    };
    match Budget::of(&user) {
        Budget::Default => format!("not set (Claude Code's default {DEFAULT})"),
        Budget::Set(n) => format!("{n} of the context ({KEY} in settings.json)"),
        Budget::Invalid(v) => format!("{v} is not valid; Claude Code uses {DEFAULT} (seat doctor)"),
    }
}

/// How a listing fits its budget.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    pub skills: usize,
    pub needed: usize,
    pub budget: usize,
}

impl Fit {
    pub fn over(&self) -> bool {
        self.needed > self.budget
    }
    /// The smallest of 0.02, 0.03, 0.05 that would hold it, if one does.
    pub fn enough(&self) -> Option<f64> {
        [0.02, 0.03, 0.05]
            .into_iter()
            .find(|f| budget_chars(*f) >= self.needed)
    }
}

pub fn fit(skills: &[Skill], fraction: f64, desc_cap: Option<usize>) -> Fit {
    Fit {
        skills: skills.len(),
        needed: listing_chars(skills, desc_cap.unwrap_or(DESC_CHARS)),
        budget: budget_chars(fraction),
    }
}

/// `skillListingMaxDescChars` when settings give a usable one.
pub fn desc_cap(settings: &Value) -> Option<usize> {
    settings
        .get("skillListingMaxDescChars")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_value_is_read_and_checked() {
        assert_eq!(Budget::of(&json!({})), Budget::Default);
        assert_eq!(Budget::of(&json!({ KEY: 0.02 })), Budget::Set(0.02));
        assert_eq!(Budget::of(&json!({ KEY: 1 })), Budget::Set(1.0));
        for bad in [
            json!(0),
            json!(-0.1),
            json!(1.5),
            json!("0.02"),
            json!(true),
            json!([0.02]),
        ] {
            assert!(
                matches!(Budget::of(&json!({ KEY: bad.clone() })), Budget::Invalid(_)),
                "{bad}"
            );
        }
        assert_eq!(Budget::Invalid("0".into()).fraction(), DEFAULT);
    }

    #[test]
    fn front_matter_gives_the_description_length() {
        let (n, d) = front_matter("---\nname: review\ndescription: Reviews code\n---\nbody");
        assert_eq!((n.as_deref(), d), (Some("review"), 12));
        let (_, d) = front_matter("---\ndescription: >\n  two\n  lines\nother: x\n---\n");
        assert_eq!(d, 10);
        assert_eq!(front_matter("no front matter"), (None, 0));
    }

    #[test]
    fn many_long_descriptions_overflow_the_default_and_fit_a_larger_one() {
        let many: Vec<Skill> = (0..40)
            .map(|i| Skill {
                name: format!("skill-{i}"),
                description_chars: 400,
            })
            .collect();
        let f = fit(&many, DEFAULT, None);
        assert!(f.over(), "{f:?}");
        assert_eq!(f.enough(), Some(0.03));
        assert!(!fit(&many[..5], DEFAULT, None).over());
        // The cap on one description bounds what a Skill can take.
        assert!(fit(&many, DEFAULT, Some(100)).needed < f.needed);
    }

    #[test]
    fn a_damaged_settings_file_is_named_not_read_as_unset() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("settings.json"), "{ not json").unwrap();
        let l = label(tmp.path());
        assert!(
            l.starts_with("unknown: ") && l.contains("settings.json is damaged"),
            "{l}"
        );
        let e = skills(tmp.path(), None).unwrap_err();
        assert!(
            format!("{e:#}").contains("settings.json is damaged"),
            "{e:#}"
        );
        std::fs::remove_file(tmp.path().join("settings.json")).unwrap();
        assert!(label(tmp.path()).starts_with("not set"));
    }

    #[test]
    fn skills_come_from_the_seat_its_enabled_plugins_and_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let seat = tmp.path().join("seat");
        let project = tmp.path().join("proj");
        let skill = |dir: &Path, name: &str| {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(
                dir.join(name).join("SKILL.md"),
                format!("---\nname: {name}\ndescription: does {name}\n---\n"),
            )
            .unwrap();
        };
        skill(&seat.join("skills"), "mine");
        let plugin = seat.join("plugins/cache/m/p/1.0");
        skill(&plugin.join("skills/group"), "deep");
        let off = seat.join("plugins/cache/m/q/1.0");
        skill(&off.join("skills"), "off");
        std::fs::write(
            seat.join("plugins/installed_plugins.json"),
            json!({ "version": 2, "plugins": {
                "p@m": [{ "scope": "user", "installPath": plugin }],
                "q@m": [{ "scope": "user", "installPath": off }],
            }})
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            seat.join("settings.json"),
            json!({ "enabledPlugins": { "p@m": true, "q@m": false } }).to_string(),
        )
        .unwrap();
        skill(&project.join(".claude/skills"), "proj");
        let names: Vec<String> = skills(&seat, Some(&project))
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["mine", "deep", "proj"]);
        assert_eq!(skills(&seat, None).unwrap().len(), 2);
    }
}
