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
            // See [`Wire::Headerless`].
            Some(_) if seat.agent == Agent::Codex && !e.headers.is_empty() => continue,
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

/// The servers seatwise has on record as wired into the seat, as it wired them.
type Wired = BTreeMap<String, Value>;

fn recorded(seat: &Seat) -> Result<Wired> {
    Ok(match crate::store::read_json(&record_file(seat))? {
        // Names alone, from an unreleased version: they don't say what seatwise wired.
        None | Some(Value::Array(_)) => Wired::new(),
        Some(v) => serde_json::from_value(v)
            .with_context(|| format!("{} is damaged", record_file(seat).display()))?,
    })
}

/// Whether the seat's server is one seatwise wired: it is as recorded, or only seatwise makes such a one. The name
/// alone says nothing: you may have put your own in its place.
fn is_ours(seat: &Seat, name: &str, have: &Value, recorded: &Wired) -> bool {
    recorded
        .get(name)
        .is_some_and(|d| same(seat.agent, d, have))
        || seatwises(seat, name, have)
}

fn is_seat(program: &str) -> bool {
    crate::claude::is_seatwise(program.trim_matches(['"', '\'']))
}

fn args(def: &Value) -> Vec<&str> {
    let args = def["args"].as_array().into_iter().flatten();
    args.filter_map(Value::as_str).collect()
}

/// Whether a definition is one only seatwise makes: `seat` serving this seat under this name. So one from before
/// records had the seat's folder in their name is known without them, and so is one of another setup.
fn seatwises(seat: &Seat, name: &str, def: &Value) -> bool {
    let runs_seat = def["command"].as_str().is_some_and(is_seat);
    let seat = seat.name.as_str();
    let args = args(def);
    (runs_seat && name == CORE && args == ["mcp", "--seat", seat])
        || (runs_seat && args == ["vault", "run", name, "--seat", seat])
        || def["headersHelper"]
            .as_str()
            .and_then(|h| h.strip_suffix(&format!(" vault headers {name} --seat {seat}")))
            .is_some_and(is_seat)
}

/// The seat's servers that would work for another seat, or with another config or data folder than the one in use.
/// This says nothing about who may change them. Codex gives a server only what its definition says, Claude Code the
/// session's variables under it. One that is off isn't started.
pub fn of_others(seat: &Seat) -> Result<Vec<String>> {
    let paths = ["SEATWISE_HOME", "SEATWISE_CONFIG", "SEATWISE_DATA"];
    let here = crate::paths::chosen();
    let codex = seat.agent == Agent::Codex;
    let present = match present(seat) {
        // Claude Code's servers have the session's variables: an unreadable file is no sign of anything else.
        Err(_) if !codex => return Ok(Vec::new()),
        p => p?,
    };
    let elsewhere = |def: &Value| {
        paths.iter().any(|k| {
            let want = here.iter().find(|(h, _)| h == k).map(|(_, v)| v.as_str());
            let have = def["env"][k].as_str();
            have != want && (codex || have.is_some())
        })
    };
    let names_another = |def: &Value| {
        let args = args(def);
        let named = args
            .iter()
            .position(|a| *a == "--seat")
            .and_then(|i| args.get(i + 1).copied());
        [named, def["env"]["SEATWISE_SEAT"].as_str()]
            .into_iter()
            .flatten()
            .any(|s| s != seat.name)
    };
    let serves = |def: &Value| {
        def["command"].as_str().is_some_and(is_seat)
            && (args(def).first() == Some(&"mcp") || args(def).starts_with(&["vault", "run"]))
    };
    Ok(present
        .into_iter()
        .filter(|(_, d)| serves(d) && d["enabled"].as_bool() != Some(false))
        // Claude Code's own `--seat` is held against the session's seat by the server itself.
        .filter(|(_, d)| {
            elsewhere(d) || (names_another(d) && (codex || d["env"]["SEATWISE_SEAT"].is_string()))
        })
        .map(|(n, _)| n)
        .collect())
}

/// Write down the servers seatwise has wired into the seat.
fn record(seat: &Seat, wired: &Wired) -> Result<()> {
    let f = record_file(seat);
    if wired.is_empty() {
        let _ = std::fs::remove_file(f);
        return Ok(());
    }
    crate::store::write_json(&f, wired)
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
            return codex_servers(&text, &file);
        }
    };
    Ok(servers.into_iter().collect())
}

fn codex_servers(text: &str, file: &Path) -> Result<BTreeMap<String, Value>> {
    let table: toml::Table = text
        .parse()
        .with_context(|| format!("{} is not valid TOML", file.display()))?;
    match table.get("mcp_servers") {
        None => Ok(BTreeMap::new()),
        Some(toml::Value::Table(t)) => t
            .iter()
            .map(|(k, v)| Ok((k.clone(), serde_json::to_value(v)?)))
            .collect(),
        Some(_) => bail!("{}: mcp_servers is not a table", file.display()),
    }
}

/// That the seat's server is still the one it was judged to be: the agent and people change that file too.
fn unchanged(name: &str, was: Option<&Value>, is: Option<&Value>) -> Result<()> {
    if was != is {
        bail!(
            "the MCP server '{name}' changed while seatwise was at it, so it was left as it is now; run it again"
        );
    }
    Ok(())
}

/// What you added to a server seatwise wired: the names of the fields, never what is in them.
fn added(agent: Agent, have: &Value) -> Vec<(String, Value)> {
    let nothing = |v: &Value| {
        v.is_null()
            || v.as_array().is_some_and(Vec::is_empty)
            || v.as_object().is_some_and(serde_json::Map::is_empty)
    };
    let fields = fields(agent);
    have.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !fields.contains(&k.as_str()))
        .map(|(k, v)| match v.as_object() {
            Some(env) if k == "env" => {
                let yours = env.iter().filter(|(k, _)| !k.starts_with("SEATWISE_"));
                (
                    k.clone(),
                    Value::Object(yours.map(|(k, v)| (k.clone(), v.clone())).collect()),
                )
            }
            _ => (k.clone(), v.clone()),
        })
        .filter(|(_, v)| !nothing(v))
        .collect()
}

fn listed(added: &[(String, Value)]) -> String {
    let names: Vec<&str> = added.iter().map(|(k, _)| k.as_str()).collect();
    names.join(", ")
}

/// What a command's definition can have and an address's can't. Codex refuses its whole config over one of these.
const COMMAND_ONLY: [&str; 3] = ["env", "env_vars", "cwd"];
/// The other way round, for Claude Code and Codex.
const ADDRESS_ONLY: [&str; 11] = [
    "headers",
    "http_headers",
    "env_http_headers",
    "http_headers_helper",
    "http_headers_helper_env_vars",
    "bearer_token",
    "bearer_token_env_var",
    "oauth",
    "oauth_resource",
    "auth",
    "scopes",
];

/// Why a server of seatwise's that isn't as it should be can't be brought up to date without losing or showing what
/// you added to it.
fn held(agent: Agent, want: &Value, have: &Value) -> Option<String> {
    let added = added(agent, have);
    let to_address = want.get("url").is_some();
    if to_address != have.get("url").is_some() {
        let only: &[&str] = if to_address {
            &COMMAND_ONLY
        } else {
            &ADDRESS_ONLY
        };
        let lost: Vec<_> = added
            .iter()
            .filter(|(k, _)| only.contains(&k.as_str()))
            .cloned()
            .collect();
        if !lost.is_empty() {
            return Some(format!(
                "it is {} now, and what you added to it can't go with that ({})",
                if to_address {
                    "an address"
                } else {
                    "a command"
                },
                listed(&lost)
            ));
        }
    }
    // Claude Code takes a definition only as an argument, which every process on the computer can read.
    let private: Vec<_> = added
        .into_iter()
        .filter(|(_, v)| agent == Agent::Claude && !v.is_boolean() && !v.is_number())
        .collect();
    (!private.is_empty()).then(|| {
        format!(
            "updating it would show what you added to it ({}) on a command line",
            listed(&private)
        )
    })
}

/// The fields of a definition seatwise sets. For Codex also its own variables in `env`.
fn fields(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Claude => &["type", "command", "args", "url", "headersHelper"],
        Agent::Codex => &["command", "args", "url"],
    }
}

/// Whether what the agent has is what seatwise wants (only the fields seatwise sets count).
fn same(agent: Agent, want: &Value, have: &Value) -> bool {
    let keys = fields(agent);
    // Variables you added to it yourself are no reason to write it anew.
    let ours = |d: &Value| -> BTreeMap<String, Value> {
        let vars = d["env"].as_object().into_iter().flatten();
        vars.filter(|(k, _)| k.starts_with("SEATWISE_"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    if agent == Agent::Codex && ours(want) != ours(have) {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wire {
    Current,
    Missing,
    /// Wired, but with another definition (an older `seat`, a moved binary).
    Stale,
    /// Wired by seatwise but no longer wanted.
    Extra,
    /// The seat has its own server under the name seatwise wants; left alone.
    Taken,
    /// Out of date, and left so for what you added to it: why.
    Held(String),
    /// A plain address that is no longer granted, and that you added to (what): yours from now on.
    Yours(String),
    /// A connector whose address needs headers, on a seat of an agent that has no way to ask for them.
    Headerless,
}

impl Wire {
    /// Whether [`bring_in_line`] changes it.
    pub fn repairable(&self) -> bool {
        matches!(self, Wire::Missing | Wire::Stale | Wire::Extra)
    }
}

/// What isn't there when a server of the seat's own has the name.
pub fn left_out(name: &str) -> &'static str {
    if name == CORE {
        "the team tools aren't wired there"
    } else {
        "the vault connector of that name isn't wired there"
    }
}

pub fn headerless_note(name: &str) -> String {
    format!(
        "connector '{name}' isn't wired: seatwise can't give Codex the headers its address needs. Use one with a \
         command"
    )
}

pub fn held_note(name: &str, why: &str) -> String {
    format!(
        "'{name}' is out of date and stays so: {why}. Change it yourself, or take it out to have it wired anew"
    )
}

pub fn yours_note(name: &str, what: &str) -> String {
    format!(
        "'{name}' is no longer granted and stays, since you added to it ({what}): it is yours now"
    )
}

/// How each wanted or once-wired server stands; an error when the agent's file can't be read, since then nothing is
/// known about any of them.
pub fn state(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<(String, Wire)>> {
    let want = desired(cfg, seat, exe);
    Ok(judge(cfg, seat, &want, &present(seat)?, &recorded(seat)?))
}

fn judge(
    cfg: &Config,
    seat: &Seat,
    want: &BTreeMap<String, Value>,
    have: &BTreeMap<String, Value>,
    known: &Wired,
) -> Vec<(String, Wire)> {
    let mut out: Vec<(String, Wire)> = want
        .iter()
        .map(|(n, w)| {
            let s = match have.get(n) {
                None => Wire::Missing,
                Some(h) if same(seat.agent, w, h) => Wire::Current,
                Some(h) if is_ours(seat, n, h, known) => match held(seat.agent, w, h) {
                    Some(why) => Wire::Held(why),
                    None => Wire::Stale,
                },
                Some(_) => Wire::Taken,
            };
            (n.clone(), s)
        })
        .collect();
    for (n, h) in have {
        if !want.contains_key(n) && is_ours(seat, n, h, known) {
            // One that runs `seat` is of no use without its grant. An address may be, with what you gave it.
            let added = added(seat.agent, h);
            let wire = if added.is_empty() || seatwises(seat, n, h) {
                Wire::Extra
            } else {
                Wire::Yours(listed(&added))
            };
            out.push((n.clone(), wire));
        }
    }
    out.extend(headerless(cfg, seat).map(|n| (n, Wire::Headerless)));
    out
}

fn headerless<'a>(cfg: &'a Config, seat: &'a Seat) -> impl Iterator<Item = String> + 'a {
    crate::vault::of_seat(cfg, &seat.name)
        .into_iter()
        .filter(|(_, e)| {
            seat.agent == Agent::Codex
                && e.kind == Kind::Connector
                && !e.headers.is_empty()
                && crate::vault::wired_url(cfg, e, &seat.name).is_some()
        })
        .map(|(n, _)| n.to_string())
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

/// Whether the seat has a server `name` now, by the file the agent keeps them in.
fn has(seat: &Seat, name: &str) -> Result<bool> {
    Ok(present(seat)?.contains_key(name))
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
    crate::launch::confirm(
        agent(seat, &args),
        || match present(seat)?.get(name) {
            Some(have) if !same(seat.agent, def, have) => bail!(
                "'{name}' is in the seat now, but not as seatwise defined it. Look at it, take it out \
                 (`{} mcp remove {name}` on that seat) and run it again",
                seat.agent.binary()
            ),
            there => Ok(there.is_some()),
        },
        || {
            format!(
                "`{} mcp` ended well, and '{name}' isn't in the seat",
                seat.agent.binary()
            )
        },
    )
}

/// Bring a server seatwise wired up to date. What you added to it (variables, tool lists, whether it is on) stays.
fn update(seat: &Seat, name: &str, def: &Value, have: &Value) -> Result<()> {
    if seat.agent == Agent::Codex {
        // `codex mcp add` makes a new one with nothing else in it.
        return update_codex(seat, name, def, have);
    }
    let mut new = have.clone();
    for k in fields(seat.agent) {
        match def.get(*k) {
            Some(v) => new[*k] = v.clone(),
            None => {
                new.as_object_mut().map(|o| o.remove(*k));
            }
        }
    }
    remove(seat, name, have)?;
    unchanged(name, None, present(seat)?.get(name))?;
    add(seat, name, &new).map_err(|e| {
        // There is one, if not the right one: nothing to put back.
        if has(seat, name).unwrap_or(false) {
            return e;
        }
        // Better the old one than none, and what you added to it is kept.
        match add(seat, name, have) {
            Ok(()) => e,
            Err(back) => e.context(format!(
                "the MCP server '{name}' is out of the seat, and the old one couldn't be put back ({back:#})"
            )),
        }
    })
}

fn update_codex(seat: &Seat, name: &str, def: &Value, have: &Value) -> Result<()> {
    let file = seat.config_dir().join("config.toml");
    let text = crate::store::read_text(&file)?.unwrap_or_default();
    unchanged(name, Some(have), codex_servers(&text, &file)?.get(name))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("{} is not valid TOML; fix it first", file.display()))?;
    let server = doc
        .get_mut("mcp_servers")
        .and_then(|s| s.get_mut(name))
        .and_then(|s| s.as_table_like_mut())
        .with_context(|| format!("{}: mcp_servers.{name} is not a table", file.display()))?;
    for k in fields(seat.agent) {
        match def.get(*k) {
            Some(Value::Array(a)) => {
                let list: toml_edit::Array = a.iter().filter_map(Value::as_str).collect();
                server.insert(k, toml_edit::value(list));
            }
            Some(v) => {
                server.insert(k, toml_edit::value(v.as_str().unwrap_or_default()));
            }
            None => {
                server.remove(k);
            }
        }
    }
    let ours = def["env"].as_object();
    if ours.is_some() && server.get("env").is_none() {
        server.insert("env", toml_edit::value(toml_edit::InlineTable::new()));
    }
    if let Some(env) = server.get_mut("env") {
        let env = env
            .as_table_like_mut()
            .with_context(|| format!("{}: env of {name} is not a table", file.display()))?;
        let old: Vec<String> = env
            .iter()
            .map(|(k, _)| k.to_string())
            .filter(|k| k.starts_with("SEATWISE_"))
            .collect();
        for k in old {
            env.remove(&k);
        }
        for (k, v) in ours.into_iter().flatten() {
            env.insert(k, toml_edit::value(v.as_str().unwrap_or_default()));
        }
        // An address can't have one, not even an empty one.
        if env.is_empty() {
            server.remove("env");
        }
    }
    crate::store::write(&file, doc.to_string())
}

/// Take out the server `have`.
fn remove(seat: &Seat, name: &str, have: &Value) -> Result<()> {
    unchanged(name, Some(have), present(seat)?.get(name))?;
    let args: Vec<String> = match seat.agent {
        Agent::Claude => ["mcp", "remove", "--scope", "user", name]
            .map(String::from)
            .to_vec(),
        Agent::Codex => ["mcp", "remove", name].map(String::from).to_vec(),
    };
    crate::launch::confirm(
        agent(seat, &args),
        // Another one under the name is somebody's who put it there meanwhile, unless it is this one with a change.
        || {
            Ok(present(seat)?
                .get(name)
                .is_none_or(|now| !same(seat.agent, have, now) && !seatwises(seat, name, now)))
        },
        || {
            format!(
                "`{} mcp remove` ended well, and '{name}' is still in the seat",
                seat.agent.binary()
            )
        },
    )
}

/// What [`bring_in_line`] did, one line each.
#[derive(Debug, Default)]
pub struct Lined {
    pub changed: Vec<String>,
    /// Not as the config asks, and left so.
    pub left: Vec<String>,
}

/// [`bring_in_line`], with everything there is to say about it.
pub fn ensure(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Vec<String>> {
    let Lined { mut changed, left } = bring_in_line(cfg, seat, exe)?;
    changed.extend(left);
    Ok(changed)
}

/// Bring the seat's wiring in line with the config: add what's missing or outdated, remove what seatwise added and
/// is no longer wanted. Cheap when nothing changed (it only reads the agent's file).
pub fn bring_in_line(cfg: &Config, seat: &Seat, exe: &Path) -> Result<Lined> {
    let want = desired(cfg, seat, exe);
    // A seat with nothing to wire doesn't need its agent's file to be readable.
    if want.is_empty()
        && recorded(seat)?.is_empty()
        && headerless(cfg, seat).next().is_none()
        && !present(seat).is_ok_and(|have| have.iter().any(|(n, d)| seatwises(seat, n, d)))
    {
        return Ok(Lined::default());
    }
    let _lock = crate::store::lock(&record_file(seat))?;
    let mut known = recorded(seat)?;
    let have = present(seat)?;
    let (mut notes, mut left) = (Vec::new(), Vec::new());
    let mut wired = Wired::new();
    for (name, state) in judge(cfg, seat, &want, &have, &known) {
        match state {
            // One that reads the same can be yours: a plain address says nothing about who put it there.
            Wire::Current => {
                if is_ours(seat, &name, &have[&name], &known) {
                    wired.insert(name.clone(), want[&name].clone());
                }
            }
            Wire::Missing => {
                // Recorded before it is added: a crash in between leaves a server seatwise still knows is its own.
                unchanged(&name, None, present(seat)?.get(&name))?;
                let before = known.insert(name.clone(), want[&name].clone());
                record(seat, &known)?;
                if let Err(e) = add(seat, &name, &want[&name]) {
                    // Off the record only when it is known not to be there.
                    if has(seat, &name).is_ok_and(|there| !there) {
                        known.remove(&name);
                        known.extend(before.map(|b| (name.clone(), b)));
                        record(seat, &known)?;
                    }
                    return Err(e);
                }
                notes.push(format!("wired '{name}' into seat '{}'", seat.name));
                wired.insert(name.clone(), want[&name].clone());
            }
            Wire::Stale => {
                update(seat, &name, &want[&name], &have[&name])?;
                known.insert(name.clone(), want[&name].clone());
                record(seat, &known)?;
                notes.push(format!("rewired '{name}' in seat '{}'", seat.name));
                wired.insert(name.clone(), want[&name].clone());
            }
            Wire::Extra => {
                remove(seat, &name, &have[&name])?;
                let added = added(seat.agent, &have[&name]);
                notes.push(format!(
                    "unwired '{name}' from seat '{}'{}",
                    seat.name,
                    if added.is_empty() {
                        String::new()
                    } else {
                        format!(", with what you added to it ({})", listed(&added))
                    }
                ));
            }
            Wire::Taken => left.push(format!(
                "seat '{}' has its own MCP server '{name}'; {}",
                seat.name,
                left_out(&name)
            )),
            Wire::Held(why) => {
                if let Some(d) = known.get(&name) {
                    wired.insert(name.clone(), d.clone());
                }
                left.push(format!("seat '{}': {}", seat.name, held_note(&name, &why)));
            }
            Wire::Yours(what) => {
                left.push(format!(
                    "seat '{}': {}",
                    seat.name,
                    yours_note(&name, &what)
                ));
            }
            Wire::Headerless => {
                left.push(format!("seat '{}': {}", seat.name, headerless_note(&name)));
            }
        }
    }
    record(seat, &wired)?;
    Ok(Lined {
        changed: notes,
        left,
    })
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
