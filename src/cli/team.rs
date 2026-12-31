//! `seat team` and `seat vault`.

use super::*;

pub(crate) fn team_init(
    cfg: &Config,
    description: &str,
    shape: Option<String>,
    seat: Option<String>,
    yes: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    use seatwise::blueprint::{self, Shape};
    by_a_person("setting up a team")?;
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let b = if !description.trim().is_empty() {
        let seat = match seat {
            Some(s) => cfg.seat_named(&s)?.clone(),
            None => cfg
                .seats
                .iter()
                .find(|s| s.enabled)
                .cloned()
                .ok_or_else(|| seatwise::error::UserError::new("no enabled seat to draft with"))?,
        };
        err!("seat '{}' drafts the team...", seat.name);
        blueprint::draft(cfg, &seat, description, exe)?
    } else if let Some(shape) = shape {
        let shape = Shape::parse(&shape)?;
        let seats: Vec<&str> = cfg
            .seats
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.name.as_str())
            .collect();
        let names = shape.roles();
        let roles: Vec<(String, Vec<String>)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let picked = blueprint::default_seats(shape, &seats, i, names.len());
                (
                    n.to_string(),
                    picked.iter().map(|s| s.to_string()).collect(),
                )
            })
            .collect();
        blueprint::template(shape, &roles)
    } else if terminal {
        blueprint::wizard(cfg, &mut std::io::stdin().lock(), &mut std::io::stdout())?
    } else {
        bail!(
            seatwise::error::UserError::new("describe the team, or pick a shape")
                .resolution("seat team init \"a lead and two devs\", or seat team init --shape functional|divisional|hub|pipeline|topologies|matrix|flat")
        );
    };
    b.check(cfg)?;
    outln!("\n{}", b.toml().trim_end());
    if !yes {
        if !terminal {
            bail!(
                seatwise::error::UserError::new("not written").resolution("Pass --yes to write it")
            );
        }
        if !confirmed("Write it to the config?", "Pass --yes to write it")? {
            outln!("not written");
            return Ok(0);
        }
    }
    commit_intent(&seatwise::intent::Intent::Blueprint(Box::new(b)), exe)?;
    outln!("seat team chart shows it; seat team off <role> switches a part off");
    Ok(0)
}

pub(crate) fn team_quickstart(
    cfg: &Config,
    lead: &str,
    team: &str,
    folder: Option<PathBuf>,
    yes: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    by_a_person("setting up a team")?;
    let folder = match folder {
        Some(p) => here_or(Some(p))?,
        None => seatwise::paths::home().join("team-demo"),
    };
    let plan = seatwise::quickstart::plan(cfg, lead, team, folder)?;
    outln!("{}", plan.describe());
    if !yes && !confirmed("Do it?", "Pass --yes to go ahead")? {
        outln!("nothing done");
        return Ok(0);
    }
    seatwise::quickstart::run(&plan, exe)
}

pub(crate) fn team_switch(
    cfg: &Config,
    name: Option<String>,
    on: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    use seatwise::intent::Intent;
    match name {
        Some(n) if cfg.seat(&n).is_some() => {
            let caller = seatwise::team::Caller::here(cfg)?;
            outln!(
                "{}",
                seatwise::team::set_paused(cfg, &caller, &n, !on, None)?
            );
        }
        Some(role) => {
            by_a_person("switching a role")?;
            commit_intent(&Intent::RoleOn { role, on }, exe)?;
        }
        None => {
            by_a_person("switching the team")?;
            commit_intent(&Intent::TeamOn { on }, exe)?;
        }
    }
    Ok(0)
}

pub(crate) fn team_chart(
    cfg: &Config,
    apply: Option<usize>,
    json: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    use seatwise::flow;
    let paused: Vec<String> = cfg
        .seats
        .iter()
        .filter(|s| seatwise::board::paused(&s.name).is_some())
        .map(|s| s.name.clone())
        .collect();
    let f = flow::of(cfg, &seatwise::board::tasks(cfg)?, &paused);
    if let Some(n) = apply {
        by_a_person("applying a suggestion")?;
        let s = f
            .suggestions
            .get(n.wrapping_sub(1))
            .ok_or_else(|| seatwise::error::UserError::not_found(format!("no suggestion {n}")))?;
        let Some(i) = &s.intent else {
            bail!(seatwise::error::UserError::new(format!(
                "suggestion {n} isn't one change; do it by hand: {}",
                s.text
            )));
        };
        commit_intent(i, exe)?;
        return Ok(0);
    }
    if json {
        outln!(
            "{}",
            serde_json::json!({ "schema": 1, "team_on": cfg.team.enabled, "flow": f })
        );
        return Ok(0);
    }
    if cfg.roles.is_empty() {
        outln!("No team yet: seat team init sets one up.");
        return Ok(0);
    }
    for line in chart_lines(cfg, &f, &paused) {
        outln!("{line}");
    }
    Ok(0)
}

/// The org chart as text, roles in the order work reaches them.
pub(crate) fn chart_lines(
    cfg: &Config,
    f: &seatwise::flow::Flow,
    paused: &[String],
) -> Vec<String> {
    let pct = |p: f64| format!("{:.0}%", p * 100.0);
    let mut out = Vec::new();
    let mut head = format!(
        "team {} · {} task(s)",
        if cfg.team.enabled { "on" } else { "off" },
        f.tasks
    );
    if let Some(p) = f.p_done {
        head += &format!(" · {} end done", pct(p));
    }
    if let Some(s) = f.steps {
        head += &format!(" · {s:.1} steps each");
    }
    out.push(head);
    if !f.path.is_empty() {
        let path: Vec<String> = f
            .path
            .iter()
            .map(|(s, p)| format!("{s} ({})", pct(*p)))
            .collect();
        out.push(format!("likeliest way: start → {}", path.join(" → ")));
    }
    out.push(String::new());
    for n in &f.nodes {
        let dot = if n.on { "●" } else { "○" };
        let mut line = format!(
            "{dot} {:<12} {:<4} {} seat(s)  {} in  {} open",
            n.name,
            if n.on { "on" } else { "off" },
            n.seats,
            n.arrived,
            n.open
        );
        if let Some(p) = n.p_done {
            line += &format!("  {} done", pct(p));
        }
        if let Some(sec) = n.mean_secs {
            line += &format!("  ~{}", seatwise::board::span(sec));
        }
        let next: Vec<String> = f
            .out_of(&n.name)
            .iter()
            .take(3)
            .map(|e| format!("{} {}", e.to, pct(e.p)))
            .collect();
        if !next.is_empty() {
            line += &format!("  → {}", next.join(", "));
        }
        out.push(line);
        if let Some(r) = cfg.roles.get(&n.name) {
            for s in &r.seats {
                let state = if paused.contains(s) { " (paused)" } else { "" };
                out.push(format!("    · {s}{state}"));
            }
        }
    }
    if !f.suggestions.is_empty() {
        out.push(String::new());
        out.push("suggestions".into());
        for (i, s) in f.suggestions.iter().enumerate() {
            let apply = if s.intent.is_some() {
                format!("  (seat team chart --apply {})", i + 1)
            } else {
                String::new()
            };
            out.push(format!("  {}. {}{apply}", i + 1, s.text));
        }
    }
    out
}

pub(crate) fn team_cmd(cmd: Option<TeamCmd>, json: bool, exe: &std::path::Path) -> Result<i32> {
    use seatwise::board;
    use seatwise::team::{self, Caller, NewTask};
    let cfg = Config::load()?;
    let caller = || Caller::here(&cfg);
    let joined = |v: &[String]| v.join(" ");
    match cmd {
        None => {
            let roster = team::roster(&cfg);
            if json {
                outln!(
                    "{}",
                    serde_json::json!({ "schema": 1, "members": roster,
                        "pending_requests": board::requests().iter()
                            .filter(|r| r.status == board::Decision::Pending).count() })
                );
                return Ok(0);
            }
            if cfg.roles.is_empty() {
                outln!(
                    "No team yet: seat team init sets one up (or add [role.<name>] sections: docs/teams.md)."
                );
                return Ok(0);
            }
            if !team::on(&cfg) {
                outln!("The team is off: seat team on turns it back on.");
                return Ok(0);
            }
            for m in roster {
                outln!(
                    "{:<12} {:<20} {:<8} {}{}",
                    m.seat,
                    m.roles.join(","),
                    m.state,
                    m.status.clone().unwrap_or_default(),
                    if m.unread + m.open_tasks > 0 {
                        format!("  ({} unread, {} task(s))", m.unread, m.open_tasks)
                    } else {
                        String::new()
                    }
                );
            }
            let pending = board::requests()
                .iter()
                .filter(|r| r.status == board::Decision::Pending)
                .count();
            if pending > 0 {
                outln!("{pending} request(s) wait for you: seat team requests");
            }
            Ok(0)
        }
        Some(TeamCmd::Init {
            description,
            shape,
            seat,
            yes,
        }) => team_init(&cfg, &joined(&description), shape, seat, yes, exe),
        Some(TeamCmd::On { name }) => team_switch(&cfg, name, true, exe),
        Some(TeamCmd::Off { name }) => team_switch(&cfg, name, false, exe),
        Some(TeamCmd::Chart { apply, json }) => team_chart(&cfg, apply, json, exe),
        Some(TeamCmd::Sync { seats }) => {
            let mut failed = false;
            for seat in pick_seats(&cfg, &seats)? {
                let done = seatwise::intent::settle_seat(&cfg, seat, exe);
                failed |= !done.failed.is_empty();
                done.failed.iter().for_each(|f| errln!("{f}"));
                if done.notes.is_empty() && done.failed.is_empty() {
                    outln!("seat '{}': up to date", seat.name);
                }
                done.notes.iter().for_each(|n| outln!("{n}"));
            }
            Ok(i32::from(failed))
        }
        Some(TeamCmd::Send { to, body, subject }) => {
            let reach = team::send(&cfg, &caller()?, &to, subject, &joined(&body))?;
            outln!("sent to {}", reach.join(", "));
            Ok(0)
        }
        Some(TeamCmd::Assign {
            to,
            title,
            body,
            project,
            then,
        }) => {
            let project = project.map(|p| {
                let p = paths::expand(&p);
                std::env::current_dir()
                    .map(|d| d.join(&p))
                    .unwrap_or(p)
                    .display()
                    .to_string()
            });
            let t = team::task_new(
                &cfg,
                &caller()?,
                NewTask {
                    to,
                    title,
                    body,
                    project,
                    then,
                },
            )?;
            outln!("task {} is on the board for {}", t.id, t.to);
            for line in team::blocked_in(&cfg, &t) {
                errln!("warning: {line}");
            }
            Ok(0)
        }
        Some(TeamCmd::Tasks { all, json }) => {
            team::settle_abandoned(&cfg)?;
            let tasks: Vec<_> = board::tasks(&cfg)?
                .into_iter()
                .filter(|t| all || !t.status.finished())
                .collect();
            if json {
                outln!("{}", serde_json::json!({ "schema": 1, "tasks": tasks }));
                return Ok(0);
            }
            if tasks.is_empty() {
                outln!("no tasks");
            }
            for t in tasks {
                outln!(
                    "{:<16} {:<9} {:<10} {}{}",
                    t.id,
                    t.status.as_str(),
                    t.owner.clone().unwrap_or_else(|| t.to.clone()),
                    t.title,
                    t.result
                        .as_ref()
                        .map(|r| format!("  → {}", r.lines().next().unwrap_or_default()))
                        .unwrap_or_default()
                );
            }
            Ok(0)
        }
        Some(TeamCmd::Done { id, result }) | Some(TeamCmd::Fail { id, result })
            if result.is_empty() =>
        {
            bail!(
                seatwise::error::UserError::new(format!("say what came of task {id}"))
                    .resolution(format!("seat team done {id} <result>"))
            )
        }
        Some(TeamCmd::Done { id, result }) => {
            outln!(
                "{}",
                team::task_finish(&cfg, &caller()?, &id, &joined(&result), true)?
            );
            Ok(0)
        }
        Some(TeamCmd::Fail { id, result }) => {
            outln!(
                "{}",
                team::task_finish(&cfg, &caller()?, &id, &joined(&result), false)?
            );
            Ok(0)
        }
        Some(TeamCmd::Cancel { id }) => {
            outln!("{}", team::task_set_open(&cfg, &caller()?, &id, false)?);
            Ok(0)
        }
        Some(TeamCmd::Reopen { id }) => {
            outln!("{}", team::task_set_open(&cfg, &caller()?, &id, true)?);
            Ok(0)
        }
        Some(TeamCmd::Inbox { seat }) => {
            // Someone else's mail is only looked at; the caller's own is read once it is printed.
            let (who, mine) = match seat {
                Some(s) => (cfg.seat_named(&s)?.name.clone(), false),
                None => match caller()? {
                    Caller::Seat(s) => (s, true),
                    Caller::Owner => ("you".to_string(), true),
                },
            };
            let msgs = board::unread(&who);
            let damaged = board::damaged_mail(&who);
            let mut text = String::new();
            if msgs.is_empty() && damaged.is_empty() {
                text = format!("no unread messages for {who}\n");
            }
            for why in &damaged {
                text += &format!("a message can't be read: {why}\n");
            }
            for m in &msgs {
                text += &format!(
                    "{} {} from {}: {}\n",
                    m.id,
                    board::ago(m.at),
                    m.from,
                    m.body.trim()
                );
            }
            if seatwise::output::try_out(&text).is_ok() && mine {
                board::mark_read(&who, &msgs)?;
            }
            Ok(0)
        }
        Some(TeamCmd::Pause { seat, reason }) => {
            outln!(
                "{}",
                team::set_paused(&cfg, &caller()?, &seat, true, reason)?
            );
            Ok(0)
        }
        Some(TeamCmd::Resume { seat }) => {
            outln!(
                "{}",
                team::set_paused(&cfg, &caller()?, &seat, false, None)?
            );
            Ok(0)
        }
        Some(TeamCmd::Requests { all, json }) => {
            let reqs: Vec<_> = board::requests()
                .into_iter()
                .filter(|r| all || r.status == board::Decision::Pending)
                .collect();
            if json {
                outln!("{}", serde_json::json!({ "schema": 1, "requests": reqs }));
                return Ok(0);
            }
            if reqs.is_empty() {
                outln!("no requests wait");
            }
            for r in reqs {
                outln!(
                    "{:<16} {:<9} {:<10} {} {}{}",
                    r.id,
                    r.status.as_str(),
                    r.seat,
                    r.kind.as_str(),
                    r.name,
                    r.why.map(|w| format!(": {w}")).unwrap_or_default()
                );
            }
            Ok(0)
        }
        Some(TeamCmd::Approve { id }) => {
            outln!(
                "{}",
                team::decide(&id, true, None, exe, &seatwise::paths::config_file())?
            );
            Ok(0)
        }
        Some(TeamCmd::Deny { id, reason }) => {
            outln!(
                "{}",
                team::decide(&id, false, reason, exe, &seatwise::paths::config_file())?
            );
            Ok(0)
        }
        Some(TeamCmd::Quickstart {
            lead,
            team,
            folder,
            yes,
            teardown,
            demo,
        }) => {
            if demo {
                seatwise::quickstart::demo(exe)
            } else if teardown {
                by_a_person("taking a team down")?;
                seatwise::quickstart::teardown(exe)
            } else {
                let (Some(lead), Some(team)) = (lead, team) else {
                    bail!(seatwise::error::UserError::new("name two seats"));
                };
                team_quickstart(&cfg, &lead, &team, folder, yes, exe)
            }
        }
        Some(TeamCmd::Work {
            seat,
            permission_mode,
            once,
            every,
            worktree,
            commit,
            args,
        }) => team::work(
            &seat,
            &team::WorkOptions {
                worktree,
                commit,
                once,
                every,
                permission_mode,
                agent_args: args,
            },
            exe,
        ),
    }
}

/// A secret from the terminal without echo, or a line from stdin.
pub(crate) fn read_secret(prompt: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut s = String::new();
        std::io::stdin().read_line(&mut s)?;
        return Ok(s.trim_end_matches(['\r', '\n']).to_string());
    }
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
    use ratatui::crossterm::terminal;
    err!("{prompt}");
    terminal::enable_raw_mode()?;
    let mut s = String::new();
    let result = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Esc => break Err(anyhow::anyhow!("not set")),
                KeyCode::Char('c')
                    if k.modifiers
                        .contains(ratatui::crossterm::event::KeyModifiers::CONTROL) =>
                {
                    break Err(anyhow::anyhow!("not set"));
                }
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Char(c) => s.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    let _ = terminal::disable_raw_mode();
    errln!();
    result.map(|()| s)
}

pub(crate) fn vault_cmd(cmd: VaultCmd, exe: &std::path::Path) -> Result<i32> {
    use seatwise::team::strings;
    use seatwise::vault::{self, Kind};
    let cfg = Config::load()?;
    let entry = |name: &str| {
        cfg.vault.get(name).ok_or_else(|| {
            let names: Vec<&str> = cfg.vault.keys().map(String::as_str).collect();
            anyhow::Error::from(seatwise::error::UserError::not_found(
                seatwise::suggest::unknown("vault entry", name, &names),
            ))
        })
    };
    let from_session = seatwise::privacy::agent();
    let owner_only = || -> Result<()> {
        if from_session {
            bail!(
                seatwise::error::UserError::new(
                    "the vault is managed by a person, not from a session"
                )
                .resolution("Run it in your own terminal, or use seat tui")
                .code(seatwise::error::Code::Refused)
            );
        }
        Ok(())
    };
    let config = seatwise::paths::config_file();
    let commit = |i: &seatwise::intent::Intent| {
        seatwise::intent::commit(
            i,
            &seatwise::intent::Ctx {
                exe,
                config: &config,
            },
        )
    };
    match cmd {
        VaultCmd::List { json } => {
            if json {
                let entries: Vec<_> = cfg
                    .vault
                    .iter()
                    .map(|(n, e)| {
                        let seats: Vec<_> = cfg
                            .seats
                            .iter()
                            .filter(|s| vault::granted(&cfg, e, &s.name))
                            .map(|s| {
                                serde_json::json!({ "seat": s.name,
                                "value": vault::has(e, n, Some(&s.name)).as_str() })
                            })
                            .collect();
                        serde_json::json!({ "name": n, "kind": e.kind.as_str(), "grant": e.grant,
                            "export": e.export, "seats": seats })
                    })
                    .collect();
                outln!("{}", serde_json::json!({ "schema": 1, "entries": entries }));
                return Ok(0);
            }
            if cfg.vault.is_empty() {
                outln!(
                    "The vault is empty: seat vault add <NAME> --kind secret|placeholder|connector"
                );
            }
            for (n, e) in &cfg.vault {
                let seats: Vec<String> = cfg
                    .seats
                    .iter()
                    .filter(|s| vault::granted(&cfg, e, &s.name))
                    .map(|s| {
                        let has = vault::has(e, n, Some(&s.name));
                        if has == vault::Has::NotNeeded {
                            s.name.clone()
                        } else {
                            format!("{} ({})", s.name, has.as_str())
                        }
                    })
                    .collect();
                outln!(
                    "{:<20} {:<12} {}",
                    n,
                    e.kind.as_str(),
                    if seats.is_empty() {
                        "granted to nobody".to_string()
                    } else {
                        seats.join(", ")
                    }
                );
                let scoped: Vec<String> = vault::held_by(e, n)
                    .unwrap_or_default()
                    .iter()
                    .filter(|h| h.starts_with('#'))
                    .map(|h| vault::holder_label(&cfg, Some(h)))
                    .collect();
                if !scoped.is_empty() {
                    outln!("{:<20} scoped to {}", "", scoped.join(", "));
                }
            }
            Ok(0)
        }
        VaultCmd::Add {
            name,
            kind,
            grant,
            note,
            command,
            url,
            args,
        } => {
            owner_only()?;
            let kind = Kind::parse(&kind).ok_or_else(|| {
                seatwise::error::UserError::new("kind is placeholder, secret or connector")
            })?;
            if cfg.vault.contains_key(&name) {
                bail!(seatwise::error::UserError::new(format!(
                    "'{name}' is in the vault already"
                )));
            }
            write_config(|file| {
                file.set(&["vault", &name], "kind", Some(kind.as_str().into()))?;
                if !grant.is_empty() {
                    file.set(&["vault", &name], "grant", Some(strings(&grant)))?;
                }
                if let Some(n) = note {
                    file.set(&["vault", &name], "note", Some(n.into()))?;
                }
                if let Some(c) = command {
                    file.set(&["vault", &name], "command", Some(c.into()))?;
                }
                if let Some(u) = url {
                    file.set(&["vault", &name], "url", Some(u.into()))?;
                }
                if !args.is_empty() {
                    file.set(&["vault", &name], "args", Some(strings(&args)))?;
                }
                Ok(())
            })?;
            outln!("added {} '{name}'", kind.as_str());
            Ok(0)
        }
        VaultCmd::Set {
            name,
            seat,
            scope,
            value,
        } => {
            owner_only()?;
            let e = entry(&name)?;
            if seat.is_some() && scope.is_some() {
                vault::holder_named(&cfg, seat.as_deref(), scope.as_deref())?;
            }
            // A scope is made on first use; the value is held by its reference.
            let seat = match (&seat, &scope) {
                (_, Some(l)) => Some(vault::scope_ref(&cfg, l, |s| {
                    write_config(|file| {
                        file.add_scope(s);
                        Ok(())
                    })
                })?),
                (Some(s), None) => Some(cfg.seat_named(s)?.name.clone()),
                (None, None) => None,
            };
            let cfg = Config::load()?;
            match e.kind {
                Kind::Connector => bail!(seatwise::error::UserError::new(format!(
                    "'{name}' is a connector: it takes its values from placeholders and secrets"
                ))),
                Kind::Placeholder => {
                    let v = match value {
                        Some(v) => v,
                        None => read_secret(&format!("value of {name}: "))?,
                    };
                    write_config(|file| {
                        match &seat {
                            Some(s) => file.set(&["vault", &name, "values"], s, Some(v.into()))?,
                            None => file.set(&["vault", &name], "value", Some(v.into()))?,
                        }
                        Ok(())
                    })?;
                }
                Kind::Secret => {
                    if value.is_some() {
                        bail!(
                            seatwise::error::UserError::new(
                                "a secret is never taken from the command line (it would stay in your history)"
                            )
                            .resolution(format!("seat vault set {name} (it asks), or pipe it in"))
                        );
                    }
                    let v = read_secret(&format!(
                        "{} value of {name} (not shown): ",
                        vault::holder_label(&cfg, seat.as_deref())
                    ))?;
                    if v.is_empty() {
                        bail!(seatwise::error::UserError::new("nothing typed; not set"));
                    }
                    vault::store(&name, seat.as_deref(), &v)?;
                }
            }
            outln!(
                "{name}: {} value set",
                vault::holder_label(&cfg, seat.as_deref())
            );
            Ok(0)
        }
        VaultCmd::Unset { name, seat, scope } => {
            owner_only()?;
            let e = entry(&name)?;
            let seat = vault::holder_named(&cfg, seat.as_deref(), scope.as_deref())?;
            let gone = match e.kind {
                Kind::Secret => vault::forget(&name, seat.as_deref())?,
                Kind::Placeholder => {
                    write_config(|file| {
                        match &seat {
                            Some(s) => file.set(&["vault", &name, "values"], s, None)?,
                            None => file.set(&["vault", &name], "value", None)?,
                        }
                        Ok(())
                    })?;
                    true
                }
                Kind::Connector => false,
            };
            outln!(
                "{name}: {}",
                if gone {
                    "value removed"
                } else {
                    "had no such value"
                }
            );
            Ok(0)
        }
        VaultCmd::Reveal { name, seat, scope } => {
            owner_only()?;
            entry(&name)?;
            let holder = vault::holder_named(&cfg, seat.as_deref(), scope.as_deref())?;
            match vault::reveal(&cfg, &name, holder.as_deref())? {
                Some(v) => {
                    outln!("{v}");
                    Ok(0)
                }
                None => bail!(seatwise::error::UserError::not_found(format!(
                    "{name} has no {} value",
                    vault::holder_label(&cfg, holder.as_deref())
                ))),
            }
        }
        VaultCmd::Import {
            file,
            scope,
            kind,
            grant,
        } => {
            owner_only()?;
            let kind = Kind::parse(&kind)
                .filter(|k| *k != Kind::Connector)
                .ok_or_else(|| seatwise::error::UserError::new("kind is placeholder or secret"))?;
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let (pairs, skipped) = vault::parse_dotenv(&text);
            for (k, _) in &pairs {
                if let Some(e) = cfg.vault.get(k)
                    && e.kind != kind
                {
                    bail!(seatwise::error::UserError::new(format!(
                        "{k} is a {} in the vault already, not a {}",
                        e.kind.as_str(),
                        kind.as_str()
                    )));
                }
            }
            let holder = match &scope {
                Some(l) => Some(vault::scope_ref(&cfg, l, |s| {
                    write_config(|f| {
                        f.add_scope(s);
                        Ok(())
                    })
                })?),
                None => None,
            };
            write_config(|f| {
                for (k, v) in &pairs {
                    if !cfg.vault.contains_key(k) {
                        f.set(&["vault", k], "kind", Some(kind.as_str().into()))?;
                        if !grant.is_empty() {
                            f.set(&["vault", k], "grant", Some(strings(&grant)))?;
                        }
                    }
                    if kind == Kind::Placeholder {
                        match &holder {
                            Some(h) => {
                                f.set(&["vault", k, "values"], h, Some(v.as_str().into()))?
                            }
                            None => f.set(&["vault", k], "value", Some(v.as_str().into()))?,
                        }
                    }
                }
                Ok(())
            })?;
            if kind == Kind::Secret {
                for (k, v) in &pairs {
                    vault::store(k, holder.as_deref(), v)?;
                }
            }
            let cfg = Config::load()?;
            outln!(
                "imported {} {}s ({}){}",
                pairs.len(),
                kind.as_str(),
                vault::holder_label(&cfg, holder.as_deref()),
                if skipped.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; skipped {} (empty or not a vault name)",
                        skipped.join(", ")
                    )
                }
            );
            Ok(0)
        }
        VaultCmd::Pull { dir, all, force } => {
            if all || force {
                // Secrets in a file the agent can read, or the loss of one of the user's: a person decides that.
                owner_only()?;
            }
            let cwd = std::env::current_dir()?;
            let dir = match dir {
                Some(d) => seatwise::folders::normalize(&d, &cwd),
                None => cwd,
            };
            let (file, n) = vault::pull(&cfg, &dir, all, force)?;
            outln!("wrote {n} values to {}", seatwise::paths::contract(&file));
            Ok(0)
        }
        VaultCmd::Grant { name, to } => {
            owner_only()?;
            let i = seatwise::intent::Intent::Grant { entry: name, to };
            for line in commit(&i)? {
                outln!("{line}");
            }
            Ok(0)
        }
        VaultCmd::Revoke { name, from } => {
            owner_only()?;
            let i = seatwise::intent::Intent::Revoke { entry: name, from };
            for line in commit(&i)? {
                outln!("{line}");
            }
            Ok(0)
        }
        VaultCmd::Run { name, seat } => vault::run(&cfg, &name, &seat),
        VaultCmd::Headers { name, seat } => {
            seatwise::output::passthrough();
            outln!("{}", vault::headers(&cfg, &name, &seat)?);
            Ok(0)
        }
    }
}
