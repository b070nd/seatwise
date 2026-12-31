//! `seat tui`: one screen for what is otherwise spread over many commands. Tabs along the top, a list on the left,
//! the selected item's card on the right, what can be done to it along the bottom.
//!
//! The values of the selected item that can be changed are fields at the top of its card, changed where they are:
//! a click (or tab to it, then enter) flips a switch, lists a choice's values, or asks for the text. What can be done
//! to the item is a row of buttons along the bottom, each with its key.
//!
//! Everything works with the keyboard and the mouse: click a tab, a row or an action; scroll with the wheel;
//! right-click (or `.`) for a menu; double-click (or enter) for the first action; drag a row onto a target in the
//! drop bar (or `m`, then ←/→ and enter): a vault entry onto a seat or a role grants it, a project onto a seat gives
//! it the folder, a seat onto a role puts it in, a task onto a seat hands it over, a request onto approve or deny
//! decides it. Drag the line between the list and the card to resize them.
//!
//! How it is put together:
//! - [`model`]: tabs, items by stable id, actions, commands, drag payloads and drop targets.
//! - [`panes`]: one module per tab, behind one interface.
//! - [`snapshot`]: what the screen shows besides the config, read on its own clock.
//! - [`input`]: every terminal event, and the mode stack (prompt, question, menu, drag, editor, help).
//! - [`hit`]: where things were drawn, so a pointer finds them.
//! - Changes go through [`crate::intent`]: config ones are staged and written on `w` (keeping comments), the rest
//!   act now.

mod editor;
mod hit;
pub mod input;
pub mod model;
mod panes;
mod snapshot;
mod widgets;

use crate::config::Config;
use crate::edit::ConfigFile;
use crate::intent::{self, Effect, Intent};
use crate::{desktop, paths};
use anyhow::Result;
use hit::{HitMap, Region};
use input::{Input, Mode, Press, Prompt};
use model::{Act, Action, Cmd, Control, Ctx, Field, Item, ItemId, Pane, TABS, Tab};
use ratatui::crossterm::event;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Wrap};
use snapshot::Snapshot;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;
use widgets::{ACCENT, dim, plain};

pub use editor::Editor;

/// Where a tab's list stands: the item picked (by id, so a refresh keeps it) and the first row shown.
#[derive(Debug, Clone, Default)]
struct Cursor {
    id: Option<ItemId>,
    index: usize,
    offset: usize,
}

/// A card is cached for one item at one state.
/// With whether a revealed value shows: a card with one is never drawn again after its time.
type CardKey = (Key, Option<ItemId>, Option<Instant>);
type Key = (usize, u64, u64);

/// Work that runs in the background while the screen goes on: the desktop update, which takes minutes.
pub struct Job {
    what: String,
    started: Instant,
    rx: std::sync::mpsc::Receiver<JobMsg>,
}

enum JobMsg {
    Line(String),
    Done(std::result::Result<(), String>),
}

/// A throbber's frames, one per tenth of a second.
const SPIN: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub struct App {
    pub file: ConfigFile,
    pub cfg: Config,
    pub tab: usize,
    pub dirty: bool,
    /// The config changes not yet written, in order: replayed onto the file when it is.
    staged: Vec<Intent>,
    pub msg: String,
    pub quit: bool,
    /// What the screen shows besides the config.
    pub snap: Snapshot,
    /// When set, what would start a process or act now is written here instead (tests).
    pub recorded: Option<Vec<String>>,
    /// Started from inside an agent session: the vault and sandboxes are for a person, so they are refused.
    pub from_session: bool,
    /// Reads the board and the process list, and settles seats after a write. Off in tests.
    pub live: bool,
    /// The background job running now; quitting waits for it.
    pub job: Option<Job>,
    /// What the running or last job said, line by line.
    run_log: Vec<String>,
    /// Values shown on request, and since when.
    revealed: Option<(model::Revealed, Instant)>,
    /// This process's parents (see [`desktop::ancestors`]); `None`: unknown.
    pub ancestors: Option<Vec<u32>>,
    exe: PathBuf,
    cursors: Vec<Cursor>,
    card_scroll: u16,
    /// The field of the card in focus (tab walks them); None: the list has it.
    pub focus: Option<usize>,
    /// Usage lines per seat, loaded on `u` (it asks the vendor's endpoint).
    usage: HashMap<String, std::result::Result<crate::usage::Usage, String>>,
    modes: Vec<Mode>,
    hits: HitMap,
    /// The actions in the bar as last drawn (a click picks one by index).
    frame_actions: Vec<Action>,
    hover: Option<(u16, u16)>,
    press: Option<Press>,
    last_click: Option<(Instant, ItemId)>,
    /// The list's share of the width, in percent.
    split: u16,
    screen: Rect,
    /// Bumped on every config change (and usage load): caches key on it with the snapshot's.
    generation: u64,
    items_cache: RefCell<Option<(Key, Vec<Item>)>>,
    card_cache: RefCell<Option<(CardKey, Vec<Line<'static>>)>>,
}

fn said(e: &anyhow::Error) -> String {
    crate::error::render(e)
        .0
        .iter()
        .map(|l| l.trim().trim_start_matches("seat: "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

impl App {
    pub fn new(file: ConfigFile, exe: &Path, live: bool) -> Result<Self> {
        let cfg = file.config()?;
        let mut app = Self {
            file,
            cfg,
            tab: 0,
            dirty: false,
            staged: Vec::new(),
            msg: String::new(),
            quit: false,
            snap: Snapshot::default(),
            recorded: None,
            from_session: crate::privacy::agent(),
            live,
            job: None,
            run_log: Vec::new(),
            revealed: None,
            ancestors: if live {
                desktop::ancestors()
            } else {
                Some(Vec::new())
            },
            exe: exe.to_path_buf(),
            cursors: vec![Cursor::default(); TABS.len()],
            card_scroll: 0,
            focus: None,
            usage: HashMap::new(),
            modes: Vec::new(),
            hits: HitMap::default(),
            frame_actions: Vec::new(),
            hover: None,
            press: None,
            last_click: None,
            split: 38,
            screen: Rect::default(),
            generation: 0,
            items_cache: RefCell::new(None),
            card_cache: RefCell::new(None),
        };
        app.refresh();
        app.world();
        Ok(app)
    }

    /// Rebuild what follows from the config after a change.
    fn refresh(&mut self) {
        self.snap.config_part(&self.cfg, &self.exe);
        self.generation += 1;
    }

    /// Read the board (and what runs, when the tab shows it) again.
    pub fn world(&mut self) {
        if self.live {
            let processes = self.pane().needs_processes();
            self.snap.world(&self.cfg, processes);
        }
    }

    pub fn current(&self) -> Tab {
        TABS[self.tab]
    }

    fn pane(&self) -> &'static dyn Pane {
        panes::pane(self.current())
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            cfg: &self.cfg,
            snap: &self.snap,
            usage: &self.usage,
            exe: &self.exe,
            dirty: self.dirty,
            from_session: self.from_session,
            live: self.live,
            inside_app: match (&self.ancestors, &self.snap.unlisted) {
                (Some(up), None) => Some(self.snap.desktops.iter().any(|i| up.contains(&i.pid))),
                _ => None,
            },
            run_log: &self.run_log,
            running_job: self.job.is_some(),
            revealed: self
                .revealed
                .as_ref()
                .filter(|(_, at)| at.elapsed() < model::REVEAL_FOR)
                .map(|(r, _)| r),
        }
    }

    fn key_now(&self) -> Key {
        (self.tab, self.generation, self.snap.generation)
    }

    fn items(&self) -> Vec<Item> {
        let key = self.key_now();
        if let Some((k, items)) = self.items_cache.borrow().as_ref()
            && *k == key
        {
            return items.clone();
        }
        let items = self.pane().items(&self.ctx());
        *self.items_cache.borrow_mut() = Some((key, items.clone()));
        items
    }

    /// The selected item: the one picked, while it is still there; else the row at the same place.
    pub fn selected(&self) -> Option<ItemId> {
        let items = self.items();
        let c = &self.cursors[self.tab];
        if let Some(id) = &c.id
            && items.iter().any(|i| i.id == *id)
        {
            return Some(id.clone());
        }
        items
            .get(c.index.min(items.len().saturating_sub(1)))
            .map(|i| i.id.clone())
    }

    fn selected_index(&self) -> usize {
        let items = self.items();
        self.selected()
            .and_then(|id| items.iter().position(|i| i.id == id))
            .unwrap_or(0)
    }

    pub fn select(&mut self, id: &ItemId) {
        if let Some(i) = self.items().iter().position(|x| x.id == *id) {
            let c = &mut self.cursors[self.tab];
            if c.id.as_ref() != Some(id) {
                self.card_scroll = 0;
                self.focus = None;
            }
            c.id = Some(id.clone());
            c.index = i;
        }
    }

    fn move_sel(&mut self, by: i32) {
        let items = self.items();
        if items.is_empty() {
            return;
        }
        let i =
            (self.selected_index() as i64 + by as i64).clamp(0, items.len() as i64 - 1) as usize;
        let id = items[i].id.clone();
        self.select(&id);
    }

    fn goto_tab(&mut self, i: usize) {
        if i != self.tab {
            self.tab = i;
            self.card_scroll = 0;
            self.focus = None;
            self.world();
        }
    }

    fn scroll_card(&mut self, by: i32) {
        self.card_scroll = (self.card_scroll as i32 + by).max(0) as u16;
    }

    /// What can be done now in the tab, for the selected item: the tab's own actions, then a key for each field
    /// that has one (the tab's own win a key they share).
    fn actions(&self) -> Vec<Action> {
        let id = self.selected();
        let mut out = self.pane().actions(&self.ctx(), id.as_ref());
        for (i, f) in self.fields().into_iter().enumerate() {
            let Some(key) = f.key else { continue };
            if out.iter().any(|a| a.key == key) {
                continue;
            }
            out.push(match &f.control {
                Control::Locked(why) => Action::refuse(key, why.clone()),
                Control::Toggle { on, .. } => Action::new(
                    key,
                    format!("{}: {}", f.label, if *on { "on" } else { "off" }),
                    Cmd::Field(i),
                ),
                Control::Choice(_) => {
                    Action::new(key, format!("{}: {} ▾", f.label, f.value), Cmd::Field(i))
                }
                Control::Text(_) => {
                    Action::new(key, format!("{}: {} ✎", f.label, f.value), Cmd::Field(i))
                }
                Control::Buttons(_) | Control::Show => continue,
            });
        }
        out
    }

    /// The fields of the selected item.
    fn fields(&self) -> Vec<Field> {
        match self.selected() {
            Some(id) => self.pane().fields(&self.ctx(), &id),
            None => Vec::new(),
        }
    }

    /// Change field `i` in place: what its control does when clicked or entered.
    fn change_field(&mut self, i: usize) -> bool {
        let Some(f) = self.fields().into_iter().nth(i) else {
            return false;
        };
        let at = self
            .hits
            .find(&hit::Region::Field(i))
            .map_or_else(|| self.row_anchor(), |r| (r.x, r.y + 1));
        match f.control {
            Control::Toggle { cmd, .. } => self.exec(cmd),
            Control::Choice(opts) => {
                let sel = opts.iter().position(|o| o.current).unwrap_or(0);
                let actions = opts
                    .into_iter()
                    .enumerate()
                    .map(|(n, o)| {
                        let key = char::from_digit(n as u32 + 1, 36).unwrap_or('·');
                        let mark = if o.current { "● " } else { "  " };
                        Action::new(key, format!("{mark}{}", o.label), o.cmd)
                    })
                    .collect();
                self.modes.push(Mode::Menu { actions, sel, at });
                true
            }
            Control::Text(p) => self.exec(Cmd::Ask(p)),
            Control::Buttons(actions) => {
                let mut actions: Vec<Action> = actions.into_iter().filter(|a| !a.hidden).collect();
                if actions.is_empty() {
                    return false;
                }
                // One button: pressing the field presses it.
                if actions.len() == 1 {
                    return self.exec(actions.remove(0).cmd);
                }
                self.modes.push(Mode::Menu {
                    actions,
                    sel: 0,
                    at,
                });
                true
            }
            Control::Locked(why) => self.exec(Cmd::Say(why)),
            Control::Show => self.exec(Cmd::Say(format!("{} can't be changed here", f.label))),
        }
    }

    fn card(&self) -> Vec<Line<'static>> {
        let id = self.selected();
        let ctx = self.ctx();
        let shown = ctx.revealed.and(self.revealed.as_ref()).map(|(_, at)| *at);
        let key = (self.key_now(), id.clone(), shown);
        if let Some((k, lines)) = self.card_cache.borrow().as_ref()
            && *k == key
        {
            return lines.clone();
        }
        let lines = match &id {
            Some(id) => self.pane().card(&ctx, id),
            None => self.pane().empty(&ctx),
        };
        *self.card_cache.borrow_mut() = Some((key, lines.clone()));
        lines
    }

    /// The rows of the current tab, as plain text (what the tests read).
    pub fn rows(&self) -> Vec<String> {
        self.items().iter().map(|i| plain(&i.line)).collect()
    }

    /// The card of the selected row, as plain text (what the tests read).
    pub fn detail(&self) -> String {
        self.card().iter().map(|l| plain(l) + "\n").collect()
    }

    /// The prompt being typed, if any.
    pub fn prompt(&self) -> Option<&Prompt> {
        match self.modes.last() {
            Some(Mode::Prompt(p)) => Some(p),
            _ => None,
        }
    }

    /// The question waiting for an answer, if any.
    pub fn question(&self) -> Option<&str> {
        match self.modes.last() {
            Some(Mode::Confirm { ask, .. }) => Some(ask),
            _ => None,
        }
    }

    pub fn dragging(&self) -> Option<&input::Drag> {
        match self.modes.last() {
            Some(Mode::Drag(d)) => Some(d),
            _ => None,
        }
    }

    /// Stage a config change on a copy; keep it only if the config is still valid. Whether it was kept.
    fn stage(&mut self, i: &Intent) -> bool {
        let mut next = self.file.clone();
        match intent::edit(&mut next, i).and_then(|done| Ok((done, next.config()?))) {
            Ok((done, cfg)) => {
                self.file = next;
                self.cfg = cfg;
                self.staged.push(i.clone());
                self.dirty = true;
                self.msg = format!("{done} (w writes it)");
                self.refresh();
                true
            }
            Err(e) => {
                self.msg = format!("not changed: {}", said(&e));
                false
            }
        }
    }

    /// Write the staged changes onto the file as it is now, so that what was changed elsewhere meanwhile stays.
    fn write(&mut self) -> anyhow::Result<()> {
        let mut file = self.file.reopen()?;
        for i in &self.staged {
            // Already so: someone else made the same change.
            let _same = intent::edit_or_same(&mut file, i)?;
        }
        file.save()?;
        self.cfg = file.config()?;
        self.file = file;
        self.staged.clear();
        self.refresh();
        Ok(())
    }

    /// Do what acts now. Whether it worked.
    fn act_now(&mut self, i: &Intent) -> bool {
        if let Some(log) = self.recorded.as_mut() {
            log.push(i.describe());
            self.msg = i.describe();
            return true;
        }
        let config = self.file.path().to_path_buf();
        let ctx = intent::Ctx {
            exe: &self.exe,
            config: &config,
        };
        let ok = match intent::now(&self.cfg, i, &ctx) {
            Ok(done) => {
                self.msg = done;
                true
            }
            Err(e) => {
                self.msg = said(&e);
                false
            }
        };
        // An approval wrote the config: show what it is now (nothing else is unsaved then).
        if ok
            && matches!(i, Intent::Decide { approve: true, .. })
            && !self.dirty
            && let Ok(f) = self.file.reopen()
            && let Ok(cfg) = f.config()
        {
            self.cfg = cfg;
            self.file = f;
            self.refresh();
        }
        self.world();
        ok
    }

    /// `exec` where the caller doesn't care whether it worked (the message says).
    pub fn go(&mut self, cmd: Cmd) {
        self.exec(cmd);
    }

    /// Whether it worked; a sequence stops at the first that doesn't.
    pub fn exec(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Do(i) => match i.effect() {
                Effect::Config => self.stage(&i),
                Effect::Now => self.act_now(&i),
            },
            Cmd::Confirm { ask, key, yes } => {
                self.modes.push(Mode::Confirm {
                    ask: ask.clone(),
                    key,
                    yes: *yes,
                });
                self.msg = ask;
                true
            }
            Cmd::Ask(p) => {
                self.modes.push(Mode::Prompt(p));
                true
            }
            Cmd::Run { seat, act } => {
                self.run_act(seat, act);
                true
            }
            Cmd::Usage(seat) => {
                let Some(s) = self.cfg.seat(&seat).cloned() else {
                    return false;
                };
                let got = if self.live {
                    crate::usage::fetch(&s).map_err(|e| format!("{e:#}"))
                } else {
                    Err("not asked (offline)".into())
                };
                self.msg = match &got {
                    Ok(_) => format!("usage of {seat} loaded"),
                    Err(_) => format!("usage of {seat} not available"),
                };
                self.usage.insert(seat, got);
                self.generation += 1;
                true
            }
            Cmd::Sentinel => {
                let found = crate::sentinel::run(&self.cfg, &[]).findings;
                self.msg = format!("sentinel: {} suggestion(s)", found.len());
                self.snap.report = crate::sentinel::last_report();
                self.snap.generation += 1;
                true
            }
            Cmd::EditPreset(name) => {
                self.open_editor(&name);
                true
            }
            Cmd::Select(id) => {
                self.select(&id);
                true
            }
            Cmd::Field(i) => self.change_field(i),
            Cmd::Say(text) => {
                self.msg = text;
                false
            }
            Cmd::Copy(text) => {
                if let Some(log) = self.recorded.as_mut() {
                    log.push(format!("copy `{text}`"));
                    self.msg = format!("copied `{text}`");
                    return true;
                }
                self.msg = match crate::link::set_clipboard(&text) {
                    Ok(()) => format!("copied `{text}` to the clipboard"),
                    Err(e) => format!(
                        "couldn't copy ({e:#}): hold Option (macOS) or Shift while dragging to select `{text}`"
                    ),
                };
                true
            }
            Cmd::Choose(actions) => {
                let at = self.row_anchor();
                self.modes.push(input::Mode::Menu {
                    actions,
                    sel: 0,
                    at,
                });
                true
            }
            Cmd::Seq(cmds) => cmds.into_iter().all(|c| self.exec(c)),
            Cmd::Reveal(name) => self.reveal(&name),
            Cmd::Write => match self.write() {
                Ok(()) => {
                    self.dirty = false;
                    self.msg = format!("written to {}", paths::contract(self.file.path()));
                    if self.live {
                        let settled = intent::settle(&self.cfg, &self.exe);
                        let notes: Vec<String> =
                            settled.failed.into_iter().chain(settled.notes).collect();
                        if !notes.is_empty() {
                            self.msg += &format!("; {}", notes.join("; "));
                        }
                    }
                    true
                }
                Err(e) => {
                    self.msg = format!("not written: {}", said(&e));
                    false
                }
            },
            Cmd::Quit => {
                self.quit = true;
                true
            }
        }
    }

    /// Read an entry's values for the card: the shared one, the seats' and the scopes'. For the person at the
    /// keyboard only; the keychain may ask first.
    fn reveal(&mut self, name: &str) -> bool {
        if self.from_session {
            self.msg = "the vault is managed by a person, not from a session".into();
            return false;
        }
        if let Some(log) = self.recorded.as_mut() {
            log.push(format!("reveal {name}"));
            self.msg = format!("reveal {name}");
            return true;
        }
        let Some(e) = self.cfg.vault.get(name) else {
            return false;
        };
        let read = || -> Result<Vec<(String, String)>> {
            let mut holders: Vec<Option<String>> = vec![None];
            holders.extend(crate::vault::held_by(e, name)?.into_iter().map(Some));
            let mut out = Vec::new();
            for h in holders {
                if let Some(v) = crate::vault::reveal(&self.cfg, name, h.as_deref())? {
                    out.push((crate::vault::holder_label(&self.cfg, h.as_deref()), v));
                }
            }
            Ok(out)
        };
        match read() {
            Ok(values) => {
                self.msg = format!(
                    "{name}: {} value(s) shown for {}s",
                    values.len(),
                    model::REVEAL_FOR.as_secs()
                );
                self.revealed = Some(((name.to_string(), values), Instant::now()));
                true
            }
            Err(e) => {
                self.msg = format!("couldn't read {name}: {}", said(&e));
                false
            }
        }
    }

    /// Start or stop something.
    fn run_act(&mut self, seat: String, act: Act) {
        if self.job.is_some() {
            self.msg = "wait for the desktop update to finish first".into();
            return;
        }
        let what = match &act {
            Act::Desktop => format!("start seat '{seat}' desktop"),
            Act::Quit => format!("quit seat '{seat}' desktop"),
            Act::Restart => format!("restart seat '{seat}' desktop"),
            Act::Term(dir) => format!(
                "open a terminal on seat '{seat}' in {}",
                paths::contract(dir)
            ),
            Act::QuitWithoutSeat => "quit the desktop windows without a seat".into(),
            Act::Update { staged } => format!(
                "update the desktop app ({})",
                staged
                    .as_ref()
                    .map_or("fetch one".to_string(), |v| format!("install {v}"))
            ),
        };
        if let Some(log) = self.recorded.as_mut() {
            log.push(what.clone());
            self.msg = what;
            if let Act::Update { staged } = act {
                // A stand-in that ends as the real update does.
                let before = self.snap.updater.as_ref().and_then(|u| u.installed.clone());
                self.start_job("updating the desktop app", move |say| {
                    say("only 'w' runs now".into());
                    say(format!(
                        "updated from {} to {}",
                        before.unwrap_or_default(),
                        staged.unwrap_or_default()
                    ));
                    Ok(())
                });
            }
            return;
        }
        if let Act::Update { staged } = act {
            let cfg = self.cfg.clone();
            let exe = self.exe.clone();
            self.start_job("updating the desktop app", move |say| {
                desktop::update(
                    &cfg,
                    &mut desktop::Local {
                        cfg: &cfg,
                        exe: &exe,
                    },
                    true,
                    staged.is_none(),
                    std::time::Duration::from_secs(10 * 60),
                    say,
                )
            });
            return;
        }
        let result = match (act, self.cfg.seat(&seat).cloned()) {
            (Act::QuitWithoutSeat, _) => return self.quit_windows_without_seat(),
            (Act::Update { .. }, _) => return,
            (_, None) => return,
            (Act::Desktop, Some(s)) => desktop::open(&self.cfg, &s, &self.exe),
            (Act::Quit, Some(s)) => desktop::quit(&self.cfg, &s),
            (Act::Restart, Some(s)) => desktop::restart(&self.cfg, &s, &self.exe),
            (Act::Term(dir), Some(s)) => {
                let profile: Vec<String> = self.cfg.terminal.profile.iter().cloned().collect();
                let words = crate::term::run_words(&self.exe, &s.name, &profile, false, &[]);
                crate::term::open(&self.cfg, &dir, &crate::term::shell_line(&dir, &words))
                    .map(|()| vec![format!("{what}: done")])
            }
        };
        self.msg = match result {
            Ok(lines) => lines.join("; "),
            Err(e) => said(&e),
        };
        self.world();
    }

    /// Run `work` on a thread; what it says arrives through [`App::tick`].
    fn start_job(
        &mut self,
        what: &str,
        work: impl FnOnce(&mut dyn FnMut(String)) -> Result<()> + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let lines = tx.clone();
            let done = work(&mut |l| {
                let _ = lines.send(JobMsg::Line(l));
            });
            let _ = tx.send(JobMsg::Done(done.map_err(|e| said(&e))));
        });
        self.run_log.clear();
        self.job = Some(Job {
            what: what.into(),
            started: Instant::now(),
            rx,
        });
        self.msg = format!("{what}…");
        self.generation += 1;
    }

    /// Take in what the background job said since the last look, and its end.
    pub fn tick(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.job else {
            return;
        };
        let mut end = None;
        loop {
            match job.rx.try_recv() {
                Ok(JobMsg::Line(l)) => {
                    self.run_log.push(l);
                    self.generation += 1;
                }
                Ok(JobMsg::Done(r)) => {
                    end = Some(r);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    end = Some(Err("it stopped without saying why".into()));
                    break;
                }
            }
        }
        let Some(end) = end else {
            return;
        };
        // The line that says how it ended, if there is one, else the last.
        let key = self
            .run_log
            .iter()
            .rev()
            .find(|l| {
                [
                    "updated from",
                    "no new version",
                    "nothing to update",
                    "no seat's desktop",
                ]
                .iter()
                .any(|k| l.starts_with(k))
            })
            .or(self.run_log.last())
            .cloned()
            .unwrap_or_else(|| "done".into());
        self.msg = match end {
            Ok(()) => format!("desktop update: {key} (the app's card has every line)"),
            Err(e) => format!("desktop update failed: {e}"),
        };
        self.job = None;
        self.generation += 1;
        self.world();
    }

    /// The throbber line while a job runs.
    fn job_line(&self) -> Option<String> {
        let job = self.job.as_ref()?;
        let t = job.started.elapsed();
        let frame = SPIN[(t.as_millis() / 100) as usize % SPIN.len()];
        let secs = t.as_secs();
        let last = self.run_log.last().map_or("", String::as_str);
        Some(format!(
            " {frame} {} · {}:{:02} · {last}",
            job.what,
            secs / 60,
            secs % 60
        ))
    }

    fn quit_windows_without_seat(&mut self) {
        if let Some(why) = &self.snap.unlisted {
            self.msg = format!("which windows run is unknown: {why}");
            return;
        }
        let mut said = Vec::new();
        for i in self.snap.desktops.iter().filter(|i| i.seat.is_none()) {
            match desktop::quit_without_seat(&self.cfg, i) {
                Ok(lines) => said.extend(lines),
                Err(e) => said.push(self::said(&e)),
            }
        }
        self.msg = if said.is_empty() {
            "no desktop window runs without a seat".into()
        } else {
            said.join("; ")
        };
        self.world();
    }

    /// Where a menu opens for the selected row.
    fn row_anchor(&self) -> (u16, u16) {
        self.selected()
            .and_then(|id| self.hits.find(&Region::Row(id)))
            .map_or((self.screen.x + 2, self.screen.y + 4), |r| {
                (r.x + 4, r.y + 1)
            })
    }

    pub fn draw(&mut self, frame: &mut ratatui::Frame) {
        self.hits.clear();
        self.screen = frame.area();
        let [top, body, foot] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(3),
        ])
        .areas(frame.area());
        self.draw_tabs(frame, top);
        let left_w = (body.width as u32 * self.split as u32 / 100) as u16;
        let left = Rect {
            width: left_w,
            ..body
        };
        let right = Rect {
            x: body.x + left_w,
            width: body.width - left_w,
            ..body
        };
        self.draw_list(frame, left);
        if self.editor().is_some() {
            self.draw_editor(frame, right);
        } else {
            self.draw_card(frame, right);
        }
        self.hits.add(
            Rect::new(
                right.x.saturating_sub(1),
                body.y + 1,
                2,
                body.height.saturating_sub(2),
            ),
            Region::Divider,
        );
        self.draw_foot(frame, foot);
        self.draw_popups(frame);
    }

    fn draw_tabs(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(ACCENT))
            .title(Line::from(vec![
                Span::styled(
                    " seatwise ",
                    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if self.dirty { "● unsaved " } else { "" },
                    Style::new().fg(Color::Yellow),
                ),
            ]));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let ctx = self.ctx();
        let labels: Vec<String> = TABS
            .iter()
            .map(|t| {
                let p = panes::pane(*t);
                match p.badge(&ctx) {
                    Some(n) => format!(" {} {n} ", p.title()),
                    None => format!(" {} ", p.title()),
                }
            })
            .collect();
        let width = |l: &String| l.chars().count() as u16 + 1; // with its "│"
        // Skip tabs on the left until the one in use fits, leaving room for the "‹" and "›" marks.
        let more = u16::from(self.tab + 1 < TABS.len());
        let mut first = 0;
        while first < self.tab
            && 1 + labels[first..=self.tab].iter().map(width).sum::<u16>() + more > inner.width
        {
            first += 1;
        }
        let mut spans = Vec::new();
        let mut x = inner.x;
        let mut hits = Vec::new();
        if first > 0 {
            spans.push(Span::styled("‹", dim()));
            x += 1;
        }
        for (i, t) in TABS.iter().enumerate().skip(first) {
            let p = panes::pane(*t);
            let label = labels[i].clone();
            let w = label.chars().count() as u16;
            let room = u16::from(i + 1 < TABS.len());
            if x + w + 1 + room > inner.right() && i != self.tab {
                spans.push(Span::styled("›", dim()));
                break;
            }
            let hovered = self
                .hover
                .is_some_and(|(hx, hy)| hy == inner.y && hx >= x && hx < x + w);
            let style = if i == self.tab {
                Style::new()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else if hovered {
                Style::new().add_modifier(Modifier::UNDERLINED)
            } else if p.badge(&ctx).is_some() {
                Style::new().fg(Color::Yellow)
            } else {
                Style::new()
            };
            spans.push(Span::styled(label, style));
            hits.push((Rect::new(x, inner.y, w, 1), Region::Tab(i)));
            x += w;
            spans.push(Span::styled("│", dim()));
            x += 1;
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), inner);
        for (r, h) in hits {
            self.hits.add(r, h);
        }
    }

    fn draw_list(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let items = self.items();
        let sel = self.selected_index();
        let height = area.height.saturating_sub(2) as usize;
        let c = &mut self.cursors[self.tab];
        let mut offset = c.offset.min(sel);
        if height > 0 && sel >= offset + height {
            offset = sel + 1 - height;
        }
        c.offset = offset;
        c.index = sel;
        let hover_row = self.hover.and_then(|(hx, hy)| {
            (hx > area.x
                && hx < area.right()
                && hy > area.y
                && hy < area.bottom().saturating_sub(1))
            .then(|| offset + (hy - area.y - 1) as usize)
        });
        let rows: Vec<ListItem> = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let li = ListItem::new(it.line.clone());
                if Some(i) == hover_row && i != sel {
                    li.style(Style::new().bg(Color::Indexed(236)))
                } else {
                    li
                }
            })
            .collect();
        let drag_from = self.dragging().map(|d| d.payload.id.clone());
        let mut state = ListState::default()
            .with_offset(offset)
            .with_selected((!items.is_empty()).then_some(sel));
        frame.render_stateful_widget(
            List::new(rows)
                .highlight_style(
                    if drag_from.is_some() {
                        Style::new().bg(Color::Magenta).fg(Color::Black)
                    } else {
                        Style::new().bg(Color::DarkGray)
                    }
                    .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("▌")
                .block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .title(format!(" {} ", self.pane().title()))
                        .title_bottom(
                            Line::from(if items.len() > height && height > 0 {
                                format!(" {}/{} ", sel + 1, items.len())
                            } else {
                                String::new()
                            })
                            .right_aligned(),
                        ),
                ),
            area,
            &mut state,
        );
        self.hits.add(area, Region::List);
        for (row, it) in items.iter().enumerate().skip(offset).take(height) {
            self.hits.add(
                Rect::new(
                    area.x + 1,
                    area.y + 1 + (row - offset) as u16,
                    area.width.saturating_sub(2),
                    1,
                ),
                Region::Row(it.id.clone()),
            );
        }
    }

    fn draw_card(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let id = self.selected();
        let (title, border) = match &id {
            Some(id) => self.pane().card_title(&self.ctx(), id),
            None => (" details ".into(), ACCENT),
        };
        let lines = self.card();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(border))
            .title(title.bold());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.hits.add(area, Region::Card);
        let fields = self.fields();
        // The fields first, each on its own line; the rest of the card scrolls below them.
        let shown = (fields.len() as u16).min(inner.height.saturating_sub(3) / 2);
        let label_w = fields
            .iter()
            .map(|f| f.label.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(8, 20)
            + 2;
        for (i, f) in fields.iter().take(shown as usize).enumerate() {
            let y = inner.y + i as u16;
            self.draw_field(frame, i, f, label_w, Rect::new(inner.x, y, inner.width, 1));
        }
        let mut rest = inner;
        if shown > 0 {
            let rule = Rect::new(inner.x, inner.y + shown, inner.width, 1);
            frame.render_widget(
                Paragraph::new(Span::styled("─".repeat(inner.width as usize), dim())),
                rule,
            );
            rest.y += shown + 1;
            rest.height = rest.height.saturating_sub(shown + 1);
        }
        // Without knowing the wrapped height exactly, keep at least one screen of lines below the top.
        let max = (lines.len() as u16).saturating_sub(rest.height.max(1) / 2);
        self.card_scroll = self.card_scroll.min(max);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.card_scroll, 0)),
            rest,
        );
    }

    /// One field: its label, then its value as a control (a switch, a list, a text, buttons).
    fn draw_field(
        &mut self,
        frame: &mut ratatui::Frame,
        i: usize,
        f: &Field,
        label_w: usize,
        area: Rect,
    ) {
        let focused = self.focus == Some(i);
        let mut spans = vec![Span::styled(
            format!(
                "{}{:<label_w$}",
                if focused { "▸ " } else { "  " },
                widgets::truncate(&f.label, label_w - 1)
            ),
            if focused {
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                dim()
            },
        )];
        let mut x = area.x + spans[0].content.chars().count() as u16;
        let hovered = |s: &Self, x: u16, w: u16| {
            s.hover
                .is_some_and(|(hx, hy)| hy == area.y && hx >= x && hx < x + w)
        };
        let value = match &f.control {
            Control::Toggle { on, .. } => Some(if *on {
                " ● on  ".to_string()
            } else {
                " ○ off ".to_string()
            }),
            Control::Choice(_) => Some(format!(" {} ▾ ", f.value)),
            Control::Text(_) => Some(format!(" {} ✎ ", widgets::truncate(&f.value, 40))),
            Control::Buttons(_) | Control::Show => None,
            Control::Locked(_) => {
                spans.push(Span::styled(format!("{}  ⊘ locked", f.value), dim()));
                None
            }
        };
        if let Some(v) = value {
            let w = v.chars().count() as u16;
            let on = matches!(f.control, Control::Toggle { on: true, .. });
            spans.push(Span::styled(
                v,
                widgets::button(focused || hovered(self, x, w), on),
            ));
            self.hits.add(Rect::new(x, area.y, w, 1), Region::Field(i));
            x += w;
        }
        if matches!(f.control, Control::Buttons(_) | Control::Show) {
            let value = format!(" {} ", f.value);
            x += value.chars().count() as u16;
            spans.push(Span::raw(value));
            let actions: Vec<&Action> = match &f.control {
                Control::Buttons(a) => a.iter().filter(|a| !a.hidden).collect(),
                _ => Vec::new(),
            };
            for (j, a) in actions.iter().enumerate() {
                let label = format!(" {} ", a.label);
                let w = label.chars().count() as u16;
                if x + w + 1 > area.right() {
                    break;
                }
                spans.push(Span::raw(" "));
                x += 1;
                let hot = hovered(self, x, w) || (focused && j == 0);
                spans.push(Span::styled(label, widgets::button(hot, false)));
                self.hits
                    .add(Rect::new(x, area.y, w, 1), Region::FieldButton(i, j));
                x += w;
            }
        }
        if let Some(k) = f.key {
            let key = if k == ' ' {
                "space".to_string()
            } else {
                k.to_string()
            };
            spans.push(Span::styled(format!("  {key}"), dim()));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// A row of buttons from x, each "KEY LABEL": the key on the left of the button, the label on it. Returns
    /// where the row ended.
    fn chips(
        &mut self,
        spans: &mut Vec<Span<'static>>,
        mut x: u16,
        y: u16,
        right: u16,
        chips: Vec<(String, Region, bool)>,
    ) -> u16 {
        for (label, region, picked) in chips {
            let (key, text) = label.split_once(' ').unwrap_or(("", label.as_str()));
            let key = if key.is_empty() {
                String::new()
            } else {
                format!(" {key}")
            };
            let text = format!(" {text} ");
            let w = (key.chars().count() + text.chars().count()) as u16;
            if x + w > right {
                break;
            }
            let hot = picked
                || self
                    .hover
                    .is_some_and(|(hx, hy)| hy == y && hx >= x && hx < x + w);
            let face = widgets::button(hot, false);
            spans.push(Span::styled(
                key,
                if hot {
                    face
                } else {
                    face.fg(ACCENT).add_modifier(Modifier::BOLD)
                },
            ));
            spans.push(Span::styled(text, face));
            self.hits.add(Rect::new(x, y, w, 1), region);
            spans.push(Span::raw(" "));
            x += w + 1;
        }
        x
    }

    fn draw_foot(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let [bar, status, help] = Layout::vertical([Constraint::Length(1); 3]).areas(area);
        let mut spans = vec![Span::raw(" ")];
        let x = bar.x + 1;
        let global: Vec<(String, Region, bool)> = vec![
            ("? help".into(), Region::Key('?'), false),
            (
                if self.dirty {
                    format!("w write ({})", self.staged.len())
                } else {
                    "w write".into()
                },
                Region::Key('w'),
                false,
            ),
            ("q quit".into(), Region::Key('q'), false),
        ];
        let global_w: u16 = global
            .iter()
            .map(|(l, ..)| l.chars().count() as u16 + 3)
            .sum();
        let room = bar.right().saturating_sub(global_w + 1);
        let end = if let Some(d) = self.dragging().cloned() {
            spans.push(Span::styled("drop on: ", Style::new().fg(Color::Magenta)));
            let x = x + 9;
            let chips = d
                .drops
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    (
                        format!("[{}] {}", i + 1, t.label),
                        Region::Drop(i),
                        d.pointer.is_none() && i == d.sel,
                    )
                })
                .collect();
            self.chips(&mut spans, x, bar.y, room, chips)
        } else if self.editor().is_some() {
            spans.push(Span::styled(
                "type search  ↑/↓ pick  enter set  del remove  tab experimental  esc done",
                dim(),
            ));
            room
        } else {
            // The fields' keys are shown by the fields; the bar is for what is done to the item.
            let actions: Vec<Action> = self
                .actions()
                .into_iter()
                .filter(|a| !a.hidden && !matches!(a.cmd, Cmd::Field(_)))
                .collect();
            let chips = actions
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let key = if a.key == ' ' {
                        "space".to_string()
                    } else {
                        a.key.to_string()
                    };
                    (format!("{key} {}", a.label), Region::Action(i), false)
                })
                .collect();
            self.frame_actions = actions;
            self.chips(&mut spans, x, bar.y, room, chips)
        };
        let pad = room.saturating_sub(end) as usize;
        spans.push(Span::raw(" ".repeat(pad)));
        let mut tail = Vec::new();
        self.chips(&mut tail, room.max(end), bar.y, bar.right(), global);
        spans.extend(tail);
        frame.render_widget(Paragraph::new(Line::from(spans)), bar);

        let line = match self.prompt().cloned() {
            Some(p) => {
                let typed = if p.masked {
                    "•".repeat(p.text.chars().count())
                } else {
                    p.text.clone()
                };
                let mut spans = vec![
                    Span::styled(format!(" {}: ", p.label), Style::new().fg(Color::Magenta)),
                    Span::styled(
                        format!("{typed}▏ "),
                        Style::new().add_modifier(Modifier::BOLD),
                    ),
                ];
                let x = status.x
                    + spans
                        .iter()
                        .map(|s| s.content.chars().count() as u16)
                        .sum::<u16>();
                self.chips(
                    &mut spans,
                    x,
                    status.y,
                    status.right(),
                    vec![
                        ("enter ok".into(), Region::Ok, false),
                        ("esc cancel".into(), Region::Cancel, false),
                    ],
                );
                Line::from(spans)
            }
            None => match self.job_line() {
                Some(l) => Line::from(Span::styled(
                    l,
                    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                )),
                None => Line::from(Span::styled(
                    format!(" {}", self.msg),
                    Style::new().fg(ACCENT),
                )),
            },
        };
        frame.render_widget(Paragraph::new(line), status);
        let hint = if self.dragging().is_some() {
            " release on a target (or ←/→ and enter, a number, esc to cancel)"
        } else {
            " ←/→ tab  ↑/↓ move  enter do  tab fields  m move  . menu  · mouse: click a value to change it, wheel, right-click, drag a row onto a target"
        };
        frame.render_widget(Paragraph::new(Span::styled(hint, dim())), help);
    }

    fn draw_popups(&mut self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        match self.modes.last() {
            Some(Mode::Confirm { ask, .. }) => {
                let ask = ask.clone();
                let w = area.width.saturating_sub(4).min(72);
                let text_w = w.saturating_sub(4).max(1) as usize;
                let h = (ask.chars().count() / text_w + 1) as u16 + 4;
                let r = centered(area, w, h);
                frame.render_widget(Clear, r);
                let block = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(Color::Yellow))
                    .title(" confirm ".bold());
                let inner = block.inner(r);
                frame.render_widget(block, r);
                frame.render_widget(
                    Paragraph::new(ask).wrap(Wrap { trim: true }),
                    Rect {
                        height: inner.height.saturating_sub(1),
                        ..inner
                    },
                );
                let y = inner.bottom().saturating_sub(1);
                let mut spans = Vec::new();
                self.chips(
                    &mut spans,
                    inner.x,
                    y,
                    inner.right(),
                    vec![
                        ("y yes".into(), Region::Yes, false),
                        ("n no".into(), Region::No, false),
                    ],
                );
                frame.render_widget(
                    Paragraph::new(Line::from(spans)),
                    Rect::new(inner.x, y, inner.width, 1),
                );
            }
            Some(Mode::Menu { actions, sel, at }) => {
                let (actions, sel, at) = (actions.clone(), *sel, *at);
                let w = actions
                    .iter()
                    .map(|a| a.label.chars().count() as u16 + 10)
                    .max()
                    .unwrap_or(10)
                    .min(area.width);
                let h = (actions.len() as u16 + 2).min(area.height);
                let x = at.0.min(area.right().saturating_sub(w));
                let y = at.1.min(area.bottom().saturating_sub(h));
                let r = Rect::new(x, y, w, h);
                frame.render_widget(Clear, r);
                let hovered = self.hover.and_then(|(hx, hy)| {
                    (hx > r.x && hx < r.right() && hy > r.y && hy < r.bottom() - 1)
                        .then(|| (hy - r.y - 1) as usize)
                });
                let lines: Vec<Line> = actions
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let key = if a.key == ' ' {
                            "␣".to_string()
                        } else {
                            a.key.to_string()
                        };
                        let line = Line::from(vec![
                            Span::styled(format!(" {key:<3}"), Style::new().fg(ACCENT)),
                            Span::raw(a.label.clone()),
                        ]);
                        if i == sel || Some(i) == hovered {
                            line.style(
                                Style::new()
                                    .bg(Color::DarkGray)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            line
                        }
                    })
                    .collect();
                frame.render_widget(
                    Paragraph::new(lines).block(
                        Block::bordered()
                            .border_type(BorderType::Rounded)
                            .border_style(Style::new().fg(ACCENT)),
                    ),
                    r,
                );
                for i in 0..actions.len() as u16 {
                    if r.y + 1 + i < r.bottom().saturating_sub(1) {
                        self.hits.add(
                            Rect::new(r.x + 1, r.y + 1 + i, w.saturating_sub(2), 1),
                            Region::Menu(i as usize),
                        );
                    }
                }
            }
            Some(Mode::Help) => {
                let mut lines = vec![widgets::section(&format!("{} tab", self.pane().title()))];
                for a in self.actions().iter().filter(|a| !a.hidden) {
                    let key = if a.key == ' ' {
                        "space".to_string()
                    } else {
                        a.key.to_string()
                    };
                    lines.push(Line::from(format!("  {key:<7}{}", a.label)));
                }
                lines.extend([
                    Line::default(),
                    widgets::section("everywhere"),
                    Line::from("  ←/→ tab     switch tabs (1-9, 0 jump to one)"),
                    Line::from(
                        "  ↑/↓ j/k     move; pgup/pgdn, home/end; shift+↑/↓ scrolls the card",
                    ),
                    Line::from("  enter       the first action; .  a menu of them"),
                    Line::from(
                        "  tab         walk the card's fields; enter or space changes the one in",
                    ),
                    Line::from(
                        "              focus (a switch flips, a list opens, text asks); esc back",
                    ),
                    Line::from("  m           move the row: ←/→ pick a target, enter drops it"),
                    Line::from("  w           write the config (comments kept); q quit"),
                    Line::default(),
                    widgets::section("mouse"),
                    Line::from("  click       a tab, a row, an action, a field's value, a button"),
                    Line::from("  double      the first action"),
                    Line::from("  right       a menu of what can be done"),
                    Line::from("  wheel       move in the list, scroll the card"),
                    Line::from(
                        "  drag        a row onto a target in the drop bar; the line between",
                    ),
                    Line::from("              the list and the card to resize them"),
                    Line::from(
                        "  select      hold Option (macOS) or Shift while dragging; c copies a",
                    ),
                    Line::from("              command where the card offers it"),
                    Line::default(),
                    widgets::hint("  any key or click closes this"),
                ]);
                let h = (lines.len() as u16 + 2).min(area.height);
                let r = centered(area, 78.min(area.width), h);
                frame.render_widget(Clear, r);
                frame.render_widget(
                    Paragraph::new(lines).block(
                        Block::bordered()
                            .border_type(BorderType::Rounded)
                            .border_style(Style::new().fg(ACCENT))
                            .title(" help ".bold()),
                    ),
                    r,
                );
                self.hits.add(r, Region::Card);
            }
            Some(Mode::Drag(d)) => {
                if let Some((x, y)) = d.pointer {
                    let label = format!(" ⠿ {} ", widgets::truncate(&d.payload.label, 30));
                    let w = (label.chars().count() as u16).min(area.width);
                    let gx = (x + 2).min(area.right().saturating_sub(w));
                    let gy = y.min(area.bottom().saturating_sub(1));
                    let r = Rect::new(gx, gy, w, 1);
                    frame.render_widget(Clear, r);
                    frame.render_widget(
                        Paragraph::new(Span::styled(
                            label,
                            Style::new().fg(Color::Black).bg(Color::Magenta),
                        )),
                        r,
                    );
                }
            }
            _ => {}
        }
    }
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w.min(area.width),
        h.min(area.height),
    )
}

/// Run the screen on the config file.
pub fn run(exe: &Path) -> Result<()> {
    use ratatui::crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    };
    use ratatui::crossterm::execute;
    let mut app = App::new(ConfigFile::open()?, exe, true)?;
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let result = (|| -> Result<()> {
        while !app.quit {
            terminal.draw(|f| app.draw(f))?;
            let mut wait = app.snap.world_at.map_or(snapshot::EVERY, |t| {
                snapshot::EVERY.saturating_sub(t.elapsed())
            });
            // A revealed value goes when its time is up, without waiting for a key.
            if let Some((_, at)) = &app.revealed {
                match model::REVEAL_FOR.checked_sub(at.elapsed()) {
                    Some(left) => wait = left + std::time::Duration::from_millis(50),
                    None => app.revealed = None,
                }
            }
            // A job running: the throbber turns, and what it says shows as it comes.
            if app.job.is_some() {
                wait = wait.min(std::time::Duration::from_millis(100));
            }
            if event::poll(wait)? {
                // Take what is queued (a mouse sweep is many events) before drawing again.
                for _ in 0..64 {
                    if let Some(i) = Input::from_event(event::read()?) {
                        app.handle(i);
                    }
                    if app.quit || !event::poll(std::time::Duration::ZERO)? {
                        break;
                    }
                }
            }
            app.tick();
            // The board and what runs, on their own clock, whatever the input does.
            // Not while a value is revealed: a Kuayle that doesn't answer would keep it on the screen.
            if app.snap.stale() && app.revealed.is_none() {
                app.world();
            }
        }
        Ok(())
    })();
    let _ = execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste
    );
    ratatui::restore();
    result
}

#[doc(hidden)]
pub fn app_at(path: &Path) -> Result<App> {
    App::new(
        ConfigFile::open_at(path)?,
        Path::new("/usr/local/bin/seat"),
        false,
    )
}

#[cfg(test)]
mod tests;
