//! `seat usage --history`: tokens and cost per day for each seat, read by [ccusage] from the logs in that seat's
//! config folder. seatwise runs it if it is there and never installs it or counts tokens or prices itself.
//!
//! [ccusage]: https://github.com/ccusage/ccusage

use crate::config::{Agent, Seat};
use crate::{launch, outln, runlog, usage};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const GET: &str = "seatwise doesn't install it. To get it: npm install -g ccusage (or run `npx ccusage@latest` once), \
                   see https://github.com/ccusage/ccusage";

/// How ccusage is started here: itself, or through npx, which is told not to download anything.
struct Tool {
    program: PathBuf,
    first: &'static [&'static str],
}

impl Tool {
    fn find() -> Option<Tool> {
        if let Some(program) = launch::on_path("ccusage").next() {
            return Some(Tool {
                program,
                first: &[],
            });
        }
        launch::on_path("npx").next().map(|program| Tool {
            program,
            first: &["--no-install", "ccusage"],
        })
    }

    fn daily(&self, seat: &Seat) -> Result<Vec<Day>> {
        let mut cmd = Command::new(&self.program);
        match crate::start::home(seat) {
            (var, Some(dir)) => cmd.env(var, dir),
            (var, None) => cmd.env_remove(var),
        };
        let out = cmd
            .args(self.first)
            .args(["claude", "daily", "--json"])
            // ccusage's own telemetry stays off for runs seatwise starts.
            .env("DO_NOT_TRACK", "1")
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("running {}", self.program.display()))?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            let last = said.lines().rev().find(|l| !l.trim().is_empty());
            bail!(
                "ccusage failed (exit {}): {}",
                out.status.code().unwrap_or(-1),
                last.unwrap_or("it said nothing").trim()
            );
        }
        let v: Value =
            serde_json::from_slice(&out.stdout).context("ccusage didn't answer with JSON")?;
        parse(&v)
    }
}

#[derive(Debug, PartialEq)]
struct Day {
    date: String,
    tokens: u64,
    cost: f64,
}

/// The days of `ccusage claude daily --json`.
fn parse(v: &Value) -> Result<Vec<Day>> {
    let days = v["daily"]
        .as_array()
        .or_else(|| v.as_array())
        .context("ccusage answered in a form seatwise doesn't read")?;
    Ok(days
        .iter()
        .map(|d| {
            let n = |k: &str| d[k].as_u64().unwrap_or(0);
            Day {
                date: d["date"]
                    .as_str()
                    .or_else(|| d["period"].as_str())
                    .unwrap_or("?")
                    .to_string(),
                tokens: d["totalTokens"].as_u64().unwrap_or_else(|| {
                    n("inputTokens")
                        + n("outputTokens")
                        + n("cacheCreationTokens")
                        + n("cacheReadTokens")
                }),
                cost: d["totalCost"]
                    .as_f64()
                    .or_else(|| d["costUSD"].as_f64())
                    .unwrap_or(0.0),
            }
        })
        .collect())
}

fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}G", n as f64 / 1e9),
    }
}

fn sum<'a>(days: impl Iterator<Item = &'a Day>) -> (u64, f64) {
    days.fold((0, 0.0), |(t, c), d| (t + d.tokens, c + d.cost))
}

/// One seat: its latest days and the total. Several: a line each.
pub fn show(seats: &[&Seat]) -> Result<i32> {
    let Some(tool) = Tool::find() else {
        outln!("ccusage isn't in PATH. {GET}");
        return Ok(1);
    };
    let one = seats.len() == 1;
    let week = runlog::date((usage::now() - 6 * 86_400).max(0) as u64);
    if !one {
        outln!(
            "{:<14} {:>5} {:>10} {:>10}   {:>10} {:>10}",
            "SEAT",
            "DAYS",
            "TOKENS",
            "COST",
            "LAST 7D",
            "COST"
        );
    }
    let mut failed = false;
    for seat in seats {
        if seat.agent != Agent::Claude {
            outln!(
                "{:<14} runs Codex: history is read for Claude Code seats",
                seat.name
            );
            continue;
        }
        let days = match tool.daily(seat) {
            Ok(d) => d,
            Err(e) => {
                failed = true;
                outln!("{:<14} {e:#}", seat.name);
                continue;
            }
        };
        let (all_tokens, all_cost) = sum(days.iter());
        if !one {
            let (t, c) = sum(days.iter().filter(|d| d.date >= week));
            outln!(
                "{:<14} {:>5} {:>10} {:>10}   {:>10} {:>10}",
                seat.name,
                days.len(),
                tokens(all_tokens),
                format!("${all_cost:.2}"),
                tokens(t),
                format!("${c:.2}"),
            );
            continue;
        }
        if days.is_empty() {
            outln!("{}: no history", seat.name);
            continue;
        }
        outln!("{}", seat.name);
        for d in &days[days.len().saturating_sub(14)..] {
            outln!(
                "  {:<12} {:>10} {:>10}",
                d.date,
                tokens(d.tokens),
                format!("${:.2}", d.cost)
            );
        }
        outln!(
            "  {:<12} {:>10} {:>10}",
            format!("{} days kept", days.len()),
            tokens(all_tokens),
            format!("${all_cost:.2}")
        );
    }
    if failed && !tool.first.is_empty() {
        outln!("npx only runs a ccusage you already have. {GET}");
    } else if !failed {
        outln!(
            "(counted and priced by ccusage from each seat's own logs; costs are its estimates at API prices)"
        );
    }
    Ok(i32::from(failed))
}
