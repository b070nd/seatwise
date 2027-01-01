//! The commands of `seat`, by area.

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use seatwise::config::{Config, Owner, Seat};
use seatwise::edit::ConfigFile;
use seatwise::guard::Verdict;
use seatwise::plan::{self, Plan};
use seatwise::{
    claude, doctor, folders, guard, init, launch, link, paths, ps, share, shell, shim, status,
    sync, usage,
};
use seatwise::{err, errln, out, outln};
use std::io::IsTerminal;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

mod apps;
mod args;
mod hooks;
mod owners;
mod presets;
mod report;
mod sessions;
mod setup;
mod shared;
mod team;

pub(crate) use args::*;
pub(crate) use hooks::*;
pub(crate) use owners::*;
pub(crate) use presets::*;
pub(crate) use shared::*;
pub(crate) use team::*;

/// What a command changes about seats, folders or the guard. Every such change is a person's: sessions only read, and
/// no setting hands it back. Commands that only sometimes change something (`remove`, `clean`, `sandbox`, `team`) ask
/// `by_a_person` themselves.
fn change(cmd: &Cmd) -> Option<&'static str> {
    Some(match cmd {
        Cmd::Link { .. } | Cmd::Unlink { .. } | Cmd::Import { .. } => {
            "changing which seat owns a folder"
        }
        Cmd::Enable { .. } | Cmd::Disable { .. } => "turning something on or off",
        Cmd::Guard { level: Some(_), .. } => "setting the guard",
        Cmd::Guard {
            target: Some(t), ..
        } if guard_level(t).is_some() => "setting the guard",
        Cmd::InstallHooks { .. } | Cmd::Doctor { fix: true, .. } => "changing the guard hooks",
        Cmd::Init { print: false, .. }
        | Cmd::Add { .. }
        | Cmd::Login { .. }
        | Cmd::Pin { .. }
        | Cmd::Home(HomeCmd::Init { .. }) => "setting up a seat",
        Cmd::Hybrid {
            link,
            preset,
            check: false,
            json: false,
            ..
        } if *link || preset.is_some() => "giving a project to a seat or a preset",
        Cmd::Share { adopt: true, .. } => "changing what seats share",
        Cmd::Profile { name: Some(_), .. }
        | Cmd::Compact { value: Some(_), .. }
        | Cmd::Statusline { cmd: Some(_), .. }
        | Cmd::Share { .. }
        | Cmd::Skills(SkillsCmd::Install { .. })
        | Cmd::Desktop {
            own_folder: true, ..
        }
        | Cmd::Sync(SyncCmd::Restore { .. }) => "changing a seat's settings",
        Cmd::Preset(
            PresetCmd::New { .. }
            | PresetCmd::Edit { .. }
            | PresetCmd::Set { .. }
            | PresetCmd::Unset { .. }
            | PresetCmd::Profiles { .. },
        ) => "changing a preset",
        Cmd::Group(
            GroupCmd::Add { .. }
            | GroupCmd::Set { .. }
            | GroupCmd::Remove { .. }
            | GroupCmd::Check { state: Some(_), .. }
            | GroupCmd::Check {
                output: Some(_), ..
            },
        ) => "changing a folder group",
        Cmd::Command {
            cmd:
                Some(
                    CommandCmd::Add { .. }
                    | CommandCmd::Remove { .. }
                    | CommandCmd::Set { .. }
                    | CommandCmd::Seat { .. },
                ),
            ..
        }
        | Cmd::Shim(_) => "changing the shell commands",
        Cmd::Sentinel(SentinelArgs {
            cmd:
                Some(
                    SentinelCmd::Install { dry_run: false }
                    | SentinelCmd::Uninstall { dry_run: false },
                ),
            ..
        }) => "scheduling the sentinel",
        Cmd::Sentinel(SentinelArgs {
            cmd: Some(SentinelCmd::Unignore { .. }),
            ..
        }) => "changing what the sentinel reports",
        Cmd::Vault(
            VaultCmd::Add { .. }
            | VaultCmd::Set { .. }
            | VaultCmd::Grant { .. }
            | VaultCmd::Revoke { .. },
        ) => "changing the vault",
        Cmd::Check { login: true, .. } => "asking Claude Code about a login, which can renew it,",
        Cmd::Desktop { quit: true, .. } | Cmd::Desktop { restart: true, .. } => {
            "quitting a seat's desktop app"
        }
        Cmd::Update { yes: true } => "updating the Claude software",
        Cmd::Tui => "changing settings",
        _ => return None,
    })
}

pub(crate) fn run(cmd: Cmd) -> Result<i32> {
    if let Some(what) = change(&cmd) {
        by_a_person(what)?;
    }
    let exe = std::env::current_exe()?;
    match cmd {
        Cmd::Tui => {
            if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
                bail!(
                    seatwise::error::UserError::new("seat tui needs a terminal").resolution(
                        "run it in a terminal window, or change the config with commands such as `seat group set`"
                    )
                );
            }
            seatwise::tui::run(&exe).map(|()| 0)
        }
        Cmd::Mcp { seat } => seatwise::mcp::serve(&seat),
        Cmd::Team { cmd, json } => team_cmd(cmd, json, &exe),
        Cmd::Vault(v) => vault_cmd(v, &exe),
        Cmd::Hook(_) => unreachable!("handled in main"),
        c @ (Cmd::Run { .. } | Cmd::Handoff(_) | Cmd::Session(_) | Cmd::Sessions { .. }) => {
            sessions::run(c, exe)
        }
        c @ (Cmd::Desktop { .. }
        | Cmd::Update { .. }
        | Cmd::Term { .. }
        | Cmd::Hybrid { .. }
        | Cmd::Url { .. }) => apps::run(c, exe),
        c @ (Cmd::Home(_)
        | Cmd::Skills(_)
        | Cmd::Init { .. }
        | Cmd::Add { .. }
        | Cmd::Remove { .. }
        | Cmd::Uninstall { .. }
        | Cmd::Clean { .. }
        | Cmd::Login { .. }
        | Cmd::Pin { .. }
        | Cmd::Import { .. }
        | Cmd::InstallHooks { .. }
        | Cmd::Share { .. }
        | Cmd::ShellInit { .. }
        | Cmd::Shim(_)
        | Cmd::Completions { .. }
        | Cmd::Sync(_)
        | Cmd::ConfigPath) => setup::run(c, exe),
        c @ (Cmd::Profile { .. }
        | Cmd::Compact { .. }
        | Cmd::Sandbox { .. }
        | Cmd::Guard { .. }
        | Cmd::Explain { .. }
        | Cmd::Preset(_)
        | Cmd::Settings(_)
        | Cmd::Group(_)) => presets::run(c),
        c @ (Cmd::Usage { .. }
        | Cmd::List { .. }
        | Cmd::Show { .. }
        | Cmd::Projects { .. }
        | Cmd::Ps { .. }
        | Cmd::Sumup { .. }
        | Cmd::Doctor { .. }
        | Cmd::Check { .. }
        | Cmd::Log { .. }
        | Cmd::Sentinel(_)
        | Cmd::Statusline { .. }) => report::run(c, exe),
        c @ (Cmd::Link { .. }
        | Cmd::Unlink { .. }
        | Cmd::Owner { .. }
        | Cmd::Command { .. }
        | Cmd::Enable { .. }
        | Cmd::Disable { .. }) => owners::run(c),
    }
}
