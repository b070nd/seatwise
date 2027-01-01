//! What a session runs with: profiles, presets, folder groups and settings.

use super::*;
use seatwise::claude::HookState;
use seatwise::config::Enforcement;

pub(super) fn run(cmd: Cmd) -> Result<i32> {
    match cmd {
        Cmd::Profile {
            seat: seat_name,
            name: Some(name),
            ..
        } if seatwise::compact::tier(&name).is_some()
            && !Config::load()?.profiles.contains_key(&name) =>
        {
            // A compaction tier is enforced on the seat, next to its usage profile, not instead of it.
            compact_cmd(Some(seat_name), Some(name))
        }
        Cmd::Compact { seat, value } => compact_cmd(seat, value),
        Cmd::Sandbox { seat, level } => sandbox_cmd(seat, level),
        Cmd::Guard { target, level } => guard_cmd(target, level),
        Cmd::Profile { seat, name, usage } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            match name {
                Some(name) => {
                    plan::apply(&cfg, seat, &name)?;
                    write_config(|file| file.set_seat(&seat.name, "profile", &name))?;
                    outln!(
                        "seat '{}': profile '{name}' applied to {}",
                        seat.name,
                        seatwise::settings::file(seat).display()
                    );
                }
                None => {
                    let account = claude::read_account(seat)
                        .with_context(|| format!("seat '{}' is not signed in", seat.name))?;
                    let plan = Plan::of(&account).with_context(|| {
                        format!("seat '{}': the account file names no plan", seat.name)
                    })?;
                    let live = if usage {
                        Some(usage::fetch(seat)?)
                    } else {
                        None
                    };
                    outln!("seat '{}': {} plan", seat.name, plan.label());
                    if seat.agent != seatwise::config::Agent::Claude {
                        outln!(
                            "  usage profiles are Claude Code settings; Codex has its own in config.toml"
                        );
                        return Ok(0);
                    }
                    let s = plan::suggest(&plan, live.as_ref());
                    if account.extra_usage {
                        outln!("  extra usage is on: use beyond the plan is billed");
                    }
                    if let Some(u) = &live {
                        for line in usage::render(u, usage::now()) {
                            outln!("  {line}");
                        }
                    }
                    outln!(
                        "  current profile: {}",
                        seat.profile.as_deref().unwrap_or("none")
                    );
                    outln!("  suggested: {} ({})", s.profile, s.why);
                    outln!("profiles:");
                    for (n, d) in plan::all(&cfg) {
                        outln!("  {n:<9} {d}");
                    }
                    outln!("apply: seat profile {} {}", seat.name, s.profile);
                }
            }
            Ok(0)
        }
        Cmd::Explain {
            path,
            seat,
            with,
            json,
        } => {
            let cfg = Config::load()?;
            let dir = here_or(path)?;
            let seat = match seat {
                Some(s) => cfg.seat_named(&s)?,
                None => seat_here(&cfg, &dir)
                    .with_context(|| format!("no seat for {}; pass --seat", dir.display()))?,
            };
            if json {
                outln!("{}", seatwise::machine::explain(&cfg, seat, &dir, &with)?);
            } else {
                out!("{}", seatwise::preset::explain(&cfg, seat, &dir, &with)?);
            }
            Ok(0)
        }
        Cmd::Preset(PresetCmd::List) => {
            let cfg = Config::load()?;
            let mut rows = vec![
                ["PRESET", "ON", "PROFILES", "USED BY", "WHAT IT IS FOR"]
                    .map(String::from)
                    .to_vec(),
            ];
            for p in seatwise::preset::all(&cfg) {
                let used: Vec<&str> = cfg
                    .groups
                    .iter()
                    .filter(|g| g.preset == p.name)
                    .map(|g| g.name.as_str())
                    .collect();
                rows.push(vec![
                    if p.builtin {
                        p.name.clone()
                    } else {
                        format!("{} (yours)", p.name)
                    },
                    if p.enabled { "yes" } else { "no" }.into(),
                    p.profiles.join("+"),
                    if used.is_empty() {
                        "-".into()
                    } else {
                        used.join(", ")
                    },
                    p.description.clone(),
                ]);
            }
            out!("{}", status::table(&rows));
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Search {
            query,
            experimental,
            env,
            all,
        }) => {
            use seatwise::catalog::{Filter, Kind};
            let hits = seatwise::catalog::search(
                &query.join(" "),
                Filter {
                    experimental,
                    kind: env.then_some(Kind::Env),
                    deprecated: all,
                },
            );
            if hits.is_empty() {
                outln!("nothing matches; `seat settings search` lists everything");
                return Ok(1);
            }
            let mut rows = vec![
                ["KEY", "VALUE", "", "WHAT IT DOES"]
                    .map(String::from)
                    .to_vec(),
            ];
            for e in &hits {
                let mark = match e.stability.as_str() {
                    "experimental" => "exp",
                    "deprecated" => "old",
                    _ => "",
                };
                let mut value = e.type_label();
                if value.chars().count() > 28 {
                    value = value.chars().take(27).collect::<String>() + "…";
                }
                rows.push(vec![e.name.clone(), value, mark.into(), e.meaning.clone()]);
            }
            out!("{}", seatwise::status::table(&rows));
            outln!(
                "\n{} of them. `seat settings show <key>` for details. Catalog checked {}.",
                hits.len(),
                seatwise::catalog::CHECKED
            );
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Show { key }) => {
            let Some(e) = seatwise::catalog::lookup(&key) else {
                let mut near = seatwise::catalog::near(&key);
                near.extend(seatwise::catalog::search(&key, Default::default()));
                near.dedup_by(|a, b| a.name == b.name);
                errln!("seat: {key} is not in the settings catalog");
                for e in near.iter().take(5) {
                    errln!("  did you mean {}?", e.name);
                }
                return Ok(1);
            };
            out!("{}", seatwise::catalog::describe(e));
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Check { name, file, target }) => {
            use seatwise::catalog::{Level, Target};
            let cfg = Config::load()?;
            let target = match target.as_deref() {
                None | Some("session") => Target::Session,
                Some("local") | Some("project") => Target::Local,
                Some("user") => Target::User,
                Some(other) => anyhow::bail!("unknown target '{other}': session, local or user"),
            };
            let (what, settings) = match (name, file) {
                (_, Some(f)) => (
                    f.display().to_string(),
                    serde_json::from_str(&std::fs::read_to_string(&f)?)
                        .with_context(|| format!("{} is not JSON", f.display()))?,
                ),
                (Some(n), None) => match seatwise::preset::get(&cfg, &n) {
                    Some(p) => (
                        format!("preset '{n}'"),
                        seatwise::preset::settings(&cfg, &p),
                    ),
                    None => (
                        format!("profile '{n}'"),
                        seatwise::plan::settings_of(&cfg, &n)
                            .with_context(|| format!("no preset or profile named '{n}'"))?,
                    ),
                },
                (None, None) => anyhow::bail!("name a preset or profile, or pass --file"),
            };
            let problems = seatwise::catalog::check(&settings, target);
            if problems.is_empty() {
                outln!("{what}: no problems for {}", target.label());
                return Ok(0);
            }
            outln!("{what}, applied in {}:", target.label());
            out!("{}", seatwise::catalog::report(&problems));
            Ok(if problems.iter().any(|p| p.level == Level::Error) {
                1
            } else {
                0
            })
        }
        Cmd::Preset(PresetCmd::New {
            name,
            from,
            description,
            interactive,
        }) => {
            let cfg = Config::load()?;
            if cfg.presets.contains_key(&name) {
                anyhow::bail!("preset '{name}' exists; `seat preset edit {name}` changes it");
            }
            let mut d = match from.as_deref() {
                None => seatwise::draft::Draft::new(&name),
                Some(f) if seatwise::preset::get(&cfg, f).is_some() => {
                    seatwise::draft::Draft::from_preset(&cfg, f, &name)?
                }
                Some(f) => seatwise::draft::Draft::from_profile(&cfg, f, &name)?,
            };
            if let Some(text) = description {
                d.description = text;
            }
            preset_session(&cfg, d, interactive)
        }
        Cmd::Preset(PresetCmd::Edit { name }) => {
            let cfg = Config::load()?;
            let d = seatwise::draft::Draft::from_preset(&cfg, &name, &name)?;
            preset_session(&cfg, d, true)
        }
        Cmd::Preset(PresetCmd::Set { name, key, value }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            let notes = d.set(&cfg, &key, &value)?;
            write_config(|file| d.save(&cfg, file))?;
            outln!("preset '{name}': {key} = {value}");
            for n in notes {
                outln!("{}: {}", if n.cost { "warning" } else { "note" }, n.message);
            }
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Unset { name, key }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            if !d.unset(&key) {
                outln!("preset '{name}' doesn't set {key}");
                return Ok(1);
            }
            write_config(|file| d.save(&cfg, file))?;
            outln!("preset '{name}': {key} removed");
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Profiles { name, profiles }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            d.set_profiles(&cfg, &profiles)?;
            write_config(|file| d.save(&cfg, file))?;
            outln!(
                "preset '{name}': profiles {}",
                if profiles.is_empty() {
                    "-".into()
                } else {
                    profiles.join(" + ")
                }
            );
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Options {
            name,
            query,
            experimental,
        }) => {
            let cfg = Config::load()?;
            let d = draft_of(&cfg, &name).unwrap_or_else(|_| seatwise::draft::Draft::new(&name));
            let options = d.options(&cfg, &query.join(" "), experimental);
            outln!(
                "preset '{name}' is applied in {}; these settings can go in it:",
                d.target.label()
            );
            for o in &options {
                let now = o
                    .current
                    .as_ref()
                    .map(|v| format!("  [now {v}]"))
                    .unwrap_or_default();
                let exp = if o.entry.experimental() {
                    "  (experimental)"
                } else {
                    ""
                };
                let values = if o.values.is_empty() {
                    o.entry.type_label()
                } else {
                    o.values.join(" | ")
                };
                outln!(
                    "{}{exp}{now}\n    {}\n    values: {values}",
                    o.entry.name,
                    o.entry.meaning
                );
                if !o.entry.suggest.is_empty() {
                    outln!("    try: {}", o.entry.suggest.join(" | "));
                }
                if let Some(h) = o.entry.high_text() {
                    outln!("    warns {h}");
                }
                if let Some(b) = &o.blocked {
                    outln!("    not now: {b}");
                }
            }
            outln!(
                "{} setting(s). `seat preset set {name} <key> <value>` sets one.",
                options.len()
            );
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Show { name }) => {
            let cfg = Config::load()?;
            let p = seatwise::preset::get(&cfg, &name).ok_or_else(|| {
                seatwise::error::UserError::not_found(seatwise::preset::unknown(&cfg, &name))
            })?;
            outln!("{}: {}", p.name, p.description);
            outln!(
                "{}",
                serde_json::to_string_pretty(&seatwise::preset::settings(&cfg, &p))?
            );
            Ok(0)
        }
        Cmd::Group(GroupCmd::List) => {
            let cfg = Config::load()?;
            let mut rows = vec![
                [
                    "GROUP", "ON", "PRESET", "APPLY", "SOURCES", "CHECK", "PATHS",
                ]
                .map(String::from)
                .to_vec(),
            ];
            for g in &cfg.groups {
                rows.push(vec![
                    g.name.clone(),
                    if g.enabled { "yes" } else { "no" }.into(),
                    g.preset.clone(),
                    g.apply.unwrap_or(cfg.preset_apply).as_str().into(),
                    g.sources.as_ref().map_or("all".into(), |s| s.join(",")),
                    match g.check.as_ref().and_then(|c| c.enabled) {
                        Some(true) => "on",
                        Some(false) => "off",
                        None => "-",
                    }
                    .into(),
                    g.paths.join(", "),
                ]);
            }
            if cfg.groups.is_empty() {
                outln!("no folder groups: `seat group add` makes one");
            } else {
                out!("{}", status::table(&rows));
            }
            Ok(0)
        }
        Cmd::Group(GroupCmd::Add {
            path,
            name,
            preset,
            apply,
            sources,
        }) => {
            let cfg = Config::load()?;
            let dir = here_or(path)?;
            let terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
            let name = name.unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "group".into())
            });
            // Said before any question is asked.
            if cfg.groups.iter().any(|g| g.name == name) {
                bail!(
                    seatwise::error::UserError::new(format!("group '{name}' already exists"))
                        .resolution(format!(
                            "change it with `seat group set {name} --preset <p> --apply session|project`, or add this one with --name"
                        ))
                );
            }
            let preset = match preset {
                Some(p) => p,
                None if terminal => {
                    let all = seatwise::preset::all(&cfg);
                    errln!("Preset for {}:", dir.display());
                    for (i, p) in all.iter().enumerate() {
                        errln!("  {}) {:<9} {}", i + 1, p.name, p.description);
                    }
                    errln!("  0) none      no preset here");
                    let a = ask(">")?;
                    match a.parse::<usize>() {
                        Ok(0) => "none".into(),
                        Ok(i) => all
                            .get(i - 1)
                            .map(|p| p.name.clone())
                            .context("no such preset")?,
                        Err(_) => a,
                    }
                }
                None => bail!("--preset is needed (see `seat preset list`)"),
            };
            let apply = match apply.as_deref() {
                Some("session") => Some(seatwise::config::Apply::Session),
                Some("project") => Some(seatwise::config::Apply::Project),
                Some(other) => bail!("--apply must be session or project, not {other}"),
                None if terminal && preset != "none" => seatwise::wizard::ask_apply(
                    &mut std::io::stdin().lock(),
                    &mut std::io::stderr(),
                    cfg.preset_apply,
                )?,
                None => None,
            };
            let group = seatwise::config::Group {
                name: name.clone(),
                paths: vec![paths::contract(&dir)],
                preset,
                apply,
                sources: sources.map(|s| s.split(',').map(|x| x.trim().to_string()).collect()),
                check: None,
                enabled: true,
            };
            write_config(|file| file.add_group(&group))?;
            outln!(
                "group '{name}': {} → preset {}",
                paths::contract(&dir),
                group.preset
            );
            outln!("check it: seat explain {}", paths::contract(&dir));
            Ok(0)
        }
        Cmd::Group(GroupCmd::Check {
            state,
            group,
            output,
        }) => group_check(state, group, output),
        Cmd::Group(GroupCmd::Set {
            name,
            preset,
            apply,
            sources,
        }) => {
            if preset.is_none() && apply.is_none() && sources.is_none() {
                bail!(
                    seatwise::error::UserError::new("nothing to change")
                        .resolution(format!("e.g. `seat group set {name} --apply project`"))
                );
            }
            write_config(|file| {
                if let Some(p) = &preset {
                    file.set_group(&name, "preset", Some(p.as_str().into()))?;
                }
                if let Some(a) = &apply {
                    file.set_group(&name, "apply", Some(a.as_str().into()))?;
                }
                match sources.as_deref() {
                    Some("all") => file.set_group(&name, "sources", None)?,
                    Some(s) => file.set_group(
                        &name,
                        "sources",
                        Some(toml_edit::Value::Array(
                            s.split(',').map(|x| x.trim()).collect(),
                        )),
                    )?,
                    None => {}
                }
                Ok(())
            })?;
            let cfg = Config::load()?;
            let g = cfg
                .groups
                .iter()
                .find(|g| g.name == name)
                .context("the group is gone")?;
            outln!(
                "group '{name}': preset {} (apply: {})",
                g.preset,
                g.apply.unwrap_or(cfg.preset_apply).as_str()
            );
            Ok(0)
        }
        Cmd::Group(GroupCmd::Remove { name }) => {
            write_config(|file| {
                if !file.remove_group(&name) {
                    bail!("no group '{name}'");
                }
                Ok(())
            })?;
            outln!("group '{name}' removed");
            Ok(0)
        }
        _ => unreachable!("not one of this module's commands"),
    }
}

/// `seat group check`: turn the start-up check on or off for a group's folders, or show what applies here.
fn group_check(
    state: Option<String>,
    group: Option<String>,
    output: Option<String>,
) -> Result<i32> {
    let cfg = Config::load()?;
    let here = std::env::current_dir()?;
    let g = match &group {
        Some(n) => cfg
            .groups
            .iter()
            .find(|g| &g.name == n)
            .with_context(|| format!("no group '{n}'"))?,
        None => seatwise::preset::group_for(&cfg, &here).ok_or_else(|| {
            seatwise::error::UserError::new(format!(
                "{} is in no folder group",
                paths::contract(&here)
            ))
            .resolution("`seat group add` makes one, or name one with --group")
        })?,
    };
    let name = g.name.clone();
    if state.is_none() && output.is_none() {
        let own = match &g.check {
            Some(c) => match c.enabled {
                Some(true) => "on",
                Some(false) => "off",
                None => "inherit",
            },
            None => "inherit",
        };
        let out = g
            .check
            .as_ref()
            .and_then(|c| c.output)
            .map(|o| format!(", output {}", o.as_str()))
            .unwrap_or_default();
        outln!("group '{name}': check {own}{out}");
        return Ok(0);
    }
    let mut c = g.check.clone().unwrap_or_default();
    match state.as_deref() {
        Some("on") => c.enabled = Some(true),
        Some("off") => c.enabled = Some(false),
        Some(_) => c.enabled = None,
        None => {}
    }
    if let Some(o) = output.as_deref() {
        c.output = Some(seatwise::config::CheckOutput::parse(o).unwrap_or_default());
    }
    write_config(|file| file.set_group_check(&name, &c))?;
    let said = match c.enabled {
        Some(true) => "on: every start in its folders shows the check",
        Some(false) => "off in its folders",
        None => "as the seat and `[check]` say",
    };
    outln!("group '{name}': check {said}");
    Ok(0)
}

/// A draft of a preset to change: yours, or a built-in one (changing it writes your own copy).
pub(crate) fn draft_of(cfg: &Config, name: &str) -> Result<seatwise::draft::Draft> {
    seatwise::draft::Draft::from_preset(cfg, name, name)
}

/// Run the wizard on a draft in a terminal (or when asked), else write the draft as it is.
pub(crate) fn preset_session(
    cfg: &Config,
    d: seatwise::draft::Draft,
    interactive: bool,
) -> Result<i32> {
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let d = if terminal || interactive {
        let stdin = std::io::stdin();
        match seatwise::wizard::run(
            cfg,
            d,
            &mut stdin.lock(),
            &mut seatwise::output::Stdout::default(),
        )? {
            Some(d) => d,
            None => {
                outln!("nothing written");
                return Ok(1);
            }
        }
    } else {
        d
    };
    write_config(|file| d.save(cfg, file))?;
    outln!(
        "preset '{}' written; `seat group add <folder> --preset {}` gives it to folders",
        d.name,
        d.name
    );
    Ok(0)
}

/// The seat a command is for, by its name; `None` is every seat (`all`, or none named). Refused where a seat is called
/// `all` itself, which configs from 0.23.0 and before can have.
fn one_or_all(cfg: &Config, seat: Option<&str>) -> Result<Option<String>> {
    use seatwise::config::ALL;
    match seat {
        Some(ALL) if cfg.seat(ALL).is_some() => bail!(
            seatwise::error::UserError::new(
                "'all' means every seat here, and one of your seats is called that: nothing was done"
            )
            .resolution(format!(
                "Give that seat another name or alias in {}, and use that",
                seatwise::paths::contract(&seatwise::paths::config_file())
            ))
        ),
        None | Some(ALL) => Ok(None),
        Some(s) => Ok(Some(cfg.seat_named(s)?.name.clone())),
    }
}

/// `seat compact [seat|all] [value]`.
pub(crate) fn compact_cmd(seat: Option<String>, value: Option<String>) -> Result<i32> {
    use seatwise::compact;
    let cfg = Config::load()?;
    let shown = |cfg: &Config, s: &Seat| -> String {
        match compact::of(cfg, s) {
            Some(t) => {
                let from = if s.compact.is_some() {
                    "seat"
                } else {
                    "global"
                };
                format!("{} ({from})", compact::label(t))
            }
            None if s.agent != seatwise::config::Agent::Claude => "- (Codex)".into(),
            None => "not enforced".into(),
        }
    };
    match (one_or_all(&cfg, seat.as_deref())?, value) {
        (seat, None) => {
            let seats: Vec<&Seat> = match seat.as_deref() {
                None => cfg.seats.iter().collect(),
                Some(s) => vec![cfg.seat_named(s)?],
            };
            if let Some(g) = &cfg.compact {
                outln!(
                    "global   {}",
                    compact::label(compact::parse(&g.as_text())?.unwrap_or(0))
                );
            }
            for s in seats {
                outln!("{:<8} {}", s.name, shown(&cfg, s));
            }
            let tiers: Vec<String> = compact::TIERS
                .iter()
                .map(|(n, t, _)| format!("{n} {}", compact::tokens(*t)))
                .collect();
            outln!("tiers    {} (or a token count, or off)", tiers.join(", "));
            Ok(0)
        }
        (seat, Some(value)) => {
            compact::parse(&value)?; // refuse before writing
            let cfg = write_config(|file| {
                let off = value.eq_ignore_ascii_case("off");
                match seat.as_deref() {
                    None => {
                        file.set(&[], "compact", (!off).then(|| value.as_str().into()))?;
                    }
                    Some(name) => file.set_seat(name, "compact", &value)?,
                }
                file.config()
            })?;
            let seats: Vec<&Seat> = match seat.as_deref() {
                None => cfg.seats.iter().collect(),
                Some(s) => vec![cfg.seat(s).expect("checked")],
            };
            for s in seats {
                let note = match compact::enforce(&cfg, s)? {
                    Some(compact::Change::Set(_)) => ", written to its settings.json",
                    Some(compact::Change::TakenBack) => ", taken back from its settings.json",
                    None => "",
                };
                outln!("seat '{}': compaction {}{note}", s.name, shown(&cfg, s));
            }
            Ok(0)
        }
    }
}

/// A guard level by its name.
pub(crate) fn guard_level(name: &str) -> Option<Enforcement> {
    [Enforcement::Off, Enforcement::Warn, Enforcement::Strict]
        .into_iter()
        .find(|l| l.as_str() == name)
}

/// `seat guard [seat] [level]`.
fn guard_cmd(target: Option<String>, level: Option<String>) -> Result<i32> {
    use seatwise::error::UserError;
    let cfg = Config::load()?;
    let exe = std::env::current_exe()?;
    let name_it = || {
        UserError::new("name the seat that gets the level for every seat again")
            .resolution("seat guard <seat> default")
    };
    // One argument is a level or a seat.
    let (seat, level) = match (target, level) {
        (Some(t), None) if guard_level(&t).is_some() => {
            if cfg.seat(&t).is_some() {
                bail!(
                    UserError::new(format!("'{t}' is a level and one of your seats")).resolution(
                        format!(
                            "For every seat: seat guard all {t}. For that one: seat guard {t} <level>"
                        )
                    )
                );
            }
            (None, Some(t))
        }
        (Some(t), None) if t == "default" && cfg.seat(&t).is_none() => bail!(name_it()),
        (seat, level) => (seat, level),
    };
    let seat = one_or_all(&cfg, seat.as_deref())?;
    let Some(level) = level else {
        for s in &cfg.seats {
            if seat.as_ref().is_none_or(|name| *name == s.name) {
                outln!("{}", guard_line(&cfg, s, &exe));
            }
        }
        outln!();
        outln!("off      folders only pick the seat; a start on the wrong account is warned about");
        outln!(
            "warn     asks you before a session touches another seat's files (Codex can't ask: it blocks)"
        );
        outln!(
            "strict   blocks that, and a start in another seat's folder or on the wrong account"
        );
        outln!("{NOT_A_SANDBOX}");
        outln!("set it with `seat guard <level>` or `seat guard <seat> <level>`");
        return Ok(0);
    };
    let wanted = guard_level(&level);
    let cfg = write_config(|file| {
        let value = wanted.map(|l| l.as_str().into());
        match &seat {
            Some(name) => file.set_seat_value(name, "enforcement", value)?,
            None if wanted.is_none() => bail!(name_it()),
            None => file.set(&[], "enforcement", value)?,
        }
        file.config()
    })?;
    let mut open = Vec::new();
    for s in &cfg.seats {
        if seat.as_ref().is_some_and(|name| *name != s.name) {
            continue;
        }
        let now = cfg.enforcement_of(s);
        let own = if seat.is_none() && s.enforcement.is_some() {
            format!(
                " (its own level; `seat guard {} default` gives it the one for every seat)",
                s.name
            )
        } else {
            String::new()
        };
        outln!("seat '{}': {}{own}", s.name, now.as_str());
        // Looked at again: a level in the config guards nothing by itself.
        if now != Enforcement::Off && claude::hook_state(&cfg, s, &exe) != HookState::Current {
            open.push(format!(
                "seat '{}' ({})",
                s.name,
                seatwise::paths::contract(&s.hooks_file())
            ));
        }
    }
    if !open.is_empty() {
        bail!(
            UserError::new(format!(
                "the level is set, but not guarded yet, since the hooks couldn't be put in: {}",
                open.join(", ")
            ))
            .resolution("Repair the file, then: seat install-hooks")
        );
    }
    outln!("restart the sessions that are running, so that they have it too");
    let on = |s: &Seat| cfg.enforcement_of(s) != Enforcement::Off;
    if cfg
        .seats
        .iter()
        .any(|s| seat.as_ref().is_none_or(|name| *name == s.name) && on(s))
    {
        outln!("{NOT_A_SANDBOX}");
    }
    Ok(0)
}

const NOT_A_SANDBOX: &str = "the guard catches mistakes, also at strict; it is not a sandbox, and some ways to a file get past it";

/// A seat's guard level, and whether its hooks fit it.
fn guard_line(cfg: &Config, s: &Seat, exe: &std::path::Path) -> String {
    let level = cfg.enforcement_of(s);
    let hooks = match (claude::hook_state(cfg, s, exe), level) {
        (HookState::Unknown(why), _) => format!("whether its hooks are in can't be read: {why}"),
        (HookState::Missing, Enforcement::Off) => "no hooks".into(),
        (_, Enforcement::Off) => "hooks still there; `seat install-hooks` takes them out".into(),
        (HookState::Current, _) => "hooks in place".into(),
        (HookState::Missing, _) => "hooks missing; the next start puts them in".into(),
        (HookState::Stale, _) => "hooks out of date; the next start renews them".into(),
    };
    let own = if s.enforcement.is_some() {
        ", its own level"
    } else {
        ""
    };
    format!("{:<8} {:<8} {hooks}{own}", s.name, level.as_str())
}

/// `seat sandbox [seat] [level]`.
pub(crate) fn sandbox_cmd(seat: Option<String>, level: Option<String>) -> Result<i32> {
    use seatwise::sandbox;
    let cfg = Config::load()?;
    let seat = one_or_all(&cfg, seat.as_deref())?;
    let Some(level) = level else {
        let seats: Vec<&Seat> = match seat.as_deref() {
            None => cfg.seats.iter().collect(),
            Some(s) => vec![cfg.seat_named(s)?],
        };
        for s in seats {
            let pending = match sandbox::state(&cfg, s) {
                sandbox::State::Current => String::new(),
                sandbox::State::Unknown(why) => format!(" (unknown: {why})"),
                _ => " (not in its settings yet: its next start, or `seat doctor --fix`)".into(),
            };
            outln!("{:<8} {}{pending}", s.name, sandbox::label(&cfg, s));
        }
        let levels: Vec<String> = sandbox::LEVELS
            .iter()
            .map(|l| format!("{} ({})", l.as_str(), l.what()))
            .collect();
        outln!("levels   {}, or off", levels.join(", "));
        return Ok(0);
    };
    if seatwise::privacy::agent() {
        bail!(
            seatwise::error::UserError::new(
                "a seat's sandbox is set by a person, not from a session"
            )
            .resolution(
                "Run it in your own terminal; a session asks with the seatwise `request` tool"
            )
            .code(seatwise::error::Code::Refused)
        );
    }
    let Some(name) = seat else {
        bail!(seatwise::error::UserError::new(
            "name the seat: `seat sandbox <seat> <level>`"
        ));
    };
    let off = level.eq_ignore_ascii_case("off");
    let parsed = if off {
        None
    } else {
        Some(sandbox::parse(&level)?)
    };
    let exe = std::env::current_exe()?;
    let done = seatwise::intent::commit(
        &seatwise::intent::Intent::Sandbox {
            seat: name.clone(),
            level: parsed,
        },
        &seatwise::intent::Ctx {
            exe: &exe,
            config: &seatwise::paths::config_file(),
        },
    )?;
    let cfg = Config::load()?;
    let s = cfg.seat(&name).expect("checked");
    let mine = format!("seat '{name}': ");
    let note = if done
        .iter()
        .skip(1)
        .any(|n| n.starts_with(&mine) && n.contains("sandbox"))
    {
        ", written to its settings"
    } else {
        ""
    };
    outln!("seat '{name}': sandbox {}{note}", sandbox::label(&cfg, s));
    if let (Some(want), Some(e)) = (parsed, sandbox::of(&cfg, s))
        && e.level < want
    {
        outln!("  {} keeps it stricter than {}", e.from, want.as_str());
    }
    if sandbox::of(&cfg, s).is_none()
        && let Some(stays) = sandbox::stays(s)?
    {
        outln!("  {stays}");
    }
    Ok(0)
}

/// After a login: suggest the usage profile that fits the seat's plan, and apply it if the user agrees.
pub(crate) fn offer_profile(cfg: &Config, seat: &Seat) -> Result<()> {
    if seat.agent != seatwise::config::Agent::Claude {
        return Ok(());
    }
    let Some(plan) = claude::read_account(seat).as_ref().and_then(Plan::of) else {
        return Ok(());
    };
    let s = plan::suggest(&plan, None);
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !terminal {
        outln!(
            "suggested usage profile: {} ({}); apply with `seat profile {} {}`",
            s.profile,
            s.why,
            seat.name,
            s.profile
        );
        return Ok(());
    }
    let question = format!(
        "Apply the '{}' usage profile to seat '{}' ({})?",
        s.profile, seat.name, s.why
    );
    if confirmed(&question, "Run `seat profile` to apply one")? {
        plan::apply(cfg, seat, &s.profile)?;
        write_config(|file| file.set_seat(&seat.name, "profile", &s.profile))?;
        outln!("profile '{}' applied", s.profile);
    }
    Ok(())
}
