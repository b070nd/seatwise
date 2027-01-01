//! `seat run <seat|auto> [agent args...]`: start Claude Code (or Codex) on the right seat, or refuse.

use crate::config::{Agent, Config, Enforcement, Owner, Seat};
use crate::folders::{normalize, owner_of};
use crate::{err, errln};
use crate::{guard, paths};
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

const FORCE_IGNORED: &str = "SEATWISE_FORCE is ignored here: it counts only when you type it in a terminal, not inside a session";

/// Who starts where: the same for a start and for `--dry-run`.
struct Chosen<'a> {
    seat: &'a Seat,
    cwd: PathBuf,
    owner: Option<Owner<'a>>,
    /// `claude --version` or `--help`: no session.
    asks_about_itself: bool,
}

/// Whether a command that changes what the agent keeps did it: what `done` sees counts, not how the command ended. It
/// can end well without the change, and fail after it.
pub fn confirm(
    ran: Result<()>,
    done: impl FnOnce() -> Result<bool>,
    not_done: impl FnOnce() -> String,
) -> Result<()> {
    match (ran, done()) {
        (_, Ok(true)) => Ok(()),
        (Err(e), _) | (Ok(()), Err(e)) => Err(e),
        (Ok(()), Ok(false)) => bail!(not_done()),
    }
}

/// Whether the agent is only asked about itself. `claude --version` and `--help` start no session: tools run them from
/// their own folders (a model list, an update check).
fn about_itself(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("--version" | "-v" | "--help" | "-h")
    )
}

/// Claude Code without a seat, for such a question in a folder that belongs to none: answering it takes no seat's
/// folder, login or secrets.
fn without_seat(cfg: &Config, seat_arg: &str, args: &[String]) -> Result<Option<Command>> {
    if seat_arg != "auto" || !about_itself(args) {
        return Ok(None);
    }
    let cwd = normalize(&std::env::current_dir()?, &paths::home());
    if matches!(owner_of(cfg, &cwd), Some(Owner::Seat(_))) {
        return Ok(None);
    }
    let mut cmd = Command::new(agent_binary(Agent::Claude)?);
    for (name, _) in std::env::vars_os() {
        if let Some(name) = name.to_str()
            && !env_passes(name, Agent::Claude, inside_session())
        {
            cmd.env_remove(name);
        }
    }
    // Asked from a session, these name that session's seat.
    for name in ["SEATWISE_SEAT", Agent::Claude.home_var()] {
        cmd.env_remove(name);
    }
    cmd.args(args);
    Ok(Some(cmd))
}

fn inside_session() -> bool {
    ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CODEX_SANDBOX"]
        .iter()
        .any(|v| std::env::var_os(v).is_some())
}

fn choose<'a>(
    cfg: &'a Config,
    seat_arg: &str,
    opts: &RunOptions,
    args: &[String],
) -> Result<Chosen<'a>> {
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
    let asks_about_itself = about_itself(args);
    let seat = if seat_arg == "auto" {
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
    Ok(Chosen {
        seat,
        cwd,
        owner,
        asks_about_itself,
    })
}

/// The level a wrong account is held against: always worth a warning (the same email in two orgs makes /login land on the
/// wrong one easily).
fn account_level(level: Enforcement) -> Enforcement {
    if level == Enforcement::Strict {
        level
    } else {
        Enforcement::Warn
    }
}

pub fn run(cfg: &Config, seat_arg: &str, opts: &RunOptions, args: &[String]) -> Result<i32> {
    if let Some(cmd) = without_seat(cfg, seat_arg, args)? {
        crate::runlog::line("claude asked about itself, without a seat");
        return wait(cmd);
    }
    let Chosen {
        seat,
        cwd,
        owner,
        asks_about_itself,
    } = choose(cfg, seat_arg, opts, args)?;
    let args = &[crate::start::args(seat.agent, &opts.mode), args.to_vec()].concat();

    crate::runlog::line(&format!(
        "run seat={} dir={} enforcement={:?} forced={}",
        seat.name,
        cwd.display(),
        cfg.enforcement_of(seat),
        guard::forced(),
    ));
    if guard::force_ignored() {
        note_line(FORCE_IGNORED);
    }
    if !guard::forced() {
        let level = cfg.enforcement_of(seat);
        if level != Enforcement::Off {
            apply(level, guard::check_start(cfg, seat, &cwd))?;
        }
        // Only the state file counts here: an exported CLAUDE_CODE_ORGANIZATION_UUID belongs to whatever started us.
        apply(account_level(level), guard::check_account(seat, None))?;
    }
    // After the drift report, so a settings.json changed from outside is still reported. The same steps as a config
    // change and the desktop app; here a guarded seat without its hooks or a seat without its sandbox stops.
    let start = crate::intent::Occasion::Start;
    crate::intent::prepare_start(cfg, seat, &std::env::current_exe()?, start, &mut |n| {
        note_line(&n)
    })?;

    crate::sentinel::on_start(cfg, seat, &cwd);
    let checked = crate::check::on_start(cfg, seat, &cwd, &opts.with);
    if cfg.headroom.hint
        && let Some(hint) = crate::headroom::for_folder(cfg, seat, &cwd, &mut |s| {
            crate::headroom::reading(s, crate::headroom::Source::Ask)
        })
    {
        note_line(&hint);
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
    let mut in_session = resolved.apply == crate::config::Apply::Session;
    if let Some(change) = crate::preset::settle_project(cfg, seat, &cwd, &resolved)? {
        errln!("seat: {}", change.note(resolved.preset.as_deref()));
        in_session |= matches!(change, crate::preset::Change::Taken { .. });
    }
    if let Some(sources) = &resolved.sources {
        cmd.arg("--setting-sources").arg(sources.join(","));
    }
    let mut session = session_settings(cfg, seat, owner, &resolved, in_session, &opts.with)?;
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
    if cfg.keeps_awake() {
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

/// The settings of this session alone (`--settings`), before what seatwise's own hooks add. `in_session`: the folder's
/// preset goes with it, not into the project.
fn session_settings(
    cfg: &Config,
    seat: &Seat,
    owner: Option<Owner<'_>>,
    resolved: &crate::preset::Resolved,
    in_session: bool,
    with: &[String],
) -> Result<serde_json::Value> {
    let mut session = json!({});
    if resolved.preset.is_some() && in_session {
        session = resolved.settings.clone();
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
    for name in with {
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
    Ok(session)
}

/// What a start would do, for `seat run --dry-run`.
pub struct StartPlan {
    pub lines: Vec<String>,
    /// Why it would not start.
    pub refused: Option<anyhow::Error>,
}

/// Look at everything a start looks at, and write nothing. A step that fails only while it writes isn't foreseen.
pub fn plan(cfg: &Config, seat_arg: &str, opts: &RunOptions, args: &[String]) -> Result<StartPlan> {
    if let Some(cmd) = without_seat(cfg, seat_arg, args)? {
        let line: Vec<String> = std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(|a| crate::quote::typed(&a.to_string_lossy()))
            .collect();
        return Ok(StartPlan {
            lines: vec![
                format!("{:<9} none: the program is only asked about itself", "seat"),
                format!("{:<9} {}", "runs", line.join(" ")),
                format!("{:<9} nothing was started or changed", ""),
            ],
            refused: None,
        });
    }
    let c = choose(cfg, seat_arg, opts, args)?;
    let mut out = StartPlan {
        lines: Vec::new(),
        refused: None,
    };
    // The first thing in the way is what a start would stop at.
    if let Err(e) = look(cfg, &c, opts, args, &mut out) {
        out.refused.get_or_insert(e);
    }
    out.lines
        .push(format!("{:<9} nothing was started or changed", ""));
    Ok(out)
}

fn look(
    cfg: &Config,
    c: &Chosen<'_>,
    opts: &RunOptions,
    args: &[String],
    out: &mut StartPlan,
) -> Result<()> {
    use crate::claude::HookState;
    let (seat, cwd) = (c.seat, &c.cwd);
    let level = cfg.enforcement_of(seat);
    let StartPlan { lines, refused } = out;
    let mut say = |what: &str, text: String| lines.push(format!("{what:<9} {text}"));
    let mut refuse = |e: anyhow::Error| {
        refused.get_or_insert(e);
    };

    let why = match c.owner {
        Some(Owner::Seat(s)) => format!("the folder belongs to seat '{s}'"),
        Some(Owner::Any) => "a shared start folder".into(),
        Some(Owner::Nobody) => "the folder is closed to every seat".into(),
        None => "the folder belongs to no seat".into(),
    };
    say(
        "seat",
        format!("seat '{}' ({})", seat.name, seat.agent.as_str()),
    );
    say("folder", format!("{} ({why})", paths::contract(cwd)));
    say(
        "config",
        match crate::start::home(seat) {
            (var, Some(dir)) if seat.config_dir().is_dir() => format!("{var}={dir}"),
            (var, Some(dir)) => format!("{var}={dir} (not there: the start makes it)"),
            (_, None) => format!(
                "{} (the agent's default)",
                paths::contract(&seat.config_dir())
            ),
        },
    );
    say("guard", level.as_str().into());
    if guard::force_ignored() {
        say("", FORCE_IGNORED.into());
    }
    if guard::forced() {
        say(
            "",
            "SEATWISE_FORCE: the folder and the account aren't checked".into(),
        );
    } else {
        let start = if level == Enforcement::Off {
            Ok(())
        } else {
            guard::check_start(cfg, seat, cwd)
        };
        for (level, check) in [
            (level, start),
            (account_level(level), guard::check_account(seat, None)),
        ] {
            match check {
                Ok(()) => {}
                Err(m) if level == Enforcement::Strict => {
                    say("", format!("refused: {m}"));
                    refuse(crate::error::UserError::from(m).into());
                }
                Err(m) => say("", format!("warning: {m}")),
            }
        }
    }
    let state = crate::claude::hook_state(cfg, seat, &std::env::current_exe()?);
    let file = paths::contract(&seat.hooks_file());
    match (state, level) {
        (HookState::Current, Enforcement::Warn | Enforcement::Strict) => {
            say("hooks", "in place".into());
        }
        (HookState::Missing, Enforcement::Off) => say("hooks", "none".into()),
        (HookState::Missing, _) => {
            say("hooks", format!("missing: the start puts them into {file}"));
        }
        (HookState::Stale, Enforcement::Warn | Enforcement::Strict) => {
            say(
                "hooks",
                format!("out of date: the start renews them in {file}"),
            );
        }
        (HookState::Unknown(e), level) => {
            say("hooks", format!("can't be read: {e}"));
            if level == Enforcement::Strict {
                refuse(anyhow::anyhow!(
                    "seat '{}' is guarded, but its hooks can't be read or put back ({e})",
                    seat.name
                ));
            }
        }
        (_, Enforcement::Off) => {
            say(
                "hooks",
                format!("left over: the start takes them out of {file}"),
            );
        }
    }
    let others = crate::wiring::of_others(seat)?;
    if !others.is_empty() {
        refuse(anyhow::anyhow!(
            "seat '{}': its MCP server(s) {} work for another seat, or with another seatwise config or data folder",
            seat.name,
            others.join(", ")
        ));
    }
    if crate::compact::of(cfg, seat).is_some()
        && let Err(e) = crate::settings::read(&crate::settings::file(seat))
    {
        refuse(e.context(format!("seat '{}': compaction window not set", seat.name)));
    }
    {
        use crate::sandbox::State;
        let label = crate::sandbox::label(cfg, seat);
        match crate::sandbox::state(cfg, seat) {
            State::Current if crate::sandbox::of(cfg, seat).is_none() => {}
            State::Current => say("sandbox", label),
            State::Differs(_) => say(
                "sandbox",
                format!("{label} (the start writes it to the seat's settings)"),
            ),
            State::Leftover => say(
                "sandbox",
                "none any more: the start takes it back out of the seat's settings".into(),
            ),
            State::Unknown(why) => {
                say("sandbox", format!("can't be told: {why}"));
                refuse(anyhow::anyhow!(
                    "seat '{}': sandbox not set, so not started: {why}",
                    seat.name
                ));
            }
        }
    }
    let resolved = crate::preset::resolve(cfg, seat, cwd);
    let mut in_session = resolved.apply == crate::config::Apply::Session;
    if seat.agent == Agent::Claude {
        say(
            "preset",
            match (&resolved.preset, &resolved.note) {
                (Some(p), _) => format!("{p} (apply: {})", resolved.apply.as_str()),
                (None, Some(n)) => format!("none ({n})"),
                (None, None) => "none".into(),
            },
        );
        let (note, taken) = crate::preset::would_settle(seat, cwd, &resolved)?;
        in_session |= taken;
        if let Some(note) = note {
            say("", note);
        }
    }
    let names = crate::vault::session_names(cfg, &seat.name)?;
    if !names.is_empty() {
        say(
            "vault",
            format!(
                "{} in its environment, where a value is set (not looked up here)",
                names.join(", ")
            ),
        );
    }
    let session = session_settings(cfg, seat, c.owner, &resolved, in_session, &opts.with)?;
    let mut line = vec![agent_binary(seat.agent)?.display().to_string()];
    if let Some(sources) = &resolved.sources {
        line.extend(["--setting-sources".into(), sources.join(",")]);
    }
    if session.as_object().is_some_and(|o| !o.is_empty()) {
        line.extend(["--settings".into(), session.to_string()]);
    }
    line.extend(crate::start::args(seat.agent, &opts.mode));
    line.extend(args.iter().cloned());
    let line: Vec<String> = line.iter().map(|a| crate::quote::typed(a)).collect();
    say("runs", line.join(" "));
    say(
        "",
        "seatwise can add hooks and advice of its own to that (operation log, comments, start check)".into(),
    );
    Ok(())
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
    program_command(&agent_binary(seat.agent)?, seat, mode)
}

/// [`command`] for one given `program` of the seat's agent, when there are several.
pub fn program_command(program: &Path, seat: &Seat, mode: &crate::start::Mode) -> Result<Command> {
    if !seat.is_default_location() {
        // Codex wants the folder to exist.
        std::fs::create_dir_all(seat.config_dir())?;
    }
    Ok(prepared(
        Command::new(program),
        seat,
        mode,
        &std::env::current_exe()?,
        inside_session(),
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
/// Its own exit codes mean other things than seatwise's: one that isn't 0 is 1.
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
    Ok(i32::from(!status.success()))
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

/// The seat `seat run auto` starts in `dir` without asking: the folder's owner if it is enabled, else (in a folder no
/// seat owns, unless enforcement is strict) `default_seat`. `None` when it would ask on a terminal or refuse.
pub fn auto_seat<'a>(cfg: &'a Config, dir: &Path) -> Option<&'a Seat> {
    match owner_of(cfg, dir) {
        Some(Owner::Seat(s)) => cfg.seat(s).filter(|s| cfg.is_enabled(s)),
        Some(Owner::Any | Owner::Nobody) => None,
        None if cfg.enforcement == Enforcement::Strict => None,
        None => cfg
            .default_seat
            .as_deref()
            .and_then(|d| cfg.seat(d))
            .filter(|s| cfg.is_enabled(s)),
    }
}

/// The seat for `seat run auto`: the folder's owner, else `default_seat`, else a choice on the terminal. A closed folder
/// has none, at any enforcement: that nobody turned the guard on doesn't open it.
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
        Some(Owner::Nobody) => {
            return Err(crate::error::UserError::from(guard::closed(cwd)).into());
        }
        None => {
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
    if let Some(p) = std::env::var_os(override_var).map(PathBuf::from) {
        // A bare name is looked up in PATH, as the system does.
        let bare = p.components().count() == 1;
        let found = match p.to_str() {
            Some(name) if bare => on_path(name).next().is_some(),
            _ => runs(&p),
        };
        if !found {
            let why = match (bare, p.is_file()) {
                (true, _) => "which isn't there: no program in PATH has that name",
                (_, true) => "which isn't a program that can be run",
                _ => "which isn't there",
            };
            bail!("{override_var} names {}, {why}", p.display());
        }
        return Ok(p);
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

/// Whether the system would run the file at `path`.
fn runs(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && may_run(path, &m))
}

#[cfg(unix)]
fn may_run(path: &Path, file: &std::fs::Metadata) -> bool {
    match std::os::unix::fs::PermissionsExt::mode(&file.permissions()) & 0o111 {
        0 => false,
        0o111 => true,
        // Some may and some may not. Whether we do depends on user, group and access lists: the system knows.
        _ => Command::new("/bin/sh")
            .args(["-c", "test -x \"$1\"", "sh"])
            .arg(path)
            .status()
            .is_ok_and(|s| s.success()),
    }
}

/// Windows goes by the name.
#[cfg(not(unix))]
fn may_run(path: &Path, _: &std::fs::Metadata) -> bool {
    path.to_str().is_some_and(has_program_ending)
}

/// What Windows can start by itself. PATHEXT can name more (`.JS`, `.PY`), which another program would have to run.
const PROGRAM_ENDINGS: [&str; 4] = [".exe", ".cmd", ".bat", ".com"];

fn has_program_ending(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    PROGRAM_ENDINGS.iter().any(|e| name.ends_with(e))
}

/// The file names a program called `name` can have on Windows, in the order of `pathext`.
fn windows_names(name: &str, pathext: &str) -> Vec<String> {
    if has_program_ending(name) {
        return vec![name.into()];
    }
    pathext
        .split(';')
        .filter(|ext| has_program_ending(ext))
        .map(|ext| format!("{name}{ext}"))
        .collect()
}

/// The programs called `name` in PATH, first first.
pub fn on_path(name: &str) -> impl Iterator<Item = PathBuf> {
    let names = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        windows_names(name, &pathext)
    } else {
        vec![name.to_string()]
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(move |dir| names.iter().map(|n| dir.join(n)).collect::<Vec<_>>())
        .filter(|p| runs(p))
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

    #[test]
    fn windows_finds_a_program_by_the_endings_it_can_start() {
        let found = |name| windows_names(name, ".JS;.EXE;.cmd;.PY");
        assert_eq!(found("claude"), ["claude.EXE", "claude.cmd"]);
        assert_eq!(found("claude.exe"), ["claude.exe"]);
        assert_eq!(found("claude-2.1"), ["claude-2.1.EXE", "claude-2.1.cmd"]);
    }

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
