//! What in the data folder is known to be seatwise's. Anyone can put a file there, and a folder that was there before can
//! be named as the data folder, so a name alone isn't enough: a record also has to read like one. This looks at what lies
//! in the data folder and directly in seatwise's folders there, no deeper.

use crate::config::Config;
use anyhow::Result;
use serde_json::Value;
use std::io::ErrorKind;
use std::path::Path;

/// The folders seatwise has made directly in the data folder, in this version and every one before.
const FOLDERS: [&str; 20] = [
    "bin",
    "check",
    "comments",
    "compact",
    "desktop",
    "desktop-login",
    "handoff",
    "history",
    "locks",
    "logs",
    "preset",
    "prompts",
    "sandbox",
    "sentinel",
    "sessions",
    "snapshots",
    "team",
    "term",
    "usage",
    "vault",
];

/// The files it has made there.
const FILES: [&str; 4] = [
    "config-copies.json",
    "doctor.json",
    "skills.json",
    "upgrade.json",
];

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// `n` hexadecimal digits, as seatwise writes a digest.
fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

/// The file's name in one a write was killed on: `.<name>.<process>.<count>.tmp`.
fn unfinished(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    let (rest, count) = inner.rsplit_once('.')?;
    let (file, process) = rest.rsplit_once('.')?;
    (digits(count) && digits(process)).then_some(file)
}

/// The name of a commit's scratch folder, `commit-<process>-<nanoseconds since 1970>`.
fn scratch(name: &str) -> bool {
    name.strip_prefix("commit-")
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(process, at)| digits(process) && digits(at) && at.len() >= 19)
}

/// Whether a file called `name` can be seatwise's in its folder `folder`, or in the data folder itself (none).
fn file_name(folder: Option<&str>, name: &str) -> bool {
    let Some(folder) = folder else {
        return FILES.contains(&name);
    };
    let between = |start: &str, end: &str| {
        name.strip_prefix(start)
            .and_then(|n| n.strip_suffix(end))
            .unwrap_or_default()
    };
    match folder {
        "bin" => ["claude", "claude.cmd"].contains(&name),
        "check" => digits(between("start-", ".txt")) || name.ends_with(".json"),
        "comments" => name.ends_with(".edited") || name.ends_with(".called"),
        "compact" | "desktop-login" | "sandbox" | "usage" => name.ends_with(".json"),
        "desktop" => name == "update.json",
        // Only ever locked, as `<name>.lock`.
        "locks" => hex(name, 32),
        "logs" => {
            let run = between("seat-", ".log").replace(['-', '.'], "");
            [
                "hooks.log",
                "hooks.log.1",
                "operations.log",
                "operations.log.1",
            ]
            .contains(&name)
                || (digits(&run) && run.len() == 20)
        }
        "preset" => hex(between("", ".json"), 32),
        "prompts" => hex(between("", ".md"), 16),
        // `last` is from 0.16.5 and before.
        "sentinel" => ["checked.json", "last", "report.txt"].contains(&name),
        "sessions" => name == "moved.json",
        "team" => name == "quickstart.json",
        "term" => digits(between("seat-", ".command")),
        "vault" => [
            "index.json",
            "keychain.json",
            "owners.json",
            "pulled.json",
            "secrets.json",
            "without.json",
        ]
        .contains(&name),
        _ => false,
    }
}

/// Whether what a file of a name [`file_name`] knows holds reads like what seatwise writes under it.
fn reads_like_it(folder: Option<&str>, name: &str, bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let json = serde_json::from_slice::<Value>(bytes).unwrap_or_default();
    let has = |key: &str| json.get(key).is_some();
    let all = |fits: fn(&Value) -> bool| json.as_object().is_some_and(|o| o.values().all(fits));
    let each = |fits: fn(&Value) -> bool| json.as_array().is_some_and(|a| a.iter().all(fits));
    let logged = || crate::runlog::first_message(&text);
    match (folder, name) {
        (None, "doctor.json") => has("stamp"),
        (None, "upgrade.json") => json == Value::Bool(true),
        // Files, and the digest of each.
        (None, _) => all(|v| v.as_str().is_some_and(|d| hex(d, 64))),
        (Some("bin"), _) => crate::shim::is_ours(&text),
        (Some("check"), n) if n.ends_with(".txt") => crate::check::is_note(&text),
        (Some("check"), _) => all(|v| v.get("stamp").is_some()),
        (Some("comments"), _) => bytes.is_empty(),
        (Some("compact"), _) => has("file"),
        // By name alone up to 0.21.1.
        (Some("desktop"), _) => each(|v| v.is_string() || v.get("config").is_some()),
        (Some("desktop-login"), _) => has("data"),
        (Some("logs"), n) if n.starts_with("operations") => {
            logged().is_some_and(|m| m.starts_with("seat="))
        }
        (Some("logs"), n) if n.starts_with("hooks") => logged().is_some_and(|m| {
            ["warn ", "block ", "handoff ", "desktop login "]
                .iter()
                .any(|kind| m.starts_with(kind))
        }),
        (Some("logs"), _) => logged().is_some(),
        (Some("preset"), _) => has("from"),
        // Called after its content.
        (Some("prompts"), n) => crate::store::digest(bytes).get(..16) == n.strip_suffix(".md"),
        (Some("sandbox"), _) => has("level"),
        (Some("sentinel"), "checked.json") => all(Value::is_u64),
        (Some("sentinel"), "last") => digits(text.trim()),
        (Some("sentinel"), _) => crate::sentinel::is_report(&text),
        (Some("sessions"), _) => each(|v| v.get("id").is_some() && v.get("to").is_some()),
        (Some("team"), _) => has("schema") && has("added"),
        (Some("term"), _) => text.starts_with("#!/bin/sh\nrm -f "),
        (Some("usage"), _) => has("at"),
        (Some("vault"), "index.json") => each(Value::is_string),
        (Some("vault"), "keychain.json") => json
            .as_str()
            .is_some_and(|s| s.starts_with("seatwise-vault")),
        (Some("vault"), "owners.json") => all(|v| v.get("rev").is_some()),
        (Some("vault"), "pulled.json") => all(|v| v.get("digest").is_some()),
        (Some("vault"), "secrets.json") => all(Value::is_string),
        // A list in an unreleased version.
        (Some("vault"), "without.json") => all(Value::is_array) || each(Value::is_string),
        _ => false,
    }
}

/// [`reads_like_it`] for a file a write was killed on, which can end anywhere.
fn starts_like_it(folder: Option<&str>, name: &str, bytes: &[u8]) -> bool {
    let cut = || {
        name.ends_with(".json")
            && matches!(bytes.first(), Some(b'{' | b'['))
            && serde_json::from_slice::<Value>(bytes).is_err_and(|e| e.is_eof())
    };
    let shim = || folder == Some("bin") && crate::shim::is_start(&String::from_utf8_lossy(bytes));
    bytes.is_empty() || cut() || shim() || reads_like_it(folder, name, bytes)
}

/// Whether the file is known to be seatwise's. One that can't be read isn't.
fn is_file_of_ours(folder: Option<&str>, name: &str, path: &Path) -> Result<bool> {
    if let Some(of) = name.strip_suffix(".lock") {
        // Nothing is ever written into a lock file.
        let known = file_name(folder, of) || (folder.is_none() && FOLDERS.contains(&of));
        return Ok(known && path.metadata()?.len() == 0);
    }
    let of = match (folder, name) {
        // From 0.16.5 and before.
        (Some("vault"), ".secrets.json.tmp") => Some("secrets.json"),
        _ => unfinished(name).filter(|n| file_name(folder, n)),
    };
    let finder = name == ".DS_Store";
    if !finder && of.is_none() && !file_name(folder, name) {
        return Ok(false);
    }
    let Ok(Some(bytes)) = crate::store::read(path) else {
        return Ok(false);
    };
    Ok(match of {
        _ if finder => bytes.starts_with(b"\0\0\0\x01Bud1"),
        Some(of) => starts_like_it(folder, of, &bytes),
        None => reads_like_it(folder, name, &bytes),
    })
}

/// Whether the folder `name` in seatwise's folder `folder` is seatwise's. Copies of a seat's files are kept by its name
/// and folder; 0.21.1 and before kept them by the name alone.
fn is_folder_of_ours(cfg: &Config, folder: &str, name: &str, data: &Path) -> bool {
    // `<number>-<number>-<name of the file>`, every one of them.
    let history = || {
        let entries = std::fs::read_dir(data.join("history").join(name));
        entries.is_ok_and(|all| {
            all.map(|e| e.ok()?.file_name().into_string().ok())
                .try_fold(false, |_, n| {
                    let n = n?;
                    let mut parts = n.splitn(3, '-');
                    let (at, count) = (parts.next()?, parts.next()?);
                    (digits(at) && digits(count) && parts.next().is_some()).then_some(true)
                })
                .unwrap_or(false)
        })
    };
    match folder {
        "handoff" => crate::handoff::valid_id(name),
        "history" | "snapshots" => {
            name.split_once('@').is_some_and(|(_, tag)| hex(tag, 32))
                || cfg.seats.iter().any(|s| s.name == name)
                || history()
        }
        "team" => ["beat", "mail", "paused", "requests", "tasks", "wired"].contains(&name),
        _ => false,
    }
}

/// What lies in the data folder and isn't known to be seatwise's, as paths from there.
pub fn strangers(cfg: &Config, data: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(data) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let kind = e.file_type()?;
        if kind.is_dir() && FOLDERS.contains(&name.as_str()) {
            out.extend(strangers_in(cfg, data, &name)?);
            continue;
        }
        let ours = if kind.is_dir() {
            scratch(&name)
        } else {
            kind.is_file() && is_file_of_ours(None, &name, &e.path())?
        };
        if !ours {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

fn strangers_in(cfg: &Config, data: &Path, folder: &str) -> Result<Vec<String>> {
    // One that can't be looked into isn't known either.
    let Ok(entries) = std::fs::read_dir(data.join(folder)) else {
        return Ok(vec![folder.to_string()]);
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let kind = e.file_type()?;
        let ours = if kind.is_dir() {
            is_folder_of_ours(cfg, folder, &name, data)
        } else {
            kind.is_file() && is_file_of_ours(Some(folder), &name, &e.path())?
        };
        if !ours {
            out.push(format!("{folder}/{name}"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new record that isn't on the list would be taken for a person's file, and the data folder would stay.
    #[test]
    fn every_record_in_the_data_folder_is_known_as_seatwises() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut dirs, mut seen) = (vec![src], 0);
        while let Some(dir) = dirs.pop() {
            for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                if f.is_dir() {
                    dirs.push(f);
                    continue;
                }
                let text = std::fs::read_to_string(&f).unwrap();
                for after in text.split("data_dir()").skip(1) {
                    let Some(name) = after.trim_start().strip_prefix(".join(\"") else {
                        continue;
                    };
                    let name = name.split(['"', '/']).next().unwrap();
                    let known = FOLDERS.contains(&name) || FILES.contains(&name);
                    assert!(known, "{name}, in {}", f.display());
                    seen += 1;
                }
            }
        }
        assert!(seen > 20, "{seen}");
    }

    #[test]
    fn what_a_killed_run_left_is_known_by_its_whole_name() {
        let ours = |n: &str| unfinished(n).is_some_and(|f| file_name(None, f));
        for name in [".doctor.json.71.0.tmp", ".skills.json.123.45.tmp"] {
            assert!(ours(name), "{name}");
        }
        for name in [
            ".draft.tmp",
            ".doctor.json.tmp",
            ".doctor.json.x.0.tmp",
            ".notes.txt.1.0.tmp",
            "doctor.json.1.0.tmp",
        ] {
            assert!(!ours(name), "{name}");
        }
        assert!(scratch("commit-71-1798800000000000000"));
        for name in [
            "commit-2026-12",
            "commit-71",
            "commit-a-1798800000000000000",
        ] {
            assert!(!scratch(name), "{name}");
        }
    }
}
