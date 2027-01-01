//! `seat remove <seat>`: take a seat out of the config, with everything that names it, after showing what that is.
//! Its config folder (its login, history and settings) stays unless `--purge` is given; then the agent signs out
//! first, so the login leaves the system keychain too, and the folder and the seat's own desktop data go.

use crate::config::{Agent, Config, Seat};
use crate::edit::ConfigFile;
use crate::folders;
use crate::paths;
use crate::quote;
use anyhow::{Context, Result};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Whether removing the seat from `cfg` still is what was shown: the config can change while the question waits.
    pub fn still_holds(&self, cfg: &Config) -> Result<()> {
        if cfg.seat(&self.seat).is_some_and(|s| plan(cfg, s) == *self) {
            return Ok(());
        }
        Err(
            crate::error::UserError::new("the config changed meanwhile, so nothing was removed")
                .resolution("Run it again: it shows what removing the seat means now")
                .into(),
        )
    }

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
                "  seatwise's guard hooks, status line, tools, skills and enforced settings come out of its folder"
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
                "  kept: {dir} (its login, history and settings; {} takes it back)",
                take_back(&self.seat, &self.config_dir)
            ));
        } else if self.default_location {
            out.push(format!(
                "  kept: {dir}, the agent's default folder, which seatwise never deletes"
            ));
        } else {
            out.push(
                "  it signs out first, so its login leaves the keychain too; if that fails, the folder goes all the same, \
                 and you are told"
                    .into(),
            );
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

/// What a seat called `name` left behind that a new one of that name would get: its secrets, mail and handoffs.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Leftovers {
    name: String,
    secrets: Vec<crate::vault::Held>,
    mail: bool,
    handoffs: Vec<String>,
}

pub fn leftovers(name: &str) -> Result<Leftovers> {
    Ok(Leftovers {
        name: name.into(),
        // Another config's are for a seat of its own: a new one here doesn't get them.
        secrets: crate::vault::secrets_of(&[name.to_string()])?
            .into_iter()
            .filter(|h| h.whose != crate::vault::Whose::AnotherConfig)
            .collect(),
        mail: crate::board::has_mail(name)?,
        handoffs: crate::handoff::ids_of(name)?,
    })
}

impl Leftovers {
    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty() && !self.mail && self.handoffs.is_empty()
    }

    pub fn text(&self) -> String {
        let mut out = Vec::new();
        if !self.secrets.is_empty() {
            out.push(format!("secrets ({})", crate::vault::names(&self.secrets)));
        }
        if self.mail {
            out.push("team mail".into());
        }
        if !self.handoffs.is_empty() {
            out.push(format!("{} handoff(s)", self.handoffs.len()));
        }
        out.join(", ")
    }

    pub fn drop_all(&self) -> Result<()> {
        crate::vault::forget_all(&self.secrets)?;
        if self.mail {
            crate::board::drop_mail(&self.name)?;
        }
        for id in &self.handoffs {
            crate::handoff::delete(id)?;
        }
        Ok(())
    }
}

/// Who holds a vault value that goes with the seat: the seat, and the scopes the config no longer has without it.
pub fn holders_gone(cfg: &Config, plan: &Plan, seat: &Seat) -> Result<Vec<String>> {
    let mut file = crate::edit::ConfigFile::open()?;
    plan.apply(&mut file)?;
    let after = file.config()?;
    let mut out = vec![seat.name.clone()];
    out.extend(
        cfg.scopes
            .iter()
            .map(|s| s.reference.clone())
            .filter(|r| !after.scopes.iter().any(|s| s.reference == *r)),
    );
    Ok(out)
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

/// Take what seatwise put into a seat's files out of them again, so its folder keeps working without it: the guard hooks
/// would block every tool call there for a seat the config no longer has, and the team tools could no longer start.
/// `after` is the config without the seat, `seat` the seat as it was. Values seatwise replaced come back. One step's
/// failure doesn't stop the others. Safe to repeat.
pub fn detach(after: &Config, seat: &Seat, exe: &Path) -> crate::intent::Settled {
    let mut out = crate::intent::Settled::default();
    let file = paths::contract(&seat.hooks_file());
    // Nothing in this one asks for anything in the seat, so each step takes its own back.
    let bare = Config {
        seats: after.seats.clone(),
        track: after.track.clone(),
        ..Config::default()
    };
    let seat = &Seat {
        compact: None,
        sandbox: None,
        ..seat.clone()
    };
    let mut taken = Vec::new();
    let edited = crate::settings::edit(&bare, seat, false, |settings| {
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
        Ok(_) => {
            for what in taken {
                out.notes.push(format!("{what} taken out of {file}"));
            }
        }
        Err(e) => out.failed.push(format!(
            "seatwise's entries are still in {file} ({e:#}): delete the `hook` commands that name `seat` from it"
        )),
    }
    match crate::wiring::ensure(&bare, seat, exe) {
        Ok(done) => out.notes.extend(done),
        Err(e) => out.failed.push(format!(
            "the team tools of seat '{}' are still wired ({e:#}): remove them with `{} mcp remove`",
            seat.name,
            seat.agent.binary()
        )),
    }
    let mut step = |what: &str, done: Result<Vec<String>>| match done {
        Ok(notes) => out.notes.extend(notes),
        Err(e) => out
            .failed
            .push(format!("the {what} of seat '{}' stays: {e:#}", seat.name)),
    };
    step(
        "compaction window",
        crate::compact::enforce(&bare, seat)
            .map(|c| c.map(|c| c.note(&file)).into_iter().collect()),
    );
    step(
        "sandbox level",
        crate::sandbox::enforce(&bare, seat).and_then(|n| {
            match n {
                None if crate::sandbox::recorded_before(seat)? => crate::sandbox::stays(seat),
                n => Ok(n),
            }
            .map(|n| n.into_iter().collect())
        }),
    );
    step("skillset", crate::skills::remove(&bare, seat, exe));
    out
}

/// What puts a removed seat back into the config. `seat add` refuses the name `all`, which a seat from before 0.23.1
/// can have.
pub fn take_back(seat: &str, config_dir: &Path) -> String {
    let dir = paths::contract(config_dir);
    if seat.eq_ignore_ascii_case(crate::config::ALL) {
        // As TOML writes it: a folder can have an apostrophe in its name.
        let dir = toml_edit::Value::from(dir);
        format!(
            "a [[seat]] with name = \"{seat}\" and config_dir = {dir}, written into the config by hand,"
        )
    } else {
        format!("`seat add {seat} --config-dir {}`", quote::typed(&dir))
    }
}

/// Whether `dir`, wherever its links lead, is a folder strictly inside `outer`.
pub(crate) fn inside(dir: &Path, outer: &Path) -> bool {
    let (dir, outer) = (place(dir), place(outer));
    dir.len() > outer.len() && dir.starts_with(&outer)
}

/// Whether `path` would go if `dir` were deleted or moved: it is that folder, lies in it, or is reached through a link in
/// it.
pub(crate) fn takes_along(path: &Path, dir: &Path) -> bool {
    reached_through(path, dir) || inside(path, dir) || place(path) == place(dir)
}

/// Where a path really is, in a form that compares equal for every spelling of it.
fn place(p: &Path) -> Vec<String> {
    folders::key(&folders::normalize(p, &paths::home()))
}

/// Whether a link inside `dir` is on the way to `path`, as written: deleting `dir` would cut it, wherever it leads.
pub(crate) fn reached_through(path: &Path, dir: &Path) -> bool {
    let mut at = path.to_path_buf();
    // A link can lead through further links; a circle of them leads nowhere.
    for _ in 0..40 {
        let mut ways: Vec<PathBuf> = at.ancestors().map(Path::to_path_buf).collect();
        ways.reverse();
        let Some((link, to)) = ways
            .iter()
            .find_map(|p| std::fs::read_link(p).ok().map(|to| (p, to)))
        else {
            return false;
        };
        let up = link.parent().unwrap_or(Path::new("/"));
        if inside(up, dir) || place(up) == place(dir) {
            return true;
        }
        let to = up.join(to);
        at = match at.strip_prefix(link) {
            Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
            _ => to,
        };
    }
    false
}

/// What must outlive the seat, by what it is called: the folders the seat itself owns too. `cfg` may or may not still
/// have the seat.
fn staying(plan: &Plan, cfg: &Config) -> Vec<(String, PathBuf)> {
    let mut all = Vec::new();
    for s in cfg.seats.iter().filter(|s| s.name != plan.seat) {
        all.push((format!("the folder of seat '{}'", s.name), s.config_dir()));
        if s.agent == Agent::Claude {
            all.push((
                format!("the desktop app data of seat '{}'", s.name),
                crate::desktop::data_dir_or_default(s),
            ));
        }
        if let Some(home) = s.home() {
            all.push((format!("the home repo of seat '{}'", s.name), home));
        }
    }
    if let Some(home) = &plan.home {
        all.push(("its home repo".into(), paths::from_home(home)));
    }
    // The desktop app's scratch workspaces are its data, also where an entry names them.
    let scratch = plan
        .desktop_dir
        .as_ref()
        .map(|d| place(&d.join("scratch-workspaces")));
    let owned = plan.folders.iter().filter(|f| {
        let at = place(&paths::from_home(f));
        !scratch.as_ref().is_some_and(|s| at.starts_with(s))
    });
    let others = cfg.folders.iter().filter(|f| f.owner != plan.seat);
    for path in owned.chain(others.map(|f| &f.path)) {
        all.push(("a folder in the config".into(), paths::from_home(path)));
    }
    for agent in [Agent::Claude, Agent::Codex] {
        let dir = paths::home().join(agent.default_dir());
        all.push(("the agent's default folder".into(), dir));
    }
    let app = crate::desktop::app_support().join("Claude");
    all.push(("the desktop app's default folder".into(), app));
    for path in [paths::config_file(), paths::data_dir(), cfg.shared_dir()] {
        all.push(("seatwise's own files".into(), path));
    }
    all
}

/// Whether `--purge` may delete what it would, going by where the folders really are; asked before anything is
/// written, and again before anything is deleted. A folder that can't be looked at is not deleted.
pub fn check_purge(plan: &Plan, cfg: &Config) -> Result<()> {
    if plan.default_location {
        return Ok(());
    }
    let look = |p: &Path| match std::fs::canonicalize(p) {
        Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Err(e).with_context(|| format!("can't tell where {} is", paths::contract(p)))
        }
        _ => Ok(()),
    };
    let refuse = |why: String| -> anyhow::Error {
        crate::error::UserError::new(why)
            .resolution("Remove the seat without --purge, then delete by hand what should go")
            .into()
    };
    let roots = [Some(&plan.config_dir), plan.desktop_dir.as_ref()];
    for dir in roots.into_iter().flatten() {
        let name = paths::contract(dir);
        look(dir)?;
        if !inside(dir, &paths::home()) {
            return Err(refuse(format!(
                "{name} is outside your home folder; seatwise deletes only folders inside it"
            )));
        }
        if dir.is_symlink() {
            return Err(refuse(format!("{name} is a link to another folder")));
        }
        for (what, path) in staying(plan, cfg) {
            look(&path)?;
            // A link kept in there would go too, wherever it leads.
            if takes_along(&path, dir) {
                return Err(refuse(format!(
                    "deleting {name} would also delete {what} ({})",
                    paths::contract(&path)
                )));
            }
        }
    }
    Ok(())
}

/// Sign out, then delete the config folder and the desktop data. Run after the config is written (`after`), with the
/// seat as it was. A failed sign-out is in the result; the folder goes all the same.
pub fn purge(plan: &Plan, seat: &Seat, after: &Config) -> Result<crate::intent::Settled> {
    let mut out = crate::intent::Settled::default();
    if plan.default_location {
        return Ok(out);
    }
    check_purge(plan, after)?;
    if plan.config_dir.is_dir() {
        match crate::launch::logout(seat) {
            Ok(0) => out.notes.push("signed out".into()),
            Ok(_) | Err(_) => out.failed.push(format!(
                "signing out didn't work: if `{}` keeps a login of it in the keychain, delete it there",
                seat.agent.binary()
            )),
        }
        delete(&plan.config_dir)?;
        crate::kept::forget(seat)?;
        out.notes
            .push(format!("deleted {}", paths::contract(&plan.config_dir)));
    }
    if let Some(d) = &plan.desktop_dir {
        delete(d)?;
        out.notes.push(format!("deleted {}", paths::contract(d)));
    }
    Ok(out)
}

fn delete(dir: &Path) -> Result<()> {
    std::fs::remove_dir_all(dir).with_context(|| {
        format!(
            "the seat is out of the config, but {} couldn't be deleted whole; delete what is left of it yourself",
            paths::contract(dir)
        )
    })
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
    fn a_plan_shown_before_the_config_changed_no_longer_holds() {
        let with = |more: &str| {
            Config::parse(&format!(
                "[[seat]]\nname = \"a\"\nconfig_dir = \"~/.a\"\n{more}"
            ))
            .unwrap()
        };
        let cfg = with("");
        let shown = plan(&cfg, cfg.seat("a").unwrap());
        shown.still_holds(&cfg).unwrap();
        assert!(shown.still_holds(&with("home = \"~/repo\"\n")).is_err());
        assert!(
            shown
                .still_holds(&with("[[folder]]\npath = \"~/x\"\nowner = \"a\"\n"))
                .is_err()
        );
        let other = Config::parse("[[seat]]\nname = \"b\"\nconfig_dir = \"~/.a\"\n").unwrap();
        assert!(shown.still_holds(&other).is_err());
    }

    #[test]
    fn purge_deletes_only_inside_home() {
        let home = paths::home();
        assert!(!inside(&home, &home));
        assert!(!inside(Path::new("/"), &home));
        assert!(inside(&home.join(".claude-x"), &home));
    }
}
