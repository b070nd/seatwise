//! `seat tui`: one screen for what is otherwise spread over many commands. Tabs along the top, a list on the left,
//! the selected item's card on the right, what can be done to it along the bottom.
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
use model::{Act, Action, Cmd, Ctx, Item, ItemId, Pane, TABS, Tab};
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
type CardKey = (Key, Option<ItemId>);
type Key = (usize, u64, u64);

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
    exe: PathBuf,
    cursors: Vec<Cursor>,
    card_scroll: u16,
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
            exe: exe.to_path_buf(),
            cursors: vec![Cursor::default(); TABS.len()],
            card_scroll: 0,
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
            self.world();
        }
    }

    fn scroll_card(&mut self, by: i32) {
        self.card_scroll = (self.card_scroll as i32 + by).max(0) as u16;
    }

    /// What can be done now in the tab, for the selected item.
    fn actions(&self) -> Vec<Action> {
        let id = self.selected();
        self.pane().actions(&self.ctx(), id.as_ref())
    }

    fn card(&self) -> Vec<Line<'static>> {
        let id = self.selected();
        let key = (self.key_now(), id.clone());
        if let Some((k, lines)) = self.card_cache.borrow().as_ref()
            && *k == key
        {
            return lines.clone();
        }
        let ctx = self.ctx();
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
            Cmd::Say(text) => {
                self.msg = text;
                false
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

    /// Start or stop something.
    fn run_act(&mut self, seat: String, act: Act) {
        let what = match &act {
            Act::Desktop => format!("start seat '{seat}' desktop"),
            Act::Quit => format!("quit seat '{seat}' desktop"),
            Act::Restart => format!("restart seat '{seat}' desktop"),
            Act::Term(dir) => format!(
                "open a terminal on seat '{seat}' in {}",
                paths::contract(dir)
            ),
            Act::QuitWithoutSeat => "quit the desktop windows without a seat".into(),
        };
        if let Some(log) = self.recorded.as_mut() {
            log.push(what.clone());
            self.msg = what;
            return;
        }
        let result = match (act, self.cfg.seat(&seat).cloned()) {
            (Act::QuitWithoutSeat, _) => return self.quit_windows_without_seat(),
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
        let mut spans = Vec::new();
        let mut x = inner.x;
        let mut hits = Vec::new();
        for (i, t) in TABS.iter().enumerate() {
            let p = panes::pane(*t);
            let label = match p.badge(&ctx) {
                Some(n) => format!(" {} {n} ", p.title()),
                None => format!(" {} ", p.title()),
            };
            let w = label.chars().count() as u16;
            if x + w > inner.right() {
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
        let height = area.height.saturating_sub(2);
        // Without knowing the wrapped height exactly, keep at least one screen of lines below the top.
        let max = (lines.len() as u16).saturating_sub(height.max(1) / 2);
        self.card_scroll = self.card_scroll.min(max);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.card_scroll, 0))
                .block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .border_style(Style::new().fg(border))
                        .title(title.bold()),
                ),
            area,
        );
        self.hits.add(area, Region::Card);
    }

    /// A row of clickable chips from x; returns where it ended.
    fn chips(
        &mut self,
        spans: &mut Vec<Span<'static>>,
        mut x: u16,
        y: u16,
        right: u16,
        chips: Vec<(String, Region, bool)>,
    ) -> u16 {
        for (label, region, picked) in chips {
            let w = label.chars().count() as u16;
            if x + w > right {
                break;
            }
            let hovered = self
                .hover
                .is_some_and(|(hx, hy)| hy == y && hx >= x && hx < x + w);
            let style = if picked || hovered {
                Style::new()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(ACCENT)
            };
            spans.push(Span::styled(label, style));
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
            ("w write".into(), Region::Key('w'), false),
            ("q quit".into(), Region::Key('q'), false),
        ];
        let global_w: u16 = global
            .iter()
            .map(|(l, ..)| l.chars().count() as u16 + 1)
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
            let actions: Vec<Action> = self.actions().into_iter().filter(|a| !a.hidden).collect();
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
            None => Line::from(Span::styled(
                format!(" {}", self.msg),
                Style::new().fg(ACCENT),
            )),
        };
        frame.render_widget(Paragraph::new(line), status);
        let hint = if self.dragging().is_some() {
            " release on a target (or ←/→ and enter, a number, esc to cancel)"
        } else {
            " ←/→ tab  ↑/↓ move  enter do  m move  . menu  · mouse: click, wheel, right-click, drag a row onto a target"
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
                        ("[ yes ]".into(), Region::Yes, false),
                        ("[ no ]".into(), Region::No, false),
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
                    Line::from("  m           move the row: ←/→ pick a target, enter drops it"),
                    Line::from("  w           write the config (comments kept); q quit"),
                    Line::default(),
                    widgets::section("mouse"),
                    Line::from("  click       a tab, a row, an action, a button"),
                    Line::from("  double      the first action"),
                    Line::from("  right       a menu of what can be done"),
                    Line::from("  wheel       move in the list, scroll the card"),
                    Line::from(
                        "  drag        a row onto a target in the drop bar; the line between",
                    ),
                    Line::from("              the list and the card to resize them"),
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
            let wait = app.snap.world_at.map_or(snapshot::EVERY, |t| {
                snapshot::EVERY.saturating_sub(t.elapsed())
            });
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
            // The board and what runs, on their own clock, whatever the input does.
            if app.snap.stale() {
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
