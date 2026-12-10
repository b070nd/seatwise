//! A seat's settings file: Claude Code's `settings.json` (Codex: `hooks.json`, which holds its hooks). Every change
//! seatwise makes to one goes through here: read strictly, changed under a lock, written only when something changed,
//! and accepted as not drift (`sync::accept`).
//!
//! A feature that keeps values in the file ([`own`]) says what it wants there and hands in what it wrote last time;
//! this module takes the last write back (a value changed since stays the user's), merges what is wanted, and hands
//! back what it now wrote, with what was in those places before, for the feature to keep on record. With nothing
//! wanted, the same call takes everything back.

use crate::config::{Config, Seat};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The seat's settings file. For a Claude Code seat, `settings.json` in its config folder.
pub fn file(seat: &Seat) -> PathBuf {
    seat.hooks_file()
}

/// A settings file: `{}` only when it is missing. One that can't be read, isn't JSON or isn't a JSON object is an
/// error that names it, and is left as it is.
pub fn read(path: &Path) -> Result<Value> {
    let v = crate::store::read_settings(path)?;
    if !v.is_object() {
        bail!("{} is not a JSON object; fix it first", path.display());
    }
    Ok(v)
}

/// The sole right to change a seat's settings file, among seatwise processes. The lock file is kept in seatwise's
/// own data folder, not next to the settings: the agent would not honour it.
fn lock(path: &Path) -> Result<crate::store::Lock> {
    let name: String = Sha256::digest(path.as_os_str().as_encoded_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    // Unit tests run without a data folder of their own: keep their locks out of the user's.
    let dir = if cfg!(test) {
        std::env::temp_dir().join("seatwise-test-settings-locks")
    } else {
        crate::paths::data_dir().join("settings")
    };
    crate::store::lock(&dir.join(name))
}

/// Change a seat's settings file and keep everything else in it. A missing file is only made when `create` is set.
/// The file is written only if `change` changed something; returns whether it did.
pub fn edit(
    cfg: &Config,
    seat: &Seat,
    create: bool,
    change: impl FnOnce(&mut Value) -> Result<()>,
) -> Result<bool> {
    let path = file(seat);
    if !create && matches!(path.try_exists(), Ok(false)) {
        return Ok(false);
    }
    let _lock = lock(&path)?;
    let mut settings = read(&path)?;
    let before = settings.clone();
    change(&mut settings)?;
    let changed = settings != before;
    if changed {
        crate::store::write_json(&path, &settings)?;
        crate::sync::accept(seat, &cfg.track)?; // our own change is not drift
    }
    Ok(changed)
}

/// One write by seatwise into a settings file: what it put in, and what was in those places before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Write {
    pub added: Value,
    #[serde(default)]
    pub before: Value,
}

/// Keep `want` in a seat's settings file, taking back `writes` (what the feature wrote before, newest first). With
/// `want` null, only takes back. `save` puts the writes on record: before the file is written, the new one together
/// with the old ones (a change cut short can still be taken back), then the new one alone. Returns the writes now on
/// record and whether the file changed.
pub fn own(
    cfg: &Config,
    seat: &Seat,
    writes: &[Write],
    want: &Value,
    save: impl FnMut(&[Write]) -> Result<()>,
) -> Result<(Vec<Write>, bool)> {
    let path = file(seat);
    let _lock = lock(&path)?;
    let out = own_in(&path, writes, want, save)?;
    if out.1 {
        crate::sync::accept(seat, &cfg.track)?; // our own change is not drift
    }
    Ok(out)
}

/// [`own`] for any settings file, without its lock: the caller holds one.
pub(crate) fn own_in(
    path: &Path,
    writes: &[Write],
    want: &Value,
    mut save: impl FnMut(&[Write]) -> Result<()>,
) -> Result<(Vec<Write>, bool)> {
    let now = read(path)?;
    let mut base = now.clone();
    take_back(&mut base, writes);
    let added = missing(&base, want);
    let mut settings = base.clone();
    add(&mut settings, want);
    let mine: Vec<Write> = if added.is_null() {
        Vec::new()
    } else {
        vec![Write {
            before: before_of(&base, &added),
            added,
        }]
    };
    let changed = settings != now;
    if changed {
        let pending: Vec<Write> = mine
            .iter()
            .chain(writes.iter().filter(|w| !mine.contains(w)))
            .cloned()
            .collect();
        save(&pending)?;
        crate::store::write_json(path, &settings)?;
    }
    if changed || mine != writes {
        save(&mine)?;
    }
    Ok((mine, changed))
}

/// Merge `add` into `into`: objects key by key at every level, everything else (lists too) replaced. Hooks are never
/// touched. How a profile or preset goes over a session's settings.
pub fn merge(into: &mut Value, add: &Value) {
    if !into.is_object() {
        *into = json!({});
    }
    let (Some(dst), Some(src)) = (into.as_object_mut(), add.as_object()) else {
        return;
    };
    for (k, v) in src {
        if k == "hooks" {
            continue;
        }
        match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => merge_at(old, v),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// [`merge`] below the top level, where a key named `hooks` is just a key.
fn merge_at(into: &mut Value, add: &Value) {
    let (Some(dst), Some(src)) = (into.as_object_mut(), add.as_object()) else {
        return;
    };
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => merge_at(old, v),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Add `add` to `into`: objects merged, list items added once (as Claude Code combines lists across layers), other
/// values replaced.
pub fn add(into: &mut Value, add: &Value) {
    if !into.is_object() {
        *into = json!({});
    }
    let (Some(dst), Some(src)) = (into.as_object_mut(), add.as_object()) else {
        return;
    };
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(old @ Value::Object(_)), Value::Object(_)) => self::add(old, v),
            (Some(Value::Array(old)), Value::Array(items)) => {
                for i in items {
                    if !old.contains(i) {
                        old.push(i.clone());
                    }
                }
            }
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// What `add(have, want)` would put in that isn't there yet: what seatwise records as its own.
pub fn missing(have: &Value, want: &Value) -> Value {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => {
            let mut out = serde_json::Map::new();
            for (k, v) in w {
                let m = match h.get(k) {
                    Some(x) => missing(x, v),
                    None => v.clone(),
                };
                if !m.is_null() {
                    out.insert(k.clone(), m);
                }
            }
            if out.is_empty() {
                Value::Null
            } else {
                Value::Object(out)
            }
        }
        (Value::Array(h), Value::Array(w)) => {
            let new: Vec<Value> = w.iter().filter(|i| !h.contains(i)).cloned().collect();
            if new.is_empty() {
                Value::Null
            } else {
                Value::Array(new)
            }
        }
        _ if have == want => Value::Null,
        _ => want.clone(),
    }
}

/// Whether everything in `want` is in `have`, a list's items among others.
pub fn holds(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::Object(h), Value::Object(w)) => {
            w.iter().all(|(k, v)| h.get(k).is_some_and(|x| holds(x, v)))
        }
        (Value::Array(h), Value::Array(w)) => w.iter().all(|i| h.contains(i)),
        _ => have == want,
    }
}

/// What `have` holds in the places `added` is about to change.
fn before_of(have: &Value, added: &Value) -> Value {
    let (Some(h), Some(a)) = (have.as_object(), added.as_object()) else {
        return have.clone();
    };
    a.iter()
        .filter_map(|(k, v)| h.get(k).map(|x| (k.clone(), before_of(x, v))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Undo writes, newest first. A value changed since stays as it is; one as written gets back what was there before.
pub fn take_back(settings: &mut Value, writes: &[Write]) {
    for w in writes {
        undo(settings, &w.added, &w.before);
    }
}

fn undo(from: &mut Value, added: &Value, before: &Value) {
    let (Some(dst), Some(src)) = (from.as_object_mut(), added.as_object()) else {
        return;
    };
    for (k, a) in src {
        let was = before.get(k);
        let Some(now) = dst.get_mut(k) else {
            continue;
        };
        match (now, a) {
            (now @ Value::Object(_), Value::Object(_)) if was.is_none_or(Value::is_object) => {
                undo(now, a, was.unwrap_or(&Value::Null));
                if was.is_none() && now.as_object().is_some_and(|o| o.is_empty()) {
                    dst.remove(k);
                }
            }
            (Value::Array(now), Value::Array(items)) if was.is_none_or(Value::is_array) => {
                now.retain(|i| !items.contains(i));
                if was.is_none() && now.is_empty() {
                    dst.remove(k);
                }
            }
            (now, a) if now == a => match was {
                Some(v) => *now = v.clone(),
                None => {
                    dst.remove(k);
                }
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_and_take_back_leave_the_users_own_settings() {
        let mut s = json!({
            "model": "x",
            "sandbox": { "enabled": false, "network": { "allowedDomains": ["github.com"] } },
            "permissions": { "deny": ["Bash(rm *)"] },
        });
        let before = s.clone();
        let ours = json!({
            "sandbox": { "enabled": true, "filesystem": { "denyWrite": ["/h"] } },
            "permissions": { "deny": ["Edit", "Bash(rm *)"] },
        });
        let added = missing(&s, &ours);
        let w = Write {
            before: before_of(&s, &added),
            added,
        };
        add(&mut s, &ours);
        assert!(holds(&s, &ours));
        assert_eq!(s["permissions"]["deny"], json!(["Bash(rm *)", "Edit"]));
        // The user's own deny rule was there first, so it isn't seatwise's to take back; their `enabled` comes back.
        take_back(&mut s, &[w]);
        assert_eq!(s, before);
    }

    #[test]
    fn a_value_changed_since_stays() {
        let mut s = json!({ "autoCompactWindow": 900000 });
        let w = Write {
            added: json!({ "autoCompactWindow": 150000 }),
            before: json!({ "autoCompactWindow": 900000 }),
        };
        s["autoCompactWindow"] = json!(300000);
        take_back(&mut s, std::slice::from_ref(&w));
        assert_eq!(s, json!({ "autoCompactWindow": 300000 }));
        s["autoCompactWindow"] = json!(150000);
        take_back(&mut s, &[w]);
        assert_eq!(s, json!({ "autoCompactWindow": 900000 }));
    }

    #[test]
    fn merge_keeps_hooks_and_other_keys_at_every_level() {
        let mut s = json!({
            "env": { "MINE": "1", "CLAUDE_CODE_SUBAGENT_MODEL": "x" },
            "permissions": { "allow": ["Read"], "ask": ["Bash"] },
            "hooks": { "PreToolUse": [] },
            "theme": "dark"
        });
        merge(
            &mut s,
            &json!({
                "env": { "CLAUDE_CODE_SUBAGENT_MODEL": "haiku" },
                "permissions": { "allow": ["Edit"] },
                "hooks": {},
                "sandbox": { "network": { "hooks": 1 } }
            }),
        );
        assert_eq!(
            s["env"],
            json!({ "MINE": "1", "CLAUDE_CODE_SUBAGENT_MODEL": "haiku" })
        );
        assert_eq!(
            s["permissions"],
            json!({ "allow": ["Edit"], "ask": ["Bash"] })
        );
        assert_eq!(s["hooks"], json!({ "PreToolUse": [] }));
        assert_eq!(
            s["sandbox"]["network"]["hooks"], 1,
            "only the top-level hooks are left alone"
        );
        assert_eq!(s["theme"], "dark");
    }

    #[test]
    fn own_writes_on_record_first_and_takes_back_with_nothing_wanted() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("settings.json");
        std::fs::write(&path, r#"{"model":"opus","autoCompactWindow":900000}"#).unwrap();
        let mut saved: Vec<Vec<Write>> = Vec::new();
        let want = json!({ "autoCompactWindow": 150000 });
        let (w, changed) = own_in(&path, &[], &want, |w| {
            saved.push(w.to_vec());
            Ok(())
        })
        .unwrap();
        assert!(changed);
        assert_eq!(saved.len(), 2, "on record before and after the write");
        assert_eq!(w[0].before, json!({ "autoCompactWindow": 900000 }));
        let (again, changed) = own_in(&path, &w, &want, |_| panic!("nothing to save")).unwrap();
        assert!(!changed);
        assert_eq!(again, w);
        let (none, changed) = own_in(&path, &w, &Value::Null, |_| Ok(())).unwrap();
        assert!(changed && none.is_empty());
        let s: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(s, json!({ "model": "opus", "autoCompactWindow": 900000 }));
    }

    #[test]
    fn a_file_that_is_not_an_object_is_refused_and_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("settings.json");
        std::fs::write(&path, "[1]").unwrap();
        let e = own_in(&path, &[], &json!({ "a": 1 }), |_| Ok(())).unwrap_err();
        assert!(e.to_string().contains("not a JSON object"), "{e}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[1]");
    }
}
