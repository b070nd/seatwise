//! The air gap: which folders a seat may start in and touch, and which org it must be signed into.
//! Used by the launcher and by the two Claude Code hooks (`seat hook prompt|tool <seat>`).

use crate::config::{Agent, Config, Enforcement, Owner, Seat};
use crate::folders::{GitLink, git_link, normalize, owner_of};
use crate::paths;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `SEATWISE_FORCE=1` gets one start past the start checks (e.g. to run `/login` on a seat signed into the wrong
/// org). Honoured only from a terminal you type in: never inside an agent session and never in a hook (its input
/// is a pipe), so a session can't lift its own guard. The hooks of a forced session still check it.
pub fn forced() -> bool {
    force_honoured(
        std::env::var_os("SEATWISE_FORCE").is_some_and(|v| !v.is_empty()),
        crate::privacy::agent(),
        std::io::IsTerminal::is_terminal(&std::io::stdin()),
    )
}

/// Whether `SEATWISE_FORCE` is set but ignored (inside an agent, or without a terminal).
pub fn force_ignored() -> bool {
    std::env::var_os("SEATWISE_FORCE").is_some_and(|v| !v.is_empty()) && !forced()
}

fn force_honoured(set: bool, agent: bool, terminal: bool) -> bool {
    set && !agent && terminal
}

/// Variables that pick a seat or lift its guard. A shell command that sets or clears one would start the agent (or
/// seatwise) on another seat's login, another config, or without the checks.
pub const GUARD_VARS: [&str; 6] = [
    "SEATWISE_FORCE",
    "SEATWISE_SEAT",
    "SEATWISE_CONFIG",
    "SEATWISE_REVEAL",
    Agent::Claude.home_var(),
    Agent::Codex.home_var(),
];

/// Why the guard says no: what is wrong and, separately, what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub message: String,
    pub resolution: Option<String>,
}

impl Refusal {
    fn new(message: String) -> Self {
        Refusal {
            message,
            resolution: None,
        }
    }

    fn resolve(mut self, resolution: String) -> Self {
        self.resolution = Some(resolution);
        self
    }
}

/// One line, for hooks and warnings: the message and then the resolution.
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        match &self.resolution {
            Some(r) => write!(f, " {r}"),
            None => Ok(()),
        }
    }
}

impl From<Refusal> for crate::error::UserError {
    fn from(r: Refusal) -> Self {
        let mut e = crate::error::UserError::new(r.message).code(crate::error::Code::Refused);
        e.resolution = r.resolution;
        e
    }
}

/// Starting (or prompting) in `dir` as `seat`: the folder must belong to the seat or be shared (`any`).
pub fn check_start(cfg: &Config, seat: &Seat, dir: &Path) -> Result<(), Refusal> {
    may_work(cfg, seat, dir, Unassigned::Closed).map_err(|b| b.at_start(seat, dir))
}

/// Which seats a folder assigned to nobody keeps out. It differs by who asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unassigned {
    /// Nobody: a handoff, and anything that only touches the folder.
    Open,
    /// Strict seats: moving a session.
    ClosedIfStrict,
    /// Seats with enforcement on: the headroom hint and `seat check`.
    ClosedIfEnforced,
    /// Every seat: where a guarded session starts.
    Closed,
}

/// Why a seat may not work in a folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Barred<'a> {
    Owned(&'a str),
    Nobody,
    Unassigned,
    /// A linked worktree of a repository whose git directory is another seat's (`Some`) or closed to every seat.
    Worktree {
        repo: PathBuf,
        owner: Option<&'a str>,
    },
    /// The `.git` found was [`GitLink::Unknown`]: whose repository it is can't be told.
    Unknown(PathBuf),
}

/// Said when a session would start in a folder closed to every seat.
pub fn closed(dir: &Path) -> Refusal {
    Refusal::new(format!(
        "{} is closed to every seat (owner = \"none\")",
        dir.display()
    ))
}

/// Whether `seat` may work in `dir`: never in another seat's folder or one closed to every seat, nor in a linked
/// worktree of a repository that is another seat's or closed. The repository only ever adds a refusal.
pub fn may_work<'a>(
    cfg: &'a Config,
    seat: &Seat,
    dir: &Path,
    unassigned: Unassigned,
) -> Result<(), Barred<'a>> {
    by_folder(cfg, seat, dir, unassigned)?;
    match git_link(dir) {
        GitLink::None => Ok(()),
        GitLink::Unknown(file) => Err(Barred::Unknown(file)),
        GitLink::Linked(repo) => match owner_of(cfg, &repo) {
            Some(Owner::Seat(s)) if s != seat.name => Err(Barred::Worktree {
                repo,
                owner: Some(s),
            }),
            Some(Owner::Nobody) => Err(Barred::Worktree { repo, owner: None }),
            // Its own, shared or assigned to nobody: as the folder says.
            _ => Ok(()),
        },
    }
}

/// Whether the folder `dir` is in lets `seat` work there.
fn by_folder<'a>(
    cfg: &'a Config,
    seat: &Seat,
    dir: &Path,
    unassigned: Unassigned,
) -> Result<(), Barred<'a>> {
    match owner_of(cfg, dir) {
        Some(Owner::Any) => Ok(()),
        Some(Owner::Seat(s)) if s == seat.name => Ok(()),
        Some(Owner::Seat(s)) => Err(Barred::Owned(s)),
        Some(Owner::Nobody) => Err(Barred::Nobody),
        None => {
            let closed = match unassigned {
                Unassigned::Open => false,
                Unassigned::ClosedIfStrict => cfg.enforcement_of(seat) == Enforcement::Strict,
                Unassigned::ClosedIfEnforced => cfg.enforcement_of(seat) != Enforcement::Off,
                Unassigned::Closed => true,
            };
            if closed {
                Err(Barred::Unassigned)
            } else {
                Ok(())
            }
        }
    }
}

impl Barred<'_> {
    /// Said when `seat` would start work in `dir`.
    pub fn at_start(&self, seat: &Seat, dir: &Path) -> Refusal {
        match self {
            Barred::Owned(s) => Refusal::new(format!(
                "{} belongs to seat '{s}', not '{}'.",
                dir.display(),
                seat.name
            ))
            .resolve(format!("Use: seat run {s}")),
            Barred::Nobody => closed(dir),
            Barred::Unassigned => {
                Refusal::new(format!("{} is not assigned to a seat.", dir.display())).resolve(
                    format!(
                        "Add a [[folder]] entry to {} (seat link <seat> <folder>)",
                        paths::config_file().display()
                    ),
                )
            }
            Barred::Worktree { .. } | Barred::Unknown(_) => self.on_access(seat, dir),
        }
    }

    /// Said when a session of `seat` would reach into `path`.
    pub fn on_access(&self, seat: &Seat, path: &Path) -> Refusal {
        match self {
            Barred::Owned(s) => Refusal::new(format!(
                "{} belongs to seat '{s}'; the '{}' seat can't access it.",
                path.display(),
                seat.name
            )),
            Barred::Nobody => Refusal::new(format!("{} is closed to every seat.", path.display())),
            Barred::Unassigned => self.at_start(seat, path),
            Barred::Worktree {
                repo,
                owner: Some(s),
            } => Refusal::new(format!(
                "{} is a worktree of {}, which belongs to seat '{s}'; the '{}' seat can't work in it.",
                path.display(),
                repo.display(),
                seat.name
            )),
            Barred::Worktree { repo, owner: None } => Refusal::new(format!(
                "{} is a worktree of {}, which is closed to every seat.",
                path.display(),
                repo.display()
            )),
            Barred::Unknown(file) => Refusal::new(format!(
                "{} can't be read or names no git directory, so whose repository {} is in can't be told.",
                file.display(),
                path.display()
            )),
        }
    }
}

/// Touching `path` from a `seat` session: blocked only when another seat (or `none`) owns it.
pub fn check_access(cfg: &Config, seat: &Seat, path: &Path) -> Result<(), Refusal> {
    may_work(cfg, seat, path, Unassigned::Open).map_err(|b| b.on_access(seat, path))
}

/// The seat must be signed into its pinned org and as its pinned email. Signed out (or unpinned) passes:
/// there is nothing to compare yet, and logging in must stay possible.
pub fn check_identity(seat: &Seat, org: Option<&str>, email: Option<&str>) -> Result<(), Refusal> {
    if let (Some(want), Some(got)) = (seat.org_uuid.as_deref(), org)
        && want != got
    {
        // No identifiers in the message: it can reach the model (hooks) and leave the machine.
        return Err(Refusal::new(format!(
            "seat '{}' is signed into another org than the one pinned for it.",
            seat.name
        ))
        .resolve(
            "Run /login and pick the pinned org (`seat list` shows it on your terminal; SEATWISE_FORCE=1 to start \
             anyway)."
                .into(),
        ));
    }
    if let (Some(want), Some(got)) = (seat.email.as_deref(), email)
        && !want.eq_ignore_ascii_case(got)
    {
        return Err(Refusal::new(format!(
            "seat '{}' is signed in with another account than the one pinned for it.",
            seat.name
        ))
        .resolve("Run /login with the pinned account (SEATWISE_FORCE=1 to start anyway).".into()));
    }
    Ok(())
}

/// [`check_identity`] against what `seat`'s state file says. `org` is one already known from elsewhere and wins over
/// the file's. A file that can't be read is not a sign-out: for a pin it would have to answer, that is not a pass.
pub fn check_account(seat: &Seat, org: Option<&str>) -> Result<(), Refusal> {
    match crate::claude::account(seat) {
        Ok(account) => {
            let account = account.unwrap_or_default();
            let org = org.or(account.org_uuid.as_deref());
            check_identity(seat, org, account.email.as_deref())
        }
        Err(e) => {
            let unanswered = seat.email.is_some() || (seat.org_uuid.is_some() && org.is_none());
            if !unanswered {
                return check_identity(seat, org, None);
            }
            Err(Refusal::new(format!(
                "seat '{}' has an account pinned, and which one is signed in can't be read: {e:#}.",
                seat.name
            ))
            .resolve(format!(
                "Repair that file, or move it aside and run `seat login {}` (SEATWISE_FORCE=1 to start anyway).",
                seat.name
            )))
        }
    }
}

/// What a hook tells Claude Code.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Let it through, but tell the user (the tool hook asks for confirmation).
    Warn(String),
    Block(String),
}

impl Verdict {
    fn at(level: Enforcement, check: Result<(), Refusal>) -> Self {
        match (check, level) {
            (Ok(()), _) | (Err(_), Enforcement::Off) => Verdict::Allow,
            (Err(m), Enforcement::Warn) => Verdict::Warn(m.to_string()),
            (Err(m), Enforcement::Strict) => Verdict::Block(m.to_string()),
        }
    }
}

/// [`check_account`] for a session of the desktop app: it runs on the app's own login, so that is the one a pin is held
/// against. What the app doesn't say isn't taken from the command line.
fn check_desktop(seat: &Seat, told: &crate::desktop::login::Told) -> Result<(), Refusal> {
    // The command line's account stands in for the app's only where the two are known to be one.
    let proven = || {
        crate::claude::account(seat)
            .ok()
            .flatten()
            .filter(|a| told.is(a))
            .and_then(|a| a.email)
    };
    let email = match &seat.email {
        Some(_) => told.email.clone().or_else(proven),
        None => None,
    };
    check_identity(seat, told.org.as_deref(), email.as_deref()).map_err(|r| {
        r.resolve("Sign out in the desktop app and sign in there with the pinned account.".into())
    })?;
    if (seat.org_uuid.is_some() && told.org.is_none()) || (seat.email.is_some() && email.is_none())
    {
        return Err(Refusal::new(format!(
            "seat '{}' has an account pinned, and the desktop app doesn't say which one it is on.",
            seat.name
        ))
        .resolve(
            "Update the desktop app and sign in there with the pinned account, or work in the terminal.".into(),
        ));
    }
    Ok(())
}

/// UserPromptSubmit: prompts in a folder or org that isn't this seat's.
pub fn hook_prompt(cfg: &Config, seat: &Seat, input: &Value) -> Verdict {
    use crate::desktop::login;
    let told = login::told();
    // Before anything can refuse the prompt: what is kept has to follow the app also when it is on the wrong account.
    let differs = told
        .as_ref()
        .and_then(|t| login::note(cfg, seat, t, input["session_id"].as_str()));
    // No SEATWISE_FORCE here: a session must not be able to lift its own guard.
    let level = cfg.enforcement_of(seat);
    if level == Enforcement::Off {
        return Verdict::Allow;
    }
    let dir = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(PathBuf::from)
        .or_else(|| input["cwd"].as_str().map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(paths::home);
    let start = check_start(cfg, seat, &normalize(&dir, &paths::home()));
    // The desktop app exports the org it is signed into; the CLI keeps it in the state file.
    let org = std::env::var("CLAUDE_CODE_ORGANIZATION_UUID")
        .ok()
        .filter(|o| !o.is_empty());
    let account = || match &told {
        Some(t) => check_desktop(seat, t),
        None => check_account(seat, org.as_deref()),
    };
    let verdict = Verdict::at(level, start.and_then(|()| account()));
    // Said, never refused: only a pin says which account it has to be. A refused prompt is told its reason alone.
    let verdict = match (verdict, differs) {
        (Verdict::Allow, Some(m)) => Verdict::Warn(m),
        (Verdict::Warn(w), Some(m)) => Verdict::Warn(format!("{w}\n{m}")),
        (verdict, _) => return verdict,
    };
    if let Some(session) = input["session_id"].as_str() {
        login::told_of(seat, session);
    }
    verdict
}

/// PreToolUse: file tools and shell commands that reach into another seat's folders.
pub fn hook_tool(cfg: &Config, seat: &Seat, input: &Value) -> Verdict {
    // No SEATWISE_FORCE here: a session must not be able to lift its own guard.
    let level = cfg.enforcement_of(seat);
    if level == Enforcement::Off {
        return Verdict::Allow;
    }
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(paths::home);
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let mut paths = tool_paths(tool, &input["tool_input"], &cwd);
    if seat.agent == Agent::Codex {
        // Codex's tools (shell, apply_patch, ...) aren't Claude Code's: scan everything in the input.
        paths.extend(scan_any(&input["tool_input"], &cwd));
    } else if tool.starts_with("mcp__") && !tool.starts_with("mcp__seatwise__") {
        // seatwise's own team tools are left out: handing a task to a seat names that seat's folder, and the team's
        // rules decide there.
        paths.extend(path_values(&input["tool_input"], &cwd));
    }
    let mut shell = Shell::default();
    shell.read(&input["tool_input"]["command"], &cwd, 0);
    paths.append(&mut shell.reached);
    let check = check_command(&input["tool_input"]["command"])
        .and_then(|()| {
            paths.iter().try_for_each(|p| {
                check_closed(cfg, seat, p).and_then(|()| check_access(cfg, seat, p))
            })
        })
        .and_then(|()| check_settings(seat, tool, &input["tool_input"], &cwd, &shell.written));
    match Verdict::at(level, check) {
        // A Codex hook has no way to ask: what would be asked is refused.
        Verdict::Warn(m) if seat.agent == Agent::Codex => {
            Verdict::Block(format!("{m} Codex can't ask you first, so it is blocked."))
        }
        v => v,
    }
}

/// The values anywhere in an MCP tool's input that are a path as a whole (absolute, home-relative or a `file://` URI).
/// Words inside prose don't count: a message may mention a folder without touching it.
fn path_values(input: &Value, cwd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![input];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) if s.len() < 4096 && !s.contains('\n') => {
                let p = shell_path(s.strip_prefix("file://").unwrap_or(s));
                if p.has_root() {
                    out.push(normalize(&p, cwd));
                }
            }
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    out
}

/// What no session reaches, to read or to change: every seat's login files (its own included), the other seats'
/// setup folders, and seatwise's own config and data (bar the briefs and summaries of the seat's own handoffs).
fn check_closed(cfg: &Config, seat: &Seat, path: &Path) -> Result<(), Refusal> {
    let at = crate::folders::key(path);
    let is = |p: PathBuf| crate::folders::key(&normalize(&p, &paths::home())) == at;
    let holds = |p: PathBuf| at.starts_with(&crate::folders::key(&normalize(&p, &paths::home())));
    let closed = |what: String| {
        Err(Refusal::new(format!("{} {what}", path.display()))
            .resolve("Do it in your own terminal if you mean to.".into()))
    };
    for s in &cfg.seats {
        let login = match s.agent {
            Agent::Claude => Some(s.config_dir().join(".credentials.json")),
            Agent::Codex => None,
        };
        if is(crate::state::file(s)) || login.is_some_and(is) {
            return closed("holds a seat's login, which no session reads or changes.".into());
        }
    }
    // One seat's folder can be inside another's: the innermost says whose it is.
    let depth = |s: &Seat| crate::folders::key(&normalize(&s.config_dir(), &paths::home())).len();
    if let Some(s) = cfg
        .seats
        .iter()
        .filter(|s| holds(s.config_dir()))
        .max_by_key(|s| depth(s))
        .filter(|s| s.name != seat.name)
    {
        return closed(format!(
            "is in seat '{}''s setup folder; the '{}' seat can't access it.",
            s.name, seat.name
        ));
    }
    if is(paths::config_file())
        || (holds(paths::data_dir()) && !crate::handoff::own_text(seat, path))
    {
        return closed(
            "is seatwise's own config or data, which no session reads or changes.".into(),
        );
    }
    Ok(())
}

/// A settings file: it can add or remove hooks and permissions. The seat's own, and any project's.
fn is_settings(seat: &Seat, path: &Path) -> bool {
    let at = crate::folders::key(&normalize(path, &paths::home()));
    let own: &[&str] = match seat.agent {
        Agent::Claude => &["settings.json", "settings.local.json"],
        Agent::Codex => &["config.toml", "hooks.json"],
    };
    let anyones = |mut tail: Vec<String>| {
        let name = tail.pop().unwrap_or_default();
        let dir = tail.pop().unwrap_or_default();
        matches!(
            (dir.as_str(), name.as_str()),
            (".claude", "settings.json" | "settings.local.json")
                | (".codex", "config.toml" | "hooks.json")
        )
    };
    anyones(crate::folders::key(path))
        || anyones(at.clone())
        || own.iter().any(|f| {
            crate::folders::key(&normalize(&seat.config_dir().join(f), &paths::home())) == at
        })
}

/// Settings files: a session may read them, and may change a few harmless keys with Claude's file tools. Anything
/// else, a shell command that writes one, and a change that can't be worked out are refused.
fn check_settings(
    seat: &Seat,
    tool: &str,
    input: &Value,
    cwd: &Path,
    written: &[PathBuf],
) -> Result<(), Refusal> {
    let refuse = |path: &Path| {
        Err(Refusal::new(format!(
            "{} holds settings that guard the session. Only model, effortLevel, theme, language, outputStyle and \
             new permissions.deny or ask rules may change there, through Claude's file tools; nothing in Codex's.",
            path.display()
        ))
        .resolve("Change it in your own terminal if you mean to.".into()))
    };
    let holds_settings = |dir: &Path| {
        [
            "settings.json",
            "settings.local.json",
            "config.toml",
            "hooks.json",
        ]
        .iter()
        .map(|f| dir.join(f))
        .any(|f| f.exists() && is_settings(seat, &f))
    };
    if let Some(p) = written
        .iter()
        .find(|p| is_settings(seat, p) || holds_settings(p))
    {
        return refuse(p);
    }
    if seat.agent == Agent::Codex {
        let mut stack = vec![input];
        while let Some(v) = stack.pop() {
            match v {
                Value::String(s) => {
                    for line in s.lines().map(str::trim) {
                        let patched = ["Add File: ", "Update File: ", "Delete File: ", "Move to: "]
                            .iter()
                            .find_map(|h| line.strip_prefix("*** ")?.strip_prefix(h));
                        if let Some(p) = patched {
                            let p = cwd.join(shell_path(p.trim()));
                            if is_settings(seat, &p) {
                                return refuse(&p);
                            }
                        }
                    }
                }
                Value::Array(a) => stack.extend(a),
                Value::Object(o) => stack.extend(o.values()),
                _ => {}
            }
        }
    }
    if !matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        return Ok(());
    }
    let Some(path) = input["file_path"]
        .as_str()
        .or_else(|| input["notebook_path"].as_str())
        .map(|p| cwd.join(shell_path(p)))
    else {
        return Ok(());
    };
    if !is_settings(seat, &path) || harmless_change(tool, input, &path) {
        return Ok(());
    }
    refuse(&path)
}

/// Whether a file tool's change to a Claude settings file touches only what a session may change. Compares the
/// file before and after; anything that can't be worked out is not harmless.
fn harmless_change(tool: &str, input: &Value, path: &Path) -> bool {
    // Only Claude's settings have keys known to be harmless.
    if !path
        .file_name()
        .is_some_and(|n| n == "settings.json" || n == "settings.local.json")
    {
        return false;
    }
    let before = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return false,
    };
    let edit = |text: String, e: &Value| -> Option<String> {
        let (old, new) = (e["old_string"].as_str()?, e["new_string"].as_str()?);
        if old.is_empty() {
            return text.is_empty().then(|| new.to_string());
        }
        match text.matches(old).count() {
            0 => None,
            1 => Some(text.replacen(old, new, 1)),
            _ => (e["replace_all"] == true).then(|| text.replace(old, new)),
        }
    };
    let after = match tool {
        "Write" => input["content"].as_str().map(str::to_owned),
        "Edit" => edit(before.clone(), input),
        "MultiEdit" => input["edits"]
            .as_array()
            .and_then(|edits| edits.iter().try_fold(before.clone(), edit)),
        _ => None,
    };
    let object = |text: &str| match text.trim() {
        "" => Some(serde_json::Map::new()),
        t => serde_json::from_str::<serde_json::Map<String, Value>>(t).ok(),
    };
    let (Some(before), Some(after)) = (object(&before), after.as_deref().and_then(object)) else {
        return false;
    };
    before.keys().chain(after.keys()).all(|key| {
        let (old, new) = (before.get(key), after.get(key));
        old == new
            || match key.as_str() {
                "model" | "effortLevel" | "theme" | "language" | "outputStyle" => true,
                "permissions" => only_adds_restrictions(old, new),
                _ => false,
            }
    })
}

/// `permissions` changed only by adding `deny` or `ask` rules.
fn only_adds_restrictions(old: Option<&Value>, new: Option<&Value>) -> bool {
    let empty = serde_json::Map::new();
    let object = |v: Option<&Value>| match v {
        None => Some(empty.clone()),
        Some(v) => v.as_object().cloned(),
    };
    let (Some(old), Some(new)) = (object(old), object(new)) else {
        return false;
    };
    old.keys().chain(new.keys()).all(|key| {
        let (before, after) = (old.get(key), new.get(key));
        before == after
            || (matches!(key.as_str(), "deny" | "ask")
                && after.and_then(Value::as_array).is_some_and(|after| {
                    before.is_none_or(|b| {
                        b.as_array()
                            .is_some_and(|b| b.iter().all(|rule| after.contains(rule)))
                    })
                }))
    })
}

/// What a shell command reaches by a relative path or `cd`, and what it writes to, as far as it can be read.
#[derive(Default)]
struct Shell {
    reached: Vec<PathBuf>,
    written: Vec<PathBuf>,
}

impl Shell {
    fn read(&mut self, command: &Value, cwd: &Path, depth: usize) {
        match command {
            Value::String(s) => {
                let mut dir = cwd.to_path_buf();
                for words in simple_commands(&without_heredocs(s)) {
                    self.simple(&words, &mut dir, depth);
                }
            }
            Value::Array(a) => {
                let words: Vec<String> = a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                self.simple(&words, &mut cwd.to_path_buf(), depth);
            }
            _ => {}
        }
    }

    fn simple(&mut self, words: &[String], dir: &mut PathBuf, depth: usize) {
        let at = |dir: &Path, w: &str| dir.join(shell_path(w));
        for pair in words.windows(2).filter(|p| p[0] == TO) {
            self.written.push(at(dir, &pair[1]));
        }
        let h = program(words);
        let Some(head) = words.get(h) else {
            return;
        };
        let rest = &words[h + 1..];
        let base = base_name(head);
        let args: Vec<&String> = rest
            .iter()
            .take_while(|w| *w != TO)
            .filter(|w| !w.starts_with('-'))
            .collect();
        if matches!(base, "cd" | "pushd") {
            let to = args.first().map_or("~", |w| w.as_str());
            if !to.contains(['$', '*', '?']) {
                *dir = normalize(&shell_path(to), dir);
                self.reached.push(dir.clone());
            }
            return;
        }
        for w in &words[h..] {
            let w = match w.split_once('=') {
                Some((flag, value)) if flag.starts_with('-') => value,
                _ => w,
            };
            if (w.contains('/') || w == "..")
                && !w.starts_with('-')
                && !w.contains("://")
                && !w.contains(|c: char| c.is_whitespace() || "$*?[{<\u{1}".contains(c))
                && !shell_path(w).has_root()
            {
                self.reached.push(normalize(Path::new(w), dir));
            }
        }
        // `-i` also hides in a cluster of switches: `sed -Ei`, `perl -pi`.
        let switches: &[char] = if base.eq_ignore_ascii_case("perl") {
            &[
                'p', 'l', 'n', 'a', 'w', 's', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9',
            ]
        } else {
            &['n', 'E', 'r', 's', 'z']
        };
        let in_place = rest.iter().any(|w| {
            w.starts_with("--in-place")
                || w.strip_prefix('-')
                    .is_some_and(|f| f.trim_start_matches(switches).starts_with('i'))
        });
        match base.to_ascii_lowercase().as_str() {
            "rm" | "tee" | "truncate" | "shred" | "unlink" | "remove-item" | "set-content"
            | "add-content" | "clear-content" | "out-file" => {
                self.written.extend(args.iter().map(|w| at(dir, w)));
            }
            "sed" | "perl" if in_place => self.written.extend(args.iter().map(|w| at(dir, w))),
            verb @ ("cp" | "install" | "ln" | "rsync" | "copy-item" | "mv" | "move-item") => {
                if let Some((to, from)) = args.split_last() {
                    // Moving a file away changes it too.
                    if matches!(verb, "mv" | "move-item") {
                        self.written.extend(from.iter().map(|w| at(dir, w)));
                    }
                    let to = at(dir, to);
                    if to.is_dir() {
                        self.written.extend(
                            from.iter()
                                .filter_map(|f| Path::new(f).file_name())
                                .map(|f| to.join(f)),
                        );
                    } else {
                        self.written.push(to);
                    }
                }
            }
            "dd" => self.written.extend(
                args.iter()
                    .filter_map(|w| w.strip_prefix("of="))
                    .map(|w| at(dir, w)),
            ),
            _ => {}
        }
        if depth < 3 {
            if base == "eval" {
                self.read(&Value::String(rest.join(" ")), dir, depth + 1);
            } else if let Some(script) = inline_script(base, rest) {
                self.read(&Value::String(script.clone()), dir, depth + 1);
            }
        }
    }
}

/// A command without the text of its here-documents, which is data, not commands of this shell.
fn without_heredocs(cmd: &str) -> String {
    let mut out = String::new();
    let mut end: Option<String> = None;
    for line in cmd.lines() {
        if let Some(word) = &end {
            if line.trim() == word {
                end = None;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        end = line.split_once("<<").and_then(|(_, after)| {
            let word: String = after
                .trim_start_matches('-')
                .trim_start()
                .trim_start_matches(['\'', '"'])
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            word.starts_with(|c: char| c.is_alphabetic() || c == '_')
                .then_some(word)
        });
    }
    out
}

/// A shell command (a string, or a command vector as Codex sends it) must not set or clear a [`GUARD_VARS`]
/// variable, remove the variables that tell a session from you, or start an agent without its hooks.
pub fn check_command(command: &Value) -> Result<(), Refusal> {
    let found = match command {
        Value::String(s) => command_gets_around(s, 0),
        Value::Array(a) => {
            let words: Vec<String> = a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            words_get_around(&words, 0)
        }
        _ => None,
    };
    match found {
        None => Ok(()),
        Some(what) => Err(Refusal::new(format!(
            "this command {what}, which would get around the seat's guard."
        ))
        .resolve("Run it in your own terminal if you mean to.".into())),
    }
}

fn command_gets_around(cmd: &str, depth: usize) -> Option<String> {
    simple_commands(cmd)
        .iter()
        .find_map(|w| words_get_around(w, depth))
}

fn base_name(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// Where the program of a simple command starts, past assignments, shell keywords and the commands that only run
/// another one (`env`, `sudo`, `timeout`, `xargs`, ...).
fn program(words: &[String]) -> usize {
    let mut i = 0;
    while let Some(w) = words.get(i) {
        if w.contains('=') && !w.starts_with('-') {
            i += 1;
            continue;
        }
        let base = base_name(w);
        let takes_value: &[&str] = match base {
            "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "!" | "{" | "exec"
            | "command" | "builtin" | "nohup" | "time" | "doas" | "sudo" => &[],
            "env" => &["-u", "--unset", "-C"],
            "nice" => &["-n"],
            "timeout" => &["-s", "-k", "--signal", "--kill-after"],
            "xargs" => &["-I", "-n", "-P", "-d", "-E", "-L", "-s", "-a"],
            // `script -c "..."` is read like a shell; otherwise a file and then the command follow.
            "script" if !words[i + 1..].iter().any(|w| w == "-c") => &["-t"],
            _ => break,
        };
        i += 1;
        while let Some(o) = words.get(i).filter(|o| o.starts_with('-')) {
            i += if takes_value.contains(&o.as_str()) {
                2
            } else {
                1
            };
        }
        if matches!(base, "timeout" | "script") {
            i += 1;
        }
    }
    i.min(words.len())
}

/// The script a shell is handed on its command line (`bash -c '...'`).
fn inline_script<'a>(base: &str, rest: &'a [String]) -> Option<&'a String> {
    if !matches!(
        base,
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "pwsh" | "powershell" | "script"
    ) {
        return None;
    }
    rest.iter()
        .position(|o| {
            o.eq_ignore_ascii_case("-command")
                || (o.starts_with('-') && !o.starts_with("--") && o.ends_with('c'))
        })
        .and_then(|at| rest.get(at + 1))
}

/// How one simple command would get around the guard, if it does.
fn words_get_around(words: &[String], depth: usize) -> Option<String> {
    let var_in = |list: &[&'static str], w: &str| {
        let name = w.split_once('=').map_or(w, |(n, _)| n);
        list.iter().copied().find(|v| *v == name)
    };
    let guard = |w: &str| var_in(&GUARD_VARS, w);
    let marker = |w: &str| var_in(&crate::privacy::AGENT_VARS, w);
    let sets = |v: &str| format!("sets or clears {v}");
    let removes = |v: &str| format!("removes {v}, which tells a session from you");
    let simple = |w: &str| {
        w.strip_prefix("CLAUDE_CODE_SIMPLE=")
            .is_some_and(|v| !v.is_empty() && v != "0")
    };
    let no_hooks = || "starts an agent without the seat's hooks".to_string();
    let ps_env = |w: &str| {
        let lower = w.to_ascii_lowercase();
        ["$env:", "env:"]
            .iter()
            .find_map(|p| lower.starts_with(p).then(|| guard(&w[p.len()..])))
            .flatten()
    };
    if let Some(v) = words.iter().find_map(|w| ps_env(w)) {
        return Some(sets(v));
    }
    let h = program(words);
    let (front, command) = words.split_at(h);
    if let Some(v) = front.iter().find_map(|w| guard(w)) {
        // A bare name here is the value of `env -u`, or of another wrapper's option.
        return Some(sets(v));
    }
    if front.iter().any(|w| simple(w)) {
        return Some(no_hooks());
    }
    if let Some(env) = front.iter().position(|w| base_name(w) == "env") {
        for (n, o) in front.iter().enumerate().skip(env + 1) {
            let unset = match o.as_str() {
                "-u" | "--unset" => front.get(n + 1).map(String::as_str),
                _ => o.strip_prefix("--unset="),
            };
            if let Some(v) = unset.and_then(guard) {
                return Some(sets(v));
            }
            if let Some(v) = unset.and_then(marker) {
                return Some(removes(v));
            }
            let emptied = matches!(o.as_str(), "-i" | "-" | "--ignore-environment");
            let agent = command
                .iter()
                .flat_map(|w| w.split_whitespace())
                .any(|w| matches!(base_name(w), "seat" | "claude" | "codex"));
            if emptied && agent {
                return Some(removes("every variable"));
            }
        }
    }
    let (head, rest) = command.split_first()?;
    let base = base_name(head);
    match base {
        "export" | "declare" | "typeset" | "local" | "readonly" | "unset" | "setenv" | "set" => {
            if let Some(v) = rest.iter().find_map(|w| guard(w)) {
                return Some(sets(v));
            }
            if (base == "unset" || rest.iter().any(|w| w == "-n"))
                && let Some(v) = rest.iter().find_map(|w| marker(w))
            {
                return Some(removes(v));
            }
            rest.iter().any(|w| simple(w)).then(no_hooks)
        }
        "eval" if depth < 3 => command_gets_around(&rest.join(" "), depth + 1),
        _ if base == "seat" || base == "claude" || base.starts_with("claude-") => {
            let without = rest.iter().enumerate().any(|(n, w)| {
                let (flag, value) = match w.split_once('=') {
                    Some((f, v)) => (f, Some(v)),
                    None => (w.as_str(), rest.get(n + 1).map(String::as_str)),
                };
                match flag {
                    "--bare" | "--safe-mode" => true,
                    "--setting-sources" => {
                        value.is_some_and(|v| !v.split(',').any(|s| s.trim() == "user"))
                    }
                    "--settings" => value.is_some_and(|v| v.contains("disableAllHooks")),
                    _ => false,
                }
            });
            without.then(no_hooks)
        }
        _ if depth < 3 => inline_script(base, rest).and_then(|s| command_gets_around(s, depth + 1)),
        _ => None,
    }
}

/// Marks an output redirection among a simple command's words; quoted text can't produce it.
const TO: &str = "\u{1}>";

/// A shell command split into simple commands (at `; | & ( )`, newlines and backticks), each as its words.
fn simple_commands(cmd: &str) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    let end_word = |cur: &mut String, out: &mut Vec<Vec<String>>| {
        if !cur.is_empty() {
            out.last_mut().unwrap().push(std::mem::take(cur));
        }
    };
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
                c if ";|&()`\n".contains(c) => {
                    end_word(&mut cur, &mut out);
                    if !out.last().unwrap().is_empty() {
                        out.push(Vec::new());
                    }
                }
                '>' => {
                    // `2>file`: the number is part of the redirection, not an argument.
                    if cur.chars().all(|c| c.is_ascii_digit()) {
                        cur.clear();
                    }
                    end_word(&mut cur, &mut out);
                    chars.next_if(|n| matches!(n, '>' | '|'));
                    out.last_mut().unwrap().push(TO.to_string());
                }
                c if c.is_whitespace() => end_word(&mut cur, &mut out),
                c => cur.push(c),
            },
        }
    }
    end_word(&mut cur, &mut out);
    out.retain(|w| !w.is_empty());
    out
}

/// Every path a tool call would touch, as far as can be told from its input.
/// Shell commands are scanned here for absolute and home-relative paths; [`Shell`] follows relative ones.
pub fn tool_paths(tool: &str, input: &Value, cwd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for key in ["file_path", "path", "notebook_path"] {
        if let Some(s) = input[key].as_str() {
            out.push(normalize(&shell_path(s), cwd));
        }
    }
    if tool == "Glob"
        && let Some(pattern) = input["pattern"].as_str()
    {
        let fixed = &pattern[..pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len())];
        out.push(normalize(&shell_path(fixed), cwd));
    }
    if tool == "Grep"
        && let Some(glob) = input["glob"].as_str()
        && glob.contains("..")
    {
        let fixed = &glob[..glob.find(['*', '?', '[', '{']).unwrap_or(glob.len())];
        let base = normalize(&shell_path(input["path"].as_str().unwrap_or(".")), cwd);
        out.push(normalize(&shell_path(fixed), &base));
    }
    if let Some(cmd) = input["command"].as_str() {
        for t in tokens(cmd) {
            let p = shell_path(&t);
            if p.has_root() {
                out.push(normalize(&p, cwd));
            }
        }
    }
    out
}

/// Paths anywhere in a tool input: absolute and home-relative words in every string (and array of strings, like
/// a command vector), and the file lines of a patch (`*** Update File: src/x.rs`), relative ones included.
pub fn scan_any(input: &Value, cwd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![input];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) => {
                for line in s.lines() {
                    for head in [
                        "*** Add File: ",
                        "*** Update File: ",
                        "*** Delete File: ",
                        "*** Move to: ",
                    ] {
                        if let Some(p) = line.trim().strip_prefix(head) {
                            out.push(normalize(&shell_path(p.trim()), cwd));
                        }
                    }
                }
                for t in tokens(s) {
                    let p = shell_path(&t);
                    if p.has_root() {
                        out.push(normalize(&p, cwd));
                    }
                }
            }
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    out
}

/// Expand home references; on Windows also accept Git Bash paths (`/c/Users/...`).
fn shell_path(s: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let b = s.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b'/' {
            return PathBuf::from(format!("{}:\\{}", b[1] as char, &s[3..]));
        }
    }
    paths::expand(s)
}

/// Split a shell command into words: quotes and `\ ` respected, split on whitespace and `; | & ( ) < > \``.
/// For `--flag=value` words the value is returned too.
pub fn tokens(cmd: &str) -> Vec<String> {
    fn flush(cur: &mut String, out: &mut Vec<String>) {
        if cur.is_empty() {
            return;
        }
        if let Some((_, value)) = cur.split_once('=')
            && !value.is_empty()
        {
            out.push(value.to_string());
        }
        out.push(std::mem::take(cur));
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' if chars.peek().is_some_and(|n| n.is_whitespace()) => {
                    cur.push(chars.next().unwrap())
                }
                c if c.is_whitespace() || ";|&()<>`".contains(c) => flush(&mut cur, &mut out),
                c => cur.push(c),
            },
        }
    }
    flush(&mut cur, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Folder;
    use serde_json::json;

    #[test]
    fn tokenizes_like_a_shell() {
        assert_eq!(
            tokens(r#"cat "/a b/c" '/d e'|grep x; ls /f\ g --out=/h"#),
            vec![
                "cat", "/a b/c", "/d e", "grep", "x", "ls", "/f g", "/h", "--out=/h"
            ]
        );
    }

    #[test]
    fn finds_paths_in_tool_input() {
        // First components longer than one letter: on Windows `/x/...` reads as the Git Bash drive X:.
        let cwd = Path::new("/work");
        let paths = |tool: &str, input: Value| tool_paths(tool, &input, cwd);
        let norm = |p: &str| normalize(Path::new(p), cwd);
        assert_eq!(
            paths("Read", json!({"file_path": "/data/y"})),
            vec![norm("/data/y")]
        );
        assert_eq!(
            paths("Glob", json!({"pattern": "/data/**/*.rs"})),
            vec![norm("/data")]
        );
        assert_eq!(
            paths("Grep", json!({"pattern": "/not/a/path"})),
            Vec::<PathBuf>::new(),
            "Grep pattern is a regex"
        );
        let home = paths::home();
        let found = paths("Bash", json!({"command": "cd ~/p && cat /etc/hosts rel/x"}));
        assert!(
            found
                .iter()
                .any(|p| p.starts_with(normalize(&home, cwd).join("p"))),
            "{found:?}"
        );
        assert!(found.iter().any(|p| p.ends_with("hosts")), "{found:?}");
        assert!(
            !found.iter().any(|p| p.ends_with("x")),
            "relative words are followed by Shell, not here"
        );
    }

    #[test]
    fn scans_codex_inputs() {
        let cwd = Path::new("/work");
        let found = scan_any(
            &json!({
                "command": ["bash", "-lc", "cat /data/secret"],
                "patch": "*** Begin Patch\n*** Update File: ../other/x.rs\n@@\n*** End Patch"
            }),
            cwd,
        );
        assert!(found.iter().any(|p| p.ends_with("secret")), "{found:?}");
        assert!(
            found
                .iter()
                .any(|p| p.ends_with("other/x.rs") && !p.starts_with("/work")),
            "relative patch paths resolve against cwd: {found:?}"
        );
    }

    #[test]
    fn decisions() {
        let t = tempfile::tempdir().unwrap();
        let root = normalize(t.path(), Path::new("/"));
        let folder = |p: &str, o: &str| Folder {
            path: root.join(p).to_string_lossy().into(),
            owner: o.into(),
            env: None,
        };
        let seat = |n: &str| Seat {
            name: n.into(),
            config_dir: format!("~/.c-{n}"),
            ..Seat::default()
        };
        let cfg = Config {
            enforcement: Enforcement::Strict,
            seats: vec![seat("a"), seat("b")],
            folders: vec![
                folder("", "none"),
                folder("a", "a"),
                folder("a/b", "b"),
                folder("start", "any"),
            ],
            ..Config::default()
        };
        let (a, b) = (&cfg.seats[0], &cfg.seats[1]);
        assert!(check_start(&cfg, a, &root.join("a/x")).is_ok());
        let refused = check_start(&cfg, b, &root.join("a/x")).unwrap_err();
        assert!(refused.message.contains("seat 'a'"));
        assert_eq!(refused.resolution.as_deref(), Some("Use: seat run a"));
        assert!(
            refused.to_string().ends_with("Use: seat run a"),
            "hooks get one line"
        );
        assert!(check_start(&cfg, b, &root.join("start")).is_ok());
        assert!(check_start(&cfg, a, &root.join("other")).is_err(), "none");
        assert!(check_start(&cfg, a, Path::new("/unassigned")).is_err());
        assert!(
            check_access(&cfg, a, &root.join("a/b/f")).is_err(),
            "nested folder of another seat"
        );
        assert!(
            check_access(&cfg, a, Path::new("/usr/lib")).is_ok(),
            "unassigned is readable"
        );

        let mut a2 = a.clone();
        a2.org_uuid = Some("org-a".into());
        a2.email = Some("Me@Example.com".into());
        assert!(check_identity(&a2, Some("org-a"), Some("me@example.com")).is_ok());
        assert!(check_identity(&a2, Some("org-b"), None).is_err());
        assert!(check_identity(&a2, Some("org-a"), Some("other@example.com")).is_err());
        assert!(
            check_identity(&a2, None, None).is_ok(),
            "logged out: let them log in"
        );
    }

    #[test]
    fn force_needs_a_terminal_outside_agents() {
        assert!(force_honoured(true, false, true));
        assert!(!force_honoured(true, true, true), "inside an agent");
        assert!(
            !force_honoured(true, false, false),
            "no terminal (an agent's shell, a hook)"
        );
        assert!(!force_honoured(false, false, true));
    }

    #[test]
    fn commands_that_lift_the_guard() {
        let sets = |c: &str| check_command(&json!(c)).is_err();
        assert!(sets("A=1 SEATWISE_FORCE=1 claude"));
        assert!(sets("sudo -E env -i CODEX_HOME=/x codex"));
        assert!(sets("env --unset=SEATWISE_SEAT seat run auto"));
        assert!(sets("(cd x; export SEATWISE_REVEAL=1)"));
        assert!(sets("echo $(SEATWISE_SEAT=b seat list)"));
        assert!(sets("/bin/zsh -ic \"unset CLAUDE_CONFIG_DIR\""));
        assert!(sets("eval 'SEATWISE_CONFIG=/x seat run'"));
        assert!(check_command(&json!(["bash", "-lc", "SEATWISE_SEAT=b claude"])).is_err());
        assert!(
            !sets("echo SEATWISE_FORCE=1"),
            "an argument, not an assignment"
        );
        assert!(!sets("printenv CLAUDE_CONFIG_DIR"));
        assert!(!sets("set -euo pipefail"));
        assert!(!sets("FOO=1 make"));
        for around in [
            "if SEATWISE_FORCE=1 claude -p hi; then :; fi",
            "{ SEATWISE_FORCE=1 claude; }",
            "! SEATWISE_FORCE=1 claude",
            "for i in 1; do SEATWISE_FORCE=1 claude; done",
            "timeout -k 5 60 env SEATWISE_FORCE=1 claude",
            "echo hi | xargs -I x env SEATWISE_FORCE=1 claude x",
            "script -q /dev/null env SEATWISE_FORCE=1 claude",
            "script -qc 'SEATWISE_FORCE=1 claude' /dev/null",
            "env -u CLAUDECODE seat sandbox a off",
            "env -i HOME=/h seat sandbox a off",
            "unset CLAUDECODE; seat sandbox a off",
            "export -n CLAUDECODE",
            "claude --bare -p hi",
            "claude -p hi --safe-mode",
            "claude --setting-sources project",
            "claude --setting-sources=project,local",
            r#"claude --settings '{"disableAllHooks":true}'"#,
            "CLAUDE_CODE_SIMPLE=1 claude",
            "seat run a -- --bare",
        ] {
            assert!(sets(around), "{around}");
        }
        for fine in [
            "env -i PATH=/bin make",
            "env -u FOO claude -p hi",
            "unset FOO",
            "git init --bare repo.git",
            "claude --setting-sources user,project",
            "claude --settings ci.json -p hi",
            "timeout 60 cargo test",
            "echo --bare claude",
            "echo $CLAUDECODE",
        ] {
            assert!(!sets(fine), "{fine}");
        }
        assert!(check_command(&json!(null)).is_ok());
    }

    #[test]
    fn enforcement_levels() {
        let err = || Err(Refusal::new("x".to_string()));
        assert_eq!(Verdict::at(Enforcement::Off, err()), Verdict::Allow);
        assert_eq!(
            Verdict::at(Enforcement::Warn, err()),
            Verdict::Warn("x".into())
        );
        assert_eq!(
            Verdict::at(Enforcement::Strict, err()),
            Verdict::Block("x".into())
        );
        assert_eq!(Verdict::at(Enforcement::Strict, Ok(())), Verdict::Allow);
    }
}
