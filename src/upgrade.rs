//! `seat doctor --upgrade`: what an update from seatwise 0.21.1 or before means for this setup. It goes by what that
//! version left in the data folder (records by a seat's name alone, see [`crate::kept`]), not by a remembered version:
//! what a person has dealt with is no longer there to be named.

use crate::config::{Config, Enforcement, Owner};
use crate::{paths, privacy, sandbox, session, store, sync, vault};
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct Report {
    /// Whether an earlier seatwise left anything in the data folder.
    pub before: bool,
    /// Records there can't be read, so whether one of them is from before isn't known.
    pub unread: bool,
    /// What a person has to do or decide.
    pub todo: Vec<String>,
    /// What works in another way than it did, for this setup.
    pub other: Vec<String>,
}

/// Records of an earlier seatwise in `dir`: those named after a seat alone.
fn old_records(dir: &str) -> Result<Vec<PathBuf>> {
    let mut out = sync::old_in(&paths::data_dir().join(dir))?;
    out.retain(|p| p.extension().is_some_and(|x| x == "json"));
    Ok(out)
}

fn known<T>(found: Result<Vec<T>>, unread: &mut Vec<String>) -> Vec<T> {
    found.unwrap_or_else(|e| {
        unread.push(format!("{e:#}"));
        Vec::new()
    })
}

fn list(paths: &[PathBuf]) -> String {
    let shown: Vec<String> = paths.iter().map(|p| paths::contract(p)).collect();
    shown.join(", ")
}

pub fn report(cfg: &Config) -> Report {
    let mut r = Report::default();
    // One that can't be read is named: what it says about this setup is unknown.
    let mut unread = Vec::new();
    let copies = known(sync::old_copies(), &mut unread);
    let moved = known(session::moved_before(cfg), &mut unread);
    let secrets = known(vault::set_before(), &mut unread);
    let sandboxes = known(old_records("sandbox"), &mut unread);
    let others = ["compact", "team/wired"].map(|d| known(old_records(d), &mut unread));
    r.before = !(copies.is_empty()
        && moved.is_empty()
        && secrets.is_empty()
        && sandboxes.is_empty()
        && others.iter().all(Vec::is_empty));
    r.unread = !unread.is_empty();
    // The config can be from before without any record: in a new data folder, or after a clean-up.
    for e in unread {
        r.todo.push(format!("can't be read: {e}"));
    }
    // `seat clean` has no trash to move things to on Windows.
    let (drop_logins, drop_copies) = if cfg!(windows) {
        (
            "Delete them",
            "Copy back what you still need, then delete them",
        )
    } else {
        (
            "Delete them, or let `seat clean --apply` move them to the trash and empty it",
            "Copy back what you still need. `seat clean --apply` then moves them to the trash, with the other leftovers \
             `seat clean` lists",
        )
    };
    let logins: Vec<PathBuf> = copies.iter().flat_map(|c| c.logins.clone()).collect();
    if !logins.is_empty() {
        r.todo.push(format!(
            "copies of login files are in the data folder: {}. Nothing uses them. {drop_logins}",
            list(&logins)
        ));
    }
    if !copies.is_empty() {
        let dirs: Vec<PathBuf> = copies.iter().map(|c| c.dir.clone()).collect();
        r.todo.push(format!(
            "snapshots and histories from before aren't used any more, since they don't say which seat's they are: {}. \
             {drop_copies}",
            list(&dirs)
        ));
    }
    let tracked: Vec<&str> = cfg
        .track
        .iter()
        .map(String::as_str)
        .filter(|f| sync::login_name(f))
        .collect();
    if !tracked.is_empty() {
        r.todo.push(format!(
            "take {} out of `track` in the config: a login is no longer snapshotted",
            tracked.join(", ")
        ));
    }
    for seat in &cfg.seats {
        for (key, at) in seat.relative_folders() {
            r.todo.push(format!(
                "seat '{}': its {key} is given as a relative path, which is now taken from your home folder ({}). Write \
                 it in full in the config",
                seat.name,
                paths::contract(&at)
            ));
        }
        let had = |p: &PathBuf| p.file_stem().is_some_and(|n| n == seat.name.as_str());
        if !sandboxes.iter().any(had) {
            continue;
        }
        match sandbox::stays(seat) {
            Ok(None) => {}
            Ok(Some(_)) if sandbox::of(cfg, seat).is_some() => r.other.push(format!(
                "seat '{0}': its sandbox stays on, but `seat sandbox {0} off` leaves what the update found in its settings, \
                 to be taken out by hand",
                seat.name
            )),
            Ok(Some(what)) => r.todo.push(format!(
                "seat '{}': {what}. If you didn't put them there, take them out",
                seat.name
            )),
            Err(e) => r.todo.push(format!("seat '{}': {e:#}", seat.name)),
        }
    }

    let closed = cfg
        .folders
        .iter()
        .filter(|f| f.owner() == Owner::Nobody)
        .count();
    if closed > 0 && cfg.enforcement != Enforcement::Strict {
        r.other.push(format!(
            "`seat run auto` starts nothing in a closed folder any more ({closed} here); it took `default_seat`, or asked"
        ));
    }
    if !moved.is_empty() {
        let lines: Vec<String> = moved
            .iter()
            .map(|(to, id)| format!("\n      seat run {to} -- --resume {id}"))
            .collect();
        r.other.push(format!(
            "`seat session resume` doesn't take sessions moved before the update. They resume with:{}",
            lines.concat()
        ));
    }
    if !secrets.is_empty() {
        r.other.push(format!(
            "secrets set before the update belong to every config on this data folder: {}. `seat vault unset` deletes one \
             only with --every-config",
            secrets.join(", ")
        ));
    }
    if (r.before || r.unread) && vault::in_keychain() {
        r.other.push(
            "a secret set before the update that has a line break, a tab or an accent, or more than about 2000 characters, \
             can come out wrong: set such ones again (`seat vault set <name>`)"
                .into(),
        );
    }
    r.other.push(
        "scripts: `seat unlink --missing` needs --yes, `seat skills install` leaves edited skills without \
         --replace-edited, and `seat list --json` says `guard_configured` for `isolated`"
            .into(),
    );
    r
}

/// The report as `seat doctor --upgrade` prints it.
pub fn text(r: &Report) -> String {
    let before = if r.before {
        ""
    } else if r.unread {
        "Whether seatwise 0.21.1 or before left something in this data folder isn't known: part of it can't be read.\n"
    } else {
        "No records of seatwise 0.21.1 or before in this data folder.\n"
    };
    let lines = |l: &[String]| l.iter().map(|x| format!("  - {x}\n")).collect::<String>();
    let todo = if r.todo.is_empty() {
        "Nothing to do after the update.\n".into()
    } else {
        format!("To do after the update:\n{}", lines(&r.todo))
    };
    format!(
        "{before}{todo}\nWorks differently here than with 0.21.1:\n{}",
        lines(&r.other)
    )
}

fn told_file() -> PathBuf {
    paths::data_dir().join("upgrade.json")
}

/// What to tell a person at a start: once, while there is something to do.
pub fn note(cfg: &Config) -> Option<String> {
    let file = told_file();
    let told = |f: &Path| !matches!(f.try_exists(), Ok(false));
    if privacy::agent() || told(&file) {
        return None;
    }
    let report = report(cfg);
    let said = pointer(&report);
    // Said again at the next start if it can't be recorded, or while it isn't all known.
    if said.is_some() && !report.unread {
        let _ = store::write_json(&file, &true);
    }
    said
}

/// One line while there is something to do. Without a record from before, all that is known is what the config says.
pub fn pointer(r: &Report) -> Option<String> {
    let n = r.todo.len();
    if n == 0 {
        return None;
    }
    if !r.before && r.unread {
        return Some(
            "part of seatwise's data folder can't be read, so what an update left there isn't known: seat doctor \
             --upgrade"
                .into(),
        );
    }
    if !r.before {
        return Some(format!(
            "the config has {n} setting{} that work{} differently since seatwise 0.22.0: seat doctor --upgrade",
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" }
        ));
    }
    Some(format!(
        "seatwise was updated, and {n} thing{} from 0.21.1 or before need{} a look: seat doctor --upgrade",
        if n == 1 { "" } else { "s" },
        if n == 1 { "s" } else { "" }
    ))
}
