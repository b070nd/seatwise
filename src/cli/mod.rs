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

pub(crate) fn run(cmd: Cmd) -> Result<i32> {
    let exe = std::env::current_exe()?;
    match cmd {
        Cmd::Tui => seatwise::tui::run(&exe).map(|()| 0),
        Cmd::Mcp { seat } => seatwise::mcp::serve(&seat),
        Cmd::Team { cmd, json } => team_cmd(cmd, json, &exe),
        Cmd::Vault(v) => vault_cmd(v, &exe),
        Cmd::Hook(_) => unreachable!("handled in main"),
        c @ (Cmd::Run { .. } | Cmd::Handoff(_) | Cmd::Session(_) | Cmd::Sessions { .. }) => {
            sessions::run(c, exe)
        }
        c @ (Cmd::Desktop { .. } | Cmd::Term { .. } | Cmd::Hybrid { .. } | Cmd::Url { .. }) => {
            apps::run(c, exe)
        }
        c @ (Cmd::Home(_)
        | Cmd::Skills(_)
        | Cmd::Init { .. }
        | Cmd::Add { .. }
        | Cmd::Remove { .. }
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
