//! `seat update`: the Claude software on this computer, each part through whatever put it there: the Claude Code CLI
//! (Homebrew, npm, the native installer), the desktop app (`desktop::update`), and Claude Duet, which updates itself.
//!
//! It leaves nothing behind and touches nothing else: Homebrew's general clean-up is off while it runs, and only the
//! downloads of the Claude Code cask are removed, after the new version has started. Without `yes` it only says what it
//! would do.

use crate::config::{Agent, Config, Seat};
use crate::{check, desktop, duet, folders, intent, launch, paths, ps, shim, skills};
use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A program just installed can take long to start once: macOS scans it first.
const FIRST_START: Duration = Duration::from_secs(60);
/// How long the desktop app gets to install its update, as `seat desktop --update` gives it.
const DESKTOP_WAIT: Duration = Duration::from_secs(10 * 60);
const NPM_PACKAGE: &str = "@anthropic-ai/claude-code@latest";

/// What installed a `claude`, told by where the program really lies.
#[derive(Debug, PartialEq, Eq)]
enum Installer {
    Homebrew { prefix: PathBuf, cask: String },
    Npm { prefix: PathBuf },
    Native,
    Unknown,
}

fn installer(real: &Path) -> Installer {
    let parts: Vec<&std::ffi::OsStr> = real.iter().collect();
    let up_to = |n: usize| parts[..n].iter().collect::<PathBuf>();
    for (n, part) in parts.iter().enumerate() {
        let next = |k: usize| parts.get(n + k).and_then(|p| p.to_str());
        if *part == "Caskroom"
            && let Some(cask @ ("claude-code" | "claude-code@latest")) = next(1)
        {
            return Installer::Homebrew {
                prefix: up_to(n),
                cask: cask.to_string(),
            };
        }
        // A global install (`<prefix>/lib/node_modules`), not a project's own.
        if *part == "lib"
            && next(1) == Some("node_modules")
            && next(2) == Some("@anthropic-ai")
            && next(3).is_some_and(|p| p.starts_with("claude-code"))
        {
            return Installer::Npm { prefix: up_to(n) };
        }
        if *part == "share" && next(1) == Some("claude") && next(2) == Some("versions") {
            return Installer::Native;
        }
    }
    Installer::Unknown
}

/// The `claude` programs on PATH, the one that runs first; not seatwise's own shim, and each once.
fn programs() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("SEATWISE_CLAUDE") {
        return vec![p.into()];
    }
    let shim = folders::key_string(&shim::dir());
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| dunce::canonicalize(p).ok());
    let mut seen = HashSet::new();
    launch::on_path(Agent::Claude.binary())
        .filter(|p| p.parent().is_none_or(|d| folders::key_string(d) != shim))
        .filter(|p| {
            let real = dunce::canonicalize(p).unwrap_or_else(|_| p.clone());
            Some(&real) != me.as_ref() && seen.insert(real)
        })
        .collect()
}

/// The version `program` prints, run on `seat`'s config folder so none is made for it.
fn version(program: &Path, seat: Option<&Seat>) -> Result<String> {
    let printed = check::printed_version(program, seat, FIRST_START)?
        .with_context(|| format!("`{} --version` failed", paths::contract(program)))?;
    check::version_in(&printed)
        .map(str::to_string)
        .with_context(|| format!("`{} --version` names no version", paths::contract(program)))
}

struct Brew {
    program: PathBuf,
    cask: String,
}

impl Brew {
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            // Its general clean-up covers every package; ours names the cask.
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            .env("HOMEBREW_NO_AUTOREMOVE", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .stdin(Stdio::null());
        cmd
    }

    /// Ask without changing anything: Homebrew's own index isn't refreshed either.
    fn ask(&self, args: &[&str]) -> Result<String> {
        let out = self
            .command(args)
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .output()
            .with_context(|| format!("running {}", self.program.display()))?;
        if !out.status.success() {
            bail!(
                "`brew {}` failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The newest version Homebrew's index on this computer names.
    fn known(&self) -> Result<String> {
        let info: serde_json::Value =
            serde_json::from_str(&self.ask(&["info", "--cask", "--json=v2", &self.cask])?)
                .context("reading `brew info`")?;
        info.pointer("/casks/0/version")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .context("`brew info` names no version")
    }

    /// The cask's downloads that a clean-up would remove, as Homebrew says it.
    fn leftovers(&self) -> Result<Vec<String>> {
        Ok(self
            .ask(&["cleanup", "--dry-run", "--prune=all", &self.cask])?
            .lines()
            .filter_map(|l| l.strip_prefix("Would remove: "))
            .map(str::to_string)
            .collect())
    }
}

fn run(cmd: &mut Command) -> Result<()> {
    let what = format!(
        "{} {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let status = cmd.status().with_context(|| format!("running `{what}`"))?;
    if !status.success() {
        bail!("`{what}` failed ({status})");
    }
    Ok(())
}

/// A folder that is gone again when this goes out of scope.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch> {
        let dir = std::env::temp_dir().join(format!("seatwise-npm-{}", std::process::id()));
        // Not `create_dir_all`: a folder someone else put there isn't ours to use or remove.
        std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn brew_leftovers(brew: &Brew, yes: bool, say: &mut dyn FnMut(String)) -> Result<()> {
    let left = brew.leftovers()?;
    if left.is_empty() {
        return Ok(());
    }
    if yes {
        run(brew
            .command(&["cleanup", "--prune=all", &brew.cask])
            .stdout(Stdio::null()))?;
    }
    for l in left {
        say(format!(
            "  {} {l}",
            if yes { "removed" } else { "would remove" }
        ));
    }
    Ok(())
}

/// One `claude` program: its plan, or its update.
fn cli(program: &Path, seat: Option<&Seat>, yes: bool, say: &mut dyn FnMut(String)) -> Result<()> {
    let real = dunce::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    // One that doesn't start may be what the update repairs.
    let before = version(program, seat).ok();
    let shown = before.as_deref().unwrap_or("(version unknown)");
    let at = paths::contract(program);
    let (from, mut command, brew, _scratch) = match installer(&real) {
        Installer::Homebrew { prefix, cask } => {
            let brew = Brew {
                program: prefix.join("bin/brew"),
                cask,
            };
            say(format!(
                "Claude Code {shown} ({at}), from Homebrew's {}",
                brew.cask
            ));
            if !yes {
                let known = brew.known()?;
                say(if Some(&known) == before.as_ref() {
                    "  up to date, as far as Homebrew's index on this computer goes".to_string()
                } else {
                    format!(
                        "  would update to {known}, or newer once Homebrew has refreshed its index"
                    )
                });
                return brew_leftovers(&brew, false, say);
            }
            let cmd = brew.command(&["upgrade", "--cask", &brew.cask]);
            ("Homebrew", cmd, Some(brew), None)
        }
        Installer::Npm { prefix } => {
            say(format!("Claude Code {shown} ({at}), from npm"));
            if !yes {
                say(format!(
                    "  would install {NPM_PACKAGE} there, without leaving npm's download cache"
                ));
                return Ok(());
            }
            let scratch = Scratch::new()?;
            let own = prefix.join("bin/npm");
            let mut cmd = Command::new(if own.is_file() { own } else { "npm".into() });
            cmd.args(["install", "--global", "--no-fund", "--no-audit", "--prefix"])
                .arg(&prefix)
                .arg("--cache")
                .arg(&scratch.0)
                .arg(NPM_PACKAGE);
            ("npm", cmd, None, Some(scratch))
        }
        Installer::Native => {
            say(format!(
                "Claude Code {shown} ({at}), from Anthropic's installer"
            ));
            // It reads the release channel from a config folder, and makes ~/.claude when it is given none.
            let Some(seat) = seat else {
                say(
                    "  left alone: no Claude Code seat whose settings its update could follow"
                        .into(),
                );
                return Ok(());
            };
            if !yes {
                say(format!(
                    "  would run `claude update` with the settings of seat '{}'; the installer removes old versions itself",
                    seat.name
                ));
                return Ok(());
            }
            let mut cmd = Command::new(program);
            cmd.arg("update")
                .env(seat.agent.home_var(), seat.config_dir());
            ("`claude update`", cmd, None, None)
        }
        Installer::Unknown => {
            say(format!("Claude Code {shown} ({at})"));
            say("  left alone: update it the way it was installed (WinGet, apt, dnf, apk or by hand)".into());
            return Ok(());
        }
    };
    run(command.stdin(Stdio::null()))
        .with_context(|| format!("{from} didn't update Claude Code"))?;
    let now = version(program, seat)
        .context("the updated Claude Code didn't start, so nothing was cleaned up")?;
    say(match before {
        Some(b) if b == now => format!("  up to date ({now})"),
        Some(b) => format!("  updated from {b} to {now}"),
        None => format!("  now {now}"),
    });
    match brew {
        Some(brew) => brew_leftovers(&brew, true, say),
        None => Ok(()),
    }
}

/// The seat whose config folder the CLI is run on: the default one, else the first Claude Code seat that is on.
fn cli_seat(cfg: &Config) -> Option<&Seat> {
    let fits = |s: &&Seat| s.agent == Agent::Claude && cfg.is_enabled(s);
    cfg.default_seat
        .as_deref()
        .and_then(|d| cfg.seat(d))
        .filter(fits)
        .or_else(|| cfg.seats.iter().find(fits))
}

fn desktop_app(cfg: &Config, exe: &Path, yes: bool, say: &mut dyn FnMut(String)) -> Result<()> {
    let Some(app) = cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude)
        .map(desktop::app)
        .find(|a| a.is_dir())
    else {
        return Ok(());
    };
    say(format!(
        "Claude desktop app {}",
        desktop::bundle_version(&app).unwrap_or_else(|| "(version unknown)".into())
    ));
    if yes {
        // In a panel of the app, quitting the windows would end this command halfway.
        let running = desktop::running(cfg)?;
        let inside = match desktop::ancestors() {
            Some(a) => running.iter().any(|i| a.contains(&i.pid)),
            None => !running.is_empty(),
        };
        if inside {
            say("  left alone: this runs inside the app, which the update quits. Run `seat desktop --update --yes` in a terminal of its own".into());
            return Ok(());
        }
    }
    desktop::update(
        cfg,
        &mut desktop::Local { cfg, exe },
        yes,
        false,
        DESKTOP_WAIT,
        &mut |line| {
            // Said once, for everything, at the end.
            if line != "nothing done; `seat desktop --update --yes` does it" {
                say(format!("  {line}"));
            }
        },
    )
}

fn claude_duet(say: &mut dyn FnMut(String)) {
    let Some(app) = duet::app() else { return };
    say(format!(
        "Claude Duet {}",
        desktop::bundle_version(&app).unwrap_or_else(|| "(version unknown)".into())
    ));
    say("  updates itself, usually when it quits; seatwise leaves it and its data alone".into());
    match duet::open(&app) {
        Ok(true) => {
            say("  it is open: quit it (Cmd-Q) to let it install a downloaded update".into())
        }
        Ok(false) => {}
        Err(e) => say(format!("  whether it is open is unknown: {e:#}")),
    }
}

/// The seats and the projects with a preset, in line with the config; seatwise's skills where they are outdated.
fn seats(cfg: &Config, exe: &Path, say: &mut dyn FnMut(String)) -> Vec<String> {
    let mut settled = intent::settle(cfg, exe);
    for seat in cfg.seats.iter().filter(|s| cfg.is_enabled(s)) {
        let state = skills::state(seat, exe);
        if !skills::installed(seat, exe, &state) || state.current() {
            continue;
        }
        match skills::install(cfg, seat, exe) {
            Ok(_) => settled
                .notes
                .push(format!("seat '{}': skills updated", seat.name)),
            Err(e) => settled
                .failed
                .push(format!("seat '{}': skills not updated: {e:#}", seat.name)),
        }
    }
    say("Seats and projects".into());
    if settled.notes.is_empty() && settled.failed.is_empty() {
        say("  in line with the config".into());
    }
    for n in settled.notes {
        say(format!("  {n}"));
    }
    settled.failed
}

/// Update everything, or say what that would do. One part that fails doesn't stop the next; returns what failed. The
/// desktop app comes last: its update quits windows, and all else is done by then.
pub fn update(cfg: &Config, exe: &Path, yes: bool, say: &mut dyn FnMut(String)) -> Vec<String> {
    let mut failed = Vec::new();
    let programs = programs();
    if programs.is_empty() {
        say("Claude Code: no `claude` found in PATH".into());
    }
    for p in &programs {
        if let Err(e) = cli(p, cli_seat(cfg), yes, say) {
            failed.push(format!("{}: {e:#}", paths::contract(p)));
        }
    }
    if programs.len() > 1 {
        say(format!(
            "{} installs of Claude Code; {} is the one that runs",
            programs.len(),
            paths::contract(&programs[0])
        ));
    }
    match ps::sessions(cfg) {
        Ok(s) if !s.is_empty() => say(format!(
            "{} Claude Code session(s) running; they keep the version they started with until they are restarted",
            s.len()
        )),
        Ok(_) => {}
        Err(e) => say(format!("which Claude Code sessions run is unknown: {e:#}")),
    }
    claude_duet(say);
    if yes {
        failed.extend(seats(cfg, exe, say));
    } else {
        say(
            "Seats and projects\n  would refresh outdated hooks, skills and applied presets".into(),
        );
    }
    if let Err(e) = desktop_app(cfg, exe, yes, say) {
        failed.push(format!("the desktop app: {e:#}"));
    }
    if !yes {
        say("nothing done; `seat update --yes` does it".into());
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installer_is_told_by_where_the_program_lies() {
        let brew = |prefix: &str, cask: &str| Installer::Homebrew {
            prefix: prefix.into(),
            cask: cask.into(),
        };
        for (path, want) in [
            (
                "/opt/homebrew/Caskroom/claude-code@latest/2.1.358/claude",
                brew("/opt/homebrew", "claude-code@latest"),
            ),
            (
                "/usr/local/Caskroom/claude-code/2.1.345/claude",
                brew("/usr/local", "claude-code"),
            ),
            (
                "/opt/homebrew/Caskroom/claude-code-fork/1/claude",
                Installer::Unknown,
            ),
            (
                "/usr/local/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                Installer::Npm {
                    prefix: "/usr/local".into(),
                },
            ),
            // A project's own copy is the project's.
            (
                "/p/node_modules/@anthropic-ai/claude-code/cli.js",
                Installer::Unknown,
            ),
            (
                "/home/u/.local/share/claude/versions/2.1.358",
                Installer::Native,
            ),
            ("/usr/bin/claude", Installer::Unknown),
        ] {
            assert_eq!(installer(Path::new(path)), want, "{path}");
        }
    }
}
