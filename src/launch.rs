//! `seat run <seat|auto> [agent args...]`: start Claude Code (or Codex) on the right seat, or refuse.

use crate::config::{Agent, Config, Enforcement, Owner, Seat};
use crate::folders::{normalize, owner_of};
use crate::{claude, guard, paths, share, sync};
use crate::{err, errln};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Extras for one start.
#[derive(Debug, Default, Clone)]
pub struct RunOptions {
    /// Usage profiles applied to this session only (`--settings`), not written to settings.json.
    pub with: Vec<String>,
    /// Start in the seat's home repo.
    pub home: bool,
    /// The terminal side of this handoff: its hooks go into this session only.
    pub handoff: Option<String>,
    /// What the start is for; its arguments come before the ones given.
    pub mode: crate::start::Mode,
}

pub fn run(cfg: &Config, seat_arg: &str, opts: &RunOptions, args: &[String]) -> Result<i32> {
    if opts.home {
        let seat = cfg
            .seat(seat_arg)
            .context("--home needs a seat name, not auto")?;
        let home = seat.home().with_context(|| {
            format!(
                "seat '{}' has no home repo (`seat home init {}`)",
                seat.name, seat.name
            )
        })?;
        std::env::set_current_dir(&home).with_context(|| format!("entering {}", home.display()))?;
    }
    let cwd = normalize(&std::env::current_dir()?, &paths::home());
    let owner = owner_of(cfg, &cwd);
    // `claude --version` and `--help` start no session: tools run them from their own folders (a model list, an
    // update check). In a folder no seat owns they get a seat's setup without the folder check.
    let asks_about_itself = matches!(
        args.first().map(String::as_str),
        Some("--version" | "-v" | "--help" | "-h")
    );
    let probe_only =
        seat_arg == "auto" && asks_about_itself && !matches!(owner, Some(Owner::Seat(_)));
    let seat = if probe_only {
        probe_seat(cfg).context("no enabled Claude Code seat to run it on")?
    } else if seat_arg == "auto" {
        resolve_auto(cfg, owner, &cwd)?
    } else {
        cfg.seat_named(seat_arg)?
    };
    if !cfg.is_enabled(seat) {
        let why = if seat.enabled {
            format!(
                "the {} agent is turned off (`seat enable agent:{}`)",
                seat.agent.as_str(),
                seat.agent.as_str()
            )
        } else {
            format!("it is disabled (`seat enable {}`)", seat.name)
        };
        bail!("seat '{}' can't start: {why}", seat.name);
    }
    let args = &[crate::start::args(seat.agent, &opts.mode), args.to_vec()].concat();

    crate::runlog::line(&format!(
        "run seat={} dir={} enforcement={:?} forced={} probe={}",
        seat.name,
        cwd.display(),
        cfg.enforcement_of(seat),
        guard::forced(),
        probe_only
    ));
    if guard::force_ignored() {
        note_line(
            "SEATWISE_FORCE is ignored here: it counts only when you type it in a terminal, not inside a session",
        );
    }
    if !guard::forced() && !probe_only {
        let level = cfg.enforcement_of(seat);
        if level != Enforcement::Off {
            apply(level, guard::check_start(cfg, seat, &cwd))?;
        }
        // Only the state file counts here: an exported CLAUDE_CODE_ORGANIZATION_UUID belongs to whatever started us.
        // A wrong org is always worth a warning (same email in two orgs makes /login land on the wrong one easily).
        let org_level = if level == Enforcement::Strict {
            level
        } else {
            Enforcement::Warn
        };
        apply(org_level, guard::check_account(seat, None))?;
    }
    // After the drift report, so a settings.json changed from outside is still reported.
    for note in sync::reconcile(seat, &cfg.track)? {
        note_line(&note);
    }
    if !probe_only && cfg.enforcement_of(seat) != Enforcement::Off {
        ensure_hooks(cfg, seat)?;
    }
    if !probe_only {
        // The team tools and the vault connectors granted to the seat; a failure is said, the start goes on.
        match std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| crate::wiring::ensure(cfg, seat, &exe))
        {
            Ok(notes) => notes.iter().for_each(|n| note_line(n)),
            Err(e) => note_line(&format!("team wiring not updated: {e:#}")),
        }
    }
    for note in share::apply(cfg, seat)? {
        note_line(&note);
    }
    for note in crate::home::apply_skills(seat)? {
        note_line(&note);
    }
    if let Some(change) = crate::compact::enforce(cfg, seat)? {
        note_line(&change.note(&seat.hooks_file().display().to_string()));
    }
    // A seat that should run sandboxed doesn't start without its sandbox in place (fails closed).
    if let Some(note) = crate::sandbox::enforce(cfg, seat)
        .with_context(|| format!("seat '{}': sandbox not set, so not started", seat.name))?
    {
        note_line(&note);
    }

    crate::sentinel::on_start(cfg, seat, &cwd);
    let mut checked = Vec::new();
    if !probe_only {
        checked = crate::check::on_start(cfg, seat, &cwd, &opts.with);
        if cfg.headroom.hint
            && let Some(hint) = crate::headroom::for_folder(cfg, seat, &cwd, &mut |s| {
                crate::headroom::reading(s, crate::headroom::Source::Ask)
            })
        {
            note_line(&hint);
        }
    }

    // Checked before anything starts: a handoff is one seat's.
    let handoff = opts
        .handoff
        .as_deref()
        .map(|id| crate::handoff::for_run(seat, id))
        .transpose()?;
    let mut cmd = command(seat, &opts.mode)?;
    match &handoff {
        Some(h) => cmd.env("SEATWISE_HANDOFF", &h.meta.id),
        None => cmd.env_remove("SEATWISE_HANDOFF"),
    };
    // Vault entries marked `export`: in this session's environment.
    for (k, v) in crate::vault::session_env(cfg, &seat.name, &cwd)? {
        cmd.env(k, v);
    }
    let resolved = crate::preset::resolve(cfg, seat, &cwd);
    let mut session = json!({});
    if resolved.preset.is_some() && resolved.apply == crate::config::Apply::Session {
        session = resolved.settings.clone();
    }
    match crate::preset::settle_project(cfg, seat, &cwd, &resolved)? {
        Some(crate::preset::Change::Written(file)) => errln!(
            "seat: preset '{}' written to {}",
            resolved.preset.as_deref().unwrap_or_default(),
            file.display()
        ),
        Some(crate::preset::Change::TakenBack(file)) => errln!(
            "seat: preset taken back from {}: it no longer applies there",
            file.display()
        ),
        None => {}
    }
    if let Some(sources) = &resolved.sources {
        cmd.arg("--setting-sources").arg(sources.join(","));
    }
    if owner == Some(Owner::Any) && seat.agent == Agent::Claude {
        // From the shared start folder, the seat can work in its own folders without being asked.
        let dirs: Vec<String> = cfg
            .folders_of(&seat.name)
            .into_iter()
            .filter(|p| p.is_dir())
            .map(|p| p.display().to_string())
            .collect();
        if !dirs.is_empty() {
            crate::settings::merge(
                &mut session,
                &json!({ "permissions": { "additionalDirectories": dirs } }),
            );
        }
    }
    // The enforced compaction window beats project and local settings; a `--with` tier below wins for this session.
    if let Some(t) = crate::compact::of(cfg, seat) {
        crate::settings::merge(&mut session, &json!({ crate::compact::SETTING: t }));
    }
    for name in &opts.with {
        if seat.agent != Agent::Claude {
            bail!("session profiles are for Claude Code seats; Codex has its own `--profile`");
        }
        let profile = crate::plan::settings_of(cfg, name)
            .with_context(|| format!("unknown profile '{name}'"))?;
        crate::settings::merge(&mut session, &profile);
    }
    // The sandbox comes last, so neither a preset nor a profile loosens it, and beats project and local settings.
    if seat.agent == Agent::Claude
        && let Some(e) = crate::sandbox::of(cfg, seat)
    {
        crate::settings::add(
            &mut session,
            &crate::sandbox::claude_settings(cfg, seat, e.level),
        );
    }
    // Opt-in: every tool call of this session is written to the operation log. Presets never carry hooks, so it's
    // added here, to this session only.
    let logged = cfg.logs_operations(resolved.preset.as_deref())
        || handoff.is_some() && cfg.handoff.log_operations;
    if seat.agent == Agent::Claude && logged {
        crate::oplog::add_to_session(&mut session, &std::env::current_exe()?, &seat.name);
    }
    // Opt-in per preset: comments only at the end. The instruction and its hooks go to this session only.
    let comments = seat.agent == Agent::Claude
        && !asks_about_itself
        && cfg.comments(resolved.preset.as_deref()) == Some(crate::config::Comments::Callback);
    if comments {
        crate::comments::add_to_session(&mut session, &std::env::current_exe()?);
    }
    // Opt-in per preset: advice for the session's system prompt, all of it appended in one go below.
    let mut appended = Vec::new();
    if comments {
        appended.push(crate::comments::PROMPT);
    }
    if seat.agent == Agent::Claude
        && !asks_about_itself
        && cfg.test_hardening(resolved.preset.as_deref())
    {
        appended.push(crate::prompt::TEST_HARDENING);
    }
    if seat.agent == Agent::Claude
        && let Some(h) = &handoff
    {
        crate::handoff::add_to_session(
            &mut session,
            &std::env::current_exe()?,
            &h.meta.id,
            cfg.handoff.summary_timeout,
        );
    }
    // Claude Code clears the screen as it starts: the check is shown again inside the session, once.
    if seat.agent == Agent::Claude
        && !checked.is_empty()
        && let Some(id) = crate::check::keep_for_session(&checked)
    {
        crate::check::add_to_session(&mut session, &std::env::current_exe()?, id);
    }
    // Variables Claude Code reads only from the launch environment can't travel in `--settings`: export them.
    if let Some(env) = session["env"].as_object() {
        for (k, v) in env {
            if crate::catalog::launch_only(k) {
                cmd.env(k, v.as_str().map_or_else(|| v.to_string(), str::to_string));
            }
        }
    }
    if session.as_object().is_some_and(|o| !o.is_empty()) {
        cmd.arg("--settings").arg(session.to_string());
    }
    if seat.agent == Agent::Claude {
        // Same folder and config → same fingerprint; `seat ps` shows it.
        let print = crate::preset::fingerprint(&session, resolved.sources.as_deref());
        let name = resolved.preset.as_deref().unwrap_or("-");
        cmd.env("SEATWISE_PRESET", format!("{name}@{print}"));
    }
    if appended.is_empty() {
        cmd.args(args);
    } else {
        cmd.args(crate::prompt::append(args, &appended.join("\n\n"))?);
    }
    if args.is_empty()
        && let Some(h) = &handoff
        && let Some(prompt) = crate::handoff::first_prompt(h)?
    {
        cmd.arg(prompt);
    }
    // This process is the session (or, for a Codex handoff, waits for it), so its id tells whether it still runs.
    if let Some(h) = &handoff {
        crate::handoff::started(h, std::process::id())?;
    }
    // The count only: a session's arguments can be a prompt.
    if !probe_only && cfg.keeps_awake() {
        keep_awake();
    }
    crate::runlog::line(&format!(
        "exec {} with {} argument(s)",
        seat.agent.binary(),
        args.len()
    ));
    // Codex has no hooks to report an end with, so this process stays to see it.
    if let Some(h) = handoff.filter(|h| h.meta.agent == Agent::Codex) {
        let code = wait(cmd)?;
        if let Err(e) = crate::handoff::exited(&h.meta.id, code) {
            errln!(
                "seat: handoff {}: its end wasn't recorded: {e:#}",
                h.meta.id
            );
        }
        return Ok(code);
    }
    exec(cmd)
}

/// Run the agent as a child, and give back its exit code (128 + the signal for one that was killed).
fn wait(mut cmd: Command) -> Result<i32> {
    // The agent gets Ctrl-C from the shared console; we must not die first and orphan it.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1);
    }
    let status = cmd.status().context("starting the agent")?;
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status).map(|s| 128 + s);
    #[cfg(not(unix))]
    let signal = None;
    Ok(status.code().or(signal).unwrap_or(1))
}

/// A guarded seat starts only with its hooks in place: missing or outdated ones (another binary, seat name or hook
/// contract) are put back first. A strict seat whose hooks can't be put back doesn't start (fails closed).
fn ensure_hooks(cfg: &Config, seat: &Seat) -> Result<()> {
    let exe = std::env::current_exe()?;
    let before = claude::hook_state(cfg, seat, &exe);
    if before == claude::HookState::Current {
        return Ok(());
    }
    let repaired = claude::install_hooks(cfg, seat, &exe)
        .map(|_| claude::hook_state(cfg, seat, &exe) == claude::HookState::Current);
    match repaired {
        Ok(true) => {
            note_line(&format!(
                "guard hooks were {}; put back in {}",
                if before == claude::HookState::Missing {
                    "missing"
                } else {
                    "outdated"
                },
                seat.hooks_file().display()
            ));
            Ok(())
        }
        failed => {
            let why = match failed {
                Err(e) => format!("{e:#}"),
                Ok(_) => "they still don't match after installing".into(),
            };
            let refusal = guard::Refusal {
                message: format!(
                    "seat '{}' is guarded, but its hooks are {} and couldn't be put back ({why}).",
                    seat.name,
                    if before == claude::HookState::Missing {
                        "missing"
                    } else {
                        "outdated"
                    },
                ),
                resolution: Some(format!(
                    "Fix {}, then: seat install-hooks {}",
                    seat.hooks_file().display(),
                    seat.name
                )),
            };
            apply(cfg.enforcement_of(seat), Err(refusal))
        }
    }
}

/// Whether a variable from the environment seatwise was started in may reach the agent. Logins and identities
/// never do (they belong to whatever started us, not to the seat), nor the other agent's folder or a
/// `SEATWISE_FORCE` (one start only). From inside an agent session, none of that session's own wiring
/// (`CLAUDECODE`, `CLAUDE_CODE_*`, `ANTHROPIC_*`, `CODEX_*`, ...) does either: the desktop app, for one, points
/// `ANTHROPIC_BASE_URL` at itself and exports the account it is signed into. Settings you export in your own shell
/// (`CLAUDE_CODE_MAX_OUTPUT_TOKENS`, `ANTHROPIC_MODEL`, ...) pass when you start from that shell.
pub fn env_passes(name: &str, agent: Agent, inside_session: bool) -> bool {
    let upper = name.to_ascii_uppercase();
    let family = agent_family(&upper);
    if matches!(
        upper.as_str(),
        "SEATWISE_FORCE" | "SEATWISE_PRESET" | "SEATWISE_HANDOFF"
    ) {
        return false;
    }
    if upper == other_home_var(agent) {
        return false;
    }
    if family && carries_login(&upper) {
        return false;
    }
    if inside_session && family && upper != agent.home_var() {
        return false;
    }
    true
}

/// Whether an (upper-case) variable name is one of an agent's own.
fn agent_family(upper: &str) -> bool {
    const FAMILY: [&str; 5] = ["CLAUDE", "ANTHROPIC", "OPENAI", "CODEX", "CLAUDECODE"];
    FAMILY.contains(&upper.split('_').next().unwrap_or(upper))
}

/// Whether an (upper-case) variable signs a session in or names who it runs as. The catalog says so for every
/// variable Claude Code documents (`CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG` is a setting, `CLAUDE_CODE_OAUTH_TOKEN` a
/// login). One it doesn't know (Codex's, or a new one) is judged by its name, so an undocumented login stays out.
fn carries_login(upper: &str) -> bool {
    match crate::catalog::lookup(upper) {
        Some(e) if e.kind() == crate::catalog::Kind::Env => e.login,
        _ => agent_family(upper) && names_identity(upper),
    }
}

fn names_identity(upper: &str) -> bool {
    const IDENTITY: [&str; 9] = [
        "TOKEN",
        "KEY",
        "SECRET",
        "PASSWORD",
        "ACCOUNT",
        "EMAIL",
        "ORGANIZATION",
        "ORG",
        "UUID",
    ];
    upper.split('_').skip(1).any(|p| IDENTITY.contains(&p))
}

/// Whether a variable set in a seat's settings signs its sessions in: an agent's own login or identity variable,
/// custom request headers, or the cloud credentials a model provider is reached with.
pub fn is_login_var(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    carries_login(&upper)
        || matches!(
            upper.as_str(),
            "AWS_ACCESS_KEY_ID" | "AWS_SECRET_ACCESS_KEY" | "AWS_SESSION_TOKEN"
        )
}

fn other_home_var(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => Agent::Codex.home_var(),
        Agent::Codex => Agent::Claude.home_var(),
    }
}

/// A note for the user, kept in the run log too.
fn note_line(note: &str) {
    errln!("seat: {note}");
    crate::runlog::line(note);
}

/// The agent with a seat's environment: its config folder, its link handling, and no stray credentials.
/// The seat's agent with the seat's environment, for a command of its own (`auth login`, `mcp add`).
pub fn seat_command(seat: &Seat) -> Result<Command> {
    command(seat, &crate::start::Mode::Interactive)
}

/// The seat's agent with the environment of a start in `mode` (see [`crate::start`]); the caller adds the arguments.
pub fn command(seat: &Seat, mode: &crate::start::Mode) -> Result<Command> {
    if !seat.is_default_location() {
        // Codex wants the folder to exist.
        std::fs::create_dir_all(seat.config_dir())?;
    }
    let inside_session = ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CODEX_SANDBOX"]
        .iter()
        .any(|v| std::env::var_os(v).is_some());
    Ok(prepared(
        Command::new(agent_binary(seat.agent)?),
        seat,
        mode,
        &std::env::current_exe()?,
        inside_session,
    ))
}

/// `cmd` without what of the host's environment must not pass, and with the start's own.
fn prepared(
    mut cmd: Command,
    seat: &Seat,
    mode: &crate::start::Mode,
    exe: &Path,
    inside_session: bool,
) -> Command {
    for (name, _) in std::env::vars_os() {
        if let Some(name) = name.to_str()
            && !env_passes(name, seat.agent, inside_session)
        {
            cmd.env_remove(name);
        }
    }
    for (k, v) in crate::start::env(seat, mode, exe) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd
}

/// `seat login <seat>`: the agent's own login in the seat's environment (no folder checks: it may be the first run).
pub fn login(seat: &Seat) -> Result<i32> {
    std::fs::create_dir_all(seat.config_dir())?;
    let args: &[&str] = match seat.agent {
        Agent::Claude => &["auth", "login"],
        Agent::Codex => &["login"],
    };
    let status = seat_command(seat)?
        .args(args)
        .status()
        .with_context(|| format!("starting {}", seat.agent.binary()))?;
    Ok(status.code().unwrap_or(1))
}

/// Sign a seat out (`claude auth logout` / `codex logout` in the seat's environment), so the agent removes its own
/// login, including one it keeps in the system keychain.
pub fn logout(seat: &Seat) -> Result<i32> {
    let args: &[&str] = match seat.agent {
        Agent::Claude => &["auth", "logout"],
        Agent::Codex => &["logout"],
    };
    let status = seat_command(seat)?
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .with_context(|| format!("starting {}", seat.agent.binary()))?;
    Ok(status.code().unwrap_or(1))
}

fn apply(level: Enforcement, check: Result<(), guard::Refusal>) -> Result<()> {
    if let Err(m) = &check {
        crate::runlog::line(&format!("guard ({level:?}): {m}"));
    }
    match (check, level) {
        (Ok(()), _) | (Err(_), Enforcement::Off) => Ok(()),
        (Err(m), Enforcement::Warn) => {
            errln!("seat: warning: {m}");
            Ok(())
        }
        (Err(m), Enforcement::Strict) => Err(crate::error::UserError::from(m).into()),
    }
}

/// The seat a probe (`claude --version`) runs on: `default_seat`, else the first enabled Claude Code seat.
fn probe_seat(cfg: &Config) -> Option<&Seat> {
    cfg.default_seat
        .as_deref()
        .and_then(|d| cfg.seat(d))
        .filter(|s| cfg.is_enabled(s) && s.agent == Agent::Claude)
        .or_else(|| {
            cfg.seats
                .iter()
                .find(|s| cfg.is_enabled(s) && s.agent == Agent::Claude)
        })
}

/// The seat `seat run auto` starts in `dir` without asking: the folder's owner if it is enabled, else (in a folder no
/// seat owns, unless enforcement is strict) `default_seat`. `None` when it would ask on a terminal or refuse.
pub fn auto_seat<'a>(cfg: &'a Config, dir: &Path) -> Option<&'a Seat> {
    match owner_of(cfg, dir) {
        Some(Owner::Seat(s)) => cfg.seat(s).filter(|s| cfg.is_enabled(s)),
        Some(Owner::Any) => None,
        Some(Owner::Nobody) | None if cfg.enforcement == Enforcement::Strict => None,
        Some(Owner::Nobody) | None => cfg
            .default_seat
            .as_deref()
            .and_then(|d| cfg.seat(d))
            .filter(|s| cfg.is_enabled(s)),
    }
}

/// The seat for `seat run auto`: the folder's owner, else `default_seat`, else a choice on the terminal.
fn resolve_auto<'a>(cfg: &'a Config, owner: Option<Owner<'_>>, cwd: &Path) -> Result<&'a Seat> {
    let why = match owner {
        Some(Owner::Seat(s)) => {
            let seat = cfg.seat(s).expect("validated config");
            if cfg.is_enabled(seat) {
                return Ok(seat);
            }
            format!("{} belongs to seat '{s}', which is disabled", cwd.display())
        }
        Some(Owner::Any) => format!("{} is a shared start folder", cwd.display()),
        Some(Owner::Nobody) | None => {
            if cfg.enforcement == Enforcement::Strict {
                // Reuse the wording of the start check; the folder belongs to no seat anyway.
                let Some(seat) = cfg.seats.first() else {
                    bail!("no seats configured");
                };
                return Err(match guard::check_start(cfg, seat, cwd) {
                    Err(r) => crate::error::UserError::from(r).into(),
                    Ok(()) => anyhow::anyhow!("{} belongs to no seat", cwd.display()),
                });
            }
            if let Some(d) = &cfg.default_seat
                && cfg.is_enabled(cfg.seat(d).expect("validated config"))
            {
                return Ok(cfg.seat(d).expect("validated config"));
            }
            format!("{} belongs to no seat", cwd.display())
        }
    };
    if cfg.seats.is_empty() {
        bail!("no seats configured in {}", paths::config_file().display());
    }
    if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
        return pick(cfg, &why);
    }
    bail!(
        "{why}; pick a seat ({}), or set default_seat in {}",
        cfg.seat_names(),
        paths::config_file().display()
    )
}

fn pick<'a>(cfg: &'a Config, why: &str) -> Result<&'a Seat> {
    errln!("seat: {why}. Which seat?");
    let seats: Vec<&Seat> = cfg.seats.iter().filter(|s| cfg.is_enabled(s)).collect();
    if seats.is_empty() {
        bail!("every seat is disabled");
    }
    for (i, seat) in seats.iter().enumerate() {
        errln!("  {}) {}", i + 1, seat.name);
    }
    loop {
        err!("> ");
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            bail!("no seat chosen");
        }
        let answer = line.trim();
        let by_number = answer
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| seats.get(i).copied());
        if let Some(seat) = by_number.or_else(|| cfg.seat(answer).filter(|s| cfg.is_enabled(s))) {
            return Ok(seat);
        }
    }
}

/// The real `claude`, skipping ourselves and seatwise's own `claude` shim.
pub fn claude_binary() -> Result<PathBuf> {
    agent_binary(Agent::Claude)
}

/// The agent's real binary (`SEATWISE_CLAUDE` / `SEATWISE_CODEX` override), skipping ourselves and the shim folder.
pub fn agent_binary(agent: Agent) -> Result<PathBuf> {
    let override_var = match agent {
        Agent::Claude => "SEATWISE_CLAUDE",
        Agent::Codex => "SEATWISE_CODEX",
    };
    if let Some(p) = std::env::var_os(override_var) {
        return Ok(p.into());
    }
    let name = agent.binary();
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| dunce::canonicalize(p).ok());
    let shim_dir = crate::folders::key_string(&crate::shim::dir());
    let found = on_path(name).find(|p| {
        p.parent()
            .is_none_or(|d| crate::folders::key_string(d) != shim_dir)
            && dunce::canonicalize(p).ok() != me
    });
    match found {
        Some(p) => Ok(p),
        None => bail!("{name} was not found in PATH (install it, or set {override_var})"),
    }
}

/// The programs called `name` in PATH, first first.
pub fn on_path(name: &str) -> impl Iterator<Item = PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into())
            .split(';')
            .map(str::to_owned)
            .collect()
    } else {
        vec![String::new()]
    };
    let name = name.to_string();
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(move |dir| {
            exts.iter()
                .map(|ext| dir.join(format!("{name}{ext}")))
                .collect::<Vec<_>>()
        })
        .filter(|p| p.is_file())
}

#[cfg(unix)]
fn exec(mut cmd: Command) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    Err(cmd.exec()).context("starting claude")
}

/// Hold off idle sleep while the session runs, as the desktop app does for its own: `caffeinate -i -w <pid>` (macOS)
/// watches this process, which becomes the agent on exec (the same pid), and lets go when it exits. In its own process
/// group, so the Ctrl-C that interrupts the agent doesn't end it too. `SEATWISE_CAFFEINATE` stands in for it (tests).
fn keep_awake() {
    let prog = std::env::var_os("SEATWISE_CAFFEINATE")
        .map(PathBuf::from)
        .or_else(|| cfg!(target_os = "macos").then(|| PathBuf::from("/usr/bin/caffeinate")));
    let Some(prog) = prog else { return };
    let mut cmd = Command::new(prog);
    cmd.args(["-i", "-w", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    if cmd.spawn().is_err() {
        crate::runlog::line("keep_awake: caffeinate didn't start");
    }
}

#[cfg(windows)]
fn exec(cmd: Command) -> Result<i32> {
    wait(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::Mode;

    /// What a terminal start sets and what a desktop app instance is given are one list, for every kind of seat.
    #[test]
    fn the_desktop_app_and_the_terminal_get_one_environment() {
        let cfg = Config::parse(
            r#"
            [[seat]]
            name = "a"
            config_dir = "/tmp/seat-a"
            link = "copy"
            [[seat]]
            name = "plain"
            config_dir = "~/.claude"
            link = "system"
            "#,
        )
        .unwrap();
        let exe = Path::new("/bin/seat");
        for seat in &cfg.seats {
            let cmd = prepared(Command::new("claude"), seat, &Mode::Interactive, exe, false);
            let set: Vec<(String, String)> = cmd
                .get_envs()
                .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
                .filter(|(k, _)| {
                    crate::start::env(seat, &Mode::Interactive, exe)
                        .iter()
                        .any(|(n, _)| n == k)
                })
                .collect();
            let mut desktop: Vec<(String, String)> = crate::desktop::env_for(seat, exe)
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            let mut set = set;
            set.sort();
            desktop.sort();
            assert_eq!(set, desktop, "seat {}", seat.name);
            // What the terminal removes, the app is not given.
            for (k, v) in cmd.get_envs() {
                if v.is_none()
                    && let Some(k) = k.to_str()
                {
                    assert!(desktop.iter().all(|(n, _)| n != k), "{k}");
                }
            }
        }
        let plain = cfg.seat("plain").unwrap();
        assert!(plain.is_default_location());
        let cmd = prepared(
            Command::new("claude"),
            plain,
            &Mode::Interactive,
            exe,
            false,
        );
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v.is_none())
        );
        // A moved session's start differs only by the one variable.
        let a = cfg.seat("a").unwrap();
        let moved = prepared(
            Command::new("claude"),
            a,
            &Mode::ResumeMoved { id: "s".into() },
            exe,
            false,
        );
        assert!(
            moved
                .get_envs()
                .any(|(k, v)| k == crate::start::ACCOUNT_DIALOG_OFF && v == Some("1".as_ref()))
        );
    }

    #[test]
    fn environment_reaching_the_agent() {
        let pass = |n: &str, inside: bool| env_passes(n, Agent::Claude, inside);
        for n in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_ACCOUNT_UUID",
            "CLAUDE_CODE_USER_EMAIL",
            "CLAUDE_CODE_ORGANIZATION_UUID",
            "OPENAI_API_KEY",
            "CODEX_HOME",
            "SEATWISE_FORCE",
        ] {
            assert!(!pass(n, false), "{n} never passes");
        }
        for n in [
            "PATH",
            "HOME",
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
            "ANTHROPIC_MODEL",
            "SEATWISE_CONFIG",
            // Settings whose names have an identity word: the catalog knows them.
            "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
            "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
            "CLAUDE_CODE_SKIP_FAST_MODE_ORG_CHECK",
        ] {
            assert!(pass(n, false), "{n} from your own shell");
        }
        for n in [
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_SSE_PORT",
        ] {
            assert!(!pass(n, true), "{n} from inside a session");
        }
        assert!(pass("PATH", true) && pass("CLAUDE_CONFIG_DIR", true));
        assert!(
            !pass("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", true),
            "inside a session it is that session's wiring like any other"
        );
        assert!(!env_passes("CLAUDE_CONFIG_DIR", Agent::Codex, false));
        assert!(env_passes("CODEX_HOME", Agent::Codex, true));
    }

    #[test]
    fn logins_in_a_settings_env_block() {
        for n in [
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
            "ANTHROPIC_CUSTOM_HEADERS",
            "ANTHROPIC_PROFILE",
            "AWS_BEARER_TOKEN_BEDROCK",
            "AWS_SECRET_ACCESS_KEY",
            "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
            // Not documented: judged by the name.
            "CLAUDE_CODE_ACCOUNT_UUID",
            "CODEX_API_KEY",
        ] {
            assert!(is_login_var(n), "{n} is a login");
        }
        for n in [
            "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
            "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
            "OTEL_METRICS_INCLUDE_ACCOUNT_UUID",
            "ANTHROPIC_MODEL",
        ] {
            assert!(!is_login_var(n), "{n} is a setting");
        }
    }

    /// Every documented variable whose name looks like a login is marked one way or the other on purpose: a new one
    /// that looks like a login but isn't marked fails here until someone decides.
    #[test]
    fn the_catalog_decides_every_variable_that_looks_like_a_login() {
        const SETTINGS: [&str; 3] = [
            "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
            "CLAUDE_CODE_SKIP_FAST_MODE_ORG_CHECK",
            "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
        ];
        let undecided: Vec<&str> = crate::catalog::search("", Default::default())
            .into_iter()
            .filter(|e| e.kind() == crate::catalog::Kind::Env && !e.login)
            .map(|e| e.name.as_str())
            .filter(|n| agent_family(n) && names_identity(n) && !SETTINGS.contains(n))
            .collect();
        assert!(undecided.is_empty(), "login or setting? {undecided:?}");
    }
}
