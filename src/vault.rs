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

// ---- scopes: a seat, a project and an environment ----

/// The environments when the config names none.
pub const ENVIRONMENTS: [&str; 3] = ["development", "preview", "production"];
/// A project's environment when its folder names none, and the environment outside every project.
pub const DEFAULT_ENV: &str = "development";

/// Where a value applies, like a Vercel variable's environments: any of a seat, a project (a configured folder) and
/// an environment. People read and type its label (`work:billing:production`, `*` for any); the config and the
/// keychain hold its reference (`#k7m2`), which stays when a folder or seat is renamed in the label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<String>,
    /// A folder's path as the `[[folder]]` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

pub fn environments(cfg: &Config) -> Vec<String> {
    if cfg.environments.is_empty() {
        ENVIRONMENTS.iter().map(|s| s.to_string()).collect()
    } else {
        cfg.environments.clone()
    }
}

pub fn env_of(f: &crate::config::Folder) -> &str {
    f.env.as_deref().unwrap_or(DEFAULT_ENV)
}

/// A project's short name: its folder's last part, with as many parent parts as make it unique among the folders.
pub fn project_name(cfg: &Config, path: &str) -> String {
    let parts = |p: &str| -> Vec<String> {
        p.trim_end_matches('/')
            .split('/')
            .filter(|s| !s.is_empty() && *s != "~")
            .map(str::to_string)
            .collect()
    };
    let mine = parts(path);
    let others: Vec<Vec<String>> = cfg
        .folders
        .iter()
        .filter(|f| f.path != path)
        .map(|f| parts(&f.path))
        .collect();
    for n in 1..=mine.len() {
        let tail = &mine[mine.len() - n..];
        if !others
            .iter()
            .any(|o| o.len() >= n && o[o.len() - n..] == *tail)
        {
            return tail.join("/");
        }
    }
    mine.join("/")
}

pub fn label(cfg: &Config, s: &Scope) -> String {
    format!(
        "{}:{}:{}",
        s.seat.as_deref().unwrap_or("*"),
        s.project
            .as_deref()
            .map(|p| project_name(cfg, p))
            .unwrap_or_else(|| "*".into()),
        s.env.as_deref().unwrap_or("*")
    )
}

/// What a label names, checked against the config: (seat, project path, environment).
pub type Parts = (Option<String>, Option<String>, Option<String>);

pub fn parse_label(cfg: &Config, text: &str) -> Result<Parts> {
    let bits: Vec<&str> = text.split(':').collect();
    let [seat, project, env] = bits[..] else {
        bail!(
            UserError::new(format!("'{text}' isn't a scope")).resolution(
                "Write it as seat:project:environment, with * for any, e.g. work:billing:production"
            )
        );
    };
    let any = |s: &str| s.is_empty() || s == "*";
    let seat = if any(seat) {
        None
    } else {
        Some(cfg.seat_named(seat)?.name.clone())
    };
    let project = if any(project) {
        None
    } else {
        let want = paths::expand(project);
        let f = cfg
            .folders
            .iter()
            .find(|f| {
                project_name(cfg, &f.path) == project
                    || f.path == project
                    || paths::from_home(&f.path) == want
            })
            .ok_or_else(|| {
                UserError::not_found(format!("no project '{project}': it is a configured folder"))
                    .resolution("Link the folder first: seat link <seat> <path>")
            })?;
        Some(f.path.clone())
    };
    let env = if any(env) {
        None
    } else {
        let known = environments(cfg);
        if !known.iter().any(|e| e == env) {
            bail!(UserError::new(format!(
                "no environment '{env}'; the environments are {}",
                known.join(", ")
            )));
        }
        Some(env.to_string())
    };
    if seat.is_none() && project.is_none() && env.is_none() {
        bail!(UserError::new(
            "'*:*:*' is every seat, project and environment: that is the shared value, set without --scope"
        ));
    }
    Ok((seat, project, env))
}

pub fn find_scope<'a>(cfg: &'a Config, (seat, project, env): &Parts) -> Option<&'a Scope> {
    cfg.scopes
        .iter()
        .find(|s| s.seat == *seat && s.project == *project && s.env == *env)
}

/// A new reference: `#` and four characters people don't confuse, longer only if those are all taken.
pub fn new_ref(cfg: &Config) -> String {
    use std::hash::{BuildHasher, Hasher};
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let taken = |r: &str| cfg.scopes.iter().any(|s| s.reference == r);
    for len in 4..=8 {
        for _ in 0..64 {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos()),
            );
            let mut n = h.finish();
            let mut r = String::from("#");
            for _ in 0..len {
                r.push(ALPHABET[(n % ALPHABET.len() as u64) as usize] as char);
                n /= ALPHABET.len() as u64;
            }
            if !taken(&r) {
                return r;
            }
        }
    }
    unreachable!("billions of references taken")
}

fn ref_ok(r: &str) -> bool {
    r.len() >= 4
        && r.len() <= 9
        && r.starts_with('#')
        && r[1..]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Who holds a seat's value of an entry in a folder, most specific first: the scopes that match (a project beats an
/// environment, which beats a seat), then the seat itself. Without a folder (`cwd` None: what is written into the
/// seat's own files) only the seat; outside every project the environment is the default one.
pub fn holders(cfg: &Config, seat: &str, cwd: Option<&std::path::Path>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(cwd) = cwd {
        let folder =
            crate::folders::folder_of(cfg, &crate::folders::normalize(cwd, &paths::home()));
        let env = folder.map_or(DEFAULT_ENV, env_of);
        let mut matching: Vec<(u8, &Scope)> = cfg
            .scopes
            .iter()
            .filter(|s| s.seat.as_deref().is_none_or(|x| x == seat))
            .filter(|s| {
                s.project
                    .as_deref()
                    .is_none_or(|p| folder.is_some_and(|f| f.path == p))
            })
            .filter(|s| s.env.as_deref().is_none_or(|e| e == env))
            .map(|s| {
                let w = 4 * s.project.is_some() as u8
                    + 2 * s.env.is_some() as u8
                    + s.seat.is_some() as u8;
                (w, s)
            })
            .collect();
        matching.sort_by_key(|m| std::cmp::Reverse(m.0));
        out.extend(matching.into_iter().map(|(_, s)| s.reference.clone()));
    }
    out.push(seat.to_string());
    out
}

/// Who holds a value: a seat's name, a scope's reference, or nobody (the shared value), from a seat and a label as
/// typed. A label's scope must exist already.
pub fn holder_named(
    cfg: &Config,
    seat: Option<&str>,
    scope: Option<&str>,
) -> Result<Option<String>> {
    match (seat, scope) {
        (Some(_), Some(_)) => bail!(UserError::new(
            "--seat and --scope both name who holds the value: give one (a scope can name the seat)"
        )),
        (Some(s), None) => Ok(Some(cfg.seat_named(s)?.name.clone())),
        (None, Some(l)) => {
            let parts = parse_label(cfg, l)?;
            let s = find_scope(cfg, &parts)
                .ok_or_else(|| UserError::not_found(format!("no value is scoped to {l} yet")))?;
            Ok(Some(s.reference.clone()))
        }
        (None, None) => Ok(None),
    }
}

/// Who holds a value of the entry besides the shared one: seats and scope references (never the values).
pub fn held_by(e: &Entry, name: &str) -> Result<Vec<String>> {
    Ok(match e.kind {
        Kind::Placeholder => e.values.keys().cloned().collect(),
        Kind::Secret => {
            let prefix = format!("{name}@");
            index()?
                .iter()
                .filter_map(|a| a.strip_prefix(&prefix).map(str::to_string))
                .collect()
        }
        Kind::Connector => Vec::new(),
    })
}

/// The scope a label names, made (in the config, through `add`) when it is new: its reference.
pub fn scope_ref(
    cfg: &Config,
    label: &str,
    add: impl FnOnce(&Scope) -> Result<()>,
) -> Result<String> {
    let parts = parse_label(cfg, label)?;
    if let Some(s) = find_scope(cfg, &parts) {
        return Ok(s.reference.clone());
    }
    let (seat, project, env) = parts;
    let s = Scope {
        reference: new_ref(cfg),
        seat,
        project,
        env,
    };
    add(&s)?;
    Ok(s.reference)
}

/// A holder named in a change: a scope's reference as it is, or a seat's name (an alias becomes the name).
pub fn holder_checked(cfg: &Config, h: &str) -> Result<String> {
    if h.starts_with('#') {
        return cfg
            .scopes
            .iter()
            .find(|s| s.reference == h)
            .map(|s| s.reference.clone())
            .ok_or_else(|| UserError::not_found(format!("no scope '{h}'")).into());
    }
    Ok(cfg.seat_named(h)?.name.clone())
}

/// Whether a seat has a value of the entry in some scope that can apply to it (its own seat or any seat), though
/// none outside one: its sessions get it in those projects or environments only.
pub fn scoped_for(cfg: &Config, e: &Entry, name: &str, seat: &str) -> Result<bool> {
    let held = held_by(e, name)?;
    Ok(cfg
        .scopes
        .iter()
        .filter(|s| s.seat.as_deref().is_none_or(|x| x == seat))
        .any(|s| held.contains(&s.reference)))
}

/// A holder as people read it: a scope's label, a seat, or "shared".
pub fn holder_label(cfg: &Config, holder: Option<&str>) -> String {
    match holder {
        None => "shared".into(),
        Some(h) => cfg
            .scopes
            .iter()
            .find(|s| s.reference == h)
            .map(|s| label(cfg, s))
            .unwrap_or_else(|| format!("seat '{h}'")),
    }
}

/// The value one holder has, secrets included: what `reveal` shows the person at the keyboard.
pub fn reveal(cfg: &Config, name: &str, holder: Option<&str>) -> Result<Option<String>> {
    let e = cfg
        .vault
        .get(name)
        .ok_or_else(|| UserError::not_found(format!("no entry '{name}' in the vault")))?;
    Ok(match e.kind {
        Kind::Placeholder => match holder {
            Some(h) => e.values.get(h).cloned(),
            None => e.value.clone(),
        },
        Kind::Secret => fetch(name, holder)?,
        Kind::Connector => None,
    })
}

// ---- .env files ----

/// The `KEY=value` lines of a .env file, and the keys left out (an empty value, a name the vault won't take).
pub fn parse_dotenv(text: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().to_string();
        let v = v.trim();
        let v = if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            v[1..v.len() - 1]
                .replace("\\n", "\n")
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
        } else if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
            v[1..v.len() - 1].to_string()
        } else {
            // An unquoted value ends at a comment.
            v.split(" #").next().unwrap_or("").trim().to_string()
        };
        if v.is_empty() || !name_ok(&k) {
            skipped.push(k);
        } else {
            out.push((k, v));
        }
    }
    (out, skipped)
}

pub fn render_dotenv(pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    for (k, v) in pairs {
        let plain = v
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@,+=".contains(c));
        if plain {
            out.push_str(&format!("{k}={v}\n"));
        } else {
            let q = v
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            out.push_str(&format!("{k}=\"{q}\"\n"));
        }
    }
    out
}

/// What `seat vault pull` last wrote, by file: how it knows its own file from one of the user's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Pulled {
    digest: String,
    /// With secrets in it.
    all: bool,
}

fn pulled_file() -> PathBuf {
    vault_dir().join("pulled.json")
}

fn digest(data: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `seat vault pull`: the values a project's sessions get, as its `.env.local`. Placeholders only, unless `all`,
/// which writes secrets in plain text and so needs git to ignore the file. A file seatwise didn't write, or that was
/// changed since, is replaced only with `force`. Returns the file and how many it holds.
pub fn pull(
    cfg: &Config,
    dir: &std::path::Path,
    all: bool,
    force: bool,
) -> Result<(PathBuf, usize)> {
    let at = crate::folders::normalize(dir, &paths::home());
    let folder = crate::folders::folder_of(cfg, &at).ok_or_else(|| {
        let e = UserError::new(format!(
            "{} isn't in a configured project",
            paths::contract(dir)
        ));
        // A scratch workspace is no project, and the desktop app makes a new one for every session.
        if crate::folders::owner_of(cfg, &at).is_some() {
            e.resolution(
                "Pull in a project's folder: a desktop scratch workspace has no project values",
            )
        } else {
            e.resolution("Link it first: seat link <seat> <path>")
        }
    })?;
    let crate::config::Owner::Seat(seat) = folder.owner() else {
        bail!(UserError::new(format!(
            "project {} isn't one seat's, so it has no values of its own",
            folder.path
        )));
    };
    let root = paths::from_home(&folder.path);
    let file = root.join(".env.local");
    if all {
        let ignored = std::process::Command::new("git")
            .args(["check-ignore", "-q", ".env.local"])
            .current_dir(&root)
            .status()
            .is_ok_and(|s| s.success());
        if !ignored {
            bail!(
                UserError::new(format!(
                    "{} isn't ignored by git, and --all writes secrets into it",
                    paths::contract(&file)
                ))
                .resolution("Add .env.local to the project's .gitignore, or pull without --all")
            );
        }
    }
    let mut pairs = Vec::new();
    for (n, e) in of_seat(cfg, seat) {
        let wanted = match e.kind {
            Kind::Placeholder => true,
            Kind::Secret => all,
            Kind::Connector => false,
        };
        if wanted && let Some(v) = value_for(cfg, n, seat, Some(&root))? {
            pairs.push((n.to_string(), v));
        }
    }
    let head = format!(
        "# Written by `seat vault pull{}` for {seat}:{}:{}. Pull again to refresh it.\n",
        if all { " --all" } else { "" },
        project_name(cfg, &folder.path),
        env_of(folder)
    );
    let body = head + &render_dotenv(&pairs);
    if paths::is_link(&file) {
        bail!(
            UserError::new(format!(
                "{} is a link, and what it leads to isn't the project's file to replace",
                paths::contract(&file)
            ))
            .resolution("Replace the link with a file of its own, or remove it, then pull again")
        );
    }
    let record = pulled_file();
    let _held = store::lock(&record)?;
    let mut pulled: BTreeMap<String, Pulled> = store::read_json(&record)?.unwrap_or_default();
    let key = crate::folders::key_string(&file);
    if let Some(there) = store::read(&file)?
        && !force
        && there != body.as_bytes()
    {
        match pulled.get(&key).filter(|p| p.digest == digest(&there)) {
            None => bail!(
                UserError::new(format!(
                    "{} is there and isn't as seatwise last wrote it, so it was left alone",
                    paths::contract(&file)
                ))
                .resolution(
                    "Move what is yours in it elsewhere, or replace it: seat vault pull --force"
                )
            ),
            Some(p) if p.all && !all => bail!(
                UserError::new(format!(
                    "{} was pulled with --all; pulling without it would take the secrets out",
                    paths::contract(&file)
                ))
                .resolution("Refresh it with --all, or replace it: seat vault pull --force")
            ),
            Some(_) => {}
        }
    }
    // On record first: stopped in between, its own file is taken for the user's, never the other way round.
    pulled.insert(
        key,
        Pulled {
            digest: digest(body.as_bytes()),
            all,
        },
    );
    store::write_json(&record, &pulled)?;
    if all {
        store::write_private(&file, body)?;
    } else {
        store::write(&file, body)?;
    }
    Ok((file, pairs.len()))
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

/// A secret's shared value, for seatwise's own use (the Kuayle token); never for what an agent reads.
pub fn shared_secret(name: &str) -> Result<Option<String>> {
    fetch(name, None)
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

/// The secrets with a value held by one of `holders` (seats, or scope references), each with its holder.
pub fn secrets_of(holders: &[String]) -> Result<Vec<(String, String)>> {
    Ok(index()?
        .iter()
        .filter_map(|a| a.split_once('@'))
        .filter(|(_, h)| holders.iter().any(|x| x == h))
        .map(|(n, h)| (n.to_string(), h.to_string()))
        .collect())
}

/// Drop every secret value one of `holders` has: a seat that comes later under the same name is another one.
pub fn forget_all(holders: &[String]) -> Result<()> {
    for (name, holder) in secrets_of(holders)? {
        forget(&name, Some(&holder))?;
    }
    Ok(())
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

/// A seat's value of a placeholder or secret granted to it, in a folder: the most specific holder's (see
/// [`holders`]), else the shared one.
fn value_for(
    cfg: &Config,
    name: &str,
    seat: &str,
    cwd: Option<&std::path::Path>,
) -> Result<Option<String>> {
    let Some(e) = cfg.vault.get(name).filter(|e| granted(cfg, e, seat)) else {
        return Ok(None);
    };
    for h in holders(cfg, seat, cwd) {
        let v = match e.kind {
            Kind::Placeholder => e.values.get(&h).cloned(),
            Kind::Secret => fetch(name, Some(&h))?,
            Kind::Connector => return Ok(None),
        };
        if v.is_some() {
            return Ok(v);
        }
    }
    Ok(match e.kind {
        Kind::Placeholder => e.value.clone(),
        Kind::Secret => fetch(name, None)?,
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
            && let Ok(Some(v)) = value_for(cfg, &r, seat, None)
        {
            out = out.replace(&format!("${{{r}}}"), &v);
        }
    }
    out
}

/// `text` with every reference filled in for the seat, secrets included; refused when one is missing.
fn expand(cfg: &Config, seat: &str, text: &str) -> Result<String> {
    // A connector starts where its session runs: the values of that project and environment.
    let cwd = std::env::current_dir().ok();
    let mut out = text.to_string();
    for r in refs(text) {
        let v = value_for(cfg, &r, seat, cwd.as_deref())?.ok_or_else(|| {
            UserError::new(format!("seat '{seat}' has no value for ${{{r}}}")).resolution(format!(
                "Grant it and set one: seat tui (Vault tab), or seat vault set {r} --seat {seat}"
            ))
        })?;
        out = out.replace(&format!("${{{r}}}"), &v);
    }
    Ok(out)
}

/// What the seat's sessions in `cwd` get in their environment: the granted entries marked `export`.
pub fn session_env(
    cfg: &Config,
    seat: &str,
    cwd: &std::path::Path,
) -> Result<Vec<(String, String)>> {
    let mut env = Vec::new();
    for (n, e) in of_seat(cfg, seat) {
        if e.export
            && e.kind != Kind::Connector
            && let Some(v) = value_for(cfg, n, seat, Some(cwd))?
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
    let envs = environments(cfg);
    for f in &cfg.folders {
        if let Some(e) = &f.env
            && !envs.contains(e)
        {
            bail!(
                "folder {}: no environment '{e}'; the environments are {}",
                f.path,
                envs.join(", ")
            );
        }
    }
    let mut seen: Vec<(&str, Parts)> = Vec::new();
    for s in &cfg.scopes {
        let r = &s.reference;
        if !ref_ok(r) {
            bail!("scope '{r}': a reference is # and 3 to 8 lowercase letters or digits");
        }
        if s.seat.is_none() && s.project.is_none() && s.env.is_none() {
            bail!("scope '{r}' names no seat, project or environment");
        }
        if let Some(x) = &s.seat
            && cfg.seat(x).is_none()
        {
            bail!("scope '{r}': no seat '{x}'");
        }
        if let Some(p) = &s.project
            && !cfg.folders.iter().any(|f| f.path == *p)
        {
            bail!("scope '{r}': project '{p}' isn't a configured folder");
        }
        if let Some(e) = &s.env
            && !envs.contains(e)
        {
            bail!("scope '{r}': no environment '{e}'");
        }
        let parts = (s.seat.clone(), s.project.clone(), s.env.clone());
        if let Some((other, _)) = seen.iter().find(|(o, p)| *o == r || *p == parts) {
            bail!(
                "scopes '{other}' and '{r}' are the same (a reference or a seat, project and environment twice)"
            );
        }
        seen.push((r, parts));
    }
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
                    if cfg.seat(s).is_none() && !cfg.scopes.iter().any(|x| x.reference == *s) {
                        bail!("vault entry '{name}': values for unknown seat or scope '{s}'");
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
