//! Which seat may work where, and what is switched on: `link`, `unlink`, `owner`, `enable`, `disable`, `command`.

use super::*;

pub(super) fn run(cmd: Cmd) -> Result<i32> {
    match cmd {
        Cmd::Link {
            from: Some(file), ..
        } => {
            let cfg = Config::load()?;
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let mut entries = Vec::new();
            let mut errors = Vec::new();
            for (n, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((owner, path)) = line.split_once(char::is_whitespace) else {
                    errors.push(format!("line {}: expected `<owner> <path>`", n + 1));
                    continue;
                };
                let owner = match owner {
                    seatwise::config::ANY | seatwise::config::NONE => owner.to_string(),
                    s => match cfg.seat(s) {
                        Some(seat) => seat.name.clone(),
                        None => {
                            errors.push(format!("line {}: unknown seat '{s}'", n + 1));
                            continue;
                        }
                    },
                };
                let path = seatwise::paths::expand(path.trim());
                if !path.is_absolute() {
                    errors.push(format!(
                        "line {}: {} is not an absolute path (or ~/...)",
                        n + 1,
                        path.display()
                    ));
                    continue;
                }
                entries.push((owner, path));
            }
            if !errors.is_empty() {
                bail!("nothing written:\n  {}", errors.join("\n  "));
            }
            write_config(|file| {
                for (owner, path) in &entries {
                    file.link(path, owner);
                }
                Ok(())
            })?;
            for (owner, path) in &entries {
                outln!("{}: {owner}", path.display());
            }
            Ok(0)
        }
        Cmd::Link { owner, path, .. } => {
            let cfg = Config::load()?;
            let owner = owner.expect("required without --from");
            let owner = match owner.as_str() {
                seatwise::config::ANY | seatwise::config::NONE => owner,
                s => cfg
                    .seat_named(s)
                    .map_err(|e| {
                        seatwise::error::UserError::not_found(format!(
                            "{e}; or use \"any\" / \"none\""
                        ))
                    })?
                    .name
                    .clone(),
            };
            let path = here_or(path)?;
            write_config(|file| {
                file.link(&path, &owner);
                Ok(())
            })?;
            outln!("{}: {owner}", path.display());
            Ok(0)
        }
        Cmd::Unlink {
            missing: true, yes, ..
        } => {
            let gone = seatwise::edit::missing_folders()?;
            if gone.is_empty() {
                outln!("every folder entry exists");
                return Ok(0);
            }
            if !yes {
                outln!("Not there now, for good or on a drive that isn't mounted:");
                for p in &gone {
                    outln!("  {p}");
                }
                if !confirmed(
                    "Remove these entries from the config?",
                    "To remove them: seat unlink --missing --yes. One only: seat unlink <path>",
                )? {
                    outln!("nothing changed");
                    return Ok(0);
                }
            }
            let removed = write_config(|file| {
                let now = file.unlink_missing();
                if now != gone {
                    bail!(
                        "which folders are missing changed meanwhile; nothing removed, run it again"
                    );
                }
                Ok(now)
            })?;
            for p in removed {
                outln!("{p}: entry removed (folder doesn't exist)");
            }
            Ok(0)
        }
        Cmd::Unlink { path, .. } => {
            let path = here_or(path)?;
            write_config(|file| {
                if !file.unlink(&path) {
                    bail!(
                        "{} has no entry of its own (see `seat owner`)",
                        path.display()
                    );
                }
                Ok(())
            })?;
            outln!("{}: entry removed", path.display());
            Ok(0)
        }
        Cmd::Owner { path, json } => {
            let cfg = Config::load()?;
            let p = here_or(path)?;
            if json {
                outln!("{}", seatwise::machine::owner(&cfg, &p));
                return Ok(0);
            }
            let refuses = |s: &Seat| {
                cfg.enforcement_of(s) == seatwise::config::Enforcement::Strict
                    && seatwise::guard::check_start(&cfg, s, &p).is_err()
            };
            let owner = match folders::owner_of(&cfg, &p) {
                Some(Owner::Seat(s)) => s.to_string(),
                Some(Owner::Any) => "any (shared start folder)".into(),
                Some(Owner::Nobody) => "none (closed: `seat run auto` starts nothing here)".into(),
                // The only folder `auto` starts a seat in without it being the owner.
                None => match seatwise::launch::auto_seat(&cfg, &p) {
                    Some(s) => format!(
                        "unassigned; `seat run auto` {} '{}' (default_seat){}",
                        if refuses(s) { "picks" } else { "starts" },
                        s.name,
                        if refuses(s) {
                            ", and its guard refuses the start here"
                        } else {
                            ""
                        }
                    ),
                    None => "unassigned".into(),
                },
            };
            outln!("{}: {owner}", p.display());
            Ok(0)
        }
        Cmd::Command { cmd, json } => command_cmd(cmd.unwrap_or(CommandCmd::List { json }), json),
        Cmd::Enable { target } => {
            outln!("{}", toggle(&target, true)?);
            Ok(0)
        }
        Cmd::Disable { target } => {
            outln!("{}", toggle(&target, false)?);
            Ok(0)
        }
        _ => unreachable!("not one of this module's commands"),
    }
}

/// `seat enable/disable <target>`.
pub(crate) fn toggle(target: &str, on: bool) -> Result<String> {
    let cfg = Config::load()?;
    let (kind, name) = match target.split_once(':') {
        Some((k, n)) => (Some(k), n),
        None => (None, target),
    };
    let mut kinds = Vec::new();
    if kind.is_none_or(|k| k == "seat") && cfg.seat(name).is_some() {
        kinds.push("seat");
    }
    if kind.is_none_or(|k| k == "agent") && (name == "claude" || name == "codex") {
        kinds.push("agent");
    }
    if kind.is_none_or(|k| k == "preset") && seatwise::preset::get(&cfg, name).is_some() {
        kinds.push("preset");
    }
    if kind.is_none_or(|k| k == "group") && cfg.groups.iter().any(|g| g.name == name) {
        kinds.push("group");
    }
    if kind.is_none() && name == "sentinel" {
        kinds.push("sentinel");
    }
    if kind.is_none_or(|k| k == "command") && cfg.commands.contains_key(name) {
        kinds.push("command");
    }
    let kind = match kinds.as_slice() {
        [k] => *k,
        [] => bail!(seatwise::error::UserError::not_found(format!(
            "nothing named '{target}': use a seat, agent:claude|codex, preset:<name>, group:<name>, command:<name> or sentinel"
        ))),
        many => bail!(
            "'{name}' is a {}; say which, e.g. {}:{name}",
            many.join(" and a "),
            many[0]
        ),
    };
    write_config(|file| {
        let default_on = |on: bool| (!on).then(|| toml_edit::Value::from(false));
        match kind {
            "seat" => file.set_seat_enabled(&cfg.seat(name).expect("checked").name, on)?,
            "agent" => file.set(&["agents"], name, default_on(on))?,
            "preset" => file.set_preset_enabled(&cfg, name, on)?,
            "group" => file.set_group(name, "enabled", default_on(on))?,
            "command" => file.set(&["command", name], "enabled", default_on(on))?,
            _ => file.set(&["sentinel"], "enabled", Some(on.into()))?,
        }
        Ok(())
    })?;
    let state = if on { "enabled" } else { "disabled" };
    Ok(if kind == "sentinel" {
        format!("sentinel {state}")
    } else {
        format!("{kind} '{name}' {state}")
    })
}

/// The commands that start a seat, as a new shell gets them.
pub(crate) fn command_names(cfg: &Config, seat: &str) -> Vec<String> {
    shell::commands(cfg)
        .into_iter()
        .filter(|c| c.enabled && c.seat == seat)
        .map(|c| c.name)
        .collect()
}

/// How this shell picks up a change to the commands (new shells read `seat shell-init` themselves).
pub(crate) fn reload_hint() -> String {
    let sh = std::env::var("SHELL").unwrap_or_default();
    let line = if sh.ends_with("fish") {
        "seat shell-init fish | source"
    } else if sh.ends_with("bash") {
        "eval \"$(seat shell-init bash)\""
    } else if cfg!(windows) && sh.is_empty() {
        "seat shell-init powershell | Out-String | Invoke-Expression"
    } else {
        "eval \"$(seat shell-init zsh)\""
    };
    format!("new shells have them; in this one: {line}")
}

pub(crate) fn on_off(value: &str) -> Result<bool> {
    match value {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        v => bail!(seatwise::error::UserError::new(format!(
            "'{v}' is not on or off"
        ))),
    }
}

pub(crate) fn command_cmd(cmd: CommandCmd, json_flag: bool) -> Result<i32> {
    let cfg = Config::load()?;
    match cmd {
        CommandCmd::List { json } => {
            let all = shell::commands(&cfg);
            if json || json_flag {
                outln!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"schema": 1, "commands": all})
                    )?
                );
                return Ok(0);
            }
            if all.is_empty() {
                outln!(
                    "no commands: `seat add <name>` adds a seat, `seat command add` one of your own"
                );
                return Ok(0);
            }
            let mut rows = vec![["COMMAND", "ON", "FROM", "RUNS"].map(String::from).to_vec()];
            for c in &all {
                let from = match c.source {
                    shell::Source::Claude => "shell.override_claude",
                    shell::Source::Seat => "seat",
                    shell::Source::Alias => "alias",
                    shell::Source::Desktop => "desktop",
                    shell::Source::Custom => "yours",
                };
                let mut runs = format!("seat {}", c.argv().join(" "));
                if let Some(d) = &c.description {
                    runs += &format!("  ({d})");
                }
                rows.push(vec![
                    c.name.clone(),
                    if c.enabled { "on" } else { "off" }.into(),
                    from.into(),
                    runs,
                ]);
            }
            out!("{}", seatwise::status::table(&rows));
            outln!(
                "seat command add <name> <seat> adds one; [shell] and [command.*] in the config: docs/commands.md"
            );
            Ok(0)
        }
        CommandCmd::Add {
            name,
            seat,
            with,
            home,
            desktop,
            description,
            replace,
            args,
        } => {
            if cfg.commands.contains_key(&name) && !replace {
                bail!(
                    seatwise::error::UserError::new(format!("you already have a command '{name}'"))
                        .resolution("Pass --replace to change it")
                );
            }
            let seat = match seat.as_str() {
                "auto" => seat,
                s => cfg.seat_named(s)?.name.clone(),
            };
            let replaces = shell::commands(&cfg)
                .into_iter()
                .find(|c| c.name == name && c.source != shell::Source::Custom);
            let cfg = write_config(|file| {
                file.set_command(
                    &name,
                    &seatwise::config::CommandDef {
                        seat,
                        with,
                        home,
                        args,
                        desktop,
                        description,
                        enabled: true,
                    },
                )?;
                file.config()
            })?;
            let c = shell::commands(&cfg)
                .into_iter()
                .find(|c| c.name == name)
                .expect("just added");
            outln!("{name}: seat {}", c.argv().join(" "));
            if let Some(r) = replaces {
                outln!(
                    "it replaces the generated {name}, which ran: seat {}",
                    r.argv().join(" ")
                );
            }
            if !c.enabled {
                outln!("it is off while its seat is off, or (for --desktop) on anything but macOS");
            }
            outln!("{}", reload_hint());
            Ok(0)
        }
        CommandCmd::Remove { name } => {
            write_config(|file| {
                if !file.remove_command(&name) {
                    let generated = shell::commands(&cfg).into_iter().any(|c| c.name == name);
                    bail!(seatwise::error::UserError::new(if generated {
                    format!("'{name}' is a generated command, not one of yours")
                } else {
                    format!("no command '{name}' of yours")
                })
                .resolution(if generated {
                    "Switch it off with `seat command seat <seat> off`, or `seat command set aliases off`"
                } else {
                    "seat command list shows them"
                }));
                }
                Ok(())
            })?;
            outln!("command '{name}' removed ({})", reload_hint());
            Ok(0)
        }
        CommandCmd::Set { option, value } => {
            let (key, v): (&str, toml_edit::Value) = match option.as_str() {
                "prefix" | "codex-prefix" | "desktop-prefix" => {
                    (&option, value.as_str().into())
                }
                "seats" | "aliases" | "desktop" => (&option, on_off(&value)?.into()),
                "claude" | "override-claude" => ("override_claude", on_off(&value)?.into()),
                o => bail!(
                    seatwise::error::UserError::new(format!("no command option '{o}'")).resolution(
                        "Use prefix, codex-prefix, desktop-prefix, seats, aliases, desktop or claude"
                    )
                ),
            };
            let key = key.replace('-', "_");
            let default = toml::Value::try_from(seatwise::config::ShellOptions::default())?;
            let is_default = default
                .get(&key)
                .is_some_and(|d| d.to_string() == v.to_string().trim());
            write_config(|file| file.set(&["shell"], &key, (!is_default).then_some(v)))?;
            outln!("shell.{key} = {value} ({})", reload_hint());
            Ok(0)
        }
        CommandCmd::Seat { seat, state } => {
            let on = on_off(&state)?;
            let name = cfg.seat_named(&seat)?.name.clone();
            write_config(|file| {
                file.set_seat_value(&name, "commands", (!on).then(|| false.into()))
            })?;
            outln!(
                "seat '{name}': its commands are {} ({})",
                if on { "on" } else { "off" },
                reload_hint()
            );
            Ok(0)
        }
    }
}
