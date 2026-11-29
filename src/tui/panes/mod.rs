//! The tabs, one module each, behind [`Pane`](super::model::Pane).

mod agents;
mod general;
mod groups;
mod presets;
mod projects;
mod requests;
mod running;
mod seats;
mod tasks;
mod team;
mod vault;

use super::model::{Cmd, Ctx, Drop, Pane, Tab, Target};
use crate::intent::Intent;

pub fn pane(tab: Tab) -> &'static dyn Pane {
    match tab {
        Tab::Seats => &seats::Seats,
        Tab::Running => &running::Running,
        Tab::Team => &team::Team,
        Tab::Tasks => &tasks::Tasks,
        Tab::Requests => &requests::Requests,
        Tab::Vault => &vault::Vault,
        Tab::Projects => &projects::Projects,
        Tab::Presets => &presets::Presets,
        Tab::Groups => &groups::Groups,
        Tab::Agents => &agents::Agents,
        Tab::General => &general::General,
    }
}

/// A seat's roles as drop targets: "+ role" puts it in, "− role" takes it out.
pub fn role_drops(c: &Ctx, seat: &str) -> Vec<Drop> {
    let mine = crate::team::roles_held(c.cfg, seat);
    c.cfg
        .roles
        .keys()
        .map(|role| {
            let has = mine.contains(&role.as_str());
            Drop {
                target: Target::Role(role.clone()),
                label: format!("{} {role}", if has { "−" } else { "+" }),
                cmd: Cmd::Do(if has {
                    Intent::LeaveRole {
                        seat: seat.into(),
                        role: role.clone(),
                    }
                } else {
                    Intent::JoinRole {
                        seat: seat.into(),
                        role: role.clone(),
                    }
                }),
            }
        })
        .collect()
}

/// The sandbox levels as drop targets for a seat.
pub fn sandbox_drops(c: &Ctx, seat: &str) -> Vec<Drop> {
    use crate::sandbox::{LEVELS, Level};
    let now = c.cfg.seat(seat).and_then(|s| s.sandbox);
    let mut levels: Vec<Option<Level>> = LEVELS.iter().copied().map(Some).collect();
    levels.push(None);
    levels
        .into_iter()
        .filter(|l| *l != now)
        .map(|level| Drop {
            target: Target::Sandbox(level),
            label: format!("sandbox {}", level.map_or("off", |l| l.as_str())),
            cmd: sandbox_cmd(c, seat, level),
        })
        .collect()
}

pub fn sandbox_cmd(c: &Ctx, seat: &str, level: Option<crate::sandbox::Level>) -> Cmd {
    if c.from_session {
        return Cmd::Say("a seat's sandbox is set by a person, not from a session".into());
    }
    Cmd::Do(Intent::Sandbox {
        seat: seat.into(),
        level,
    })
}

/// The seats as drop targets, each doing `f(seat)`.
pub fn seat_drops(c: &Ctx, f: impl Fn(&str) -> Option<(String, Cmd)>) -> Vec<Drop> {
    c.cfg
        .seats
        .iter()
        .filter_map(|s| {
            f(&s.name).map(|(label, cmd)| Drop {
                target: Target::Seat(s.name.clone()),
                label,
                cmd,
            })
        })
        .collect()
}
