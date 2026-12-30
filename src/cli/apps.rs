//! The desktop apps and terminals: `desktop`, `update`, `term`, `hybrid`, `url`.

use super::*;

pub(super) fn run(cmd: Cmd, exe: PathBuf) -> Result<i32> {
    match cmd {
        Cmd::Desktop {
            seat,
            own_folder,
            quit,
            restart,
            update,
            yes,
            anyway,
            timeout,
        } => {
            let cfg = Config::load()?;
            if update {
                // From a session inside the app, quitting it would end this command with every window closed.
                if yes {
                    by_a_person("quitting and restarting the desktop apps")?;
                }
                seatwise::desktop::update(
                    &cfg,
                    &mut seatwise::desktop::Local {
                        cfg: &cfg,
                        exe: &exe,
                    },
                    yes,
                    anyway,
                    std::time::Duration::from_secs(timeout.saturating_mul(60)),
                    &mut |line| outln!("{line}"),
                )?;
                return Ok(0);
            }
            let lines = match seat {
                None => seatwise::desktop::status(&cfg, &exe),
                Some(s) => {
                    let seat = cfg.seat_named(&s)?;
                    if own_folder {
                        seatwise::desktop::own_folder(&cfg, seat)?
                    } else if quit {
                        seatwise::desktop::quit(&cfg, seat)?
                    } else if restart {
                        seatwise::desktop::restart(&cfg, seat, &exe)?
                    } else {
                        seatwise::desktop::open(&cfg, seat, &exe)?
                    }
                }
            };
            for l in lines {
                outln!("{l}");
            }
            Ok(0)
        }
        Cmd::Update { yes } => {
            let cfg = Config::load()?;
            let failed = seatwise::update::update(
                &cfg,
                &exe,
                yes,
                &mut |line| outln!("{line}"),
                &mut |why| errln!("seat: update: {why}"),
            );
            Ok(i32::from(failed))
        }
        Cmd::Term {
            seat,
            with,
            home,
            dir,
            print,
            args,
        } => {
            let cfg = Config::load()?;
            let seat = match seat {
                Some(s) => cfg.seat_named(&s)?.name.clone(),
                None => {
                    link::current_seat(&cfg).map_or_else(|| "auto".to_string(), |s| s.name.clone())
                }
            };
            let dir = match dir {
                Some(d) => d,
                None => std::env::var_os("CLAUDE_PROJECT_DIR")
                    .map(PathBuf::from)
                    .map_or_else(std::env::current_dir, Ok)?,
            };
            let dir = folders::normalize(&dir, &std::env::current_dir()?);
            let with = if with.is_empty() {
                cfg.terminal.profile.iter().cloned().collect()
            } else {
                with
            };
            let words = seatwise::term::run_words(&exe, &seat, &with, home, &args);
            let line = seatwise::term::shell_line(&dir, &words);
            if print {
                outln!("{line}");
                return Ok(0);
            }
            seatwise::term::open(&cfg, &dir, &line)?;
            let with_note = if with.is_empty() {
                String::new()
            } else {
                format!(" with {}", with.join(", "))
            };
            outln!(
                "opened a terminal: seat {seat}{with_note}, in {}",
                dir.display()
            );
            Ok(0)
        }
        Cmd::Hybrid {
            seat,
            dir,
            with,
            preset,
            link,
            check,
            no_open,
            print,
            json,
        } => {
            let opts = seatwise::hybrid::Options {
                seat,
                dir,
                with,
                preset,
                link,
                check,
                no_open,
                print,
            };
            if json {
                let cfg = Config::load()?;
                let plan = seatwise::hybrid::plan(&cfg, &exe, &opts)?;
                outln!("{}", serde_json::to_string_pretty(&plan)?);
                return Ok(0);
            }
            for line in seatwise::hybrid::run(&exe, &opts)? {
                outln!("{line}");
            }
            Ok(0)
        }
        Cmd::Url { url, copy } => {
            if copy {
                let cfg = Config::load().ok();
                let seat = cfg.as_ref().and_then(link::current_seat);
                link::copy(&url, seat.map(|s| s.name.as_str())).map(|()| 0)
            } else {
                link::open(&url).map(|()| 0)
            }
        }
        _ => unreachable!("not one of this module's commands"),
    }
}
