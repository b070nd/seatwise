//! `seat desktop --update`: the app's updater and taking the seats' instances through one update.
//! Every instance of the app shares one updater cache (ShipIt), and an update fails while several run. This module
//! reads what the updater has downloaded and installed, and takes the seats' instances in turns: all quit, one runs
//! alone until the version moves, the others start again. A note of what it quit stays until they run again.

use super::{
    DEFAULT_APP, Instance, app, data_dir_or_default, instance_of, iso_start, open, plain, quit,
    quit_without_seat, running, same_dir,
};
use crate::config::{Config, Seat};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    /// The version of a downloaded update waiting to replace `app`, if one waits; an error when that can't be told.
    fn staged(&mut self, app: &Path) -> Result<Option<String>>;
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

    fn staged(&mut self, app: &Path) -> Result<Option<String>> {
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

/// The downloaded update bundle the updater would install, if it is still on disk. What the updater wrote and can't be
/// read is an error: it may name one.
fn staged_bundle(dir: &Path) -> Result<Option<PathBuf>> {
    let file = dir.join("ShipItState.plist");
    let unknown = || {
        format!(
            "what the app's updater wrote can't be read: {}",
            file.display()
        )
    };
    let Some(text) = crate::store::read_text(&file).with_context(unknown)? else {
        return Ok(None);
    };
    let state: serde_json::Value = serde_json::from_str(&text).with_context(unknown)?;
    let path = state["updateBundleURL"]
        .as_str()
        .and_then(|url| url.strip_prefix("file://"))
        .and_then(unescaped)
        .map(PathBuf::from)
        .context("it names no update in a way seatwise knows")
        .with_context(unknown)?;
    // Installed or thrown away since.
    Ok(crate::store::there(&path.join("Contents/Info.plist"))?.then_some(path))
}

/// The path of an address, its `%XX` read as the bytes they are.
fn unescaped(path: &str) -> Option<String> {
    let mut parts = path.split('%');
    let mut out = parts.next()?.as_bytes().to_vec();
    for p in parts {
        let hex = p.get(..2)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        out.push(u8::from_str_radix(hex, 16).ok()?);
        out.extend_from_slice(&p.as_bytes()[2..]);
    }
    String::from_utf8(out).ok()
}

/// The version of the downloaded update waiting to be installed: `None` when nothing waits, or what waits is not
/// newer than the version `installed`.
pub fn staged_version(dir: &Path, installed: Option<&str>) -> Result<Option<String>> {
    let Some(bundle) = staged_bundle(dir)? else {
        return Ok(None);
    };
    let v = bundle_version(&bundle)
        .with_context(|| format!("the version of {} can't be read", bundle.display()))?;
    Ok(installed.is_none_or(|i| newer(&v, i)).then_some(v))
}

/// Whether version `a` comes after `b`, number by number; versions that aren't dotted numbers only have to differ.
pub(crate) fn newer(a: &str, b: &str) -> bool {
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
    /// Why it can't be told whether one waits.
    pub unknown: Option<String>,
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
        let (staged, unknown) = match staged_version(&dir, installed.as_deref()) {
            Ok(v) => (v, None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Some(Updater {
            staged,
            unknown,
            last_install: last_install(&dir),
            installed,
        })
    }

    /// One line: the version, and whether an update waits.
    pub fn line(&self) -> String {
        let v = self.installed.as_deref().unwrap_or("?");
        match (&self.staged, &self.unknown) {
            (Some(s), _) => format!("version {v}; {s} is downloaded and waits to be installed"),
            (None, Some(_)) => format!("version {v}; whether an update waits can't be told"),
            (None, None) => format!("version {v}; no update waiting"),
        }
    }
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
pub(super) fn by_seat<'a>(cfg: &'a Config, running: &[Instance]) -> (Vec<&'a Seat>, Vec<Instance>) {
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

pub(super) fn names(seats: &[&Seat]) -> String {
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

/// An instance an update has quit, on record until it runs again. Several configs can use one data folder, each with a
/// seat of the same name, so the app's data folder says which it is.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Noted {
    /// Up to 0.21.1: the seat's name alone.
    Name(String),
    Instance {
        name: String,
        data: PathBuf,
        /// The config of that seat.
        config: String,
    },
}

/// What an update that was interrupted left closed.
#[derive(Default)]
struct Left<'a> {
    /// Seats of this config.
    down: Vec<&'a Seat>,
    /// Those of other configs, which only these can start.
    theirs: Vec<Noted>,
    /// Data folders of apps no config starts again: it isn't there any more, or this one has no such seat now or has
    /// it disabled. Named once, for a person to open.
    gone: Vec<PathBuf>,
    /// Names from an old record.
    names: Vec<String>,
}

/// The instances an update noted in `record` and that don't run now.
fn left_closed<'a>(cfg: &'a Config, record: &Path, running: &[Instance]) -> Result<Left<'a>> {
    let noted: Vec<Noted> = crate::store::read_json(record)?.unwrap_or_default();
    let up = by_seat(cfg, running).0;
    let is_up = |s: &Seat| up.iter().any(|u| u.name == s.name);
    let mut left = Left::default();
    for n in noted {
        match &n {
            Noted::Name(name) => {
                if !cfg.seat(name).is_some_and(is_up) {
                    left.names.push(name.clone());
                }
            }
            // It runs again, whoever started it.
            Noted::Instance { data, .. }
                if running
                    .iter()
                    .any(|i| same_dir(&i.data_dir_or_default(), data)) => {}
            // Whose it is first: another config can have a seat on the same app data.
            Noted::Instance { data, config, .. } => match crate::kept::config(config) {
                crate::kept::Config::Another => left.theirs.push(n),
                crate::kept::Config::Gone => left.gone.push(data.clone()),
                crate::kept::Config::This => {
                    let seat = cfg.seats.iter().find(|s| {
                        s.agent == crate::config::Agent::Claude
                            && cfg.is_enabled(s)
                            && same_dir(&data_dir_or_default(s), data)
                    });
                    match seat {
                        Some(s) => left.down.push(s),
                        None => left.gone.push(data.clone()),
                    }
                }
            },
        }
    }
    Ok(left)
}

impl Left<'_> {
    /// What this config can't start, and who can.
    fn not_ours(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .theirs
            .iter()
            .filter_map(|n| match n {
                Noted::Name(_) => None,
                Noted::Instance { name, config, .. } => Some(format!(
                    "an earlier `seat desktop --update` was interrupted and left closed: '{name}' of the config {}. \
                     `seat desktop --update --yes` with that config starts it",
                    crate::paths::contract(Path::new(config))
                )),
            })
            .collect();
        if !self.gone.is_empty() {
            let at: Vec<String> = self
                .gone
                .iter()
                .map(|d| crate::paths::contract(d))
                .collect();
            out.push(format!(
                "an earlier `seat desktop --update` was interrupted and left closed the desktop app on {}. The config \
                 it was started with isn't there now, or has no enabled seat for it, so open it yourself",
                at.join(", ")
            ));
        }
        if !self.names.is_empty() {
            out.push(format!(
                "an earlier `seat desktop --update` was interrupted and left closed: {}. It didn't record which app \
                 that was, so start it yourself: seat desktop <seat>",
                self.names.join(", ")
            ));
        }
        out
    }
}

fn interrupted(down: &[&Seat]) -> String {
    format!(
        "an earlier `seat desktop --update` was interrupted and left closed: {}",
        names(down)
    )
}

/// This config's part is done: what is left is for others.
fn settle(record: &Path, theirs: &[Noted]) -> Result<()> {
    if theirs.is_empty() {
        forget(record)
    } else {
        crate::store::write_json(record, &theirs)
    }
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
pub(super) fn update_left_over(cfg: &Config, running: &[Instance]) -> Result<Option<String>> {
    let record = update_record();
    if !record.exists() {
        return Ok(None);
    }
    let Some(_lock) = crate::store::try_lock(&record)? else {
        return Ok(None);
    };
    let left = left_closed(cfg, &record, running)?;
    let mut said = left.not_ours();
    if !left.down.is_empty() {
        said.push(format!(
            "{}. `seat desktop --update --yes` starts what it closed",
            interrupted(&left.down)
        ));
    }
    Ok((!said.is_empty()).then(|| said.join("; ")))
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
    // Held to the end: the record belongs to one update at a time. A plan makes no lock file: without one, none runs.
    let _lock = if yes || crate::store::lock_name(&record).exists() {
        let Some(lock) = crate::store::try_lock(&record)? else {
            say("another `seat desktop --update --yes` is running; let it finish".into());
            return Ok(());
        };
        Some(lock)
    } else {
        None
    };
    let running = machine.running()?;
    let (seats, others) = by_seat(cfg, &running);
    let left = left_closed(cfg, &record, &running)?;
    left.not_ours().into_iter().for_each(&mut *say);
    let Left { down, theirs, .. } = left;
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
        settle(&record, &theirs)?;
        say("started again; run `seat desktop --update` once more to update".into());
        return Ok(());
    }
    if yes {
        settle(&record, &theirs)?;
    }
    let Some((&leader, rest)) = seats.split_first() else {
        let app = cfg
            .seats
            .iter()
            .find(|s| s.agent == crate::config::Agent::Claude)
            .map_or_else(|| PathBuf::from(DEFAULT_APP), app);
        if let Some(v) = machine.staged(&app)? {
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
    let mut unknown = false;
    let staged = match machine.staged(&app) {
        Err(e) if anyway => {
            say(format!("whether an update is downloaded can't be told: {e:#}"));
            unknown = true;
            None
        }
        r => r.context(
            "whether an update is downloaded can't be told, so nothing was quit (`--anyway` lets one seat run alone to \
             fetch one)",
        )?,
    };
    match &staged {
        Some(v) => say(format!("version {v} is downloaded and waits to replace {before}")),
        None if unknown => say("--anyway: letting one seat run alone, so the app can install or fetch one".into()),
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
    let ours = seats.iter().map(|s| Noted::Instance {
        name: s.name.clone(),
        data: data_dir_or_default(s),
        config: crate::kept::this_config(),
    });
    let noted: Vec<Noted> = theirs.iter().cloned().chain(ours).collect();
    crate::store::write_json(&record, &noted)?;
    for (n, s) in seats.iter().enumerate() {
        match machine.quit(s) {
            Ok(lines) => lines.into_iter().for_each(&mut *say),
            Err(e) => {
                start_all(machine, &seats[..n], say)?;
                settle(&record, &theirs)?;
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
    // The version seen last, once it isn't `before`; done when it is the one that was downloaded, or a later one.
    let mut changed: Option<String> = None;
    let arrived = |now: &str| staged.as_deref().is_none_or(|v| now == v || newer(now, v));
    for _ in 0..timeout.as_secs().div_ceil(POLL.as_secs()) {
        machine.wait(POLL);
        // Unreadable while the updater swaps the bundle: look again.
        if let Some(v) = machine.version(&app) {
            changed = (v != before).then_some(v);
            if changed.as_deref().is_some_and(arrived) {
                break;
            }
        }
    }
    let mut again = rest.to_vec();
    let mut off_its_seat = None;
    match &changed {
        Some(v) => {
            let what = if arrived(v) { "updated" } else { "changed" };
            say(format!("{what} from {before} to {v}"));
            // The updater relaunches the app without the seat's environment.
            machine.wait(SETTLE);
            match machine.quit(leader) {
                Ok(lines) => {
                    lines.into_iter().for_each(&mut *say);
                    again.insert(0, leader);
                }
                Err(e) => off_its_seat = Some(e),
            }
        }
        None => say(format!(
            "no new version after {minutes} min (still {before}): either it is up to date, or the update didn't apply"
        )),
    }
    // The relaunch can hold a data folder a seat needs, so it goes before the seats start; one more look afterwards
    // catches a late one. Without an update there was no relaunch.
    let installed_at = changed.as_ref().and_then(|_| machine.installed_at());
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
    // What isn't done yet stays on record: the next `--update --yes` starts what it finds closed.
    if started.is_ok() && off_its_seat.is_none() {
        settle(&record, &theirs)?;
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
    started?;
    if let Some(e) = off_its_seat {
        return Err(e.context(format!(
            "not restarted on its seat: {0}. Quit it (Cmd-Q), then: seat desktop {0}",
            leader.name
        )));
    }
    // Everything runs again, but what was asked for wasn't seen to happen.
    if let Some(v) = &staged {
        match &changed {
            None => bail!("version {v} was downloaded but not installed; still on {before}"),
            Some(now) if !arrived(now) => {
                bail!("version {v} was downloaded but not installed; now on {now}")
            }
            Some(_) => {}
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{app_support, findings_with};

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
        /// A seat whose app won't quit once the update is in.
        wont_quit: Option<&'static str>,
        /// What the bundle's version becomes.
        becomes: &'static str,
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
                wont_quit: None,
                becomes: "2.0",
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
            if self.looks > 0 && self.up.len() == 1 && self.wont_quit == Some(seat.name.as_str()) {
                bail!("it is busy");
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
                    self.becomes
                } else {
                    "1.0"
                }
                .into(),
            )
        }

        fn staged(&mut self, _: &Path) -> Result<Option<String>> {
            Ok(self.staged.clone())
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
        // All run again, but the update that was asked for wasn't seen: no success.
        let e = r.unwrap_err().to_string();
        assert!(
            e.contains("not installed") && e.contains("still on 1.0"),
            "{e}"
        );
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
        assert!(r.is_err(), "{said}");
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
    fn a_first_seat_that_isnt_back_on_its_seat_is_no_success() {
        let mut fake = Fake::new(&["a", "b"], 3);
        fake.wont_quit = Some("a");
        let (r, said) = run(&mut fake, true);
        let e = r.unwrap_err().to_string();
        assert!(e.contains("not restarted on its seat: a"), "{e}\n{said}");
        assert!(fake.did.contains(&"open b".to_string()), "{:?}", fake.did);
        assert!(
            fake.record().exists(),
            "what is still to do stays on record"
        );
    }

    #[test]
    fn another_version_than_the_downloaded_one_is_no_success() {
        for (becomes, good) in [
            ("1.5", false),
            ("0.9", false),
            ("2.0", true),
            ("2.0.1", true),
        ] {
            let mut fake = Fake::new(&["a", "b"], 3);
            fake.becomes = becomes;
            let (r, said) = run(&mut fake, true);
            assert_eq!(r.is_ok(), good, "{becomes}: {said}");
            if let Err(e) = r {
                assert!(e.to_string().contains(&format!("now on {becomes}")), "{e}");
            }
            // Changed at all, the first seat is started again on its seat.
            assert_eq!(
                fake.did,
                ["quit a", "quit b", "open a", "quit a", "open a", "open b"],
                "{becomes}: {said}"
            );
        }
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
        assert_eq!(staged_version(t.path(), Some("1.0")).unwrap(), None);
        let app = bundle(t.path(), "2.0");
        let url = format!("file://{}/", app.display()).replace(' ', "%20");
        std::fs::write(
            t.path().join("ShipItState.plist"),
            serde_json::json!({ "updateBundleURL": url, "launchAfterInstallation": false })
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            staged_version(t.path(), Some("1.0")).unwrap().as_deref(),
            Some("2.0")
        );
        // Already installed, or older than what is: nothing waits.
        assert_eq!(staged_version(t.path(), Some("2.0")).unwrap(), None);
        assert_eq!(staged_version(t.path(), Some("2.0.1")).unwrap(), None);
        assert_eq!(staged_version(t.path(), Some("10.0")).unwrap(), None);
        // The updater removed the bundle after installing it.
        std::fs::remove_dir_all(t.path().join("update.X Y")).unwrap();
        assert_eq!(staged_version(t.path(), Some("1.0")).unwrap(), None);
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
            unknown: None,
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
