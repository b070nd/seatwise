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
use crate::config::{Agent, Seat};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;

/// What the desktop app says of its account to the Code session this process belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    account: Option<String>,
    pub org: Option<String>,
    pub email: Option<String>,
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
    account: Option<String>,
    org: Option<String>,
    /// The last session that was told of a difference.
    #[serde(default)]
    warned: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    Same,
    Different,
    /// Why it can't be said.
    Unknown(String),
}

impl Match {
    pub fn as_str(&self) -> &'static str {
        match self {
            Match::Same => "same",
            Match::Different => "different",
            Match::Unknown(_) => "unknown",
        }
    }

    /// For one line about `seat`, after "the desktop app ...".
    pub fn text(&self, seat: &Seat) -> String {
        match self {
            Match::Same => "is on the same account".into(),
            Match::Different => format!(
                "is signed in with another account than the command line: `seat login {} --desktop` signs both in",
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
        Match::Different
    } else if pairs.iter().all(|p| same(p) == Some(true)) {
        Match::Same
    } else {
        Match::Unknown("one of them doesn't say which account it is on".into())
    }
}

/// The desktop app's account against `account`, the command line's. `None` when there is no desktop app to compare: a
/// Codex seat, or one whose app has no data yet.
pub fn state(seat: &Seat, account: Option<&Account>) -> Option<Match> {
    if seat.agent != Agent::Claude {
        return None;
    }
    let data = data_dir_or_default(seat);
    match data.try_exists() {
        Ok(false) => return None,
        Ok(true) => {}
        Err(e) => return Some(Match::Unknown(format!("its data can't be read ({e})"))),
    }
    Some(match crate::store::read_json::<Seen>(&file(&seat.name)) {
        Ok(Some(seen)) if seen.data == data => compare(&seen, account),
        Ok(_) => Match::Unknown("it shows with the next prompt in its Code tab".into()),
        Err(e) => Match::Unknown(format!("{e:#}")),
    })
}

/// Called at each prompt: keep which account the desktop app is on, when this is one of its sessions on `seat`. Returns
/// what to tell the person, once a session, when the command line is on another.
pub fn note(seat: &Seat, told: &Told, session: Option<&str>) -> Option<String> {
    // An app opened from the Dock can run a seat's sessions with another data folder than the seat's.
    let own = std::env::var("SEATWISE_SEAT").is_ok_and(|s| s == seat.name);
    if seat.agent != Agent::Claude || !(own || data_dir(seat).is_none()) {
        return None;
    }
    let path = file(&seat.name);
    let before = crate::store::read_json::<Seen>(&path).ok().flatten();
    let mut seen = Seen {
        data: data_dir_or_default(seat),
        account: mark(told.account.as_deref()),
        org: mark(told.org.as_deref()),
        warned: before.as_ref().and_then(|b| b.warned.clone()),
    };
    // An account file that can't be read is no other account.
    let account = crate::claude::account(seat).ok().flatten();
    let state = compare(&seen, account.as_ref());
    let session = session.map(str::to_string);
    let tell = state == Match::Different && (session.is_none() || seen.warned != session);
    if state == Match::Different {
        seen.warned = session;
    } else {
        seen.warned = None;
    }
    if before.as_ref() != Some(&seen)
        && let Err(e) = crate::store::write_json(&path, &seen)
    {
        crate::runlog::hook_event(&format!("desktop login of seat={}: {e:#}", seat.name));
    }
    tell.then(|| {
        format!(
            "seat '{}': the desktop app {}.",
            seat.name,
            state.text(seat)
        )
    })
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
