//! What the screen is made of: tabs, the items in them (by stable id), what can be done to an item, and what can
//! be dragged where.

use super::snapshot::Snapshot;
use crate::config::Config;
use crate::intent::Intent;
use ratatui::style::Color;
use ratatui::text::Line;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Seats,
    Running,
    Team,
    Tasks,
    Requests,
    Vault,
    Projects,
    Presets,
    Groups,
    Agents,
    General,
}

pub const TABS: [Tab; 11] = [
    Tab::Seats,
    Tab::Running,
    Tab::Team,
    Tab::Tasks,
    Tab::Requests,
    Tab::Vault,
    Tab::Projects,
    Tab::Presets,
    Tab::Groups,
    Tab::Agents,
    Tab::General,
];

/// An item by what it is, not where it is in a list: it survives a refresh and is what a drag carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemId {
    Seat(String),
    Task(String),
    Request(String),
    Vault(String),
    Folder(PathBuf),
    Preset(String),
    Group(String),
    Agent(crate::config::Agent),
    /// A row of the General tab.
    Setting(usize),
    /// The team as a whole, a role of it, a seat in a role, a suggestion of its flow (Team tab).
    Team,
    Role(String),
    Member {
        role: String,
        seat: String,
    },
    Suggestion(usize),
    /// The desktop app itself: its version, a waiting update, windows without a seat (Running tab).
    App,
}

#[derive(Clone)]
pub struct Item {
    pub id: ItemId,
    pub line: Line<'static>,
}

/// Something done to an item: a key, a label (for the action bar, menus and help) and what it does.
#[derive(Debug, Clone)]
pub struct Action {
    pub key: char,
    pub label: String,
    pub cmd: Cmd,
    /// Answers a key without showing in the bar or menus (a refusal that says why).
    pub hidden: bool,
}

impl Action {
    pub fn new(key: char, label: impl Into<String>, cmd: Cmd) -> Self {
        Self {
            key,
            label: label.into(),
            cmd,
            hidden: false,
        }
    }

    /// A key that only says why it does nothing here.
    pub fn refuse(key: char, why: impl Into<String>) -> Self {
        Self {
            key,
            label: String::new(),
            cmd: Cmd::Say(why.into()),
            hidden: true,
        }
    }
}

/// What starts or stops a process from the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Desktop,
    Quit,
    Restart,
    Term(PathBuf),
    /// Quit the desktop windows that run without a seat (the seat is ignored).
    QuitWithoutSeat,
}

/// What an action, a drop or a finished prompt does. The App carries it out.
#[derive(Debug, Clone)]
pub enum Cmd {
    /// A change: staged (config) or done now (board, keychain).
    Do(Intent),
    /// Ask first; `key` pressed again also says yes.
    Confirm {
        ask: String,
        key: char,
        yes: Box<Cmd>,
    },
    /// Type a line, then go on.
    Ask(super::input::Prompt),
    Run {
        seat: String,
        act: Act,
    },
    Usage(String),
    Sentinel,
    EditPreset(String),
    Select(ItemId),
    Say(String),
    /// Offer a choice of actions, as a menu.
    Choose(Vec<Action>),
    Seq(Vec<Cmd>),
    /// Write the config.
    Write,
    /// Quit, whatever is unsaved.
    Quit,
}

/// What is being dragged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub id: ItemId,
    pub label: String,
}

/// Where a drag can be dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Seat(String),
    Role(String),
    Everyone,
    Any,
    Group(String),
    Sandbox(Option<crate::sandbox::Level>),
    Cancel,
    Reopen,
    Approve,
    Deny,
    Unlink,
}

/// A drop target with what dropping there does.
#[derive(Debug, Clone)]
pub struct Drop {
    pub target: Target,
    pub label: String,
    pub cmd: Cmd,
}

/// What a tab sees: the config, the snapshot, and how the screen was started.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub snap: &'a Snapshot,
    pub usage: &'a HashMap<String, std::result::Result<crate::usage::Usage, String>>,
    pub exe: &'a Path,
    /// Unsaved changes (approving writes the config, so it waits for them).
    pub dirty: bool,
    /// Started from inside an agent session: the vault and sandboxes are for a person.
    pub from_session: bool,
    /// Drawn for real (macOS-only text is shown as such).
    pub live: bool,
}

/// One tab: its items, the card of the selected one, what can be done, and what it can drag.
pub trait Pane {
    fn title(&self) -> &'static str;
    fn items(&self, c: &Ctx) -> Vec<Item>;
    /// The card when the tab has no items.
    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        Vec::new()
    }
    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>>;
    fn card_title(&self, _c: &Ctx, _id: &ItemId) -> (String, Color) {
        (" details ".into(), super::widgets::ACCENT)
    }
    /// What can be done to the item (or, with None, in the tab whatever is selected). The first is the default
    /// (enter, double-click).
    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action>;
    /// What dragging the item carries, and where it can go.
    fn drops(&self, _c: &Ctx, _id: &ItemId) -> Vec<Drop> {
        Vec::new()
    }
    /// Whether the tab shows what runs (the process list costs a little to read).
    fn needs_processes(&self) -> bool {
        false
    }
    /// A number shown next to the tab's title (what waits there).
    fn badge(&self, _c: &Ctx) -> Option<usize> {
        None
    }
}
