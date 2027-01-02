//! Claude Code's status line for a seat: the seat, its preset or profile, and the limits and context Claude Code
//! passes on stdin. No API calls. The previous status-line command keeps running behind it (`--then`).

use crate::config::{Agent, Config, Seat};
use crate::quote;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The line for one status-line event. A field an older Claude Code doesn't send is left out.
pub fn line(seat: &str, setup: Option<&str>, input: &Value) -> String {
    let mut parts = vec![seat.to_string()];
    parts.extend(setup.map(str::to_string));
    let percent = |v: &Value| v.as_f64().map(|p| format!("{p:.0}%"));
    for (label, window) in [("5h", "five_hour"), ("7d", "seven_day")] {
        if let Some(p) = percent(&input["rate_limits"][window]["used_percentage"]) {
            parts.push(format!("{label} {p}"));
        }
    }
    let context = &input["context_window"];
    let used = context["used_percentage"].as_f64().or_else(|| {
        context["remaining_percentage"]
            .as_f64()
            .map(|left| 100.0 - left)
    });
    if let Some(p) = used {
        parts.push(format!("ctx {p:.0}%"));
    }
    parts.join(" · ")
}

/// `seat statusline`: never fails, whatever is on stdin or in the config, since a failing status line goes blank.
pub fn render(seat: Option<&str>, then: Option<&str>, raw: &[u8]) -> String {
    let input: Value = serde_json::from_slice(raw).unwrap_or_default();
    let cfg = Config::load().ok();
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let session = var("SEATWISE_SEAT");
    let name = seat
        .map(str::to_string)
        .or_else(|| session.clone())
        .or_else(|| {
            let cfg = cfg.as_ref()?;
            crate::link::current_seat(cfg).map(|s| s.name.clone())
        });
    // The preset is this session's only if the session is this seat's.
    let preset = var("SEATWISE_PRESET").filter(|p| session == name && !p.starts_with("-@"));
    let setup = preset.or_else(|| {
        cfg.as_ref()?
            .seat(name.as_deref()?)
            .and_then(|s| s.profile.clone())
    });
    let ours = line(
        name.as_deref().unwrap_or("no seat"),
        setup.as_deref(),
        &input,
    );
    match then.map(|c| previous(c, raw)) {
        Some(theirs) if !theirs.is_empty() => format!("{ours} · {theirs}"),
        _ => ours,
    }
}

/// What the previous status-line command prints for the same input; empty if it can't be run.
fn previous(command: &str, input: &[u8]) -> String {
    let (shell, args): (&str, &[&str]) = if !cfg!(windows) {
        ("sh", &["-c"])
    } else if std::env::var_os("MSYSTEM").is_some() {
        // Claude Code runs status lines through Git Bash when it is there, else through PowerShell.
        ("bash", &["-c"])
    } else {
        ("powershell", &["-NoProfile", "-Command"])
    };
    let child = Command::new(shell)
        .args(args)
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return String::new();
    };
    let stdin = child.stdin.take();
    let input = input.to_vec();
    // From a thread: a command that prints before it reads must not deadlock. One that never reads is fine too.
    let feed = std::thread::spawn(move || stdin.map(|mut s| s.write_all(&input)));
    let out = child.wait_with_output();
    let _ = feed.join();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
        .unwrap_or_default()
}

/// Whether a shell takes it as it is, without quotes.
fn plain(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_alphanumeric() || "/._-:~".contains(c))
}

/// The status-line command for a seat. Forward slashes, and quotes only where needed: on Windows it runs in Git Bash
/// or PowerShell.
fn command(exe: &str, seat: &str, then: Option<&str>) -> String {
    let exe = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe.to_string()
    };
    let exe = if plain(&exe) {
        exe
    } else {
        quote::program(&exe)
    };
    let then = then.map_or_else(String::new, |t| format!(" --then {}", quote::sh(t)));
    format!("{exe} statusline --seat {seat}{then}")
}

/// A command of ours taken apart: the previous command it runs, if any. `None`: not ours.
fn parse(command: &str) -> Option<Option<String>> {
    const SEP: &str = " statusline --seat ";
    let (exe, rest) = if command.starts_with(['"', '\'']) {
        let (exe, rest) = quote::split_program(command, SEP)?;
        // With one in it, more than a program was quoted: `"my line" | "seat"`.
        (
            (!command.starts_with('"') || !exe.contains('"')).then_some(exe)?,
            rest,
        )
    } else {
        let (exe, rest) = command.split_once(SEP)?;
        (plain(exe).then(|| exe.to_string())?, rest)
    };
    let (seat, tail) = match rest.split_once(' ') {
        None => (rest, None),
        Some((seat, tail)) => (seat, Some(tail)),
    };
    if !crate::claude::is_seatwise(&exe) || !plain(seat) {
        return None;
    }
    let Some(tail) = tail else {
        return Some(None);
    };
    match quote::split_program(tail.strip_prefix("--then ")?, "")? {
        (then, "") => Some(Some(then)),
        _ => None,
    }
}

fn claude_only(seat: &Seat) -> Result<()> {
    if seat.agent != Agent::Claude {
        bail!(
            "the status line is a Claude Code setting; seat '{}' runs Codex",
            seat.name
        );
    }
    Ok(())
}

/// `seat statusline install`: writes `statusLine` into the seat's settings.json, keeping its other fields and running
/// a command that was there behind ours. Returns that previous command.
pub fn install(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Option<String>> {
    claude_only(seat)?;
    let mut kept = None;
    crate::settings::edit(cfg, seat, true, |settings| {
        let Some(top) = settings.as_object_mut() else {
            unreachable!("settings::edit hands over an object");
        };
        let slot = top.entry("statusLine").or_insert_with(|| json!({}));
        if !slot.is_object() {
            *slot = json!({});
        }
        kept = match slot["command"].as_str() {
            Some(c) => parse(c).unwrap_or_else(|| Some(c.to_string())),
            None => None,
        };
        slot["type"] = json!("command");
        slot["command"] = json!(command(
            &exe.display().to_string(),
            &seat.name,
            kept.as_deref()
        ));
        Ok(())
    })?;
    Ok(kept)
}

/// `seat statusline uninstall`: puts the previous command back, or removes the status line we added. False: the
/// seat's status line isn't ours, so nothing changed.
pub fn uninstall(cfg: &Config, seat: &Seat) -> Result<bool> {
    claude_only(seat)?;
    let mut ours = false;
    crate::settings::edit(cfg, seat, false, |settings| {
        ours = remove(settings);
        Ok(())
    })?;
    Ok(ours)
}

/// Take our status line out of settings: the previous command comes back, else the entry goes. False: not ours.
pub fn remove(settings: &mut Value) -> bool {
    let Some(then) = settings["statusLine"]["command"].as_str().and_then(parse) else {
        return false;
    };
    match then {
        Some(t) => settings["statusLine"]["command"] = json!(t),
        None => {
            if let Some(top) = settings.as_object_mut() {
                top.remove("statusLine");
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_come_apart_again() {
        for then in [
            None,
            Some("ccusage statusline"),
            Some("echo 'a' \"b\" '' $HOME"),
        ] {
            for exe in ["/usr/local/bin/seat", "/my dir/seat"] {
                assert_eq!(
                    parse(&command(exe, "w", then)),
                    Some(then.map(str::to_string)),
                    "{exe} {then:?}"
                );
            }
        }
        assert_eq!(
            command("/bin/seat", "w", None),
            "/bin/seat statusline --seat w"
        );
        assert_eq!(parse("ccusage statusline"), None);
        assert_eq!(parse("/x/other statusline --seat w"), None);
        assert_eq!(
            parse("/x/seat statusline --seat w | tee log"),
            None,
            "edited by hand: kept as is"
        );
    }
}
