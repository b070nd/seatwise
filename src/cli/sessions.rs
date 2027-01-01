//! Starting agents and carrying work between seats: `run`, `handoff`, `session`, `sessions`.

use super::*;

pub(super) fn run(cmd: Cmd, exe: PathBuf) -> Result<i32> {
    match cmd {
        Cmd::Run {
            with,
            home,
            dry_run,
            handoff,
            seat,
            mut args,
        } => {
            // Right after the seat too, as with `claude-<seat> --dry-run`: passed on, it would reach the agent. Later it
            // may be a subcommand's own.
            let first = args.first().is_some_and(|a| a == "--dry-run");
            if first {
                args.remove(0);
                if handoff.is_some() {
                    bail!("--dry-run doesn't go with --handoff");
                }
            }
            let opts = launch::RunOptions {
                with,
                home,
                handoff,
                ..Default::default()
            };
            let cfg = Config::load()?;
            if dry_run || first {
                let plan = launch::plan(&cfg, &seat, &opts, &args)?;
                for line in &plan.lines {
                    outln!("{line}");
                }
                return match plan.refused {
                    Some(e) => Err(e),
                    None => Ok(0),
                };
            }
            launch::run(&cfg, &seat, &opts, &args)
        }
        Cmd::Handoff(cmd) => {
            run_handoff(cmd, &exe)?;
            Ok(0)
        }
        Cmd::Session(SessionCmd::Move {
            session,
            to,
            from,
            force,
        }) => {
            by_a_person("moving a session to another seat")?;
            let cfg = Config::load()?;
            let moved = seatwise::session::move_to(&cfg, &session, from.as_deref(), &to, force)?;
            session_moved(&moved);
            Ok(0)
        }
        Cmd::Session(SessionCmd::Resume {
            session,
            seat,
            args,
        }) => {
            by_a_person("resuming a moved session")?;
            let cfg = Config::load()?;
            let moved = seatwise::session::arrived(&cfg, &session, seat.as_deref())?;
            match &moved.cwd {
                Some(dir) if dir.is_dir() => std::env::set_current_dir(dir)
                    .with_context(|| format!("going to {}", dir.display()))?,
                Some(dir) => errln!(
                    "note: {} is gone; starting here, where Claude Code may not find the session",
                    paths::contract(dir)
                ),
                None => {}
            }
            launch::run(
                &cfg,
                &moved.to,
                &launch::RunOptions {
                    mode: seatwise::start::Mode::ResumeMoved { id: moved.id },
                    ..Default::default()
                },
                &args,
            )
        }
        Cmd::Sessions { seat, json } => {
            by_a_person("listing the sessions of the seats")?;
            list_sessions(&Config::load()?, seat.as_deref(), json)?;
            Ok(0)
        }
        _ => unreachable!("not one of this module's commands"),
    }
}

/// The text of `--brief-file`; `-` is standard input.
pub(crate) fn read_brief(file: &std::path::Path) -> Result<String> {
    if file.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading the brief from standard input")?;
        return Ok(text);
    }
    std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))
}

/// Print the line that starts a handoff session, or open a terminal with it.
pub(crate) fn open_handoff(
    cfg: &Config,
    dir: &std::path::Path,
    words: &[String],
    print: bool,
) -> Result<()> {
    let line = seatwise::term::shell_line(dir, words);
    if print {
        outln!("{line}");
    } else {
        seatwise::term::open(cfg, dir, &line)?;
        outln!("opened a terminal in {}", paths::contract(dir));
    }
    Ok(())
}

pub(crate) fn list_sessions(cfg: &Config, seat: Option<&str>, json: bool) -> Result<()> {
    let (sessions, skipped) = seatwise::session::list(cfg, seat)?;
    for why in skipped {
        errln!("warning: not listed: {why}");
    }
    if json {
        let all: Vec<_> = sessions
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "seat": s.seat,
                    "folder": s.folder.as_ref().map(|f| f.display().to_string()),
                    "changed_at": s.changed,
                })
            })
            .collect();
        outln!(
            "{}",
            serde_json::json!({ "schema": seatwise::machine::SCHEMA, "sessions": all })
        );
        return Ok(());
    }
    if sessions.is_empty() {
        outln!("no sessions on disk");
    }
    for s in sessions {
        let folder = match &s.folder {
            // One line each, whatever a transcript names.
            Some(f) => paths::contract(f).replace(char::is_control, "?"),
            None => "(folder unknown)".to_string(),
        };
        outln!(
            "{}  {:<12} {:>8}  {folder}",
            s.id,
            s.seat,
            seatwise::board::ago(s.changed)
        );
    }
    Ok(())
}

/// Say what `seat session move` did, and how to go on.
pub(crate) fn session_moved(m: &seatwise::session::Moved) {
    for why in &m.overridden {
        errln!("warning: moved anyway: {why}");
    }
    let line = format!(
        "copied session {} from seat '{}' to '{}' ({} files); the original stays",
        m.id, m.from, m.to, m.files
    );
    outln!("{line}");
    // Whatever `log_operations` says: a conversation that changed seats should be found again later.
    use seatwise::{oplog, runlog};
    runlog::operation(&oplog::note(&runlog::stamp(), &m.to, &line));
    // It goes on in the account the person moved it to, so that start skips Claude Code's question about it.
    let resume = format!("seat session resume {}", m.id);
    match &m.cwd {
        Some(dir) => outln!(
            "resume it (it starts in {}): {resume}",
            paths::contract(dir)
        ),
        None => outln!("resume it in its folder: {resume}"),
    }
    outln!(
        "the first turn there sends the whole conversation again, with no cache to read it from; earlier thinking may \
         not carry over to another account"
    );
}

pub(crate) fn run_handoff(cmd: HandoffCmd, exe: &std::path::Path) -> Result<()> {
    use seatwise::handoff;
    let cfg = Config::load()?;
    // `[terminal] profile` is made of Claude Code settings.
    let profiles = |with: Vec<String>, agent: seatwise::config::Agent| {
        if with.is_empty() && agent == seatwise::config::Agent::Claude {
            cfg.terminal.profile.iter().cloned().collect()
        } else if with.is_empty() {
            Vec::new()
        } else {
            with
        }
    };
    let json = |value: serde_json::Value| -> Result<()> {
        outln!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    };
    let listed = |as_json: bool| -> Result<()> {
        let all = handoff::visible(&cfg)
            .into_iter()
            .map(handoff::refresh)
            .collect::<Result<Vec<_>>>()?;
        if as_json {
            let all: Vec<_> = all.iter().map(handoff::to_json).collect();
            return json(serde_json::json!({
                "schema": seatwise::machine::SCHEMA, "handoffs": all
            }));
        }
        if all.is_empty() {
            outln!("no handoffs");
        }
        for h in &all {
            outln!("{}", handoff::line(h));
        }
        Ok(())
    };
    let current = |id: &str| handoff::refresh(handoff::open_for(&cfg, id)?);
    match cmd {
        HandoffCmd::Start {
            goal,
            brief_file,
            worktree,
            seat,
            dir,
            with,
            print,
        } => {
            let brief = brief_file.as_deref().map(read_brief).transpose()?;
            let dir = match dir {
                Some(d) => d,
                None => std::env::var_os("CLAUDE_PROJECT_DIR")
                    .map(PathBuf::from)
                    .map_or_else(std::env::current_dir, Ok)?,
            };
            let (h, note) = handoff::start(
                &cfg,
                &handoff::Start {
                    seat: seat.as_deref(),
                    goal: &goal,
                    brief: brief.as_deref(),
                    worktree,
                    dir: &dir,
                },
            )?;
            // Notes go to standard error: with --print, standard output is the command and the id.
            errln!(
                "handoff {} on seat {} (brief: {})",
                h.meta.id,
                h.meta.seat,
                paths::contract(&handoff::brief_file(&h.meta.id))
            );
            if let Some(note) = note {
                errln!("{note}");
            }
            let words = seatwise::term::handoff_words(
                exe,
                &h.meta.seat,
                &profiles(with, h.meta.agent),
                &h.meta.id,
                &handoff::agent_args(&h),
            );
            open_handoff(&cfg, &h.meta.project, &words, print)
        }
        HandoffCmd::Show { id } => {
            out!("{}", handoff::show(&current(&id)?));
            Ok(())
        }
        HandoffCmd::Status { id: None, json } => listed(json),
        HandoffCmd::List { json } => listed(json),
        HandoffCmd::Status {
            id: Some(id),
            json: as_json,
        } => {
            let h = current(&id)?;
            if as_json {
                json(serde_json::json!({
                    "schema": seatwise::machine::SCHEMA, "handoff": handoff::to_json(&h)
                }))
            } else {
                out!("{}", handoff::status_text(&h));
                Ok(())
            }
        }
        HandoffCmd::Watch { id, interval, wait } => {
            let begun = std::time::Instant::now();
            let mut seen = None;
            let mut calls: Vec<String> = Vec::new();
            loop {
                let h = current(&id)?;
                let titles = handoff::titles(&id);
                for t in titles.iter().filter(|t| !calls.contains(t)) {
                    outln!("  {t}");
                }
                calls = titles;
                let now = (h.status.state, h.status.turns);
                if seen != Some(now) {
                    seen = Some(now);
                    outln!(
                        "{}  {}  turns {}  {}",
                        h.meta.id,
                        h.status.state.label(),
                        h.status.turns,
                        h.status.head
                    );
                }
                if h.status.state.ended() {
                    outln!("summary: `seat handoff show {id}`");
                    return Ok(());
                }
                // Nothing will ever change by itself if no session was started with it.
                if wait > 0 && !h.started() && begun.elapsed().as_secs() >= wait {
                    bail!(
                        "handoff {id} hasn't started after {wait} s: run the line `seat handoff start` printed, \
                         or `seat handoff close {id}`. `--wait 0` waits without a limit"
                    );
                }
                std::thread::sleep(std::time::Duration::from_secs(interval.max(1)));
            }
        }
        HandoffCmd::Reply {
            id,
            message,
            brief_file,
            with,
            print,
        } => {
            let h = current(&id)?;
            let text = match (message, brief_file) {
                (Some(m), _) => m,
                (None, Some(f)) => read_brief(&f)?,
                (None, None) => bail!("say what to add: a message, or --brief-file"),
            };
            let file = handoff::reply(&h, &text)?;
            let live = handoff::live(&h).map_err(|e| {
                e.context(format!(
                    "the follow-up is written to {}; whether the session still runs is unknown",
                    file.display()
                ))
            })?;
            if live {
                outln!(
                    "the session still runs: send it (SendMessage to \"{id}\", or type it there):\n\
                     Read {} and continue the handoff.",
                    file.display()
                );
                return Ok(());
            }
            let seat = cfg.seat_named(&h.meta.seat)?;
            if handoff::forgotten(&h, seat) {
                errln!(
                    "Claude Code no longer has that session's transcript (`cleanupPeriodDays`): a new session starts \
                     with the brief and the follow-ups."
                );
            }
            let words = seatwise::term::handoff_words(
                exe,
                &h.meta.seat,
                &profiles(with, h.meta.agent),
                &id,
                &handoff::resume_args(&h, seat, &file),
            );
            open_handoff(&cfg, &handoff::work_dir(&h), &words, print)
        }
        HandoffCmd::Close {
            id,
            remove_worktree,
        } => {
            for l in handoff::close(current(&id)?, remove_worktree)? {
                outln!("{l}");
            }
            Ok(())
        }
    }
}
