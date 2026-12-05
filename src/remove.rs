//! `seat remove <seat>`: take a seat out of the config, with everything that names it, after showing what that is.
//! Its config folder (its login, history and settings) stays unless `--purge` is given; then the agent signs out
//! first, so the login leaves the system keychain too, and the folder and the seat's own desktop data go.

use crate::config::{Config, Seat};
use crate::edit::ConfigFile;
use crate::paths;
use crate::quote;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Plan {
    pub seat: String,
    /// Its name, then its aliases.
    pub names: Vec<String>,
    pub config_dir: PathBuf,
    /// `~/.claude` or `~/.codex`: never deleted.
    pub default_location: bool,
    pub folders: Vec<String>,
    pub roles: Vec<String>,
    pub rules: Vec<String>,
    pub vault: Vec<String>,
    /// Shell commands that go: its generated ones and your own that start it.
    pub commands: Vec<String>,
    pub default_seat: bool,
    /// The seat's own desktop data folder, when it has one on disk (macOS).
    pub desktop_dir: Option<PathBuf>,
    /// The home repo, which is never deleted.
    pub home: Option<String>,
}

pub fn plan(cfg: &Config, seat: &Seat) -> Plan {
    let names: Vec<String> = std::iter::once(seat.name.clone())
        .chain(seat.aliases.iter().cloned())
        .collect();
    let is = |s: &str| names.iter().any(|n| n == s);
    let folders = cfg
        .folders
        .iter()
        .filter(|f| f.owner == seat.name)
        .map(|f| f.path.clone())
        .collect();
    let roles = cfg
        .roles
        .iter()
        .filter(|(_, r)| r.seats.iter().any(|s| is(s)))
        .map(|(n, _)| n.clone())
        .collect();
    let rules = cfg
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| is(&r.from) || is(&r.to))
        .map(|(i, r)| format!("rule {}: {} -> {}", i + 1, r.from, r.to))
        .collect();
    let mut vault = Vec::new();
    for (name, e) in &cfg.vault {
        if e.grant.iter().any(|g| is(g)) {
            vault.push(format!("{name} (its grant)"));
        }
        if e.values.keys().any(|k| is(k)) {
            vault.push(format!("{name} (its own value)"));
        }
    }
    let commands = crate::shell::commands(cfg)
        .into_iter()
        .filter(|c| c.seat == seat.name)
        .map(|c| c.name)
        .collect();
    let desktop_dir = (seat.agent == crate::config::Agent::Claude)
        .then(|| crate::desktop::data_dir(seat))
        .flatten()
        .filter(|d| d.is_dir());
    let default_seat = cfg.default_seat.as_deref().is_some_and(is);
    Plan {
        seat: seat.name.clone(),
        names,
        config_dir: seat.config_dir(),
        default_location: seat.is_default_location(),
        folders,
        roles,
        rules,
        vault,
        commands,
        default_seat,
        desktop_dir,
        home: seat.home.clone(),
    }
}

impl Plan {
    /// What it does, one line each, for the question before it.
    pub fn lines(&self, purge: bool) -> Vec<String> {
        let mut out = vec![format!("Removing seat '{}':", self.seat)];
        let list = |out: &mut Vec<String>, what: &str, items: &[String]| {
            if !items.is_empty() {
                out.push(format!("  {what}: {}", items.join(", ")));
            }
        };
        list(&mut out, "its shell commands go", &self.commands);
        if !purge || self.default_location {
            out.push(
                "  seatwise's guard hooks, status line and team tools come out of its folder"
                    .into(),
            );
        }
        list(&mut out, "folders it owns lose their owner", &self.folders);
        list(&mut out, "it leaves the roles", &self.roles);
        list(&mut out, "rules naming it go", &self.rules);
        list(&mut out, "vault", &self.vault);
        if self.default_seat {
            out.push("  it stops being default_seat".into());
        }
        let dir = paths::contract(&self.config_dir);
        if !purge {
            out.push(format!(
                "  kept: {dir} (its login, history and settings; `seat add {} --config-dir {}` takes it back)",
                self.seat,
                quote::typed(&dir)
            ));
        } else if self.default_location {
            out.push(format!(
                "  kept: {dir}, the agent's default folder, which seatwise never deletes"
            ));
        } else {
            out.push("  it signs out first, so its login leaves the keychain too".into());
            out.push(format!("  deleted: {dir} (cannot be undone)"));
            if let Some(d) = &self.desktop_dir {
                out.push(format!(
                    "  deleted: {} (its desktop app data)",
                    paths::contract(d)
                ));
            }
        }
        if let Some(h) = &self.home {
            out.push(format!("  kept: its home repo {h}"));
        }
        out
    }

    /// The config without the seat. Checked and written by `file.save()`.
    pub fn apply(&self, file: &mut ConfigFile) -> Result<()> {
        file.remove_seat(&self.names)
    }
}

/// Refuse while the seat is in use: removing it under a running session or desktop app leaves them on a seat that
/// no longer exists.
/// An error means it can't be told, which is not the same as unused.
pub fn in_use(cfg: &Config, seat: &Seat) -> Result<Vec<String>> {
    let sessions = crate::ps::sessions(cfg)?;
    let mut out: Vec<String> = sessions
        .iter()
        .filter(|s| s.seat == seat.name)
        .map(|s| format!("a session (pid {})", s.pid))
        .collect();
    let running = crate::desktop::running(cfg)?;
    if crate::desktop::instance_of(seat, &running).is_some() {
        out.push(format!(
            "its desktop app (`seat desktop {} --quit`)",
            seat.name
        ));
    }
    // A session known to be on the seat says enough by itself. Without one, a session that can't be placed may be.
    let unplaced: Vec<String> = sessions
        .iter()
        .filter(|s| s.unplaced)
        .map(|s| s.pid.to_string())
        .collect();
    if out.is_empty() && !unplaced.is_empty() {
        anyhow::bail!(
            "the environment of a running session can't be read, so it may be on this seat (pid {})",
            unplaced.join(", ")
        );
    }
    Ok(out)
}

/// Take what seatwise put into a removed seat's files out of them again, so its folder keeps working: the guard hooks
/// would block every tool call there for a seat the config no longer has, and the team tools could no longer start.
/// `after` is the config without the seat, `seat` the seat as it was. Run after the config is written; what can't be
/// taken out is said, with how to do it.
pub fn detach(after: &Config, seat: &Seat, exe: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    let file = paths::contract(&seat.hooks_file());
    let mut taken = Vec::new();
    let edited = crate::claude::edit_settings(after, seat, false, |settings| {
        let before = settings.clone();
        crate::claude::remove_hooks(settings);
        if *settings != before {
            taken.push("guard hooks");
        }
        if crate::statusline::remove(settings) {
            taken.push("status line");
        }
        Ok(())
    });
    match edited {
        Ok(()) => {
            for what in taken {
                notes.push(format!("{what} taken out of {file}"));
            }
        }
        Err(e) => notes.push(format!(
            "seatwise's entries are still in {file} ({e:#}): delete the `hook` commands that name `seat` from it"
        )),
    }
    match crate::wiring::ensure(after, seat, exe) {
        Ok(done) => notes.extend(done),
        Err(e) => notes.push(format!(
            "its team tools are still wired ({e:#}): remove them with `{} mcp remove`",
            seat.agent.binary()
        )),
    }
    notes
}

/// A folder `--purge` may delete: inside the home folder and not the home folder itself.
fn deletable(dir: &Path) -> bool {
    let home = paths::home();
    let key = crate::folders::key_string(dir);
    let home_key = crate::folders::key_string(&home);
    dir.starts_with(&home)
        && key != home_key
        && dir.components().count() > home.components().count()
}

/// Whether `--purge` may delete what it would; asked before anything is written.
pub fn check_purge(plan: &Plan) -> Result<()> {
    if plan.default_location {
        return Ok(());
    }
    for dir in std::iter::once(&plan.config_dir).chain(&plan.desktop_dir) {
        if !deletable(dir) {
            bail!(
                "{} is outside your home folder; seatwise deletes only folders inside it, so delete it yourself",
                paths::contract(dir)
            );
        }
    }
    Ok(())
}

/// Sign out (best effort), then delete the config folder and the desktop data. Run after the config is written,
/// with the seat as it was.
pub fn purge(plan: &Plan, seat: &Seat) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    if plan.default_location {
        return Ok(notes);
    }
    check_purge(plan)?;
    if plan.config_dir.is_dir() {
        match crate::launch::logout(seat) {
            Ok(0) => notes.push("signed out".into()),
            Ok(_) | Err(_) => notes.push(format!(
                "signing out didn't work: if `{}` keeps a login in the keychain, remove it there",
                seat.agent.binary()
            )),
        }
        std::fs::remove_dir_all(&plan.config_dir)?;
        notes.push(format!("deleted {}", paths::contract(&plan.config_dir)));
    }
    if let Some(d) = &plan.desktop_dir {
        std::fs::remove_dir_all(d)?;
        notes.push(format!("deleted {}", paths::contract(d)));
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_seat_takes_every_mention_of_it_along() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"default_seat = "w"

[[seat]]
name = "work"
aliases = ["w"]
config_dir = "~/.claude-work"

[[seat]]
name = "home"
config_dir = "~/.claude-home"

[[folder]]
path = "~/a"
owner = "work"

[[folder]]
path = "~/b"
owner = "home"

[role.dev]
seats = ["w", "home"]

[[rule]]
from = "work"
to = "home"
allow = ["message"]

[[rule]]
from = "dev"
to = "*"
allow = ["message"]

[vault.TOKEN]
kind = "placeholder"
grant = ["work", "dev"]
values = { work = "x", home = "y" }

[command.cw]
seat = "w"

[command.ch]
seat = "home"
"#,
        )
        .unwrap();
        let mut file = ConfigFile::open_at(&path).unwrap();
        let cfg = file.config().unwrap();
        let p = plan(&cfg, cfg.seat("work").unwrap());
        assert_eq!(p.folders, vec!["~/a"]);
        assert_eq!(p.roles, vec!["dev"]);
        assert_eq!(p.rules, vec!["rule 1: work -> home"]);
        assert_eq!(p.vault, vec!["TOKEN (its grant)", "TOKEN (its own value)"]);
        assert!(p.default_seat);
        assert!(p.commands.contains(&"claude-work".to_string()));
        assert!(p.commands.contains(&"claude-w".to_string()));
        assert!(p.commands.contains(&"cw".to_string()));
        assert!(!p.commands.contains(&"ch".to_string()));
        p.apply(&mut file).unwrap();
        file.save().unwrap();
        let after = Config::load_from(&path).unwrap();
        assert_eq!(after.seats.len(), 1);
        assert_eq!(after.folders.len(), 1);
        assert_eq!(after.roles["dev"].seats, vec!["home"]);
        assert_eq!(after.rules.len(), 1);
        assert_eq!(after.vault["TOKEN"].grant, vec!["dev"]);
        assert!(!after.vault["TOKEN"].values.contains_key("work"));
        assert!(after.default_seat.is_none());
        assert!(after.commands.contains_key("ch") && !after.commands.contains_key("cw"));
    }

    #[test]
    fn purge_deletes_only_inside_home() {
        let home = paths::home();
        assert!(!deletable(&home));
        assert!(!deletable(Path::new("/")));
        assert!(deletable(&home.join(".claude-x")));
    }
}
