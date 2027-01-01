//! `seat uninstall`: take seatwise off this computer and leave everything else. What it put into the seats' folders, the
//! projects and the system comes out first; its own records and the config go to the trash last, since a run that
//! stopped halfway needs them to go on. Logins, chats, projects and the program itself stay.

use crate::config::{Agent, Config};
use crate::{kept, paths, preset, quote, remove, sentinel, shell, shim, vault};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// Seats whose folder isn't there, with it. What is in them can't be taken out.
    pub unseen: Vec<(String, PathBuf)>,
    presets: Vec<(PathBuf, PathBuf)>,
    /// Secrets that are deleted, and those that stay for another config.
    secrets: Vec<vault::Held>,
    others_secrets: Vec<vault::Held>,
    job: sentinel::Job,
    /// The `claude` shim goes. It is every config's on the data folder.
    shim: bool,
    /// Why the data folder stays, if it does.
    data_stays: Vec<String>,
    data: Option<PathBuf>,
    config: Vec<PathBuf>,
    /// What lies beside the config under a copy's name and isn't known to be one.
    unsure: Vec<PathBuf>,
    /// The person's own, which stays.
    shared: Option<PathBuf>,
    pulled: Vec<PathBuf>,
}

/// Whether there is a config to uninstall by. Without one nobody knows which folders hold something of seatwise's.
pub fn nothing_here() -> Result<Option<String>> {
    let (config, data) = (paths::config_file(), paths::data_dir());
    if crate::store::there(&config)? {
        return Ok(None);
    }
    let mut text = format!(
        "nothing to uninstall: there is no config at {}",
        paths::contract(&config)
    );
    if data.try_exists()? {
        text.push_str(&format!(
            ". Its data folder {} is still there: put the config back to uninstall by it, or delete the folder",
            paths::contract(&data)
        ));
    }
    Ok(Some(text))
}

pub fn plan(cfg: &Config) -> Result<Plan> {
    let data = paths::data_dir();
    let applied = preset::applied(cfg)?;
    let mut others: Vec<String> = vault::configs()?
        .into_iter()
        .chain(applied.configs)
        .filter(|c| kept::config(c) != kept::Config::This)
        .chain(paths::usual_config_beside().map(|c| c.display().to_string()))
        .collect();
    others.sort();
    others.dedup();

    let mut own: Vec<(String, PathBuf)> = Vec::new();
    for s in &cfg.seats {
        own.push((format!("the folder of seat '{}'", s.name), s.config_dir()));
        if s.agent == Agent::Claude {
            own.push((
                format!("the desktop app data of seat '{}'", s.name),
                crate::desktop::data_dir_or_default(s),
            ));
        }
        if let Some(home) = s.home() {
            own.push((format!("the home repo of seat '{}'", s.name), home));
        }
    }
    for f in &cfg.folders {
        own.push((format!("the folder {}", f.path), paths::from_home(&f.path)));
    }
    own.push(("the shared folder".into(), cfg.shared_dir()));
    let mut data_stays: Vec<String> = others
        .iter()
        .map(|c| {
            let at = paths::contract(Path::new(c));
            match kept::config(c) {
                kept::Config::Gone => format!(
                    "it has records of the config {at}, which isn't there now (delete the folder if that one is gone \
                     for good)"
                ),
                _ => format!("the config {at} uses it too"),
            }
        })
        .collect();
    data_stays.extend(
        own.iter()
            .filter(|(_, at)| at.exists() && remove::takes_along(at, &data))
            .map(|(what, _)| format!("{what} is in it")),
    );
    let strange = crate::records::strangers(cfg, &data)?;
    if !strange.is_empty() {
        data_stays.push(format!(
            "{} in it isn't known to be seatwise's. Take out what is yours, then delete the folder yourself",
            strange.join(", ")
        ));
    }

    if paths::is_link(&data) {
        data_stays.push("it is a link, so delete it and what it leads to yourself".into());
    }

    let (config, unsure) = config_files()?;
    let every = vault::secrets_here(true)?;
    let secrets = vault::secrets_here(others.is_empty())?;
    Ok(Plan {
        unseen: cfg
            .seats
            .iter()
            .filter(|s| !s.config_dir().is_dir())
            .map(|s| (s.name.clone(), s.config_dir()))
            .collect(),
        presets: applied.ours,
        others_secrets: every.into_iter().filter(|h| !secrets.contains(h)).collect(),
        secrets,
        job: sentinel::job()?,
        shim: others.is_empty() && shim::there() == shim::Shim::Ours,
        data: data.try_exists()?.then_some(data),
        data_stays,
        config,
        unsure,
        shared: Some(cfg.shared_dir()).filter(|d| d.exists()),
        pulled: vault::pulled_files()?,
    })
}

/// What [`note_copy`] has on record: a copy's path and the digest of what was copied.
fn copies_file() -> PathBuf {
    paths::data_dir().join("config-copies.json")
}

/// Record that the copy of a config about to be made at `path` is seatwise's. Its name doesn't say so: a person makes
/// a `config.toml.bak` too.
pub fn note_copy(path: &Path, content: &[u8]) -> Result<()> {
    let record = copies_file();
    let _held = crate::store::lock(&record)?;
    let mut known: BTreeMap<String, String> = crate::store::read_json(&record)?.unwrap_or_default();
    known.insert(path.display().to_string(), crate::store::digest(content));
    crate::store::write_json(&record, &known)
}

/// The config, the copies `seat init --force` left beside it and nobody changed since, and its lock file; the config
/// itself comes last. Then what has a copy's name and isn't known to be one (0.23.1 and before kept no record).
fn config_files() -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let config = paths::config_file();
    let copies: BTreeMap<String, String> =
        crate::store::read_json(&copies_file())?.unwrap_or_default();
    let (mut ours, mut unsure) = (Vec::new(), Vec::new());
    if let (Some(dir), Some(name)) = (config.parent(), config.file_name()) {
        let name = name.to_string_lossy();
        for f in std::fs::read_dir(dir)? {
            let f = f?;
            let its = f.file_name().to_string_lossy().into_owned();
            let rest = its.strip_prefix(&*name);
            let copy = rest.and_then(|r| r.strip_prefix(".bak"));
            let numbered = |r: &str| {
                r.is_empty() || {
                    r.strip_prefix('.')
                        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                }
            };
            let file = f.file_type()?.is_file();
            if rest == Some(".lock") {
                let ours_it_is = file && f.metadata()?.len() == 0;
                if ours_it_is { &mut ours } else { &mut unsure }.push(f.path());
            } else if copy.is_some_and(numbered) {
                let is_copy = file
                    && copies
                        .get(&f.path().display().to_string())
                        .is_some_and(|d| {
                            std::fs::read(f.path()).is_ok_and(|t| *d == crate::store::digest(&t))
                        });
                if is_copy { &mut ours } else { &mut unsure }.push(f.path());
            }
        }
    }
    ours.sort();
    unsure.sort();
    ours.push(config);
    Ok((ours, unsure))
}

impl Plan {
    /// What it does, one line each, for the question before it.
    pub fn lines(&self, cfg: &Config) -> Vec<String> {
        let short = |p: &PathBuf| paths::contract(p);
        let mut out = vec!["Uninstalling seatwise:".to_string()];
        for s in &cfg.seats {
            out.push(format!(
                "  seat '{}': seatwise's guard hooks, status line, tools, skills and enforced settings come out of {}",
                s.name,
                paths::contract(&s.config_dir())
            ));
        }
        for (_, root) in &self.presets {
            out.push(if root.is_dir() {
                format!(
                    "  the preset's settings come out of the project {}",
                    short(root)
                )
            } else {
                format!(
                    "  the project {} isn't there: if it is on a drive, connect it first, or the preset's settings stay \
                     in it",
                    short(root)
                )
            });
        }
        match self.job {
            sentinel::Job::None => {}
            sentinel::Job::Here => out.push("  the sentinel's background job stops".into()),
            sentinel::Job::Elsewhere => {
                out.push(
                    "  kept: the sentinel's background job, which isn't known to be this config's (another config may \
                     have set it up). `seat sentinel uninstall` stops it"
                        .into(),
                );
            }
            sentinel::Job::Foreign => out.push(format!("  kept: {}", sentinel::foreign())),
        }
        if self.shim {
            out.push("  the `claude` shim goes".into());
        }
        if !self.secrets.is_empty() {
            out.push(format!(
                "  deleted: the vault's stored secrets: {} (cannot be undone)",
                vault::names(&self.secrets)
            ));
        }
        if !self.others_secrets.is_empty() {
            out.push(format!(
                "  kept: stored secrets that aren't known to be this config's alone: {}",
                vault::names(&self.others_secrets)
            ));
        }
        let to = |p: &PathBuf| match crate::clean::no_trash(p) {
            None => "to the trash".to_string(),
            Some(why) => format!("left for you to delete ({why})"),
        };
        if let Some(data) = &self.data {
            out.push(if self.data_goes() {
                format!(
                    "  {}: {} (tasks, mail, handoffs, snapshots, logs)",
                    to(data),
                    short(data)
                )
            } else {
                format!("  kept: {}: {}", short(data), self.data_stays.join("; "))
            });
        }
        let config = self.config.last().expect("the config itself");
        let files: Vec<String> = self.config.iter().map(short).collect();
        out.push(format!("  {}: {}", to(config), files.join(", ")));
        if !self.unsure.is_empty() {
            let files: Vec<String> = self.unsure.iter().map(short).collect();
            out.push(format!(
                "  kept: {}, not known to be seatwise's",
                files.join(", ")
            ));
        }
        out.push(
            "  kept: every seat's folder with its logins, chats and settings, the desktop app's data, your projects"
                .into(),
        );
        if let Some(d) = &self.shared {
            out.push(format!("  kept: {}, your own shared files", short(d)));
        }
        if !self.pulled.is_empty() {
            let files: Vec<String> = self.pulled.iter().map(short).collect();
            out.push(format!(
                "  kept: what `seat vault pull` wrote, maybe with secrets in it: {}",
                files.join(", ")
            ));
        }
        out
    }

    /// What a run that failed has left to go on with.
    pub fn left(&self) -> &'static str {
        match &self.data {
            Some(d) if matches!(crate::store::there(d), Ok(false)) => {
                "everything else is done, and the config is still there"
            }
            _ => "the config and the records it needs are still there",
        }
    }

    fn data_goes(&self) -> bool {
        self.data_stays.is_empty()
    }

    /// Do it. What failed is named in the result; then the config and the records are all still there.
    pub fn carry_out(&self, cfg: &Config, exe: &Path) -> crate::intent::Settled {
        let mut out = crate::intent::Settled::default();
        let without = Config {
            track: cfg.track.clone(),
            ..Config::default()
        };
        for seat in &cfg.seats {
            let done = remove::detach(&without, seat, exe);
            let named = |n: String| format!("seat '{}': {n}", seat.name);
            out.notes.extend(done.notes.into_iter().map(named));
            out.failed.extend(done.failed.into_iter().map(named));
        }
        for p in self.presets.iter().filter(|(_, root)| root.is_dir()) {
            match preset::take_out(p) {
                Ok(change) => out.notes.extend(change.map(|c| c.note(None))),
                Err(e) => out.failed.push(format!(
                    "the preset's settings in {} stay: {e:#}",
                    paths::contract(&p.1)
                )),
            }
        }
        if self.job == sentinel::Job::Here {
            match sentinel::carry_out(&sentinel::unschedule(), false) {
                Ok(()) => out
                    .notes
                    .push("the sentinel's background job is gone".into()),
                Err(e) => out
                    .failed
                    .push(format!("the sentinel's background job stays: {e:#}")),
            }
        }
        // From here on nothing comes back, and the steps above need what goes now.
        if !out.failed.is_empty() {
            return out;
        }
        if let Err(e) = vault::forget_all(&self.secrets) {
            out.failed.push(format!("{e:#}"));
            return out;
        }
        if !self.secrets.is_empty() {
            out.notes.push(format!(
                "stored secrets deleted: {}",
                vault::names(&self.secrets)
            ));
        }
        if self.shim
            && let Err(e) = shim::uninstall()
        {
            out.failed.push(format!("the `claude` shim stays: {e:#}"));
            return out;
        }
        // The config's copies are known by a record in the data folder, and everything by the config: it goes last.
        let (config, copies) = self.config.split_last().expect("the config itself");
        let data = self.data.iter().filter(|_| self.data_goes());
        for f in copies.iter().chain(data).chain([config]) {
            let put = match crate::store::there(f) {
                Ok(false) => continue,
                Ok(true) => to_trash(f),
                Err(e) => Err(e),
            };
            match put {
                Ok(note) => out.notes.push(note),
                Err(e) => {
                    out.failed.push(format!("{e:#}"));
                    return out;
                }
            }
        }
        // Only when it is empty by now: what else is in it is the person's. The folder of a config kept somewhere else
        // isn't seatwise's.
        if let Some(dir) = paths::config_file().parent()
            && dir.file_name().is_some_and(|n| n == "seatwise")
        {
            let _ = std::fs::remove_dir(dir);
        }
        out
    }
}

/// Move it to the trash, or say that it is left where there is no trash for it, as the plan said before.
fn to_trash(path: &Path) -> Result<String> {
    let mut at = paths::contract(path);
    if let Ok(to) = std::fs::read_link(path) {
        at.push_str(&format!(
            " (a link: {} stays, delete it yourself)",
            paths::contract(&to)
        ));
    }
    if let Some(why) = crate::clean::no_trash(path) {
        return Ok(format!("left for you to delete: {at} ({why})"));
    }
    crate::clean::trash(path).with_context(|| format!("{at} is still there"))?;
    Ok(format!("moved to the trash: {at}"))
}

/// What a person does next: start the agent without seatwise, and take out what only they should.
pub fn afterwards(cfg: &Config, exe: &Path) -> Vec<String> {
    let mut out = vec!["To start each account without seatwise:".to_string()];
    for s in &cfg.seats {
        let program = s.agent.binary();
        let line = match crate::start::home(s) {
            (_, None) => program.to_string(),
            (var, Some(dir)) if cfg!(windows) => {
                format!("$env:{var} = '{}'; {program}", dir.replace('\'', "''"))
            }
            (var, Some(dir)) => format!("{var}={} {program}", quote::sh(&dir)),
        };
        out.push(format!("  {}: {line}", s.name));
    }
    out.push("Left for you:".into());
    let (lines, unread) = shell::start_up_lines();
    if !lines.is_empty() {
        out.push(format!(
            "  delete what runs seatwise in your shell's start-up files: {}",
            lines.join("; ")
        ));
    }
    for e in unread {
        out.push(format!(
            "  look for `seat` in a start-up file that can't be read: {e}"
        ));
    }
    let cargo = exe
        .parent()
        .is_some_and(|d| d.ends_with(".cargo/bin") || d.ends_with(".cargo\\bin"));
    out.push(if cargo {
        "  delete the program: cargo uninstall seatwise".into()
    } else {
        format!("  delete the program: {}", paths::contract(exe))
    });
    out
}
