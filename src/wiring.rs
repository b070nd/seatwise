//! What a seat's sessions are wired with for its team: the team tools (`seatwise`, served by `seat mcp`) when the
//! seat fills a role, and the vault connectors granted to it.
//!
//! They are registered with the agent's own command (`claude mcp add-json --scope user` in the seat's config folder,
//! `codex mcp add` in its `CODEX_HOME`), so they reach terminal, desktop and Codex sessions alike and the agent keeps
//! its own file format. seatwise remembers what it added (`team/wired`) and removes only that,
//! or what only it can have made.
//!
//! The definitions name `seat` and the seat, never a value: placeholders and secrets are filled in when a connector
//! starts (`seat vault run`), so a changed value needs no new wiring, and none lands in the seat's files.

use crate::config::{Agent, Config, Seat};
use crate::quote;
use crate::vault::Kind;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The name the team tools are wired under.
pub const CORE: &str = "seatwise";

/// What should be wired into the seat now, as Claude Code's server definitions.
pub fn desired(cfg: &Config, seat: &Seat, exe: &Path) -> BTreeMap<String, Value> {
    let exe = exe.display().to_string();
    // Codex starts a server with next to nothing of its own environment: which seat it serves, and with which config
    // and data, has to be in the definition.
    let stdio = |args: Vec<&str>| {
        let mut d = json!({ "type": "stdio", "command": exe, "args": args });
        if seat.agent == Agent::Codex {
            d["env"] = json!({ "SEATWISE_SEAT": seat.name });
            for (k, v) in crate::paths::chosen() {
                d["env"][k] = json!(v);
            }
        }
        d
    };
    let mut out = BTreeMap::new();
    if crate::team::is_member(cfg, &seat.name) {
        out.insert(CORE.to_string(), stdio(vec!["mcp", "--seat", &seat.name]));
    }
    for (name, e) in crate::vault::of_seat(cfg, &seat.name) {
        if e.kind != Kind::Connector {
            continue;
        }
        let def = match crate::vault::wired_url(cfg, e, &seat.name) {
            Some(url) => {
                let mut d = json!({ "type": "http", "url": url });
                if !e.headers.is_empty() {
                    d["headersHelper"] = json!(format!(
                        "{} vault headers {name} --seat {}",
                        helper_program(&exe),
                        seat.name
                    ));
                }
                d
            }
            None => stdio(vec!["vault", "run", name, "--seat", &seat.name]),
        };
        out.insert(name.to_string(), def);
    }
    out
}

/// The binary in a `headersHelper`, which Claude Code runs in a shell it doesn't name. On Windows that may be `cmd`,
/// which knows no single quotes.
fn helper_program(exe: &str) -> String {
    if exe
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        exe.into()
    } else if cfg!(windows) {
        // Not `quote::program`: it takes single quotes for some paths. A Windows path holds no double quote.
        format!("\"{exe}\"")
    } else {
        quote::sh(exe)
    }
}

fn records() -> PathBuf {
    crate::board::dir().join("wired")
}

fn record_file(seat: &Seat) -> PathBuf {
    crate::kept::file(&records(), seat, ".json")
}

/// The servers seatwise has on record as wired into the seat.
fn recorded(seat: &Seat) -> Result<Vec<String>> {
    Ok(crate::store::read_json(&record_file(seat))?.unwrap_or_default())
}

/// Whether a definition is one only seatwise makes: `seat` serving this seat under this name. So one from before
/// records had the seat's folder in their name is known without them.
fn seatwises(seat: &Seat, name: &str, def: &Value) -> bool {
    let seat = seat.name.as_str();
    let args: Vec<&str> = def["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    (name == CORE && args == ["mcp", "--seat", seat])
        || args == ["vault", "run", name, "--seat", seat]
        || def["headersHelper"]
            .as_str()
            .is_some_and(|h| h.ends_with(&format!(" vault headers {name} --seat {seat}")))
}

/// Write down the servers seatwise has wired into the seat.
fn record(seat: &Seat, names: &[String]) -> Result<()> {
    let f = record_file(seat);
    if names.is_empty() {
        let _ = std::fs::remove_file(f);
        return Ok(());
    }
    crate::store::write_json(&f, &names)
}

/// The servers the seat's agent has now, as Claude Code's definitions (Codex's are read from its config.toml). Only
/// a missing file means none: one that can't be read or parsed is an error that names it, since reading it as empty
/// would show every server as missing and hide the extra ones.
fn present(seat: &Seat) -> Result<BTreeMap<String, Value>> {
    let servers = match seat.agent {
        Agent::Claude => crate::state::read(seat)?
            .map(|s| s.servers())
            .transpose()?
            .unwrap_or_default(),
        Agent::Codex => {
            let file = seat.config_dir().join("config.toml");
            let Some(text) = crate::store::read_text(&file)? else {
                return Ok(BTreeMap::new());
            };
            let table: toml::Table = text
                .parse()
                .with_context(|| format!("{} is not valid TOML", file.display()))?;
            match table.get("mcp_servers") {
                None => serde_json::Map::new(),
                Some(toml::Value::Table(t)) => t
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), serde_json::to_value(v)?)))
                    .collect::<Result<_>>()?,
                Some(_) => bail!("{}: mcp_servers is not a table", file.display()),
            }
        }
    };
    Ok(servers.into_iter().collect())
}

/// Whether what the agent has is what seatwise wants (only the fields seatwise sets count).
fn same(agent: Agent, want: &Value, have: &Value) -> bool {
    let keys: &[&str] = match agent {
        Agent::Claude => &["type", "command", "args", "url", "headersHelper"],
        Agent::Codex => &["command", "args", "url"],
    };
    // Variables you added to it yourself are no reason to write it anew.
    let ours = |d: &Value| -> BTreeMap<String, Value> {
        let vars = d["env"].as_object().into_iter().flatten();
        vars.filter(|(k, _)| k.starts_with("SEATWISE_"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    if agent == Agent::Codex && want.get("env").is_some() && ours(want) != ours(have) {
        return false;
    }
    keys.iter().all(|k| match (want.get(*k), have.get(*k)) {
        (None, None) => true,
        (Some(w), Some(h)) => w == h,
        // An empty args list may be left out.
        (Some(v), None) | (None, Some(v)) => v.as_array().is_some_and(Vec::is_empty),
    })
}

/// Each wired server and how it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    Current,
    Missing,
    /// Wired, but with another definition (an older `seat`, a moved binary).
    Stale,
    /// Wired by seatwise but no longer wanted.
    Extra,
    /// The seat has its own server under the name a connector wants; left alone.
    Taken,
}

/// How each wanted or once-wired server stands; an error when the agent's file can't be read, since then nothing is
/// known about any of them.
pub fn state(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<(String, Wire)>> {
    let want = desired(cfg, seat, exe);
    let have = present(seat)?;
    let mut mine = recorded(seat)?;
    for (n, def) in &have {
        if seatwises(seat, n, def) && !mine.contains(n) {
            mine.push(n.clone());
        }
    }
    let mut out: Vec<(String, Wire)> = want
        .iter()
        .map(|(n, w)| {
            let s = match have.get(n) {
                None => Wire::Missing,
                Some(h) if same(seat.agent, w, h) => Wire::Current,
                Some(_) if mine.contains(n) || n == CORE => Wire::Stale,
                Some(_) => Wire::Taken,
            };
            (n.clone(), s)
        })
        .collect();
    for n in mine {
        if !want.contains_key(&n) && have.contains_key(&n) {
            out.push((n, Wire::Extra));
        }
    }
    Ok(out)
}

fn agent(seat: &Seat, args: &[String]) -> Result<()> {
    let out = crate::launch::seat_command(seat)?
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("running {}", seat.agent.binary()))?;
    if !out.status.success() {
        bail!(
            "`{} {}` failed: {}",
            seat.agent.binary(),
            args.iter().take(3).cloned().collect::<Vec<_>>().join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn add(seat: &Seat, name: &str, def: &Value) -> Result<()> {
    let s = |x: &str| x.to_string();
    let args: Vec<String> = match seat.agent {
        Agent::Claude => vec![
            s("mcp"),
            s("add-json"),
            s("--scope"),
            s("user"),
            s(name),
            def.to_string(),
        ],
        Agent::Codex => {
            let mut a = vec![s("mcp"), s("add"), s(name)];
            if let Some(url) = def["url"].as_str() {
                a.extend([s("--url"), s(url)]);
            } else {
                for (k, v) in def["env"].as_object().into_iter().flatten() {
                    a.extend([
                        s("--env"),
                        format!("{k}={}", v.as_str().unwrap_or_default()),
                    ]);
                }
                a.push(s("--"));
                a.push(def["command"].as_str().unwrap_or_default().to_string());
                for x in def["args"].as_array().into_iter().flatten() {
                    a.push(x.as_str().unwrap_or_default().to_string());
                }
            }
            a
        }
    };
    agent(seat, &args)
}

fn remove(seat: &Seat, name: &str) -> Result<()> {
    let args: Vec<String> = match seat.agent {
        Agent::Claude => ["mcp", "remove", "--scope", "user", name]
            .map(String::from)
            .to_vec(),
        Agent::Codex => ["mcp", "remove", name].map(String::from).to_vec(),
    };
    agent(seat, &args)
}

/// Bring the seat's wiring in line with the config: add what's missing or outdated, remove what seatwise added and
/// is no longer wanted. Cheap when nothing changed (it only reads the agent's file).
pub fn ensure(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<String>> {
    let mine = recorded(seat)?;
    let want = desired(cfg, seat, exe);
    // A seat with nothing to wire doesn't need its agent's file to be readable.
    if want.is_empty()
        && mine.is_empty()
        && !present(seat).is_ok_and(|have| have.iter().any(|(n, d)| seatwises(seat, n, d)))
    {
        return Ok(Vec::new());
    }
    let _lock = crate::store::lock(&record_file(seat))?;
    let mut known = recorded(seat)?;
    let mut notes = Vec::new();
    let mut wired = Vec::new();
    for (name, state) in state(cfg, seat, exe)? {
        match state {
            // One that reads the same can be yours: a plain address says nothing about who put it there.
            Wire::Current => {
                if known.contains(&name) || seatwises(seat, &name, &want[&name]) {
                    wired.push(name);
                }
            }
            Wire::Missing => {
                // Recorded before it is added: a crash in between leaves a server seatwise still knows is its own.
                let new = !known.contains(&name);
                if new {
                    known.push(name.clone());
                    record(seat, &known)?;
                }
                if let Err(e) = add(seat, &name, &want[&name]) {
                    if new {
                        known.retain(|n| n != &name);
                        record(seat, &known)?;
                    }
                    return Err(e);
                }
                notes.push(format!("wired '{name}' into seat '{}'", seat.name));
                wired.push(name);
            }
            Wire::Stale => {
                remove(seat, &name)?;
                add(seat, &name, &want[&name])?;
                notes.push(format!("rewired '{name}' in seat '{}'", seat.name));
                wired.push(name);
            }
            Wire::Extra => {
                remove(seat, &name)?;
                notes.push(format!("unwired '{name}' from seat '{}'", seat.name));
            }
            Wire::Taken => notes.push(format!(
                "seat '{}' has its own MCP server '{name}'; the vault connector of that name isn't wired there",
                seat.name
            )),
        }
    }
    record(seat, &wired)?;
    Ok(notes)
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_headers_helper_program_never_gets_quotes_cmd_cannot_read() {
        for exe in [r"C:\Program Files\seat\seat.exe", r"C:\tools\a$b\seat.exe"] {
            assert_eq!(super::helper_program(exe), format!("\"{exe}\""));
        }
    }
}
