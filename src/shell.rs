//! The shell commands: `<prefix><seat>` for each seat and alias (prefix `claude-` by default), the desktop app ones
//! on macOS, plain `claude` with `shell.override_claude`, and your own `[command.<name>]`. `seat shell-init <shell>`
//! prints them as functions, and `seat command` lists and changes them.

use crate::config::{Agent, Config};
use crate::quote;
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    Powershell,
}

/// Where a command comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// `shell.override_claude`: plain `claude`.
    Claude,
    /// `<prefix><seat>`.
    Seat,
    /// `<prefix><alias>`.
    Alias,
    /// `<desktop_prefix><seat>`.
    Desktop,
    /// A `[command.<name>]` of your own.
    Custom,
}

/// One shell function `seat shell-init` defines.
#[derive(Debug, Clone, Serialize)]
pub struct ShellCommand {
    pub name: String,
    /// The seat's main name, or "auto".
    pub seat: String,
    pub source: Source,
    /// Opens the desktop app instead of starting a session.
    pub desktop: bool,
    pub with: Vec<String>,
    pub home: bool,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Off (its own switch, its seat's, or that seat's agent): listed, but not defined.
    pub enabled: bool,
}

impl ShellCommand {
    /// The `seat` arguments it runs, before what is typed after it.
    pub fn argv(&self) -> Vec<String> {
        if self.desktop {
            return vec!["desktop".into(), self.seat.clone()];
        }
        let mut v = vec!["run".to_string()];
        for w in &self.with {
            v.extend(["--with".to_string(), w.clone()]);
        }
        if self.home {
            v.push("--home".into());
        }
        v.push(self.seat.clone());
        v.extend(self.args.iter().cloned());
        v
    }
}

fn desktop_shell() -> bool {
    cfg!(target_os = "macos") || std::env::var_os("SEATWISE_DESKTOP_SHELL").is_some()
}

/// Aliases in the shell start-up files that carry the name of one of seatwise's commands: an interactive shell expands
/// the alias before it looks for the function. As (file name, command name). Only the usual files in the home folder
/// are read, not what they source, and only where one of them loads `seat shell-init`. A file that can't be read
/// is returned as its error (it may hold such an alias, or load `seat shell-init`): what it holds is unknown.
pub fn beaten_by_aliases(cfg: &Config) -> (Vec<(&'static str, String)>, Vec<String>) {
    let home = crate::paths::home();
    let mut unread = Vec::new();
    let files: Vec<(&str, String)> = [
        ".zshenv",
        ".zprofile",
        ".zshrc",
        ".profile",
        ".bash_profile",
        ".bashrc",
    ]
    .into_iter()
    .filter_map(|f| match crate::store::read_text(&home.join(f)) {
        Ok(text) => Some((f, text?)),
        Err(e) => {
            unread.push(format!("{e:#}"));
            None
        }
    })
    .collect();
    let live = |text: &str| -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.starts_with('#'))
            .map(String::from)
            .collect()
    };
    if !files
        .iter()
        .any(|(_, text)| live(text).iter().any(|l| l.contains("shell-init")))
    {
        return (Vec::new(), unread);
    }
    let ours: Vec<String> = commands(cfg)
        .into_iter()
        .filter(|c| c.enabled)
        .map(|c| c.name)
        .collect();
    let mut found = Vec::new();
    for (file, text) in &files {
        for line in live(text) {
            let name = line
                .strip_prefix("alias ")
                .and_then(|rest| rest.split_whitespace().find(|w| !w.starts_with('-')))
                .and_then(|word| word.split_once('='))
                .map(|(name, _)| name);
            if let Some(name) = name.filter(|n| ours.iter().any(|o| o == n)) {
                found.push((*file, name.to_string()));
            }
        }
    }
    (found, unread)
}

/// The lines of the shell start-up files that run `seat` or put its folder on PATH, as "file, line n", and the files
/// that can't be read. Never what is in them: such a line can hold a secret.
pub fn start_up_lines() -> (Vec<String>, Vec<String>) {
    let (mut lines, mut unread) = (Vec::new(), Vec::new());
    let shim = crate::shim::dir()
        .display()
        .to_string()
        .to_ascii_lowercase();
    for name in [
        ".zshenv",
        ".zprofile",
        ".zshrc",
        ".zlogin",
        ".profile",
        ".bash_profile",
        ".bashrc",
        ".config/fish/config.fish",
        "Documents/PowerShell/Microsoft.PowerShell_profile.ps1",
        "Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1",
    ] {
        let text = match crate::store::read_text(&crate::paths::home().join(name)) {
            Ok(text) => text.unwrap_or_default(),
            Err(e) => {
                unread.push(format!("{e:#}"));
                continue;
            }
        };
        for (n, line) in text.lines().enumerate() {
            let low = line.trim().to_ascii_lowercase();
            let runs = [
                "seat shell-init",
                "seat completions",
                "seat run",
                "seatwise",
            ];
            if !low.starts_with('#')
                && (low.contains(&shim) || runs.iter().any(|r| low.contains(r)))
            {
                lines.push(format!("~/{name}, line {}", n + 1));
            }
        }
    }
    (lines, unread)
}

/// Every command, the switched-off ones too, in the order they are defined. A custom one takes the place of a
/// generated one of the same name.
pub fn commands(cfg: &Config) -> Vec<ShellCommand> {
    let plain = |name: String, seat: &str, source, desktop, enabled| ShellCommand {
        name,
        seat: seat.to_string(),
        source,
        desktop,
        with: vec![],
        home: false,
        args: vec![],
        description: None,
        enabled,
    };
    let mut out: Vec<ShellCommand> = Vec::new();
    if cfg.shell.override_claude {
        out.push(plain("claude".into(), "auto", Source::Claude, false, true));
    }
    for seat in &cfg.seats {
        let on = cfg.is_enabled(seat) && seat.commands && cfg.shell.seats;
        let prefix = match seat.agent {
            Agent::Claude => &cfg.shell.prefix,
            Agent::Codex => &cfg.shell.codex_prefix,
        };
        out.push(plain(
            format!("{prefix}{}", seat.name),
            &seat.name,
            Source::Seat,
            false,
            on,
        ));
        for a in &seat.aliases {
            out.push(plain(
                format!("{prefix}{a}"),
                &seat.name,
                Source::Alias,
                false,
                on && cfg.shell.aliases,
            ));
        }
    }
    if desktop_shell() {
        for seat in cfg.seats.iter().filter(|s| s.agent == Agent::Claude) {
            let on = cfg.is_enabled(seat) && seat.commands && cfg.shell.seats && cfg.shell.desktop;
            let names = std::iter::once((&seat.name, true))
                .chain(seat.aliases.iter().map(|a| (a, cfg.shell.aliases)));
            for (name, also) in names {
                out.push(plain(
                    format!("{}{name}", cfg.shell.desktop_prefix),
                    &seat.name,
                    Source::Desktop,
                    true,
                    on && also,
                ));
            }
        }
    }
    for (name, c) in &cfg.commands {
        let seat = cfg.seat(&c.seat);
        let custom = ShellCommand {
            name: name.clone(),
            seat: seat.map_or_else(|| c.seat.clone(), |s| s.name.clone()),
            source: Source::Custom,
            desktop: c.desktop,
            with: c.with.clone(),
            home: c.home,
            args: c.args.clone(),
            description: c.description.clone(),
            enabled: c.enabled
                && seat.is_none_or(|s| cfg.is_enabled(s))
                && (!c.desktop || desktop_shell()),
        };
        match out.iter_mut().find(|o| &o.name == name) {
            Some(slot) => *slot = custom,
            None => out.push(custom),
        }
    }
    out
}

/// Letters, digits, '-', '_' and '.', not starting with '-': a name every supported shell takes as a function.
fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Names that would hide something a shell or seatwise itself needs.
const RESERVED: [&str; 12] = [
    "seat", "cd", "exec", "eval", "exit", "source", "unset", "set", "function", "command",
    "builtin", "export",
];

pub fn validate(cfg: &Config) -> Result<()> {
    for (name, c) in &cfg.commands {
        let at = || format!("command '{name}'");
        if !name_ok(name) {
            bail!(
                "{}: a command name may only use letters, digits, '-', '_' and '.' (not first)",
                at()
            );
        }
        if RESERVED.contains(&name.as_str()) {
            bail!("{}: that name is the shell's or seatwise's own", at());
        }
        if name == "claude" && cfg.shell.override_claude {
            bail!(
                "{}: shell.override_claude already defines plain `claude`; turn that off to define your own",
                at()
            );
        }
        let seat = match c.seat.as_str() {
            "auto" => None,
            s => Some(
                cfg.seat(s)
                    .with_context(|| format!("{}: unknown seat '{s}'", at()))?,
            ),
        };
        if c.desktop {
            let Some(seat) = seat else {
                bail!("{}: the desktop app needs a seat, not \"auto\"", at());
            };
            if seat.agent != Agent::Claude {
                bail!("{}: the desktop app is for Claude Code seats", at());
            }
            if !c.with.is_empty() || c.home || !c.args.is_empty() {
                bail!("{}: a desktop command takes no with, home or args", at());
            }
        }
        for p in &c.with {
            if !cfg.profiles.contains_key(p) && crate::plan::builtin(p).is_none() {
                bail!("{}: unknown profile '{p}'", at());
            }
        }
    }
    Ok(())
}

pub fn init(shell: Shell, cfg: &Config, exe: &Path) -> String {
    let exe = exe.display().to_string();
    let on: Vec<ShellCommand> = commands(cfg).into_iter().filter(|c| c.enabled).collect();
    let names: Vec<&str> = on.iter().map(|c| c.name.as_str()).collect();
    let mut out = String::from("# seatwise: Claude Code seats\n");
    // Take away what an earlier run defined first, so a seat or command removed since goes from this shell too.
    out += match shell {
        Shell::Zsh | Shell::Bash => {
            "for __seatwise_f in $(printf '%s\\n' \"${__seatwise_commands-}\"); do unset -f \"$__seatwise_f\" 2>/dev/null; done; unset __seatwise_f\n"
        }
        Shell::Fish => {
            "for __seatwise_f in $__seatwise_commands; functions -e $__seatwise_f; end; set -e __seatwise_f 2>/dev/null\n"
        }
        Shell::Powershell => {
            "foreach ($__seatwise_f in @($global:SeatwiseCommands)) { if ($__seatwise_f) { Remove-Item -ErrorAction SilentlyContinue \"function:$__seatwise_f\" } }\n"
        }
    };
    for c in &on {
        let func = &c.name;
        let argv = c.argv();
        out += &match shell {
            // `function NAME` rather than `NAME()`: the shell would expand NAME as an alias while parsing
            // `NAME()` (zsh: "defining function based on alias", then a parse error that aborts the whole eval),
            // and the `unalias` on the same line runs too late to prevent it.
            Shell::Zsh | Shell::Bash => {
                let rest = if c.desktop { "" } else { " \"$@\"" };
                format!(
                    "unalias {func} 2>/dev/null; function {func} {{ {} {}{rest}; }}\n",
                    quote::sh(&exe),
                    words(&argv, quote::sh)
                )
            }
            Shell::Fish => {
                let rest = if c.desktop { "" } else { " $argv" };
                format!(
                    "function {func}; {} {}{rest}; end\n",
                    quote::fish(&exe),
                    words(&argv, quote::fish)
                )
            }
            Shell::Powershell => {
                let rest = if c.desktop { "" } else { " @args" };
                format!(
                    "function {func} {{ & {} {}{rest} }}\n",
                    quote::powershell(&exe),
                    words(&argv, quote::powershell)
                )
            }
        };
    }
    out += &match shell {
        Shell::Zsh | Shell::Bash => {
            format!("__seatwise_commands={}\n", quote::sh(&names.join(" ")))
        }
        Shell::Fish => format!("set -g __seatwise_commands {}\n", names.join(" ")),
        Shell::Powershell => format!(
            "$global:SeatwiseCommands = @({})\n",
            names
                .iter()
                .map(|n| quote::powershell(n))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    out
}

/// Words that need no quotes stay bare, so the common case reads as it would be typed.
fn words(argv: &[String], quote: fn(&str) -> String) -> String {
    argv.iter()
        .map(|a| {
            if !a.is_empty()
                && a.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ',')
                })
            {
                a.clone()
            } else {
                quote(a)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Seat;

    #[test]
    fn functions_for_every_seat_and_alias() {
        let cfg = Config {
            seats: vec![Seat {
                name: "work".into(),
                aliases: vec!["w".into()],
                config_dir: "~/.claude-work".into(),
                ..Seat::default()
            }],
            ..Config::default()
        };
        let zsh = init(Shell::Zsh, &cfg, Path::new("/opt/it's/seat"));
        assert!(
            zsh.contains(r#"function claude-work { '/opt/it'\''s/seat' run work "$@"; }"#),
            "{zsh}"
        );
        assert!(zsh.contains("function claude-w {"));
        assert!(!zsh.contains("claude()"), "plain claude is opt-in: {zsh}");
        let mut opted = cfg.clone();
        opted.shell.override_claude = true;
        opted.shell.prefix = "cc-".into();
        let fish = init(Shell::Fish, &opted, Path::new("/bin/seat"));
        assert!(
            fish.contains("function claude; '/bin/seat' run auto $argv; end"),
            "{fish}"
        );
        assert!(fish.contains("function cc-w;"), "{fish}");
        let ps = init(Shell::Powershell, &cfg, Path::new(r"C:\x\seat.exe"));
        assert!(
            ps.contains(r"function claude-work { & 'C:\x\seat.exe' run work @args"),
            "{ps}"
        );
    }

    // Unix only: on Windows `bash` may be the WSL launcher, and /bin/echo isn't there.
    #[cfg(unix)]
    #[test]
    fn the_functions_run_and_a_second_eval_takes_removed_ones_away() {
        let mut cfg = Config {
            seats: vec![Seat {
                name: "work".into(),
                aliases: vec!["w".into()],
                config_dir: "~/.claude-work".into(),
                ..Seat::default()
            }],
            ..Config::default()
        };
        cfg.commands.insert(
            "cq".into(),
            crate::config::CommandDef {
                seat: "w".into(),
                args: vec![
                    "--append-system-prompt".into(),
                    "it's \"quoted\" $HOME".into(),
                ],
                ..Default::default()
            },
        );
        let first = init(Shell::Bash, &cfg, Path::new("/bin/echo"));
        cfg.commands.clear();
        cfg.shell.aliases = false;
        let second = init(Shell::Bash, &cfg, Path::new("/bin/echo"));
        for sh in ["bash", "zsh"] {
            let script = format!(
                "{first}\ncq more\n{second}\ntype cq >/dev/null 2>&1 && echo STILL-cq; type claude-w >/dev/null 2>&1 && echo STILL-w; claude-work x\n"
            );
            let Ok(out) = std::process::Command::new(sh)
                .arg("-c")
                .arg(&script)
                .output()
            else {
                continue; // that shell isn't installed here
            };
            let text = String::from_utf8_lossy(&out.stdout);
            assert_eq!(
                text,
                "run work --append-system-prompt it's \"quoted\" $HOME more\nrun work x\n",
                "{sh}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn switches_and_custom_commands_decide_what_is_defined() {
        let mut cfg = Config {
            seats: vec![
                Seat {
                    name: "work".into(),
                    aliases: vec!["w".into()],
                    config_dir: "~/.claude-work".into(),
                    ..Seat::default()
                },
                Seat {
                    name: "home".into(),
                    config_dir: "~/.claude-home".into(),
                    commands: false,
                    ..Seat::default()
                },
            ],
            ..Config::default()
        };
        cfg.commands.insert(
            "claude-work".into(),
            crate::config::CommandDef {
                seat: "work".into(),
                with: vec!["experimental".into()],
                ..Default::default()
            },
        );
        cfg.validate().unwrap();
        let on: Vec<String> = commands(&cfg)
            .into_iter()
            .filter(|c| c.enabled && !c.desktop)
            .map(|c| format!("{} = {}", c.name, c.argv().join(" ")))
            .collect();
        assert_eq!(
            on,
            vec![
                "claude-work = run --with experimental work",
                "claude-w = run work"
            ]
        );
        cfg.shell.seats = false;
        assert!(
            commands(&cfg)
                .iter()
                .filter(|c| c.enabled)
                .all(|c| c.source == Source::Custom)
        );
        for bad in ["seat", "-x", "a b", ""] {
            let mut c = cfg.clone();
            c.commands.insert(
                bad.into(),
                crate::config::CommandDef {
                    seat: "work".into(),
                    ..Default::default()
                },
            );
            assert!(c.validate().is_err(), "{bad:?}");
        }
        let mut c = cfg.clone();
        c.commands.insert(
            "d".into(),
            crate::config::CommandDef {
                seat: "auto".into(),
                desktop: true,
                ..Default::default()
            },
        );
        assert!(c.validate().is_err(), "the desktop needs a seat");
    }
}
