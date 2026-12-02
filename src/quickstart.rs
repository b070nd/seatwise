//! `seat team quickstart`: a first team of two seats, one task run through it, and a way back.
//!
//! What it adds is recorded in the data folder, and `--teardown` takes back exactly that: a role, rule or folder entry
//! the person has changed since stays, and so does a folder with anything in it.

use crate::blueprint::{self, Blueprint, Shape};
use crate::config::{self, Config, Owner};
use crate::edit::ConfigFile;
use crate::error::UserError;
use crate::folders;
use crate::intent::{self, Ctx, Intent};
use crate::quote;
use crate::team::{self, Caller, NewTask, WorkOptions};
use crate::{board, outln, paths, usage};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const TASK: &str = "Create HELLO.md saying hi";

/// What quickstart added to the machine.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    schema: u32,
    folder: PathBuf,
    created_folder: bool,
    linked: bool,
    added: Blueprint,
    task: Option<String>,
}

fn record_file() -> PathBuf {
    paths::data_dir().join("team").join("quickstart.json")
}

fn save(r: &Record) -> Result<()> {
    let file = record_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&file, serde_json::to_vec_pretty(r)?)
        .with_context(|| format!("writing {}", file.display()))
}

/// What a run is about to do, checked.
#[derive(Debug)]
pub struct Plan {
    lead: String,
    team: String,
    folder: PathBuf,
    link: bool,
    signed_in: bool,
    blueprint: Blueprint,
}

/// Check that a first team can be set up for these two seats in this folder. Writes nothing.
pub fn plan(cfg: &Config, lead: &str, team: &str, folder: PathBuf) -> Result<Plan> {
    if record_file().exists() {
        bail!(
            UserError::new("a quickstart team is already set up")
                .resolution("Take it back first: seat team quickstart --teardown")
        );
    }
    if !cfg.roles.is_empty() {
        bail!(
            UserError::new("the config already has roles; quickstart sets up a first team only")
                .resolution("Try it without touching them: seat team quickstart --demo")
        );
    }
    if !cfg.team.enabled {
        bail!(UserError::new("the team is off").resolution("Turn it on: seat team on"));
    }
    let lead = cfg.seat_named(lead)?;
    let team = cfg.seat_named(team)?;
    if lead.name == team.name {
        bail!(UserError::new("a team takes two different seats"));
    }
    if let Some(s) = [lead, team].into_iter().find(|s| !s.enabled) {
        bail!(
            UserError::new(format!("seat '{}' is disabled", s.name))
                .resolution(format!("Enable it: seat enable {}", s.name))
        );
    }
    if folder.is_file() {
        bail!(UserError::new(format!("{} is a file", folder.display())));
    }
    let link = match folders::owner_of(cfg, &folder) {
        Some(Owner::Any) => false,
        None => true,
        Some(Owner::Seat(s)) => bail!(
            UserError::new(format!("{} belongs to seat '{s}'", folder.display()))
                .resolution("Pick another folder with --folder")
        ),
        Some(Owner::Nobody) => bail!(
            UserError::new(format!("{} is closed to every seat", folder.display()))
                .resolution("Pick another folder with --folder")
        ),
    };
    let signed_in = match team.agent {
        config::Agent::Claude => usage::has_login(team),
        config::Agent::Codex => team.config_dir().join("auth.json").is_file(),
    };
    let names = Shape::Chart.roles();
    let blueprint = blueprint::template(
        Shape::Chart,
        &[
            (names[0].to_string(), vec![lead.name.clone()]),
            (names[1].to_string(), vec![team.name.clone()]),
        ],
    );
    blueprint.check(cfg)?;
    Ok(Plan {
        lead: lead.name.clone(),
        team: team.name.clone(),
        folder,
        link,
        signed_in,
        blueprint,
    })
}

impl Plan {
    pub fn describe(&self) -> String {
        let folder = paths::contract(&self.folder);
        let shared = if self.link {
            "create it if needed and share it with every seat"
        } else {
            "already shared"
        };
        let work = if self.signed_in {
            format!(
                "run seat '{}' on it unattended with permission to edit files (uses some of its limits)",
                self.team
            )
        } else {
            format!(
                "leave it on the board: seat '{}' isn't signed in",
                self.team
            )
        };
        format!(
            "Quickstart, with seat '{lead}' as lead and seat '{team}' as team:\n\
             \x20 1. folder {folder}: {shared}\n\
             \x20 2. add these roles and rules to the config:\n\n{toml}\n\n\
             \x20 3. wire the team tools into both seats\n\
             \x20 4. send \"hello\" to the team\n\
             \x20 5. assign \"{TASK}\" in that folder\n\
             \x20 6. {work}\n\
             \x20 7. say how to check it\n\
             seat team quickstart --teardown takes it back.",
            lead = self.lead,
            team = self.team,
            toml = self.blueprint.toml().trim_end(),
        )
    }
}

fn step(n: u8, ok: bool, what: &str) {
    outln!("{n}. {} {what}", if ok { "ok  " } else { "FAIL" });
}

/// Do what the plan says. 0 when every step passed.
pub fn run(plan: &Plan, exe: &Path) -> Result<i32> {
    let config_file = paths::config_file();
    let ctx = Ctx {
        exe,
        config: &config_file,
    };
    let mut record = Record {
        schema: crate::machine::SCHEMA,
        folder: plan.folder.clone(),
        created_folder: !plan.folder.exists(),
        ..Record::default()
    };
    outln!();

    std::fs::create_dir_all(&plan.folder)
        .with_context(|| format!("creating {}", plan.folder.display()))?;
    save(&record)?;
    if plan.link {
        // Recorded first: the change can be written and still fail while the seats are settled.
        record.linked = true;
        save(&record)?;
        let (_, notes) = intent::transact(&ctx, |f| {
            f.link(&plan.folder, config::ANY);
            Ok(())
        })?;
        notes.iter().for_each(|n| outln!("{n}"));
    }
    step(
        1,
        true,
        &format!("folder {} is shared", paths::contract(&plan.folder)),
    );

    record.added = plan.blueprint.clone();
    save(&record)?;
    let notes = intent::commit(&Intent::Blueprint(Box::new(plan.blueprint.clone())), &ctx)?;
    notes.iter().for_each(|n| outln!("{n}"));
    step(2, true, "roles and rules written");

    let cfg = Config::load()?;
    let mut failed = false;
    let mut wired = true;
    for name in [&plan.lead, &plan.team] {
        let done = intent::settle_seat(&cfg, cfg.seat_named(name)?, exe);
        wired &= done.failed.is_empty();
        done.notes
            .iter()
            .chain(&done.failed)
            .for_each(|n| outln!("{n}"));
    }
    failed |= !wired;
    step(3, wired, "team tools wired into both seats");

    let owner = Caller::here(&cfg)?;
    let reached = team::send(&cfg, &owner, "team", None, "hello")?;
    let arrived = reached.contains(&plan.team);
    failed |= !arrived;
    step(
        4,
        arrived,
        &format!("\"hello\" sent to {}", reached.join(", ")),
    );

    let task = team::task_new(
        &cfg,
        &owner,
        NewTask {
            to: "team".into(),
            title: TASK.into(),
            body: "Write a short greeting into HELLO.md in this folder.".into(),
            project: Some(plan.folder.display().to_string()),
            then: Vec::new(),
        },
    )?;
    record.task = Some(task.id.clone());
    save(&record)?;
    step(
        5,
        true,
        &format!("task {} is on the board for team", task.id),
    );
    for line in team::blocked_in(&cfg, &task) {
        outln!("warning: {line}");
    }

    let agent = cfg.seat_named(&plan.team)?.agent;
    let (permission_mode, agent_args, by_hand) = match agent {
        config::Agent::Claude => (
            Some("acceptEdits".to_string()),
            Vec::new(),
            "--permission-mode acceptEdits",
        ),
        config::Agent::Codex => (
            None,
            ["--sandbox", "workspace-write", "--skip-git-repo-check"]
                .map(String::from)
                .to_vec(),
            "-- --sandbox workspace-write --skip-git-repo-check",
        ),
    };
    if plan.signed_in {
        let opts = WorkOptions {
            once: true,
            every: 0,
            permission_mode,
            agent_args,
            worktree: false,
            commit: false,
        };
        let done = team::work_one(&plan.team, &task.id, &opts, exe)?;
        let wrote = plan.folder.join("HELLO.md").is_file();
        failed |= !(done && wrote);
        step(
            6,
            done && wrote,
            match (done, wrote) {
                (true, true) => "the team seat did the task and wrote HELLO.md",
                (true, false) => "the task is marked done but there is no HELLO.md",
                _ => "the task did not finish (see above)",
            },
        );
    } else {
        outln!(
            "6. skipped: seat '{team}' isn't signed in. seat login {team}, then: seat team work {team} --once {by_hand}",
            team = plan.team
        );
    }

    outln!(
        "7. check it:\n\
         \x20    seat team tasks --all        the task and its result\n\
         \x20    seat team inbox              what came back to you\n\
         \x20    cd {folder} && seat run {lead}   then say: check your seatwise inbox\n\
         Sessions that were already running see the team tools after a restart (or /mcp, reconnect).\n\
         Take it back: seat team quickstart --teardown",
        folder = quote::typed(&paths::contract(&plan.folder)),
        lead = plan.lead,
    );
    Ok(i32::from(failed))
}

/// Remove what the last quickstart added and nothing else.
pub fn teardown(exe: &Path) -> Result<i32> {
    let file = record_file();
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            outln!("nothing to take back: no quickstart team is recorded");
            return Ok(0);
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let record: Record =
        serde_json::from_slice(&bytes).with_context(|| format!("reading {}", file.display()))?;
    let cfg = Config::load()?;

    if let Some(id) = &record.task
        && board::task(id)
            .is_some_and(|t| matches!(t.status, board::Status::Open | board::Status::Claimed))
    {
        outln!(
            "{}",
            team::task_set_open(&cfg, &Caller::here(&cfg)?, id, false)?
        );
    }

    // What the person has changed since is theirs now, and so is a role their own rules name.
    let ours = &record.added.rules;
    let (gone, kept): (Vec<_>, Vec<_>) = record
        .added
        .roles
        .iter()
        .filter(|(name, _)| cfg.roles.contains_key(*name))
        .partition(|(name, role)| {
            cfg.roles.get(*name) == Some(*role)
                && !cfg
                    .rules
                    .iter()
                    .any(|r| !ours.contains(r) && (&r.from == *name || &r.to == *name))
        });
    let kept: Vec<&str> = kept.iter().map(|(n, _)| n.as_str()).collect();
    // A rule of ours stays only when it is about a role that stays and none that goes.
    let goes = |end: &String| gone.iter().any(|(n, _)| *n == end);
    let stays = |end: &String| kept.contains(&end.as_str());
    let rules: Vec<_> = ours
        .iter()
        .filter(|r| goes(&r.from) || goes(&r.to) || !(stays(&r.from) || stays(&r.to)))
        .collect();
    let folder_entry = record.linked
        && cfg.folders.iter().any(|f| {
            f.owner == config::ANY
                && folders::normalize(&paths::expand(&f.path), &paths::home()) == record.folder
        });

    let config_file = paths::config_file();
    let ((roles, rule_count), notes) = intent::transact(
        &Ctx {
            exe,
            config: &config_file,
        },
        |f: &mut ConfigFile| {
            let roles: Vec<&str> = gone
                .iter()
                .filter(|(n, _)| f.remove_role(n))
                .map(|(n, _)| n.as_str())
                .collect();
            let n = rules.iter().filter(|r| f.remove_rule(r)).count();
            if folder_entry {
                f.unlink(&record.folder);
            }
            Ok((roles, n))
        },
    )?;
    notes.iter().for_each(|n| outln!("{n}"));
    if !roles.is_empty() || rule_count > 0 {
        outln!(
            "removed roles {} and {rule_count} rule(s)",
            roles.join(", ")
        );
    }
    for name in &kept {
        outln!("role '{name}' kept: it was changed since, or your own rules name it");
    }
    if folder_entry {
        outln!("{}: folder entry removed", paths::contract(&record.folder));
    }
    if record.created_folder && record.folder.is_dir() {
        // Only an empty folder goes.
        if std::fs::remove_dir(&record.folder).is_ok() {
            outln!("{}: removed (empty)", paths::contract(&record.folder));
        } else {
            outln!(
                "{}: kept, it has files in it",
                paths::contract(&record.folder)
            );
        }
    }
    std::fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
    outln!("The board keeps its history.");
    Ok(0)
}

/// A temporary folder that goes away with the demo.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The board's side of a team with two throwaway seats: every command runs against a temporary config and data
/// folder, no agent is started and nothing is wired. "The team seat's" result is written by hand.
pub fn demo(exe: &Path) -> Result<i32> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root = std::env::temp_dir().join(format!("seatwise-demo-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&root).with_context(|| format!("creating {}", root.display()))?;
    let scratch = Scratch(root);
    let root = dunce::canonicalize(&scratch.0)?;
    for dir in ["lead", "team", "team-demo"] {
        std::fs::create_dir(root.join(dir))?;
    }
    let seat = |name: &str, dir: &str| {
        format!(
            "[[seat]]\nname = \"{name}\"\nconfig_dir = {}\n\n",
            toml_edit::value(root.join(dir).display().to_string())
        )
    };
    let blueprint = blueprint::template(
        Shape::Chart,
        &[
            ("lead".into(), vec!["demo-lead".into()]),
            ("team".into(), vec!["demo-team".into()]),
        ],
    );
    let folder = root.join("team-demo").display().to_string();
    let config = format!(
        "{}{}[[folder]]\npath = {}\nowner = \"any\"\n\n{}",
        seat("demo-lead", "lead"),
        seat("demo-team", "team"),
        toml_edit::value(folder.clone()),
        blueprint.toml()
    );
    std::fs::write(root.join("config.toml"), config)?;

    let seat_cmd = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(exe)
            .args(args)
            .current_dir(&root)
            .env("SEATWISE_HOME", &root)
            .env("SEATWISE_CONFIG", root.join("config.toml"))
            .env("SEATWISE_DATA", root.join("data"))
            .env("SEATWISE_NO_KEYCHAIN", "1")
            .env_remove("SEATWISE_SEAT")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .output()?;
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let shown: Vec<String> = args
            .iter()
            .map(|a| {
                if a.contains(' ') {
                    format!("\"{a}\"")
                } else {
                    (*a).to_string()
                }
            })
            .collect();
        outln!("$ seat {}", shown.join(" "));
        outln!("{}", said.trim_end());
        if !out.status.success() {
            bail!("the demo stopped: that command failed");
        }
        Ok(said)
    };

    outln!(
        "A demo with two throwaway seats (demo-lead, demo-team). Your config and seats are not touched.\n"
    );
    seat_cmd(&["team"])?;
    seat_cmd(&["team", "send", "team", "hello"])?;
    seat_cmd(&["team", "inbox", "demo-team"])?;
    let said = seat_cmd(&["team", "assign", "team", TASK, "--project", &folder])?;
    let id = said
        .split_whitespace()
        .find(|w| w.starts_with("t-"))
        .context("the demo stopped: no task id")?
        .to_string();
    seat_cmd(&["team", "tasks"])?;
    outln!(
        "\nWith signed-in seats, `seat team work` runs the agent now. Here you stand in for it:\n"
    );
    seat_cmd(&["team", "done", &id, "wrote HELLO.md"])?;
    seat_cmd(&["team", "tasks", "--all"])?;
    seat_cmd(&["team", "inbox"])?;
    outln!(
        "\nThe temporary folder is removed. With your own seats: seat team quickstart <lead> <team>"
    );
    Ok(0)
}
