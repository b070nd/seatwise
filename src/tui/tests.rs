use super::*;
use crate::config::{Apply, Enforcement};
use model::Section;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

fn app(text: &str) -> (tempfile::TempDir, App) {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("config.toml");
    std::fs::write(&p, text).unwrap();
    let mut a = app_at(&p).unwrap();
    a.from_session = false;
    a.recorded = Some(Vec::new());
    (t, a)
}

const CFG: &str = "# mine\n[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n\n[[group]]\nname = \"g\"\npaths = [\"~/code\"]\npreset = \"build\"\n";

const TEAM: &str = "[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n[[seat]]\nname = \"p\"\nconfig_dir = \"~/.cp\"\n\
    [[folder]]\npath = \"~/code/app\"\nowner = \"w\"\n\
    [role.dev]\nseats = [\"w\"]\n\
    [vault.TOKEN]\ngrant = [\"dev\"]\n";

fn goto(a: &mut App, tab: Tab) {
    while a.current() != tab {
        a.key(KeyCode::Right);
    }
}

fn typed(a: &mut App, text: &str) {
    for c in text.chars() {
        a.key(KeyCode::Char(c));
    }
    a.key(KeyCode::Enter);
}

/// Pick the value labelled `label` from the list a choice opened.
fn pick(a: &mut App, label: &str) {
    let key = match a.modes.last() {
        Some(Mode::Menu { actions, .. }) => {
            actions
                .iter()
                .find(|x| x.label.trim_start_matches(['●', ' ']) == label)
                .unwrap_or_else(|| {
                    panic!(
                        "no value '{label}': {:?}",
                        actions.iter().map(|x| &x.label).collect::<Vec<_>>()
                    )
                })
                .key
        }
        _ => panic!("no list of values open"),
    };
    a.key(KeyCode::Char(key));
}

fn term() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(140, 40)).unwrap()
}

fn draw(a: &mut App, t: &mut Terminal<TestBackend>) {
    t.draw(|f| a.draw(f)).unwrap();
}

fn mouse(a: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
    a.handle(Input::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }));
}

fn at(a: &App, r: &Region) -> (u16, u16) {
    let rect = a
        .hits
        .find(r)
        .unwrap_or_else(|| panic!("{r:?} isn't on the screen"));
    (rect.x + rect.width / 2, rect.y)
}

fn click(a: &mut App, r: &Region) {
    let p = at(a, r);
    mouse(a, MouseEventKind::Down(MouseButton::Left), p);
    mouse(a, MouseEventKind::Up(MouseButton::Left), p);
}

/// Drag the row onto the drop target labelled `label`, with the mouse.
fn drag(a: &mut App, t: &mut Terminal<TestBackend>, row: ItemId, label: &str) {
    draw(a, t);
    let from = at(a, &Region::Row(row));
    mouse(a, MouseEventKind::Down(MouseButton::Left), from);
    mouse(
        a,
        MouseEventKind::Drag(MouseButton::Left),
        (from.0 + 3, from.1),
    );
    let d = a.dragging().expect("dragging").clone();
    let i = d
        .drops
        .iter()
        .position(|x| x.label == label)
        .unwrap_or_else(|| {
            panic!(
                "no target '{label}': {:?}",
                d.drops.iter().map(|x| &x.label).collect::<Vec<_>>()
            )
        });
    draw(a, t);
    let to = at(a, &Region::Drop(i));
    mouse(a, MouseEventKind::Drag(MouseButton::Left), to);
    draw(a, t);
    mouse(a, MouseEventKind::Up(MouseButton::Left), to);
    assert!(a.dragging().is_none(), "dropped");
}

#[test]
fn the_vault_tab_adds_entries_sets_values_and_grants_them() {
    let (t, mut a) = app(CFG);
    goto(&mut a, Tab::Vault);
    assert!(a.detail().contains("vault is empty"));
    a.key(KeyCode::Char('n'));
    typed(&mut a, "REGION placeholder");
    assert!(a.cfg.vault.contains_key("REGION"), "{}", a.msg);
    assert_eq!(a.cfg.vault["REGION"].kind, crate::vault::Kind::Placeholder);
    a.key(KeyCode::Char('s'));
    typed(&mut a, "eu");
    a.key(KeyCode::Char('g'));
    typed(&mut a, "w");
    a.key(KeyCode::Char('o'));
    typed(&mut a, "w");
    assert!(
        a.prompt().is_some_and(|p| !p.masked),
        "a placeholder shows as typed"
    );
    typed(&mut a, "us");
    let e = &a.cfg.vault["REGION"];
    assert_eq!(e.value.as_deref(), Some("eu"));
    assert_eq!(e.values["w"], "us");
    assert_eq!(e.grant, ["w"]);
    assert!(a.detail().contains("own: us"), "{}", a.detail());
    // A secret is typed as dots, and its value never goes into the config.
    a.key(KeyCode::Char('n'));
    typed(&mut a, "TOKEN secret");
    a.key(KeyCode::Char('s'));
    assert!(a.prompt().is_some_and(|p| p.masked));
    a.handle(Input::Paste("hunter2".into()));
    assert_eq!(a.prompt().unwrap().text, "hunter2", "pasted");
    a.key(KeyCode::Enter);
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        ["set the shared value of TOKEN"],
        "acts now, never staged"
    );
    a.key(KeyCode::Char('w'));
    let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
    assert!(
        text.starts_with("# mine") && text.contains("[vault.REGION]") && !text.contains("hunter2"),
        "{text}"
    );
}

#[test]
fn toggles_cycle_and_write_keeping_comments() {
    let (t, mut a) = app(CFG);
    a.key(KeyCode::Char(' ')); // seat w off
    assert!(!a.cfg.seats[0].enabled);
    a.key(KeyCode::Char('e'));
    pick(&mut a, "off");
    assert_eq!(a.cfg.seats[0].enforcement, Some(Enforcement::Off));
    goto(&mut a, Tab::Agents);
    a.key(KeyCode::Down);
    a.key(KeyCode::Char(' ')); // codex off
    assert!(!a.cfg.agents.codex);
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Preset("explore".into()));
    a.key(KeyCode::Char(' '));
    assert!(!crate::preset::get(&a.cfg, "explore").unwrap().enabled);
    assert_eq!(
        crate::preset::get(&a.cfg, "explore").unwrap().profiles,
        ["light"],
        "a disabled built-in keeps its content"
    );
    goto(&mut a, Tab::Groups);
    a.key(KeyCode::Char('p'));
    pick(&mut a, "review");
    a.key(KeyCode::Char('a'));
    pick(&mut a, "session");
    a.key(KeyCode::Char('s'));
    pick(&mut a, "user,local");
    let g = &a.cfg.groups[0];
    assert_eq!(g.preset, "review");
    assert_eq!(g.apply, Some(Apply::Session));
    assert_eq!(
        g.sources.as_deref(),
        Some(&["user".to_string(), "local".to_string()][..])
    );
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Setting(0));
    a.key(KeyCode::Char(' '));
    a.key(KeyCode::Down);
    a.key(KeyCode::Enter);
    pick(&mut a, "7d");
    assert!(a.cfg.sentinel.enabled);
    assert_eq!(a.cfg.sentinel.interval, "7d");
    a.key(KeyCode::Char('q'));
    assert!(!a.quit && a.question().is_some(), "asks first");
    a.key(KeyCode::Char('w')); // not an answer: the question goes, and w does nothing else
    assert!(a.question().is_none() && a.dirty);
    a.key(KeyCode::Char('w'));
    a.key(KeyCode::Char('q'));
    assert!(a.quit);
    let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
    assert!(text.starts_with("# mine"), "{text}");
    assert!(
        text.contains("[preset.explore]") && !text.contains("\n[preset]\n"),
        "{text}"
    );
    let back = Config::load_from(&t.path().join("config.toml")).unwrap();
    assert_eq!(back.groups[0].preset, "review");
    assert!(!back.seats[0].enabled);
}

#[test]
fn writing_keeps_what_was_changed_elsewhere_meanwhile() {
    let (t, mut a) = app(CFG);
    a.key(KeyCode::Char(' ')); // seat w off, staged
    let p = t.path().join("config.toml");
    let theirs = std::fs::read_to_string(&p).unwrap()
        + "\n[[seat]]\nname = \"new\"\nconfig_dir = \"~/.cn\"\n";
    std::fs::write(&p, theirs).unwrap();
    a.key(KeyCode::Char('w'));
    assert!(!a.dirty, "{}", a.msg);
    let back = Config::load_from(&p).unwrap();
    assert!(!back.seats[0].enabled, "the staged change is written");
    assert!(back.seat("new").is_some(), "the other change stays");
    assert!(a.cfg.seat("new").is_some(), "and shows");
}

#[test]
fn the_editor_only_takes_valid_settings() {
    let (t, mut a) = app(CFG);
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Preset("explore".into()));
    a.key(KeyCode::Down); // build
    a.key(KeyCode::Char('e'));
    for c in "effortlevel".chars() {
        a.key(KeyCode::Char(c));
    }
    let o = a.editor_options();
    assert_eq!(o[0].entry.name, "effortLevel");
    a.key(KeyCode::Enter); // → low
    a.key(KeyCode::Enter); // → medium
    assert_eq!(a.editor().unwrap().draft.settings["effortLevel"], "medium");
    // A typed value Claude Code wouldn't take is refused.
    for _ in 0.."effortlevel".len() {
        a.key(KeyCode::Backspace);
    }
    for c in "max_thinking".chars() {
        a.key(KeyCode::Char(c));
    }
    a.key(KeyCode::Enter);
    for c in "lots".chars() {
        a.key(KeyCode::Char(c));
    }
    a.key(KeyCode::Enter);
    assert!(
        a.editor().unwrap().note.contains("not set"),
        "{}",
        a.editor().unwrap().note
    );
    a.key(KeyCode::Esc);
    assert!(a.editor().is_none());
    a.key(KeyCode::Char('w'));
    let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
    assert!(
        text.contains("[preset.build.settings]") && text.contains("effortLevel = \"medium\""),
        "{text}"
    );
}

#[test]
fn the_running_tab_does_not_call_an_unread_process_list_empty() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    a.snap.unlisted = Some("reading the process list failed".into());
    a.snap.generation += 1;
    assert!(a.rows()[0].contains("desktop ?"), "{:?}", a.rows());
    assert!(a.rows()[0].contains("? CLI"), "{:?}", a.rows());
    let detail = a.detail();
    assert!(
        detail.contains("unknown: reading the process list"),
        "{detail}"
    );
    assert!(
        !detail.contains("not running") && !detail.contains("none running"),
        "{detail}"
    );
    a.key(KeyCode::Char('x'));
    assert!(a.msg.contains("unknown"), "{}", a.msg);
}

fn running_window(a: &mut App) {
    a.snap.desktops = vec![desktop::Instance {
        pid: 42,
        started: "now".into(),
        app: desktop::DEFAULT_APP.into(),
        data_dir: Some(paths::home().join("Library/Application Support/Claude-w")),
        seat: Some("w".into()),
        config_dir: Some(paths::home().join(".cw").display().to_string()),
        browser: None,
    }];
    a.snap.generation += 1;
}

#[test]
fn the_running_tab_starts_and_asks_before_it_quits() {
    let (_t, mut a) = app(&format!(
        "{CFG}\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.cx\"\n"
    ));
    goto(&mut a, Tab::Seats);
    assert_eq!(a.rows().len(), 2, "{:?}", a.rows());
    assert!(a.rows()[0].contains("desktop off"), "{:?}", a.rows());
    assert!(a.rows()[1].contains("no desktop"), "{:?}", a.rows());
    assert!(
        a.detail().contains("d starts it on the seat"),
        "{}",
        a.detail()
    );
    a.key(KeyCode::Char('d'));
    a.key(KeyCode::Char('t'));
    a.key(KeyCode::Char('x')); // nothing runs: nothing to quit
    assert!(a.msg.contains("isn't running"), "{}", a.msg);
    a.key(KeyCode::Char('R')); // nothing runs: a restart is a start
    // A running window: x and R ask first; another key cancels.
    running_window(&mut a);
    assert!(a.rows()[0].contains("desktop on"), "{:?}", a.rows());
    a.key(KeyCode::Char('x'));
    assert!(
        a.msg.contains("pid 42") && a.msg.contains("x again"),
        "{}",
        a.msg
    );
    a.key(KeyCode::Down); // cancels, and nothing else
    assert!(a.question().is_none());
    assert_eq!(a.selected(), Some(ItemId::Seat("w".into())));
    a.key(KeyCode::Char('R'));
    a.key(KeyCode::Char('R'));
    a.key(KeyCode::Down);
    a.key(KeyCode::Char('d')); // the Codex seat
    assert!(a.msg.contains("Codex"), "{}", a.msg);
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        [
            "start seat 'w' desktop".to_string(),
            "open a terminal on seat 'w' in ~".to_string(),
            "start seat 'w' desktop".into(),
            "restart seat 'w' desktop".into(),
        ]
    );
}

#[test]
fn the_running_tab_shows_the_desktop_apps_updates_and_windows_without_a_seat() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    // Nothing read about the app, nothing without a seat: no row for it.
    assert_eq!(a.rows().len(), 1, "{:?}", a.rows());
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: Some("2.0".into()),
        unknown: None,
        last_install: Some("2026-12-04 07:46:02".into()),
    });
    a.snap.generation += 1;
    assert!(a.rows()[1].contains("update 2.0 waits"), "{:?}", a.rows());
    a.go(Cmd::Select(ItemId::App));
    let d = a.detail();
    assert!(d.contains("version 1.0; 2.0 is downloaded"), "{d}");
    assert!(
        d.contains("last update installed 2026-12-04 07:46:02"),
        "{d}"
    );
    a.key(KeyCode::Char('x')); // nothing without a seat: nothing to quit
    assert!(
        a.msg.contains("no desktop window runs without a seat"),
        "{}",
        a.msg
    );
    // The updater relaunched the app without a seat.
    a.snap.desktops = vec![desktop::Instance {
        pid: 77,
        started: "Fri Dec  4 07:46:46 2026".into(),
        app: desktop::DEFAULT_APP.into(),
        data_dir: None,
        seat: None,
        config_dir: None,
        browser: None,
    }];
    a.snap.generation += 1;
    assert!(a.rows()[1].contains("1 without a seat"), "{:?}", a.rows());
    let d = a.detail();
    assert!(
        d.contains("relaunched by the updater after the update"),
        "{d}"
    );
    a.key(KeyCode::Char('x'));
    assert!(a.msg.contains("x again"), "{}", a.msg);
    a.key(KeyCode::Char('x'));
    assert_eq!(
        a.recorded.as_deref().unwrap().last().map(String::as_str),
        Some("quit the desktop windows without a seat")
    );
}

#[test]
fn a_waiting_update_with_several_windows_up_reads_as_one_sentence() {
    let (_t, mut a) = app(&format!(
        "{CFG}\n[[seat]]\nname = \"v\"\nconfig_dir = \"~/.cv\"\n"
    ));
    goto(&mut a, Tab::Seats);
    a.snap.desktops = ["w", "v"]
        .map(|seat| desktop::Instance {
            pid: 42,
            started: "now".into(),
            app: desktop::DEFAULT_APP.into(),
            data_dir: Some(
                paths::home().join(format!("Library/Application Support/Claude-{seat}")),
            ),
            seat: Some(seat.into()),
            config_dir: None,
            browser: None,
        })
        .into();
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: Some("2.0".into()),
        unknown: None,
        last_install: None,
    });
    a.snap.generation += 1;
    a.go(Cmd::Select(ItemId::App));
    let d = a.detail();
    assert!(d.contains("not a panel inside the app"), "{d}");
}

#[test]
fn the_mouse_clicks_tabs_rows_actions_and_buttons() {
    let (_t, mut a) = app(TEAM);
    let mut t = term();
    draw(&mut a, &mut t);
    // A tab.
    click(&mut a, &Region::Tab(4));
    assert_eq!(a.current(), Tab::Vault);
    click(&mut a, &Region::Tab(0));
    assert_eq!(a.current(), Tab::Seats);
    // A row, then an action of the bar.
    draw(&mut a, &mut t);
    click(&mut a, &Region::Row(ItemId::Seat("p".into())));
    assert_eq!(a.selected(), Some(ItemId::Seat("p".into())));
    draw(&mut a, &mut t);
    let usage = a
        .frame_actions
        .iter()
        .position(|x| x.label == "usage")
        .unwrap();
    click(&mut a, &Region::Action(usage));
    assert!(a.msg.contains("usage of p"), "{}", a.msg);
    // A field's switch, flipped where it is.
    let f = field(&a, "enabled");
    click(&mut a, &Region::Field(f));
    assert!(!a.cfg.seat("p").unwrap().enabled, "{}", a.msg);
    // A double-click is the first action: the seat's desktop app starts.
    draw(&mut a, &mut t);
    click(&mut a, &Region::Row(ItemId::Seat("p".into())));
    click(&mut a, &Region::Row(ItemId::Seat("p".into())));
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        ["start seat 'p' desktop".to_string()]
    );
    // The wheel moves in the list.
    let row = at(&a, &Region::Row(ItemId::Seat("w".into())));
    mouse(&mut a, MouseEventKind::ScrollDown, row);
    assert_eq!(a.selected(), Some(ItemId::Seat("p".into())));
    mouse(&mut a, MouseEventKind::ScrollUp, row);
    assert_eq!(a.selected(), Some(ItemId::Seat("w".into())));
    // A right-click opens the menu; a click on an entry does it.
    mouse(&mut a, MouseEventKind::Down(MouseButton::Right), row);
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(screen.contains("enforcement"), "the menu is drawn");
    let entry = match a.modes.last() {
        Some(Mode::Menu { actions, .. }) => actions
            .iter()
            .position(|x| x.label.starts_with("enforcement"))
            .unwrap(),
        _ => panic!("a menu"),
    };
    click(&mut a, &Region::Menu(entry)); // the values of enforcement
    draw(&mut a, &mut t);
    click(&mut a, &Region::Menu(1)); // off
    assert_eq!(a.cfg.seat("w").unwrap().enforcement, Some(Enforcement::Off));
    // The bar's global keys: quit asks, and its question is answered with a click.
    draw(&mut a, &mut t);
    click(&mut a, &Region::Key('q'));
    assert!(a.question().is_some());
    draw(&mut a, &mut t);
    click(&mut a, &Region::No);
    assert!(!a.quit && a.question().is_none());
    click(&mut a, &Region::Key('q'));
    draw(&mut a, &mut t);
    click(&mut a, &Region::Yes);
    assert!(a.quit);
}

#[test]
fn a_question_asked_by_a_key_is_answered_by_a_click() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    running_window(&mut a);
    a.key(KeyCode::Char('x'));
    let mut t = term();
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(screen.contains("confirm"), "a popup");
    click(&mut a, &Region::Yes);
    assert_eq!(a.recorded.as_deref().unwrap(), ["quit seat 'w' desktop"]);
}

#[test]
fn dragging_grants_links_and_fills_roles() {
    let (_t, mut a) = app(TEAM);
    let mut t = term();
    // A vault entry onto a seat grants it; onto it again takes it back.
    goto(&mut a, Tab::Vault);
    drag(&mut a, &mut t, ItemId::Vault("TOKEN".into()), "+ p");
    assert_eq!(a.cfg.vault["TOKEN"].grant, ["dev", "p"], "{}", a.msg);
    drag(&mut a, &mut t, ItemId::Vault("TOKEN".into()), "− role dev");
    assert_eq!(a.cfg.vault["TOKEN"].grant, ["p"]);
    // A project onto a seat gives it the folder.
    goto(&mut a, Tab::Projects);
    let folder = paths::home().join("code/app");
    drag(&mut a, &mut t, ItemId::Folder(folder.clone()), "p");
    assert_eq!(a.cfg.folders_of("p"), vec![folder.clone()], "{}", a.msg);
    assert!(a.cfg.folders_of("w").is_empty());
    // A seat onto a role puts it in; its sandbox too.
    goto(&mut a, Tab::Seats);
    drag(&mut a, &mut t, ItemId::Seat("p".into()), "+ dev");
    assert_eq!(a.cfg.roles["dev"].seats, ["w", "p"]);
    drag(&mut a, &mut t, ItemId::Seat("p".into()), "sandbox read");
    assert_eq!(
        a.cfg.seat("p").unwrap().sandbox,
        Some(crate::sandbox::Level::Read)
    );
    // Dropped on nothing: nothing changes.
    draw(&mut a, &mut t);
    let from = at(&a, &Region::Row(ItemId::Seat("w".into())));
    mouse(&mut a, MouseEventKind::Down(MouseButton::Left), from);
    mouse(
        &mut a,
        MouseEventKind::Drag(MouseButton::Left),
        (from.0 + 5, from.1 + 1),
    );
    let before = a.file.clone().config().unwrap().roles;
    mouse(&mut a, MouseEventKind::Up(MouseButton::Left), (60, 20));
    assert!(a.dragging().is_none());
    assert_eq!(a.cfg.roles, before);
    assert_eq!(a.msg, "not moved");
    assert!(a.dirty);
}

#[test]
fn ctrl_c_twice_quits_with_unsaved_changes() {
    let (_t, mut a) = app(CFG);
    a.key(KeyCode::Char(' '));
    let ctrl_c = || {
        Input::Key(ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        ))
    };
    a.handle(ctrl_c());
    assert!(!a.quit && a.question().is_some());
    a.handle(ctrl_c());
    assert!(a.quit);
}

#[test]
fn the_keyboard_drags_too() {
    let (_t, mut a) = app(TEAM);
    goto(&mut a, Tab::Vault);
    a.key(KeyCode::Char('m'));
    let labels: Vec<String> = a
        .dragging()
        .unwrap()
        .drops
        .iter()
        .map(|d| d.label.clone())
        .collect();
    assert_eq!(labels, ["+ w", "+ p", "− role dev", "+ everyone"]);
    a.key(KeyCode::Right);
    a.key(KeyCode::Enter); // + p
    assert_eq!(a.cfg.vault["TOKEN"].grant, ["dev", "p"]);
    a.key(KeyCode::Char('m'));
    a.key(KeyCode::Char('4')); // + everyone, by number
    assert_eq!(a.cfg.vault["TOKEN"].grant, ["dev", "p", "*"]);
    a.key(KeyCode::Char('m'));
    a.key(KeyCode::Esc);
    assert!(a.dragging().is_none());
    assert_eq!(a.msg, "not moved");
}

fn task(id: &str, status: crate::board::Status) -> crate::board::Task {
    crate::board::Task {
        id: id.into(),
        from: "you".into(),
        to: "w".into(),
        title: format!("do {id}"),
        body: "the body".into(),
        project: None,
        then: vec!["dev".into()],
        parent: None,
        status,
        owner: None,
        held_by: Vec::new(),
        lost: None,
        result: None,
        remote: None,
        board: None,
        step_due: false,
        asked: false,
        told: None,
        at: 1,
        updated: 1,
    }
}

#[test]
fn tasks_and_requests_are_handed_over_and_decided_by_dragging() {
    use crate::board::{Decision, Request, Status};
    let (_t, mut a) = app(TEAM);
    a.snap.tasks = vec![task("t-1", Status::Open), task("t-2", Status::Cancelled)];
    a.snap.requests = vec![Request {
        id: "r-1".into(),
        seat: "p".into(),
        kind: crate::team::Ask::Grant,
        name: "TOKEN".into(),
        why: Some("needs it".into()),
        at: 1,
        status: Decision::Pending,
        reason: None,
        decided: None,
    }];
    a.snap.generation += 1;
    let mut t = term();
    goto(&mut a, Tab::Tasks);
    assert_eq!(a.rows().len(), 2);
    assert!(
        a.detail().contains("then") && a.detail().contains("the body"),
        "{}",
        a.detail()
    );
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(screen.contains("Tasks 1"), "the tab counts what waits");
    drag(&mut a, &mut t, ItemId::Task("t-1".into()), "role dev");
    drag(&mut a, &mut t, ItemId::Task("t-2".into()), "reopen");
    goto(&mut a, Tab::Requests);
    drag(&mut a, &mut t, ItemId::Request("r-1".into()), "deny");
    assert!(a.prompt().is_some(), "asks why");
    typed(&mut a, "not now");
    // Approving asks first, and waits for unsaved changes.
    a.key(KeyCode::Char('a'));
    assert!(a.question().is_some());
    a.key(KeyCode::Char('a'));
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        [
            "hand task t-1 to dev",
            "reopen task t-2",
            "deny request r-1",
            "approve request r-1"
        ]
    );
    goto(&mut a, Tab::Seats);
    a.key(KeyCode::Char(' '));
    goto(&mut a, Tab::Requests);
    a.key(KeyCode::Char('a'));
    assert!(
        a.question().is_none() && a.msg.contains("write (w)"),
        "{}",
        a.msg
    );
}

#[test]
fn enter_never_answers_a_question_so_two_presses_approve_nothing() {
    use crate::board::{Decision, Request};
    let (_t, mut a) = app(TEAM);
    a.snap.requests = vec![Request {
        id: "r-1".into(),
        seat: "p".into(),
        kind: crate::team::Ask::Grant,
        name: "TOKEN".into(),
        why: None,
        at: 1,
        status: Decision::Pending,
        reason: None,
        decided: None,
    }];
    a.snap.generation += 1;
    goto(&mut a, Tab::Requests);
    a.key(KeyCode::Enter);
    assert!(a.question().is_some(), "enter opens the question");
    a.key(KeyCode::Enter);
    assert!(a.question().is_none());
    assert_eq!(a.recorded.as_deref().unwrap(), [] as [&str; 0]);
    // Quitting with unsaved changes isn't answered by enter either.
    goto(&mut a, Tab::Seats);
    a.key(KeyCode::Char(' '));
    a.key(KeyCode::Char('q'));
    assert!(a.question().is_some());
    a.key(KeyCode::Enter);
    assert!(!a.quit);
}

#[test]
fn the_tab_in_use_is_always_on_screen() {
    let (_t, mut a) = app(TEAM);
    let mut t = Terminal::new(TestBackend::new(60, 20)).unwrap();
    for tab in TABS {
        goto(&mut a, tab);
        draw(&mut a, &mut t);
        let buf = t.backend().buffer();
        let row: String = (0..buf.area.width)
            .map(|x| buf[(x, 1)].symbol().to_string())
            .collect();
        let title = panes::pane(tab).title();
        assert!(row.contains(title), "{title} not in {row:?}");
        // and a click still finds it
        let i = TABS.iter().position(|x| *x == tab).unwrap();
        assert!(
            a.hits.find(&Region::Tab(i)).is_some(),
            "{title} not clickable"
        );
    }
}

#[test]
fn the_selection_follows_its_item_and_the_divider_resizes() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Vault);
    a.key(KeyCode::Char('n'));
    typed(&mut a, "BETA placeholder");
    assert_eq!(a.selected(), Some(ItemId::Vault("BETA".into())));
    a.key(KeyCode::Char('n'));
    typed(&mut a, "ALPHA placeholder");
    a.go(Cmd::Select(ItemId::Vault("BETA".into())));
    a.key(KeyCode::Char('n'));
    typed(&mut a, "AARDVARK placeholder");
    a.go(Cmd::Select(ItemId::Vault("BETA".into())));
    // An entry sorted before it moves it down the list; it stays picked.
    assert_eq!(a.rows().len(), 3);
    assert_eq!(a.selected(), Some(ItemId::Vault("BETA".into())));
    let mut t = term();
    draw(&mut a, &mut t);
    let d = a.hits.find(&Region::Divider).unwrap();
    mouse(
        &mut a,
        MouseEventKind::Down(MouseButton::Left),
        (d.x, d.y + 2),
    );
    mouse(
        &mut a,
        MouseEventKind::Drag(MouseButton::Left),
        (70, d.y + 2),
    );
    mouse(&mut a, MouseEventKind::Up(MouseButton::Left), (70, d.y + 2));
    assert_eq!(a.split, 50);
}

#[test]
fn the_team_tab_sets_up_switches_and_charts_the_team() {
    let (_t, mut a) = app(
        "[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\n[[seat]]\nname = \"p\"\nconfig_dir = \"~/.cp\"\n",
    );
    goto(&mut a, Tab::Team);
    assert!(a.detail().contains("No team yet"), "{}", a.detail());
    a.key(KeyCode::Char('i'));
    a.key(KeyCode::Char('h')); // chain of experts
    assert_eq!(
        a.cfg.roles.keys().collect::<Vec<_>>(),
        ["build", "plan", "review"],
        "{}",
        a.msg
    );
    assert!(a.dirty);
    let rows = a.rows();
    assert!(
        rows[0].contains("team") && rows.iter().any(|r| r.contains("· w")),
        "{rows:?}"
    );
    // A role off and on, the team off, a seat paused: one key each.
    a.go(Cmd::Select(ItemId::Role("build".into())));
    a.key(KeyCode::Char(' '));
    assert!(!a.cfg.roles["build"].enabled);
    a.go(Cmd::Select(ItemId::Role("build".into())));
    assert!(
        a.detail().contains("OFF") || a.detail().contains("off"),
        "{}",
        a.detail()
    );
    a.key(KeyCode::Char(' '));
    assert!(a.cfg.roles["build"].enabled);
    a.go(Cmd::Select(ItemId::Team));
    a.key(KeyCode::Char(' '));
    assert!(!a.cfg.team.enabled);
    a.key(KeyCode::Char(' '));
    assert!(a.cfg.team.enabled);
    a.go(Cmd::Select(ItemId::Member {
        role: "plan".into(),
        seat: "w".into(),
    }));
    a.key(KeyCode::Char(' '));
    assert_eq!(a.recorded.as_deref().unwrap(), ["pause seat 'w'"]);
    // Work on the board: the chain's odds on the cards, and a suggestion that applies.
    a.go(Cmd::Select(ItemId::Role("review".into())));
    a.key(KeyCode::Char(' ')); // review off
    let mut t1 = task("t-1", crate::board::Status::Done);
    t1.to = "plan".into();
    let mut t2 = task("t-2", crate::board::Status::Open);
    t2.to = "build".into();
    t2.parent = Some("t-1".into());
    let mut t3 = task("t-3", crate::board::Status::Open);
    t3.to = "review".into();
    a.snap.tasks = vec![t1, t2, t3];
    a.snap.generation += 1;
    a.go(Cmd::Select(ItemId::Role("plan".into())));
    assert!(
        a.detail().contains("build") && a.detail().contains("100%"),
        "{}",
        a.detail()
    );
    a.go(Cmd::Select(ItemId::Team));
    assert!(a.detail().contains("start → plan"), "{}", a.detail());
    let i = a
        .rows()
        .iter()
        .position(|r| r.contains("'review'") && r.contains("turn it on"))
        .expect("a suggestion");
    a.go(Cmd::Select(ItemId::Suggestion(
        i - a.rows().iter().position(|r| r.contains("★")).unwrap(),
    )));
    a.key(KeyCode::Char('a'));
    assert!(a.cfg.roles["review"].enabled, "{}", a.msg);
    a.go(Cmd::Select(ItemId::Team));
    let mut t = term();
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(
        !screen.contains("% end done"),
        "no odds before any work ends"
    );
}

#[test]
fn every_tab_draws() {
    let (_t, mut a) = app(TEAM);
    let mut t = term();
    for _ in TABS {
        draw(&mut a, &mut t);
        a.key(KeyCode::Right);
    }
    a.key(KeyCode::Char('?'));
    draw(&mut a, &mut t);
    assert!(
        format!("{:?}", t.backend().buffer()).contains("mouse"),
        "help drawn"
    );
    a.key(KeyCode::Esc);
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Preset("explore".into()));
    a.key(KeyCode::Char('e'));
    draw(&mut a, &mut t);
    assert!(format!("{:?}", t.backend().buffer()).contains("editing preset"));
    // The editor's rows answer the mouse too.
    click(&mut a, &Region::EditorRow(2));
    assert_eq!(a.editor().unwrap().sel, 2);
    // A tiny screen still draws.
    let mut small = Terminal::new(TestBackend::new(30, 8)).unwrap();
    a.key(KeyCode::Esc);
    for _ in TABS {
        small.draw(|f| a.draw(f)).unwrap();
        a.key(KeyCode::Right);
    }
}

#[test]
#[ignore = "prints the screens: cargo test -- --ignored --nocapture show_screens"]
fn show_screens() {
    let (_t, mut a) = app(TEAM);
    let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
    for _ in TABS {
        draw(&mut a, &mut t);
        let b = t.backend().buffer().clone();
        for y in 0..b.area.height {
            let line: String = (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect();
            println!("{line}");
        }
        a.key(KeyCode::Right);
    }
    // A field in focus, and the list of its values open.
    goto(&mut a, Tab::Seats);
    a.key(KeyCode::Tab);
    a.key(KeyCode::Down);
    draw(&mut a, &mut t);
    a.key(KeyCode::Enter);
    draw(&mut a, &mut t);
    let b = t.backend().buffer().clone();
    for y in 0..b.area.height {
        let line: String = (0..b.area.width)
            .map(|x| b[(x, y)].symbol().to_string())
            .collect();
        println!("{line}");
    }
}

#[test]
fn the_skill_listing_budget_takes_valid_numbers_and_asks_before_a_costly_one() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Preset("explore".into()));
    a.key(KeyCode::Down); // build
    a.key(KeyCode::Char('e'));
    for c in "skilllistingbudget".chars() {
        a.key(KeyCode::Char(c));
    }
    let o = a.editor_options();
    assert_eq!(o[0].entry.name, "skillListingBudgetFraction");
    let mut t = term();
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(
        screen.contains("greater than 0 and at most 1"),
        "the range is shown"
    );
    let value = |a: &App| {
        a.editor()
            .unwrap()
            .draft
            .settings
            .get("skillListingBudgetFraction")
            .cloned()
    };
    let enter = |a: &mut App, text: &str| {
        a.key(KeyCode::Enter);
        while a
            .editor()
            .unwrap()
            .input
            .as_ref()
            .is_some_and(|i| !i.is_empty())
        {
            a.key(KeyCode::Backspace);
        }
        typed(a, text);
    };
    // Not a number, zero and above 1 are refused, never rounded into range.
    for bad in ["abc", "0", "-0.1", "1.5"] {
        enter(&mut a, bad);
        assert_eq!(value(&a), None, "{bad}");
        assert!(!a.editor().unwrap().note.is_empty(), "{bad}: says why");
    }
    enter(&mut a, "0.02");
    assert_eq!(value(&a), Some(serde_json::json!(0.02)));
    // Above 0.05: the cost first, then the same value again sets it.
    enter(&mut a, "0.08");
    assert_eq!(value(&a), Some(serde_json::json!(0.02)), "not yet");
    let note = a.editor().unwrap().note.clone();
    assert!(
        note.contains("8%") && note.contains("Enter sets it anyway"),
        "{note}"
    );
    a.key(KeyCode::Enter);
    assert_eq!(value(&a), Some(serde_json::json!(0.08)));
    // Esc on the question keeps the value as it was.
    enter(&mut a, "0.2");
    a.key(KeyCode::Esc);
    assert_eq!(value(&a), Some(serde_json::json!(0.08)));
}

fn field(a: &App, label: &str) -> usize {
    a.fields()
        .iter()
        .position(|f| f.label == label)
        .unwrap_or_else(|| panic!("no field '{label}'"))
}

#[test]
fn the_seats_tab_shows_what_runs_and_keeps_every_action() {
    let (_t, mut a) = app(&format!(
        "{CFG}\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.cx\"\n"
    ));
    assert!(
        TABS.iter().all(|t| panes::pane(*t).title() != "Running"),
        "one tab for seats and what runs on them"
    );
    assert_eq!(a.current(), Tab::Seats);
    assert!(a.rows()[0].contains("desktop off"), "{:?}", a.rows());
    assert!(a.rows()[1].contains("no desktop"), "{:?}", a.rows());
    let keys: Vec<char> = a
        .actions()
        .iter()
        .filter(|x| !x.hidden)
        .map(|x| x.key)
        .collect();
    for k in [' ', 'e', 'b', 'u', 'd', 't'] {
        assert!(keys.contains(&k), "{k:?} in {keys:?}");
    }
    let d = a.detail();
    for part in ["desktop app", "CLI sessions", "usage", "projects"] {
        assert!(d.contains(part), "{part}: {d}");
    }
    running_window(&mut a);
    assert!(a.rows()[0].contains("desktop on"), "{:?}", a.rows());
}

#[test]
fn a_field_is_changed_in_place_from_a_list_of_its_values() {
    let (_t, mut a) = app(CFG);
    let mut t = term();
    draw(&mut a, &mut t);
    // A click on the value opens its values, the current one marked; a click on one sets it.
    let f = field(&a, "enforcement");
    click(&mut a, &Region::Field(f));
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(screen.contains("strict"), "the values are drawn");
    click(&mut a, &Region::Menu(3));
    assert_eq!(a.cfg.seats[0].enforcement, Some(Enforcement::Strict));
    // Its key opens the same list; a number picks.
    a.key(KeyCode::Char('e'));
    a.key(KeyCode::Char('2'));
    assert_eq!(a.cfg.seats[0].enforcement, Some(Enforcement::Off));
    // The field changed last keeps the focus; esc gives it back to the list.
    assert_eq!(a.focus, Some(f));
    a.key(KeyCode::Esc);
    // Tab walks the fields, enter changes the one in focus, esc leaves them without quitting.
    a.key(KeyCode::Tab);
    assert_eq!(a.focus, Some(field(&a, "enabled")));
    a.key(KeyCode::Enter);
    assert!(!a.cfg.seats[0].enabled, "{}", a.msg);
    a.key(KeyCode::Esc);
    assert!(a.focus.is_none() && !a.quit && a.question().is_none());
    // A value only a person may set says why from a session.
    a.from_session = true;
    a.generation += 1;
    a.key(KeyCode::Char('b'));
    assert!(a.msg.contains("by a person"), "{}", a.msg);
}

#[test]
fn buttons_in_the_card_start_what_runs_and_the_bar_shows_unsaved_changes() {
    let (_t, mut a) = app(CFG);
    let mut t = term();
    draw(&mut a, &mut t);
    let f = field(&a, "desktop");
    click(&mut a, &Region::FieldButton(f, 0));
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        ["start seat 'w' desktop".to_string()]
    );
    a.key(KeyCode::Esc); // the button had the focus
    a.key(KeyCode::Char(' '));
    draw(&mut a, &mut t);
    let screen = format!("{:?}", t.backend().buffer());
    assert!(
        screen.contains("write (1)"),
        "the write button counts what waits"
    );
}

#[test]
fn every_choice_is_picked_not_cycled() {
    let (_t, mut a) = app(TEAM);
    // A folder goes to a seat picked from the seats, not typed.
    goto(&mut a, Tab::Projects);
    a.key(KeyCode::Char('l'));
    let labels: Vec<String> = match a.modes.last() {
        Some(Mode::Menu { actions, .. }) => actions.iter().map(|x| x.label.clone()).collect(),
        _ => panic!("a list of owners"),
    };
    assert!(
        labels.iter().any(|l| l.contains('p')) && labels.iter().any(|l| l.contains("any")),
        "{labels:?}"
    );
    let i = labels
        .iter()
        .position(|l| l.trim_start_matches(['●', ' ']) == "p")
        .unwrap();
    a.key(KeyCode::Char(char::from_digit(i as u32 + 1, 10).unwrap()));
    assert!(a.cfg.folders.iter().any(|f| f.owner == "p"), "{}", a.msg);
    // A setting from the values it takes.
    goto(&mut a, Tab::Settings);
    a.select(&ItemId::Setting(0));
    let f = field(&a, "sentinel interval");
    a.go(Cmd::Field(f));
    assert!(
        matches!(a.modes.last(), Some(Mode::Menu { .. })),
        "a list of intervals"
    );
}

fn seat_window(seat: &str, pid: u32) -> desktop::Instance {
    desktop::Instance {
        pid,
        started: "now".into(),
        app: desktop::DEFAULT_APP.into(),
        data_dir: Some(paths::home().join(format!("Library/Application Support/Claude-{seat}"))),
        seat: Some(seat.into()),
        config_dir: None,
        browser: None,
    }
}

/// Let the job run to its end, as the screen's loop does between frames.
fn finish_job(a: &mut App) {
    for _ in 0..500 {
        a.tick();
        if a.job.is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the job didn't finish");
}

#[test]
fn the_app_row_says_what_the_updater_has_downloaded_not_that_it_is_the_latest() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: None,
        unknown: None,
        last_install: None,
    });
    a.snap.generation += 1;
    let row = &a.rows()[1];
    assert!(row.contains("no update downloaded"), "{row}");
    assert!(!row.contains("up to date"), "{row}");
    a.go(Cmd::Select(ItemId::App));
    let d = a.detail();
    assert!(d.contains("doesn't ask for the latest version"), "{d}");
}

#[test]
fn an_update_asks_first_then_runs_in_the_background_with_a_throbber() {
    let (_t, mut a) = app(CFG);
    let mut t = term();
    goto(&mut a, Tab::Seats);
    a.snap.desktops = vec![seat_window("w", 42)];
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: Some("2.0".into()),
        unknown: None,
        last_install: None,
    });
    a.snap.generation += 1;
    a.go(Cmd::Select(ItemId::App));
    let bar: Vec<String> = a.actions().iter().map(|x| x.label.clone()).collect();
    assert!(bar.iter().any(|l| l == "install update 2.0"), "{bar:?}");
    a.key(KeyCode::Char('U'));
    assert!(a.msg.contains("y does it"), "{}", a.msg);
    a.key(KeyCode::Char('n'));
    assert!(a.job.is_none());
    assert!(a.recorded.as_deref().unwrap().is_empty());
    a.key(KeyCode::Char('U'));
    a.key(KeyCode::Char('y'));
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        ["update the desktop app (install 2.0)"]
    );
    // Running: the throbber shows, and quitting or another start waits for it.
    assert!(a.job.is_some());
    draw(&mut a, &mut t);
    let screen = format!("{}", t.backend());
    assert!(screen.contains("updating the desktop app"), "{screen}");
    assert!("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".chars().any(|c| screen.contains(c)), "{screen}");
    a.key(KeyCode::Char('q'));
    assert!(!a.quit, "quit while the update runs");
    assert!(a.msg.contains("still running"), "{}", a.msg);
    for _ in 0..2 {
        a.handle(Input::Key(ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
    }
    assert!(!a.quit, "ctrl-c while the update runs");
    a.go(Cmd::Select(ItemId::Seat("w".into())));
    a.key(KeyCode::Char('x'));
    a.key(KeyCode::Char('y'));
    assert!(a.msg.contains("wait for the desktop update"), "{}", a.msg);
    finish_job(&mut a);
    assert!(a.msg.contains("updated from 1.0 to 2.0"), "{}", a.msg);
    draw(&mut a, &mut t);
    assert!(!format!("{}", t.backend()).contains("updating the desktop app"));
    a.key(KeyCode::Char('q'));
    assert!(a.quit);
}

#[test]
fn an_update_is_refused_from_inside_the_app_it_would_quit_or_when_that_is_unknown() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    a.snap.desktops = vec![seat_window("w", 42)];
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: Some("2.0".into()),
        unknown: None,
        last_install: None,
    });
    a.ancestors = Some(vec![900, 42, 1]);
    a.snap.generation += 1;
    a.go(Cmd::Select(ItemId::App));
    a.key(KeyCode::Char('U'));
    assert!(a.msg.contains("inside the desktop app"), "{}", a.msg);
    assert!(a.job.is_none());
    a.ancestors = None;
    a.generation += 1;
    a.key(KeyCode::Char('U'));
    assert!(a.msg.contains("can't tell"), "{}", a.msg);
    assert!(a.job.is_none());
}

#[test]
fn the_update_command_is_copied_with_a_button() {
    let (_t, mut a) = app(CFG);
    goto(&mut a, Tab::Seats);
    a.snap.updater = Some(desktop::Updater {
        installed: Some("1.0".into()),
        staged: Some("2.0".into()),
        unknown: None,
        last_install: None,
    });
    a.snap.generation += 1;
    a.go(Cmd::Select(ItemId::App));
    let f = field(&a, "update");
    assert!(
        matches!(&a.fields()[f].control, Control::Buttons(b) if b.iter().any(|b| b.label == "copy command")),
        "{:?}",
        a.fields()[f].control
    );
    a.key(KeyCode::Char('c'));
    assert_eq!(
        a.recorded.as_deref().unwrap(),
        ["copy `seat desktop --update --yes`"]
    );
    assert!(a.msg.contains("copied"), "{}", a.msg);
}

#[test]
fn general_and_presets_are_sections_of_one_settings_tab() {
    assert!(TABS.contains(&Tab::Settings));
    assert_eq!(TABS.last(), Some(&Tab::Settings), "0 goes to it");
    let (_t, mut a) = app(CFG);
    a.key(KeyCode::Char('0'));
    assert_eq!(a.current(), Tab::Settings);
    let ids: Vec<ItemId> = a.items().into_iter().map(|i| i.id).collect();
    let general = ids
        .iter()
        .position(|i| *i == ItemId::Section(Section::General));
    let presets = ids
        .iter()
        .position(|i| *i == ItemId::Section(Section::Presets));
    let (Some(g), Some(p)) = (general, presets) else {
        panic!("both sections are headed: {ids:?}")
    };
    assert!(g < p);
    assert!(matches!(ids[g + 1], ItemId::Setting(0)), "{ids:?}");
    assert!(matches!(ids[p + 1], ItemId::Preset(_)), "{ids:?}");
    // A section's heading says what is in it.
    a.select(&ItemId::Section(Section::Presets));
    let card: String = a.card().iter().map(|l| l.to_string() + "\n").collect();
    assert!(card.contains("preset"), "{card}");
    // The rows still change what they did in their own tabs.
    a.select(&ItemId::Setting(0));
    a.key(KeyCode::Char(' '));
    assert!(a.cfg.sentinel.enabled, "{}", a.msg);
    a.select(&ItemId::Preset("explore".into()));
    a.key(KeyCode::Char(' '));
    assert!(!crate::preset::get(&a.cfg, "explore").unwrap().enabled);
    let bar: Vec<String> = a.actions().iter().map(|x| x.label.clone()).collect();
    assert!(bar.iter().any(|l| l.contains("edit")), "{bar:?}");
}

#[test]
fn a_vault_value_is_set_for_a_seat_project_and_environment_and_revealed_on_request() {
    let (_t, mut a) = app(&format!(
        "{TEAM}[vault.REGION]\nkind = \"placeholder\"\nvalue = \"eu\"\ngrant = [\"dev\"]\n"
    ));
    goto(&mut a, Tab::Vault);
    a.select(&ItemId::Vault("TOKEN".into()));
    // The row shows a secret masked, as a table of keys and values does.
    let row = a
        .items()
        .into_iter()
        .find(|i| i.id == ItemId::Vault("TOKEN".into()))
        .unwrap()
        .line
        .to_string();
    assert!(row.contains("TOKEN") && row.contains('•'), "{row}");
    // A scope by its readable name, made on first use, then the value for it.
    a.key(KeyCode::Char('p'));
    typed(&mut a, "w:app:production");
    assert_eq!(a.cfg.scopes.len(), 1, "{}", a.msg);
    let s = a.cfg.scopes[0].clone();
    assert_eq!(
        (s.seat.as_deref(), s.project.as_deref(), s.env.as_deref()),
        (Some("w"), Some("~/code/app"), Some("production"))
    );
    typed(&mut a, "s3cret");
    let log = a.recorded.clone().unwrap();
    assert!(
        log.iter()
            .any(|l| l.contains(&format!("scope {}", s.reference))),
        "{log:?}"
    );
    assert!(
        !log.iter().any(|l| l.contains("s3cret")),
        "never in the log: {log:?}"
    );
    // The same scope again is the same reference.
    a.key(KeyCode::Char('p'));
    typed(&mut a, "w:app:production");
    a.key(KeyCode::Esc);
    assert_eq!(a.cfg.scopes.len(), 1);
    // A placeholder's value for the scope is in the config, and the card lists it by label.
    a.select(&ItemId::Vault("REGION".into()));
    a.key(KeyCode::Char('p'));
    typed(&mut a, "w:app:production");
    typed(&mut a, "eu-prod");
    assert_eq!(a.cfg.scopes.len(), 1);
    assert_eq!(a.cfg.vault["REGION"].values[&s.reference], "eu-prod");
    let card: String = a.card().iter().map(|l| l.to_string() + "\n").collect();
    assert!(
        card.contains("w:app:production") && card.contains("eu-prod"),
        "{card}"
    );
    a.select(&ItemId::Vault("TOKEN".into()));
    // Revealing is asked for, and refused from a session.
    let bar: Vec<String> = a.actions().iter().map(|x| x.label.clone()).collect();
    assert!(bar.iter().any(|l| l.contains("reveal")), "{bar:?}");
    a.key(KeyCode::Char('v'));
    assert!(
        a.recorded
            .clone()
            .unwrap()
            .iter()
            .any(|l| l.contains("reveal TOKEN")),
        "{}",
        a.msg
    );
    a.from_session = true;
    a.key(KeyCode::Char('v'));
    assert!(a.msg.contains("not from a session"), "{}", a.msg);
    a.from_session = false;
    // A project's environment is changed on its row.
    goto(&mut a, Tab::Projects);
    let f = field(&a, "environment");
    a.go(Cmd::Field(f));
    pick(&mut a, "preview");
    assert_eq!(
        a.cfg.folders[0].env.as_deref(),
        Some("preview"),
        "{}",
        a.msg
    );
}

#[test]
fn a_role_dragged_onto_another_adds_the_next_edge_between_them() {
    let (_t, mut a) = app(&format!("{TEAM}[role.qa]\nseats = [\"p\"]\n"));
    let mut t = term();
    goto(&mut a, Tab::Team);
    let allow = |a: &App| -> Vec<String> {
        a.cfg
            .rules
            .iter()
            .filter(|r| r.from == "dev" && r.to == "qa")
            .flat_map(|r| r.allow.iter().map(|x| x.as_str().to_string()))
            .collect()
    };
    drag(&mut a, &mut t, ItemId::Role("dev".into()), "→ qa: message");
    assert_eq!(allow(&a), ["message"], "{}", a.msg);
    drag(&mut a, &mut t, ItemId::Role("dev".into()), "→ qa: + task");
    assert_eq!(allow(&a), ["message", "task"], "{}", a.msg);
    drag(&mut a, &mut t, ItemId::Role("dev".into()), "→ qa: + manage");
    assert_eq!(allow(&a), ["message", "task", "manage"]);
    // Everything allowed: dropping again takes the edge away.
    drag(&mut a, &mut t, ItemId::Role("dev".into()), "→ qa: remove");
    assert!(allow(&a).is_empty(), "{:?}", a.cfg.rules);
}

/// Set in the copy of this test binary that [`a_live_write_settles_the_guard_hooks`] starts.
const LIVE_CHILD: &str = "SEATWISE_TUI_LIVE_CHILD";

/// A live TUI (`seat tui`) settles the seats after it writes: a change of enforcement installs, refreshes and
/// removes the guard hooks there and then. The other tests run offline (`live = false`), and a live app reads the
/// board and the sandbox records from the data folder, so this runs in a copy of the test binary whose home, config
/// and data folder are a temporary folder.
#[test]
fn a_live_write_settles_the_guard_hooks() {
    let t = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(t.path()).unwrap();
    std::fs::create_dir_all(root.join(".cw")).unwrap();
    std::fs::write(root.join(".cw/settings.json"), r#"{"model":"keep-me"}"#).unwrap();
    let config = root.join("config.toml");
    std::fs::write(
        &config,
        "[[seat]]\nname = \"w\"\nconfig_dir = \"~/.cw\"\nenforcement = \"off\"\n",
    )
    .unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["tui::tests::live_write_child", "--exact", "--nocapture"])
        .env(LIVE_CHILD, "1")
        .env("SEATWISE_HOME", &root)
        .env("SEATWISE_CONFIG", &config)
        .env("SEATWISE_DATA", root.join("data"))
        .env("SEATWISE_NO_KEYCHAIN", "1")
        .env("SEATWISE_DESKTOP_PS", root.join("no-processes"))
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env_remove("CODEX_SANDBOX")
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "the child ran: {said}");
}

/// The live half of [`a_live_write_settles_the_guard_hooks`]; does nothing on its own.
#[test]
fn live_write_child() {
    if std::env::var_os(LIVE_CHILD).is_none() {
        return;
    }
    let settings = paths::home().join(".cw/settings.json");
    let exe = paths::home().join("bin/seat");
    let mut a = App::new(ConfigFile::open().unwrap(), &exe, true).unwrap();
    a.from_session = false;
    assert_eq!(a.current(), Tab::Seats);

    a.key(KeyCode::Char('e')); // seat w: off → warn (the third of global, off, warn, strict)
    a.key(KeyCode::Char('3'));
    a.key(KeyCode::Char('w'));
    assert!(
        a.msg.contains("seat 'w': guard hooks installed"),
        "{}",
        a.msg
    );
    let on = std::fs::read_to_string(&settings).unwrap();
    assert!(
        on.contains("hook prompt w") && on.contains("hook tool w") && on.contains("keep-me"),
        "{on}"
    );

    a.key(KeyCode::Char('e')); // warn → strict: the hooks change shape
    a.key(KeyCode::Char('4'));
    a.key(KeyCode::Char('w'));
    assert!(
        a.msg.contains("seat 'w': guard hooks refreshed"),
        "{}",
        a.msg
    );

    a.key(KeyCode::Char('e')); // strict → global, which is off
    a.key(KeyCode::Char('1'));
    a.key(KeyCode::Char('w'));
    assert!(a.msg.contains("seat 'w': guard hooks removed"), "{}", a.msg);
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v, serde_json::json!({ "model": "keep-me" }));
}

#[test]
fn a_revealed_value_is_gone_when_its_time_is_up() {
    let (_t, mut a) = app(&TEAM.replace(
        "[vault.TOKEN]\n",
        "[vault.TOKEN]\nkind = \"placeholder\"\nvalue = \"plain\"\n",
    ));
    goto(&mut a, Tab::Vault);
    a.select(&ItemId::Vault("TOKEN".into()));
    let card = |a: &App| -> String { a.card().iter().map(|l| l.to_string() + "\n").collect() };
    let value = (
        "TOKEN".to_string(),
        vec![("shared".into(), "s3cret".into())],
    );
    // The card is drawn once before, once while it shows, and once after, with nothing else changed.
    assert!(!card(&a).contains("s3cret"));
    let now = std::time::Instant::now();
    a.revealed = Some((value.clone(), now));
    assert!(card(&a).contains("s3cret"), "{}", card(&a));
    // Revealed again while it shows, after it was changed elsewhere: the new value.
    let newer = (value.0.clone(), vec![("shared".into(), "changed".into())]);
    a.revealed = Some((newer, now + std::time::Duration::from_millis(1)));
    assert!(card(&a).contains("changed"), "{}", card(&a));
    a.revealed = Some((value, now - model::REVEAL_FOR));
    assert!(!card(&a).contains("s3cret"), "{}", card(&a));
}
