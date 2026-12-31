//! `seat update`: Claude Code on this computer, through whatever put it there (Homebrew, npm, the native installer).
//! The desktop app has `seat desktop --update`, which starts seats and so brings them in line; Claude Duet updates
//! itself. Both are only named, and seats and projects only looked at: an update must not rewrite what nobody asked
//! it to.
//!
//! A program is only run once it is known who installed it. Whatever could leave Claude Code broken or move it where a
//! seat doesn't want it is left alone, with the reason. What an installer leaves behind is its own to clean up, by the
//! user's settings for it. Without `yes` it only says what it would do.

use crate::config::{Agent, Config, Enforcement, Seat};
use crate::{check, claude, desktop, duet, folders, launch, paths, ps, settings, shim, skills};
use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A program just installed can take long to start once: macOS scans it first.
const FIRST_START: Duration = Duration::from_secs(60);
const NPM_PACKAGE: &str = "@anthropic-ai/claude-code";
const NPM_HELP: &str = "https://code.claude.com/docs/en/troubleshoot-install";

type Say<'a> = &'a mut dyn FnMut(String);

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
        // A global install (`<prefix>/lib/node_modules`); whether npm agrees is asked before anything is done.
        if *part == "lib"
            && next(1) == Some("node_modules")
            && next(2) == Some("@anthropic-ai")
            && next(3) == Some("claude-code")
        {
            return Installer::Npm { prefix: up_to(n) };
        }
        // `versions/<version>` is the program itself; any other name there isn't the installer's.
        if *part == "share"
            && next(1) == Some("claude")
            && next(2) == Some("versions")
            && parts.len() == n + 4
            && next(3).is_some_and(|v| check::version_in(v) == Some(v))
        {
            return Installer::Native;
        }
    }
    Installer::Unknown
}

#[cfg(unix)]
fn can_run(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn can_run(_: &Path) -> bool {
    true
}

/// The `claude` programs on PATH, the one that runs first; not seatwise's own shim, and each once.
fn programs() -> Vec<PathBuf> {
    let shim = folders::key_string(&shim::dir());
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| dunce::canonicalize(p).ok());
    let mut seen = HashSet::new();
    launch::on_path(Agent::Claude.binary())
        .filter(|p| can_run(p))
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

fn shown(cmd: &Command) -> String {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What `cmd` prints; it failing is an error.
fn answer(cmd: &mut Command) -> Result<String> {
    let what = shown(cmd);
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("running `{what}`"))?;
    if !out.status.success() {
        bail!(
            "`{what}` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Run an installer. What it prints goes straight to a terminal, and through seatwise's redactor anywhere else.
fn run(cmd: &mut Command, say: Say) -> Result<()> {
    let what = shown(cmd);
    cmd.stdin(Stdio::null());
    let status = if crate::output::redacting() {
        let out = cmd.output().with_context(|| format!("running `{what}`"))?;
        for text in [&out.stdout, &out.stderr] {
            for line in String::from_utf8_lossy(text).lines() {
                say(format!("    {line}"));
            }
        }
        out.status
    } else {
        cmd.status().with_context(|| format!("running `{what}`"))?
    };
    if !status.success() {
        bail!("`{what}` failed ({status})");
    }
    Ok(())
}

struct Brew {
    program: PathBuf,
    cask: String,
}

impl Brew {
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(args).env("HOMEBREW_NO_ENV_HINTS", "1");
        cmd
    }

    /// Ask without changing anything: Homebrew's own index isn't refreshed either.
    fn ask(&self, args: &[&str]) -> Result<String> {
        answer(self.command(args).env("HOMEBREW_NO_AUTO_UPDATE", "1"))
    }

    /// The newest version Homebrew's index on this computer names, and whether the user pinned the cask.
    fn known(&self) -> Result<(String, bool)> {
        let info: serde_json::Value =
            serde_json::from_str(&self.ask(&["info", "--cask", "--json=v2", &self.cask])?)
                .context("reading `brew info`")?;
        let cask = info
            .pointer("/casks/0")
            .context("`brew info` names no cask")?;
        let version = cask["version"]
            .as_str()
            .context("`brew info` names no version")?;
        Ok((version.to_string(), cask["pinned"] == true))
    }
}

/// A folder of this process's own that is gone again when this goes out of scope.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("seatwise-npm-{}-{now}", std::process::id()));
        let make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let make = {
            use std::os::unix::fs::DirBuilderExt;
            let mut make = make;
            make.mode(0o700);
            make
        };
        // Fails for a folder that is there already: it isn't ours to use or remove.
        make.create(&dir)
            .with_context(|| format!("making {}", dir.display()))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            crate::errln!("seat: left behind: {} ({e})", self.0.display());
        }
    }
}

struct Npm {
    prefix: PathBuf,
    /// npm's download cache and its logs, which it writes for questions too.
    cache: Scratch,
}

impl Npm {
    fn command(&self, args: &[&str]) -> Command {
        let bin = self.prefix.join("bin");
        let own = bin.join("npm");
        let mut cmd = Command::new(if own.is_file() { own } else { "npm".into() });
        // npm starts the `node` on PATH, so its own comes first.
        cmd.args(args).current_dir(&self.prefix);
        cmd.arg("--cache").arg(&self.cache.0);
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))
        {
            cmd.env("PATH", path);
        }
        cmd
    }

    fn ask(&self, args: &[&str]) -> Result<String> {
        answer(&mut self.command(args))
    }

    /// A setting as it holds for a global install into the prefix: a project's .npmrc there has no say in that.
    fn config(&self, key: &str) -> Result<String> {
        let prefix = format!("--prefix={}", self.prefix.display());
        self.ask(&["config", "get", key, "--global", &prefix])
    }

    /// Why an install would go elsewhere or leave a `claude` that doesn't start; `None` when nothing speaks against it.
    fn refusal(&self) -> Result<Option<String>> {
        let global = PathBuf::from(self.ask(&["prefix", "--global"])?);
        let real = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if real(&global) != real(&self.prefix) {
            return Ok(Some(format!(
                "npm's global folder is {}, so this one belongs to another npm or a project",
                paths::contract(&global)
            )));
        }
        // Claude Code's install script puts the program in place; without it npm replaces a working one by a stub.
        if self.config("ignore-scripts")? == "true" {
            return Ok(Some(format!(
                "npm's ignore-scripts is on, and Claude Code doesn't start without its install script ({NPM_HELP})"
            )));
        }
        // The program itself comes as an optional package for the platform, with nothing in its place.
        let left_out = self.config("omit")?;
        if left_out
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|w| w == "optional")
            || self.config("optional")? == "false"
        {
            return Ok(Some(format!(
                "npm leaves optional packages out here (omit or optional in your npm config), and Claude Code's program \
                 is one ({NPM_HELP})"
            )));
        }
        let version = self.ask(&["--version"])?;
        let mut numbers = version.split('.').map(|n| n.parse::<u32>().ok());
        let (Some(Some(major)), Some(Some(minor))) = (numbers.next(), numbers.next()) else {
            bail!("npm names no version: {version}");
        };
        if major < 12 {
            return Ok(None);
        }
        if (major, minor) == (12, 0) {
            return Ok(Some(format!(
                "npm {version} skips the install script Claude Code needs: update npm to 12.1 or later first ({NPM_HELP})"
            )));
        }
        let allowed = self.config("allow-scripts")?;
        if allowed
            .split(|c: char| c == ',' || c == '"' || c.is_whitespace())
            .any(|p| p == NPM_PACKAGE)
        {
            return Ok(None);
        }
        Ok(Some(format!(
            "npm {version} skips the install script Claude Code needs unless your npm config's allow-scripts names \
             {NPM_PACKAGE} ({NPM_HELP}, \"Fix an npm 12 install\")"
        )))
    }
}

/// The seats an update of the shared CLI is for.
fn cli_seats(cfg: &Config) -> impl Iterator<Item = &Seat> {
    cfg.seats
        .iter()
        .filter(|s| s.agent == Agent::Claude && cfg.is_enabled(s))
}

/// The seat whose config folder the CLI is run on: the default one, else the first Claude Code seat that is on.
fn cli_seat(cfg: &Config) -> Option<&Seat> {
    let default = cfg.default_seat.as_deref();
    cli_seats(cfg)
        .find(|s| Some(s.name.as_str()) == default)
        .or_else(|| cli_seats(cfg).next())
}

/// What a seat's settings ask of `claude update`.
#[derive(PartialEq, Eq)]
struct Channel {
    name: String,
    least: Option<String>,
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", self.name)?;
        match &self.least {
            Some(v) => write!(f, ", {v} or later"),
            None => Ok(()),
        }
    }
}

/// The release channel the seats' settings name, when all agree on it; else what each asks for. The program is one
/// for all of them, and moving to `stable` can take it back to an older version. Managed settings can still overrule
/// what the seats say.
fn channel(cfg: &Config) -> Result<std::result::Result<Channel, String>> {
    let mut asked = Vec::new();
    for seat in cli_seats(cfg) {
        let file = settings::file(seat);
        let s = settings::read(&file)?;
        // What Claude Code documents for the key; it isn't asked to make something of anything else.
        let text = |key: &str, what: &str, good: fn(&str) -> bool| match s.get(key) {
            None => Ok(None),
            Some(serde_json::Value::String(v)) if good(v) => Ok(Some(v.clone())),
            Some(_) => bail!("{}: {key} is not {what}", paths::contract(&file)),
        };
        asked.push((
            seat.name.as_str(),
            Channel {
                name: text("autoUpdatesChannel", "\"latest\" or \"stable\"", |v| {
                    matches!(v, "latest" | "stable")
                })?
                .unwrap_or_else(|| "latest".into()),
                least: text("minimumVersion", "a version number", |v| {
                    check::version_in(v) == Some(v)
                })?,
            },
        ));
    }
    let list = asked
        .iter()
        .map(|(s, c)| format!("{s}: {c}"))
        .collect::<Vec<_>>()
        .join("; ");
    let agreed = asked.windows(2).all(|w| w[0].1 == w[1].1);
    let first = asked.into_iter().next().context("no Claude Code seat")?.1;
    Ok(if agreed { Ok(first) } else { Err(list) })
}

/// One `claude` program: its plan, or its update.
fn cli(cfg: &Config, program: &Path, yes: bool, say: Say) -> Result<()> {
    let real = dunce::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let at = paths::contract(program);
    let kind = installer(&real);
    if kind == Installer::Unknown {
        // Not run, not even for its version: it can be a wrapper that does anything.
        say(format!("Claude Code ({at})"));
        say("  left alone, and not started: update it the way it was installed (WinGet, apt, dnf, apk, npm on Windows or by hand)".into());
        return Ok(());
    }
    let seat = cli_seat(cfg);
    // Asked only once nothing speaks against the install: where it lies is a strong hint, no proof. One that doesn't
    // start may be what the update repairs.
    let current = || version(program, seat).ok();
    let head = |v: &Option<String>| {
        format!(
            "Claude Code {} ({at})",
            v.as_deref().unwrap_or("(version unknown)")
        )
    };
    match kind {
        Installer::Homebrew { prefix, cask } => {
            let brew = Brew {
                program: prefix.join("bin/brew"),
                cask,
            };
            let (known, pinned) = brew.known()?;
            let before = current();
            say(format!("{}, from Homebrew's {}", head(&before), brew.cask));
            if pinned {
                say(format!(
                    "  left alone: it is pinned in Homebrew (`brew unpin {}`)",
                    brew.cask
                ));
                return Ok(());
            }
            if !yes {
                say(if Some(&known) == before.as_ref() {
                    "  up to date, as far as Homebrew's index on this computer goes".to_string()
                } else {
                    format!(
                        "  would update to {known}, or newer once Homebrew has refreshed its index; Homebrew cleans up as it is set to"
                    )
                });
                return Ok(());
            }
            run(&mut brew.command(&["upgrade", "--cask", &brew.cask]), say)
                .context("Homebrew didn't update Claude Code")?;
            started(program, seat, before, say)
        }
        Installer::Npm { prefix } => {
            let npm = Npm {
                prefix,
                cache: Scratch::new()?,
            };
            if let Some(why) = npm.refusal()? {
                say(format!("Claude Code ({at}), from npm"));
                say(format!("  left alone: {why}"));
                return Ok(());
            }
            let before = current();
            say(format!("{}, from npm", head(&before)));
            let package = format!("{NPM_PACKAGE}@latest");
            if !yes {
                say(format!(
                    "  would install {package} there, without leaving npm's download cache"
                ));
                return Ok(());
            }
            let mut cmd = npm.command(&["install", "--global", "--no-fund", "--no-audit"]);
            cmd.arg("--prefix").arg(&npm.prefix).arg(package);
            run(&mut cmd, say).context("npm didn't update Claude Code")?;
            started(program, seat, before, say)
        }
        Installer::Native => {
            let before = current();
            say(format!("{}, from Anthropic's installer", head(&before)));
            // It reads the release channel from a config folder, and makes ~/.claude when it is given none.
            let Some(seat) = seat else {
                say(
                    "  left alone: no Claude Code seat whose settings its update could follow"
                        .into(),
                );
                return Ok(());
            };
            let channel = match channel(cfg)? {
                Ok(c) => c,
                Err(asked) => {
                    say(format!(
                        "  left alone: the seats share this program but not a release channel ({asked}). Set the same \
                         autoUpdatesChannel and minimumVersion in their settings, or run `claude update` in the seat \
                         that should decide"
                    ));
                    return Ok(());
                }
            };
            if !yes {
                let back = if channel.name == "stable" {
                    "; that can be an older version than this one"
                } else {
                    ""
                };
                say(format!(
                    "  would run `claude update`, on the release channel your seats' settings name ({channel}){back}. An \
                     organization's managed settings can overrule it. Old versions are the installer's to remove"
                ));
                return Ok(());
            }
            let mut cmd = launch::program_command(program, seat, &crate::start::Mode::Interactive)?;
            cmd.arg("update").current_dir(seat.config_dir());
            run(&mut cmd, say).context("`claude update` failed")?;
            started(program, Some(seat), before, say)
        }
        Installer::Unknown => unreachable!("returned above"),
    }
}

/// The updated program starts: say what became of it.
fn started(program: &Path, seat: Option<&Seat>, before: Option<String>, say: Say) -> Result<()> {
    let now = version(program, seat).context(
        "the updated Claude Code didn't start; install it again the way it was installed",
    )?;
    say(match before {
        Some(b) if b == now => format!("  still {now}"),
        Some(b) if desktop::newer(&b, &now) => format!("  went back from {b} to {now}"),
        Some(b) => format!("  updated from {b} to {now}"),
        None => format!("  now {now}"),
    });
    Ok(())
}

fn desktop_app(cfg: &Config, say: Say) {
    let Some(app) = cfg
        .seats
        .iter()
        .filter(|s| s.agent == Agent::Claude)
        .map(desktop::app)
        .find(|a| a.is_dir())
    else {
        return;
    };
    say(format!(
        "Claude desktop app {}",
        desktop::bundle_version(&app).unwrap_or_else(|| "(version unknown)".into())
    ));
    say("  left alone: it updates itself; while several seats run it, `seat desktop --update` does. That quits their windows and starts them again, which brings those seats in line".into());
}

fn claude_duet(say: Say) {
    for app in duet::apps() {
        say(format!(
            "Claude Duet {} ({})",
            desktop::bundle_version(&app).unwrap_or_else(|| "(version unknown)".into()),
            paths::contract(&app)
        ));
        say("  left alone: it updates itself, usually when it quits, unless your organization turned that off. Whether it is current was not checked: Claude Duet > Check for Updates does".into());
        match duet::open(&app) {
            Ok(true) => {
                say("  it is open: quitting it (Cmd-Q) installs an update it has downloaded".into())
            }
            Ok(false) => {}
            Err(e) => say(format!("  whether it is open is unknown: {e:#}")),
        }
        say("  the guard doesn't cover it: it reads the folders added in its Settings > This Mac, whichever seat's they are".into());
    }
}

/// What is outdated in the Claude Code seats. Only said: a start puts the hooks back, and skills may have been edited.
fn seats(cfg: &Config, exe: &Path, say: Say) {
    say("Seats: not changed".into());
    for seat in cli_seats(cfg) {
        use claude::HookState;
        let name = &seat.name;
        if cfg.enforcement_of(seat) != Enforcement::Off {
            let state = match claude::hook_state(cfg, seat, exe) {
                HookState::Current => None,
                HookState::Missing => Some("missing".into()),
                HookState::Stale => Some("outdated".into()),
                HookState::Unknown(why) => Some(format!("unknown ({why})")),
            };
            if let Some(state) = state {
                say(format!(
                    "  seat '{name}': guard hooks {state}; the next start of the seat puts them back (`seat run {name}`, `seat desktop {name}`)"
                ));
            }
        }
        let state = skills::state(seat, exe);
        if skills::installed(seat, exe, &state) && !state.current() {
            say(format!(
                "  seat '{name}': skills {}; `seat skills install {name}` writes seatwise's own over them, your edits included",
                state.summary()
            ));
        }
    }
}

/// Update every Claude Code on PATH, or say what that would do. One that fails doesn't stop the next. Each failure goes
/// to `fail` as it happens; returns whether there was one.
pub fn update(cfg: &Config, exe: &Path, yes: bool, say: Say, fail: Say) -> bool {
    let mut failed = false;
    match ps::sessions(cfg) {
        Ok(s) if !s.is_empty() => say(format!(
            "{} Claude Code session(s) running on this computer: restart them afterwards to get the new version",
            s.len()
        )),
        Ok(_) => {}
        Err(e) => say(format!("which Claude Code sessions run is unknown: {e:#}")),
    }
    let programs = match std::env::var_os("SEATWISE_CLAUDE") {
        Some(p) => {
            say("Only the `claude` that SEATWISE_CLAUDE names is looked at".into());
            vec![p.into()]
        }
        None => programs(),
    };
    if programs.is_empty() {
        say("Claude Code: no `claude` found in PATH".into());
    }
    for p in &programs {
        if let Err(e) = cli(cfg, p, yes, say) {
            fail(format!("{}: {e:#}", paths::contract(p)));
            failed = true;
        }
    }
    if programs.len() > 1 {
        say(format!(
            "{} installs of Claude Code in PATH; {} is the one that runs",
            programs.len(),
            paths::contract(&programs[0])
        ));
    }
    claude_duet(say);
    desktop_app(cfg, say);
    seats(cfg, exe, say);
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
                "/p/lib/node_modules/@anthropic-ai/claude-code-custom/cli.js",
                Installer::Unknown,
            ),
            (
                "/home/u/.local/share/claude/versions/2.1.358",
                Installer::Native,
            ),
            (
                "/home/u/share/claude/versions/mine/bin/claude",
                Installer::Unknown,
            ),
            ("/usr/bin/claude", Installer::Unknown),
        ] {
            assert_eq!(installer(Path::new(path)), want, "{path}");
        }
    }
}
