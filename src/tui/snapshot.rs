//! Everything the screen shows that isn't the config itself, read in one place: drawing and hovering only read a
//! Snapshot. The config-derived part is rebuilt after each change, the rest (the board, what runs) on its own
//! clock, whatever the input does. A test fills one by hand.

use crate::board::{Pause, Request, Task};
use crate::config::Config;
use crate::desktop::Instance;
use crate::preset::Preset;
use crate::ps::Session;
use crate::team::Member;
use crate::vault::Has;
use crate::view::{ProjectView, SeatView};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// How often the board and the process list are read again.
pub const EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Snapshot {
    pub seats: Vec<SeatView>,
    pub projects: Vec<ProjectView>,
    pub presets: Vec<Preset>,
    /// For each vault entry: its shared value (None) and each seat's own.
    pub has: HashMap<(String, Option<String>), Has>,
    /// Which secrets a seat or scope holds a value of: (entry, holder), never the values.
    pub held: std::collections::HashSet<(String, String)>,
    pub desktops: Vec<Instance>,
    /// The desktop app's version and its updater's state, read with the processes.
    pub updater: Option<crate::desktop::Updater>,
    pub sessions: Vec<Session>,
    /// Why what runs is unknown, when the process list couldn't be read: `desktops` and `sessions` are then not
    /// the whole picture.
    pub unlisted: Option<String>,
    pub team: Vec<Member>,
    pub requests: Vec<Request>,
    pub tasks: Vec<Task>,
    /// Why the tasks couldn't be read (Kuayle out of reach): the Tasks tab says so instead of "no tasks".
    pub tasks_error: Option<String>,
    pub paused: HashMap<String, Pause>,
    pub report: Option<String>,
    /// Bumped whenever anything here changes; drawing caches by it.
    pub generation: u64,
    pub world_at: Option<Instant>,
}

impl Snapshot {
    /// What follows from the config: views of seats and projects, the presets, the vault's values.
    pub fn config_part(&mut self, cfg: &Config, exe: &Path) {
        self.seats = crate::view::seats(cfg, exe);
        self.projects = crate::view::projects(cfg);
        self.presets = crate::preset::all(cfg);
        self.has.clear();
        self.held.clear();
        for (name, e) in &cfg.vault {
            if e.kind == crate::vault::Kind::Secret {
                for h in crate::vault::held_by(e, name).unwrap_or_default() {
                    self.held.insert((name.clone(), h));
                }
            }
            self.has
                .insert((name.clone(), None), crate::vault::has(e, name, None));
            for s in &cfg.seats {
                self.has.insert(
                    (name.clone(), Some(s.name.clone())),
                    crate::vault::has(e, name, Some(&s.name)),
                );
            }
        }
        self.generation += 1;
    }

    /// The board (team, tasks, requests, pauses), and what runs when `processes`.
    pub fn world(&mut self, cfg: &Config, processes: bool) {
        if processes {
            let desktops = crate::desktop::running(cfg);
            let sessions = crate::ps::sessions(cfg);
            self.unlisted = desktops
                .as_ref()
                .err()
                .or(sessions.as_ref().err())
                .map(|e| format!("{e:#}"));
            self.desktops = desktops.unwrap_or_default();
            self.updater = crate::desktop::Updater::read();
            self.sessions = sessions.unwrap_or_default();
        }
        self.team = crate::team::roster(cfg);
        let mut reqs = crate::board::requests();
        // Pending first, newest first.
        reqs.sort_by_key(|r| {
            (
                r.status != crate::board::Decision::Pending,
                std::cmp::Reverse(r.at),
            )
        });
        self.requests = reqs;
        let mut tasks = match crate::board::tasks(cfg) {
            Ok(t) => {
                self.tasks_error = None;
                t
            }
            Err(e) => {
                self.tasks_error = Some(format!("{e:#}"));
                Vec::new()
            }
        };
        tasks.sort_by_key(|t| (t.status.finished(), std::cmp::Reverse(t.updated)));
        self.tasks = tasks;
        self.paused = cfg
            .seats
            .iter()
            .filter_map(|s| crate::board::paused(&s.name).map(|p| (s.name.clone(), p)))
            .collect();
        self.report = crate::sentinel::last_report();
        self.world_at = Some(Instant::now());
        self.generation += 1;
    }

    /// Whether the board and process list are due to be read again.
    pub fn stale(&self) -> bool {
        self.world_at.is_none_or(|t| t.elapsed() >= EVERY)
    }

    pub fn has(&self, entry: &str, seat: Option<&str>) -> Has {
        self.has
            .get(&(entry.to_string(), seat.map(str::to_string)))
            .copied()
            .unwrap_or(Has::Missing)
    }

    /// Whether a secret has a value held by a seat or a scope reference.
    pub fn scoped(&self, entry: &str, holder: &str) -> bool {
        self.held.contains(&(entry.to_string(), holder.to_string()))
    }
}
