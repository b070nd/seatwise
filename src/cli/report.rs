//! Looking at the seats: lists, usage, doctor, check, logs, the sentinel and the status line.

use super::*;

pub(super) fn run(cmd: Cmd, exe: PathBuf) -> Result<i32> {
    match cmd {
        Cmd::Usage { seats, history } => {
            let cfg = Config::load()?;
            if history {
                return seatwise::history::show(&pick_seats(&cfg, &seats)?);
            }
            let mut failed = false;
            let mut read = std::collections::BTreeMap::new();
            for seat in pick_seats(&cfg, &seats)? {
                match usage::fetch(seat) {
                    Ok(u) if u.windows.is_empty() => outln!("{}: no limits reported", seat.name),
                    Ok(u) => {
                        outln!("{}", seat.name);
                        for line in usage::render(&u, usage::now()) {
                            outln!("  {line}");
                        }
                        if cfg.headroom.hint || cfg.sumup.usage {
                            seatwise::headroom::remember(seat, &u);
                        }
                        read.insert(seat.name.clone(), u);
                    }
                    Err(e) => {
                        failed = true;
                        outln!("{}: {e:#}", seat.name);
                    }
                }
            }
            // Who else could do work in this folder, for each seat near its limit. Another seat's login is only read
            // with `[headroom] hint = true`; without it, only what this call or a recent one already read is used.
            let cwd = std::env::current_dir()?;
            let near: Vec<_> = pick_seats(&cfg, &seats)?
                .into_iter()
                .filter(|s| read.contains_key(&s.name))
                .collect();
            for seat in near {
                let hint = seatwise::headroom::for_folder(&cfg, seat, &cwd, &mut |s| {
                    if !read.contains_key(&s.name) {
                        let u = if cfg.headroom.hint {
                            usage::fetch(s).ok()?
                        } else {
                            seatwise::headroom::reading(s, seatwise::headroom::Source::Remembered)?
                        };
                        read.insert(s.name.clone(), u);
                    }
                    read.get(&s.name).cloned()
                });
                if let Some(hint) = hint {
                    outln!("{hint}");
                }
            }
            Ok(i32::from(failed))
        }
        Cmd::List { json } => {
            let cfg = Config::load()?;
            if json {
                outln!("{}", seatwise::machine::seats(&cfg, &exe));
            } else {
                out!("{}", status::list(&cfg, &exe));
            }
            Ok(0)
        }
        Cmd::Show { seat, json } => {
            let cfg = Config::load()?;
            let s = cfg.seat_named(&seat)?;
            let desktop = seatwise::desktop::running(&cfg).ok();
            let v = seatwise::view::seat(&cfg, s, &exe, desktop.as_deref());
            if json {
                outln!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                out!("{}", seatwise::view::seat_text(&v));
            }
            Ok(0)
        }
        Cmd::Projects { json } => {
            let cfg = Config::load()?;
            let p = seatwise::view::projects(&cfg);
            if json {
                outln!("{}", serde_json::to_string_pretty(&p)?);
            } else if p.is_empty() {
                outln!("no project folders yet: `seat link <seat> <folder>`");
            } else {
                out!("{}", seatwise::view::projects_text(&p, true));
            }
            Ok(0)
        }
        Cmd::Ps { json } => {
            // Works before there is a config too: sessions then show their config folder.
            let cfg = if paths::config_file().exists() {
                Config::load()?
            } else {
                Config::default()
            };
            if json {
                outln!("{}", seatwise::machine::sessions(&cfg)?);
            } else {
                out!("{}", ps::list(&cfg)?);
            }
            Ok(0)
        }
        Cmd::Sumup { json } => {
            let s = seatwise::sumup::gather(&Config::load()?)?;
            if json {
                outln!("{}", seatwise::sumup::json_doc(&s));
            } else {
                out!("{}", seatwise::sumup::text(&s));
            }
            Ok(0)
        }
        Cmd::Doctor { desktop: true, .. } => {
            let cfg = Config::load()?;
            for line in seatwise::desktop::log_report(&cfg) {
                outln!("{line}");
            }
            Ok(0)
        }
        Cmd::Check { seat, login, json } => {
            let cfg = Config::load()?;
            let cwd = std::env::current_dir()?;
            let seat = match &seat {
                Some(name) => cfg.seat_named(name)?,
                None => link::current_seat(&cfg)
                    .or_else(|| seat_here(&cfg, &cwd))
                    .context("no seat for this folder; name one: `seat check <seat>`")?,
            };
            let lines = seatwise::check::now_for(&cfg, seat, &cwd, &exe, login);
            if json {
                outln!("{}", seatwise::check::json_doc(seat, &cwd, &lines));
            } else {
                outln!("seat {}", seat.name);
                for l in &lines {
                    outln!("{}", seatwise::check::line(l));
                }
            }
            Ok(i32::from(
                lines
                    .iter()
                    .any(|l| l.status == seatwise::check::Status::Fail),
            ))
        }
        Cmd::Doctor {
            fix, json, upgrade, ..
        } => {
            let mut cfg = Config::load()?;
            if upgrade {
                outln!(
                    "{}\nWhat seat doctor finds now:",
                    seatwise::upgrade::text(&seatwise::upgrade::report(&cfg))
                );
            }
            let mut findings = doctor::check(&cfg, &exe);
            let mut all_fixed = None;
            if fix {
                let tried = doctor::fix(&cfg, &exe, &findings);
                // A fix can change the config.
                cfg = Config::load()?;
                findings = doctor::check(&cfg, &exe);
                let (lines, all) = doctor::outcome(tried, &findings);
                all_fixed = Some(all);
                for line in lines {
                    // Keep stdout one JSON document.
                    if json {
                        errln!("{line}");
                    } else {
                        outln!("{line}");
                    }
                }
            }
            doctor::remember(&cfg, &findings);
            if upgrade {
                // Said in full above.
                findings.retain(|f| !f.message.contains("seat doctor --upgrade"));
            }
            if json {
                outln!("{}", seatwise::machine::doctor(&findings, all_fixed));
            } else {
                out!("{}", doctor::report(&findings));
            }
            Ok(i32::from(
                all_fixed == Some(false)
                    || findings.iter().any(|f| f.level == doctor::Level::Error),
            ))
        }
        Cmd::Log {
            lines,
            operations: true,
        } => {
            let entries = seatwise::runlog::operations_tail(lines);
            if entries.is_empty() {
                outln!(
                    "no operations recorded yet (tool calls are recorded with `log_operations`)"
                );
            }
            for l in entries {
                outln!("{l}");
            }
            Ok(0)
        }
        Cmd::Log { lines, .. } => {
            let events = seatwise::runlog::tail(lines);
            if events.is_empty() {
                outln!("no hook blocks or warnings recorded yet");
            }
            for l in events {
                outln!("{l}");
            }
            outln!(
                "run logs: {} (the newest {} are kept)",
                seatwise::paths::contract(&seatwise::runlog::dir()),
                seatwise::runlog::MAX_RUN_LOGS
            );
            Ok(0)
        }
        Cmd::Sentinel(args) => {
            let cfg = Config::load()?;
            match args.cmd {
                Some(SentinelCmd::Rules) => {
                    for (rule, what) in seatwise::sentinel::RULES {
                        outln!("{rule:<18} {what}");
                    }
                    return Ok(0);
                }
                Some(SentinelCmd::Install { dry_run }) => {
                    let s = seatwise::sentinel::schedule(&cfg, &exe)?;
                    return schedule_out(&s, dry_run, true, &cfg.sentinel.interval);
                }
                Some(SentinelCmd::Uninstall { dry_run }) => {
                    let s = seatwise::sentinel::unschedule();
                    return schedule_out(&s, dry_run, false, &cfg.sentinel.interval);
                }
                Some(SentinelCmd::Ignore { entry: None }) => {
                    if cfg.sentinel.ignore.is_empty() {
                        outln!("nothing is silenced");
                    }
                    for e in &cfg.sentinel.ignore {
                        outln!("{e}");
                    }
                    return Ok(0);
                }
                Some(SentinelCmd::Ignore { entry: Some(entry) }) => {
                    // A session silencing what the sentinel tells its person would hide it from them.
                    by_a_person("silencing a sentinel suggestion")?;
                    let cwd = std::env::current_dir()?;
                    let entry = seatwise::sentinel::ignore_entry(&cfg, &entry, &cwd)?;
                    if cfg
                        .sentinel
                        .ignore
                        .iter()
                        .any(|e| seatwise::sentinel::same_ignore(e, &entry))
                    {
                        outln!("already silenced: {entry}");
                        return Ok(0);
                    }
                    let mut list = cfg.sentinel.ignore.clone();
                    list.push(entry.clone());
                    write_config(|file| {
                        file.set(&["sentinel"], "ignore", Some(string_array(&list)))
                    })?;
                    outln!(
                        "silenced: {entry} (`seat sentinel unignore {}` brings it back)",
                        seatwise::quote::typed(&entry)
                    );
                    return Ok(0);
                }
                Some(SentinelCmd::Unignore { entry }) => {
                    let cwd = std::env::current_dir()?;
                    let here = seatwise::sentinel::ignore_entry(&cfg, &entry, &cwd).ok();
                    let list: Vec<String> = cfg
                        .sentinel
                        .ignore
                        .iter()
                        // As listed (also one an earlier version stored relative), or as it resolves from here.
                        .filter(|e| {
                            **e != entry
                                && !here
                                    .as_ref()
                                    .is_some_and(|h| seatwise::sentinel::same_ignore(e, h))
                        })
                        .cloned()
                        .collect();
                    if list.len() == cfg.sentinel.ignore.len() {
                        bail!("'{entry}' isn't silenced; `seat sentinel ignore` lists what is");
                    }
                    write_config(|file| {
                        file.set(
                            &["sentinel"],
                            "ignore",
                            (!list.is_empty()).then(|| string_array(&list)),
                        )
                    })?;
                    outln!("no longer silenced: {entry}");
                    return Ok(0);
                }
                None => {}
            }
            let findings = if args.here {
                let dir = here_or(None)?;
                let seat = seat_here(&cfg, &dir)
                    .with_context(|| format!("no seat for {}", dir.display()))?;
                seatwise::sentinel::Report {
                    findings: seatwise::sentinel::check_here(&cfg, seat, &dir),
                    idle: vec![],
                }
            } else {
                let only = if args.seats.is_empty() {
                    vec![]
                } else {
                    pick_seats(&cfg, &args.seats)?
                };
                seatwise::sentinel::run(&cfg, &only)
            };
            let seatwise::sentinel::Report { findings, idle } = findings;
            if args.notify {
                seatwise::sentinel::notify(&findings);
            }
            if !args.quiet {
                if findings.is_empty() {
                    outln!("no suggestions");
                }
                for f in &findings {
                    outln!("{}", f.line());
                }
                if let Some(f) = findings.first() {
                    outln!(
                        "silence one with `seat sentinel ignore <rule>@<folder or seat>`, e.g. `seat sentinel ignore {}`",
                        seatwise::quote::typed(&f.ignore_key())
                    );
                }
                if !idle.is_empty() {
                    outln!(
                        "left out {} project(s) with no session or prompt on record in {} days (sentinel.idle_days; 0 checks them all)",
                        idle.len(),
                        cfg.sentinel.idle_days
                    );
                }
            }
            Ok(0)
        }
        Cmd::Statusline {
            seat,
            then,
            cmd: None,
        } => {
            let mut raw = Vec::new();
            // A person trying it in a terminal has nothing to pipe in.
            if !std::io::stdin().is_terminal() {
                let _ = std::io::stdin().read_to_end(&mut raw);
            }
            outln!(
                "{}",
                seatwise::statusline::render(seat.as_deref(), then.as_deref(), &raw)
            );
            Ok(0)
        }
        Cmd::Statusline { cmd: Some(c), .. } => {
            let cfg = Config::load()?;
            match c {
                StatuslineCmd::Install { seat } => {
                    let seat = cfg.seat_named(&seat)?;
                    let kept = seatwise::statusline::install(&cfg, seat, &exe)?;
                    outln!(
                        "seat '{}': status line set in {}{}",
                        seat.name,
                        seat.hooks_file().display(),
                        if kept.is_some() {
                            "; the previous command runs behind it"
                        } else {
                            ""
                        }
                    );
                }
                StatuslineCmd::Uninstall { seat } => {
                    let seat = cfg.seat_named(&seat)?;
                    if seatwise::statusline::uninstall(&cfg, seat)? {
                        outln!("seat '{}': previous status line put back", seat.name);
                    } else {
                        outln!(
                            "seat '{}': its status line is not seatwise's, left alone",
                            seat.name
                        );
                    }
                }
            }
            Ok(0)
        }
        _ => unreachable!("not one of this module's commands"),
    }
}

pub(crate) fn schedule_out(
    s: &seatwise::sentinel::Schedule,
    dry_run: bool,
    install: bool,
    every: &str,
) -> Result<i32> {
    seatwise::sentinel::refuse_foreign()?;
    if dry_run {
        for (path, text) in &s.files {
            if text.is_empty() {
                outln!("remove {}", path.display());
            } else {
                outln!("write {}:\n{text}", path.display());
            }
        }
        for c in &s.commands {
            outln!("run: {}", c.join(" "));
        }
        return Ok(0);
    }
    seatwise::sentinel::carry_out(s, install)?;
    if install {
        outln!("sentinel scheduled every {every}; findings show as notifications");
    } else {
        outln!("sentinel schedule removed");
    }
    Ok(0)
}
