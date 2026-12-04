//! The vault: placeholders, secrets and connectors, set up once and granted to seats or roles. Every granted seat may
//! have its own value; without one it gets the shared value.
//!
//! - A placeholder is a plain value kept in the config (a region, a project id, a team channel). `${NAME}` takes it
//!   in role instructions and connector settings.
//! - A secret's value is kept in the keychain (macOS; elsewhere in a file only you can read), never in the config,
//!   a seat's files or a session's context. Connectors get it in their own environment when they start.
//! - A connector is an MCP server, wired into each granted seat's sessions. A command connector is started through
//!   `seat vault run`, which puts the seat's placeholder and secret values into its arguments and environment just
//!   then; a URL connector gets its headers from `seat vault headers` the same way.
//!
//! Only an entry marked `export = true` reaches a session's environment, where the agent can read it.

use crate::config::{Config, Seat};
use crate::error::UserError;
use crate::{paths, store};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Placeholder,
    #[default]
    Secret,
    Connector,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Placeholder => "placeholder",
            Kind::Secret => "secret",
            Kind::Connector => "connector",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Kind::Placeholder, Kind::Secret, Kind::Connector]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// "secret" (default), "placeholder" or "connector".
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A placeholder's shared value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// A placeholder's own value per seat.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// Seats or roles that get it ("*": every team seat).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grant: Vec<String>,
    /// Put a placeholder or secret into the environment of the seat's sessions (`seat run`, `seat desktop`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub export: bool,
    /// A connector's command (an MCP server on stdio).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// A connector's URL (an MCP server over HTTP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// Whether the entry is granted to the seat.
pub fn granted(cfg: &Config, e: &Entry, seat: &str) -> bool {
    e.grant.iter().any(|p| {
        crate::team::names_seat(cfg, p, seat)
            && (p != crate::team::ALL || crate::team::is_member(cfg, seat))
    })
}

/// The entries granted to a seat, by name.
pub fn of_seat<'a>(cfg: &'a Config, seat: &str) -> Vec<(&'a str, &'a Entry)> {
    cfg.vault
        .iter()
        .filter(|(_, e)| granted(cfg, e, seat))
        .map(|(n, e)| (n.as_str(), e))
        .collect()
}

// ---- where secret values live ----

const SERVICE: &str = "seatwise-vault";
/// What `security` exits with when there is no such item.
const NOT_IN_KEYCHAIN: i32 = 44;

fn account(name: &str, seat: Option<&str>) -> String {
    match seat {
        Some(s) => format!("{name}@{s}"),
        None => name.into(),
    }
}

fn keychain() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("SEATWISE_NO_KEYCHAIN").is_none()
}

fn vault_dir() -> PathBuf {
    paths::data_dir().join("vault")
}

/// Which values exist (names only, never values), so the screen can say "own", "shared" or "missing" without
/// reading a secret.
fn index_file() -> PathBuf {
    vault_dir().join("index.json")
}

fn index() -> Result<Vec<String>> {
    Ok(store::read_json(&index_file())?.unwrap_or_default())
}

fn save_index(mut accounts: Vec<String>) -> Result<()> {
    accounts.sort();
    accounts.dedup();
    store::write_json(&index_file(), &accounts)
}

fn file_store() -> PathBuf {
    vault_dir().join("secrets.json")
}

fn read_file_store() -> Result<BTreeMap<String, String>> {
    Ok(store::read_json(&file_store())?.unwrap_or_default())
}

fn write_file_store(map: &BTreeMap<String, String>) -> Result<()> {
    store::write_private(&file_store(), serde_json::to_vec_pretty(map)?)
}

/// Keep a secret's value (the seat's own, or the shared one).
pub fn store(name: &str, seat: Option<&str>, value: &str) -> Result<()> {
    let acct = account(name, seat);
    let _held = store::lock(&index_file())?;
    // Read first: a value must not be stored that the index then cannot name.
    let mut idx = index()?;
    if keychain() {
        // Through stdin and as hex, so the value is never on a command line.
        let hex: String = value.bytes().map(|b| format!("{b:02x}")).collect();
        let mut child = std::process::Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .context("running security")?;
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().context("security's input")?;
            writeln!(
                stdin,
                "add-generic-password -U -s {SERVICE} -a {acct} -X {hex}"
            )?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() || !out.stderr.is_empty() {
            bail!(
                "the keychain didn't take the value: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    } else {
        let mut map = read_file_store()?;
        map.insert(acct.clone(), value.into());
        write_file_store(&map)?;
    }
    idx.push(acct);
    save_index(idx)
}

/// A secret's value, read only where it is used (a connector starting, an exported variable).
fn fetch(name: &str, seat: Option<&str>) -> Result<Option<String>> {
    let acct = account(name, seat);
    if !index()?.contains(&acct) {
        return Ok(None);
    }
    if !keychain() {
        return Ok(read_file_store()?.get(&acct).cloned());
    }
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", SERVICE, "-a", &acct, "-w"])
        .output()
        .context("running security")?;
    if out.status.success() {
        let value = String::from_utf8_lossy(&out.stdout);
        Ok(Some(value.trim_end_matches('\n').to_string()))
    } else if out.status.code() == Some(NOT_IN_KEYCHAIN) {
        Ok(None)
    } else {
        bail!(
            "the keychain didn't give the value of {name}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }
}

/// Drop a value; true when there was one.
pub fn forget(name: &str, seat: Option<&str>) -> Result<bool> {
    let acct = account(name, seat);
    let _held = store::lock(&index_file())?;
    let mut idx = index()?;
    if !idx.contains(&acct) {
        return Ok(false);
    }
    if keychain() {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", SERVICE, "-a", &acct])
            .stdout(std::process::Stdio::null())
            .output()
            .context("running security")?;
        // Keeping it in the index says it is still there.
        if !out.status.success() && out.status.code() != Some(NOT_IN_KEYCHAIN) {
            bail!(
                "the keychain didn't drop the value: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    } else {
        let mut map = read_file_store()?;
        map.remove(&acct);
        write_file_store(&map)?;
    }
    idx.retain(|a| *a != acct);
    save_index(idx)?;
    Ok(true)
}

/// Where a seat's value of an entry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    Own,
    Shared,
    Missing,
    /// Connectors have no value of their own.
    NotNeeded,
    /// The record of which values exist is damaged or cannot be read.
    Unreadable,
}

impl Has {
    pub fn as_str(self) -> &'static str {
        match self {
            Has::Own => "own value",
            Has::Shared => "shared value",
            Has::Missing => "no value",
            Has::NotNeeded => "-",
            Has::Unreadable => "unreadable",
        }
    }
}

pub fn has(e: &Entry, name: &str, seat: Option<&str>) -> Has {
    match e.kind {
        Kind::Connector => Has::NotNeeded,
        Kind::Placeholder => {
            if seat.is_some_and(|s| e.values.contains_key(s)) {
                Has::Own
            } else if e.value.is_some() {
                Has::Shared
            } else {
                Has::Missing
            }
        }
        Kind::Secret => {
            let Ok(idx) = index() else {
                return Has::Unreadable;
            };
            if seat.is_some_and(|s| idx.contains(&account(name, Some(s)))) {
                Has::Own
            } else if idx.contains(&account(name, None)) {
                Has::Shared
            } else {
                Has::Missing
            }
        }
    }
}

/// A seat's value of a placeholder or secret granted to it.
fn value_for(cfg: &Config, name: &str, seat: &str) -> Result<Option<String>> {
    let Some(e) = cfg.vault.get(name).filter(|e| granted(cfg, e, seat)) else {
        return Ok(None);
    };
    Ok(match e.kind {
        Kind::Placeholder => e.values.get(seat).or(e.value.as_ref()).cloned(),
        Kind::Secret => match fetch(name, Some(seat))? {
            Some(own) => Some(own),
            None => fetch(name, None)?,
        },
        Kind::Connector => None,
    })
}

/// The `${NAME}` references in a text.
fn refs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("${") {
        rest = &rest[i + 2..];
        if let Some(j) = rest.find('}') {
            out.push(rest[..j].to_string());
            rest = &rest[j + 1..];
        } else {
            break;
        }
    }
    out
}

/// `text` with the placeholders granted to the seat filled in. Secrets and anything unknown stay as written: this is
/// for what an agent reads.
pub fn placeholders_in(cfg: &Config, seat: &str, text: &str) -> String {
    let mut out = text.to_string();
    for r in refs(text) {
        if cfg
            .vault
            .get(&r)
            .is_some_and(|e| e.kind == Kind::Placeholder)
            && let Ok(Some(v)) = value_for(cfg, &r, seat)
        {
            out = out.replace(&format!("${{{r}}}"), &v);
        }
    }
    out
}

/// `text` with every reference filled in for the seat, secrets included; refused when one is missing.
fn expand(cfg: &Config, seat: &str, text: &str) -> Result<String> {
    let mut out = text.to_string();
    for r in refs(text) {
        let v = value_for(cfg, &r, seat)?.ok_or_else(|| {
            UserError::new(format!("seat '{seat}' has no value for ${{{r}}}")).resolution(format!(
                "Grant it and set one: seat tui (Vault tab), or seat vault set {r} --seat {seat}"
            ))
        })?;
        out = out.replace(&format!("${{{r}}}"), &v);
    }
    Ok(out)
}

/// What the seat's sessions get in their environment: the granted entries marked `export`.
pub fn session_env(cfg: &Config, seat: &str) -> Result<Vec<(String, String)>> {
    let mut env = Vec::new();
    for (n, e) in of_seat(cfg, seat) {
        if e.export
            && e.kind != Kind::Connector
            && let Some(v) = value_for(cfg, n, seat)?
        {
            env.push((n.to_string(), v));
        }
    }
    Ok(env)
}

/// The seat a connector or header helper is started for: the one named, and the environment must not say otherwise
/// (a session can't start another seat's connector).
fn seat_for<'a>(cfg: &'a Config, seat: &str) -> Result<&'a Seat> {
    let s = cfg.seat_named(seat)?;
    if let Some(env) = crate::team::explicit_seat(cfg)
        && env.name != s.name
    {
        bail!(UserError::new(format!(
            "this runs for seat '{}', not seat '{}'",
            env.name, s.name
        )));
    }
    Ok(s)
}

fn connector<'a>(cfg: &'a Config, name: &str, seat: &str) -> Result<&'a Entry> {
    let e = cfg
        .vault
        .get(name)
        .filter(|e| e.kind == Kind::Connector)
        .ok_or_else(|| UserError::not_found(format!("no connector '{name}' in the vault")))?;
    if !granted(cfg, e, seat) {
        bail!(
            UserError::new(format!("connector '{name}' isn't granted to seat '{seat}'"))
                .resolution("Ask for it: the `request` tool with kind \"grant\"")
        );
    }
    Ok(e)
}

/// `seat vault run <connector> --seat <seat>`: start a command connector with the seat's values.
pub fn run(cfg: &Config, name: &str, seat: &str) -> Result<i32> {
    let seat = &seat_for(cfg, seat)?.name;
    let e = connector(cfg, name, seat)?;
    let command = e
        .command
        .as_deref()
        .ok_or_else(|| UserError::new(format!("connector '{name}' has a URL, not a command")))?;
    let mut cmd = std::process::Command::new(paths::expand(&expand(cfg, seat, command)?));
    for a in &e.args {
        cmd.arg(expand(cfg, seat, a)?);
    }
    for (k, v) in &e.env {
        cmd.env(k, expand(cfg, seat, v)?);
    }
    crate::runlog::line(&format!("vault run {name} seat={seat}"));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        Err(err).with_context(|| format!("starting connector '{name}'"))
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .with_context(|| format!("starting connector '{name}'"))?;
        Ok(status.code().unwrap_or(1))
    }
}

/// `seat vault headers <connector> --seat <seat>`: a URL connector's headers as JSON (Claude Code's
/// `headersHelper`).
pub fn headers(cfg: &Config, name: &str, seat: &str) -> Result<String> {
    let seat = &seat_for(cfg, seat)?.name;
    let e = connector(cfg, name, seat)?;
    let mut map = serde_json::Map::new();
    for (k, v) in &e.headers {
        map.insert(k.clone(), expand(cfg, seat, v)?.into());
    }
    Ok(serde_json::Value::Object(map).to_string())
}

fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn validate(cfg: &Config) -> Result<()> {
    for (name, e) in &cfg.vault {
        if !name_ok(name) {
            bail!("vault entry '{name}' may only use letters, digits, '-' and '_'");
        }
        if name == crate::wiring::CORE {
            bail!("vault entry '{name}' is reserved for the team tools");
        }
        for g in &e.grant {
            if g != crate::team::ALL && cfg.seat(g).is_none() && !cfg.roles.contains_key(g) {
                bail!("vault entry '{name}': grant '{g}' is not a seat, a role or \"*\"");
            }
        }
        let connector_fields = e.command.is_some()
            || e.url.is_some()
            || !e.args.is_empty()
            || !e.env.is_empty()
            || !e.headers.is_empty();
        match e.kind {
            Kind::Placeholder => {
                if connector_fields {
                    bail!(
                        "vault entry '{name}' is a placeholder: command, args, env, url and headers are for connectors"
                    );
                }
                for s in e.values.keys() {
                    if cfg.seat(s).is_none() {
                        bail!("vault entry '{name}': values for unknown seat '{s}'");
                    }
                }
            }
            Kind::Secret => {
                if e.value.is_some() || !e.values.is_empty() {
                    bail!(UserError::new(format!(
                        "vault entry '{name}' is a secret: its value doesn't go into the config"
                    ))
                    .resolution(format!(
                        "Remove the value and set it with: seat vault set {name} (or in seat tui)"
                    )));
                }
                if connector_fields {
                    bail!(
                        "vault entry '{name}' is a secret: command, args, env, url and headers are for connectors"
                    );
                }
            }
            Kind::Connector => {
                if e.command.is_some() == e.url.is_some() {
                    bail!("connector '{name}' needs a command or a url (one of them)");
                }
                if e.value.is_some() || !e.values.is_empty() || e.export {
                    bail!(
                        "connector '{name}': value, values and export are for placeholders and secrets"
                    );
                }
                if e.url.is_some() && (!e.args.is_empty() || !e.env.is_empty()) {
                    bail!("connector '{name}': args and env are for command connectors");
                }
                if e.command.is_some() && !e.headers.is_empty() {
                    bail!("connector '{name}': headers are for URL connectors");
                }
                let texts = e
                    .command
                    .iter()
                    .chain(&e.args)
                    .chain(e.env.values())
                    .chain(e.url.iter())
                    .chain(e.headers.values());
                for t in texts {
                    for r in refs(t) {
                        let Some(target) = cfg.vault.get(&r) else {
                            bail!("connector '{name}' uses ${{{r}}}, which isn't in the vault");
                        };
                        if target.kind == Kind::Connector {
                            bail!("connector '{name}' uses ${{{r}}}, which is a connector");
                        }
                    }
                }
                if let Some(u) = &e.url {
                    for r in refs(u) {
                        if cfg.vault.get(&r).is_some_and(|t| t.kind == Kind::Secret) {
                            bail!(
                                "connector '{name}': the url would be written into the seats' files, so it can't use \
                                 the secret ${{{r}}}; put it in a header"
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The connector's definition as wired into a seat: what Claude Code and Codex start.
pub fn wired_url(cfg: &Config, e: &Entry, seat: &str) -> Option<String> {
    e.url.as_ref().map(|u| placeholders_in(cfg, seat, u))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_found_and_placeholders_filled_for_granted_seats() {
        assert_eq!(refs("a ${X} b ${Y_2} ${"), ["X", "Y_2"]);
        let cfg = Config::parse(
            r#"
            [[seat]]
            name = "a"
            config_dir = "/tmp/v-a"
            [[seat]]
            name = "b"
            config_dir = "/tmp/v-b"
            [role.dev]
            seats = ["a", "b"]
            [vault.REGION]
            kind = "placeholder"
            value = "eu"
            values = { b = "us" }
            grant = ["dev"]
            [vault.TOKEN]
            grant = ["a"]
            [vault.gh]
            kind = "connector"
            command = "gh-mcp"
            env = { T = "${TOKEN}" }
            grant = ["a"]
            "#,
        )
        .unwrap();
        assert_eq!(
            placeholders_in(&cfg, "a", "in ${REGION} ${TOKEN}"),
            "in eu ${TOKEN}"
        );
        assert_eq!(placeholders_in(&cfg, "b", "in ${REGION}"), "in us");
        assert!(granted(&cfg, &cfg.vault["gh"], "a"));
        assert!(!granted(&cfg, &cfg.vault["gh"], "b"));
    }

    #[test]
    fn secrets_keep_their_values_out_of_the_config() {
        let base = "[[seat]]\nname = \"a\"\nconfig_dir = \"/tmp/v-a\"\n";
        for (extra, says) in [
            ("[vault.T]\nvalue = \"x\"", "doesn't go into the config"),
            ("[vault.c]\nkind = \"connector\"", "a command or a url"),
            (
                "[vault.c]\nkind = \"connector\"\ncommand = \"x\"\nargs = [\"${NOPE}\"]",
                "isn't in the vault",
            ),
            (
                "[vault.T]\n[vault.c]\nkind = \"connector\"\nurl = \"https://x/${T}\"",
                "can't use",
            ),
            ("[vault.seatwise]\nkind = \"placeholder\"", "reserved"),
        ] {
            let e = Config::parse(&format!("{base}{extra}")).unwrap_err();
            assert!(format!("{e:#}").contains(says), "{extra}: {e:#}");
        }
    }
}
