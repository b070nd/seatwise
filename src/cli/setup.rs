//! Setting seats up and taking them down: `init`, `add`, `remove`, `clean`, sign-in, sharing, shell and skills.

use super::*;

/// Copies the file at `path`, if there is one, beside it, where no earlier copy is: `<name>.bak`, `.bak.2`, ...
fn keep_old(path: &std::path::Path) -> Result<Option<std::path::PathBuf>> {
    let Some(old) = seatwise::store::read(path)? else {
        return Ok(None);
    };
    let name = path.as_os_str().to_string_lossy();
    for n in 1.. {
        let beside = std::path::PathBuf::from(match n {
            1 => format!("{name}.bak"),
            n => format!("{name}.bak.{n}"),
        });
        // A link that leads nowhere has the name too.
        if seatwise::store::there(&beside)? {
            continue;
        }
        // First: cut short in between, the record names a file that isn't there.
        seatwise::uninstall::note_copy(&beside, &old)?;
        // It names accounts, like the config.
        if seatwise::store::write_new_private(&beside, &old)? {
            return Ok(Some(beside));
        }
    }
    unreachable!("there is always a next number")
}

pub(super) fn run(cmd: Cmd, exe: PathBuf) -> Result<i32> {
    match cmd {
        Cmd::Home(HomeCmd::Init { seat, path }) => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?.clone();
            let dir = match path {
                Some(p) => here_or(Some(p))?,
                None => seat
                    .home()
                    .unwrap_or_else(|| seatwise::home::default_path(&seat)),
            };
            if let Some(Owner::Seat(other)) = folders::owner_of(&cfg, &dir)
                && other != seat.name
            {
                bail!("{} belongs to seat '{other}'", dir.display());
            }
            let made = seatwise::home::scaffold(&seat, &dir)?;
            let cfg = write_config(|file| {
                file.set_seat(&seat.name, "home", &paths::contract(&dir))?;
                file.link(&dir, &seat.name);
                file.config()
            })?;
            let seat = cfg.seat(&seat.name).expect("still there");
            let agents = seatwise::home::sync(&cfg, seat)?;
            if made.is_empty() {
                outln!(
                    "home repo of seat '{}': {} (adopted)",
                    seat.name,
                    dir.display()
                );
            } else {
                outln!(
                    "home repo of seat '{}': {} (created {})",
                    seat.name,
                    dir.display(),
                    made.join(", ")
                );
            }
            outln!("pointers written to {}", agents.display());
            let shown = paths::contract(&dir);
            outln!("next:");
            outln!(
                "  start a session there:  seat run --home {}  (or open {shown} in the seat's desktop app)",
                seat.name
            );
            outln!(
                "  optional, a preset for it (model, effort, what is asked first), e.g. for chores on this computer:"
            );
            outln!("    seat group add {shown} --preset housekeeping --apply project");
            outln!("    (see them all: seat preset list; change it later: seat group set)");
            Ok(0)
        }
        Cmd::Home(HomeCmd::Sync { seats }) => {
            let cfg = Config::load()?;
            let chosen: Vec<&Seat> = if seats.is_empty() {
                cfg.seats.iter().filter(|s| s.home.is_some()).collect()
            } else {
                pick_seats(&cfg, &seats)?
            };
            for seat in chosen {
                let f = seatwise::home::sync(&cfg, seat)?;
                outln!(
                    "seat '{}': {} repo(s) listed in {}",
                    seat.name,
                    seatwise::home::repos(&cfg, seat).len(),
                    f.display()
                );
            }
            Ok(0)
        }
        Cmd::Skills(SkillsCmd::Install {
            seats,
            replace_edited,
        }) => {
            let edited = if replace_edited {
                seatwise::skills::Edited::Replace
            } else {
                seatwise::skills::Edited::Keep
            };
            let cfg = Config::load()?;
            let mut failed = false;
            for seat in pick_seats(&cfg, &seats)? {
                seatwise::skills::turn_on(&cfg, seat)?;
                let done = seatwise::skills::install(&cfg, seat, &exe, edited)?;
                failed |= done.note.is_some();
                outln!(
                    "seat '{}': skills installed in {}{}",
                    seat.name,
                    paths::contract(&done.dir),
                    seatwise::hybrid::install_note(&done)
                );
                if seat.agent == seatwise::config::Agent::Claude {
                    outln!(
                        "  {} (/reload-plugins in a running session)",
                        seatwise::skills::SKILLS
                            .iter()
                            .map(|(n, _)| seatwise::skills::invocation(seat.agent, n))
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
            }
            Ok(i32::from(failed))
        }
        Cmd::Skills(SkillsCmd::Show { name }) => {
            let name = name
                .trim_start_matches('/')
                .trim_start_matches("seatwise:")
                .trim_start_matches("seat-");
            let (n, text) = seatwise::skills::SKILLS
                .iter()
                .find(|(n, _)| *n == name)
                .with_context(|| {
                    format!("unknown skill '{name}' (hybrid, terminal, status, home, handoff)")
                })?;
            out!(
                "{}",
                seatwise::skills::render(seatwise::config::Agent::Claude, n, text, &exe)
            );
            Ok(0)
        }
        Cmd::Init { print, force } => {
            let found = init::discover();
            let target = paths::config_file();
            let there = seatwise::store::there(&target)?;
            if found.is_empty() {
                if there && !force && !print {
                    errln!(
                        "seat: {} already exists and stays as it is; no Claude Code config folders were found in your \
                         home folder to propose others from",
                        target.display()
                    );
                    return Ok(0);
                }
                bail!(
                    "no Claude Code config folders found in your home folder; `seat add <name>` starts one"
                );
            }
            let proposal = init::propose(&found);
            if print || (there && !force) {
                out!("{proposal}");
                if !print {
                    errln!(
                        "seat: {} already exists; this is the proposal (--force replaces it)",
                        target.display()
                    );
                }
                return Ok(0);
            }
            let cfg = Config::parse(&proposal)?;
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let kept = keep_old(&target)?;
            seatwise::store::write(&target, proposal)?;
            if let Some(kept) = kept {
                outln!("the config it replaces is kept as {}", kept.display());
            }
            outln!("wrote {}", target.display());
            out!("{}", status::list(&cfg, &exe));
            outln!(
                "next: review it, choose enforcement (\"warn\" recommended), then `seat doctor`"
            );
            Ok(0)
        }
        Cmd::Add {
            name,
            config_dir,
            aliases,
            from,
            agent,
            leftovers,
        } => {
            let agent = match agent.as_str() {
                "claude" => seatwise::config::Agent::Claude,
                "codex" => seatwise::config::Agent::Codex,
                a => bail!("unknown agent '{a}' (claude or codex)"),
            };
            let dir = match config_dir {
                // Typed, a relative folder is meant from here; in the config it must be the same from everywhere.
                Some(d) if paths::expand(&d).is_relative() => paths::contract(
                    &seatwise::folders::normalize(&paths::expand(&d), &std::env::current_dir()?),
                ),
                Some(d) => d,
                None => format!("~/{}-{name}", agent.default_dir()),
            };
            // Only the name ties these to a seat, and an earlier one may have been another account's.
            let left = seatwise::remove::leftovers(&name)?;
            let taken = Config::load().is_ok_and(|c| c.seat_named(&name).is_ok());
            // Before the config is written: settling the seats creates the folder and its settings.
            let folder = paths::from_home(&dir);
            let existed = folder.is_dir();
            if !existed && !seatwise::folders::gone(&folder) {
                bail!(
                    seatwise::error::UserError::new(format!(
                        "whether {} is there can't be told: it isn't a folder, can't be looked at, or lies behind a \
                         link to something that isn't there",
                        paths::contract(&folder)
                    ))
                    .resolution("Make it a folder that can be read, or name another one: --config-dir")
                );
            }
            // What is kept about a folder that isn't there isn't about the one to be made, unless a person says so. It
            // may be back later: on a drive, or a mount whose empty folder is there.
            let probe = Seat {
                name: name.clone(),
                config_dir: dir.clone(),
                ..Seat::default()
            };
            let copies = !existed && !taken && seatwise::kept::any(&probe);
            if copies && !folder.parent().is_some_and(|p| p.is_dir()) {
                bail!(
                    seatwise::error::UserError::new(format!(
                        "an earlier seat '{name}' had its folder at {}, and that may be on a drive that isn't there: \
                         seatwise keeps copies and records of its files",
                        paths::contract(&folder)
                    ))
                    .resolution(
                        "Connect the drive and run it again; or make the folder above it yourself, and say what \
                         happens to them (--leftovers)"
                    )
                );
            }
            let mut of_earlier: Vec<String> = Some(left.text())
                .filter(|t| !t.is_empty())
                .into_iter()
                .collect();
            if copies {
                of_earlier.push(format!(
                    "copies and records of the files in {}, which isn't there now",
                    paths::contract(&folder)
                ));
            }
            let of_earlier = of_earlier.join(", ");
            if !of_earlier.is_empty() && !taken && leftovers.is_none() {
                bail!(
                    seatwise::error::UserError::new(format!(
                        "an earlier seat '{name}' left {}, which a new seat of that name would get",
                        of_earlier
                    ))
                    .resolution(
                        "Take another name, or say what happens to them: --leftovers keep, or --leftovers drop \
                         (deletes them). If the folder is on a drive that isn't connected, connect it first"
                    )
                );
            }
            let had_settings = folder.join("settings.json").symlink_metadata().is_ok();
            let mut dropped = false;
            let change = |file: &mut seatwise::edit::ConfigFile| {
                file.add_seat(&name, &dir, &aliases)?;
                if agent != seatwise::config::Agent::Claude {
                    file.set_seat(&name, "agent", agent.as_str())?;
                }
                let cfg = file.config()?;
                let source = match &from {
                    Some(f) => Some(cfg.seat_named(f)?.clone()),
                    None => None,
                };
                if let Some(src) = &source {
                    share::check_setup(&cfg, src, &name)?;
                }
                // Once the seat is known to be one that can be added, and before it is there: it must never start
                // with what should be gone.
                if !of_earlier.is_empty() && leftovers.as_deref() == Some("drop") {
                    // What goes now doesn't come back: the new config lies beside the old one, and the old one stays
                    // locked until it is replaced.
                    file.ready()?;
                    if seatwise::remove::leftovers(&name)? != left {
                        bail!(
                            seatwise::error::UserError::new(format!(
                                "what the earlier seat '{name}' left changed meanwhile, so nothing was deleted or added"
                            ))
                            .resolution("Run it again")
                        );
                    }
                    left.drop_all()
                        .and_then(|()| match copies {
                            true => seatwise::kept::forget(&probe),
                            false => Ok(()),
                        })
                        .context(
                            "nothing was added: what the earlier seat left couldn't all be deleted",
                        )?;
                    dropped = true;
                    outln!("deleted from the earlier seat '{name}': {of_earlier}");
                }
                Ok((cfg, source))
            };
            let added = seatwise::intent::transact_then(
                &seatwise::intent::Ctx {
                    exe: &exe,
                    config: &paths::config_file(),
                },
                change,
                |_| Ok(()),
            );
            let ((cfg, source), settled) = match added {
                Err(e) if dropped => {
                    return Err(e.context(format!(
                        "seat '{name}' wasn't added; what the earlier one left is already deleted"
                    )));
                }
                r => r?,
            };
            for note in &settled.notes {
                outln!("{note}");
            }
            // The seat is in the config: what is left of adding it goes on, whatever another seat's settings say.
            let unsettled = settled.ok().err();
            if let Some(e) = &unsettled {
                errln!("seat: {e:#}");
            }
            if !of_earlier.is_empty() && leftovers.as_deref() != Some("drop") {
                outln!("kept from the earlier seat '{name}': {of_earlier}");
            }
            let seat = cfg.seat(&name).expect("just added");
            std::fs::create_dir_all(seat.config_dir())?;
            outln!(
                "seat '{name}' added ({} {})",
                if existed { "adopted" } else { "created" },
                seat.config_dir().display()
            );
            if let Some(src) = source {
                let copied = share::copy_setup(&src, seat, had_settings)?;
                outln!("copied from '{}': {}", src.name, copied.items.join(", "));
                if !copied.left_out.is_empty() {
                    outln!(
                        "left with '{}' (its login or plugin data): {}",
                        src.name,
                        copied.left_out.join(", ")
                    );
                }
                if !copied.kept.is_empty() {
                    outln!(
                        "already there, so left as they are: {}",
                        copied.kept.join(", ")
                    );
                }
            }
            if claude::install_hooks(&cfg, seat, &exe)? {
                outln!(
                    "hooks installed (enforcement: {})",
                    cfg.enforcement_of(seat).as_str()
                );
            }
            match seatwise::skills::install(&cfg, seat, &exe, seatwise::skills::Edited::Keep) {
                Ok(done) => outln!(
                    "skills installed in {}{}",
                    paths::contract(&done.dir),
                    seatwise::hybrid::install_note(&done)
                ),
                Err(e) => {
                    outln!("skills not installed ({e:#}): `seat skills install {name}` tries again")
                }
            }
            let names = command_names(&cfg, &seat.name);
            if !names.is_empty() {
                outln!("commands: {} ({})", names.join(", "), reload_hint());
            }
            if claude::read_account(seat).is_none() {
                outln!("next: `seat login {name}`, then `seat link {name}` in its project folders");
            }
            Ok(i32::from(unsettled.is_some()))
        }
        Cmd::Remove {
            seat,
            purge,
            yes,
            dry_run,
        } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?.clone();
            let plan = seatwise::remove::plan(&cfg, &seat);
            for line in plan.lines(purge) {
                outln!("{line}");
            }
            let holders = seatwise::remove::holders_gone(&cfg, &plan, &seat)?;
            let held = seatwise::vault::secrets_of(&holders)?;
            let (gone, stay): (Vec<_>, Vec<_>) = held
                .iter()
                .cloned()
                .partition(|h| h.whose == seatwise::vault::Whose::ThisConfig);
            if !gone.is_empty() {
                outln!(
                    "  to be deleted: its own values of secrets: {} (cannot be undone)",
                    seatwise::vault::names(&gone)
                );
            }
            let (unknown, others): (Vec<_>, Vec<_>) = stay
                .iter()
                .partition(|h| h.whose == seatwise::vault::Whose::Unknown);
            for h in unknown {
                outln!(
                    "  kept: a value of {}, from before seatwise recorded whose it is (before the removal, `{}` \
                     deletes it)",
                    h.name,
                    seatwise::vault::unset_command(&cfg, h)
                );
            }
            if !others.is_empty() {
                outln!(
                    "  kept: another config's values of secrets: {}",
                    seatwise::vault::names(others)
                );
            }
            if !dry_run {
                by_a_person("removing a seat")?;
            }
            if purge {
                seatwise::remove::check_purge(&plan, &cfg)?;
            }
            if dry_run {
                return Ok(0);
            }
            let not_in_use = |cfg: &Config| -> Result<()> {
                let busy = seatwise::remove::in_use(cfg, &seat).map_err(|e| {
                    seatwise::error::UserError::new(format!(
                        "can't tell whether seat '{}' is in use: {e:#}",
                        seat.name
                    ))
                    .resolution(
                        "Quit the sessions that can't be read, or remove it once they and the process list can be",
                    )
                })?;
                if !busy.is_empty() {
                    bail!(
                        seatwise::error::UserError::new(format!(
                            "seat '{}' is in use: {}",
                            seat.name,
                            busy.join(", ")
                        ))
                        .resolution("Quit them, then remove it")
                    );
                }
                Ok(())
            };
            not_in_use(&cfg)?;
            if !yes {
                if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
                    bail!(
                        seatwise::error::UserError::new("nothing removed")
                            .resolution("Pass --yes to remove it")
                    );
                }
                let q = if purge && !plan.default_location {
                    "Remove it and delete its folder? [y/N]"
                } else {
                    "Remove it? [y/N]"
                };
                if !matches!(ask(q)?.as_str(), "y" | "Y" | "yes") {
                    outln!("nothing removed");
                    return Ok(0);
                }
            }
            let mut failed = false;
            let ((), settled) = seatwise::intent::transact_then(
                &seatwise::intent::Ctx {
                    exe: &exe,
                    config: &paths::config_file(),
                },
                |file| {
                    // The question may have waited long. From here on, `save` refuses a config that changed.
                    let now = file.config()?;
                    plan.still_holds(&now)?;
                    if seatwise::vault::secrets_of(&holders)? != held {
                        bail!(
                            seatwise::error::UserError::new(
                                "its secrets changed meanwhile, so nothing was removed"
                            )
                            .resolution("Run it again: it shows what removing the seat means now")
                        );
                    }
                    if !yes {
                        not_in_use(&now)?;
                    }
                    if purge {
                        seatwise::remove::check_purge(&plan, &now)?;
                    }
                    plan.apply(file)
                },
                |after| {
                    outln!("seat '{}' removed", seat.name);
                    if let Err(e) = seatwise::desktop::login::forget(&seat.name) {
                        errln!("seat: what is kept of its desktop login stays: {e:#}");
                        failed = true;
                    }
                    if let Err(e) = seatwise::vault::forget_all(&gone) {
                        let next = if seat.name.eq_ignore_ascii_case(seatwise::config::ALL) {
                            let back = seatwise::remove::take_back(&seat.name, &seat.config_dir());
                            format!("{back} takes it back, to remove it again")
                        } else {
                            format!("`seat add {}` asks about them", seat.name)
                        };
                        errln!("seat: the seat is gone, but its {e:#}; {next}");
                        failed = true;
                    }
                    if !purge || plan.default_location {
                        let done = seatwise::remove::detach(after, &seat, &exe);
                        for note in &done.notes {
                            outln!("{note}");
                        }
                        for what in &done.failed {
                            errln!("seat: {what}");
                        }
                        if !done.failed.is_empty() {
                            errln!(
                                "seat: the seat is out of the config, but its clean-up isn't finished. Repair what is \
                                 named above. Then {} takes it back, to run `seat remove {}` again",
                                seatwise::remove::take_back(&seat.name, &seat.config_dir()),
                                seat.name
                            );
                            failed = true;
                        }
                    }
                    if purge {
                        let done = seatwise::remove::purge(&plan, &seat, after)?;
                        for note in &done.notes {
                            outln!("{note}");
                        }
                        for what in &done.failed {
                            errln!("seat: {what}");
                            failed = true;
                        }
                    }
                    Ok(())
                },
            )?;
            for note in settled.ok()? {
                outln!("{note}");
            }
            if !plan.commands.is_empty() {
                outln!("its commands are gone from new shells ({})", reload_hint());
            }
            Ok(i32::from(failed))
        }
        Cmd::Uninstall { yes, dry_run } => {
            if let Some(text) = seatwise::uninstall::nothing_here()? {
                outln!("{text}");
                return Ok(0);
            }
            let cfg = Config::load()?;
            let plan = seatwise::uninstall::plan(&cfg)?;
            for line in plan.lines(&cfg) {
                outln!("{line}");
            }
            if !dry_run {
                by_a_person("uninstalling seatwise")?;
            }
            if !plan.unseen.is_empty() {
                let (named, drop): (Vec<_>, Vec<_>) = plan
                    .unseen
                    .iter()
                    .map(|(seat, dir)| {
                        (
                            format!("seat '{seat}' ({})", paths::contract(dir)),
                            format!("`seat remove {seat}`"),
                        )
                    })
                    .unzip();
                let e = seatwise::error::UserError::new(format!(
                    "the folder of {} isn't there, so what seatwise put into it can't be taken out",
                    named.join(", ")
                ))
                .resolution(format!(
                    "If it is on a drive, connect it. If it is gone, take the seat out first: {}",
                    drop.join(", ")
                ));
                if !dry_run {
                    bail!(e);
                }
                outln!("{e:#}");
            }
            if dry_run {
                return Ok(0);
            }
            let not_in_use = || -> Result<()> {
                for seat in &cfg.seats {
                    let busy = seatwise::remove::in_use(&cfg, seat).map_err(|e| {
                        seatwise::error::UserError::new(format!(
                            "can't tell whether seat '{}' is in use: {e:#}",
                            seat.name
                        ))
                        .resolution(
                            "Quit the sessions that can't be read, or uninstall once they and the process list can be",
                        )
                    })?;
                    if !busy.is_empty() {
                        bail!(
                            seatwise::error::UserError::new(format!(
                                "seat '{}' is in use: {}",
                                seat.name,
                                busy.join(", ")
                            ))
                            .resolution("Quit them, then uninstall")
                        );
                    }
                }
                Ok(())
            };
            not_in_use()?;
            if !yes {
                if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
                    bail!(
                        seatwise::error::UserError::new("nothing uninstalled")
                            .resolution("Pass --yes to uninstall")
                    );
                }
                if !matches!(
                    ask("Uninstall seatwise? [y/N]")?.as_str(),
                    "y" | "Y" | "yes"
                ) {
                    outln!("nothing uninstalled");
                    return Ok(0);
                }
                // The question may have waited long.
                not_in_use()?;
                let now = Config::load()?;
                if toml::to_string(&now)? != toml::to_string(&cfg)?
                    || seatwise::uninstall::plan(&now)? != plan
                {
                    bail!(
                        seatwise::error::UserError::new(
                            "something changed meanwhile, so nothing was uninstalled"
                        )
                        .resolution("Run it again: it shows what uninstalling means now")
                    );
                }
            }
            let next = seatwise::uninstall::afterwards(&cfg, &exe);
            let done = plan.carry_out(&cfg, &exe);
            for note in &done.notes {
                outln!("{note}");
            }
            if !done.failed.is_empty() {
                bail!(
                    seatwise::error::UserError::new(format!(
                        "not finished: {}",
                        done.failed.join("; ")
                    ))
                    .resolution(format!(
                        "Fix that and run `seat uninstall` again: {}. A seat that can't be fixed can be taken out \
                         with `seat remove <seat>`",
                        plan.left()
                    ))
                );
            }
            outln!("seatwise is uninstalled");
            for line in next {
                outln!("{line}");
            }
            Ok(0)
        }
        Cmd::Clean {
            apply,
            orphans,
            stale,
            yes,
            keychain,
            project,
            json,
        } => {
            let cfg = Config::load()?;
            if let Some(dir) = project {
                let dir = seatwise::paths::expand(&dir.to_string_lossy());
                let plan = seatwise::clean::prune_plan(&cfg, &dir)?;
                if json {
                    outln!(
                        "{}",
                        serde_json::to_string_pretty(
                            &serde_json::json!({"schema": seatwise::machine::SCHEMA, "prune": plan})
                        )?
                    );
                    return Ok(0);
                }
                for line in plan.lines() {
                    outln!("{line}");
                }
                if !apply || !plan.changes() {
                    if plan.changes() {
                        outln!("nothing done; `--apply` prunes it");
                    }
                    return Ok(0);
                }
                by_a_person("pruning a project's allow list")?;
                if !yes && !confirmed("Prune it?", "Pass --yes to prune it")? {
                    outln!("nothing done");
                    return Ok(0);
                }
                let to = seatwise::clean::prune_apply(&plan)?;
                outln!(
                    "pruned: {} rule(s) kept; the file as it was is in the trash ({})",
                    plan.kept.len(),
                    seatwise::paths::contract(&to)
                );
                return Ok(0);
            }
            if keychain {
                let logins = seatwise::clean::keychain(&cfg)?;
                if json {
                    outln!(
                        "{}",
                        serde_json::to_string_pretty(
                            &serde_json::json!({"schema": seatwise::machine::SCHEMA, "logins": logins})
                        )?
                    );
                } else if logins.is_empty() {
                    outln!("no Claude Code login items in the keychain");
                } else {
                    for login in logins {
                        outln!("{}", login.line());
                    }
                }
                return Ok(0);
            }
            let report = seatwise::clean::report(&cfg);
            if json {
                outln!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(0);
            }
            if !apply {
                for line in report.lines() {
                    outln!("{line}");
                }
                return Ok(0);
            }
            by_a_person("cleaning up")?;
            let chosen = report.chosen(orphans, stale);
            if chosen.is_empty() {
                outln!("nothing to move");
                return Ok(0);
            }
            outln!("To the trash:");
            for item in &chosen {
                outln!("{}", item.line());
            }
            if !yes && !confirmed("Move these to the trash?", "Pass --yes to move them")? {
                outln!("nothing done");
                return Ok(0);
            }
            // What was in use may have changed while the question waited.
            let now = seatwise::clean::report(&cfg);
            let still = now.chosen(orphans, stale);
            let chosen: Vec<_> = chosen
                .into_iter()
                .filter(|i| still.iter().any(|s| s.path == i.path))
                .collect();
            let mut failed = 0;
            for item in &chosen {
                if let Err(e) = seatwise::clean::trash(&item.path) {
                    errln!("{}: {e:#}", seatwise::paths::contract(&item.path));
                    failed += 1;
                }
            }
            outln!(
                "moved {} to the trash; empty it to free the space",
                chosen.len() - failed
            );
            Ok(i32::from(failed > 0))
        }
        Cmd::Login { seat, desktop } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            if desktop {
                // Before the sign-in: a refusal after it would leave half of what was asked.
                seatwise::desktop::openable(&cfg, seat)?;
            }
            let code = launch::login(seat)?;
            if code == 0 && seat.org_uuid.is_none() && seat.email.is_none() {
                match pin(seat) {
                    Ok(msg) => outln!("{msg}"),
                    Err(e) => errln!(
                        "seat '{0}': its account isn't pinned, so a sign-in to another one goes unnoticed ({e:#}). To \
                         pin it: seat pin {0}",
                        seat.name
                    ),
                }
            }
            if code == 0 && seat.profile.is_none() {
                offer_profile(&cfg, seat)?;
            }
            if code == 0 && desktop {
                login_desktop(&seat.name, &exe)?;
            }
            Ok(code)
        }
        Cmd::Pin { seat } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            outln!("{}", pin(seat)?);
            Ok(0)
        }
        Cmd::Import {
            what: ImportCmd::Projects { file },
        } => super::run(Cmd::Link {
            owner: None,
            path: None,
            from: Some(file),
        }),
        Cmd::InstallHooks { seats } => {
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                let file = seatwise::settings::file(seat);
                if claude::install_hooks(&cfg, seat, &exe)? {
                    outln!(
                        "seat '{}': hooks installed in {} (enforcement: {})",
                        seat.name,
                        file.display(),
                        cfg.enforcement_of(seat).as_str()
                    );
                } else {
                    outln!(
                        "seat '{}': enforcement is off, no seatwise hooks in {}",
                        seat.name,
                        file.display()
                    );
                }
            }
            Ok(0)
        }
        Cmd::Share { seats, adopt: true } => {
            let cfg = Config::load()?;
            let items = share::adopt(&cfg)?;
            if items.is_empty() {
                outln!("no skills in ~/.claude/skills or ~/.agents/skills");
                return Ok(0);
            }
            write_config(|file| {
                let named = pick_seats(&cfg, &seats)?;
                for seat in named.iter().filter(|s| {
                    s.agent == seatwise::config::Agent::Claude
                        && (!seats.is_empty() || cfg.is_enabled(s))
                }) {
                    let mut list = seat.share.clone();
                    for i in &items {
                        if !list.contains(i) {
                            list.push(i.clone());
                        }
                    }
                    let array: toml_edit::Array = list.iter().map(String::as_str).collect();
                    file.set_seat_value(&seat.name, "share", Some(array.into()))?;
                    outln!("seat '{}': shares {}", seat.name, items.join(", "));
                }
                Ok(())
            })?;
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                for n in share::apply(&cfg, seat)? {
                    outln!("{n}");
                }
            }
            Ok(0)
        }
        Cmd::Share { seats, .. } => {
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                let notes = share::apply(&cfg, seat)?;
                if notes.is_empty() {
                    outln!("seat '{}': shared items up to date", seat.name);
                }
                for n in notes {
                    outln!("{n}");
                }
            }
            Ok(0)
        }
        Cmd::ShellInit { shell } => {
            out!("{}", shell::init(shell, &Config::load()?, &exe));
            Ok(0)
        }
        Cmd::Shim(ShimCmd::Install) => {
            let f = shim::install(&exe)?;
            outln!("wrote {}", f.display());
            if !shim::first_on_path() {
                outln!(
                    "put {} first on PATH, e.g. export PATH=\"{}:$PATH\"",
                    shim::dir().display(),
                    shim::dir().display()
                );
            }
            Ok(0)
        }
        Cmd::Shim(ShimCmd::Uninstall) => {
            outln!(
                "{}",
                if shim::uninstall()? {
                    "shim removed"
                } else {
                    "no shim installed"
                }
            );
            Ok(0)
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "seat", &mut std::io::stdout());
            Ok(0)
        }
        Cmd::Sync(SyncCmd::Restore { seat }) => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            for note in sync::restore(seat, &cfg.track)? {
                outln!("{note}");
            }
            Ok(0)
        }
        Cmd::ConfigPath => {
            outln!("{}", paths::config_file().display());
            Ok(0)
        }
        _ => unreachable!("not one of this module's commands"),
    }
}

/// Pin `seat` to the account it is signed into. Returns a description of what was pinned.
pub(crate) fn pin(seat: &Seat) -> Result<String> {
    let account = claude::account(seat)?.with_context(|| {
        format!(
            "seat '{}' is not signed in (`seat login {}`)",
            seat.name, seat.name
        )
    })?;
    if account.org_uuid.is_none() && account.email.is_none() {
        bail!(
            seatwise::error::UserError::new(format!(
                "nothing pinned: the login of seat '{}' names no organization and no email to hold it to",
                seat.name
            ))
            .resolution("A login with an API key has none. Otherwise sign in again, then pin it")
        );
    }
    let plan = Plan::of(&account);
    write_config(|file| {
        file.pin(
            &seat.name,
            account.org_uuid.as_deref(),
            account.org_name.as_deref(),
            account.email.as_deref(),
            plan.as_ref().map(Plan::key).as_deref(),
        )?;
        Ok(())
    })?;
    Ok(format!(
        "seat '{}' pinned to {} in {}",
        seat.name,
        [
            account.email,
            account.org_name.or(account.org_uuid),
            plan.map(|p| p.label()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", "),
        paths::config_file().display()
    ))
}

/// The second half of `seat login --desktop`: the app takes no login from the command line, so a person signs in there.
fn login_desktop(name: &str, exe: &std::path::Path) -> Result<()> {
    use seatwise::desktop::login::Match;
    // Read again: signing in can have pinned the account.
    let cfg = Config::load()?;
    let seat = cfg.seat_named(name)?;
    for line in seatwise::desktop::open(&cfg, seat, exe)? {
        outln!("{line}");
    }
    let st = seatwise::status::SeatStatus::of(&cfg, seat, exe);
    let who = st.account_label();
    let then = "Then send a prompt in its Code tab: seat compares the two accounts there";
    match st.desktop {
        // What was seen then. Nobody but the app knows who is signed in there now.
        Some(d @ Match::Same(_)) => outln!(
            "the desktop app {}. If it asks, or shows another account, sign in there as {who}. {then}",
            d.text(seat)
        ),
        Some(Match::Different(at)) => outln!(
            "the desktop app was on another account at its last prompt ({}). Sign out there, then sign in as {who}. \
             {then}",
            seatwise::board::ago(at)
        ),
        _ => outln!("if it asks, sign in there with the same account: {who}. {then}"),
    }
    Ok(())
}
