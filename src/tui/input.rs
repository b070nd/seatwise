//! Input: every terminal event (keys with their modifiers, the mouse, pasted text, a resize) goes through
//! [`App::handle`]. What it means depends on the mode on top of the stack: browsing (no mode), a prompt, a question,
//! a menu, a drag, the preset editor or the help. Whatever the input, what it does is a [`Cmd`].

use super::App;
use super::editor::Editor;
use super::hit::Region;
use super::model::{Action, Cmd, Drop, ItemId, Payload, TABS};
use crate::config::Config;
use crate::intent::{Intent, Secret, Val};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::time::{Duration, Instant};

/// A terminal event the screen answers.
#[derive(Debug, Clone)]
pub enum Input {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize,
}

impl Input {
    pub fn from_event(e: Event) -> Option<Self> {
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => Some(Input::Key(k)),
            Event::Mouse(m) => Some(Input::Mouse(m)),
            Event::Paste(s) => Some(Input::Paste(s)),
            Event::Resize(..) => Some(Input::Resize),
            _ => None,
        }
    }
}

/// A line typed at the bottom of the screen; a secret shows as dots.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub label: String,
    pub text: String,
    pub masked: bool,
    pub then: Then,
}

impl Prompt {
    pub fn new(label: impl Into<String>, text: String, then: Then) -> Self {
        Self {
            label: label.into(),
            text,
            masked: false,
            then,
        }
    }
}

/// What a finished prompt does with the line.
#[derive(Debug, Clone)]
pub enum Then {
    /// Set an entry's value: the shared one, or a seat's own.
    VaultValue {
        name: String,
        seat: Option<String>,
    },
    /// Which seat's own value to set next.
    VaultSeat {
        name: String,
    },
    VaultGrant {
        name: String,
    },
    /// Which scope (seat:project:environment) a value is set for next; a new one is made.
    VaultScope {
        name: String,
    },
    VaultNew,
    Deny {
        id: String,
    },
    Reassign {
        id: String,
    },
}

impl Then {
    pub fn finish(self, text: &str, cfg: &Config) -> Cmd {
        let text = text.trim();
        match self {
            Then::Deny { id } => Cmd::Do(Intent::Decide {
                request: id,
                approve: false,
                reason: (!text.is_empty()).then(|| text.to_string()),
            }),
            Then::Reassign { id } => Cmd::Do(Intent::Reassign {
                id,
                to: text.into(),
            }),
            Then::VaultSeat { name } => match cfg.seat(text) {
                Some(s) => {
                    let secret = cfg
                        .vault
                        .get(&name)
                        .is_some_and(|e| e.kind == crate::vault::Kind::Secret);
                    let mut p = Prompt::new(
                        format!("seat '{}' own value of {name}", s.name),
                        String::new(),
                        Then::VaultValue {
                            name,
                            seat: Some(s.name.clone()),
                        },
                    );
                    p.masked = secret;
                    Cmd::Ask(p)
                }
                None => Cmd::Say(format!("no seat '{text}'")),
            },
            Then::VaultScope { name } => {
                let parts = match crate::vault::parse_label(cfg, text) {
                    Ok(p) => p,
                    Err(e) => return Cmd::Say(format!("{e:#}")),
                };
                let secret = cfg
                    .vault
                    .get(&name)
                    .is_some_and(|e| e.kind == crate::vault::Kind::Secret);
                let (made, reference) = match crate::vault::find_scope(cfg, &parts) {
                    Some(s) => (None, s.reference.clone()),
                    None => {
                        let (seat, project, env) = parts;
                        let s = crate::vault::Scope {
                            reference: crate::vault::new_ref(cfg),
                            seat,
                            project,
                            env,
                        };
                        (Some(s.clone()), s.reference)
                    }
                };
                let mut p = Prompt::new(
                    format!("{text} value of {name}"),
                    String::new(),
                    Then::VaultValue {
                        name,
                        seat: Some(reference),
                    },
                );
                p.masked = secret;
                match made {
                    Some(s) => Cmd::Seq(vec![Cmd::Do(Intent::Scope(s)), Cmd::Ask(p)]),
                    None => Cmd::Ask(p),
                }
            }
            Then::VaultValue { name, seat } => {
                if text.is_empty() {
                    return Cmd::Say("nothing typed; not set".into());
                }
                let secret = cfg
                    .vault
                    .get(&name)
                    .is_some_and(|e| e.kind == crate::vault::Kind::Secret);
                Cmd::Do(if secret {
                    Intent::Secret {
                        entry: name,
                        seat,
                        value: Some(Secret(text.into())),
                    }
                } else {
                    Intent::Vault {
                        entry: name,
                        key: "value".into(),
                        seat,
                        value: Some(Val::Str(text.into())),
                    }
                })
            }
            Then::VaultGrant { name } => Cmd::Do(Intent::Grants {
                entry: name,
                to: text
                    .split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect(),
            }),
            Then::VaultNew => {
                let mut words = text.split_whitespace();
                let Some(name) = words.next() else {
                    return Cmd::Say("type a NAME".into());
                };
                let kind = words.next().unwrap_or("secret");
                let Some(kind) = crate::vault::Kind::parse(kind) else {
                    return Cmd::Say(format!("'{kind}' is placeholder, secret or connector"));
                };
                if kind == crate::vault::Kind::Connector {
                    return Cmd::Say(
                        "a connector needs its command or url: seat vault add NAME --kind connector --command ... \
                         (or edit the config)"
                            .into(),
                    );
                }
                Cmd::Seq(vec![
                    Cmd::Do(Intent::Vault {
                        entry: name.into(),
                        key: "kind".into(),
                        seat: None,
                        value: Some(Val::Str(kind.as_str().into())),
                    }),
                    Cmd::Select(ItemId::Vault(name.into())),
                ])
            }
        }
    }
}

/// Something carried from a row to a drop target, by the mouse or the keyboard (`m`).
#[derive(Debug, Clone)]
pub struct Drag {
    pub payload: Payload,
    pub drops: Vec<Drop>,
    /// The target picked with the keyboard.
    pub sel: usize,
    /// Where the pointer is, when the mouse carries it.
    pub pointer: Option<(u16, u16)>,
}

/// What the screen is doing, top of the stack first.
pub enum Mode {
    Prompt(Prompt),
    Confirm {
        ask: String,
        key: char,
        yes: Cmd,
    },
    Menu {
        actions: Vec<Action>,
        sel: usize,
        at: (u16, u16),
    },
    Drag(Drag),
    Editor(Editor),
    Help,
}

/// A left button press, until it is released: a click, the start of a drag, or the divider being moved.
#[derive(Debug, Clone)]
pub struct Press {
    pub at: (u16, u16),
    pub region: Option<Region>,
}

const DOUBLE: Duration = Duration::from_millis(450);

impl App {
    /// Answer one terminal event.
    pub fn handle(&mut self, input: Input) {
        match input {
            Input::Resize => {}
            Input::Paste(text) => self.paste(&text),
            Input::Key(k) => self.key_event(k),
            Input::Mouse(m) => self.mouse(m),
        }
    }

    /// A key without modifiers (what the tests press).
    pub fn key(&mut self, k: KeyCode) {
        self.key_event(KeyEvent::new(k, KeyModifiers::NONE));
    }

    fn paste(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        match self.modes.last_mut() {
            Some(Mode::Prompt(p)) => p.text.push_str(&text),
            Some(Mode::Editor(ed)) => match ed.input.as_mut() {
                Some(v) => v.push_str(&text),
                None => {
                    ed.query.push_str(&text);
                    ed.sel = 0;
                }
            },
            _ => {}
        }
    }

    fn key_event(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            // Asked already: a second ctrl-c is the answer.
            if let Some(Mode::Confirm { yes, .. }) = self.modes.last()
                && matches!(yes, Cmd::Quit)
            {
                self.quit = true;
                return;
            }
            self.modes.clear();
            self.ask_quit();
            return;
        }
        let Some(mode) = self.modes.pop() else {
            self.browse_key(k);
            return;
        };
        match mode {
            Mode::Help => {} // any key closes it
            Mode::Prompt(mut p) => match k.code {
                KeyCode::Enter => {
                    let cmd = p.then.clone().finish(&p.text, &self.cfg);
                    self.go(cmd);
                }
                KeyCode::Esc => self.msg = "not changed".into(),
                KeyCode::Backspace => {
                    p.text.pop();
                    self.modes.push(Mode::Prompt(p));
                }
                KeyCode::Char('u') if ctrl => {
                    p.text.clear();
                    self.modes.push(Mode::Prompt(p));
                }
                KeyCode::Char(c) if !ctrl => {
                    p.text.push(c);
                    self.modes.push(Mode::Prompt(p));
                }
                _ => self.modes.push(Mode::Prompt(p)),
            },
            // Any key that isn't a yes is a no; it does nothing else, so a question never lets a key reach the tab.
            Mode::Confirm { key, yes, .. } => match k.code {
                // Not Enter: it also opens a row's first action, so two presses would ask and answer at once.
                KeyCode::Char('y' | 'Y') => self.go(yes),
                KeyCode::Char(c) if c == key => self.go(yes),
                _ => self.msg = "not done".into(),
            },
            Mode::Menu {
                actions,
                mut sel,
                at,
            } => match k.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    sel = (sel + 1).min(actions.len().saturating_sub(1));
                    self.modes.push(Mode::Menu { actions, sel, at });
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    sel = sel.saturating_sub(1);
                    self.modes.push(Mode::Menu { actions, sel, at });
                }
                KeyCode::Enter => {
                    if let Some(a) = actions.get(sel) {
                        self.go(a.cmd.clone());
                    }
                }
                KeyCode::Char(c) => {
                    if let Some(a) = actions.iter().find(|a| a.key == c) {
                        self.go(a.cmd.clone());
                    }
                }
                _ => {}
            },
            Mode::Drag(mut d) => match k.code {
                KeyCode::Right | KeyCode::Tab | KeyCode::Down => {
                    d.sel = (d.sel + 1) % d.drops.len().max(1);
                    self.modes.push(Mode::Drag(d));
                }
                KeyCode::Left | KeyCode::BackTab | KeyCode::Up => {
                    d.sel = (d.sel + d.drops.len().max(1) - 1) % d.drops.len().max(1);
                    self.modes.push(Mode::Drag(d));
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.drop_on(&d, d.sel),
                KeyCode::Char(c @ '1'..='9') => {
                    self.drop_on(&d, c as usize - '1' as usize);
                }
                _ => self.msg = "not moved".into(),
            },
            Mode::Editor(ed) => {
                self.modes.push(Mode::Editor(ed));
                self.editor_key(k.code);
            }
        }
    }

    fn ask_quit(&mut self) {
        if self.job.is_some() {
            // Gone mid-update, the seats' windows it quit would stay closed.
            self.msg = "the desktop update is still running: wait for it to finish".into();
            return;
        }
        if self.dirty {
            self.modes.push(Mode::Confirm {
                ask: "unsaved changes: quit without writing them? q again or y quits, n stays (w writes them)"
                    .into(),
                key: 'q',
                yes: Cmd::Quit,
            });
        } else {
            self.quit = true;
        }
    }

    /// Move the focus through the card's fields: tab and shift+tab, wrapping through the list.
    fn walk_fields(&mut self, back: bool) {
        let n = self.fields().len();
        if n == 0 {
            self.msg = "nothing to change here".into();
            return;
        }
        self.focus = match (self.focus, back) {
            (None, false) => Some(0),
            (None, true) => Some(n - 1),
            (Some(i), false) => (i + 1 < n).then_some(i + 1),
            (Some(i), true) => i.checked_sub(1),
        };
    }

    fn browse_key(&mut self, k: KeyEvent) {
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        // A field in focus takes the keys that change it; the rest go on to the tab.
        if let Some(i) = self.focus {
            match k.code {
                KeyCode::Esc => {
                    self.focus = None;
                    return;
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    self.go(Cmd::Field(i));
                    return;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let n = self.fields().len();
                    self.focus = Some((i + 1).min(n.saturating_sub(1)));
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.focus = Some(i.saturating_sub(1));
                    return;
                }
                _ => {}
            }
        }
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => self.ask_quit(),
            KeyCode::Tab => self.walk_fields(false),
            KeyCode::BackTab => self.walk_fields(true),
            KeyCode::Right => self.goto_tab((self.tab + 1) % TABS.len()),
            KeyCode::Left => self.goto_tab((self.tab + TABS.len() - 1) % TABS.len()),
            KeyCode::Char(c @ '1'..='9') => {
                self.goto_tab((c as usize - '1' as usize).min(TABS.len() - 1))
            }
            KeyCode::Char('0') => self.goto_tab(TABS.len() - 1),
            KeyCode::Down if shift => self.scroll_card(3),
            KeyCode::Up if shift => self.scroll_card(-3),
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1),
            KeyCode::PageDown => self.move_sel(10),
            KeyCode::PageUp => self.move_sel(-10),
            KeyCode::Home => self.move_sel(-100_000),
            KeyCode::End => self.move_sel(100_000),
            KeyCode::Char('w') => self.go(Cmd::Write),
            KeyCode::Char('?') => self.modes.push(Mode::Help),
            KeyCode::Enter => {
                if let Some(a) = self.actions().into_iter().find(|a| !a.hidden) {
                    self.go(a.cmd);
                }
            }
            KeyCode::Char('m') => self.start_drag(None),
            KeyCode::Char('.') | KeyCode::Menu => self.open_menu(None),
            KeyCode::Char(c) => {
                if let Some(a) = self.actions().into_iter().find(|a| a.key == c) {
                    self.go(a.cmd);
                }
            }
            _ => {}
        }
    }

    pub(super) fn open_menu(&mut self, at: Option<(u16, u16)>) {
        let actions: Vec<Action> = self.actions().into_iter().filter(|a| !a.hidden).collect();
        if actions.is_empty() {
            self.msg = "nothing to do here".into();
            return;
        }
        let at = at.unwrap_or_else(|| self.row_anchor());
        self.modes.push(Mode::Menu {
            actions,
            sel: 0,
            at,
        });
    }

    /// Start carrying the selected item (or the given one): the drop bar shows where it can go.
    pub(super) fn start_drag(&mut self, pointer: Option<(u16, u16)>) {
        let Some(id) = self.selected() else {
            return;
        };
        let drops = self.pane().drops(&self.ctx(), &id);
        if drops.is_empty() {
            self.msg = "this can't be moved anywhere".into();
            return;
        }
        let label = self
            .items()
            .iter()
            .find(|i| i.id == id)
            .map(|i| super::widgets::plain(&i.line).trim().to_string())
            .unwrap_or_default();
        self.msg = "drop it on a target below (esc cancels)".into();
        self.modes.push(Mode::Drag(Drag {
            payload: Payload { id, label },
            drops,
            sel: 0,
            pointer,
        }));
    }

    fn drop_on(&mut self, d: &Drag, i: usize) {
        match d.drops.get(i) {
            Some(target) => self.go(target.cmd.clone()),
            None => self.msg = "not moved".into(),
        }
    }

    fn mouse(&mut self, m: MouseEvent) {
        let at = (m.column, m.row);
        self.hover = Some(at);
        let region = self.hits.at(m.column, m.row).cloned();
        match m.kind {
            MouseEventKind::Moved => {}
            MouseEventKind::Down(MouseButton::Left) => {
                self.press = Some(Press {
                    at,
                    region: region.clone(),
                });
                self.click(region, at);
            }
            MouseEventKind::Drag(MouseButton::Left) => self.drag_move(at),
            MouseEventKind::Up(MouseButton::Left) => {
                let press = self.press.take();
                let dragged = self
                    .modes
                    .pop_if(|m| matches!(m, Mode::Drag(d) if d.pointer.is_some()));
                if let Some(Mode::Drag(d)) = dragged {
                    match region {
                        Some(Region::Drop(i)) => self.drop_on(&d, i),
                        _ => self.msg = "not moved".into(),
                    }
                }
                let _ = press;
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some(Region::Row(id)) = region
                    && self.modes.is_empty()
                {
                    self.select(&id);
                    self.open_menu(Some(at));
                }
            }
            MouseEventKind::ScrollDown => self.wheel(region, 1),
            MouseEventKind::ScrollUp => self.wheel(region, -1),
            _ => {}
        }
    }

    fn wheel(&mut self, region: Option<Region>, by: i32) {
        match self.modes.last_mut() {
            Some(Mode::Menu { actions, sel, .. }) => {
                *sel = (*sel as i32 + by).clamp(0, actions.len() as i32 - 1) as usize;
            }
            Some(Mode::Editor(ed)) => {
                ed.sel = (ed.sel as i32 + by).max(0) as usize;
            }
            Some(_) => {}
            None => match region {
                Some(Region::Card) => self.scroll_card(by * 3),
                _ => self.move_sel(by),
            },
        }
    }

    fn drag_move(&mut self, at: (u16, u16)) {
        match self.modes.last_mut() {
            Some(Mode::Drag(d)) => {
                if d.pointer.is_some() {
                    d.pointer = Some(at);
                }
                return;
            }
            Some(_) => return,
            None => {}
        }
        let Some(press) = self.press.clone() else {
            return;
        };
        match press.region {
            Some(Region::Divider) => {
                let w = self.screen.width.max(1);
                self.split = ((at.0 as u32 * 100 / w as u32) as u16).clamp(20, 75);
            }
            Some(Region::Row(_)) if at != press.at => {
                // A press that became a drag was no click.
                self.last_click = None;
                self.start_drag(Some(at));
            }
            _ => {}
        }
    }

    /// A left click: what is under it decides.
    fn click(&mut self, region: Option<Region>, at: (u16, u16)) {
        // A popup answers clicks on itself; a click elsewhere closes it.
        if let Some(mode) = self.modes.pop() {
            match (mode, region) {
                (Mode::Confirm { yes, .. }, Some(Region::Yes)) => self.go(yes),
                (Mode::Confirm { .. }, _) => self.msg = "not done".into(),
                (Mode::Prompt(p), Some(Region::Ok)) => {
                    let cmd = p.then.clone().finish(&p.text, &self.cfg);
                    self.go(cmd);
                }
                (Mode::Prompt(_), Some(Region::Cancel)) => self.msg = "not changed".into(),
                (m @ Mode::Prompt(_), _) => self.modes.push(m),
                (Mode::Menu { actions, .. }, Some(Region::Menu(i))) => {
                    if let Some(a) = actions.get(i) {
                        self.go(a.cmd.clone());
                    }
                }
                (Mode::Menu { .. }, _) => {}
                (Mode::Drag(d), Some(Region::Drop(i))) => self.drop_on(&d, i),
                (Mode::Drag(_), _) => self.msg = "not moved".into(),
                (Mode::Editor(mut ed), Some(Region::EditorRow(i))) => {
                    let again = self.double(&ItemId::Setting(10_000 + i));
                    ed.sel = i;
                    self.modes.push(Mode::Editor(ed));
                    if again {
                        self.editor_key(KeyCode::Enter);
                    }
                }
                (m @ Mode::Editor(_), Some(Region::Tab(_) | Region::Key(_))) => {
                    // Leave the editor first: esc.
                    self.modes.push(m);
                    self.msg = "esc closes the editor".into();
                }
                (m @ Mode::Editor(_), _) => self.modes.push(m),
                (Mode::Help, _) => {}
            }
            return;
        }
        match region {
            Some(Region::Tab(i)) => self.goto_tab(i),
            Some(Region::Row(id)) => {
                // A row takes the focus back from the card's fields.
                self.focus = None;
                let again = self.double(&id);
                self.select(&id);
                if again {
                    self.key(KeyCode::Enter);
                }
            }
            Some(Region::Action(i)) => {
                if let Some(a) = self.frame_actions.get(i).cloned() {
                    self.go(a.cmd);
                }
            }
            Some(Region::Field(i)) => {
                self.focus = Some(i);
                self.go(Cmd::Field(i));
            }
            Some(Region::FieldButton(i, j)) => {
                self.focus = Some(i);
                let button = match self.fields().into_iter().nth(i).map(|f| f.control) {
                    Some(super::model::Control::Buttons(b)) => {
                        b.into_iter().filter(|a| !a.hidden).nth(j)
                    }
                    _ => None,
                };
                if let Some(a) = button {
                    self.go(a.cmd);
                }
            }
            Some(Region::Key(c)) => match c {
                'w' => self.go(Cmd::Write),
                'q' => self.ask_quit(),
                '?' => self.modes.push(Mode::Help),
                '.' => self.open_menu(Some(at)),
                'm' => self.start_drag(None),
                _ => {}
            },
            _ => {}
        }
    }

    /// Whether this click on `id` follows one on it a moment ago.
    fn double(&mut self, id: &ItemId) -> bool {
        let now = Instant::now();
        let again = self
            .last_click
            .as_ref()
            .is_some_and(|(t, last)| last == id && now.duration_since(*t) < DOUBLE);
        self.last_click = if again { None } else { Some((now, id.clone())) };
        again
    }
}
