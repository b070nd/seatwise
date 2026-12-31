//! Moving setup between config folders without giving up isolation: copies, never links. `seat add --from` leaves
//! out the other seat's login, history and guard hooks; `share` copies what you put in the shared folder.
//! - `share`: items from one shared folder copied into chosen seats on every start (skills, agents, ...).
//! - `seat add --from`: a new seat starts with a copy of another seat's setup.

use crate::config::{Config, Seat};
use crate::folders;
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Copy `src` (a file or folder) to `dst`, writing only files whose content differs. Returns how many were written.
/// Files in `dst` that `src` doesn't have are left alone.
pub fn copy_tree(src: &Path, dst: &Path) -> Result<usize> {
    let meta = fs::symlink_metadata(src).with_context(|| format!("reading {}", src.display()))?;
    if meta.is_dir() {
        let mut n = 0;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            n += copy_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(n);
    }
    let data = fs::read(src).with_context(|| format!("reading {}", src.display()))?;
    if fs::read(dst).is_ok_and(|old| old == data) {
        return Ok(0);
    }
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::store::write(dst, data)?;
    Ok(1)
}

/// What isn't a seat's to read from or write to on another's behalf.
struct Bounds {
    /// The seats that may.
    seats: Vec<String>,
    foreign: Vec<(String, Vec<String>)>,
}

impl Bounds {
    fn of(cfg: &Config, seats: &[&str]) -> Self {
        let place = |p: &Path| folders::key(&folders::normalize(p, &crate::paths::home()));
        let own = "seatwise's own files".to_string();
        let mut foreign = vec![
            (own.clone(), place(&crate::paths::data_dir())),
            (own, place(&crate::paths::config_file())),
        ];
        for s in cfg.seats.iter().filter(|s| !seats.contains(&&*s.name)) {
            foreign.push((format!("seat '{}'", s.name), place(&s.config_dir())));
            if s.agent == crate::config::Agent::Claude {
                let data = crate::desktop::data_dir_or_default(s);
                foreign.push((format!("seat '{}'", s.name), place(&data)));
            }
        }
        Bounds {
            seats: seats.iter().map(|s| s.to_string()).collect(),
            foreign,
        }
    }

    /// Whose `path` is, when it is none of the seats'. `base` is a folder they may use, whatever lies around it.
    fn whose(&self, cfg: &Config, path: &Path, base: &[String]) -> Option<String> {
        let home = crate::paths::home();
        let end = folders::normalize(path, &home);
        let at = folders::key(&end);
        let inside = at.starts_with(base);
        if let Some((w, _)) = self
            .foreign
            .iter()
            // A seat's folder can lie in another's: the inner one counts.
            .find(|(_, p)| at.starts_with(p) && !(inside && base.len() > p.len()))
        {
            return Some(w.clone());
        }
        if inside && !self.nested(cfg, &end, base) {
            return None;
        }
        match folders::owner_of(cfg, &end)? {
            crate::config::Owner::Seat(s) if !self.seats.iter().any(|n| n == s) => {
                Some(format!("a folder of seat '{s}'"))
            }
            crate::config::Owner::Nobody => Some("a folder closed to every seat".into()),
            _ => None,
        }
    }

    /// Whether the config has a folder of its own for `end`, inside `base`: the inner one counts there too.
    fn nested(&self, cfg: &Config, end: &Path, base: &[String]) -> bool {
        folders::folder_of(cfg, end).is_some_and(|f| {
            let f = folders::normalize(&crate::paths::from_home(&f.path), &crate::paths::home());
            folders::key(&f).len() > base.len()
        })
    }
}

/// Refuse a setup with a link in it that would bring the new seat `to` a login, history or what isn't `from`'s.
pub fn check_setup(cfg: &Config, from: &Seat, to: &str) -> Result<()> {
    let place = |p: &Path| folders::key(&folders::normalize(p, &crate::paths::home()));
    let bounds = Bounds::of(cfg, &[&from.name, to]);
    let base = place(&from.config_dir());
    let mut left: Vec<PathBuf> = SETUP_ITEMS
        .iter()
        .map(|i| from.config_dir().join(i))
        .collect();
    while let Some(at) = left.pop() {
        let Ok(meta) = fs::symlink_metadata(&at) else {
            continue;
        };
        if meta.is_dir() {
            for entry in fs::read_dir(&at)? {
                left.push(entry?.path());
            }
        } else if meta.is_symlink() {
            let end = place(&at);
            let private = crate::config::NOT_SHAREABLE
                .iter()
                .filter(|n| at != from.config_dir().join(n))
                .find(|n| end.starts_with(&place(&from.config_dir().join(n))))
                .map(|n| format!("seat '{}'s {n}", from.name));
            if let Some(whose) = private.or_else(|| bounds.whose(cfg, &at, &base)) {
                bail!(
                    "{} leads to {whose}, so the setup isn't copied: replace the link with a file of its own",
                    at.display()
                );
            }
        }
    }
    Ok(())
}

/// [`copy_tree`] into a seat's folder, refused when a link in there would take a file to the seat's login, history or
/// guard hooks, or to what isn't the seat's: another seat's folders, one closed to every seat, seatwise's own files.
pub fn copy_to_seat(cfg: &Config, seat: &Seat, src: &Path, dst: &Path) -> Result<usize> {
    let real = |p: &Path| folders::normalize(p, &crate::paths::home());
    let place = |p: &Path| folders::key(&real(p));
    let base = place(&seat.config_dir());
    let bounds = Bounds::of(cfg, &[&seat.name]);
    // By where the item lies, not by where a link in its place leads.
    let source = place(src.parent().unwrap_or(src));
    let own: Vec<_> = crate::config::NOT_SHAREABLE
        .iter()
        .map(|n| (n, place(&seat.config_dir().join(n))))
        .collect();
    let mut left = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((src, dst)) = left.pop() {
        if fs::symlink_metadata(&src).is_ok_and(|m| m.is_dir()) {
            for entry in fs::read_dir(&src)? {
                let name = entry?.file_name();
                left.push((src.join(&name), dst.join(&name)));
            }
        } else {
            // Where the content comes from: a link can lead out of the shared folder to another seat's file, and
            // another seat's project can lie in it.
            let from = real(&src);
            if (!folders::key(&from).starts_with(&source) || bounds.nested(cfg, &from, &source))
                && let Some(whose) = bounds.whose(cfg, &src, &source)
            {
                if folders::key(&from).starts_with(&source) {
                    bail!(
                        "{} is in {whose}, so it isn't copied: keep that project outside the shared folder",
                        src.display()
                    );
                }
                bail!(
                    "{} leads to {whose}, so it isn't copied: replace the link with a file of its own",
                    src.display()
                );
            }
            // Where the write goes: also through a link whose end isn't there yet.
            let end = crate::store::target(&dst);
            let at = folders::key(&real(&end));
            let whose = bounds.whose(cfg, &end, &base);
            if let Some(whose) = whose {
                bail!(
                    "{} leads to {whose}, so nothing is copied there: replace the link with a folder of its own",
                    dst.display()
                );
            }
            if let Some((name, _)) = own.iter().find(|(_, p)| at.starts_with(p)) {
                bail!(
                    "{} leads to the seat's {name}, which is never written from elsewhere",
                    dst.display()
                );
            }
        }
    }
    copy_tree(src, dst)
}

/// Copy what of `src` isn't at `dst` yet. What is there and differs stays and goes into `kept`.
fn copy_missing(src: &Path, dst: &Path, kept: &mut Vec<PathBuf>) -> Result<()> {
    let is_dir = |p: &Path| fs::symlink_metadata(p).map(|m| m.is_dir());
    let there = is_dir(dst);
    if is_dir(src)? && !matches!(there, Ok(false)) {
        for entry in fs::read_dir(src)? {
            let name = entry?.file_name();
            copy_missing(&src.join(&name), &dst.join(&name), kept)?;
        }
        return Ok(());
    }
    match there {
        Err(e) if e.kind() == ErrorKind::NotFound => copy_tree(src, dst).map(|_| ()),
        Err(e) => Err(e).with_context(|| format!("reading {}", dst.display())),
        Ok(_) => {
            let same =
                src.is_file() && fs::read(dst).is_ok_and(|d| fs::read(src).is_ok_and(|s| s == d));
            if !same {
                kept.push(dst.to_path_buf());
            }
            Ok(())
        }
    }
}

/// Skills that tools leave in the agents' global folders (`~/.claude/skills`, `~/.agents/skills`): no seat reads them.
/// Copies each into the shared folder (as `skills/<name>`) and returns the `share` items that name them.
pub fn adopt(cfg: &Config) -> Result<Vec<String>> {
    let home = crate::paths::home();
    let mut items = Vec::new();
    for root in [home.join(".claude/skills"), home.join(".agents/skills")] {
        for entry in fs::read_dir(&root).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            // A skill may be a link into the tool's own folder: copy what it points at.
            let src = dunce::canonicalize(entry.path())?;
            copy_tree(&src, &cfg.shared_dir().join("skills").join(&name))?;
            let item = format!("skills/{name}");
            if !items.contains(&item) {
                items.push(item);
            }
        }
    }
    Ok(items)
}

/// Bring a seat's `share` items up to date from the shared folder. Returns notes for the user.
pub fn apply(cfg: &Config, seat: &Seat) -> Result<Vec<String>> {
    let shared = cfg.shared_dir();
    let mut notes = Vec::new();
    for item in &seat.share {
        let src = shared.join(item);
        if !src.exists() {
            notes.push(format!(
                "shared item '{item}' is missing from {}",
                shared.display()
            ));
            continue;
        }
        let n = copy_to_seat(cfg, seat, &src, &seat.config_dir().join(item))?;
        if n > 0 {
            notes.push(format!(
                "updated {n} file(s) of shared '{item}' for seat '{}'",
                seat.name
            ));
        }
    }
    Ok(notes)
}

/// What `seat add --from` copies: setup, not identity. No login, history, sessions or caches.
pub const SETUP_ITEMS: [&str; 7] = [
    "settings.json",
    "CLAUDE.md",
    "skills",
    "agents",
    "commands",
    "output-styles",
    "plugins",
];

/// Copy `from`'s setup into `to`'s config folder. Paths that point into `from`'s folder (plugin install
/// paths, a status line script) are rewritten to `to`'s, and `from`'s guard hooks and seatwise status line are
/// dropped. What belongs to `from`'s login or state stays behind and is named in [`Copied::left_out`]. An adopted
/// folder keeps what it has ([`Copied::kept`]); `has_settings`: its settings.json is its own, not one just made.
pub fn copy_setup(from: &Seat, to: &Seat, has_settings: bool) -> Result<Copied> {
    let (src, dst) = (from.config_dir(), to.config_dir());
    let mut done = Copied::default();
    let mut kept = Vec::new();
    let rewrite = |text: &str| {
        let mut out = text.to_string();
        for (a, b) in path_spellings(&src).into_iter().zip(path_spellings(&dst)) {
            out = out.replace(&a, &b);
        }
        out
    };
    for item in SETUP_ITEMS {
        let source = src.join(item);
        if !source.exists() {
            continue;
        }
        match item {
            // Cleaned before it is written, so the login is never in the new folder, not even briefly.
            "settings.json" => {
                if has_settings {
                    kept.push(dst.join(item));
                    continue;
                }
                if !copy_settings(&source, &dst.join(item), &rewrite, &mut done.left_out)? {
                    continue;
                }
            }
            // `plugins/data` is what plugins saved for themselves while they ran.
            "plugins" => {
                // Its records and files belong together, so two seats' aren't mixed.
                if dst.join(item).symlink_metadata().is_ok() {
                    kept.push(dst.join(item));
                    continue;
                }
                for entry in fs::read_dir(&source)? {
                    let name = entry?.file_name();
                    if name == "data" {
                        done.left_out.push("plugins/data".into());
                    } else {
                        copy_tree(&source.join(&name), &dst.join(item).join(&name))?;
                    }
                }
            }
            _ => {
                copy_missing(&source, &dst.join(item), &mut kept)?;
            }
        }
        done.items.push(item.to_string());
    }
    done.kept = kept
        .iter()
        .map(|p| {
            let parts = p.strip_prefix(&dst).unwrap_or(p).iter();
            let parts: Vec<_> = parts.map(|c| c.to_string_lossy()).collect();
            parts.join("/")
        })
        .collect();
    done.kept.sort();
    if done.items.iter().any(|i| i == "plugins")
        && let Ok(rd) = fs::read_dir(dst.join("plugins"))
    {
        for e in rd.flatten() {
            let file = e.path();
            if file.extension().is_some_and(|x| x == "json")
                && let Ok(text) = fs::read_to_string(&file)
                && rewrite(&text) != text
            {
                crate::store::write(&file, rewrite(&text))?;
            }
        }
    }
    Ok(done)
}

/// What [`copy_setup`] did, by name only.
#[derive(Default)]
pub struct Copied {
    pub items: Vec<String>,
    pub left_out: Vec<String>,
    /// Already in the folder, and left as it is.
    pub kept: Vec<String>,
}

/// Settings that sign a session in, or say which account it must be.
const LOGIN_SETTINGS: [&str; 5] = [
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "forceLoginMethod",
    "forceLoginOrgUUID",
];

/// Copy a settings file without what belongs to the login. One that doesn't read as settings can't be cleaned, so it
/// isn't copied: returns whether it was.
fn copy_settings(
    src: &Path,
    dst: &Path,
    rewrite: &dyn Fn(&str) -> String,
    left_out: &mut Vec<String>,
) -> Result<bool> {
    let text = fs::read_to_string(src).with_context(|| format!("reading {}", src.display()))?;
    let text = rewrite(&text);
    let Ok(serde_json::Value::Object(mut map)) = serde_json::from_str(&text) else {
        left_out.push("settings.json (not copied: it isn't a JSON object)".into());
        return Ok(false);
    };
    let before = serde_json::Value::Object(map.clone());
    for key in LOGIN_SETTINGS {
        if map.remove(key).is_some() {
            left_out.push(key.into());
        }
    }
    if let Some(env) = map.get_mut("env").and_then(|v| v.as_object_mut()) {
        env.retain(|name, _| {
            let keep = !crate::launch::is_login_var(name);
            if !keep {
                left_out.push(format!("env.{name}"));
            }
            keep
        });
    }
    let mut v = serde_json::Value::Object(map);
    crate::claude::remove_hooks(&mut v);
    crate::statusline::remove(&mut v);
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    if v == before {
        crate::store::write(dst, text)?;
    } else {
        crate::store::write_json(dst, &v)?;
    }
    Ok(true)
}

/// A folder path as it may appear in Claude Code's files: plain, and JSON-escaped (Windows backslashes).
fn path_spellings(p: &Path) -> Vec<String> {
    let plain = p.display().to_string();
    let escaped = plain.replace('\\', "\\\\");
    if escaped == plain {
        vec![plain]
    } else {
        vec![escaped, plain]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(name: &str, dir: &Path) -> Seat {
        Seat {
            name: name.into(),
            config_dir: dir.display().to_string(),
            ..Seat::default()
        }
    }

    #[test]
    fn copies_only_what_changed() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        fs::create_dir_all(src.join("a/b")).unwrap();
        fs::write(src.join("a/b/x.md"), "x").unwrap();
        fs::write(src.join("a/y.md"), "y").unwrap();
        fs::create_dir_all(dst.join("a")).unwrap();
        fs::write(dst.join("a/own.md"), "mine").unwrap();
        assert_eq!(copy_tree(&src.join("a"), &dst.join("a")).unwrap(), 2);
        assert_eq!(copy_tree(&src.join("a"), &dst.join("a")).unwrap(), 0);
        assert_eq!(fs::read_to_string(dst.join("a/own.md")).unwrap(), "mine");
    }

    #[test]
    fn setup_copy_does_not_carry_the_status_line_with_the_other_seats_name() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join(".claude-a"), t.path().join(".claude-b"));
        fs::create_dir_all(&a).unwrap();
        let settings = serde_json::json!({
            "statusLine": { "type": "command", "command": "/bin/seat statusline --seat a --then 'bar'" }
        });
        fs::write(a.join("settings.json"), settings.to_string()).unwrap();
        copy_setup(&seat("a", &a), &seat("b", &b), false).unwrap();
        let copied: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(b.join("settings.json")).unwrap()).unwrap();
        assert_eq!(copied["statusLine"]["command"], "bar");
    }

    #[test]
    fn setup_copy_rewrites_paths_and_drops_hooks() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join(".claude-a"), t.path().join(".claude-b"));
        fs::create_dir_all(a.join("plugins")).unwrap();
        fs::create_dir_all(a.join("projects/p")).unwrap();
        fs::write(a.join(".claude.json"), "{}").unwrap();
        fs::write(a.join("projects/p/s.jsonl"), "{}").unwrap();
        let settings = serde_json::json!({
            "model": "m",
            "statusLine": { "command": format!("bash {}/status.sh", a.display()) },
            "hooks": { "PreToolUse": [{ "matcher": "Read", "hooks": [{ "type": "command", "command": "\"/bin/seat\" hook tool a" }] }] }
        });
        fs::write(a.join("settings.json"), settings.to_string()).unwrap();
        fs::write(
            a.join("plugins/installed_plugins.json"),
            serde_json::json!({ "p": { "installPath": a.join("plugins/cache/p") } }).to_string(),
        )
        .unwrap();
        let copied = copy_setup(&seat("a", &a), &seat("b", &b), false).unwrap();
        assert_eq!(copied.items, ["settings.json", "plugins"]);
        assert!(!b.join(".claude.json").exists(), "login is not copied");
        assert!(!b.join("projects").exists(), "history is not copied");
        let s = fs::read_to_string(b.join("settings.json")).unwrap();
        assert!(
            s.contains(".claude-b/status.sh") && !s.contains(".claude-a"),
            "{s}"
        );
        assert!(!s.contains("hook tool"), "seat a's hooks are dropped: {s}");
        let p = fs::read_to_string(b.join("plugins/installed_plugins.json")).unwrap();
        assert!(p.contains(".claude-b") && !p.contains(".claude-a"), "{p}");
    }
}
