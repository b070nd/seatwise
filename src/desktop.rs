//! `seat desktop <seat>`: the Claude desktop app on a seat (macOS).
//!
//! Every seat runs the same installed app, with its own data folder (`--user-data-dir`, the desktop's own login and
//! settings) and the seat's environment (`CLAUDE_CONFIG_DIR`, `SEATWISE_SEAT`, `BROWSER`), so the Claude Code
//! sessions it starts are on that seat. No copies of the app are needed.
//!
//! What the app doesn't do for us, and this module does:
//! - one instance per data folder: `open -n` happily starts a second one on the same folder;
//! - a warning before a first sign-in while other instances run: macOS hands the Google sign-in answer (a
//!   `claude://` link) to the oldest running instance, which ignores it, so the new one never signs in;
//! - finding instances started without a seat (from the Dock or Finder) or with an outdated environment.

use crate::config::{Config, Link, Seat};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_APP: &str = "/Applications/Claude.app";

pub(crate) fn app_support() -> PathBuf {
    crate::paths::home().join("Library/Application Support")
}

/// The app bundle a seat runs.
pub fn app(seat: &Seat) -> PathBuf {
    seat.desktop
        .as_ref()
        .and_then(|d| d.app.as_deref())
        .map(crate::paths::expand)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_APP))
}

/// The seat's data folder; `None` is the app's default folder (no `--user-data-dir`).
pub fn data_dir(seat: &Seat) -> Option<PathBuf> {
    match seat
        .desktop
        .as_ref()
        .and_then(|d| d.user_data_dir.as_deref())
    {
        Some("default") => None,
        Some(dir) => Some(crate::paths::expand(dir)),
        None => Some(app_support().join(format!("Claude-{}", seat.name))),
    }
}

/// The folder the app actually uses for a seat.
fn data_dir_or_default(seat: &Seat) -> PathBuf {
    data_dir(seat).unwrap_or_else(|| app_support().join("Claude"))
}

/// The environment the app gets for a seat. The app inherits the login session's environment from launchd, never
/// the shell's, so this is all it gets from us.
pub fn env_for(seat: &Seat, exe: &Path) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if !seat.is_default_location() {
        env.push(("CLAUDE_CONFIG_DIR", seat.config_dir().display().to_string()));
    }
    env.push(("SEATWISE_SEAT", seat.name.clone()));
    if seat.link() != Link::System {
        env.push(("BROWSER", exe.display().to_string()));
    }
    env
}

/// A running desktop instance (its main process).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub pid: u32,
    pub started: String,
    pub app: PathBuf,
    /// `None`: the app's default data folder.
    pub data_dir: Option<PathBuf>,
    pub seat: Option<String>,
    pub config_dir: Option<String>,
    pub browser: Option<String>,
}

impl Instance {
    fn data_dir_or_default(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| app_support().join("Claude"))
    }

    pub fn label(&self) -> String {
        format!(
            "pid {}, started {}, data {}",
            self.pid,
            self.started,
            crate::paths::contract(&self.data_dir_or_default())
        )
    }
}

/// One process as `ps` shows it: pid, start time, command line, environment (as one string).
#[derive(Debug, Clone)]
struct Raw {
    pid: u32,
    started: String,
    command: String,
    env: String,
}

/// The value of `--user-data-dir=` in a command line (it may contain spaces: it ends at the next ` --`).
fn user_data_dir_arg(command: &str) -> Option<PathBuf> {
    let start = command.find("--user-data-dir=")? + "--user-data-dir=".len();
    let rest = &command[start..];
    let end = rest.find(" --").unwrap_or(rest.len());
    let value = rest[..end].trim().trim_matches('"');
    (!value.is_empty()).then(|| PathBuf::from(value))
}

/// The value of `KEY=` in `ps eww` output, where variables are separated by spaces. A value ends where the next
/// ` NAME=` starts, so values may contain spaces.
fn env_value(env: &str, key: &str) -> Option<String> {
    let padded = format!(" {env}");
    let needle = format!(" {key}=");
    let start = padded.find(&needle)? + needle.len();
    let rest = &padded[start..];
    let mut end = rest.len();
    for (i, _) in rest.match_indices(' ') {
        let name: String = rest[i + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && rest[i + 1 + name.len()..].starts_with('=')
        {
            end = i;
            break;
        }
    }
    Some(rest[..end].to_string())
}

/// The app bundles seats run: the default one and any set in `[seat.desktop]`.
fn apps(cfg: &Config) -> Vec<PathBuf> {
    let mut apps = vec![PathBuf::from(DEFAULT_APP)];
    for seat in &cfg.seats {
        let a = app(seat);
        if !apps.contains(&a) {
            apps.push(a);
        }
    }
    apps
}

/// Which of `apps` a process is the main process of: its executable sits directly in `<app>/Contents/MacOS/`.
/// Helpers live in `Contents/Frameworks`, and Claude Code sessions run a `claude.app` of their own inside the data
/// folder, so neither matches.
fn main_process_app(command: &str, apps: &[PathBuf]) -> Option<PathBuf> {
    apps.iter()
        .find(|a| {
            let prefix = format!("{}/Contents/MacOS/", a.display());
            command.starts_with(&prefix)
                && !command[prefix.len()..]
                    .split(" --")
                    .next()
                    .unwrap_or_default()
                    .contains('/')
        })
        .cloned()
}

fn parse(raw: &[Raw], apps: &[PathBuf]) -> Vec<Instance> {
    raw.iter()
        .filter_map(|r| {
            let app = main_process_app(&r.command, apps)?;
            Some(Instance {
                pid: r.pid,
                started: r.started.clone(),
                app,
                data_dir: user_data_dir_arg(&r.command),
                seat: env_value(&r.env, "SEATWISE_SEAT"),
                config_dir: env_value(&r.env, "CLAUDE_CONFIG_DIR"),
                browser: env_value(&r.env, "BROWSER"),
            })
        })
        .collect()
}

/// `ps` output, or a file standing in for it (`SEATWISE_DESKTOP_PS`: per line, tab-separated pid, start time,
/// command, environment; used by the tests). A listing that can't be read is an error, never an empty one.
fn raw_processes(apps: &[PathBuf]) -> Result<Vec<Raw>> {
    if let Some(file) = std::env::var_os("SEATWISE_DESKTOP_PS") {
        return Ok(crate::store::read_text(Path::new(&file))
            .context("reading the process list")?
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(4, '\t');
                Some(Raw {
                    pid: f.next()?.trim().parse().ok()?,
                    started: f.next()?.to_string(),
                    command: f.next()?.to_string(),
                    env: f.next().unwrap_or_default().to_string(),
                })
            })
            .collect());
    }
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let out = std::process::Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,lstart=,command="])
        .output()
        .context("reading the process list: running /bin/ps")?;
    if !out.status.success() {
        bail!("reading the process list: /bin/ps failed ({})", out.status);
    }
    let mut found = Vec::new();
    for l in String::from_utf8_lossy(&out.stdout).lines() {
        let main = (|| {
            let (pid, rest) = l.trim_start().split_once(' ')?;
            // `lstart` is five words ("Sun Nov  2 22:43:01 2026", single-digit days padded), then the command.
            let (words, command) = after_words(rest, 5)?;
            let started = words.join(" ");
            let command = command.to_string();
            main_process_app(&command, apps)?;
            Some((pid, started, command))
        })();
        let Some((pid, started, command)) = main else {
            continue;
        };
        // The environment of our own processes: `ps eww` prints it after the command.
        let full = std::process::Command::new("/bin/ps")
            .args(["eww", "-o", "command=", "-p", pid])
            .output()
            .context("reading the process list: running /bin/ps")?;
        let full = String::from_utf8_lossy(&full.stdout).trim().to_string();
        let env = full
            .strip_prefix(command.trim())
            .map(str::to_string)
            .unwrap_or_default();
        if let Ok(pid) = pid.parse() {
            found.push(Raw {
                pid,
                started,
                command,
                env,
            });
        }
    }
    Ok(found)
}

/// The first `n` whitespace-separated words of `s`, and the rest after them.
fn after_words(s: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut words = Vec::new();
    let mut rest = s;
    for _ in 0..n {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        words.push(&rest[..end]);
        rest = &rest[end..];
    }
    Some((words, rest.trim_start()))
}

/// `ps` start time (`Sun Nov 22 22:59:18 2026`) as `2026-11-22 22:59:18`, which sorts like the log's timestamps.
fn iso_start(lstart: &str) -> Option<String> {
    let w: Vec<&str> = lstart.split_whitespace().collect();
    let [_, mon, day, time, year] = w[..] else {
        return None;
    };
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| *m == mon)?
        + 1;
    Some(format!(
        "{year}-{month:02}-{:02} {time}",
        day.parse::<u32>().ok()?
    ))
}

/// The warnings and errors in `log`, each with the instances that were running when it was written. All instances
/// write to one file with no pid or data folder on a line, so a line naming a pid is attributed to it, and any other
/// line lists every instance started before it. `who` is (pid, name, start in log time).
fn attribute(log: &str, who: &[(u32, String, String)], max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in log.lines() {
        let Some(stamp) = line.get(..19) else {
            continue;
        };
        if !(line[19..].starts_with(" [warn]") || line[19..].starts_with(" [error]")) {
            continue;
        }
        let digits: Vec<&str> = line.split(|c: char| !c.is_ascii_digit()).collect();
        let named: Vec<&str> = who
            .iter()
            .filter(|(pid, ..)| digits.contains(&pid.to_string().as_str()))
            .map(|(_, n, _)| n.as_str())
            .collect();
        let running: Vec<&str> = who
            .iter()
            .filter(|(.., start)| start.as_str() <= stamp)
            .map(|(_, n, _)| n.as_str())
            .collect();
        let tag = if !named.is_empty() {
            format!("pid of {}", named.join(", "))
        } else if running.is_empty() {
            "no instance running now was up yet".to_string()
        } else {
            format!("running: {}", running.join(", "))
        };
        let text: String = line.chars().take(170).collect();
        out.push(format!("  {text}\n      ({tag})"));
    }
    let skip = out.len().saturating_sub(max);
    out.split_off(skip)
}

/// `seat doctor --desktop`: the running instances, and the recent problems in their shared log.
pub fn log_report(cfg: &Config) -> Vec<String> {
    if !cfg!(target_os = "macos") {
        return vec!["the desktop app report is for macOS".into()];
    }
    let mut out = Vec::new();
    let instances = match running(cfg) {
        Ok(i) => {
            if i.is_empty() {
                out.push("no Claude desktop instance is running".into());
            }
            i
        }
        Err(e) => {
            out.push(format!("which desktop instances run is unknown: {e:#}"));
            Vec::new()
        }
    };
    let mut who = Vec::new();
    for i in &instances {
        let name = i.seat.clone().unwrap_or_else(|| "no seat".into());
        out.push(format!("{name}: {}", i.label()));
        if let Some(start) = iso_start(&i.started) {
            who.push((i.pid, name, start));
        }
    }
    let log = crate::paths::home().join("Library/Logs/Claude/main.log");
    // The tail is enough: the file is large and the question is what went wrong lately.
    let text = std::fs::File::open(&log)
        .ok()
        .and_then(|mut f| {
            use std::io::{Read, Seek, SeekFrom};
            let len = f.metadata().ok()?.len();
            f.seek(SeekFrom::Start(len.saturating_sub(1 << 20))).ok()?;
            let mut b = Vec::new();
            f.read_to_end(&mut b).ok()?;
            Some(String::from_utf8_lossy(&b).into_owned())
        })
        .unwrap_or_default();
    let found = attribute(&text, &who, 30);
    out.push(format!(
        "\n{}: one file for every instance; last warnings and errors, with the instances running at the time",
        crate::paths::contract(&log)
    ));
    if found.is_empty() {
        out.push("  none".into());
    }
    out.extend(found);
    out
}

/// Whether an app updater (ShipIt) may be at work: only `pgrep` finding none says it isn't. With
/// `SEATWISE_DESKTOP_PS` set (the tests) it never is.
pub fn updater_running() -> bool {
    cfg!(target_os = "macos")
        && std::env::var_os("SEATWISE_DESKTOP_PS").is_none()
        && !std::process::Command::new("/usr/bin/pgrep")
            .args(["-x", "ShipIt"])
            .stdout(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.code() == Some(1))
}

/// The desktop instances running now.
pub fn running(cfg: &Config) -> Result<Vec<Instance>> {
    let apps = apps(cfg);
    Ok(parse(&raw_processes(&apps)?, &apps))
}

/// The desktop instances of the default app running now, before there is a config (`seat init`).
pub fn running_default_app() -> Result<Vec<Instance>> {
    let apps = [PathBuf::from(DEFAULT_APP)];
    Ok(parse(&raw_processes(&apps)?, &apps))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    crate::folders::key_string(a) == crate::folders::key_string(b)
}

/// Started with launchd's environment only: from the Dock, Finder, Spotlight, a login item, or a relaunch by the app.
fn plain(i: &Instance) -> bool {
    i.seat.is_none() && i.config_dir.is_none()
}

/// The seat whose own data folder a plain instance has open, when that seat's sessions live outside `~/.claude`.
/// That instance shows the seat's desktop login but reads Code sessions from `~/.claude`, so the seat's sessions
/// look gone.
fn hijacked_seat<'a>(cfg: &'a Config, i: &Instance) -> Option<&'a Seat> {
    if !plain(i) {
        return None;
    }
    cfg.seats.iter().find(|s| {
        s.agent == crate::config::Agent::Claude
            && !s.is_default_location()
            && same_dir(&data_dir_or_default(s), &i.data_dir_or_default())
    })
}

fn hijacked_message(seat: &Seat, i: &Instance) -> String {
    format!(
        "the desktop app on seat '{}''s data folder runs without the seat ({}): it was opened from the Dock, Finder, \
         Spotlight or a login item, so its Code tab reads ~/.claude and the seat's sessions and environments don't \
         show. Nothing is lost; they are in {}",
        seat.name,
        i.label(),
        crate::paths::contract(&seat.config_dir())
    )
}

/// The Claude Code config folder an instance's sessions use (`~/.claude` without `CLAUDE_CONFIG_DIR`).
fn instance_config_dir(i: &Instance) -> PathBuf {
    i.config_dir
        .as_deref()
        .map(crate::paths::expand)
        .unwrap_or_else(|| crate::paths::home().join(".claude"))
}

/// An instance in the app's default data folder whose sessions use `config_dir` (started from the Dock for
/// `~/.claude`, or with `CLAUDE_CONFIG_DIR` set by hand or by a setup from before seatwise): that folder holds the
/// desktop login of the seat living in `config_dir`.
pub fn on_default_data_dir(instances: &[Instance], config_dir: &Path) -> bool {
    instances
        .iter()
        .any(|i| i.data_dir.is_none() && same_dir(&instance_config_dir(i), config_dir))
}

/// Whether instance `i` runs in the app's default data folder for seat `seat`: started for it by name, with its
/// config folder set by hand, or from the Dock for a seat living in `~/.claude`.
fn runs_default_for(cfg: &Config, i: &Instance, seat: &Seat) -> bool {
    i.data_dir.is_none()
        && match i.seat.as_deref() {
            Some(name) => cfg.seat(name).is_some_and(|x| x.name == seat.name),
            None => same_dir(&instance_config_dir(i), &seat.config_dir()),
        }
}

/// The seat whose desktop app runs in the app's default data folder while its config gives it a folder of its own:
/// `user_data_dir = "default"` keeps that folder's desktop login. `None` when a seat already claims the default
/// folder, or more than one seat would.
pub fn default_folder_seat(cfg: &Config, running: &[Instance]) -> Option<String> {
    let claude = || {
        cfg.seats
            .iter()
            .filter(|s| s.agent == crate::config::Agent::Claude)
    };
    if claude().any(|s| data_dir(s).is_none()) {
        return None;
    }
    let explicit = |s: &Seat| {
        s.desktop
            .as_ref()
            .is_some_and(|d| d.user_data_dir.is_some())
    };
    let mut seats = claude()
        .filter(|s| !explicit(s))
        .filter(|s| running.iter().any(|i| runs_default_for(cfg, i, s)));
    let seat = seats.next()?;
    seats.next().is_none().then(|| seat.name.clone())
}

fn default_folder_hint(name: &str) -> String {
    format!(
        "add `user_data_dir = \"default\"` under [seat.desktop] for seat '{name}' to keep that login \
         (`seat doctor --fix` adds it)"
    )
}

/// Whether instance `i` is the one that makes `adopt` the default-folder seat.
fn adopted(cfg: &Config, i: &Instance, adopt: Option<&str>) -> bool {
    adopt
        .and_then(|name| cfg.seat(name))
        .is_some_and(|s| runs_default_for(cfg, i, s))
}

/// What can refuse to start a seat's desktop app, as far as it shows without changing anything. [`restart`] asks
/// before it quits, so a refusal doesn't leave the app closed.
fn openable(cfg: &Config, seat: &Seat) -> Result<()> {
    if seat.agent != crate::config::Agent::Claude {
        bail!(
            "seat '{}' runs Codex, which has no desktop app here",
            seat.name
        );
    }
    if !cfg.is_enabled(seat) {
        bail!(
            "seat '{}' is disabled (`seat enable {}`)",
            seat.name,
            seat.name
        );
    }
    if std::env::var_os("SEATWISE_OPEN").is_none() {
        if !cfg!(target_os = "macos") {
            bail!("`seat desktop` supports macOS only for now");
        }
        let app = app(seat);
        if !app.is_dir() {
            bail!(
                "{} doesn't exist; set `app` in [seat.desktop] for seat '{}'",
                app.display(),
                seat.name
            );
        }
    }
    if let crate::sandbox::State::Unknown(why) = crate::sandbox::state(cfg, seat) {
        bail!(
            "seat '{}': sandbox not set, so not opened: {why}",
            seat.name
        );
    }
    Ok(())
}

/// Start a seat's desktop app, unless it already runs. Returns what happened, one line per point.
pub fn open(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<String>> {
    openable(cfg, seat)?;
    let mut notes = Vec::new();
    if let Some(change) = crate::compact::enforce(cfg, seat)? {
        notes.push(change.note("the seat's settings.json"));
    }
    if let Some(n) = crate::sandbox::enforce(cfg, seat)
        .with_context(|| format!("seat '{}': sandbox not set, so not opened", seat.name))?
    {
        notes.push(n);
    }
    match crate::wiring::ensure(cfg, seat, exe) {
        Ok(n) => notes.extend(n),
        Err(e) => notes.push(format!("team wiring not updated: {e:#}")),
    }
    let opener = std::env::var_os("SEATWISE_OPEN").map(PathBuf::from);
    let app = app(seat);
    let data = data_dir_or_default(seat);
    let running = running(cfg)?;
    if default_folder_seat(cfg, &running).as_deref() == Some(seat.name.as_str()) {
        return Ok(vec![format!(
            "seat '{}' desktop already runs in the app's default data folder; not starting a second one with a \
             new, signed-out folder. {}",
            seat.name,
            default_folder_hint(&seat.name)
        )]);
    }
    if let Some(i) = running
        .iter()
        .find(|i| same_dir(&i.data_dir_or_default(), &data))
    {
        if let Some(s) = hijacked_seat(cfg, i).filter(|s| s.name == seat.name) {
            return Err(crate::error::UserError::new(hijacked_message(s, i))
                .resolution(format!(
                    "seat desktop {} --quit (or Cmd-Q in that window), then: seat desktop {} --own-folder, so a Dock launch can't do \
                     this again; then: seat desktop {}",
                    seat.name, seat.name, seat.name
                ))
                .into());
        }
        let mut out = vec![format!(
            "seat '{}' desktop is already running ({}); not starting a second instance on the same data folder",
            seat.name,
            i.label()
        )];
        if let Some(diff) = stale(cfg, i, exe) {
            out.push(format!(
                "it runs with an older setup ({diff}): `seat desktop {} --restart` restarts it on the seat", seat.name
            ));
        }
        out.extend(notes);
        return Ok(out);
    }
    let mut out = notes;
    if !data.exists() && !running.is_empty() {
        out.push(format!(
            "note: seat '{}' has no desktop data folder yet, so it will ask you to sign in while {} other Claude \
             window(s) run. A Google sign-in answers through a claude:// link, which macOS hands to the oldest \
             running Claude, so it never arrives. Sign in with your email (you type the code into the app), or quit \
             the other Claude windows until this one is signed in.",
            seat.name,
            running.len()
        ));
    }
    let mut cmd =
        std::process::Command::new(opener.unwrap_or_else(|| PathBuf::from("/usr/bin/open")));
    cmd.arg("-n").arg("-a").arg(&app);
    for (k, v) in env_for(seat, exe) {
        cmd.arg("--env").arg(format!("{k}={v}"));
    }
    if let Some(dir) = data_dir(seat) {
        cmd.arg("--args")
            .arg(format!("--user-data-dir={}", dir.display()));
    }
    let output = cmd.output().context("starting the desktop app")?;
    if !output.status.success() {
        bail!(
            "open failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    // `open` prints nothing; the tests' stand-in prints what it was given.
    out.extend(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_string),
    );
    out.push(format!(
        "started the desktop app on seat '{}' (data {})",
        seat.name,
        crate::paths::contract(&data)
    ));
    Ok(out)
}

/// The instance running on a seat's data folder, whether it was started for the seat or not (a Claude opened from
/// the Dock on the seat's folder is that seat's window too).
pub fn instance_of<'a>(seat: &Seat, running: &'a [Instance]) -> Option<&'a Instance> {
    let data = data_dir_or_default(seat);
    running
        .iter()
        .find(|i| same_dir(&i.data_dir_or_default(), &data))
}

/// What is wrong with a seat's running desktop window, in a few words, when restarting it on the seat would fix it.
pub fn problem(cfg: &Config, seat: &Seat, i: &Instance, exe: &Path) -> Option<String> {
    if hijacked_seat(cfg, i).is_some_and(|s| s.name == seat.name) {
        return Some(
            "opened from the Dock, without the seat: its Code tab shows ~/.claude, not the seat's sessions".into(),
        );
    }
    stale(cfg, i, exe).map(|d| format!("runs with an older setup ({d})"))
}

/// How long [`quit`] waits for the app to go.
const QUIT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Quit a seat's desktop app the way Cmd-Q does: the app gets SIGTERM and runs its own quit (it saves its state
/// and stops its Code sessions). Waits until it has exited.
pub fn quit(cfg: &Config, seat: &Seat) -> Result<Vec<String>> {
    if seat.agent != crate::config::Agent::Claude {
        bail!(
            "seat '{}' runs Codex, which has no desktop app here",
            seat.name
        );
    }
    let running = running(cfg)?;
    let Some(i) = instance_of(seat, &running) else {
        return Ok(vec![format!("seat '{}' desktop isn't running", seat.name)]);
    };
    let label = i.label();
    quit_pid(cfg, i.pid, &label, &format!("seat '{}' desktop", seat.name))?;
    Ok(vec![format!("quit seat '{}' desktop ({label})", seat.name)])
}

/// Send the app's main process `pid` SIGTERM, so it runs its own quit, and wait until it has exited. `who` names it
/// in the error.
fn quit_pid(cfg: &Config, pid: u32, label: &str, who: &str) -> Result<()> {
    // `kill`, or the tests' stand-in for it.
    let killer = std::env::var_os("SEATWISE_KILL").unwrap_or_else(|| "/bin/kill".into());
    let output = std::process::Command::new(killer)
        .args(["-TERM", &pid.to_string()])
        .output()
        .context("asking the desktop app to quit")?;
    if !output.status.success() {
        bail!(
            "couldn't quit the desktop app ({label}): {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let until = std::time::Instant::now() + QUIT_WAIT;
    while self::running(cfg)
        .with_context(|| format!("{who} was asked to quit; whether it has is unknown"))?
        .iter()
        .any(|i| i.pid == pid)
    {
        if std::time::Instant::now() > until {
            return Err(crate::error::UserError::new(format!(
                "{who} is still running {}s after it was asked to quit ({label})",
                QUIT_WAIT.as_secs()
            ))
            .resolution(
                "It may be asking something in its window; answer it or quit it there (Cmd-Q)",
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Ok(())
}

/// Quit a seat's desktop app if it runs, then start it on the seat: the fix for a window opened from the Dock on
/// the seat's data folder, or one running with an older setup.
pub fn restart(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<String>> {
    openable(cfg, seat)?;
    let mut out = quit(cfg, seat)?;
    out.extend(open(cfg, seat, exe)?);
    Ok(out)
}

/// Move a seat's desktop data out of the app's default folder into one of its own (`Claude-<seat>`), and drop
/// `user_data_dir = "default"` from its config. While a seat lives in the default folder, every Claude opened from
/// the Dock, Finder, Spotlight or a login item lands on its data without the seat, and its sessions look gone.
/// Afterwards such a window gets a new, signed-out folder instead. The app must not be running on that folder.
pub fn own_folder(cfg: &Config, seat: &Seat) -> Result<Vec<String>> {
    if seat.agent != crate::config::Agent::Claude {
        bail!(
            "seat '{}' runs Codex, which has no desktop app here",
            seat.name
        );
    }
    if data_dir(seat).is_some() {
        return Ok(vec![format!(
            "seat '{}' desktop already has a data folder of its own ({})",
            seat.name,
            crate::paths::contract(&data_dir_or_default(seat))
        )]);
    }
    let from = data_dir_or_default(seat);
    if let Some(i) = running(cfg)?
        .iter()
        .find(|i| same_dir(&i.data_dir_or_default(), &from))
    {
        return Err(crate::error::UserError::new(format!(
            "a Claude desktop instance runs on that folder ({})",
            i.label()
        ))
        .resolution(format!(
            "seat desktop {} --quit (or Cmd-Q in that window), then: seat desktop {} --own-folder",
            seat.name, seat.name
        ))
        .into());
    }
    let to = app_support().join(format!("Claude-{}", seat.name));
    let occupied = std::fs::read_dir(&to).is_ok_and(|mut d| d.next().is_some());
    if occupied {
        bail!(
            "{} already exists and isn't empty; move it away first",
            crate::paths::contract(&to)
        );
    }
    let mut out = Vec::new();
    if from.is_dir() {
        let _ = std::fs::remove_dir(&to);
        std::fs::rename(&from, &to)
            .with_context(|| format!("moving {} to {}", from.display(), to.display()))?;
        out.push(format!(
            "moved {} to {} (its desktop login, sessions and settings)",
            crate::paths::contract(&from),
            crate::paths::contract(&to)
        ));
        let n = repoint(&to, &from, &to);
        if n > 0 {
            out.push(format!(
                "pointed {n} file(s) that named the old folder (scratch workspaces, plugins) at the new one"
            ));
        }
    }
    let mut file = crate::edit::ConfigFile::open()?;
    file.unset_seat_desktop(&seat.name, "user_data_dir")?;
    if let Err(e) = file.save() {
        if out.is_empty() {
            return Err(e);
        }
        std::fs::rename(&to, &from).ok();
        return Err(e.context("the config couldn't be updated, so the folder was moved back"));
    }
    out.push(format!(
        "seat '{}': user_data_dir = \"default\" removed; its desktop now uses {}",
        seat.name,
        crate::paths::contract(&to)
    ));
    out.push(format!(
        "a Claude opened from the Dock now gets a new, signed-out folder and can't hide this seat's sessions. \
         Start this seat with `seat desktop {}` (or claude-desktop-{})",
        seat.name, seat.name
    ));
    Ok(out)
}

/// Rewrite `old/` to `new/` in the app's JSON files under `dir` (session records name their scratch workspaces and
/// plugins by absolute path). Other files are left alone. Returns how many files changed.
fn repoint(dir: &Path, old: &Path, new: &Path) -> usize {
    let (old, new) = (format!("{}/", old.display()), format!("{}/", new.display()));
    let mut changed = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let p = e.path();
            if kind.is_dir() {
                stack.push(p);
            } else if kind.is_file()
                && p.extension().is_some_and(|x| x == "json")
                && e.metadata().is_ok_and(|m| m.len() < 16 << 20)
                && let Ok(text) = std::fs::read_to_string(&p)
                && text.contains(&old)
                && crate::store::write(&p, text.replace(&old, &new)).is_ok()
            {
                changed += 1;
            }
        }
    }
    changed
}

/// How long [`update`] waits between looks at the app's version.
const POLL: Duration = Duration::from_secs(2);
/// How long the updater gets to relaunch the app after it swapped the bundle.
const SETTLE: Duration = Duration::from_secs(10);

/// What [`update`] needs from the machine; tests stand in for it.
pub trait Machine {
    fn running(&mut self) -> Result<Vec<Instance>>;
    fn quit(&mut self, seat: &Seat) -> Result<Vec<String>>;
    fn open(&mut self, seat: &Seat) -> Result<Vec<String>>;
    /// The version of the app bundle now on disk.
    fn version(&mut self, app: &Path) -> Option<String>;
    /// The version of a downloaded update waiting to replace `app`, if one waits.
    fn staged(&mut self, app: &Path) -> Option<String>;
    /// When the updater last installed an update.
    fn installed_at(&mut self) -> Option<String>;
    /// Quit a window that runs without a seat.
    fn quit_window(&mut self, i: &Instance) -> Result<Vec<String>>;
    fn wait(&mut self, time: Duration);
    /// The file that notes what an update under way has quit.
    fn record(&self) -> PathBuf;
}

/// This machine's desktop apps.
pub struct Local<'a> {
    pub cfg: &'a Config,
    pub exe: &'a Path,
}

impl Machine for Local<'_> {
    fn running(&mut self) -> Result<Vec<Instance>> {
        running(self.cfg)
    }

    fn record(&self) -> PathBuf {
        update_record()
    }

    fn quit(&mut self, seat: &Seat) -> Result<Vec<String>> {
        quit(self.cfg, seat)
    }

    fn open(&mut self, seat: &Seat) -> Result<Vec<String>> {
        open(self.cfg, seat, self.exe)
    }

    fn version(&mut self, app: &Path) -> Option<String> {
        bundle_version(app)
    }

    fn staged(&mut self, app: &Path) -> Option<String> {
        staged_version(&shipit_dir(), bundle_version(app).as_deref())
    }

    fn installed_at(&mut self) -> Option<String> {
        last_install(&shipit_dir())
    }

    fn quit_window(&mut self, i: &Instance) -> Result<Vec<String>> {
        quit_without_seat(self.cfg, i)
    }

    fn wait(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The version of an app bundle on disk (`CFBundleShortVersionString`).
pub fn bundle_version(app: &Path) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    if let Some(v) = std::fs::read_to_string(&plist)
        .ok()
        .as_deref()
        .and_then(plist_version)
    {
        return Some(v);
    }
    if !plist.is_file() {
        return None;
    }
    // A binary property list: macOS reads it for us.
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

/// The app updater's (ShipIt's) cache, which every instance of the app shares: the downloaded update waits in an
/// `update.*` folder there, named in `ShipItState.plist`, and `ShipIt_stderr.log` records each install.
/// `SEATWISE_SHIPIT` points elsewhere (the tests).
pub fn shipit_dir() -> PathBuf {
    std::env::var_os("SEATWISE_SHIPIT").map_or_else(
        || crate::paths::home().join("Library/Caches/com.anthropic.claudefordesktop.ShipIt"),
        PathBuf::from,
    )
}

/// The downloaded update bundle the updater would install, if it is still on disk.
fn staged_bundle(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("ShipItState.plist")).ok()?;
    let state: serde_json::Value = serde_json::from_str(&text).ok()?;
    let url = state.get("updateBundleURL")?.as_str()?;
    let path = PathBuf::from(url.strip_prefix("file://")?.replace("%20", " "));
    path.join("Contents/Info.plist").is_file().then_some(path)
}

/// The version of the downloaded update waiting to be installed: `None` when nothing waits, or what waits is not
/// newer than the version `installed`.
pub fn staged_version(dir: &Path, installed: Option<&str>) -> Option<String> {
    let v = bundle_version(&staged_bundle(dir)?)?;
    installed.is_none_or(|i| newer(&v, i)).then_some(v)
}

/// Whether version `a` comes after `b`, number by number; versions that aren't dotted numbers only have to differ.
fn newer(a: &str, b: &str) -> bool {
    let numbers = |v: &str| {
        v.split('.')
            .map(|n| n.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => a > b,
        _ => a != b,
    }
}

/// When the updater last installed an update (`2026-12-04 07:46:02`, local time, like the app's log).
pub fn last_install(dir: &Path) -> Option<String> {
    let log = std::fs::read(dir.join("ShipIt_stderr.log")).ok()?;
    // Only the end matters, and the log only grows.
    let tail = String::from_utf8_lossy(&log[log.len().saturating_sub(64 * 1024)..]).into_owned();
    tail.lines()
        .rev()
        .find(|l| l.contains("Installation completed successfully"))
        .and_then(|l| l.get(..19))
        .filter(|s| s.as_bytes().get(4) == Some(&b'-'))
        .map(str::to_string)
}

/// Seconds since an epoch of a `2026-12-04 07:46:02` time, for comparing two of them.
fn seconds(stamp: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| stamp.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, min, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from the civil calendar (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

/// How soon after an install a window without a seat counts as the updater's relaunch.
const RELAUNCH_WINDOW: i64 = 5 * 60;

/// Whether instance `i`, which runs without a seat, was started by the updater right after it installed an update
/// (at `installed`): the updater relaunches the app with launchd's environment, so without any seat.
pub fn relaunched_by_updater(i: &Instance, installed: Option<&str>) -> bool {
    let (Some(start), Some(at)) = (
        iso_start(&i.started).as_deref().and_then(seconds),
        installed.and_then(seconds),
    ) else {
        return false;
    };
    plain(i) && (0..=RELAUNCH_WINDOW).contains(&(start - at))
}

/// The app and its updater, as `seat desktop`, doctor and the TUI show them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Updater {
    /// The version of the app on disk.
    pub installed: Option<String>,
    /// A downloaded update waiting to be installed.
    pub staged: Option<String>,
    /// When the last update was installed.
    pub last_install: Option<String>,
}

impl Updater {
    /// This machine's, for the default app; `None` off macOS and in the tests.
    pub fn read() -> Option<Updater> {
        if !cfg!(target_os = "macos")
            || cfg!(test)
            || std::env::var_os("SEATWISE_DESKTOP_PS").is_some()
        {
            return None;
        }
        let dir = shipit_dir();
        let installed = bundle_version(Path::new(DEFAULT_APP));
        Some(Updater {
            staged: staged_version(&dir, installed.as_deref()),
            last_install: last_install(&dir),
            installed,
        })
    }

    /// One line: the version, and whether an update waits.
    pub fn line(&self) -> String {
        let v = self.installed.as_deref().unwrap_or("?");
        match &self.staged {
            Some(s) => format!("version {v}; {s} is downloaded and waits to be installed"),
            None => format!("version {v}; no update waiting"),
        }
    }
}

/// Quit a window that runs without a seat (one the updater relaunched), as Cmd-Q does.
pub fn quit_without_seat(cfg: &Config, i: &Instance) -> Result<Vec<String>> {
    if i.seat.is_some() {
        bail!("pid {} runs on a seat; quit it by its seat", i.pid);
    }
    quit_pid(cfg, i.pid, &i.label(), "the window without a seat")?;
    Ok(vec![format!(
        "quit a Claude window without a seat ({})",
        i.label()
    )])
}

/// `CFBundleShortVersionString` of an XML property list.
fn plist_version(text: &str) -> Option<String> {
    let (_, after) = text.split_once("<key>CFBundleShortVersionString</key>")?;
    let (v, _) = after
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?;
    Some(v.trim().to_string())
}

/// The seats whose desktop app runs, in config order, and the instances that are no seat's.
fn by_seat<'a>(cfg: &'a Config, running: &[Instance]) -> (Vec<&'a Seat>, Vec<Instance>) {
    let mut seats = Vec::new();
    let mut pids = Vec::new();
    for s in cfg
        .seats
        .iter()
        .filter(|s| s.agent == crate::config::Agent::Claude)
    {
        if let Some(i) = instance_of(s, running)
            && !pids.contains(&i.pid)
        {
            pids.push(i.pid);
            seats.push(s);
        }
    }
    let others = running
        .iter()
        .filter(|i| !pids.contains(&i.pid))
        .cloned()
        .collect();
    (seats, others)
}

fn names(seats: &[&Seat]) -> String {
    let names: Vec<&str> = seats.iter().map(|s| s.name.as_str()).collect();
    names.join(", ")
}

fn labels(instances: &[Instance]) -> String {
    let labels: Vec<String> = instances.iter().map(Instance::label).collect();
    labels.join("; ")
}

/// Where an update under way notes the seats it quits, until they run again. Only `--yes` writes it.
fn update_record() -> PathBuf {
    crate::paths::data_dir().join("desktop/update.json")
}

/// The seats an update noted in `record` and that don't run now.
fn left_closed<'a>(cfg: &'a Config, record: &Path, up: &[&Seat]) -> Result<Vec<&'a Seat>> {
    let noted: Vec<String> = crate::store::read_json(record)?.unwrap_or_default();
    Ok(noted
        .iter()
        .filter_map(|name| cfg.seat(name))
        .filter(|s| cfg.is_enabled(s) && !up.iter().any(|u| u.name == s.name))
        .collect())
}

fn interrupted(down: &[&Seat]) -> String {
    format!(
        "an earlier `seat desktop --update` was interrupted and left closed: {}",
        names(down)
    )
}

fn forget(record: &Path) -> Result<()> {
    match std::fs::remove_file(record) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("removing {}", record.display()))
        }
        _ => Ok(()),
    }
}

/// What doctor says about an update that was interrupted; nothing while one still runs.
fn update_left_over(cfg: &Config, running: &[Instance]) -> Result<Option<String>> {
    let record = update_record();
    if !record.exists() {
        return Ok(None);
    }
    let Some(_lock) = crate::store::try_lock(&record)? else {
        return Ok(None);
    };
    let down = left_closed(cfg, &record, &by_seat(cfg, running).0)?;
    Ok((!down.is_empty()).then(|| {
        format!(
            "{}. `seat desktop --update --yes` starts what it closed",
            interrupted(&down)
        )
    }))
}

/// `seat desktop --update`: every seat instance shares one updater cache, and updates fail while several run. So quit
/// them all, let one instance update alone, then start the others again. Without `yes` it only says what it would do.
///
/// When the updater has no update downloaded, there is nothing to install and it stops there, unless `anyway`: a
/// download the instances keep breaking for each other may need one instance alone to finish.
pub fn update(
    cfg: &Config,
    machine: &mut dyn Machine,
    yes: bool,
    anyway: bool,
    timeout: Duration,
    say: &mut dyn FnMut(String),
) -> Result<()> {
    let record = machine.record();
    // Held to the end: the record belongs to one update at a time.
    let Some(_lock) = crate::store::try_lock(&record)? else {
        say("another `seat desktop --update --yes` is running; let it finish".into());
        return Ok(());
    };
    let (seats, others) = by_seat(cfg, &machine.running()?);
    let down = left_closed(cfg, &record, &seats)?;
    if !down.is_empty() {
        say(interrupted(&down));
        if !yes {
            say("nothing done; `seat desktop --update --yes` starts them again".into());
            return Ok(());
        }
        if !others.is_empty() {
            bail!(
                "Claude desktop instances without a seat can hold a seat's data: quit them (Cmd-Q) and run this \
                 again ({})",
                labels(&others)
            );
        }
        start_all(machine, &down, say)?;
        forget(&record)?;
        say("started again; run `seat desktop --update` once more to update".into());
        return Ok(());
    }
    if yes {
        forget(&record)?;
    }
    let Some((&leader, rest)) = seats.split_first() else {
        let app = cfg
            .seats
            .iter()
            .find(|s| s.agent == crate::config::Agent::Claude)
            .map_or_else(|| PathBuf::from(DEFAULT_APP), app);
        if let Some(v) = machine.staged(&app) {
            say(format!(
                "no seat's desktop app is running; version {v} is downloaded and the app installs it when it next \
                 quits: start one seat with `seat desktop <seat>`, alone, and quit it once"
            ));
        } else {
            say("no seat's desktop app is running, so there is nothing to take turns with: start one with `seat desktop <seat>` and let it update".into());
        }
        if !others.is_empty() {
            say(format!("running without a seat: {}", labels(&others)));
        }
        return Ok(());
    };
    if let Some(s) = seats.iter().find(|s| !cfg.is_enabled(s)) {
        bail!(
            "seat '{}' is disabled, so its desktop app couldn't be started again: quit it yourself, or `seat enable {}`",
            s.name,
            s.name
        );
    }
    let app = app(leader);
    let Some(before) = machine.version(&app) else {
        bail!("can't read the version of {}", app.display());
    };
    let minutes = timeout.as_secs() / 60;
    let staged = machine.staged(&app);
    match &staged {
        Some(v) => say(format!("version {v} is downloaded and waits to replace {before}")),
        None if anyway => say(
            "no update is downloaded yet; --anyway: letting one seat run alone so the app can fetch one".into(),
        ),
        None => {
            say(format!(
                "nothing to update: {} is on version {before} and the updater has no newer version downloaded",
                app.display()
            ));
            say("if downloads keep failing while several seats run, `--anyway` lets one seat run alone to fetch one".into());
            return Ok(());
        }
    }
    if !yes {
        say(format!("would quit the desktop app of: {}", names(&seats)));
        say(format!(
            "would start '{}' alone and wait up to {minutes} min for {} to move on from version {before}",
            leader.name,
            app.display()
        ));
        if !rest.is_empty() {
            say(format!("would then start again: {}", names(rest)));
        }
        if !others.is_empty() {
            say(format!(
                "first quit these yourself (Cmd-Q), they run without a seat: {}",
                labels(&others)
            ));
        }
        say("nothing done; `seat desktop --update --yes` does it".into());
        return Ok(());
    }
    if !others.is_empty() {
        bail!(
            "Claude desktop instances without a seat share the updater cache too: quit them (Cmd-Q) and run this \
             again ({})",
            labels(&others)
        );
    }
    // Before the first window goes: from here on, being killed must not lose what to start again.
    let noted: Vec<&str> = seats.iter().map(|s| s.name.as_str()).collect();
    crate::store::write_json(&record, &noted)?;
    for (n, s) in seats.iter().enumerate() {
        match machine.quit(s) {
            Ok(lines) => lines.into_iter().for_each(&mut *say),
            Err(e) => {
                start_all(machine, &seats[..n], say)?;
                forget(&record)?;
                return Err(e.context(
                    "nothing was updated; the instances already quit were started again",
                ));
            }
        }
    }
    match machine.open(leader) {
        Ok(lines) => lines.into_iter().for_each(&mut *say),
        Err(e) => {
            start_all(machine, rest, say)?;
            return Err(e.context(format!("couldn't start '{}' to update", leader.name)));
        }
    }
    say(format!(
        "only '{}' runs now, on version {before}. Waiting up to {minutes} min for the update; if the app offers to \
         relaunch to update, accept",
        leader.name
    ));
    let mut updated = None;
    for _ in 0..timeout.as_secs().div_ceil(POLL.as_secs()) {
        machine.wait(POLL);
        // Unreadable while the updater swaps the bundle: look again.
        if let Some(v) = machine.version(&app).filter(|v| *v != before) {
            updated = Some(v);
            break;
        }
    }
    let mut again = rest.to_vec();
    match &updated {
        Some(v) => {
            say(format!("updated from {before} to {v}"));
            // The updater relaunches the app without the seat's environment.
            machine.wait(SETTLE);
            match machine.quit(leader) {
                Ok(lines) => {
                    lines.into_iter().for_each(&mut *say);
                    again.insert(0, leader);
                }
                Err(e) => say(format!(
                    "'{}' not restarted on its seat: {e:#}",
                    leader.name
                )),
            }
        }
        None => say(format!(
            "no new version after {minutes} min (still {before}): either it is up to date, or the update didn't apply"
        )),
    }
    // The relaunch can hold a data folder a seat needs, so it goes before the seats start; one more look afterwards
    // catches a late one. Without an update there was no relaunch.
    let installed_at = updated.as_ref().and_then(|_| machine.installed_at());
    let mut asked = Vec::new();
    let mut quit_relaunched = |machine: &mut dyn Machine, say: &mut dyn FnMut(String)| {
        // Not being able to look must not keep the seats from starting again.
        let running = machine.running().unwrap_or_else(|e| {
            say(format!("can't look for a relaunched window: {e:#}"));
            Vec::new()
        });
        for i in running {
            if asked.contains(&i.pid) || !relaunch_of(leader, &i, installed_at.as_deref()) {
                continue;
            }
            asked.push(i.pid);
            match machine.quit_window(&i) {
                Ok(lines) => {
                    say("the updater had relaunched the app without a seat:".into());
                    lines.into_iter().for_each(&mut *say);
                }
                Err(e) => say(format!("{e:#}")),
            }
        }
    };
    quit_relaunched(machine, say);
    let started = start_all(machine, &again, say);
    if started.is_ok() {
        forget(&record)?;
    }
    quit_relaunched(machine, say);
    // None ran before (they stop `--yes` above). One that isn't shown to be the relaunch may be someone's own.
    let left: Vec<Instance> = match machine.running() {
        Ok(now) => now.into_iter().filter(|i| i.seat.is_none()).collect(),
        Err(e) => {
            say(format!(
                "whether a Claude window without a seat is still open is unknown: {e:#}"
            ));
            Vec::new()
        }
    };
    if !left.is_empty() {
        say(format!(
            "a Claude window without a seat is still open; quit it (Cmd-Q) once you are done with it: {}",
            labels(&left)
        ));
    }
    started
}

/// Whether `i` is the updater's relaunch of `leader`'s app: started right after the install, on the app's default
/// data folder or the leader's.
fn relaunch_of(leader: &Seat, i: &Instance, installed_at: Option<&str>) -> bool {
    i.app == app(leader)
        && (i.data_dir.is_none()
            || same_dir(&i.data_dir_or_default(), &data_dir_or_default(leader)))
        && relaunched_by_updater(i, installed_at)
}

/// Start each seat's desktop app; one that fails doesn't keep the others closed.
fn start_all(
    machine: &mut dyn Machine,
    seats: &[&Seat],
    say: &mut dyn FnMut(String),
) -> Result<()> {
    let mut failed = Vec::new();
    for s in seats {
        match machine.open(s) {
            Ok(lines) => lines.into_iter().for_each(&mut *say),
            Err(e) => {
                say(format!("couldn't start '{}' again: {e:#}", s.name));
                failed.push(s.name.as_str());
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "not started again: {} (`seat desktop <seat>`)",
            failed.join(", ")
        );
    }
    Ok(())
}

/// How a running instance's setup differs from what `seat desktop` would start now, if it does.
fn stale(cfg: &Config, i: &Instance, exe: &Path) -> Option<String> {
    let seat = cfg.seat(i.seat.as_deref()?)?;
    let want = env_for(seat, exe);
    let get = |k: &str| want.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
    // Paths are compared after resolving symlinks: `~/.local/bin/seat` linking to `~/.cargo/bin/seat` is the same.
    let same = |have: &Option<String>, want: Option<String>| match (have, want) {
        (None, None) => true,
        (Some(h), Some(w)) => {
            let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
            h == &w || same_dir(&real(h), &real(&w))
        }
        _ => false,
    };
    let mut diffs = Vec::new();
    if !same(&i.config_dir, get("CLAUDE_CONFIG_DIR")) {
        diffs.push("CLAUDE_CONFIG_DIR");
    }
    if !same(&i.browser, get("BROWSER")) {
        diffs.push("BROWSER");
    }
    if !same_dir(&i.data_dir_or_default(), &data_dir_or_default(seat)) {
        diffs.push("data folder");
    }
    (!diffs.is_empty()).then(|| format!("{} differ", diffs.join(", ")))
}

/// Problems with the running instances, for `seat doctor`.
pub struct Findings {
    pub warnings: Vec<String>,
    /// Worth knowing, nothing broken yet.
    pub notes: Vec<String>,
    /// A seat that should get `user_data_dir = "default"` (see [`default_folder_seat`]); its warning is the first.
    pub default_folder_seat: Option<String>,
}

pub fn findings(cfg: &Config, exe: &Path) -> Findings {
    let (running, unknown) = match running(cfg) {
        Ok(r) => (r, None),
        Err(e) => (
            Vec::new(),
            Some(format!("which desktop instances run is unknown: {e:#}")),
        ),
    };
    let mut found = findings_with(cfg, exe, &running, Updater::read().as_ref());
    if unknown.is_none() {
        match update_left_over(cfg, &running) {
            Ok(w) => found.warnings.extend(w),
            Err(e) => found.warnings.push(format!("{e:#}")),
        }
    }
    found.warnings.extend(unknown);
    found
}

fn findings_with(
    cfg: &Config,
    exe: &Path,
    running: &[Instance],
    updater: Option<&Updater>,
) -> Findings {
    let installed_at = updater.and_then(|u| u.last_install.as_deref());
    let adopt = default_folder_seat(cfg, running);
    let mut out = Vec::new();
    if let Some(name) = &adopt {
        out.push(format!(
            "seat '{name}' desktop runs in the app's default data folder, where its desktop login is, but its \
             config gives it a folder of its own: {}",
            default_folder_hint(name)
        ));
    }
    for (n, i) in running.iter().enumerate() {
        if running[..n]
            .iter()
            .any(|j| same_dir(&j.data_dir_or_default(), &i.data_dir_or_default()))
        {
            out.push(format!(
                "two Claude desktop instances share one data folder ({}): quit one; `seat desktop` never starts a second",
                i.label()
            ));
        }
        if adopted(cfg, i, adopt.as_deref()) {
            continue;
        }
        match i.seat.as_deref() {
            None if hijacked_seat(cfg, i).is_some() => {
                let s = hijacked_seat(cfg, i).unwrap();
                out.push(format!(
                    "{}. Run `seat desktop {} --quit`, then `seat desktop {} --own-folder` so a Dock launch can't \
                     do this again, then `seat desktop {}`",
                    hijacked_message(s, i),
                    s.name,
                    s.name,
                    s.name
                ))
            }
            None if relaunched_by_updater(i, installed_at) => out.push(format!(
                "a Claude desktop instance runs without a seat ({}): the app's updater relaunched it after installing \
                 an update at {}, and a relaunch never carries a seat, so its Code sessions use ~/.claude without \
                 hooks or a pinned org. Quit it (Cmd-Q) and start the seat with `seat desktop <seat>`",
                i.label(),
                installed_at.unwrap_or_default()
            )),
            None if i.config_dir.is_none() => out.push(format!(
                "a Claude desktop instance runs without a seat ({}): it was started from the Dock or Finder, or \
                 relaunched by the app's updater, so its Code sessions use ~/.claude, without hooks or a pinned org. \
                 Quit it and start it with `seat desktop <seat>`",
                i.label()
            )),
            None => {}
            Some(name) if cfg.seat(name).is_none() => out.push(format!(
                "a Claude desktop instance runs for seat '{name}', which isn't configured ({})",
                i.label()
            )),
            Some(name) => {
                if let Some(diff) = stale(cfg, i, exe) {
                    out.push(format!(
                        "restart the '{name}' desktop: it runs with an older setup ({diff}; {}). `seat desktop {name} --restart` restarts it on the seat",
                        i.label()
                    ));
                }
            }
        }
    }
    for s in cfg.seats.iter().filter(|s| {
        s.agent == crate::config::Agent::Claude
            && cfg.is_enabled(s)
            && !s.is_default_location()
            && data_dir(s).is_none()
    }) {
        out.push(format!(
            "seat '{}' desktop uses the app's default data folder: a Claude opened from the Dock, Finder or a login \
             item lands on its data without the seat, and its sessions look gone. With the app quit, \
             `seat desktop {} --own-folder` moves it to a folder of its own",
            s.name, s.name
        ));
    }
    let mut notes = Vec::new();
    let (seats, _) = by_seat(cfg, running);
    if let Some(v) = updater.and_then(|u| u.staged.as_deref()) {
        notes.push(format!(
            "version {v} of the desktop app is downloaded and waits to be installed{}",
            if seats.len() > 1 {
                ": with several seats' apps open it can't, `seat desktop --update --yes` lets one install it alone"
            } else {
                ": it installs when the app quits"
            }
        ));
    }
    if seats.len() > 1 {
        notes.push(format!(
            "{} seats' desktop apps run at once ({}). They share one updater cache \
             (~/Library/Caches/com.anthropic.claudefordesktop.ShipIt), so app updates fail: `seat desktop --update` \
             lets one update alone, then starts the others again",
            seats.len(),
            names(&seats)
        ));
    }
    Findings {
        notes,
        warnings: out,
        default_folder_seat: adopt,
    }
}

/// `seat desktop` without a seat: the running instances.
pub fn status(cfg: &Config, exe: &Path) -> Vec<String> {
    let running = match running(cfg) {
        Ok(r) => r,
        Err(e) => return vec![format!("which desktop instances run is unknown: {e:#}")],
    };
    if running.is_empty() {
        return vec!["no Claude desktop instance is running".into()];
    }
    let adopt = default_folder_seat(cfg, &running);
    let mut out: Vec<String> = running
        .iter()
        .map(|i| {
            let mine = adopted(cfg, i, adopt.as_deref());
            let who = match (&i.seat, &i.config_dir) {
                (Some(s), _) => format!("seat {s}"),
                (None, Some(_)) if mine => format!("seat {}", adopt.as_deref().unwrap_or_default()),
                (None, Some(_)) => "no seat (CLAUDE_CONFIG_DIR set by hand)".into(),
                (None, None) => match hijacked_seat(cfg, i) {
                    Some(s) => format!("no seat (on {}'s data)", s.name),
                    None => "no seat".into(),
                },
            };
            let note = if mine {
                format!(
                    "  [{}]",
                    default_folder_hint(adopt.as_deref().unwrap_or_default())
                )
            } else if let Some(s) = hijacked_seat(cfg, i) {
                format!(
                    "  [opened from the Dock: {}'s sessions don't show; quit it, then `seat desktop {}`]",
                    s.name, s.name
                )
            } else {
                stale(cfg, i, exe)
                    .map(|d| format!("  [restart: {d}]"))
                    .unwrap_or_default()
            };
            format!("{who:<14} {}{note}", i.label())
        })
        .collect();
    out.push(format!(
        "every instance writes to {}; match its lines to an instance by the start times above",
        crate::paths::contract(&crate::paths::home().join("Library/Logs/Claude/main.log"))
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seats whose windows are up, in a list; the version on disk moves on after `updates_after` looks.
    struct Fake {
        up: Vec<String>,
        looks: u32,
        updates_after: u32,
        stuck: Option<&'static str>,
        did: Vec<String>,
        /// What the updater has downloaded.
        staged: Option<String>,
        /// Windows without a seat (pids), and whether the updater opens one when it updates.
        plain: Vec<u32>,
        relaunches: bool,
        /// A window someone opens from the Dock while the update is waited for (started before any install).
        dock_opens: Option<u32>,
        /// A seat whose app won't start again once the update wait is over.
        wont_start: Option<&'static str>,
        /// Holds the update record.
        data: tempfile::TempDir,
    }

    impl Fake {
        fn new(up: &[&str], updates_after: u32) -> Self {
            Fake {
                up: up.iter().map(|s| s.to_string()).collect(),
                looks: 0,
                updates_after,
                stuck: None,
                did: Vec::new(),
                staged: Some("2.0".into()),
                plain: Vec::new(),
                relaunches: false,
                dock_opens: None,
                wont_start: None,
                data: tempfile::tempdir().unwrap(),
            }
        }
    }

    fn data(seat: &str) -> PathBuf {
        app_support().join(format!("Claude-{seat}"))
    }

    impl Machine for Fake {
        fn record(&self) -> PathBuf {
            self.data.path().join("update.json")
        }

        fn running(&mut self) -> Result<Vec<Instance>> {
            let seats = self.up.iter().enumerate().map(|(n, s)| Instance {
                pid: 100 + n as u32,
                started: "then".into(),
                app: PathBuf::from(DEFAULT_APP),
                data_dir: Some(data(s)),
                seat: Some(s.clone()),
                config_dir: None,
                browser: None,
            });
            let plain = self.plain.iter().map(|&pid| Instance {
                pid,
                started: if pid == RELAUNCHED {
                    "Fri Dec  4 07:46:46 2026".into()
                } else {
                    "Fri Dec  4 07:40:00 2026".into()
                },
                app: PathBuf::from(DEFAULT_APP),
                data_dir: None,
                seat: None,
                config_dir: None,
                browser: None,
            });
            Ok(seats.chain(plain).collect())
        }

        fn quit(&mut self, seat: &Seat) -> Result<Vec<String>> {
            if self.stuck == Some(seat.name.as_str()) {
                bail!("it is asking something");
            }
            self.did.push(format!("quit {}", seat.name));
            self.up.retain(|s| *s != seat.name);
            Ok(Vec::new())
        }

        fn open(&mut self, seat: &Seat) -> Result<Vec<String>> {
            if self.looks > 0 && self.wont_start == Some(seat.name.as_str()) {
                bail!("it won't start");
            }
            self.did.push(format!("open {}", seat.name));
            self.up.push(seat.name.clone());
            Ok(Vec::new())
        }

        fn version(&mut self, _: &Path) -> Option<String> {
            self.looks += 1;
            if self.relaunches && self.looks == self.updates_after.saturating_add(1) {
                self.plain.push(RELAUNCHED);
            }
            Some(
                if self.looks > self.updates_after {
                    "2.0"
                } else {
                    "1.0"
                }
                .into(),
            )
        }

        fn staged(&mut self, _: &Path) -> Option<String> {
            self.staged.clone()
        }

        fn quit_window(&mut self, i: &Instance) -> Result<Vec<String>> {
            self.did.push(format!("quit window {}", i.pid));
            self.plain.retain(|p| *p != i.pid);
            Ok(Vec::new())
        }

        fn installed_at(&mut self) -> Option<String> {
            (self.looks > self.updates_after).then(|| "2026-12-04 07:46:02".into())
        }

        fn wait(&mut self, _: Duration) {
            self.plain.extend(self.dock_opens.take());
        }
    }

    /// The pid of the window the fake updater opens.
    const RELAUNCHED: u32 = 900;

    fn three_seats() -> Config {
        Config::parse(
            "[[seat]]\nname = \"a\"\nconfig_dir = \"~/.a\"\n\
             [[seat]]\nname = \"b\"\nconfig_dir = \"~/.b\"\n\
             [[seat]]\nname = \"c\"\nconfig_dir = \"~/.c\"\n",
        )
        .unwrap()
    }

    fn run(fake: &mut Fake, yes: bool) -> (Result<()>, String) {
        let mut said = Vec::new();
        let r = update(
            &three_seats(),
            fake,
            yes,
            false,
            Duration::from_secs(60),
            &mut |l| said.push(l),
        );
        (r, said.join("\n"))
    }

    #[test]
    fn an_update_lets_one_instance_run_alone_then_starts_the_others() {
        let mut fake = Fake::new(&["b", "a"], 3);
        let (r, said) = run(&mut fake, true);
        r.unwrap();
        assert_eq!(
            fake.did,
            ["quit a", "quit b", "open a", "quit a", "open a", "open b"],
            "{said}"
        );
        assert!(said.contains("updated from 1.0 to 2.0"), "{said}");
    }

    #[test]
    fn an_update_that_never_comes_still_starts_the_others() {
        let mut fake = Fake::new(&["a", "b"], u32::MAX);
        let (r, said) = run(&mut fake, true);
        r.unwrap();
        assert_eq!(fake.did, ["quit a", "quit b", "open a", "open b"]);
        assert!(said.contains("no new version after 1 min"), "{said}");
    }

    #[test]
    fn without_yes_an_update_only_says_what_it_would_do() {
        let mut fake = Fake::new(&["a", "b"], 0);
        let (r, said) = run(&mut fake, false);
        r.unwrap();
        assert!(fake.did.is_empty());
        assert!(
            said.contains("would quit the desktop app of: a, b") && said.contains("nothing done"),
            "{said}"
        );
    }

    #[test]
    fn a_window_that_wont_quit_stops_the_update_and_the_others_come_back() {
        let mut fake = Fake::new(&["a", "b"], 0);
        fake.stuck = Some("b");
        let (r, _) = run(&mut fake, true);
        assert!(format!("{:#}", r.unwrap_err()).contains("it is asking something"));
        assert_eq!(fake.did, ["quit a", "open a"]);
    }

    #[test]
    fn the_version_is_read_from_the_bundles_property_list() {
        let plist =
            "<dict>\n\t<key>CFBundleShortVersionString</key>\n\t<string>1.2.3</string>\n</dict>";
        assert_eq!(plist_version(plist).as_deref(), Some("1.2.3"));
        assert_eq!(plist_version("bplist00"), None);
    }

    #[test]
    fn log_lines_are_matched_to_the_instances_running_at_the_time() {
        assert_eq!(
            iso_start("Sun Nov  2 22:59:18 2026").as_deref(),
            Some("2026-11-02 22:59:18")
        );
        let who = vec![
            (100, "work".to_string(), "2026-11-22 10:00:00".to_string()),
            (
                200,
                "frontier".to_string(),
                "2026-11-22 12:00:00".to_string(),
            ),
        ];
        let log = "2026-11-22 09:00:00 [error] early\n\
                   2026-11-22 11:00:00 [info] fine\n\
                   2026-11-22 11:00:00 [warn] only work was up\n\
                   2026-11-22 13:00:00 [error] renderer 200 crashed\n\
                   2026-11-22 13:00:01 [warn] both were up\n";
        let out = attribute(log, &who, 10);
        assert_eq!(out.len(), 4);
        assert!(out[0].contains("no instance running now was up yet"));
        assert!(out[1].contains("running: work)"));
        assert!(out[2].contains("pid of frontier"));
        assert!(out[3].contains("running: work, frontier"));
        assert_eq!(attribute(log, &who, 1).len(), 1);
    }

    #[test]
    fn reads_data_folders_and_environment_from_ps() {
        let raw = vec![
            Raw {
                pid: 10,
                started: "Sun Nov 22 22:43:01 2026".into(),
                command: "/Applications/Claude.app/Contents/MacOS/Claude --user-data-dir=/Users/u/Library/Application Support/Claude-frontier --foo".into(),
                env: "PATH=/usr/bin SEATWISE_SEAT=frontier CLAUDE_CONFIG_DIR=/Users/u/my configs/.claude-frontier BROWSER=/bin/seat HOME=/Users/u".into(),
            },
            Raw {
                pid: 11,
                started: "x".into(),
                command: "/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper --type=renderer".into(),
                env: String::new(),
            },
            Raw {
                pid: 12,
                started: "y".into(),
                command: "/Applications/Claude.app/Contents/MacOS/Claude".into(),
                env: "PATH=/usr/bin".into(),
            },
        ];
        let raw = [
            raw,
            vec![
                Raw {
                    pid: 13,
                    started: "z".into(),
                    command: "/Users/u/Library/Application Support/Claude/claude-code/2.1/h/claude.app/Contents/MacOS/claude --output-format stream-json".into(),
                    env: "SEATWISE_SEAT=work".into(),
                },
                Raw {
                    pid: 14,
                    started: "z".into(),
                    command: "/Users/u/Applications/Claude Link Router.app/Contents/MacOS/claude-link-router".into(),
                    env: String::new(),
                },
            ],
        ]
        .concat();
        let got = parse(&raw, &[PathBuf::from(DEFAULT_APP)]);
        assert_eq!(got.len(), 2, "helpers are not instances");
        assert_eq!(
            got[0].data_dir,
            Some(PathBuf::from(
                "/Users/u/Library/Application Support/Claude-frontier"
            ))
        );
        assert_eq!(got[0].seat.as_deref(), Some("frontier"));
        assert_eq!(
            got[0].config_dir.as_deref(),
            Some("/Users/u/my configs/.claude-frontier")
        );
        assert_eq!(got[0].browser.as_deref(), Some("/bin/seat"));
        assert_eq!(got[1].pid, 12);
        assert_eq!((got[1].data_dir.clone(), got[1].seat.clone()), (None, None));
        let (w, rest) =
            after_words("Sun Nov  2 22:43:01 2026 /A b.app/Contents/MacOS/C --x", 5).unwrap();
        assert_eq!(
            (w.join(" ").as_str(), rest),
            ("Sun Nov 2 22:43:01 2026", "/A b.app/Contents/MacOS/C --x")
        );
    }

    fn run_anyway(fake: &mut Fake, yes: bool, anyway: bool) -> (Result<()>, String) {
        let mut said = Vec::new();
        let r = update(
            &three_seats(),
            fake,
            yes,
            anyway,
            Duration::from_secs(60),
            &mut |l| said.push(l),
        );
        (r, said.join("\n"))
    }

    #[test]
    fn with_no_update_downloaded_nothing_is_quit_or_waited_for() {
        let mut fake = Fake::new(&["a", "b"], u32::MAX);
        fake.staged = None;
        let (r, said) = run_anyway(&mut fake, true, false);
        r.unwrap();
        assert!(fake.did.is_empty(), "{:?}", fake.did);
        assert!(said.contains("nothing to update"), "{said}");
        assert!(said.contains("--anyway"), "{said}");
    }

    #[test]
    fn anyway_lets_one_seat_run_alone_although_nothing_is_downloaded() {
        let mut fake = Fake::new(&["a", "b"], u32::MAX);
        fake.staged = None;
        let (r, said) = run_anyway(&mut fake, true, true);
        r.unwrap();
        assert_eq!(fake.did, ["quit a", "quit b", "open a", "open b"], "{said}");
    }

    #[test]
    fn the_window_the_updater_relaunches_without_a_seat_is_quit() {
        let mut fake = Fake::new(&["a", "b"], 3);
        fake.relaunches = true;
        let (r, said) = run(&mut fake, true);
        r.unwrap();
        assert!(
            fake.did.contains(&"quit window 900".to_string()),
            "{:?}",
            fake.did
        );
        assert!(fake.plain.is_empty());
        assert!(said.contains("relaunched the app without a seat"), "{said}");
    }

    #[test]
    fn a_window_opened_from_the_dock_during_the_wait_is_left_alone() {
        let mut fake = Fake::new(&["a", "b"], 3);
        fake.relaunches = true;
        fake.dock_opens = Some(901);
        let (r, said) = run(&mut fake, true);
        r.unwrap();
        assert_eq!(fake.plain, [901], "{:?}", fake.did);
        assert!(said.contains("pid 901") && said.contains("Cmd-Q"), "{said}");
    }

    #[test]
    fn without_an_update_no_window_without_a_seat_is_quit() {
        let mut fake = Fake::new(&["a", "b"], u32::MAX);
        fake.dock_opens = Some(901);
        let (r, said) = run(&mut fake, true);
        r.unwrap();
        assert_eq!(fake.did, ["quit a", "quit b", "open a", "open b"]);
        assert!(
            said.contains("still open") && said.contains("pid 901"),
            "{said}"
        );
    }

    #[test]
    fn a_seat_that_wont_start_again_doesnt_leave_the_relaunched_window() {
        let mut fake = Fake::new(&["a", "b"], 3);
        fake.relaunches = true;
        fake.wont_start = Some("b");
        let (r, said) = run(&mut fake, true);
        assert!(r.unwrap_err().to_string().contains("not started again: b"));
        assert!(fake.plain.is_empty(), "{said}");
    }

    #[test]
    fn a_dry_run_says_which_version_waits() {
        let mut fake = Fake::new(&["a", "b"], 5);
        let (r, said) = run(&mut fake, false);
        r.unwrap();
        assert!(
            said.contains("version 2.0 is downloaded and waits to replace 1.0"),
            "{said}"
        );
    }

    fn bundle(dir: &Path, version: &str) -> PathBuf {
        let app = dir.join("update.X Y/Claude.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<dict><key>CFBundleShortVersionString</key>\n<string>{version}</string></dict>"
            ),
        )
        .unwrap();
        app
    }

    #[test]
    fn the_waiting_update_is_read_from_the_updaters_state() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(staged_version(t.path(), Some("1.0")), None);
        let app = bundle(t.path(), "2.0");
        let url = format!("file://{}/", app.display()).replace(' ', "%20");
        std::fs::write(
            t.path().join("ShipItState.plist"),
            serde_json::json!({ "updateBundleURL": url, "launchAfterInstallation": false })
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            staged_version(t.path(), Some("1.0")).as_deref(),
            Some("2.0")
        );
        // Already installed, or older than what is: nothing waits.
        assert_eq!(staged_version(t.path(), Some("2.0")), None);
        assert_eq!(staged_version(t.path(), Some("2.0.1")), None);
        assert_eq!(staged_version(t.path(), Some("10.0")), None);
        // The updater removed the bundle after installing it.
        std::fs::remove_dir_all(t.path().join("update.X Y")).unwrap();
        assert_eq!(staged_version(t.path(), Some("1.0")), None);
    }

    #[test]
    fn the_last_install_is_read_from_the_updaters_log() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(last_install(t.path()), None);
        std::fs::write(
            t.path().join("ShipIt_stderr.log"),
            "2026-12-01 23:59:49.880 ShipIt[1:2] Installation completed successfully\n\
             2026-12-04 07:28:19.316 ShipIt[3:4] Detected this as an install request\n\
             2026-12-04 07:46:02.283 ShipIt[3:5] Installation completed successfully\n\
             2026-12-04 08:00:00.000 ShipIt[6:7] Detected this as an install request\n",
        )
        .unwrap();
        assert_eq!(
            last_install(t.path()).as_deref(),
            Some("2026-12-04 07:46:02")
        );
    }

    fn plain_at(started: &str) -> Instance {
        Instance {
            pid: 7,
            started: started.into(),
            app: PathBuf::from(DEFAULT_APP),
            data_dir: None,
            seat: None,
            config_dir: None,
            browser: None,
        }
    }

    #[test]
    fn a_window_without_a_seat_right_after_an_install_is_the_updaters() {
        let at = Some("2026-12-04 07:46:02");
        assert!(relaunched_by_updater(
            &plain_at("Fri Dec  4 07:46:46 2026"),
            at
        ));
        // Across midnight and a month end.
        assert!(relaunched_by_updater(
            &plain_at("Tue Dec  1 00:01:00 2026"),
            Some("2026-11-30 23:59:30")
        ));
        assert!(!relaunched_by_updater(
            &plain_at("Fri Dec  4 08:46:46 2026"),
            at
        ));
        assert!(!relaunched_by_updater(
            &plain_at("Fri Dec  4 07:40:00 2026"),
            at
        ));
        assert!(!relaunched_by_updater(
            &plain_at("Fri Dec  4 07:46:46 2026"),
            None
        ));
        let mut seated = plain_at("Fri Dec  4 07:46:46 2026");
        seated.config_dir = Some("~/.a".into());
        assert!(!relaunched_by_updater(&seated, at));
    }

    #[test]
    fn doctor_names_the_updater_for_its_relaunch_and_a_waiting_update() {
        let cfg = three_seats();
        let updater = Updater {
            installed: Some("1.0".into()),
            staged: Some("2.0".into()),
            last_install: Some("2026-12-04 07:46:02".into()),
        };
        let f = findings_with(
            &cfg,
            Path::new("/bin/seat"),
            &[plain_at("Fri Dec  4 07:46:46 2026")],
            Some(&updater),
        );
        let all = f.warnings.join("\n");
        assert!(all.contains("the app's updater relaunched it"), "{all}");
        assert!(all.contains("07:46:02"), "{all}");
        // `--update` only quits a relaunch during its own run, so it isn't the advice for one that is there now.
        assert!(
            all.contains("Cmd-Q") && !all.contains("seat desktop --update"),
            "{all}"
        );
        let notes = f.notes.join("\n");
        assert!(
            notes.contains("version 2.0 of the desktop app is downloaded"),
            "{notes}"
        );
    }
}
