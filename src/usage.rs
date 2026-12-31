//! `seat usage`: how much of each seat's rate limits (5-hour and weekly windows) is used.
//!
//! This reads the seat's own Claude Code login (`.credentials.json`, or on macOS the keychain item Claude Code
//! keeps for that config folder) and asks the same endpoint Claude Code's `/usage` uses. That endpoint is not
//! documented and may change. The token is only sent to that endpoint, never shown or stored, and never
//! refreshed: refreshing would rotate it and could sign Claude Code out.

use crate::config::Seat;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

const ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// As the endpoint names it, e.g. `five_hour`, `seven_day`, `seven_day_opus`.
    pub name: String,
    /// Percent used.
    pub utilization: f64,
    pub resets_at: Option<String>,
}

impl Window {
    /// Its reset is past, so the percentage belongs to a window that has ended.
    pub fn is_over(&self, now: i64) -> bool {
        self.resets_at
            .as_deref()
            .and_then(epoch)
            .is_some_and(|at| at <= now)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub windows: Vec<Window>,
}

impl Usage {
    /// Every top-level object with a numeric `utilization`.
    pub fn parse(v: &Value) -> Usage {
        let mut windows: Vec<Window> = v
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, w)| {
                Some(Window {
                    name: name.clone(),
                    utilization: w.get("utilization")?.as_f64()?,
                    resets_at: w.get("resets_at").and_then(Value::as_str).map(Into::into),
                })
            })
            .collect();
        windows.sort_by_key(|w| (!w.name.starts_with("five"), w.name.clone()));
        Usage { windows }
    }

    /// The fullest weekly window.
    pub fn weekly(&self) -> Option<f64> {
        self.windows
            .iter()
            .filter(|w| w.name.starts_with("seven_day"))
            .map(|w| w.utilization)
            .reduce(f64::max)
    }
}

/// `5h`, `7d`, `7d opus`, ...
pub fn window_label(name: &str) -> String {
    let rest = name
        .strip_prefix("five_hour")
        .map(|r| ("5h", r))
        .or_else(|| name.strip_prefix("seven_day").map(|r| ("7d", r)));
    match rest {
        Some((head, tail)) => format!("{head}{}", tail.replace('_', " ")),
        None => name.replace('_', " "),
    }
}

/// The keychain item Claude Code uses for a config folder: plain for the default location, else suffixed with
/// the first 8 hex digits of the SHA-256 of the folder's path.
pub fn keychain_service(seat: &Seat) -> String {
    keychain_service_for(&seat.config_dir(), seat.is_default_location())
}

/// [`keychain_service`] for any config folder.
pub fn keychain_service_for(dir: &std::path::Path, default_location: bool) -> String {
    if default_location {
        return "Claude Code-credentials".into();
    }
    let hash = Sha256::digest(dir.display().to_string().as_bytes());
    let hex: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("Claude Code-credentials-{hex}")
}

/// Whether a keychain item exists (macOS). Only its existence is asked for: the secret is never read, so the
/// keychain doesn't prompt. Always false elsewhere; an error when the keychain gives no answer.
fn keychain_item(service: &str) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        // errSecItemNotFound, as `security` exits with it.
        const NOT_FOUND: i32 = 44;
        if std::env::var_os("SEATWISE_NO_KEYCHAIN").is_some() {
            return Ok(false);
        }
        let status = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .context("asking the keychain")?;
        match status.code() {
            Some(0) => Ok(true),
            Some(NOT_FOUND) => Ok(false),
            _ => bail!("the keychain gave no answer ({status})"),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = service;
        Ok(false)
    }
}

pub fn keychain_has(service: &str) -> bool {
    keychain_item(service).unwrap_or(false)
}

/// Whether a Claude Code seat has a login stored: `.credentials.json` with an OAuth login, or on macOS the keychain
/// item Claude Code keeps for the seat's config folder. `.claude.json` keeps the account after a logout or when
/// the login lives elsewhere, so it alone doesn't say the seat is signed in. Nor does this say the login still works:
/// it can have ended or been revoked. An error when a place it could be in can't be read.
pub fn stored_login(seat: &Seat) -> Result<bool> {
    let file = seat.config_dir().join(".credentials.json");
    let in_file = crate::store::read_json::<Value>(&file)
        .map(|v| v.is_some_and(|v| v["claudeAiOauth"]["accessToken"].is_string()));
    match in_file {
        Ok(true) => Ok(true),
        _ if keychain_item(&keychain_service(seat))? => Ok(true),
        other => other,
    }
}

/// [`stored_login`], where not knowing counts as none.
pub fn has_login(seat: &Seat) -> bool {
    stored_login(seat).unwrap_or(false)
}

struct Token {
    access: String,
    expires_ms: Option<i64>,
}

fn token_from(json: &str) -> Option<Token> {
    let v: Value = serde_json::from_str(json).ok()?;
    let o = &v["claudeAiOauth"];
    Some(Token {
        access: o["accessToken"].as_str()?.to_string(),
        expires_ms: o["expiresAt"].as_i64(),
    })
}

fn read_token(seat: &Seat) -> Result<Token> {
    if let Ok(text) = std::fs::read_to_string(seat.config_dir().join(".credentials.json")) {
        return token_from(&text).context("the seat's .credentials.json has no Claude login");
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", &keychain_service(seat), "-w"])
            .stderr(std::process::Stdio::null())
            .output()
            .context("running security")?;
        if out.status.success() {
            return token_from(&String::from_utf8_lossy(&out.stdout))
                .context("the keychain item has no Claude login");
        }
    }
    bail!(
        "seat '{}' has no Claude login (`seat login {}`)",
        seat.name,
        seat.name
    )
}

/// The seat's current usage.
pub fn fetch(seat: &Seat) -> Result<Usage> {
    if seat.agent != crate::config::Agent::Claude {
        bail!(
            "seat '{}' runs Codex: its usage is shown by `/status` inside Codex",
            seat.name
        );
    }
    let token = read_token(seat)?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    if token.expires_ms.is_some_and(|e| e < now_ms) {
        bail!(
            "seat '{}': its login token has expired; start the seat once (Claude Code refreshes it), then try again",
            seat.name
        );
    }
    let url = std::env::var("SEATWISE_USAGE_URL").unwrap_or_else(|_| ENDPOINT.into());
    if !allowed_url(&url) {
        bail!(
            "refusing to send the seat's login anywhere but {ENDPOINT} (SEATWISE_USAGE_URL may only point at this computer)"
        );
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent
        .get(&url)
        .header("Authorization", &format!("Bearer {}", token.access))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header(
            "User-Agent",
            &format!("seatwise/{}", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .with_context(|| format!("asking {url}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().unwrap_or_default();
    match status {
        200 => {
            let v: Value = serde_json::from_str(&body).context("unreadable usage answer")?;
            Ok(Usage::parse(&v))
        }
        401 | 403 => bail!(
            "seat '{}': the usage endpoint refused the login (HTTP {status}); start the seat once to refresh it",
            seat.name
        ),
        _ => bail!(
            "seat '{}': usage endpoint answered HTTP {status}",
            seat.name
        ),
    }
}

/// The login token goes to Anthropic's own endpoint, or (for tests) to this computer; nowhere else.
pub fn allowed_url(url: &str) -> bool {
    if url == ENDPOINT {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// `2026-11-22T14:05:00Z` → `2026-11-22 14:05 UTC`; anything else as is.
pub fn short_time(t: &str) -> String {
    if t.len() >= 16 && t.as_bytes()[10] == b'T' {
        let utc = if t.ends_with('Z') || t.contains("+00:00") {
            " UTC"
        } else {
            ""
        };
        format!("{} {}{utc}", &t[..10], &t[11..16])
    } else {
        t.to_string()
    }
}

/// Seconds since the Unix epoch for `2026-11-22T14:05:00Z` (fractions and `+hh:mm` offsets allowed). `None` for
/// anything else, a day or an hour that doesn't exist among it.
pub(crate) fn epoch(t: &str) -> Option<i64> {
    let num = |t: &str, r: std::ops::Range<usize>| {
        let digits = t.get(r)?;
        let all = digits.bytes().all(|b| b.is_ascii_digit());
        all.then(|| digits.parse::<i64>().ok()).flatten()
    };
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if !marks
        .iter()
        .all(|&(at, m)| t.as_bytes().get(at) == Some(&m))
    {
        return None;
    }
    let (y, m, d) = (num(t, 0..4)?, num(t, 5..7)?, num(t, 8..10)?);
    let (h, mi, s) = (num(t, 11..13)?, num(t, 14..16)?, num(t, 17..19)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in_month = match m {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(1..=days_in_month).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // Howard Hinnant's civil-to-days.
    let y = y - i64::from(m <= 2);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let mut zone = t.get(19..)?;
    if let Some(fraction) = zone.strip_prefix('.') {
        zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if zone.len() == fraction.len() {
            return None;
        }
    }
    let offset = match zone.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (num(zone, 1..3)?, num(zone, 4..6)?);
            if h > 23 || m > 59 {
                return None;
            }
            let secs = h * 3600 + m * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    Some(days * 86_400 + h * 3600 + mi * 60 + s - offset)
}

/// Where a window is heading if it keeps being used as it has been since it began.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// Percent used by the reset.
    pub projected: f64,
    /// More is used than the share of the window that has passed.
    pub ahead: bool,
}

impl Pace {
    pub fn text(&self) -> String {
        if self.ahead && self.projected > 100.0 {
            format!("ahead of pace: ~{:.0}% by reset", self.projected)
        } else {
            format!("on pace for ~{:.0}% by reset", self.projected)
        }
    }
}

/// The pace of a window, from this one reading. None for a window of unknown length, before a tenth of it has passed
/// (too little to go on), and once its reset is past.
pub fn pace(w: &Window, now: i64) -> Option<Pace> {
    let length = if w.name.starts_with("five_hour") {
        5.0 * 3600.0
    } else if w.name.starts_with("seven_day") {
        7.0 * 86_400.0
    } else {
        return None;
    };
    let left = (epoch(w.resets_at.as_deref()?)? - now) as f64;
    let passed = 1.0 - left / length;
    if left <= 0.0 || !(0.1..=1.0).contains(&passed) {
        return None;
    }
    Some(Pace {
        projected: w.utilization / passed,
        ahead: w.utilization > passed * 100.0,
    })
}

/// Seconds since the Unix epoch, now.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// One line per window: `5h  23%  ████░░░░░░░░  resets 2026-11-22 14:05 UTC  on pace for ~46% by reset`.
pub fn render(usage: &Usage, now: i64) -> Vec<String> {
    usage
        .windows
        .iter()
        .map(|w| {
            let filled = ((w.utilization / 100.0 * 12.0).round() as usize).min(12);
            let bar = format!("{}{}", "█".repeat(filled), "░".repeat(12 - filled));
            let reset = w
                .resets_at
                .as_deref()
                .map(|r| format!("  resets {}", short_time(r)))
                .unwrap_or_default();
            let pace = pace(w, now)
                .map(|p| format!("  {}", p.text()))
                .unwrap_or_default();
            format!(
                "{:<8} {:>4.0}%  {bar}{reset}{pace}",
                window_label(&w.name),
                w.utilization
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_windows_and_finds_the_fullest_week() {
        let u = Usage::parse(&json!({
            "seven_day": { "utilization": 40.0, "resets_at": "2026-11-25T08:00:00Z" },
            "five_hour": { "utilization": 12.5, "resets_at": null },
            "seven_day_opus": { "utilization": 61.0 },
            "extra_usage": { "is_enabled": false },
            "seven_day_oauth_apps": null
        }));
        let names: Vec<_> = u.windows.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["five_hour", "seven_day", "seven_day_opus"]);
        assert_eq!(u.weekly(), Some(61.0));
        assert_eq!(window_label("seven_day_opus"), "7d opus");
        let lines = render(&u, 0);
        assert!(
            lines[1].contains("40%") && lines[1].contains("resets 2026-11-25 08:00 UTC"),
            "{lines:?}"
        );
    }

    #[test]
    fn pace_projects_each_window_to_its_reset() {
        let now = epoch("2026-11-22T12:00:00Z").unwrap();
        assert_eq!(epoch("1970-01-02T00:00:00Z"), Some(86_400));
        assert_eq!(
            epoch("2028-02-29T00:00:00-00:30"),
            epoch("2028-02-29T00:30:00Z")
        );
        assert!(epoch("2028-02-29T00:30:00Z").is_some());
        for none in [
            "2027-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-11-31T00:00:00Z",
            "2026-11-22T24:00:00Z",
            "2026-11-22 12:00:00Z",
            "2026-11-22T12:00:00",
            "2026-11-22T12:00:00.Z",
            "2026-11-22T12:00:00Zulu",
            "2026-11-22T12:00:00+2:00",
            "2026-11-22T+1:00:00Z",
            "",
        ] {
            assert_eq!(epoch(none), None, "{none}");
        }
        assert_eq!(epoch("2026-11-22T14:00:00.123456+02:00"), Some(now));
        let u = Usage::parse(&json!({
            // Half the 5 hours gone, 60% used: on the way to 120%.
            "five_hour": { "utilization": 60.0, "resets_at": "2026-11-22T14:30:00Z" },
            // 3.5 of 7 days gone, 20% used: 40% by the reset.
            "seven_day": { "utilization": 20.0, "resets_at": "2026-11-26T00:00:00Z" },
            // Too early in the window to say anything.
            "seven_day_opus": { "utilization": 5.0, "resets_at": "2026-11-29T11:00:00Z" },
            // The reset is past: the reading is stale.
            "seven_day_sonnet": { "utilization": 5.0, "resets_at": "2026-11-22T11:00:00Z" }
        }));
        let lines = render(&u, now);
        assert!(
            lines[0].ends_with("ahead of pace: ~120% by reset"),
            "{lines:?}"
        );
        assert!(lines[1].ends_with("on pace for ~40% by reset"), "{lines:?}");
        assert!(
            !lines[2].contains("pace") && !lines[3].contains("pace"),
            "{lines:?}"
        );
    }

    #[test]
    fn the_token_only_goes_to_anthropic_or_this_computer() {
        assert!(allowed_url(ENDPOINT));
        assert!(allowed_url("http://127.0.0.1:4321/usage"));
        assert!(allowed_url("http://localhost/x"));
        for bad in [
            "https://api.anthropic.com.evil.io/api/oauth/usage",
            "http://127.0.0.1.evil.io/",
            "http://evil.io/?127.0.0.1",
            "https://localhost/",
            "http://user@evil.io:80/",
        ] {
            assert!(!allowed_url(bad), "{bad}");
        }
    }

    #[test]
    fn keychain_names_follow_claude_code() {
        let seat = |dir: &str| Seat {
            name: "w".into(),
            config_dir: dir.into(),
            ..Seat::default()
        };
        assert_eq!(
            keychain_service(&seat("~/.claude")),
            "Claude Code-credentials"
        );
        // sha256("/home/u/.claude-work") starts with 9fa37e90.
        assert_eq!(
            keychain_service(&seat("/home/u/.claude-work")),
            "Claude Code-credentials-9fa37e90"
        );
    }
}
