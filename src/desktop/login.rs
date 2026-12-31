//! Whether a seat's desktop app is signed in with the seat's command-line account.
//!
//! The two sign in separately, and neither can take over the other's login. But the desktop app tells its Code
//! sessions which account it is on, so the prompt hook of such a session keeps a mark of it. A mark is a digest: it
//! names nobody and holds nothing of the login. It is compared with the account the command line has now.
//!
//! The record is a cache: only what is said rests on it, never what is allowed. A damaged one says nothing and is
//! replaced at the next prompt.

use super::{data_dir, data_dir_or_default};
use crate::claude::Account;
use crate::config::{Agent, Config, Seat};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};

/// What the desktop app says of its account to the Code session this process belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    account: Option<String>,
    pub org: Option<String>,
    pub email: Option<String>,
}

impl Told {
    /// Whether the app is known to be on `account`, by the account's own id.
    pub fn is(&self, account: &Account) -> bool {
        self.account
            .as_deref()
            .zip(account.account_uuid.as_deref())
            .is_some_and(|(app, cli)| app.eq_ignore_ascii_case(cli))
    }
}

/// `None` outside a Code session of the desktop app.
pub fn told() -> Option<Told> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    (var("CLAUDE_CODE_ENTRYPOINT")? == "claude-desktop").then(|| Told {
        account: var("CLAUDE_CODE_ACCOUNT_UUID"),
        org: var("CLAUDE_CODE_ORGANIZATION_UUID"),
        email: var("CLAUDE_CODE_USER_EMAIL"),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    /// The app's data folder, which holds the login this is about.
    data: PathBuf,
    /// Which folder of that name: one that was replaced holds another login.
    #[serde(default)]
    folder: Option<String>,
    account: Option<String>,
    org: Option<String>,
    /// When the app said so. It can be signed in anew at any time after.
    #[serde(default)]
    at: u64,
    /// The latest sessions that were told of a difference.
    #[serde(default)]
    told: Vec<String>,
}

/// How many sessions are remembered as told.
const TOLD: usize = 50;

/// A folder itself, whatever it is called: its number, which can be given out again, and when it was made.
fn folder_id(dir: &Path) -> Option<String> {
    let meta = std::fs::metadata(dir).ok()?;
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let number = 0;
    let made = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(format!("{number}-{made}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    /// With when it was seen.
    Same(u64),
    Different(u64),
    /// Why it can't be said.
    Unknown(String),
}

impl Match {
    pub fn as_str(&self) -> &'static str {
        match self {
            Match::Same(_) => "same",
            Match::Different(_) => "different",
            Match::Unknown(_) => "unknown",
        }
    }

    /// When the app last said which account it is on.
    pub fn seen(&self) -> Option<u64> {
        match self {
            Match::Same(at) | Match::Different(at) => Some(*at),
            Match::Unknown(_) => None,
        }
    }

    /// For one line about `seat`, after "the desktop app ...".
    pub fn text(&self, seat: &Seat) -> String {
        match self {
            Match::Same(at) => format!(
                "was on the same account at its last prompt ({})",
                crate::board::ago(*at)
            ),
            Match::Different(at) => format!(
                "was signed in with another account than the command line at its last prompt ({}): `seat login {} \
                 --desktop` goes through both logins",
                crate::board::ago(*at),
                seat.name
            ),
            Match::Unknown(why) => format!("may be on another account: {why}"),
        }
    }
}

fn file(seat: &str) -> PathBuf {
    crate::paths::data_dir()
        .join("desktop-login")
        .join(format!("{seat}.json"))
}

fn mark(id: Option<&str>) -> Option<String> {
    let digest = Sha256::digest(id?.to_ascii_lowercase().as_bytes());
    Some(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

fn compare(seen: &Seen, account: Option<&Account>) -> Match {
    let Some(a) = account else {
        return Match::Unknown("the command line is signed out".into());
    };
    let pairs = [
        (&seen.account, mark(a.account_uuid.as_deref())),
        (&seen.org, mark(a.org_uuid.as_deref())),
    ];
    let same = |(app, cli): &(&Option<String>, Option<String>)| {
        app.as_ref().zip(cli.as_ref()).map(|(x, y)| x == y)
    };
    if pairs.iter().any(|p| same(p) == Some(false)) {
        Match::Different(seen.at)
    } else if pairs.iter().all(|p| same(p) == Some(true)) {
        Match::Same(seen.at)
    } else {
        Match::Unknown("one of them doesn't say which account it is on".into())
    }
}

/// The desktop app's account against `account`, the command line's. `None` when there is no desktop app to compare: a
/// Codex seat, or one whose app has no data yet.
pub fn state(cfg: &Config, seat: &Seat, account: Option<&Account>) -> Option<Match> {
    if seat.agent != Agent::Claude {
        return None;
    }
    let data = data_dir_or_default(seat);
    match data.try_exists() {
        Ok(false) => return None,
        Ok(true) => {}
        Err(e) => return Some(Match::Unknown(format!("its data can't be read ({e})"))),
    }
    if let Some(other) = super::shares_data(cfg, seat) {
        return Some(Match::Unknown(format!(
            "it has one data folder with seat '{}'",
            other.name
        )));
    }
    let folder = folder_id(&data);
    Some(match crate::store::read_json::<Seen>(&file(&seat.name)) {
        // One from before the time was kept says nothing about now.
        Ok(Some(seen))
            if seen.data == data && seen.at > 0 && folder.is_some() && seen.folder == folder =>
        {
            compare(&seen, account)
        }
        Ok(_) => Match::Unknown("it shows with the next prompt in its Code tab".into()),
        Err(e) => Match::Unknown(format!("{e:#}")),
    })
}

/// Called at each prompt: keep which account the desktop app is on, when this is one of its sessions on `seat`. Returns
/// what to tell the person when the command line is on another and `session` wasn't told yet: [`told_of`] once it is.
pub fn note(cfg: &Config, seat: &Seat, told: &Told, session: Option<&str>) -> Option<String> {
    // An app opened from the Dock can run a seat's sessions with another data folder than the seat's.
    let own = std::env::var("SEATWISE_SEAT").is_ok_and(|s| s == seat.name);
    if seat.agent != Agent::Claude
        || !(own || data_dir(seat).is_none())
        || super::shares_data(cfg, seat).is_some()
    {
        return None;
    }
    let data = data_dir_or_default(seat);
    // An account file that can't be read is no other account.
    let account = crate::claude::account(seat).ok().flatten();
    let mut tell = false;
    change(seat, |seen| {
        *seen = Seen {
            folder: folder_id(&data),
            data,
            account: mark(told.account.as_deref()),
            org: mark(told.org.as_deref()),
            at: crate::board::now(),
            told: std::mem::take(&mut seen.told),
        };
        if matches!(compare(seen, account.as_ref()), Match::Different(_)) {
            tell = session.is_none_or(|s| !seen.told.iter().any(|t| t == s));
        } else {
            seen.told.clear();
        }
    });
    tell.then(|| {
        format!(
            "seat '{0}': the desktop app is signed in with another account than the command line: `seat login {0} \
             --desktop` goes through both logins.",
            seat.name
        )
    })
}

/// `session` was shown what [`note`] returned.
pub fn told_of(seat: &Seat, session: &str) {
    change(seat, |seen| {
        seen.told.retain(|s| s != session);
        seen.told.push(session.to_string());
        let extra = seen.told.len().saturating_sub(TOLD);
        seen.told.drain(..extra);
    });
}

/// Change the record, with prompts of other sessions kept out. A prompt never fails for it.
fn change(seat: &Seat, f: impl FnOnce(&mut Seen)) {
    let path = file(&seat.name);
    let held = crate::store::lock(&path);
    let mut seen = crate::store::read_json::<Seen>(&path)
        .ok()
        .flatten()
        .unwrap_or_default();
    f(&mut seen);
    let done = held.and_then(|_held| crate::store::write_json(&path, &seen));
    if let Err(e) = done {
        crate::runlog::hook_event(&format!("desktop login of seat={}: {e:#}", seat.name));
    }
}

/// Drop what is kept of a removed seat's desktop login.
pub fn forget(seat: &str) -> Result<()> {
    let path = file(seat);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(anyhow::Error::new(e).context(format!("removing {}", path.display())))
        }
        _ => Ok(()),
    }
}
