//! `seat check`, and the opt-in report a start prints (`[check]`). It only reads and reports: refusing is the guard's job.

use crate::config::{
    Agent, CheckKind, CheckOutput, Config, Enforcement, Owner, Seat, parse_interval,
};
use crate::desktop::login::Match;
use crate::guard::Unassigned;
use crate::{
    catalog, claude, doctor, errln, guard, launch, machine, paths, preset, runlog, sentinel,
    skills, usage,
};
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The time a start gives to checks that aren't cached: once it is used up, the slow ones wait for a later start.
const BUDGET: Duration = Duration::from_millis(50);
/// A result that isn't ok is looked at again after this, even within the interval: it may have been fixed since.
const RECHECK: u64 = 5 * 60;
/// An agent that hasn't printed its version by then is given up on.
const VERSION_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    /// Not run this time, or not something this seat has.
    Skipped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
            Status::Skipped => "skip",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    pub kind: CheckKind,
    pub status: Status,
    pub detail: String,
    /// Not run, because the start's time was used up.
    pub deferred: bool,
}

#[derive(Serialize, Deserialize)]
struct Cached {
    at: u64,
    /// The seatwise version and config the result belongs to.
    stamp: String,
    status: Status,
    detail: String,
}

impl Cached {
    fn keep(&self, every: Duration) -> u64 {
        match self.status {
            Status::Ok | Status::Skipped => every.as_secs(),
            Status::Warn | Status::Fail => every.as_secs().min(RECHECK),
        }
    }

    fn line(&self, kind: CheckKind) -> Line {
        Line {
            kind,
            status: self.status,
            detail: self.detail.clone(),
            deferred: false,
        }
    }
}

type Cache = BTreeMap<String, Cached>;

struct Context<'a> {
    cfg: &'a Config,
    seat: &'a Seat,
    dir: &'a Path,
    with: &'a [String],
    exe: &'a Path,
    /// Ask Claude Code about the login. That can renew it, so only when someone asks for it.
    ask_login: bool,
}

/// What a remembered result stands for: this version looking at the config as it is.
pub(crate) fn stamp() -> String {
    let changed = std::fs::metadata(paths::config_file())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{} {changed}", env!("CARGO_PKG_VERSION"))
}

fn cache_file(seat: &Seat) -> PathBuf {
    paths::data_dir()
        .join("check")
        .join(format!("{}.json", seat.name))
}

fn load(seat: &Seat) -> Cache {
    std::fs::read_to_string(cache_file(seat))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(seat: &Seat, cache: &Cache) {
    let file = cache_file(seat);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(cache) {
        let _ = crate::store::write(&file, text);
    }
}

fn slow(kind: CheckKind) -> bool {
    // Not `Login`: a sign-out has to show at the next start, and nothing cheaper than looking tells of one.
    matches!(
        kind,
        CheckKind::Version | CheckKind::Doctor | CheckKind::Sentinel
    )
}

/// The sentinel looks at the project too, so its result belongs to a folder.
fn key(kind: CheckKind, dir: &Path) -> String {
    match kind {
        CheckKind::Sentinel => format!("{} {}", kind.as_str(), preset::project_root(dir).display()),
        _ => kind.as_str().to_string(),
    }
}

/// Runs `kinds` and lists them in that order. With `reuse` (a start), slow checks come from the cache while it is
/// fresh, and stale ones run, the longest unchecked first, only while the budget lasts.
fn run(c: &Context, kinds: &[CheckKind], reuse: Option<Duration>) -> Vec<Line> {
    let mut cache = load(c.seat);
    let stamp = stamp();
    let now = sentinel::now();
    let mut done: Vec<Option<Line>> = kinds.iter().map(|_| None).collect();
    let mut stale = Vec::new();
    for (i, &kind) in kinds.iter().enumerate() {
        if !slow(kind) {
            done[i] = Some(one(c, kind));
            continue;
        }
        let entry = cache.get(&key(kind, c.dir)).filter(|e| e.stamp == stamp);
        match (reuse, entry) {
            // One from the future (the clock was wrong when it was kept) is not fresh.
            (Some(every), Some(e))
                if now.checked_sub(e.at).is_some_and(|age| age < e.keep(every)) =>
            {
                done[i] = Some(e.line(kind))
            }
            _ => stale.push((entry.map_or(0, |e| e.at), i)),
        }
    }
    stale.sort();
    let started = Instant::now();
    for (_, i) in stale {
        let kind = kinds[i];
        let key = key(kind, c.dir);
        if reuse.is_some() && started.elapsed() >= BUDGET {
            // An old result beats none: what failed then likely still does.
            done[i] = Some(match cache.get(&key).filter(|e| e.stamp == stamp) {
                Some(e) => e.line(kind),
                None => Line {
                    kind,
                    status: Status::Skipped,
                    detail: "left for a later start".into(),
                    deferred: true,
                },
            });
            continue;
        }
        let line = one(c, kind);
        cache.insert(
            key,
            Cached {
                at: now,
                stamp: stamp.clone(),
                status: line.status,
                detail: line.detail.clone(),
            },
        );
        // After each one, so that interrupting a later check doesn't lose this result.
        save(c.seat, &cache);
        done[i] = Some(line);
    }
    done.into_iter().flatten().collect()
}

fn one(c: &Context, kind: CheckKind) -> Line {
    let (status, detail) = match kind {
        CheckKind::Seat => seat_line(c),
        CheckKind::Folder => folder(c),
        CheckKind::Identity => with_desktop(c, identity(c)),
        CheckKind::Login => login(c),
        CheckKind::Skills => skill_state(c),
        CheckKind::Version => version(c),
        CheckKind::Hooks => hooks(c),
        CheckKind::Settings => settings(c),
        CheckKind::Doctor => doctor_findings(c),
        CheckKind::Sentinel => suggestions(c),
    };
    Line {
        kind,
        status,
        detail,
        deferred: false,
    }
}

fn seat_line(c: &Context) -> (Status, String) {
    (
        Status::Ok,
        format!(
            "{} ({}, enforcement {})",
            c.seat.name,
            c.seat.agent.as_str(),
            c.cfg.enforcement_of(c.seat).as_str()
        ),
    )
}

fn folder(c: &Context) -> (Status, String) {
    let here = paths::contract(c.dir);
    let strict = c.cfg.enforcement_of(c.seat) == Enforcement::Strict;
    let wrong = if strict { Status::Fail } else { Status::Warn };
    if let Err(b) = guard::may_work(c.cfg, c.seat, c.dir, Unassigned::ClosedIfEnforced) {
        return (wrong, b.at_start(c.seat, c.dir).to_string());
    }
    let whose = match crate::folders::owner_of(c.cfg, c.dir) {
        Some(Owner::Any) => "is shared",
        Some(_) => "is its own",
        None => "is not assigned to a seat",
    };
    (Status::Ok, format!("{here} {whose}"))
}

/// The account check, with the desktop app's own login when the seat has one.
fn with_desktop(c: &Context, (status, detail): (Status, String)) -> (Status, String) {
    let account = claude::account(c.seat).ok().flatten();
    match crate::desktop::login::state(c.cfg, c.seat, account.as_ref()) {
        // Signed out or unreadable is the news then.
        Some(d) if account.is_some() => {
            let status = match (&d, status) {
                (Match::Different(_), Status::Ok) => Status::Warn,
                (_, s) => s,
            };
            (
                status,
                format!("{detail}; the desktop app {}", d.text(c.seat)),
            )
        }
        _ => (status, detail),
    }
}

fn identity(c: &Context) -> (Status, String) {
    let pinned = c.seat.org_uuid.is_some() || c.seat.email.is_some();
    let a = match claude::account(c.seat) {
        Ok(Some(a)) => a,
        Ok(None) => {
            return (
                Status::Warn,
                format!("not signed in (`seat login {}`)", c.seat.name),
            );
        }
        Err(e) => {
            let status = if pinned { Status::Fail } else { Status::Warn };
            return (
                status,
                format!("which account is signed in is unknown: {e:#}"),
            );
        }
    };
    if !pinned {
        return (Status::Ok, "nothing pinned".into());
    }
    match guard::check_identity(c.seat, a.org_uuid.as_deref(), a.email.as_deref()) {
        Ok(()) => (Status::Ok, "matches the pin".into()),
        Err(r) => (Status::Fail, r.to_string()),
    }
}

fn login(c: &Context) -> (Status, String) {
    if c.seat.agent != Agent::Claude {
        return (Status::Skipped, "Claude Code seats only".into());
    }
    match usage::stored_login(c.seat) {
        Ok(true) if c.ask_login => return asked_login(c.seat),
        // The access token's own expiry says nothing: Claude Code renews it while the login lasts.
        Ok(true) => {
            return (
                Status::Ok,
                format!(
                    "a login is stored (`seat check {} --login` asks Claude Code whether it still lasts)",
                    c.seat.name
                ),
            );
        }
        Ok(false) => {}
        Err(e) => {
            return (
                Status::Warn,
                format!("whether a login is stored is unknown: {e:#}"),
            );
        }
    }
    match claude::account(c.seat) {
        Ok(None) => (
            Status::Warn,
            format!(
                "no login and no account on record (`seat login {}`)",
                c.seat.name
            ),
        ),
        // An account on record, or a state file that can't say: either way there is no login to use.
        Ok(Some(_)) | Err(_) => (
            Status::Fail,
            format!(
                "no login for its config folder (`seat login {}`)",
                c.seat.name
            ),
        ),
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// What Claude Code says of the login it has stored (`claude auth status`). On the way it can renew a login that is
/// due; cut off in the middle of that, the seat is signed out. So it gets all the time it wants, and runs in the
/// seat's config folder, where no project has a say. Its answer names the account too, so nothing of it is repeated
/// but the end date.
fn asked_login(seat: &Seat) -> (Status, String) {
    let name = &seat.name;
    let unknown = |why: String| {
        (
            Status::Warn,
            format!("a login is stored; whether it still works is unknown: {why}"),
        )
    };
    errln!("seat: asking Claude Code about the login; let it finish, it may be renewing it");
    let answer = launch::seat_command(seat).and_then(|mut cmd| {
        cmd.args(["auth", "status"])
            .current_dir(seat.config_dir())
            .stdin(Stdio::null())
            .output()
            .context("running `claude auth status`")
    });
    let out = match answer {
        Ok(out) => out,
        Err(e) => return unknown(format!("{e:#}")),
    };
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    // Claude Code 2.1.268 and later say whose answer it is; another folder's says nothing here, whatever it is.
    match v.get("configDirectory") {
        None => {}
        Some(Value::String(dir)) if same_folder(Path::new(dir), &seat.config_dir()) => {}
        Some(Value::String(_)) => {
            return unknown("`claude auth status` answered for another config folder".into());
        }
        Some(_) => return unknown("`claude auth status` gave no answer to go by".into()),
    }
    // Documented: 0 when signed in, 1 when not. Any other pair is no answer.
    match (v["authMethod"].as_str(), out.status.code()) {
        (Some("none"), Some(1)) => {
            return (
                Status::Fail,
                format!("a login is stored, but Claude Code can't use it (`seat login {name}`)"),
            );
        }
        (Some("claude.ai"), Some(0)) => {}
        (Some("oauth_token" | "api_key" | "api_key_helper" | "third_party"), Some(0)) => {
            return (
                Status::Warn,
                "a login is stored, but Claude Code signs in another way (an API key, a token or another provider), \
                 so whether the login still lasts isn't known"
                    .into(),
            );
        }
        _ => return unknown("`claude auth status` gave no answer to go by".into()),
    }
    // The latest day it can end, in Claude Code 2.1.318 and later; it may be refused before.
    if v["loginExpiresAt"].is_null() {
        return (
            Status::Ok,
            "signed in; Claude Code doesn't say when the login ends".into(),
        );
    }
    let end = v["loginExpiresAt"]
        .as_str()
        .and_then(|t| Some((usage::epoch(t)?, usage::short_time(t))));
    match end {
        Some((at, day)) if at <= sentinel::now() as i64 => (
            Status::Fail,
            format!("the login has ended, on {day} at the latest (`seat login {name}`)"),
        ),
        Some((_, day)) => (
            Status::Ok,
            format!("signed in; ends on {day} at the latest"),
        ),
        None => unknown("`claude auth status` gave an end date that can't be read".into()),
    }
}

fn skill_state(c: &Context) -> (Status, String) {
    let state = skills::state(c.seat, c.exe);
    if !skills::installed(c.seat, c.exe, &state) {
        (Status::Skipped, "seatwise skills not installed".into())
    } else if state.current() {
        (Status::Ok, state.summary())
    } else {
        (
            Status::Warn,
            format!(
                "{} ({})",
                state.summary(),
                skills::remedy(c.seat, c.exe, &state)
            ),
        )
    }
}

/// The first `1.2.3` in the agent's `--version`.
pub(crate) fn version_in(text: &str) -> Option<&str> {
    text.split(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
        .map(|w| w.trim_matches('.'))
        .find(|w| w.split('.').count() == 3 && w.split('.').all(|n| !n.is_empty()))
}

/// What `--version` prints; `None` when it failed.
fn agent_version(c: &Context) -> anyhow::Result<Option<String>> {
    printed_version(
        &launch::agent_binary(c.seat.agent)?,
        Some(c.seat),
        VERSION_TIMEOUT,
    )
}

/// What `program --version` prints within `limit`; `None` when it failed. Run on `seat`'s config folder but without the
/// rest of its environment, so nothing is created for it.
pub(crate) fn printed_version(
    program: &Path,
    seat: Option<&Seat>,
    limit: Duration,
) -> anyhow::Result<Option<String>> {
    let mut cmd = Command::new(program);
    if let Some(seat) = seat {
        cmd.env(seat.agent.home_var(), seat.config_dir());
    }
    let mut child = cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // Read aside: what the agent leaves running can hold the pipe open long after it has answered.
    let mut pipe = child.stdout.take().context("no output pipe")?;
    let (send, printed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut chunk = [0; 4096];
        while let Ok(n @ 1..) = pipe.read(&mut chunk) {
            if send.send(chunk[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(
                "`{} --version` did not answer within {} s",
                seat.map_or("claude", |s| s.agent.binary()),
                limit.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut out = Vec::new();
    let grace = Instant::now() + Duration::from_millis(200);
    while let Ok(chunk) = printed.recv_timeout(grace.saturating_duration_since(Instant::now())) {
        out.extend(chunk);
        if Instant::now() >= grace || out.len() >= 64 * 1024 {
            break;
        }
    }
    Ok(status
        .success()
        .then(|| String::from_utf8_lossy(&out).into_owned()))
}

fn numbers(version: &str) -> Vec<u32> {
    version.split('.').filter_map(|n| n.parse().ok()).collect()
}

/// The session's settings that came in with a Claude Code newer than `have`.
fn too_new(c: &Context, have: &str) -> Vec<String> {
    // Can't be read: the settings check fails and names the file.
    preset::explained(c.cfg, c.seat, c.dir, c.with)
        .ok()
        .and_then(|d| d.claude)
        .into_iter()
        .flat_map(|d| d.effective)
        .filter_map(|e| catalog::lookup(e.key.strip_prefix("env.").unwrap_or(&e.key)))
        .filter_map(|e| {
            let since = e.since.as_deref()?;
            (numbers(since) > numbers(have)).then(|| format!("{} needs {since}", e.name))
        })
        .collect()
}

fn version(c: &Context) -> (Status, String) {
    let ours = format!("seatwise {}", env!("CARGO_PKG_VERSION"));
    let agent = c.seat.agent.binary();
    let printed = match agent_version(c) {
        Ok(Some(text)) => text,
        Ok(None) => return (Status::Warn, format!("{ours}; `{agent} --version` failed")),
        Err(e) => return (Status::Fail, format!("{ours}; {e:#}")),
    };
    let Some(v) = version_in(&printed) else {
        return (Status::Ok, format!("{ours}, {agent} version unknown"));
    };
    let newer = match c.seat.agent {
        Agent::Claude => too_new(c, v),
        Agent::Codex => Vec::new(),
    };
    if newer.is_empty() {
        (Status::Ok, format!("{ours}, {agent} {v}"))
    } else {
        (
            Status::Warn,
            format!("{ours}, {agent} {v} is too old: {}", newer.join(", ")),
        )
    }
}

fn hooks(c: &Context) -> (Status, String) {
    let level = c.cfg.enforcement_of(c.seat);
    let state = claude::hook_state(c.cfg, c.seat, c.exe);
    let fix = format!("`seat install-hooks {}`", c.seat.name);
    match (level, state) {
        (Enforcement::Strict, claude::HookState::Unknown(why)) => (
            Status::Fail,
            format!("unknown, its settings can't be read: {why}"),
        ),
        (_, claude::HookState::Unknown(why)) => (
            Status::Warn,
            format!("unknown, its settings can't be read: {why}"),
        ),
        (Enforcement::Off, claude::HookState::Missing) => {
            (Status::Ok, "none, enforcement is off".into())
        }
        (Enforcement::Off, _) => (
            Status::Warn,
            "still installed though enforcement is off (`seat doctor --fix`)".into(),
        ),
        (_, claude::HookState::Current) => (Status::Ok, "installed".into()),
        (Enforcement::Strict, claude::HookState::Missing) => (
            Status::Fail,
            format!("not installed, so nothing is checked ({fix})"),
        ),
        _ => (Status::Warn, format!("missing or outdated ({fix})")),
    }
}

fn settings(c: &Context) -> (Status, String) {
    if c.seat.agent != Agent::Claude {
        return (
            Status::Skipped,
            "presets apply to Claude Code seats only".into(),
        );
    }
    let file = crate::settings::file(c.seat);
    let wrong = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .is_err()
            .then(|| "is not valid JSON".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("can't be read: {e}")),
    };
    if let Some(wrong) = wrong {
        return (Status::Fail, format!("{} {wrong}", paths::contract(&file)));
    }
    let doc = match preset::explained(c.cfg, c.seat, c.dir, c.with) {
        Ok(d) => d.claude,
        Err(e) => return (Status::Fail, format!("{e:#}")),
    };
    let name = doc
        .as_ref()
        .and_then(|d| d.preset.as_deref())
        .unwrap_or("none");
    let print = doc.as_ref().map_or("-", |d| d.fingerprint.as_str());
    (Status::Ok, format!("preset {name}, fingerprint {print}"))
}

/// Doctor's errors and warnings about this seat, or about no seat in particular; counted, not repeated.
fn doctor_findings(c: &Context) -> (Status, String) {
    let findings = doctor::check(c.cfg, c.exe);
    doctor::remember(c.cfg, &findings);
    let (errors, warnings) = doctor::counts(&findings, Some(&c.seat.name));
    let status = match (errors, warnings) {
        (0, 0) => return (Status::Ok, "nothing to fix".into()),
        (0, _) => Status::Warn,
        _ => Status::Fail,
    };
    (
        status,
        format!("{errors} error(s), {warnings} warning(s) (`seat doctor`)"),
    )
}

fn suggestions(c: &Context) -> (Status, String) {
    match sentinel::check_here(c.cfg, c.seat, c.dir).len() {
        0 => (Status::Ok, "no suggestions".into()),
        n => (Status::Warn, format!("{n} suggestion(s) (`seat sentinel`)")),
    }
}

/// `[check]` as it applies to `seat` in `dir`: the seat's own over `[check]`, the folder group's over both.
pub fn options(cfg: &Config, seat: &Seat, dir: &Path) -> crate::config::CheckOptions {
    let mut o = cfg.check_of(seat);
    if let Some(c) = preset::group_for(cfg, dir).and_then(|g| g.check.as_ref()) {
        c.over(&mut o);
    }
    o
}

/// `seat check`: every configured check of `seat` in `dir`, run now. `ask_login` also asks Claude Code about the login,
/// configured or not.
pub fn now_for(cfg: &Config, seat: &Seat, dir: &Path, exe: &Path, ask_login: bool) -> Vec<Line> {
    let c = Context {
        cfg,
        seat,
        dir,
        with: &[],
        exe,
        ask_login,
    };
    let mut checks = options(cfg, seat, dir).checks;
    if ask_login && !checks.contains(&CheckKind::Login) {
        checks.push(CheckKind::Login);
    }
    run(&c, &checks, None)
}

pub fn line(l: &Line) -> String {
    format!(
        "{:<5} {:<9} {}",
        l.status.as_str(),
        l.kind.as_str(),
        l.detail
    )
}

pub fn json_doc(seat: &Seat, dir: &Path, lines: &[Line]) -> Value {
    json!({
        "schema": machine::SCHEMA,
        "seat": seat.name,
        "path": dir.display().to_string(),
        "checks": lines
            .iter()
            .map(|l| json!({
                "name": l.kind.as_str(),
                "status": l.status,
                "detail": l.detail,
            }))
            .collect::<Vec<_>>(),
    })
}

fn report(seat: &Seat, output: CheckOutput, lines: &[Line]) -> Vec<String> {
    let wrong = |l: &&Line| matches!(l.status, Status::Warn | Status::Fail);
    let mut out = Vec::new();
    match output {
        CheckOutput::Full => return lines.iter().map(line).collect(),
        CheckOutput::Quiet => {}
        CheckOutput::Summary => {
            let count = |s: Status| lines.iter().filter(|l| l.status == s).count();
            let mut parts = vec![format!("seat {}", seat.name)];
            for (n, what) in [
                (count(Status::Ok), "ok"),
                (count(Status::Warn), "warn"),
                (count(Status::Fail), "fail"),
            ] {
                if n > 0 {
                    parts.push(format!("{n} {what}"));
                }
            }
            let later = lines.iter().filter(|l| l.deferred).count();
            if later > 0 {
                parts.push(format!("{later} left for a later start"));
            }
            out.push(parts.join(" · "));
        }
    }
    out.extend(
        lines
            .iter()
            .filter(wrong)
            .map(|l| format!("{} {}: {}", l.status.as_str(), l.kind.as_str(), l.detail)),
    );
    out
}

/// On `seat run`, when the seat's `[check]` is enabled: printed, and returned so the session can show it too (a
/// terminal agent clears the screen as it starts). Never fails the start.
pub fn on_start(cfg: &Config, seat: &Seat, dir: &Path, with: &[String]) -> Vec<String> {
    let options = options(cfg, seat, dir);
    if !options.enabled {
        return Vec::new();
    }
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let started = Instant::now();
    let every = Duration::from_secs(parse_interval(&options.interval).unwrap_or(3600));
    let c = Context {
        cfg,
        seat,
        dir,
        with,
        exe: &exe,
        ask_login: false,
    };
    let lines = run(&c, &options.checks, Some(every));
    let mut shown = Vec::new();
    if options.output == CheckOutput::Full {
        shown.extend(
            preset::explain(cfg, seat, dir, with)
                .unwrap_or_else(|e| format!("what a session here runs with is unknown: {e:#}"))
                .lines()
                .map(str::to_owned),
        );
    }
    shown.extend(report(seat, options.output, &lines));
    for l in &shown {
        errln!("seat: check: {l}");
    }
    runlog::line(&format!(
        "check seat={} took {}ms",
        seat.name,
        started.elapsed().as_millis()
    ));
    shown
}

/// What a start's check said, kept for the session's SessionStart hook to show once.
fn start_note(id: u32) -> PathBuf {
    paths::data_dir()
        .join("check")
        .join(format!("start-{id}.txt"))
}

/// Whether a text is what [`on_start`] gives to keep: what a session runs with, a seat's summary or single checks.
pub fn is_note(text: &str) -> bool {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    if let Some(seat) = first.strip_prefix("seat ") {
        return !seat.contains(' ')
            || seat.contains(" · ")
            || lines.next().is_some_and(|l| l.starts_with("project  "));
    }
    let mut words = first.split_whitespace();
    let status = words.next().unwrap_or_default();
    let kind = words.next().unwrap_or_default().trim_end_matches(':');
    first.starts_with("what a session here runs with is unknown: ")
        || [Status::Ok, Status::Warn, Status::Fail, Status::Skipped]
            .iter()
            .any(|s| s.as_str() == status)
            && CheckKind::ALL.iter().any(|k| k.as_str() == kind)
}

/// Keep what a start's check said for the session to show, under this process's id (the session's, once the agent
/// replaces it). Notes a day old that no session took are cleared on the way.
pub fn keep_for_session(lines: &[String]) -> Option<u32> {
    let dir = paths::data_dir().join("check");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let day = Duration::from_secs(24 * 3600);
        for e in entries.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().unwrap_or_default() > day);
            if old && e.file_name().to_string_lossy().starts_with("start-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let id = std::process::id();
    std::fs::create_dir_all(&dir).ok()?;
    crate::store::write(&start_note(id), lines.join("\n")).ok()?;
    Some(id)
}

/// The SessionStart hook that shows the kept check to the person (`seat hook check <id>`), this session only.
pub fn add_to_session(session: &mut serde_json::Value, exe: &Path, id: u32) {
    let exe = crate::quote::program(&exe.display().to_string());
    crate::preset::add_hook(
        session,
        "SessionStart",
        serde_json::json!({ "hooks": [{ "type": "command", "command": format!("{exe} hook check {id}") }] }),
    );
}

/// The hook's answer: the kept check as a message shown to the person, once (a resumed or compacted session doesn't
/// repeat it).
pub fn take_for_session(id: u32) -> Option<String> {
    let file = start_note(id);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut message = format!("seat check\n{text}");
    if message.len() > 9000 {
        let mut end = 9000;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push('…');
    }
    Some(serde_json::json!({ "systemMessage": message }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_version_is_found_in_what_it_prints() {
        assert_eq!(version_in("2.1.334 (Claude Code)\n"), Some("2.1.334"));
        assert_eq!(version_in("codex-cli 0.55.0"), Some("0.55.0"));
        assert_eq!(version_in("no version here."), None);
    }
}
