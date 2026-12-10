//! `seat preset new` / `seat preset edit`: a step-by-step wizard over a [`Draft`]. It only offers what the draft
//! allows, so whatever it writes is valid. Reads answers line by line, so it works in any terminal and in tests.

use crate::catalog::{self, Level};
use crate::config::{Apply, Config};
use crate::draft::Draft;
use anyhow::{Result, bail};
use std::io::{BufRead, Write};

/// How a folder group's preset arrives, asked at the terminal in plain words. An empty answer is `None` (the config's
/// default); an answer that is none of the choices is asked again, never taken as the default.
pub fn ask_apply(
    input: &mut impl BufRead,
    out: &mut impl Write,
    default: Apply,
) -> Result<Option<Apply>> {
    let mark = |a: Apply| if a == default { "  (Enter)" } else { "" };
    let prompt = format!(
        "Which sessions in this folder get the preset?\n  \
         1) session  only the ones `seat run` starts; nothing is written{}\n  \
         2) project  every one, the desktop app and a plain `claude` too: written to .claude/settings.local.json{}\n> ",
        mark(Apply::Session),
        mark(Apply::Project)
    );
    let mut answered = false;
    loop {
        let Some(a) = ask(input, out, &prompt)? else {
            if answered {
                bail!("no answer: nothing done; pass --apply session or --apply project");
            }
            return Ok(None);
        };
        match a.to_ascii_lowercase().as_str() {
            "" => return Ok(None),
            "1" | "session" => return Ok(Some(Apply::Session)),
            "2" | "project" => return Ok(Some(Apply::Project)),
            _ => {
                answered = true;
                writeln!(
                    out,
                    "'{a}' isn't one of the choices: type 1 or 2, or Enter for {}",
                    default.as_str()
                )?;
            }
        }
    }
}

const MENU: &str = "[a]dd or change a setting  [x] experimental  [p]rofiles  [r]emove  [d]escription  [v]iew result  [w]rite  [q]uit";

fn ask(input: &mut impl BufRead, out: &mut impl Write, prompt: &str) -> Result<Option<String>> {
    write!(out, "{prompt}")?;
    out.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn problems(out: &mut impl Write, d: &Draft, cfg: &Config) -> Result<()> {
    let p = d.problems(cfg);
    if !p.is_empty() {
        write!(out, "{}", catalog::report(&p))?;
    }
    Ok(())
}

/// Pick a setting from the options matching a search, then a value for it.
fn add(
    input: &mut impl BufRead,
    out: &mut impl Write,
    cfg: &Config,
    d: &mut Draft,
    experimental: bool,
) -> Result<()> {
    let query = if experimental {
        String::new()
    } else {
        match ask(input, out, "search settings (words, empty for all): ")? {
            Some(q) => q,
            None => return Ok(()),
        }
    };
    let options = d.options(cfg, &query, experimental);
    if options.is_empty() {
        writeln!(out, "nothing matches that can go in this preset")?;
        return Ok(());
    }
    let shown: Vec<_> = options.iter().take(25).collect();
    for (i, o) in shown.iter().enumerate() {
        let now = o
            .current
            .as_ref()
            .map(|v| format!(" [now {v}]"))
            .unwrap_or_default();
        let exp = if o.entry.experimental() {
            " (experimental)"
        } else {
            ""
        };
        let blocked = o
            .blocked
            .as_ref()
            .map(|b| format!("\n       not now: {b}"))
            .unwrap_or_default();
        writeln!(
            out,
            "  {:>2}) {}{exp}{now}\n       {}{blocked}",
            i + 1,
            o.entry.name,
            o.entry.meaning
        )?;
    }
    if options.len() > shown.len() {
        writeln!(
            out,
            "  … {} more: narrow the search",
            options.len() - shown.len()
        )?;
    }
    let Some(pick) = ask(input, out, "number (empty to go back): ")? else {
        return Ok(());
    };
    let Some(choice) = pick
        .parse::<usize>()
        .ok()
        .and_then(|n| shown.get(n.wrapping_sub(1)))
    else {
        return Ok(());
    };
    let e = choice.entry;
    if let Some(n) = &e.note {
        writeln!(out, "  {n}")?;
    }
    let raw = if choice.values.is_empty() {
        match ask(
            input,
            out,
            &format!("value for {} ({}): ", e.name, e.type_label()),
        )? {
            Some(v) if !v.is_empty() => v,
            _ => return Ok(()),
        }
    } else {
        for (i, v) in choice.values.iter().enumerate() {
            writeln!(out, "  {}) {v}", i + 1)?;
        }
        match ask(input, out, "value (number or text): ")? {
            Some(v) => v
                .parse::<usize>()
                .ok()
                .and_then(|n| choice.values.get(n.wrapping_sub(1)).cloned())
                .unwrap_or(v),
            None => return Ok(()),
        }
    };
    match d.set(cfg, &e.name, &raw) {
        Ok(notes) => {
            writeln!(out, "  set {} = {raw}", e.name)?;
            for n in notes {
                writeln!(out, "  note: {}", n.message)?;
            }
        }
        Err(err) => writeln!(out, "  {err}")?,
    }
    Ok(())
}

/// Run the wizard. Returns the draft to write, or `None` when the person quits without writing.
pub fn run(
    cfg: &Config,
    mut d: Draft,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<Option<Draft>> {
    let start = d.clone();
    writeln!(
        out,
        "Building preset '{}'. Only settings Claude Code honors in {} are offered; choices that clash are refused.",
        d.name,
        d.target.label()
    )?;
    loop {
        writeln!(out, "\n{}", d.summary().trim_end())?;
        problems(out, &d, cfg)?;
        writeln!(out, "{MENU}")?;
        let Some(cmd) = ask(input, out, "> ")? else {
            return Ok(None);
        };
        match cmd.as_str() {
            "a" => add(input, out, cfg, &mut d, false)?,
            "x" => add(input, out, cfg, &mut d, true)?,
            "p" => {
                let names: Vec<String> =
                    crate::plan::all(cfg).into_iter().map(|(n, _)| n).collect();
                writeln!(out, "  profiles: {}", names.join(", "))?;
                if let Some(line) = ask(
                    input,
                    out,
                    "profiles in order (space-separated, empty for none): ",
                )? {
                    let list: Vec<String> = line.split_whitespace().map(str::to_string).collect();
                    if let Err(e) = d.set_profiles(cfg, &list) {
                        writeln!(out, "  {e}")?;
                    }
                }
            }
            "r" => {
                if let Some(key) = ask(input, out, "setting to remove: ")?
                    && !d.unset(&key)
                {
                    writeln!(out, "  {key} isn't set in this preset")?;
                }
            }
            "d" => {
                if let Some(text) = ask(input, out, "description: ")? {
                    d.description = text;
                }
            }
            "v" => writeln!(out, "{}", serde_json::to_string_pretty(&d.preview(cfg))?)?,
            "w" => {
                if d.problems(cfg).iter().any(|p| p.level != Level::Info) {
                    writeln!(out, "  fix the problems above first")?;
                    continue;
                }
                return Ok(Some(d));
            }
            "q" => {
                if d != start
                    && ask(input, out, "quit without writing? [y/N] ")?.is_none_or(|a| a != "y")
                {
                    continue;
                }
                return Ok(None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_from(answers: &str) -> (Option<Apply>, String) {
        let mut out = Vec::new();
        let got = ask_apply(&mut answers.as_bytes(), &mut out, Apply::Session).unwrap();
        (got, String::from_utf8(out).unwrap())
    }

    #[test]
    fn an_apply_answer_it_does_not_know_is_asked_again() {
        let (got, out) = apply_from("session/project\nproject\n");
        assert_eq!(got, Some(Apply::Project));
        assert!(out.contains("isn't one of the choices"), "{out}");
        assert_eq!(out.matches("Which sessions").count(), 2, "{out}");
    }

    #[test]
    fn an_empty_apply_answer_takes_the_default_and_a_known_one_is_kept() {
        assert_eq!(apply_from("\n").0, None);
        assert_eq!(apply_from("").0, None);
        assert_eq!(apply_from("Session\n").0, Some(Apply::Session));
        assert_eq!(apply_from(" project \n").0, Some(Apply::Project));
        assert_eq!(apply_from("2\n").0, Some(Apply::Project));
        assert_eq!(apply_from("1\n").0, Some(Apply::Session));
    }

    #[test]
    fn input_ending_after_a_wrong_apply_answer_is_refused() {
        let mut out = Vec::new();
        let r = ask_apply(&mut "both\n".as_bytes(), &mut out, Apply::Session);
        assert!(r.is_err());
    }

    #[test]
    fn a_session_adds_an_experimental_setting_and_writes() {
        let cfg: Config = toml::from_str("").unwrap();
        // x → pick the first experimental option offered … then the value, then write.
        let d = Draft::new("fast");
        let opts = d.options(&cfg, "", true);
        let n = opts
            .iter()
            .position(|o| o.entry.name == "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE")
            .unwrap()
            + 1;
        let script = format!("d\nquick with code mode\nx\n{n}\n1\na\neffort\n");
        let script = script
            + &{
                let o = d.options(&cfg, "effort", false);
                let i = o
                    .iter()
                    .position(|o| o.entry.name == "effortLevel")
                    .unwrap()
                    + 1;
                format!("{i}\nhigh\nw\n")
            };
        let mut out = Vec::new();
        let got = run(&cfg, d, &mut script.as_bytes(), &mut out)
            .unwrap()
            .expect("written");
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            got.settings["env"]["CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"], "1",
            "{text}"
        );
        assert_eq!(got.settings["effortLevel"], "high", "{text}");
        assert_eq!(got.description, "quick with code mode");
        assert!(text.contains("(experimental)"), "{text}");
    }

    #[test]
    fn quitting_with_changes_asks_first() {
        let cfg: Config = toml::from_str("").unwrap();
        let mut out = Vec::new();
        let got = run(
            &cfg,
            Draft::new("x"),
            &mut "d\nchanged\nq\nn\nq\ny\n".as_bytes(),
            &mut out,
        )
        .unwrap();
        assert!(got.is_none());
    }
}
