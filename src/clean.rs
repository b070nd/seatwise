//! `seat clean`: what builds up around the seats, and, only when asked, moving it to the trash. It reports by
//! default. Nothing is ever deleted for good, `~/.claude` and `~/.codex` are never moved, and a configured seat's own
//! data only gives up the session folders of projects that are gone, and only with `--stale`.

use crate::config::{Agent, Config, Seat};
use crate::{board, desktop, folders, init, paths, runlog, sentinel, usage};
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

/// Whether something of the setup reaches into `dir`: a seat's folder or desktop data, a link at the top of a seat's
/// folder, the config naming it, or `CLAUDE_CONFIG_DIR`.
fn used(cfg: &Config, config_text: &str, dir: &Path) -> bool {
    let at = real(dir);
    let inside = |p: &Path| real(p).starts_with(&at);
    let named = [paths::contract(dir), dir.display().to_string()];
    cfg.seats.iter().any(|s| {
        inside(&s.config_dir())
            || desktop::data_dir(s).is_some_and(|d| inside(&d))
            || entries(&s.config_dir())
                .iter()
                .any(|e| e.is_symlink() && inside(e))
    }) || named.iter().any(|n| {
        config_text.match_indices(n.as_str()).any(|(i, _)| {
            // `~/.claude-old` is not a mention of `~/.claude-o`.
            !config_text[i + n.len()..]
                .starts_with(|c: char| c.is_alphanumeric() || "-_.".contains(c))
        })
    }) || std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|d| inside(Path::new(&d)))
}

/// Whether `dir` holds what Claude Code or Codex keep in a config folder. Plugins and other programs also use
/// `~/.claude-*` names.
fn looks_like_config(dir: &Path) -> bool {
    let marks: &[&str] = if name(dir).starts_with(".codex-") {
        &["auth.json", "config.toml", "sessions"]
    } else {
        &[".claude.json", ".credentials.json", "projects"]
    };
    marks.iter().any(|m| dir.join(m).exists())
}

/// `~/.claude-*` and `~/.codex-*` folders no seat uses.
fn unused_config_folders(cfg: &Config, config_text: &str) -> Vec<Item> {
    entries(&paths::home())
        .into_iter()
        .filter(|p| {
            let n = name(p);
            (n.starts_with(".claude-") || n.starts_with(".codex-")) && p.is_dir()
        })
        .filter(|p| !used(cfg, config_text, p))
        .map(|p| {
            let (moved_by, note) = if p.is_symlink() {
                (None, "a link: left alone".to_string())
            } else if init::other_tools(&p) {
                (None, "another tool's, or a backup: left alone".to_string())
            } else if !looks_like_config(&p) {
                (
                    None,
                    "doesn't look like a config folder: left alone".to_string(),
                )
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
fn unused_desktop_data(cfg: &Config, config_text: &str) -> Vec<Item> {
    let running = desktop::running(cfg);
    entries(&paths::home().join("Library/Application Support"))
        .into_iter()
        .filter(|p| name(p).starts_with("Claude-") && p.is_dir() && !p.is_symlink())
        .filter(|p| !used(cfg, config_text, p))
        .map(|p| {
            let open = running
                .iter()
                .any(|i| i.data_dir.as_deref().is_some_and(|d| real(d) == real(&p)));
            Item {
                kind: "desktop-data",
                bytes: size(&p),
                moved_by: (!open).then_some(Move::Orphans),
                note: if open {
                    "no seat owns it, but a desktop app is running on it".into()
                } else {
                    format!("desktop data no seat owns ({})", changed(&p))
                },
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
    let busy = !desktop::running(cfg).is_empty() || desktop::updater_running();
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
                    "a desktop update; the app or its updater is running, so it is left alone"
                        .into()
                } else {
                    "what is left of a desktop update; the app downloads it again if needed".into()
                },
            }),
    );
    out
}

/// What seatwise keeps per seat, for seats the config no longer has.
fn leftover_state(cfg: &Config) -> Vec<Item> {
    [
        paths::data_dir().join("check"),
        paths::data_dir().join("usage"),
        board::dir().join("wired"),
    ]
    .iter()
    .flat_map(|d| entries(d))
    .filter(|p| p.extension().is_some_and(|x| x == "json"))
    .filter(|p| {
        p.file_stem()
            .is_some_and(|s| cfg.seat(&s.to_string_lossy()).is_none())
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

/// The session folders of projects a seat knows that no longer exist. Only projects under the home folder count: a
/// path elsewhere may be a disk that isn't plugged in.
fn stale_sessions(seat: &Seat) -> Vec<Item> {
    if seat.agent != Agent::Claude {
        return Vec::new();
    }
    let home = paths::home();
    let projects: Vec<PathBuf> = std::fs::read_to_string(seat.state_file())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            Some(
                v.get("projects")?
                    .as_object()?
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    // Two paths can share a session folder name: one that exists keeps it.
    let live: BTreeSet<PathBuf> = projects
        .iter()
        .filter(|p| p.exists() || !p.starts_with(&home))
        .map(|p| sentinel::sessions_dir(seat, p))
        .collect();
    let gone: BTreeSet<PathBuf> = projects
        .iter()
        .map(|p| sentinel::sessions_dir(seat, p))
        .filter(|d| !live.contains(d) && d.is_dir() && !d.is_symlink())
        .collect();
    gone.into_iter()
        .map(|d| {
            let kept = seat.is_default_location();
            Item {
                kind: "sessions",
                bytes: size(&d),
                path: d,
                moved_by: (!kept).then_some(Move::Stale),
                note: format!(
                    "seat {}'s sessions for a project that is gone{}",
                    seat.name,
                    if kept {
                        "; ~/.claude is never touched"
                    } else {
                        ""
                    }
                ),
            }
        })
        .collect()
}

pub fn report(cfg: &Config) -> Report {
    let config_text = std::fs::read_to_string(paths::config_file()).unwrap_or_default();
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
    items.extend(unused_config_folders(cfg, &config_text));
    items.extend(unused_desktop_data(cfg, &config_text));
    items.extend(cfg.seats.iter().flat_map(stale_sessions));
    Report {
        schema: 1,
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
                    "nothing yet".into()
                } else {
                    sizes.join(" · ")
                }
            ));
        }
        out.push(
            "  Claude Code prunes old sessions itself: to keep less, set cleanupPeriodDays (default 30; in the \
             desktop app, desktopSessionCleanupPeriodDays) in a seat's settings or a preset."
                .into(),
        );
        out.push(format!(
            "seatwise's logs: {} (they rotate by themselves)",
            human(self.log_bytes)
        ));
        for (title, moved_by) in [
            ("Leftovers (--apply)", Some(Move::Apply)),
            (
                "No seat uses these (--apply --orphans)",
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

/// Moves `path`, which must be inside the home folder, to the trash: `~/.Trash` on macOS, the XDG trash on other
/// Unixes. A rename only; what can't be renamed there stays where it is.
pub fn trash(path: &Path) -> Result<PathBuf> {
    let home = paths::home();
    if !path.starts_with(&home) || folders::key_string(path) == folders::key_string(&home) {
        bail!("it is outside your home folder; move it yourself");
    }
    if cfg!(windows) {
        bail!("seatwise can't use the Recycle Bin; remove it yourself");
    }
    let mac = cfg!(target_os = "macos");
    let root = if mac {
        home.join(".Trash")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.starts_with(&home))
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
        std::fs::write(&info, trash_info(path))?;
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
