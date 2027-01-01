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
            let (idx, owners, without) = (index()?, owners()?, without()?);
            let holders: std::collections::BTreeSet<&str> = idx
                .iter()
                .filter_map(|a| parts(a))
                .filter(|(n, ..)| *n == name)
                .map(|(_, h, _)| h)
                .collect();
            holders
                .into_iter()
                .filter(|h| matches!(slot(name, Some(h), &idx, &owners, &without), Slot::Here(a) if idx.contains(&a)))
                .map(String::from)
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
    /// Where it was being written: still there if that was cut off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<PathBuf>,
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
    if all && !ignored(&root, ".env.local")? {
        bail!(
            UserError::new(format!(
                "{} isn't ignored by git, and --all writes secrets into it",
                paths::contract(&file)
            ))
            .resolution("Add .env.local to the project's .gitignore, or pull without --all")
        );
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
    // What a pull that was killed left: on record, so it is seatwise's.
    if let Some(left) = pulled.get(&key).and_then(|p| p.staged.as_ref()) {
        match std::fs::remove_file(left) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("removing {}", paths::contract(left)));
            }
            _ => {}
        }
    }
    let there = store::read(&file)?;
    // It reads the same already. Whoever wrote it, there is nothing to do, and nothing to call seatwise's own.
    if !force
        && there.as_deref() == Some(body.as_bytes())
        && pulled
            .get(&key)
            .is_none_or(|p| p.digest != digest(body.as_bytes()))
    {
        return Ok((file, pairs.len()));
    }
    if let Some(there) = there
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
    let staged = if all { Some(staging(&root)?) } else { None };
    pulled.insert(
        key.clone(),
        Pulled {
            digest: digest(body.as_bytes()),
            all,
            staged: staged.clone(),
        },
    );
    store::write_json(&record, &pulled)?;
    if let Some(staged) = &staged {
        let put = store::write_private_from(&file, body, staged);
        // Written, or the name was somebody's file: either way there is nothing of seatwise's there to delete.
        let theirs = |e: &anyhow::Error| {
            e.root_cause()
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
        };
        if put.as_ref().map_or_else(theirs, |()| true) {
            if let Some(p) = pulled.get_mut(&key) {
                p.staged = None;
            }
            let forgot = store::write_json(&record, &pulled);
            if put.is_err() {
                forgot?;
            }
        }
        put.with_context(|| {
            "if the repository's git folder is on another drive, git has to ignore .env.local.seatwise.*.tmp next to \
             the file too"
        })?;
    } else {
        store::write(&file, body)?;
    }
    Ok((file, pairs.len()))
}

/// Whether git ignores `name` in `root`, asked of the repository `root` lies in, whatever the environment names.
fn ignored(root: &std::path::Path, name: &str) -> Result<bool> {
    Ok(crate::git::command(root)?
        .args(["check-ignore", "-q", name])
        .stderr(std::process::Stdio::null())
        .status()
        .context("running git")?
        .success())
}

/// Where secrets on their way into a project's `.env.local` are written first, under a name nothing else has. Killed
/// halfway, the file stays until the next pull: so it lies where git can't pick it up, next to its place if that is
/// ignored too, else in the git folder itself.
fn staging(root: &std::path::Path) -> Result<PathBuf> {
    let name = format!(".env.local.seatwise.{}.tmp", unique());
    if ignored(root, &name)? {
        return Ok(root.join(name));
    }
    let dir = crate::git::read(root, &["rev-parse", "--absolute-git-dir"])
        .context("git doesn't say where the repository's git folder is")?;
    Ok(PathBuf::from(dir).join(name))
}

/// A short text that isn't given out twice.
fn unique() -> String {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    crate::kept::tag(&format!(
        "{} {} {:?}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
    ))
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

/// The name of this data folder's items in the keychain, which all data folders share. A folder without one of its own
/// uses the plain name: the default folder, and any from before there were others.
fn service_file() -> PathBuf {
    vault_dir().join("keychain.json")
}

fn service() -> Result<String> {
    Ok(store::read_json(&service_file())?.unwrap_or_else(|| SERVICE.to_string()))
}

/// Decide on [`service`] at the first value stored in a data folder that isn't the default one, wherever that value
/// goes: the keychain may be used later.
fn name_service(idx: &[String]) -> Result<()> {
    if idx.is_empty() && !service_file().exists() && std::env::var_os("SEATWISE_DATA").is_some() {
        use sha2::{Digest as _, Sha256};
        let seed = format!(
            "{} {} {:?}",
            vault_dir().display(),
            std::process::id(),
            std::time::SystemTime::now()
        );
        let own: String = Sha256::digest(seed)
            .iter()
            .take(6)
            .map(|b| format!("{b:02x}"))
            .collect();
        store::write_json(&service_file(), &format!("{SERVICE}-{own}"))?;
    }
    Ok(())
}

/// Who set a seat's or scope's value, by account. Several configs can use one data folder, each with a seat of the same
/// name. What a config may read or delete goes by the account alone; this says where that config was.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Owner {
    config: String,
    /// Another one each time the value is set.
    rev: String,
}

type Owners = BTreeMap<String, Owner>;

fn owners_file() -> PathBuf {
    vault_dir().join("owners.json")
}

fn owners() -> Result<Owners> {
    Ok(store::read_json(&owners_file())?.unwrap_or_default())
}

/// By account of a config: the values, set with configs that are gone, that it said aren't its own (`seat vault
/// unset`). One that turns up later isn't among them.
type Without = BTreeMap<String, Vec<String>>;

fn without_file() -> PathBuf {
    vault_dir().join("without.json")
}

fn without() -> Result<Without> {
    Ok(match store::read_json(&without_file())? {
        // From an unreleased version, which didn't say which values: asked again.
        None | Some(serde_json::Value::Array(_)) => Without::new(),
        Some(v) => serde_json::from_value(v)
            .with_context(|| format!("{} is damaged", without_file().display()))?,
    })
}

/// The name and the holder in an account, and what stands for the config that set the value: nothing up to 0.21.1.
fn parts(account: &str) -> Option<(&str, &str, Option<&str>)> {
    let (name, rest) = account.split_once('@')?;
    Some(match rest.split_once('@') {
        Some((holder, config)) => (name, holder, Some(config)),
        None => (name, rest, None),
    })
}

/// The seats' and scopes' values set with 0.21.1 or before, which every config on this data folder has.
pub fn set_before() -> Result<Vec<String>> {
    Ok(index()?
        .iter()
        .filter_map(|a| match parts(a)? {
            (name, holder, None) => Some(format!("{name} ({holder})")),
            _ => None,
        })
        .collect())
}

/// Whether this data folder has values in the macOS keychain.
pub fn in_keychain() -> bool {
    keychain() && index().is_ok_and(|i| !i.is_empty())
}

/// Where this config finds a holder's value.
enum Slot {
    /// This account, whether or not a value is there.
    Here(String),
    /// This config has none, and one was set with a config that is gone (named, if that is on record): maybe this one
    /// under its old name.
    Lost(Option<String>),
}

/// What stands for the config in use in an account.
fn this_tag() -> String {
    crate::kept::tag(&crate::folders::key_string(&paths::config_file()))
}

/// The account this config keeps a holder's value under. The shared value has one for all configs.
fn own_account(name: &str, holder: Option<&str>) -> String {
    let plain = account(name, holder);
    match holder {
        Some(_) => format!("{plain}@{}", this_tag()),
        None => plain,
    }
}

/// This config's own value first; else one from before values were kept by config, which every config has.
fn slot(
    name: &str,
    holder: Option<&str>,
    idx: &[String],
    owners: &Owners,
    without: &Without,
) -> Slot {
    let own = own_account(name, holder);
    if holder.is_none() || idx.contains(&own) {
        return Slot::Here(own);
    }
    let plain = account(name, holder);
    match unclaimed(name, holder, idx, owners, without).first() {
        Some(a) => Slot::Lost(owners.get(*a).map(|o| o.config.clone())),
        None if idx.contains(&plain) => Slot::Here(plain),
        None => Slot::Here(own),
    }
}

/// The holder's values set with a config that is gone: this one could have been that, and hasn't said it wasn't.
fn unclaimed<'a>(
    name: &str,
    holder: Option<&str>,
    idx: &'a [String],
    owners: &Owners,
    without: &Without,
) -> Vec<&'a String> {
    let own = own_account(name, holder);
    let of_others = format!("{}@", account(name, holder));
    let not_mine = without.get(&own);
    idx.iter()
        .filter(|a| holder.is_some() && **a != own && a.starts_with(&of_others))
        .filter(|a| not_mine.is_none_or(|n| !n.contains(a)))
        .filter(|a| {
            owners
                .get(*a)
                .is_none_or(|o| crate::kept::config(&o.config) != crate::kept::Config::Another)
        })
        .collect()
}

/// The keychain prints a value with anything but plain characters in it as hex, which can't be told from a value that
/// is hex. So such a value is kept as hex of our own, marked.
const HEX: &str = "seatwise-hex:";

fn packed(value: &str) -> String {
    if value.bytes().all(|b| (0x20..0x7f).contains(&b)) && !value.starts_with(HEX) {
        return value.into();
    }
    let hex: String = value.bytes().map(|b| format!("{b:02x}")).collect();
    format!("{HEX}{hex}")
}

fn unpacked(kept: &str) -> Result<String> {
    let Some(hex) = kept.strip_prefix(HEX) else {
        return Ok(kept.into());
    };
    let bytes: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect();
    bytes
        .and_then(|b| String::from_utf8(b).ok())
        .context("a value in the keychain is damaged")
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
    let _held = store::lock(&index_file())?;
    // Everything that is on record is read before anything is changed.
    let mut idx = index()?;
    let owners = owners()?;
    let acct = own_account(name, seat);
    if cfg!(target_os = "macos") {
        name_service(&idx)?;
    }
    let service = service()?;
    // In the index, and whose it is, before it is stored: stopped in between, the value is said to be missing. The
    // other way round the shared one would be used in its place, and nothing would know of the stored one.
    let new = !idx.contains(&acct);
    if new {
        idx.push(acct.clone());
        save_index(idx.clone())?;
    }
    let stored = (|| {
        if seat.is_some() {
            let mut owners = owners.clone();
            let owner = Owner {
                config: crate::kept::this_config(),
                rev: unique(),
            };
            owners.insert(acct.clone(), owner);
            store::write_json(&owners_file(), &owners)?;
        }
        put(&service, &acct, value)
    })();
    if stored.is_err() {
        // The index first: what is in it and not stored is an error at every use.
        if new {
            idx.retain(|a| *a != acct);
            save_index(idx)?;
        }
        if seat.is_some() {
            store::write_json(&owners_file(), &owners)?;
        }
    }
    stored
}

/// `security -i` reads 4095 characters as one command and takes what follows for the next: a longer value would be
/// stored cut off, and the rest of it named in an error.
const KEYCHAIN_LINE: usize = 4094;

/// The line that has `security -i` store a value. As hex, so that nothing in it ends the line or an argument.
fn put_line(service: &str, acct: &str, value: &str) -> Result<String> {
    let hex: String = packed(value).bytes().map(|b| format!("{b:02x}")).collect();
    let line = format!("add-generic-password -U -s {service} -a {acct} -X {hex}");
    if line.len() > KEYCHAIN_LINE {
        bail!(
            UserError::new(
                "the value is too long for the keychain (about 2000 characters fit, 950 with line breaks or accents); \
                 not set"
            )
            .resolution(
                "Keep it in a file only you can read, and the file's path in the vault as a placeholder"
            )
        );
    }
    Ok(line)
}

fn put(service: &str, acct: &str, value: &str) -> Result<()> {
    if keychain() {
        // Through stdin, so the value is never on a command line.
        let line = put_line(service, acct, value)?;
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
            writeln!(stdin, "{line}")?;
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
        map.insert(acct.into(), value.into());
        write_file_store(&map)?;
    }
    Ok(())
}

/// A secret's value, read only where it is used (a connector starting, an exported variable). One that is on record but
/// not in its store is an error: another value must not take its place unsaid.
fn fetch(name: &str, seat: Option<&str>) -> Result<Option<String>> {
    let idx = index()?;
    let of = seat.map_or_else(|| "the shared".to_string(), |s| format!("{s}'s"));
    let flag = seat.map_or_else(String::new, |s| format!(" --seat {s}"));
    let acct = match slot(name, seat, &idx, &owners()?, &without()?) {
        Slot::Here(acct) => acct,
        // Not to be passed over for the shared value unsaid.
        Slot::Lost(config) => bail!(
            UserError::new(match config {
                Some(c) => format!(
                    "{of} value of {name} was set with the config {}, which isn't there now",
                    paths::contract(std::path::Path::new(&c))
                ),
                None => format!("{of} value of {name} was set with a config that isn't on record"),
            })
            .resolution(format!(
                "If that config is this one, moved, set the value again: seat vault set {name}{flag}. If not, say that \
                 this one has none of its own: seat vault unset {name}{flag}"
            ))
        ),
    };
    if !idx.contains(&acct) {
        return Ok(None);
    }
    let gone = || {
        UserError::new(format!("{of} value of {name} is on record, but {} doesn't have it", if keychain() { "the keychain" } else { "seatwise's own file" }))
            .resolution(format!(
                "Set it again (seat vault set {name}{flag}), or do without it (seat vault unset {name}{flag}). A value \
                 set with SEATWISE_NO_KEYCHAIN is only found with it, and the other way round"
            ))
    };
    if !keychain() {
        return match read_file_store()?.remove(&acct) {
            Some(v) => Ok(Some(v)),
            None => Err(gone().into()),
        };
    }
    let out = std::process::Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            &service()?,
            "-a",
            &acct,
            "-w",
        ])
        .output()
        .context("running security")?;
    if out.status.success() {
        let value = String::from_utf8_lossy(&out.stdout);
        unpacked(value.trim_end_matches('\n')).map(Some)
    } else if out.status.code() == Some(NOT_IN_KEYCHAIN) {
        Err(gone().into())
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

/// What [`forget`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forgot {
    Nothing,
    Value,
    /// The value, and an older one, from before values were kept by config, is used again.
    ValueOverOlder,
    /// Also the value from before values were kept by config: every config had it.
    Everyones,
    /// No value, but now it is on record that this config has none, and the one of a config that is gone isn't its own.
    NoneHere,
}

impl Forgot {
    /// One line about it, for the entry `name`.
    pub fn note(self, name: &str) -> String {
        match self {
            Forgot::Nothing => format!("{name}: had no such value"),
            Forgot::Value => format!("{name}: value removed"),
            Forgot::ValueOverOlder => format!(
                "{name}: value removed; an older one, set with seatwise 0.21.1 or before, is used again \
                 (--every-config removes that one too, for every config on this data folder)"
            ),
            Forgot::Everyones => format!(
                "{name}: value removed, for every config on this data folder: it was set with seatwise 0.21.1 or before"
            ),
            Forgot::NoneHere => format!(
                "{name}: nothing deleted. This config has no such value of its own, and from now on it uses what it \
                 would without the one another config set"
            ),
        }
    }
}

/// Drop this config's value. The one from before values were kept by config goes only with `every_config`: all of them
/// have it. Safe to repeat.
pub fn forget(name: &str, holder: Option<&str>, every_config: bool) -> Result<Forgot> {
    let _held = store::lock(&index_file())?;
    let idx = index()?;
    let (own, plain) = (own_account(name, holder), account(name, holder));
    let had = idx.contains(&own);
    // A value that may be this config's own under an old name isn't passed over for an older one unsaid: asked for
    // none, it has none, and that is on record first.
    let mut without = without()?;
    let lost: Vec<String> = unclaimed(name, holder, &idx, &owners()?, &without)
        .into_iter()
        .cloned()
        .collect();
    let none_here = !lost.is_empty();
    if none_here {
        without.entry(own.clone()).or_default().extend(lost);
        store::write_json(&without_file(), &without)?;
    }
    let older = own != plain && idx.contains(&plain);
    if had {
        drop_value(&own, idx)?;
        if older && every_config {
            drop_value(&plain, index()?)?;
            return Ok(Forgot::Everyones);
        }
        return Ok(if older {
            Forgot::ValueOverOlder
        } else {
            Forgot::Value
        });
    }
    if none_here {
        return Ok(Forgot::NoneHere);
    }
    if older && every_config {
        drop_value(&plain, idx)?;
        return Ok(Forgot::Everyones);
    }
    if older {
        bail!(
            UserError::new(format!(
                "nothing deleted: this config has no value of {name} of its own there. The one it uses was set with \
                 seatwise 0.21.1 or before, and every config on this data folder has it"
            ))
            .resolution("To delete it for all of them, run seat vault unset again with --every-config")
        );
    }
    Ok(Forgot::Nothing)
}

/// Delete the value of an account that is in the index `idx`. The caller holds the index's lock.
fn drop_value(acct: &str, mut idx: Vec<String>) -> Result<()> {
    let mut owners = owners()?;
    if keychain() {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", &service()?, "-a", acct])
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
        map.remove(acct);
        write_file_store(&map)?;
    }
    idx.retain(|a| *a != acct);
    save_index(idx)?;
    if owners.remove(acct).is_some() {
        store::write_json(&owners_file(), &owners)?;
    }
    Ok(())
}

/// Which config a stored value was set with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Whose {
    ThisConfig,
    AnotherConfig,
    /// Stored before seatwise kept that. Every config on the data folder has it.
    Unknown,
}

/// A stored value of a secret, by its holder (a seat, or a scope reference).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Held {
    pub name: String,
    pub holder: String,
    pub whose: Whose,
    account: String,
    /// Which setting of the value this is ([`Owner::rev`]).
    rev: Option<String>,
}

/// The `seat vault unset` that deletes a value.
pub fn unset_command(cfg: &Config, h: &Held) -> String {
    let whose = match cfg.scopes.iter().find(|s| s.reference == h.holder) {
        Some(s) => format!("--scope {}", crate::quote::typed(&label(cfg, s))),
        None => format!("--seat {}", h.holder),
    };
    format!("seat vault unset {} {whose}", h.name)
}

/// The names in `held`, each once, for a person.
pub fn names<'a>(held: impl IntoIterator<Item = &'a Held>) -> String {
    let names: std::collections::BTreeSet<&str> =
        held.into_iter().map(|h| h.name.as_str()).collect();
    names.into_iter().collect::<Vec<_>>().join(", ")
}

/// The secrets with a value held by one of `holders` (seats, or scope references).
pub fn secrets_of(holders: &[String]) -> Result<Vec<Held>> {
    let owners = owners()?;
    let mut out: Vec<Held> = index()?
        .iter()
        .filter(|a| parts(a).is_some_and(|(_, h, _)| holders.iter().any(|x| x == h)))
        .map(|a| held(a, &owners))
        .collect();
    out.sort();
    Ok(out)
}

/// The values that go with this config: its own, and with `alone` (no other config uses the data folder) every one.
pub fn secrets_here(alone: bool) -> Result<Vec<Held>> {
    let owners = owners()?;
    let mut out: Vec<Held> = index()?.iter().map(|a| held(a, &owners)).collect();
    out.retain(|h| alone || h.whose == Whose::ThisConfig);
    out.sort();
    Ok(out)
}

/// The configs on record as having set a value here.
pub fn configs() -> Result<Vec<String>> {
    Ok(owners()?.into_values().map(|o| o.config).collect())
}

/// The files `seat vault pull` wrote that are still there.
pub fn pulled_files() -> Result<Vec<PathBuf>> {
    let pulled: BTreeMap<PathBuf, Pulled> = store::read_json(&pulled_file())?.unwrap_or_default();
    // On record in the form that compares; asked for again as they are called.
    Ok(pulled
        .into_keys()
        .filter(|f| f.exists())
        .map(|f| dunce::canonicalize(&f).unwrap_or(f))
        .collect())
}

/// A shared value has no holder (an empty one here) and is every config's.
fn held(account: &str, owners: &Owners) -> Held {
    let (name, holder, config) = parts(account).unwrap_or((account, "", None));
    Held {
        name: name.into(),
        holder: holder.into(),
        whose: match config {
            Some(c) if c == this_tag() => Whose::ThisConfig,
            Some(_) => Whose::AnotherConfig,
            None => Whose::Unknown,
        },
        account: account.into(),
        rev: owners.get(account).map(|o| o.rev.clone()),
    }
}

/// Drop a value if it is still the one `h` was made of.
fn forget_held(h: &Held) -> Result<()> {
    let _held = store::lock(&index_file())?;
    let idx = index()?;
    if !idx.contains(&h.account) {
        return Ok(());
    }
    if held(&h.account, &owners()?) != *h {
        bail!("it was set again meanwhile");
    }
    drop_value(&h.account, idx)
}

/// Drop these values, all of them that can be and are as they were. An error names the ones still stored.
pub fn forget_all(held: &[Held]) -> Result<()> {
    let mut left = Vec::new();
    let mut why = String::new();
    for h in held {
        if let Err(e) = forget_held(h) {
            left.push(h);
            why = format!("{e:#}");
        }
    }
    if left.is_empty() {
        return Ok(());
    }
    bail!(
        "values of secrets are still stored: {} ({why})",
        names(left)
    )
}

/// Where a seat's value of an entry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    Own,
    Shared,
    Missing,
    /// Connectors have no value of their own.
    NotNeeded,
    /// The record of which values exist is damaged or cannot be read, or the value is of a config that isn't there.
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
            let (Ok(idx), Ok(owners), Ok(without)) = (index(), owners(), without()) else {
                return Has::Unreadable;
            };
            let slot = slot(name, seat, &idx, &owners, &without);
            if matches!(slot, Slot::Lost(_)) {
                return Has::Unreadable;
            }
            if seat.is_some() && matches!(&slot, Slot::Here(a) if idx.contains(a)) {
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

/// The seat's exported entries that would take the place of what a start sets after its checks: the agent's folder and
/// login, seatwise's own variables, and the home folder all of them are looked for in.
pub fn steering(cfg: &Config, seat: &str) -> Vec<String> {
    let steers = |name: &str| {
        let upper = name.to_ascii_uppercase();
        upper.starts_with("SEATWISE_")
            || ["HOME", "USERPROFILE", "CLAUDECODE"].contains(&upper.as_str())
            || crate::config::Agent::ALL
                .iter()
                .any(|a| upper == a.home_var() || !crate::launch::env_passes(&upper, *a, false))
    };
    of_seat(cfg, seat)
        .into_iter()
        .filter(|(n, e)| e.export && e.kind != Kind::Connector && steers(n))
        .map(|(n, _)| n.to_string())
        .collect()
}

/// What the seat's sessions in `cwd` get in their environment: the granted entries marked `export`.
pub fn session_env(
    cfg: &Config,
    seat: &str,
    cwd: &std::path::Path,
) -> Result<Vec<(String, String)>> {
    check_steering(cfg, seat)?;
    let mut env = Vec::new();
    for (n, e) in of_seat(cfg, seat) {
        if exported(e)
            && let Some(v) = value_for(cfg, n, seat, Some(cwd))?
        {
            env.push((n.to_string(), v));
        }
    }
    Ok(env)
}

/// The names of what [`session_env`] may add: no value is looked up, so some may have none.
pub fn session_names<'a>(cfg: &'a Config, seat: &str) -> Result<Vec<&'a str>> {
    check_steering(cfg, seat)?;
    Ok(of_seat(cfg, seat)
        .into_iter()
        .filter(|(_, e)| exported(e))
        .map(|(n, _)| n)
        .collect())
}

fn exported(e: &Entry) -> bool {
    e.export && e.kind != Kind::Connector
}

fn check_steering(cfg: &Config, seat: &str) -> Result<()> {
    if let Some(n) = steering(cfg, seat).first() {
        bail!(
            UserError::new(format!(
                "vault entry '{n}' is exported to seat '{seat}', and that variable decides which account, config or \
                 folder a session works with; not started"
            ))
            .resolution(format!(
                "Give the entry another name, or turn its export off (export = false under [vault.{n}])"
            ))
        );
    }
    Ok(())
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
    fn a_value_comes_back_from_the_keychain_as_it_went_in() {
        for v in [
            "plain",
            "a\tb",
            "é",
            "line\nline\n",
            "6869",
            "seatwise-hex:6869",
            "",
        ] {
            let kept = packed(v);
            assert!(kept.bytes().all(|b| (0x20..0x7f).contains(&b)), "{kept}");
            assert_eq!(unpacked(&kept).unwrap(), v);
        }
        assert_eq!(packed("plain"), "plain");
        assert!(unpacked("seatwise-hex:6").is_ok() && unpacked("seatwise-hex:zz").is_err());
    }

    #[test]
    fn a_value_the_keychain_tool_would_cut_off_is_refused() {
        for unit in ["Q", "QQQQ\n"] {
            let mut fits = 0;
            for n in 1..3000 {
                match put_line("seatwise", "NAME", &unit.repeat(n)) {
                    // What `security -i` takes for one command.
                    Ok(line) => {
                        assert!(line.len() < 4095, "{n}: {}", line.len());
                        fits = n;
                    }
                    Err(e) => {
                        let e = format!("{e:#}");
                        assert!(
                            e.contains("too long") && !e.contains(unit.trim_end()),
                            "{e}"
                        );
                    }
                }
            }
            assert!(fits * unit.len() > 900, "{fits}");
        }
    }

    #[test]
    fn secrets_on_their_way_into_a_project_lie_where_git_ignores_them() {
        let t = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(t.path()).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(root.join(".gitignore"), ".env.local\n").unwrap();
        let at = staging(&root).unwrap();
        assert!(at.starts_with(root.join(".git")), "{}", at.display());
        std::fs::write(root.join(".gitignore"), ".env*\n").unwrap();
        let at = staging(&root).unwrap();
        assert_eq!(at.parent(), Some(root.as_path()));
        assert_ne!(staging(&root).unwrap(), at);
    }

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
