//! `seat clean`: what builds up around the seats, and, only when asked, moving it to the trash. It reports by
//! default. Nothing is ever deleted for good, `~/.claude` and `~/.codex` are never moved, and a configured seat's own
//! data only gives up the session folders of projects that are gone, and only with `--stale`.

use crate::config::{Agent, Config, Seat};
use crate::{board, desktop, folders, init, machine, paths, runlog, sentinel, usage};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What a seat's folder holds that grows with use.
const GROWS: [&str; 5] = ["projects", "todos", "shell-snapshots", "debug", "statsig"];

/// The flag that moves an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Move {
    /// `--apply`: caches and seatwise's own leftovers.
    Apply,
    /// `--apply --orphans`: folders no seat uses, which may hold a login or history.
    Orphans,
    /// `--apply --stale`: a seat's session folders for projects that are gone.
    Stale,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    /// `cache`, `update`, `state`, `config-folder`, `desktop-data` or `sessions`.
    pub kind: &'static str,
    pub path: PathBuf,
    pub bytes: u64,
    /// `None`: it is left alone, and `note` says why.
    pub moved_by: Option<Move>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeatSizes {
    pub seat: String,
    pub dir: PathBuf,
    pub sizes: BTreeMap<&'static str, u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: u32,
    pub seats: Vec<SeatSizes>,
    /// seatwise's own logs, which rotate by themselves.
    pub log_bytes: u64,
    pub items: Vec<Item>,
}

/// Bytes of the files in `path`, by their metadata; links are not followed.
fn size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| size(&e.path()))
        .sum()
}

/// A folder's entries, sorted.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn changed(path: &Path) -> String {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| format!("changed {}", runlog::date(d.as_secs())))
        .unwrap_or_default()
}

/// How far into a folder links are looked for: its own entries and theirs (`skills/x`, `projects/y`).
const LINK_DEPTH: u8 = 2;

fn links(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for e in entries(dir) {
        if e.is_symlink() {
            out.extend(e.canonicalize().ok());
        } else if depth > 1 && e.is_dir() {
            links(&e, depth - 1, out);
        }
    }
}

/// What of this setup must stay where it is.
struct Kept {
    /// The agents' and seats' folders and everything their links lead to, resolved.
    roots: Vec<PathBuf>,
    /// The config as written, to find folders it names. `None` when it can't be read: then nothing is known about
    /// what it names.
    config_text: Option<String>,
    /// A seat's folder is given as a relative path: nothing can then safely be called unused.
    relative: bool,
}

impl Kept {
    fn of(cfg: &Config) -> Self {
        let home = paths::home();
        let seats: Vec<PathBuf> = cfg
            .seats
            .iter()
            .flat_map(|s| [Some(s.config_dir()), desktop::data_dir(s)])
            .flatten()
            .collect();
        let relative = cfg.seats.iter().any(Seat::has_relative_folder);
        let variables = Agent::ALL
            .iter()
            .filter_map(|a| std::env::var_os(a.home_var()))
            .map(PathBuf::from);
        let mut roots = Vec::new();
        for dir in [
            home.join(Agent::Claude.default_dir()),
            home.join(Agent::Codex.default_dir()),
            desktop::app_support().join("Claude"),
        ]
        .into_iter()
        .chain(seats)
        .chain(variables)
        {
            links(&dir, LINK_DEPTH, &mut roots);
            roots.extend(dir.canonicalize().ok());
        }
        Kept {
            roots,
            config_text: config_text(&paths::config_file()),
            relative,
        }
    }

    /// Whether something of the setup reaches into `dir` or holds it, or the config names it.
    fn uses(&self, dir: &Path) -> bool {
        let at = real(dir);
        let text = self.config_text.as_deref().unwrap_or_default();
        let below = paths::contract(dir)
            .trim_start_matches('~')
            .replace('\\', "/");
        let named = [
            paths::contract(dir),
            dir.display().to_string(),
            format!("$HOME{below}"),
            format!("${{HOME}}{below}"),
        ];
        self.roots.iter().any(|r| overlap(&at, r))
            || named.iter().any(|n| {
                text.match_indices(n.as_str()).any(|(i, _)| {
                    // `~/.claude-old` is not a mention of `~/.claude-o`.
                    !text[i + n.len()..]
                        .starts_with(|c: char| c.is_alphanumeric() || "-_.".contains(c))
                })
            })
    }

    /// Why `--orphans` leaves everything, if it does.
    fn unsure(&self) -> Option<&'static str> {
        if self.config_text.is_none() {
            Some("the config couldn't be read, so nothing is safe to call unused: left alone")
        } else {
            self.relative.then_some(
                "a seat's folder in the config is a relative path, so nothing is safe to call unused: left alone",
            )
        }
    }
}

/// The config's text; empty when there is none yet, `None` when it exists and can't be read.
fn config_text(file: &Path) -> Option<String> {
    crate::store::read_text(file)
        .ok()
        .map(Option::unwrap_or_default)
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// `path` with its folder's links resolved, if that is still inside the home folder.
fn in_home(path: &Path) -> Option<PathBuf> {
    let home = paths::home().canonicalize().ok()?;
    let at = path.parent()?.canonicalize().ok()?.join(path.file_name()?);
    (at.starts_with(&home) && at != home).then_some(at)
}

/// Whether `dir` holds what Claude Code or Codex keep in a config folder. Plugins and other programs also use
/// `~/.claude-*` names.
fn holds_agent_data(dir: &Path) -> bool {
    let marks: &[&str] = if name(dir).starts_with(".codex-") {
        &["auth.json", "config.toml", "sessions"]
    } else {
        &[".claude.json", ".credentials.json", "projects"]
    };
    marks.iter().any(|m| dir.join(m).exists())
}

/// `~/.claude-*` and `~/.codex-*` folders no seat uses.
fn unused_config_folders(kept: &Kept) -> Vec<Item> {
    entries(&paths::home())
        .into_iter()
        .filter(|p| {
            let n = name(p);
            (n.starts_with(".claude-") || n.starts_with(".codex-")) && p.is_dir()
        })
        .filter(|p| !kept.uses(p))
        .map(|p| {
            let (moved_by, note) = if p.is_symlink() {
                (None, "a link: left alone".to_string())
            } else if init::other_tools(&p) {
                (None, "another tool's, or a backup: left alone".to_string())
            } else if !holds_agent_data(&p) {
                (
                    None,
                    "doesn't look like a config folder: left alone".to_string(),
                )
            } else if let Some(why) = kept.unsure() {
                (None, why.to_string())
            } else {
                let login = p.join(".credentials.json").is_file()
                    || p.join("auth.json").is_file()
                    || usage::keychain_has(&usage::keychain_service_for(&p, false));
                let login = if login { ", holds a login" } else { "" };
                (
                    Some(Move::Orphans),
                    format!("no seat uses it ({}{login})", changed(&p)),
                )
            };
            Item {
                kind: "config-folder",
                bytes: size(&p),
                path: p,
                moved_by,
                note,
            }
        })
        .collect()
}

/// The desktop app's `Claude-*` data folders no seat owns.
fn unused_desktop_data(cfg: &Config, kept: &Kept) -> Vec<Item> {
    // Without the process list, any of these folders may be the one an app is running on.
    let running = desktop::running(cfg).ok();
    entries(&desktop::app_support())
        .into_iter()
        .filter(|p| name(p).starts_with("Claude-") && p.is_dir() && !p.is_symlink())
        .filter(|p| !kept.uses(p))
        .map(|p| {
            let open = running.as_ref().map(|running| {
                running
                    .iter()
                    .any(|i| i.data_dir.as_deref().is_some_and(|d| real(d) == real(&p)))
            });
            let left = if name(&p) == "Claude-3p" {
                Some("may be the app's own: left alone")
            } else {
                match open {
                    Some(true) => Some("no seat owns it, but a desktop app is running on it"),
                    Some(false) => kept.unsure(),
                    None => {
                        Some("the process list couldn't be read, so an app may be running on it")
                    }
                }
            };
            Item {
                kind: "desktop-data",
                bytes: size(&p),
                moved_by: left.is_none().then_some(Move::Orphans),
                note: left.map_or_else(
                    || format!("desktop data no seat owns ({})", changed(&p)),
                    str::to_string,
                ),
                path: p,
            }
        })
        .collect()
}

fn caches(cfg: &Config) -> Vec<Item> {
    let home = paths::home();
    let mut out: Vec<Item> = [
        "Library/Caches/claude-cli-nodejs",
        ".cache/claude-cli-nodejs",
    ]
    .iter()
    .map(|p| home.join(p))
    .filter(|p| p.is_dir() && !p.is_symlink())
    .map(|p| Item {
        kind: "cache",
        bytes: size(&p),
        path: p,
        moved_by: Some(Move::Apply),
        note: "Claude Code's cache, rebuilt as needed".into(),
    })
    .collect();
    let busy = desktop::running(cfg).map_or(true, |r| !r.is_empty()) || desktop::updater_running();
    out.extend(
        entries(&home.join("Library/Caches/com.anthropic.claudefordesktop.ShipIt"))
            .into_iter()
            .filter(|p| name(p).starts_with("update.") && p.is_dir() && !p.is_symlink())
            .map(|p| Item {
                kind: "update",
                bytes: size(&p),
                path: p,
                moved_by: (!busy).then_some(Move::Apply),
                note: if busy {
                    "a desktop update; the app or its updater may be running, so it is left alone"
                        .into()
                } else {
                    "what is left of a desktop update; the app downloads it again if needed".into()
                },
            }),
    );
    out
}

/// What seatwise keeps per seat, for seats the config no longer has. Another config on this data folder can have the
/// seat: a check or usage is then asked for again, but a wiring record says which servers are seatwise's, so only those
/// of 0.21.1 and before go, which nothing reads.
fn leftover_state(cfg: &Config) -> Vec<Item> {
    let wired = board::dir().join("wired");
    [
        paths::data_dir().join("check"),
        paths::data_dir().join("usage"),
        wired.clone(),
    ]
    .iter()
    .flat_map(|d| entries(d))
    .filter(|p| p.extension().is_some_and(|x| x == "json"))
    .filter(|p| {
        p.file_stem().is_some_and(|s| {
            let s = s.to_string_lossy();
            let name = crate::kept::name_of(&s);
            cfg.seat(name).is_none() && !(p.starts_with(&wired) && name.len() < s.len())
        })
    })
    .map(|p| Item {
        kind: "state",
        bytes: size(&p),
        path: p,
        moved_by: Some(Move::Apply),
        note: "seatwise's, for a seat that is gone".into(),
    })
    .collect()
}

/// Snapshots and histories of seatwise 0.21.1 and before: nothing uses them, whichever config it is.
fn old_copies() -> Vec<Item> {
    crate::sync::old_copies()
        .unwrap_or_default()
        .into_iter()
        .map(|c| Item {
            kind: "state",
            bytes: size(&c.dir),
            path: c.dir,
            moved_by: Some(Move::Apply),
            note: if c.logins.is_empty() {
                "copies seatwise 0.21.1 or before made of a seat's files; not used any more".into()
            } else {
                "copies seatwise 0.21.1 or before made of a seat's files, a login among them; not used any more".into()
            },
        })
        .collect()
}

/// Why a seat's session folders must all stay, if they must.
fn sessions_stay(cfg: &Config, seat: &Seat) -> Option<&'static str> {
    let home = paths::home();
    let defaults = [Agent::Claude, Agent::Codex].map(|a| real(&home.join(a.default_dir())));
    let dir = seat.config_dir();
    let projects = dir.join("projects");
    let at = real(&projects);
    if seat.is_default_location() || defaults.iter().any(|d| overlap(&real(&dir), d)) {
        Some("~/.claude is never touched")
    } else if seat.has_relative_folder()
        || projects.is_symlink()
        || defaults.iter().any(|d| overlap(&at, d))
        || cfg
            .seats
            .iter()
            .any(|o| o.name != seat.name && real(&o.config_dir().join("projects")) == at)
    {
        Some("its session folder is shared or a link: left alone")
    } else {
        None
    }
}

/// The session folders of projects a seat knows that no longer exist. Only projects under the home folder count: a
/// path elsewhere may be a disk that isn't plugged in.
fn stale_sessions(cfg: &Config, seat: &Seat) -> Vec<Item> {
    if seat.agent != Agent::Claude {
        return Vec::new();
    }
    let home = paths::home();
    let file = crate::state::file(seat);
    // Which projects the seat knows: unknown when its state file can't be read, which is said, not taken as none.
    let projects = crate::state::read(seat).and_then(|s| s.map(|s| s.projects()).transpose());
    let projects: Vec<PathBuf> = match projects {
        Ok(projects) => projects.unwrap_or_default(),
        Err(e) => {
            return vec![Item {
                kind: "state",
                bytes: size(&file),
                path: file,
                moved_by: None,
                note: format!(
                    "can't be read, so which of seat {}'s projects are gone is unknown: {e:#}",
                    seat.name
                ),
            }];
        }
    };
    let (dead, live): (Vec<&PathBuf>, Vec<&PathBuf>) = projects
        .iter()
        .partition(|p| p.starts_with(&home) && folders::gone(p));
    // Two paths can share a session folder name: one that isn't gone keeps it.
    let live: BTreeSet<PathBuf> = live
        .iter()
        .map(|p| sentinel::sessions_dir(seat, p))
        .collect();
    let dirs: BTreeSet<PathBuf> = dead
        .iter()
        .map(|p| sentinel::sessions_dir(seat, p))
        .filter(|d| !live.contains(d) && d.is_dir() && !d.is_symlink())
        .collect();
    let stay = sessions_stay(cfg, seat);
    dirs.into_iter()
        .map(|d| Item {
            kind: "sessions",
            bytes: size(&d),
            path: d,
            moved_by: stay.is_none().then_some(Move::Stale),
            note: format!(
                "seat {}'s sessions for a project that is gone{}",
                seat.name,
                stay.map(|why| format!("; {why}")).unwrap_or_default()
            ),
        })
        .collect()
}

pub fn report(cfg: &Config) -> Report {
    let kept = Kept::of(cfg);
    let seats = cfg
        .seats
        .iter()
        .map(|s| SeatSizes {
            seat: s.name.clone(),
            dir: s.config_dir(),
            sizes: GROWS
                .iter()
                .map(|g| (*g, size(&s.config_dir().join(g))))
                .collect(),
        })
        .collect();
    let mut items = caches(cfg);
    items.extend(leftover_state(cfg));
    items.extend(old_copies());
    items.extend(unused_config_folders(&kept));
    items.extend(unused_desktop_data(cfg, &kept));
    items.extend(cfg.seats.iter().flat_map(|s| stale_sessions(cfg, s)));
    for item in &mut items {
        if item.moved_by.is_some() && in_home(&item.path).is_none() {
            item.moved_by = None;
            item.note = "a link leads it outside your home folder: left alone".into();
        }
    }
    Report {
        schema: machine::SCHEMA,
        seats,
        log_bytes: size(&runlog::dir()),
        items,
    }
}

pub fn human(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB"] {
        if n < 1000.0 {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1000.0;
    }
    format!("{n:.1} GB")
}

impl Item {
    pub fn line(&self) -> String {
        format!(
            "  {}  {}  {}",
            paths::contract(&self.path),
            human(self.bytes),
            self.note
        )
    }
}

impl Report {
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec!["Seats (kept):".to_string()];
        for s in &self.seats {
            let sizes: Vec<String> = GROWS
                .iter()
                .filter(|g| s.sizes[**g] > 0)
                .map(|g| format!("{g} {}", human(s.sizes[*g])))
                .collect();
            out.push(format!(
                "  {}  {}  {}",
                s.seat,
                paths::contract(&s.dir),
                if sizes.is_empty() {
                    "nothing on disk".into()
                } else {
                    sizes.join(" · ")
                }
            ));
        }
        out.push(
            "  Claude Code deletes old terminal sessions itself (cleanupPeriodDays, default 30) and keeps the desktop \
             app's at any age unless desktopSessionCleanupPeriodDays is set. Both go in a seat's settings or a preset; \
             managed settings can override them."
                .into(),
        );
        out.push(format!(
            "seatwise's logs: {} (they rotate by themselves)",
            human(self.log_bytes)
        ));
        for (title, moved_by) in [
            ("Leftovers (--apply)", Some(Move::Apply)),
            (
                "No seat of this config uses these (--apply --orphans)",
                Some(Move::Orphans),
            ),
            (
                "Sessions of projects that are gone (--apply --stale)",
                Some(Move::Stale),
            ),
            ("Left alone", None),
        ] {
            let items: Vec<&Item> = self
                .items
                .iter()
                .filter(|i| i.moved_by == moved_by)
                .collect();
            if !items.is_empty() {
                out.push(format!("\n{title}:"));
                out.extend(items.iter().map(|i| i.line()));
            }
        }
        out
    }

    /// What `--apply` with these flags moves.
    pub fn chosen(&self, orphans: bool, stale: bool) -> Vec<&Item> {
        self.items
            .iter()
            .filter(|i| match i.moved_by {
                Some(Move::Apply) => true,
                Some(Move::Orphans) => orphans,
                Some(Move::Stale) => stale,
                None => false,
            })
            .collect()
    }
}

/// Why `path` can't be moved to the trash, as far as that is known before trying.
pub fn no_trash(path: &Path) -> Option<&'static str> {
    if in_home(path).is_none() {
        Some("it is outside your home folder")
    } else if cfg!(windows) {
        Some("seatwise can't use the Recycle Bin")
    } else {
        None
    }
}

/// Moves `path`, which must be inside the home folder, to the trash: `~/.Trash` on macOS, the XDG trash on other
/// Unixes. A rename only; what can't be renamed there stays where it is.
pub fn trash(path: &Path) -> Result<PathBuf> {
    let home = paths::home();
    if let Some(why) = no_trash(path) {
        bail!("{why}; remove it yourself");
    }
    let mac = cfg!(target_os = "macos");
    let root = if mac {
        home.join(".Trash")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.starts_with(&home) && !p.components().any(|c| c.as_os_str() == ".."))
            .filter(|p| in_home(&p.join("Trash")).is_some() || !p.exists())
            .unwrap_or_else(|| home.join(".local/share"))
            .join("Trash")
    };
    let files = if mac {
        root.clone()
    } else {
        root.join("files")
    };
    std::fs::create_dir_all(&files)?;
    if !mac {
        std::fs::create_dir_all(root.join("info"))?;
    }
    let base = name(path);
    let free = (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base} {n}"),
        })
        .find(|n| {
            files.join(n).symlink_metadata().is_err()
                && (mac || !root.join("info").join(format!("{n}.trashinfo")).exists())
        })
        .context("no free name in the trash")?;
    let to = files.join(&free);
    let info = root.join("info").join(format!("{free}.trashinfo"));
    if !mac {
        crate::store::write(&info, trash_info(path))?;
    }
    if let Err(e) = std::fs::rename(path, &to) {
        if !mac {
            let _ = std::fs::remove_file(&info);
        }
        return Err(e).context("couldn't move it to the trash");
    }
    Ok(to)
}

/// The XDG trash's record of where a file was, so it can be restored.
fn trash_info(path: &Path) -> String {
    let mut encoded = String::new();
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!(
        "[Trash Info]\nPath={encoded}\nDeletionDate={}\n",
        runlog::stamp().replace(' ', "T")
    )
}

/// The services of Claude Code's login items in the keychain. Only attributes are listed (`security dump-keychain`
/// without `-d`), so no secret is read, and only these names are kept. `SEATWISE_KEYCHAIN_DUMP` names a file standing
/// in for the listing (used by the tests).
fn login_items() -> Result<BTreeSet<String>> {
    let dump = if let Some(file) = std::env::var_os("SEATWISE_KEYCHAIN_DUMP") {
        std::fs::read_to_string(file)?
    } else if !cfg!(target_os = "macos") {
        bail!(
            "the keychain audit is for macOS; elsewhere each folder keeps its login in .credentials.json"
        );
    } else if std::env::var_os("SEATWISE_NO_KEYCHAIN").is_some() {
        bail!("SEATWISE_NO_KEYCHAIN is set, so the keychain isn't looked at");
    } else {
        let out = std::process::Command::new("/usr/bin/security")
            .arg("dump-keychain")
            .output()
            .context("couldn't list the keychain")?;
        if !out.status.success() {
            bail!("`security dump-keychain` failed");
        }
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    Ok(dump
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("\"svce\"<blob>=\"")?
                .strip_suffix('"')
        })
        .filter(|s| s.starts_with("Claude Code-credentials"))
        .map(str::to_string)
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct Login {
    pub service: String,
    /// The seat whose config folder it belongs to.
    pub seat: Option<String>,
    /// Else a folder of this computer that it belongs to.
    pub folder: Option<PathBuf>,
}

impl Login {
    pub fn line(&self) -> String {
        let whose = match (&self.seat, &self.folder) {
            (Some(seat), _) => format!("seat {seat}"),
            (None, Some(dir)) => format!("{}, which no seat uses", paths::contract(dir)),
            (None, None) => {
                "no folder of a seat or ~/.claude-* matches: if you don't need it, remove it in \
                             Keychain Access"
                    .into()
            }
        };
        format!("{}  {whose}", self.service)
    }
}

/// Whose each of Claude Code's login items is. Read only: nothing is removed.
pub fn keychain(cfg: &Config) -> Result<Vec<Login>> {
    let home = paths::home();
    let mut folders = vec![(home.join(".claude"), true)];
    folders.extend(
        entries(&home)
            .into_iter()
            .filter(|p| name(p).starts_with(".claude-") && p.is_dir())
            .map(|p| (p, false)),
    );
    Ok(login_items()?
        .into_iter()
        .map(|service| {
            let seat = cfg
                .seats
                .iter()
                .find(|s| s.agent == Agent::Claude && usage::keychain_service(s) == service)
                .map(|s| s.name.clone());
            let folder = folders
                .iter()
                .find(|(d, default)| usage::keychain_service_for(d, *default) == service)
                .map(|(d, _)| d.clone());
            Login {
                service,
                seat,
                folder,
            }
        })
        .collect())
}

// ---- a project's allow list -----------------------------------------------------------------------------------

/// What `seat clean --project` would do to a project's `.claude/settings.local.json`: its allow list loses the exact
/// Bash commands (one-off answers that piled up) and repeated rules; rules with a `*` and every other setting stay.
#[derive(Debug, Clone, Serialize)]
pub struct Prune {
    /// The file as it was read.
    text: String,
    pub file: PathBuf,
    /// Rules in the allow list now.
    pub rules: usize,
    /// Of those, exact Bash commands, which go.
    pub exact: usize,
    /// Repeated rules, which go.
    pub repeated: usize,
    /// The rules that stay.
    pub kept: Vec<String>,
    /// The file's other settings, which stay as they are.
    pub other: Vec<String>,
}

impl Prune {
    pub fn changes(&self) -> bool {
        self.exact + self.repeated > 0
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "{}: {} allow rule(s), {} of them exact Bash commands{}",
            paths::contract(&self.file),
            self.rules,
            self.exact,
            if self.repeated > 0 {
                format!(", {} repeated", self.repeated)
            } else {
                String::new()
            }
        )];
        if !self.changes() {
            out.push("  nothing to prune".into());
            return out;
        }
        const SHOWN: usize = 8;
        let more = self.kept.len().saturating_sub(SHOWN);
        out.push(format!(
            "  would keep {} rule(s): {}{}",
            self.kept.len(),
            if self.kept.is_empty() {
                "none".to_string()
            } else {
                self.kept[..self.kept.len().min(SHOWN)].join(", ")
            },
            if more > 0 {
                format!(" and {more} more (`--json` lists them)")
            } else {
                String::new()
            }
        ));
        if !self.other.is_empty() {
            out.push(format!(
                "  and its other settings: {}",
                self.other.join(", ")
            ));
        }
        out.push(
            "  the file as it is goes to the trash first; Claude Code asks again for the commands it drops".into(),
        );
        out
    }
}

/// Refuse the settings that are an agent's or a seat's own rather than a project's: the home folder's, and anything
/// that is, or links, into one of their folders.
fn only_a_project(cfg: &Config, project: &Path) -> Result<()> {
    let home = paths::home();
    let cwd = std::env::current_dir()?;
    let resolved = |p: &Path| folders::key(&folders::normalize(p, &cwd));
    let at = folders::normalize(project, &cwd);
    let file = resolved(&crate::settings::local_file(&at));
    let variables = Agent::ALL
        .iter()
        .filter_map(|a| std::env::var_os(a.home_var()))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let own = Agent::ALL
        .iter()
        .map(|a| home.join(a.default_dir()))
        .chain(cfg.seats.iter().map(Seat::config_dir))
        .chain(variables)
        .any(|dir| {
            let dir = resolved(&dir);
            file.starts_with(&dir) || folders::key(&at).starts_with(&dir)
        });
    if own || folders::key(&at) == resolved(&home) {
        bail!(
            "{} isn't a project: seat clean never rewrites the home folder's, an agent's or a seat's own settings",
            paths::contract(project)
        );
    }
    Ok(())
}

/// Look at a project's `.claude/settings.local.json`.
pub fn prune_plan(cfg: &Config, project: &Path) -> Result<Prune> {
    only_a_project(cfg, project)?;
    read_plan(crate::settings::local_file(project))
}

fn read_plan(file: PathBuf) -> Result<Prune> {
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("no {} to prune", paths::contract(&file)))?;
    let json: serde_json::Value = serde_json::from_str(&text)
        .with_context(|| format!("{} isn't valid JSON", paths::contract(&file)))?;
    // A rule that isn't text is one this version doesn't know: written back without it, it would be lost.
    let allow: Vec<String> = match json["permissions"].get("allow") {
        None => Vec::new(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| {
            crate::error::UserError::new(format!(
                "permissions.allow in {} isn't a list of text rules, so it was left alone",
                paths::contract(&file)
            ))
        })?,
    };
    let mut seen = BTreeSet::new();
    let mut kept = Vec::new();
    let (mut exact, mut repeated) = (0, 0);
    for r in &allow {
        if sentinel::exact_bash(r) {
            exact += 1;
        } else if !seen.insert(r.clone()) {
            repeated += 1;
        } else {
            kept.push(r.clone());
        }
    }
    let mut other: Vec<String> = json
        .as_object()
        .map(|o| o.keys().filter(|k| *k != "permissions").cloned().collect())
        .unwrap_or_default();
    if let Some(p) = json["permissions"].as_object() {
        other.extend(
            p.keys()
                .filter(|k| *k != "allow")
                .map(|k| format!("permissions.{k}")),
        );
    }
    Ok(Prune {
        file,
        text,
        rules: allow.len(),
        exact,
        repeated,
        kept,
        other,
    })
}

/// Move the file to the trash, then write it back without the rules `plan` drops (or not at all, when nothing would
/// be left). Returns where the original went.
pub fn prune_apply(plan: &Prune) -> Result<PathBuf> {
    // Changed since it was shown: show it again rather than drop what wasn't shown.
    let changed = || {
        anyhow::anyhow!(
            "{} changed since it was read; run it again",
            paths::contract(&plan.file)
        )
    };
    if std::fs::read_to_string(&plan.file)? != plan.text {
        return Err(changed());
    }
    // What is written comes from the text that was shown, whatever is in the file by now.
    let mut json: serde_json::Value = serde_json::from_str(&plan.text)?;
    json["permissions"]["allow"] = serde_json::Value::from(plan.kept.clone());
    if plan.kept.is_empty() {
        if let Some(p) = json["permissions"].as_object_mut() {
            p.remove("allow");
        }
        if json["permissions"]
            .as_object()
            .is_some_and(|p| p.is_empty())
            && let Some(o) = json.as_object_mut()
        {
            o.remove("permissions");
        }
    }
    let empty = json.as_object().is_some_and(|o| o.is_empty());
    let to = trash(&plan.file)?;
    // Claude Code may have added a rule in the last moment: then that file goes back.
    if std::fs::read_to_string(&to).ok().as_ref() != Some(&plan.text) {
        crate::store::put_new(&to, &plan.file)
            .with_context(|| format!("it is in the trash: {}", paths::contract(&to)))?;
        return Err(changed());
    }
    let text = serde_json::to_string_pretty(&json)? + "\n";
    if !empty && !crate::store::write_new(&plan.file, text)? {
        // Written anew while the old one went: that one stays.
        return Err(changed().context(format!(
            "the file as it was is in the trash: {}",
            paths::contract(&to)
        )));
    }
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(config_text: Option<String>) -> Kept {
        Kept {
            roots: Vec::new(),
            config_text,
            relative: false,
        }
    }

    #[test]
    fn a_config_that_cannot_be_read_leaves_everything_alone() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should be: it exists, and can't be read.
        let damaged = dir.path().join("config.toml");
        std::fs::create_dir(&damaged).unwrap();
        assert!(kept(config_text(&damaged)).unsure().is_some());
    }

    #[test]
    fn a_config_that_is_not_there_yet_names_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let text = config_text(&dir.path().join("config.toml"));
        assert_eq!(text.as_deref(), Some(""));
        assert!(kept(text).unsure().is_none());
    }

    #[test]
    fn a_config_that_names_a_folder_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        crate::store::write(&file, "dir = \"~/.claude-spare\"\n").unwrap();
        let k = kept(config_text(&file));
        assert!(k.uses(&paths::home().join(".claude-spare")));
        assert!(!k.uses(&paths::home().join(".claude-spar")));
    }
}
