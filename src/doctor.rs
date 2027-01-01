//! `seat doctor [--fix]`: everything that would quietly weaken the isolation between seats, or stop a seat from working.

use crate::claude::HookState;
use crate::config::{Agent, Config, Enforcement, Link, Owner};
use crate::desktop::login::Match;
use crate::quote;
use crate::status::{Identity, SeatStatus};
use crate::{claude, folders, home, launch, paths, shim};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
}

#[derive(Debug)]
pub struct Finding {
    pub level: Level,
    pub message: String,
    /// What `--fix` would do about it, if anything.
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Install or remove the seat's hooks to match its enforcement level.
    Hooks(String),
    ReinstallShim,
    /// Give the seat the desktop app's default data folder (`[seat.desktop] user_data_dir = "default"`).
    DesktopDefaultFolder(String),
    /// Bring the seat's seatwise skills (the `seatwise` plugin on Claude seats) up to date.
    Skills(String),
    /// Wire the team tools and granted connectors into the seat (`seat team sync`).
    Wiring(String),
    /// Bring the seat's sandbox setting to its level (`seat sandbox`).
    Sandbox(String),
}

fn finding(level: Level, message: impl Into<String>) -> Finding {
    Finding {
        level,
        message: message.into(),
        fix: None,
    }
}

/// Errors and warnings among `findings`: all of them, or those about `seat` or about no seat in particular.
pub fn counts(findings: &[Finding], seat: Option<&str>) -> (usize, usize) {
    let mine = seat.map(|s| format!("'{s}'"));
    let (mut errors, mut warnings) = (0, 0);
    for f in findings {
        if let Some(mine) = &mine
            && f.message.contains("seat '")
            && !f.message.contains(mine)
        {
            continue;
        }
        match f.level {
            Level::Error => errors += 1,
            Level::Warn => warnings += 1,
            Level::Info => {}
        }
    }
    (errors, warnings)
}

/// How many errors and warnings the last look found, kept for `seat sumup`: counts only, no messages.
#[derive(Serialize, Deserialize)]
struct Kept {
    at: u64,
    stamp: String,
    all: (usize, usize),
    seats: BTreeMap<String, (usize, usize)>,
}

#[derive(Debug, Serialize)]
pub struct Remembered {
    pub errors: usize,
    pub warnings: usize,
    pub at: u64,
}

fn kept_file() -> PathBuf {
    paths::data_dir().join("doctor.json")
}

pub fn remember(cfg: &Config, findings: &[Finding]) {
    let kept = Kept {
        at: crate::board::now(),
        stamp: stamp(cfg),
        all: counts(findings, None),
        seats: cfg
            .seats
            .iter()
            .map(|s| (s.name.clone(), counts(findings, Some(&s.name))))
            .collect(),
    };
    let _ = std::fs::create_dir_all(paths::data_dir());
    if let Ok(text) = serde_json::to_string(&kept) {
        let _ = crate::store::write(&kept_file(), text);
    }
}

/// What a look stands for: this seatwise, the config and the account each seat is on.
fn stamp(cfg: &Config) -> String {
    let accounts: Vec<String> = cfg
        .seats
        .iter()
        .map(|s| claude::account_mark(s).unwrap_or_else(|| "?".into()))
        .collect();
    format!("{} {}", crate::check::stamp(), accounts.join(" "))
}

/// The last look's counts, for everything or one seat. None once the config, seatwise or an account changed since.
pub fn remembered(cfg: &Config, seat: Option<&str>) -> Option<Remembered> {
    let kept: Kept = serde_json::from_str(&std::fs::read_to_string(kept_file()).ok()?).ok()?;
    if kept.stamp != stamp(cfg) {
        return None;
    }
    let (errors, warnings) = match seat {
        Some(s) => *kept.seats.get(s)?,
        None => kept.all,
    };
    Some(Remembered {
        errors,
        warnings,
        at: kept.at,
    })
}

pub fn check(cfg: &Config, exe: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    if cfg.seats.is_empty() {
        out.push(finding(
            Level::Error,
            "no seats configured: `seat init` finds your Claude config folders, or `seat add <name>`",
        ));
    }
    for agent in [Agent::Claude, Agent::Codex] {
        if cfg.seats.iter().any(|s| s.agent == agent)
            && let Err(e) = launch::agent_binary(agent)
        {
            out.push(finding(Level::Error, format!("{e:#}")));
        }
    }

    for (i, seat) in cfg.seats.iter().enumerate() {
        for other in &cfg.seats[..i] {
            if seat.name.eq_ignore_ascii_case(&other.name) {
                out.push(finding(
                    Level::Warn,
                    format!(
                        "seats '{}' and '{}' differ in capitals only: on macOS and Windows they share their mail and \
                         other files kept by name; rename one",
                        other.name, seat.name
                    ),
                ));
            }
        }
    }

    for (inner, outer) in cfg.nested_setups() {
        out.push(finding(
            Level::Warn,
            format!(
                "seat '{}''s setup folder {} is inside the setup folder of seat '{}': a search through that one reaches \
                 its files, which the guard can't always tell. Give each its own",
                inner.name,
                paths::contract(&inner.config_dir()),
                outer.name
            ),
        ));
    }

    let mut accounts: BTreeMap<(String, String), Vec<&str>> = BTreeMap::new();
    for seat in &cfg.seats {
        let n = &seat.name;
        if !cfg.is_enabled(seat) {
            out.push(finding(
                Level::Info,
                format!("seat '{n}' is disabled; it is not checked (`seat enable {n}`)"),
            ));
            continue;
        }
        let st = SeatStatus::of(cfg, seat, exe);
        if !seat.config_dir().is_dir() {
            out.push(finding(
                Level::Warn,
                format!(
                    "seat '{n}': config folder {} doesn't exist yet (`seat login {n}` creates it)",
                    seat.config_dir().display()
                ),
            ));
        }
        match &st.identity {
            Identity::SignedOut => out.push(finding(
                Level::Info,
                format!("seat '{n}' is not signed in: `seat login {n}`"),
            )),
            Identity::LoggedOut => out.push(finding(
                Level::Error,
                format!(
                    "seat '{n}' is signed out: its account is still recorded, but its login is gone (no \
                     .credentials.json or keychain item for its config folder): `seat login {n}`"
                ),
            )),
            Identity::Unpinned => out.push(finding(
                if st.enforcement == Enforcement::Off {
                    Level::Info
                } else {
                    Level::Warn
                },
                format!(
                    "seat '{n}' is signed in as {} but nothing is pinned, so a login to the wrong org goes unnoticed: `seat pin {n}`",
                    st.account_label()
                ),
            )),
            Identity::Wrong(m) => out.push(finding(Level::Error, m.clone())),
            Identity::Unreadable(e) => out.push(finding(
                Level::Error,
                format!("seat '{n}': which account is signed in is unknown: {e}"),
            )),
            Identity::Ok => {}
        }
        match &st.desktop {
            Some(d @ Match::Different(_)) => out.push(finding(
                Level::Warn,
                format!("seat '{n}': the desktop app {}", d.text(seat)),
            )),
            Some(d @ Match::Unknown(_)) => out.push(finding(
                Level::Info,
                format!("seat '{n}': the desktop app {}", d.text(seat)),
            )),
            Some(Match::Same(_)) | None => {}
        }
        // Said once for the two.
        if let Some(other) = crate::desktop::shares_data(cfg, seat)
            && seat.name < other.name
        {
            out.push(finding(
                Level::Error,
                format!(
                    "seats '{n}' and '{}' have one desktop data folder, so one login for both: set another \
                     user_data_dir in [seat.desktop] for one of them",
                    other.name
                ),
            ));
        }
        // A Claude seat's hooks live in its settings.json: when that can't be read, `seat_settings` says so in one line.
        let said = seat.agent == Agent::Claude && matches!(st.hooks, HookState::Unknown(_));
        if !st.hooks_ok() && !said {
            let message = match (st.enforcement, &st.hooks) {
                (_, HookState::Unknown(why)) => {
                    format!("seat '{n}': whether its guard hooks are installed is unknown: {why}")
                }
                (Enforcement::Off, _) => format!(
                    "seat '{n}': enforcement is off but seatwise hooks are still in its settings.json"
                ),
                (_, HookState::Missing) => format!(
                    "seat '{n}': enforcement is {} but its hooks are not installed, so nothing is checked",
                    st.enforcement.as_str()
                ),
                _ => match claude::hook_contract(seat) {
                    Some(c) if c != claude::HOOK_CONTRACT => format!(
                        "seat '{n}': its hooks were written for hook contract {c}, this seatwise speaks {}",
                        claude::HOOK_CONTRACT
                    ),
                    None => format!(
                        "seat '{n}': its hooks are from a seatwise before hook contracts (this one speaks {})",
                        claude::HOOK_CONTRACT
                    ),
                    Some(_) => {
                        format!(
                            "seat '{n}': its hooks are outdated (another seatwise binary or seat name, tool matcher or \
                             enforcement level)"
                        )
                    }
                },
            };
            let message = if seat.agent == Agent::Codex && st.enforcement != Enforcement::Off {
                message + " (Codex then asks you to approve them once in /hooks)"
            } else {
                message
            };
            out.push(Finding {
                level: if st.enforcement == Enforcement::Off {
                    Level::Info
                } else {
                    Level::Error
                },
                message,
                // A file that can't be read is the person's to repair: putting hooks in would only fail on it.
                fix: (!matches!(st.hooks, HookState::Unknown(_))).then(|| Fix::Hooks(n.clone())),
            });
        }
        let wires = match crate::wiring::state(cfg, seat, exe) {
            Ok(state) => state,
            Err(e) => {
                out.push(finding(
                    Level::Error,
                    format!("seat '{n}': team wiring can't be checked: {e:#}"),
                ));
                Default::default()
            }
        };
        let (repairable, left): (Vec<_>, Vec<_>) =
            wires.into_iter().partition(|(_, w)| w.repairable());
        let said = |(name, w): (String, crate::wiring::Wire)| match w {
            crate::wiring::Wire::Current => None,
            crate::wiring::Wire::Missing => Some(format!("'{name}' isn't wired")),
            crate::wiring::Wire::Stale => {
                Some(format!("'{name}' is wired with an older definition"))
            }
            crate::wiring::Wire::Extra => Some(format!("'{name}' is wired but no longer granted")),
            crate::wiring::Wire::Taken => Some(format!(
                "'{name}' is the seat's own MCP server, so {}",
                crate::wiring::left_out(&name)
            )),
            crate::wiring::Wire::Held(why) => Some(crate::wiring::held_note(&name, &why)),
            crate::wiring::Wire::Yours(what) => Some(crate::wiring::yours_note(&name, &what)),
            crate::wiring::Wire::Headerless => Some(crate::wiring::headerless_note(&name)),
        };
        for (wires, fix) in [(repairable, Some(Fix::Wiring(n.clone()))), (left, None)] {
            let wiring: Vec<String> = wires.into_iter().filter_map(said).collect();
            if !wiring.is_empty() {
                out.push(Finding {
                    level: Level::Warn,
                    message: format!("seat '{n}': team wiring: {}", wiring.join("; ")),
                    fix,
                });
            }
        }
        for program in claude::lookalike_hooks(seat) {
            out.push(finding(
                Level::Info,
                format!(
                    "seat '{n}': {} has a hook in the form of seatwise's that runs '{program}'. It is left alone: if \
                     that is a renamed seatwise, delete the hook",
                    paths::contract(&seat.hooks_file())
                ),
            ));
        }
        match crate::sandbox::state(cfg, seat) {
            crate::sandbox::State::Current => {}
            crate::sandbox::State::Unknown(why) => out.push(finding(
                Level::Error,
                format!("seat '{n}': its sandbox can't be checked or changed: {why}"),
            )),
            crate::sandbox::State::Differs(l) => out.push(Finding {
                level: Level::Warn,
                message: format!(
                    "seat '{n}': should run at sandbox {}, but its settings don't say so yet (its next start sets it)",
                    l.as_str()
                ),
                fix: Some(Fix::Sandbox(n.clone())),
            }),
            crate::sandbox::State::Leftover => out.push(Finding {
                level: Level::Warn,
                message: format!(
                    "seat '{n}': the config has no sandbox level any more, but the one seatwise wrote is still in its settings"
                ),
                fix: Some(Fix::Sandbox(n.clone())),
            }),
        }
        for name in crate::vault::steering(cfg, n) {
            out.push(finding(
                    Level::Error,
                    format!(
                        "seat '{n}' doesn't start: vault entry '{name}' is exported to it, and that variable decides \
                         which account, config or folder a session works with. Rename the entry or turn its export off"
                    ),
                ));
        }
        if crate::team::is_member(cfg, n) {
            for (name, e) in crate::vault::of_seat(cfg, n) {
                let wrong = match crate::vault::has(e, name, Some(n)) {
                    // Values for some projects or environments only: that is a choice, not a gap.
                    crate::vault::Has::Missing => match crate::vault::scoped_for(cfg, e, name, n) {
                        Ok(true) => continue,
                        Ok(false) => "has no value for it: `seat vault set",
                        Err(_) => {
                            "cannot be looked up, the vault's index is damaged: see `seat vault set"
                        }
                    },
                    crate::vault::Has::Unreadable => {
                        "cannot be looked up, the vault's index is damaged: see `seat vault set"
                    }
                    _ => continue,
                };
                out.push(finding(
                    Level::Warn,
                    format!(
                        "seat '{n}': vault {} '{name}' {wrong} {name}` (or seat tui)",
                        e.kind.as_str()
                    ),
                ));
            }
        }
        let skills = crate::skills::state(seat, exe);
        if crate::skills::installed(seat, exe, &skills) && !skills.current() {
            let message = format!("seat '{n}': seatwise skills {}", skills.summary());
            out.push(
                if matches!(crate::skills::repairable(seat, exe, &skills), Ok(false)) {
                    let remedy = crate::skills::remedy(seat, exe, &skills);
                    finding(Level::Info, format!("{message} ({remedy})"))
                } else {
                    Finding {
                        level: Level::Info,
                        message,
                        fix: Some(Fix::Skills(n.clone())),
                    }
                },
            );
        }
        if let Some(a) = &st.account {
            let plan = crate::plan::Plan::of(a);
            if let (Some(pinned), Some(now)) = (&seat.plan, &plan)
                && *pinned != now.key()
            {
                out.push(finding(
                    Level::Warn,
                    format!(
                        "seat '{n}': its plan changed from {pinned} to {} (`seat pin {n}` accepts it, `seat profile {n}` suggests a fitting profile)",
                        now.key()
                    ),
                ));
            }
            if a.extra_usage {
                out.push(finding(
                    Level::Info,
                    format!("seat '{n}': extra usage is on, so use beyond the plan is billed"),
                ));
            }
            if let Some(t) = &a.trial_ends {
                out.push(finding(Level::Info, format!("seat '{n}': trial ends {t}")));
            }
            if seat.profile.is_none() && plan.is_some() && seat.agent == Agent::Claude {
                out.push(finding(
                    Level::Info,
                    format!("seat '{n}' has no usage profile: `seat profile {n}` suggests one for its plan"),
                ));
            }
        }
        if seat.agent == Agent::Codex && st.enforcement != Enforcement::Off && st.hooks_ok() {
            out.push(finding(
                Level::Info,
                format!("seat '{n}' runs Codex: approve the seatwise hooks once in Codex's /hooks, or they don't run"),
            ));
        }
        match home::foreign_mentions(cfg, seat) {
            Ok(paths) => {
                for path in paths {
                    out.push(finding(
                        Level::Warn,
                        format!(
                            "seat '{n}': its home repo mentions {path}, which leads its sessions into another seat's work"
                        ),
                    ));
                }
            }
            Err(e) => out.push(finding(
                Level::Warn,
                format!("seat '{n}': whether its home repo mentions another seat's folder is unknown: {e:#}"),
            )),
        }
        if let Some(h) = seat.home()
            && !h.is_dir()
        {
            out.push(finding(
                Level::Warn,
                format!(
                    "seat '{n}': home repo {} doesn't exist (`seat home init {n}`)",
                    h.display()
                ),
            ));
        }
        for item in &seat.share {
            if !cfg.shared_dir().join(item).exists() {
                out.push(finding(
                    Level::Warn,
                    format!(
                        "seat '{n}': shared item '{item}' is missing from {}",
                        cfg.shared_dir().display()
                    ),
                ));
            }
        }
        if let Some(a) = &st.account
            && let (Some(acc), Some(org)) = (&a.account_uuid, &a.org_uuid)
        {
            accounts
                .entry((acc.clone(), org.clone()))
                .or_default()
                .push(n);
        }
    }
    for seats in accounts.values().filter(|s| s.len() > 1) {
        out.push(finding(
            Level::Warn,
            format!(
                "seats {} are signed into the same account and org; one of them probably logged in to the wrong one",
                seats.join(", ")
            ),
        ));
    }

    out.extend(instruction_leaks(cfg));

    if !cfg.seats.is_empty()
        && cfg
            .seats
            .iter()
            .all(|s| cfg.enforcement_of(s) == Enforcement::Off)
    {
        out.push(finding(
            Level::Warn,
            "the guard is off: sessions can read every seat's folders. Turn it on: `seat guard warn` (or `strict`)",
        ));
    } else {
        for s in cfg
            .seats
            .iter()
            .filter(|s| cfg.is_enabled(s) && cfg.enforcement_of(s) == Enforcement::Off)
        {
            out.push(finding(
                Level::Warn,
                format!(
                    "seat '{}' isn't isolated (enforcement off): its sessions can read every seat's folders",
                    s.name
                ),
            ));
        }
    }
    out.extend(folders_given_twice(cfg));
    for f in &cfg.folders {
        // No fix: a drive that isn't plugged in looks the same, and with the entry go the folder's owner and values.
        match paths::from_home(&f.path).try_exists() {
            Ok(true) => {}
            Ok(false) => out.push(finding(
                Level::Info,
                format!(
                    "folder {} isn't there now. If it is gone for good: `seat unlink --missing` removes such entries, \
                     with the values set for them in the config (a secret stays where it is stored)",
                    f.path
                ),
            )),
            Err(e) => out.push(finding(
                Level::Info,
                format!("folder {} can't be looked at ({e})", f.path),
            )),
        }
    }
    for var in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
        if std::env::var_os(var).is_some_and(|v| !v.is_empty()) {
            out.push(finding(
                Level::Info,
                format!("{var} is set in this shell: seatwise clears it for seats, but a plain `claude` would bill it instead of the seat"),
            ));
        }
    }
    out.extend(unused_default_and_logins(cfg));
    out.extend(settings_problems(cfg));
    out.extend(seat_settings(cfg));
    out.extend(cross_session(cfg));
    for var in ["XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
        if let Some(p) = std::env::var_os(var).map(PathBuf::from)
            && paths::session_scoped(&p)
        {
            out.push(finding(
                Level::Info,
                format!("{var} points into a temporary or session folder; seatwise ignores it and uses its usual folders"),
            ));
        }
    }
    let guarded = cfg
        .seats
        .iter()
        .any(|s| cfg.enforcement_of(s) != crate::config::Enforcement::Off);
    if guarded && !crate::duet::apps().is_empty() {
        out.push(finding(
            Level::Info,
            "Claude Duet is installed, and the guard doesn't cover it: it reads the folders added in its Settings > \
             This Mac, whichever seat they belong to. `seat projects` lists the seats' folders",
        ));
    }
    let desktop = crate::desktop::findings(cfg, exe);
    out.extend(desktop.notes.into_iter().map(|m| finding(Level::Info, m)));
    for (n, m) in desktop.warnings.into_iter().enumerate() {
        out.push(Finding {
            level: Level::Warn,
            message: m,
            fix: match &desktop.default_folder_seat {
                Some(seat) if n == 0 => Some(Fix::DesktopDefaultFolder(seat.clone())),
                _ => None,
            },
        });
    }
    if exe.to_string_lossy().contains(' ') && cfg.seats.iter().any(|s| s.link() != Link::System) {
        out.push(finding(
            Level::Warn,
            format!(
                "{} has a space in its path; Claude Code may not run it as BROWSER. Install seat somewhere without spaces",
                exe.display()
            ),
        ));
    }
    if shim::there() == shim::Shim::Other {
        out.push(finding(
            Level::Warn,
            format!(
                "{} isn't known to be seatwise's shim, so it is left alone. If you want the shim, move it away and run \
                 `seat shim install`",
                shim::file().display()
            ),
        ));
    }
    if shim::there() == shim::Shim::Ours {
        let current = std::fs::read_to_string(shim::file()).ok() == Some(shim::script(exe));
        if !current {
            out.push(Finding {
                level: Level::Warn,
                message: format!(
                    "the claude shim in {} points at another seat binary",
                    shim::dir().display()
                ),
                fix: Some(Fix::ReinstallShim),
            });
        }
        let here = shim::first_on_path();
        match (here, !here && shim::first_in_login_shell() == Some(true)) {
            (true, _) => {}
            (false, true) => out.push(finding(
                Level::Info,
                "this process started before the claude shim was put first on PATH; new terminals have it. \
                 Restart this terminal or the desktop app (and tools started from it) to pick it up",
            )),
            _ => out.push(finding(
                Level::Warn,
                format!(
                    "the claude shim is installed but {} is not ahead of the real claude on PATH",
                    shim::dir().display()
                ),
            )),
        }
    }
    let (aliases, unread) = crate::shell::beaten_by_aliases(cfg);
    for (file, name) in aliases {
        out.push(finding(
            Level::Warn,
            format!(
                "~/{file} has an alias {name}: an interactive shell runs it instead of the command `seat shell-init` \
                 defines. Remove or rename it"
            ),
        ));
    }
    for e in unread {
        out.push(finding(
            Level::Warn,
            format!("a shell start-up file can't be read, so whether it has an alias that beats a seatwise command is unknown: {e}"),
        ));
    }
    // Claimed tasks nobody is working on.
    let tasks = crate::board::tasks(cfg).unwrap_or_else(|e| {
        out.push(finding(
            Level::Warn,
            format!("the team's tasks can't be read: {e:#}"),
        ));
        Vec::new()
    });
    for t in tasks
        .into_iter()
        .filter(|t| t.status == crate::board::Status::Claimed)
    {
        let Some(owner) = &t.owner else { continue };
        if t.abandoned() || t.stranded() {
            out.push(finding(
                Level::Warn,
                format!(
                    "task {}: what claimed it is gone; `seat team tasks` records it as failed",
                    t.id
                ),
            ));
        } else if t.held_by.is_empty() && crate::board::served(owner).is_none() {
            out.push(finding(
                Level::Warn,
                format!(
                    "task {0} is claimed by seat '{owner}' with no record of what holds it, and seatwise can't tell whether \
                     that seat has a session running: `seat team reopen {0}` puts it back, `seat team cancel {0}` drops it",
                    t.id
                ),
            ));
        }
    }
    // Records no list can show.
    out.extend(
        crate::board::damaged()
            .into_iter()
            .chain(crate::handoff::damaged(cfg))
            .map(|why| finding(Level::Warn, why)),
    );
    if let Some(old) = crate::upgrade::pointer(&crate::upgrade::report(cfg)) {
        out.push(finding(Level::Info, old));
    }
    out.extend(nested_seats(cfg));
    out.extend(unguarded_codex(cfg));
    out.sort_by_key(|f| f.level);
    out
}

/// A seat's folder that contains folders of other seats. A tool that treats the outer folder as one project (an
/// agent orchestrator, an IDE workspace) runs everything in it on the outer seat, and the guard then blocks it in
/// the inner ones: correct, but confusing.
fn nested_seats(cfg: &Config) -> Vec<Finding> {
    let home = paths::home();
    let norm = |p: &str| folders::normalize(&paths::expand(p), &home);
    let mut out = Vec::new();
    for outer in &cfg.folders {
        let crate::config::Owner::Seat(a) = outer.owner() else {
            continue;
        };
        let ok = folders::key(&norm(&outer.path));
        let mut inner: Vec<&str> = cfg
            .folders
            .iter()
            .filter_map(|f| match f.owner() {
                crate::config::Owner::Seat(b) if b != a => {
                    let k = folders::key(&norm(&f.path));
                    (k.len() > ok.len() && k.starts_with(&ok)).then_some(b)
                }
                _ => None,
            })
            .collect();
        inner.sort();
        inner.dedup();
        if !inner.is_empty() {
            out.push(finding(
                Level::Info,
                format!(
                    "{} belongs to seat '{a}' but holds folders of seat {}: a tool that treats it as one project runs \
                     all of it on '{a}' and the guard blocks it in the others. Use one project per seat's folder",
                    paths::contract(&norm(&outer.path)),
                    inner.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    out
}

/// `~/.codex` with no Codex seat on it: Codex sessions that tools start (an orchestrator, an IDE) use that login
/// with none of seatwise's guard.
fn unguarded_codex(cfg: &Config) -> Vec<Finding> {
    let dir = paths::home().join(".codex");
    let covered = cfg.seats.iter().any(|s| {
        s.agent == crate::config::Agent::Codex
            && folders::key_string(&s.config_dir()) == folders::key_string(&dir)
    });
    if covered || !dir.is_dir() {
        return Vec::new();
    }
    vec![finding(
        Level::Info,
        "~/.codex exists but no Codex seat uses it: Codex sessions started by tools (an orchestrator, an IDE) run \
         there without hooks or folder checks. To guard them: seat add codex --agent codex --config-dir ~/.codex",
    )]
}

/// Preset and profile settings the Settings Catalog finds wrong: unknown keys, bad values, keys Claude Code ignores
/// where the preset is applied. Experimental keys are fine here; `seat explain` mentions them.
fn settings_problems(cfg: &Config) -> Vec<Finding> {
    use crate::catalog::{Level as L, Target, check};
    let mut out = Vec::new();
    let mut push =
        |what: String, name: &str, preset: bool, problems: Vec<crate::catalog::Problem>| {
            for p in problems {
                let level = match p.level {
                    L::Error => Level::Error,
                    L::Warn => Level::Warn,
                    L::Info => continue,
                };
                let mut message = format!("{what}: {}", p.message);
                if p.level == L::Error {
                    message += &format!(" (seat settings check {name}");
                    if let Some(v) = crate::catalog::lookup(&p.key)
                        .and_then(|e| e.suggest.get(1).or(e.suggest.first()))
                    {
                        if preset {
                            message += &format!("; seat preset set {name} {} {v}", p.key);
                        } else {
                            message += &format!("; e.g. {} = {v} in [profile.{name}]", p.key);
                        }
                    }
                    message += ")";
                }
                out.push(finding(level, message));
            }
        };
    for p in crate::preset::all(cfg)
        .iter()
        .filter(|p| p.enabled && !p.builtin)
    {
        let s = crate::preset::settings(cfg, p);
        let mut problems = check(&s, Target::Session);
        if cfg.groups.iter().any(|g| {
            g.enabled
                && g.preset == p.name
                && g.apply.unwrap_or(cfg.preset_apply) == crate::config::Apply::Project
        }) {
            for q in check(&s, Target::Local) {
                if !problems.contains(&q) {
                    problems.push(q);
                }
            }
        }
        push(format!("preset '{}'", p.name), &p.name, true, problems);
    }
    for name in cfg.profiles.keys() {
        if let Some(s) = crate::plan::settings_of(cfg, name) {
            push(
                format!("profile '{name}'"),
                name,
                false,
                check(&s, Target::Session),
            );
        }
    }
    out
}

/// A seat's own settings.json: whether Claude Code can read it, and a Skill listing budget it would ignore. Only that
/// key is judged here; the rest of the file is the seat's business.
fn seat_settings(cfg: &Config) -> Vec<Finding> {
    use crate::listing::{Budget, KEY};
    let mut out = Vec::new();
    for seat in cfg.seats.iter().filter(|s| s.agent == Agent::Claude) {
        let path = crate::settings::file(seat);
        let file = paths::contract(&path);
        let v = match crate::settings::read(&path) {
            Ok(v) => v,
            Err(e) => {
                out.push(finding(
                    Level::Error,
                    format!(
                        "seat '{}': Claude Code can't read its settings, and whether its guard hooks are installed is \
                         unknown: {e:#}",
                        seat.name
                    ),
                ));
                continue;
            }
        };
        if let Budget::Invalid(bad) = Budget::of(&v) {
            out.push(finding(
                Level::Error,
                format!(
                    "seat '{}': {file} sets {KEY} = {bad}, which is not a number greater than 0 and at most 1 (Claude \
                     Code's default is 0.01); set e.g. 0.02 there, remove it, or use `seat run --with skill-balanced {}`",
                    seat.name, seat.name
                ),
            ));
        }
    }
    out
}

/// Claude Code's session messaging reaches every session of the OS user, so a session of one seat can message another
/// seat's. Only each seat's own settings.json is read; session and managed settings can still override it.
fn cross_session(cfg: &Config) -> Vec<Finding> {
    const KEY: &str = "crossSessionInbound";
    let seats: Vec<_> = cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude && cfg.is_enabled(s))
        .collect();
    if seats.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut unset = Vec::new();
    for seat in seats {
        let path = crate::settings::file(seat);
        let settings = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(v) => v,
                // Reported by `seat_settings`.
                Err(_) => continue,
            },
            Err(_) => serde_json::Value::Null,
        };
        let value = settings.get(KEY).and_then(|v| v.as_str());
        if matches!(value, Some("hold" | "refuse")) {
            continue;
        }
        if cfg.enforcement_of(seat) == Enforcement::Off {
            if value.is_none() {
                unset.push(seat.name.as_str());
            }
            continue;
        }
        let is = match value {
            Some("accept") => "is \"accept\"",
            _ => "is not set to \"hold\" or \"refuse\"",
        };
        out.push(finding(
            Level::Warn,
            format!(
                "seat '{}': {KEY} {is}, so sessions of other seats can send messages into its sessions, past its \
                 enforcement; set \"{KEY}\": \"hold\" in {}",
                seat.name,
                paths::contract(&path)
            ),
        ));
    }
    if !unset.is_empty() {
        let who = match unset.as_slice() {
            [one] => format!("seat {one} doesn't"),
            many => format!("seats {} don't", many.join(", ")),
        };
        out.push(finding(
            Level::Info,
            format!(
                "{who} set {KEY}: Claude Code's session messaging is per OS user, so sessions of one seat can message \
                 another's. To keep such messages from being delivered, set \"{KEY}\": \"hold\" in the seat's \
                 settings.json (or \"refuse\" to drop them)"
            ),
        ));
    }
    out
}

/// Claude Code's default config folder coming back when no seat uses it (a plain `claude`, or the desktop app
/// started from the Dock, recreates it: signed out, without hooks), and logins left in the keychain for config
/// folders no seat uses (a retired `~/.claude`, say). Only the names of keychain items are looked at.
fn unused_default_and_logins(cfg: &Config) -> Vec<Finding> {
    let mut out = Vec::new();
    let claude_seats: Vec<&crate::config::Seat> = cfg
        .seats
        .iter()
        .filter(|s| s.agent == crate::config::Agent::Claude)
        .collect();
    if claude_seats.is_empty() {
        return out;
    }
    let home = paths::home();
    let default_dir = home.join(".claude");
    let default_used = claude_seats.iter().any(|s| s.is_default_location());
    if !default_used && default_dir.is_dir() {
        // Only state or instructions prove a session ran there; the desktop app and some tools create empty
        // folders (`bridge-spawn`, `ssh`) or drop a skill in whatever the seat.
        let used = [
            "settings.json",
            "CLAUDE.md",
            "projects",
            "history.jsonl",
            ".credentials.json",
        ]
        .iter()
        .any(|n| default_dir.join(n).exists())
            || crate::state::file_in(&default_dir, Agent::Claude).exists();
        if used {
            out.push(finding(
                Level::Warn,
                format!(
                    "{} holds settings or sessions but no seat uses it: something started Claude Code without a seat \
                     (a plain `claude`, the desktop app from the Dock or Finder, or the app's updater relaunching it \
                     after an update{}). Sessions there have no seat, hooks or pinned org",
                    paths::contract(&default_dir),
                    crate::desktop::Updater::read()
                        .and_then(|u| u.last_install)
                        .map(|t| format!(", last at {t}"))
                        .unwrap_or_default()
                ),
            ));
        } else {
            let mut names: Vec<String> = std::fs::read_dir(&default_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            out.push(finding(
                Level::Info,
                format!(
                    "{} holds no settings or sessions, only: {} (created by the desktop app or a tool){}",
                    paths::contract(&default_dir),
                    if names.is_empty() { "nothing".into() } else { names.join(", ") },
                    if names.iter().any(|n| n == "skills") {
                        ". Skills there reach no seat; copy them with `seat share --adopt`"
                    } else {
                        ""
                    }
                ),
            ));
        }
    }
    let mut candidates = vec![(default_dir.clone(), true)];
    for e in std::fs::read_dir(&home).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(".claude-") && e.path().is_dir() {
            candidates.push((e.path(), false));
        }
    }
    for (dir, default_location) in candidates {
        let used = claude_seats.iter().any(|s| {
            crate::folders::key_string(&s.config_dir()) == crate::folders::key_string(&dir)
        });
        if used || (default_location && default_used) {
            continue;
        }
        let service = crate::usage::keychain_service_for(&dir, default_location);
        if crate::usage::keychain_has(&service) {
            // Never a removal command for a login that may be in use: the folder still exists (another config,
            // a tool, plain `claude`), or it is the default login every seatless `claude` uses.
            out.push(finding(Level::Info, unused_login(&dir, default_location)));
        }
    }
    out
}

/// What to say about a keychain login no seat in this config uses. It may still be live (used by plain `claude`,
/// another config or a tool), so doctor only says how to use it; it never suggests removing it.
fn unused_login(dir: &Path, default_location: bool) -> String {
    let shown = paths::contract(dir);
    if default_location {
        format!(
            "the keychain holds the default Claude Code login (for {shown}), which no seat in this config uses; \
             plain `claude` outside seatwise still uses it"
        )
    } else if dir.exists() {
        format!(
            "the keychain holds a Claude Code login for {shown}, which no seat in this config uses: \
             `seat add <name> --config-dir {}` to make it a seat",
            quote::typed(&shown)
        )
    } else {
        format!(
            "the keychain holds a Claude Code login for {shown}, which no longer exists and no seat uses. \
             If you retired that folder, you can remove the login with Keychain Access"
        )
    }
}

/// Claude Code reads `.claude/CLAUDE.md` from every parent of the working folder. One sitting above another
/// seat's folders (typically a seat living in `~/.claude`) is loaded into that seat's sessions too.
fn instruction_leaks(cfg: &Config) -> Vec<Finding> {
    let home = paths::home();
    let mut by_file: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for f in &cfg.folders {
        let folder = folders::normalize(&paths::expand(&f.path), &home);
        let affected: Vec<&str> = match f.owner() {
            Owner::Seat(s) => vec![s],
            Owner::Any => cfg.seats.iter().map(|s| s.name.as_str()).collect(),
            Owner::Nobody => continue,
        };
        // `.claude/CLAUDE.md` is Claude Code's; Codex seats don't load it.
        let affected: Vec<&str> = affected
            .into_iter()
            .filter(|s| cfg.seat(s).is_some_and(|x| x.agent == Agent::Claude))
            .collect();
        for ancestor in folder.ancestors() {
            let md = ancestor.join(".claude").join("CLAUDE.md");
            if !md.is_file() {
                continue;
            }
            let own = folders::key_string(&ancestor.join(".claude"));
            for s in &affected {
                let seat = cfg.seat(s).expect("validated config");
                if folders::key_string(&seat.config_dir()) != own {
                    by_file.entry(md.clone()).or_default().push(s.to_string());
                }
            }
        }
    }
    by_file
        .into_iter()
        .map(|(md, mut seats)| {
            seats.sort();
            seats.dedup();
            finding(
                Level::Warn,
                format!(
                    "{} sits above folders of seat(s) {} and is loaded into their sessions. Move it, or give the seat that owns it its own config_dir",
                    md.display(),
                    seats.join(", ")
                ),
            )
        })
        .collect()
}

/// A folder that is in the config more than once, with different owners. It works by the last entry.
fn folders_given_twice(cfg: &Config) -> Vec<Finding> {
    let mut by_place: BTreeMap<String, Vec<&crate::config::Folder>> = BTreeMap::new();
    for f in &cfg.folders {
        let at = folders::key_string(&paths::expand(&f.path));
        by_place.entry(at).or_default().push(f);
    }
    by_place
        .into_values()
        .filter(|all| all.iter().any(|f| f.owner != all[0].owner))
        .map(|all| {
            let owners: Vec<&str> = all.iter().map(|f| f.owner.as_str()).collect();
            let last = all[all.len() - 1];
            finding(
                Level::Warn,
                format!(
                    "folder {} is in the config {} times, for {}; the last one counts. `seat link <owner> {}` gives all \
                     of them one owner",
                    last.path,
                    all.len(),
                    owners.join(" and "),
                    quote::typed(&last.path)
                ),
            )
        })
        .collect()
}

/// A repair that was tried: what it did, or why it stopped.
pub struct Tried {
    pub fix: Fix,
    pub did: anyhow::Result<Vec<String>>,
}

/// Try every repair doctor knows for `findings`; one that fails doesn't stop the others. Whether it helped shows only
/// when the findings are looked for again: see [`outcome`].
pub fn fix(cfg: &Config, exe: &Path, findings: &[Finding]) -> Vec<Tried> {
    findings
        .iter()
        .filter_map(|f| f.fix.clone())
        .map(|fix| Tried {
            did: repair(cfg, exe, &fix),
            fix,
        })
        .collect()
}

/// What came of the repairs, by what a new look still finds: a line each, and whether all of it is repaired.
pub fn outcome(tried: Vec<Tried>, now: &[Finding]) -> (Vec<String>, bool) {
    let (mut lines, mut all) = (Vec::new(), true);
    for Tried { fix, did } in tried {
        let still = now.iter().find(|f| f.fix.as_ref() == Some(&fix));
        match (did, still) {
            (Ok(done), None) => lines.extend(done.into_iter().map(|d| format!("fixed: {d}"))),
            (Ok(done), Some(f)) => {
                all = false;
                let mut line = format!("not fixed: {}", f.message);
                if !done.is_empty() {
                    line.push_str(&format!(" (tried: {})", done.join("; ")));
                }
                lines.push(line);
            }
            (Err(e), _) => {
                all = false;
                lines.push(format!("not fixed: {}{e:#}", fix.whose()));
            }
        }
    }
    (lines, all)
}

impl Fix {
    fn whose(&self) -> String {
        match self {
            Fix::ReinstallShim => "the claude shim: ".into(),
            Fix::Hooks(n)
            | Fix::DesktopDefaultFolder(n)
            | Fix::Skills(n)
            | Fix::Wiring(n)
            | Fix::Sandbox(n) => format!("seat '{n}': "),
        }
    }
}

fn repair(cfg: &Config, exe: &Path, fix: &Fix) -> anyhow::Result<Vec<String>> {
    let seat = |name: &str| cfg.seat(name).expect("validated config");
    Ok(match fix {
        Fix::Hooks(name) => {
            let on = claude::install_hooks(cfg, seat(name), exe)?;
            let what = if on { "installed" } else { "removed" };
            vec![format!("seat '{name}': hooks {what}")]
        }
        Fix::ReinstallShim => {
            shim::install(exe)?;
            vec!["claude shim reinstalled".into()]
        }
        Fix::DesktopDefaultFolder(name) => {
            let mut file = crate::edit::ConfigFile::open()?;
            file.set_seat_desktop(name, "user_data_dir", "default")?;
            file.save()?;
            vec![format!(
                "seat '{name}': desktop uses the app's default data folder (user_data_dir = \"default\")"
            )]
        }
        // What it leaves alone is a finding of its own.
        Fix::Wiring(name) => crate::wiring::bring_in_line(cfg, seat(name), exe)?.changed,
        Fix::Sandbox(name) => crate::sandbox::enforce(cfg, seat(name))?
            .map(|note| format!("seat '{name}': {note}"))
            .into_iter()
            .collect(),
        Fix::Skills(name) => {
            let keep = crate::skills::Edited::Keep;
            let installed = crate::skills::install(cfg, seat(name), exe, keep)?;
            vec![format!(
                "seat '{name}': skills installed{}",
                crate::hybrid::install_note(&installed)
            )]
        }
    })
}

pub fn report(findings: &[Finding]) -> String {
    if findings.is_empty() {
        return "all good\n".into();
    }
    let mut out = String::new();
    for f in findings {
        let tag = match f.level {
            Level::Error => "error",
            Level::Warn => "warn ",
            Level::Info => "info ",
        };
        let fixable = if f.fix.is_some() { " [--fix]" } else { "" };
        out += &format!("{tag}  {}{fixable}\n", f.message);
    }
    out
}
