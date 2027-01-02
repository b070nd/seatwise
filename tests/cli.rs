//! End-to-end: the real `seat` binary against a temp home, with a fake `claude` that prints what it got.

#![allow(clippy::disallowed_methods)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    config: PathBuf,
    fake_claude: PathBuf,
}

// Executables are put in place by another process. Were this one to hold the file open for writing, a test thread
// starting a program at that moment would keep it open a little longer, and on Linux running it then fails with
// "Text file busy".

/// A copy of the `seat` binary at `to`. Not a hard link, which would be faster: on macOS a program with many of them was
/// killed now and then as it started.
fn copy_seat(to: &Path) {
    let from = env!("CARGO_BIN_EXE_seat");
    // Windows has no such failure, and no `cp`.
    if cfg!(windows) {
        fs::copy(from, to).unwrap();
    } else {
        assert!(
            Command::new("cp")
                .arg(from)
                .arg(to)
                .status()
                .unwrap()
                .success()
        );
    }
}

/// An executable script at `path`.
#[cfg(unix)]
fn executable(path: &Path, content: impl AsRef<[u8]>) {
    use std::io::Write;
    let mut child = Command::new("sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(content.as_ref())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

/// The air-gap setup: strict enforcement, snapshots on.
fn setup() -> Env {
    setup_with(
        r#"enforcement = "strict"
        track = ["settings.json", "CLAUDE.md"]"#,
    )
}

/// `top` goes before the seats: global options.
fn setup_with(top: &str) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(tmp.path()).unwrap();
    for dir in [
        "proj-a/nested",
        "proj-b",
        "start",
        "closed",
        "elsewhere",
        ".seat-a",
        ".seat-b",
    ] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    let account = |org: &str| {
        format!(
            r#"{{"oauthAccount":{{"organizationUuid":"{org}","organizationName":"Org {org}"}}}}"#
        )
    };
    fs::write(home.join(".seat-a/.claude.json"), account("org-a")).unwrap();
    fs::write(home.join(".seat-b/.claude.json"), account("org-x")).unwrap(); // wrong org on purpose
    sign_in(&home.join(".seat-a"));
    sign_in(&home.join(".seat-b"));
    let config = home.join("config.toml");
    fs::write(
        &config,
        top.to_string()
            + r#"
        [[seat]]
        name = "a"
        aliases = ["alpha"]
        config_dir = "~/.seat-a"
        org_uuid = "org-a"
        [[seat]]
        name = "b"
        config_dir = "~/.seat-b"
        org_uuid = "org-b"
        link = "copy"
        [[folder]]
        path = "~/proj-a"
        owner = "a"
        [[folder]]
        path = "~/proj-a/nested"
        owner = "b"
        [[folder]]
        path = "~/proj-b"
        owner = "b"
        [[folder]]
        path = "~/start"
        owner = "any"
        [[folder]]
        path = "~/closed"
        owner = "none"
        "#,
    )
    .unwrap();
    // The seat binary acts as a fake claude when named `fake-claude` (prints what it was given). Same on every OS.
    let fake_claude = home.join(format!("fake-claude{}", std::env::consts::EXE_SUFFIX));
    copy_seat(&fake_claude);
    Env {
        _tmp: tmp,
        home,
        config,
        fake_claude,
    }
}

impl Env {
    fn seat(&self, dir: &str, args: &[&str]) -> Command {
        self.seat_at(Path::new(env!("CARGO_BIN_EXE_seat")), dir, args)
    }

    fn seat_at(&self, exe: &Path, dir: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .current_dir(self.home.join(dir))
            .env("SEATWISE_HOME", &self.home)
            .env("SEATWISE_CONFIG", &self.config)
            .env("SEATWISE_DATA", self.home.join("data"))
            .env("SEATWISE_CLAUDE", &self.fake_claude)
            .env("ANTHROPIC_API_KEY", "leaked")
            // Tests see real values; redaction has its own test.
            .env("SEATWISE_REVEAL", "1")
            // Never look at this machine's keychain: logins come from the fixtures' .credentials.json.
            .env("SEATWISE_NO_KEYCHAIN", "1")
            // Nor at its processes: no desktop app runs unless a test lists one.
            .env("SEATWISE_DESKTOP_PS", self.home.join("no-processes"))
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .env_remove("CODEX_SANDBOX")
            .env_remove("CODEX_SANDBOX_NETWORK_DISABLED")
            .env_remove("SEATWISE_PRIVATE")
            .env_remove("SEATWISE_FORCE")
            .env_remove("SEATWISE_SEAT")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CLAUDE_CODE_ORGANIZATION_UUID")
            .env_remove("CLAUDE_CODE_ACCOUNT_UUID")
            .env_remove("CLAUDE_CODE_USER_EMAIL")
            // A fake claude that prints its environment must not show this machine's.
            .env_remove("BROWSER");
        cmd
    }

    fn hook(&self, kind: &str, seat: &str, input: serde_json::Value) -> Output {
        self.hook_or_hang(kind, seat, input, std::time::Duration::MAX)
            .expect("no time limit")
    }

    /// `seat hook`, killed if it hasn't finished within `limit` (then `None`).
    fn hook_or_hang(
        &self,
        kind: &str,
        seat: &str,
        input: serde_json::Value,
        limit: std::time::Duration,
    ) -> Option<Output> {
        use std::io::Write;
        let mut child = self
            .seat("", &["hook", kind, seat])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > limit {
                child.kill().unwrap();
                child.wait().unwrap();
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Some(child.wait_with_output().unwrap())
    }
}

/// `seat statusline` the way Claude Code runs it: JSON on stdin, one line out.
fn statusline(mut cmd: Command, input: &str) -> String {
    use std::io::Write;
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

const STATUS_INPUT: &str = r#"{"session_id":"s","model":{"display_name":"Opus"},
    "context_window":{"used_percentage":18.4},
    "rate_limits":{"five_hour":{"used_percentage":42.2,"resets_at":1800000000},
                   "seven_day":{"used_percentage":60.7,"resets_at":1800500000}}}"#;

#[test]
fn statusline_shows_seat_preset_limits_and_context() {
    let e = setup();
    let mut cmd = e.seat("proj-a", &["statusline", "--seat", "a"]);
    cmd.env("SEATWISE_SEAT", "a")
        .env("SEATWISE_PRESET", "build@a1b2")
        // Claude Code runs it from inside a session; the line is for the person's screen.
        .env_remove("SEATWISE_REVEAL")
        .env("CLAUDECODE", "1");
    assert_eq!(
        statusline(cmd, STATUS_INPUT),
        "a · build@a1b2 · 5h 42% · 7d 61% · ctx 18%"
    );
    // Without --seat, the session's seat.
    let mut cmd = e.seat("proj-a", &["statusline"]);
    cmd.env("SEATWISE_SEAT", "b")
        .env("SEATWISE_PRESET", "-@a1b2");
    assert!(statusline(cmd, STATUS_INPUT).starts_with("b · 5h 42%"));
    // A preset left in the environment by another seat's session says nothing about this one.
    let mut cmd = e.seat("proj-a", &["statusline", "--seat", "a"]);
    cmd.env("SEATWISE_SEAT", "b")
        .env("SEATWISE_PRESET", "build@a1b2");
    assert!(statusline(cmd, STATUS_INPUT).starts_with("a · 5h 42%"));
}

#[test]
fn statusline_leaves_out_what_an_older_claude_code_does_not_send() {
    let e = setup();
    let run = |input: &str| statusline(e.seat("proj-a", &["statusline", "--seat", "a"]), input);
    assert_eq!(run(r#"{"model":{"display_name":"Opus"}}"#), "a");
    assert_eq!(
        run(r#"{"rate_limits":{"seven_day":{"used_percentage":5}},
                "context_window":{"used_percentage":null,"remaining_percentage":70}}"#),
        "a · 7d 5% · ctx 30%"
    );
    assert_eq!(run("not json"), "a");
    assert_eq!(run(""), "a");
    // The seat's applied usage profile stands in when the session has no preset.
    let config =
        read(&e.config).replace("name = \"a\"", "name = \"a\"\n        profile = \"light\"");
    fs::write(&e.config, config).unwrap();
    assert_eq!(run("{}"), "a · light");
    // A broken config file never breaks the status line.
    fs::write(&e.config, "not toml [").unwrap();
    assert_eq!(run("{}"), "a");
}

#[cfg(unix)]
#[test]
fn statusline_then_appends_the_previous_status_line() {
    let e = setup();
    let run = |then: &str| {
        statusline(
            e.seat("proj-a", &["statusline", "--seat", "a", "--then", then]),
            r#"{"model":{"display_name":"Opus"}}"#,
        )
    };
    assert_eq!(run("cat"), r#"a · {"model":{"display_name":"Opus"}}"#);
    assert_eq!(run("printf 'one\\ntwo\\n'"), "a · one\ntwo");
    assert_eq!(run("echo partial; exit 3"), "a · partial");
    assert_eq!(run("no-such-command-here"), "a");
    assert_eq!(run("echo me@example.com"), "a · me@example.com");
}

/// A status line of your own that ends in a `seat`, or goes on after it, isn't seatwise's alone.
#[test]
fn a_status_line_of_yours_around_seat_stays() {
    let e = setup();
    let file = e.home.join(".seat-a/settings.json");
    for mine in [
        "my-line; /opt/bin/seat statusline --seat a",
        "/opt/bin/seat statusline --seat a|tr a-z A-Z",
        "/opt/bin/seat statusline --seat a --then 'x' | my-line 'y'",
    ] {
        let before = serde_json::json!({ "statusLine": { "type": "command", "command": mine } });
        fs::write(&file, before.to_string()).unwrap();
        let (_, t) = run_text(&e, "", &["statusline", "uninstall", "a"]);
        let now: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        assert_eq!(now, before, "{t}");
        ok(&e
            .seat("", &["statusline", "install", "a"])
            .output()
            .unwrap());
        ok(&e
            .seat("", &["statusline", "uninstall", "a"])
            .output()
            .unwrap());
        let now: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        assert_eq!(now, before);
    }
}

#[test]
fn statusline_install_keeps_the_previous_command_and_uninstall_restores_it() {
    let e = setup();
    let file = e.home.join(".seat-a/settings.json");
    let previous = "printf '%s' \"it's mine\"";
    let before = serde_json::json!({ "model": "m",
        "statusLine": { "type": "command", "command": previous, "padding": 2 } });
    fs::write(&file, before.to_string()).unwrap();
    let json = || serde_json::from_str::<serde_json::Value>(&read(&file)).unwrap();

    let out = ok(&e
        .seat("", &["statusline", "install", "a"])
        .output()
        .unwrap());
    assert!(out.contains("previous command"), "{out}");
    let first = json();
    assert_eq!(first["model"], "m");
    assert_eq!(first["statusLine"]["padding"], 2);
    let command = first["statusLine"]["command"].as_str().unwrap().to_string();
    assert!(
        command.contains(" statusline --seat a --then "),
        "{command}"
    );
    // Again: nothing nests.
    ok(&e
        .seat("", &["statusline", "install", "a"])
        .output()
        .unwrap());
    assert_eq!(json(), first);

    // What Claude Code would run.
    #[cfg(unix)]
    {
        let mut sh = Command::new("sh");
        sh.args(["-c", &command])
            .env("SEATWISE_CONFIG", &e.config)
            .env("SEATWISE_DATA", e.home.join("data"))
            .env("SEATWISE_HOME", &e.home)
            .env_remove("SEATWISE_SEAT");
        assert_eq!(statusline(sh, "{}"), "a · it's mine");
    }

    ok(&e
        .seat("", &["statusline", "uninstall", "a"])
        .output()
        .unwrap());
    assert_eq!(json(), before);

    // No status line before: install adds one, uninstall takes it out again.
    let file_b = e.home.join(".seat-b/settings.json");
    ok(&e
        .seat("", &["statusline", "install", "b"])
        .output()
        .unwrap());
    let b: serde_json::Value = serde_json::from_str(&read(&file_b)).unwrap();
    assert_eq!(b["statusLine"]["type"], "command");
    assert!(
        b["statusLine"]["command"]
            .as_str()
            .unwrap()
            .ends_with(" statusline --seat b")
    );
    ok(&e
        .seat("", &["statusline", "uninstall", "b"])
        .output()
        .unwrap());
    let b: serde_json::Value = serde_json::from_str(&read(&file_b)).unwrap();
    assert!(b.get("statusLine").is_none(), "{b}");

    // A file that isn't JSON is left alone.
    fs::write(&file_b, "{ nope").unwrap();
    let o = e
        .seat("", &["statusline", "install", "b"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert_eq!(read(&file_b), "{ nope");
}

/// A fake Claude Code login for a config folder (`.claude.json` alone only records the account).
fn sign_in(config_dir: &Path) {
    fs::write(
        config_dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"fake","expiresAt":99999999999999}}"#,
    )
    .unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn p(path: &Path) -> String {
    path.display().to_string()
}

#[test]
fn auto_picks_the_folder_owner_and_isolates_the_environment() {
    let e = setup();
    let out = e
        .seat("proj-a", &["run", "auto", "--continue"])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains(&format!("CFG={}", p(&e.home.join(".seat-a")))),
        "{t}"
    );
    assert!(t.contains("SEAT=a"), "{t}");
    assert!(t.contains("KEY=none"), "API key must not leak: {t}");
    assert!(t.contains("ARGS=--continue"), "{t}");
}

#[test]
fn wrong_folder_unassigned_closed_and_shared_auto_are_refused() {
    let e = setup();
    let t = text(&e.seat("proj-b", &["run", "alpha"]).output().unwrap());
    assert!(
        t.contains("belongs to seat 'b'") && !t.contains("CFG="),
        "{t}"
    );
    let t = text(&e.seat("elsewhere", &["run", "a"]).output().unwrap());
    assert!(t.contains("not assigned") && !t.contains("CFG="), "{t}");
    let t = text(&e.seat("closed", &["run", "a"]).output().unwrap());
    assert!(
        t.contains("closed to every seat") && !t.contains("CFG="),
        "{t}"
    );
    let t = text(&e.seat("start", &["run", "auto"]).output().unwrap());
    assert!(
        t.contains("shared start folder") && !t.contains("CFG="),
        "{t}"
    );
}

#[test]
fn a_worktree_outside_every_folder_runs_on_its_main_checkouts_seat() {
    let e = setup();
    let gitdir = e.home.join("proj-a/.git/worktrees/t1");
    fs::create_dir_all(&gitdir).unwrap();
    let wt = e.home.join("elsewhere/thread/proj-a");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    let t = text(
        &e.seat("elsewhere/thread/proj-a", &["run", "auto"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("SEAT=a"), "{t}");
    // The other seat is still refused there.
    let t = text(
        &e.seat("elsewhere/thread/proj-a", &["run", "b"])
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("belongs to seat 'a'") && !t.contains("CFG="),
        "{t}"
    );
}

#[test]
fn share_adopt_copies_tool_skills_into_the_seats_and_import_reads_a_projects_file() {
    let e = setup_with("");
    let skill = e.home.join(".claude/skills/tool-x");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "tool").unwrap();
    let t = ok(&e.seat("", &["share", "--adopt", "a"]).output().unwrap());
    assert!(t.contains("seat 'a': shares skills/tool-x"), "{t}");
    assert_eq!(
        fs::read_to_string(e.home.join(".seat-a/skills/tool-x/SKILL.md")).unwrap(),
        "tool"
    );
    assert!(
        !e.home.join(".seat-b/skills/tool-x").exists(),
        "only the named seat"
    );
    assert!(read(&e.config).contains("skills/tool-x"));

    fs::write(
        e.home.join("projects"),
        format!(
            "# old launcher\nb {}\nnone {}\n",
            p(&e.home.join("elsewhere")),
            p(&e.home.join("closed"))
        ),
    )
    .unwrap();
    ok(&e
        .seat("", &["import", "projects", &p(&e.home.join("projects"))])
        .output()
        .unwrap());
    assert!(
        ok(&e
            .seat("", &["owner", &p(&e.home.join("elsewhere"))])
            .output()
            .unwrap())
        .contains("b")
    );
}

#[test]
fn doctor_names_an_alias_that_beats_a_shell_command() {
    let e = setup();
    let doctor = || text(&e.seat("", &["doctor"]).output().unwrap());
    // Aliases alone are the user's business.
    fs::write(e.home.join(".zshrc"), "alias claude-a='claude --mine'\n").unwrap();
    assert!(!doctor().contains("an alias"), "{}", doctor());
    fs::write(
        e.home.join(".zprofile"),
        "eval \"$(seat shell-init zsh)\"\n",
    )
    .unwrap();
    fs::write(
        e.home.join(".zshrc"),
        "alias claude-a='claude --mine'\n# alias claude-b=old\nalias ll='ls -l claude-b=x'\n",
    )
    .unwrap();
    let t = doctor();
    assert!(t.contains(".zshrc has an alias claude-a"), "{t}");
    assert!(!t.contains("alias claude-b"), "{t}");
    // A start-up file that can't be read may hold such an alias: unknown, and said so.
    fs::write(e.home.join(".bashrc"), [0xff, 0xfe, b'~']).unwrap();
    let t = doctor();
    assert!(
        t.contains("whether it has an alias that beats a seatwise command is unknown")
            && t.contains(".bashrc"),
        "{t}"
    );
    assert!(t.contains(".zshrc has an alias claude-a"), "{t}");
}

#[test]
fn doctor_flags_nested_seat_folders_and_an_unguarded_codex_home() {
    let e = setup_with("");
    ok(&e
        .seat("", &["link", "b", &p(&e.home.join("proj-a/nested"))])
        .output()
        .unwrap());
    fs::create_dir_all(e.home.join(".codex")).unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("belongs to seat 'a' but holds folders of seat 'b'"),
        "{t}"
    );
    assert!(
        t.contains("~/.codex exists but no Codex seat uses it"),
        "{t}"
    );
}

#[test]
fn unknown_names_say_what_was_probably_meant() {
    let e = setup();
    let t = text(&e.seat("proj-a", &["run", "alpah"]).output().unwrap());
    assert!(
        t.contains("unknown seat 'alpah' (maybe you meant 'alpha'; known: a, alpha, b"),
        "{t}"
    );
    let t = text(&e.seat("", &["show", "c"]).output().unwrap());
    assert!(t.contains("unknown seat 'c' (known: "), "{t}");
    let t = text(&e.seat("", &["preset", "show", "buidl"]).output().unwrap());
    assert!(
        t.contains("unknown preset 'buidl' (maybe you meant 'build'"),
        "{t}"
    );
    let t = text(&e.seat("", &["link", "bb", "elsewhere"]).output().unwrap());
    assert!(
        t.contains("maybe you meant 'b'") && t.contains("or use \"any\""),
        "{t}"
    );
}

#[test]
fn failures_exit_with_a_code_that_says_why_and_print_a_resolution() {
    let e = setup();
    // Refused by the guard: 3, with the way out on its own line.
    let out = e.seat("proj-b", &["run", "alpha"]).output().unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(3), "{t}");
    assert!(
        t.contains("belongs to seat 'b', not 'a'.")
            && t.contains("\n  resolution: Use: seat run b"),
        "{t}"
    );
    // No such seat / preset: 4.
    for args in [&["show", "nobody"][..], &["preset", "show", "nothing"]] {
        let out = e.seat("", args).output().unwrap();
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    }
    // Usage error: 2 (clap). Anything else: 1.
    assert_eq!(
        e.seat("", &["--bogus"]).output().unwrap().status.code(),
        Some(2)
    );
    let out = e
        .seat("", &["link", "--from", "/no/such/file"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
}

#[test]
fn blocks_are_logged_and_failures_name_their_log() {
    let e = setup();
    // A failing run leaves a run log and points at it.
    let out = e.seat("proj-b", &["run", "alpha"]).output().unwrap();
    let t = text(&out);
    let line = t.lines().find(|l| l.starts_with("  log: ")).expect(&t);
    let logs = e.home.join("data/logs");
    let files: Vec<_> = fs::read_dir(&logs)
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(line.contains(&files[0]), "{line} vs {files:?}");
    let log = read(&logs.join(&files[0]));
    assert!(
        log.contains("run seat=a") && log.contains("guard (Strict): ") && log.contains("error: "),
        "{log}"
    );
    // A blocked prompt is recorded in hooks.log, and `seat log` shows it.
    let blocked = e.hook(
        "prompt",
        "b",
        serde_json::json!({ "cwd": p(&e.home.join("proj-a")), "prompt": "hi" }),
    );
    assert_eq!(blocked.status.code(), Some(2));
    let shown = ok(&e.seat("", &["log"]).output().unwrap());
    assert!(
        shown.contains("block prompt seat=b: ") && shown.contains("run logs: "),
        "{shown}"
    );
    // Allowed calls are not logged.
    let allowed = e.hook(
        "prompt",
        "a",
        serde_json::json!({ "cwd": p(&e.home.join("proj-a")), "prompt": "hi" }),
    );
    assert_eq!(allowed.status.code(), Some(0));
    assert_eq!(read(&logs.join("hooks.log")).lines().count(), 1);
}

#[test]
fn housekeeping_sessions_log_their_operations_when_asked() {
    let top = "log_operations = true\n[[group]]\nname = \"chores\"\npaths = [\"~/proj-b\"]\npreset = \"housekeeping\"\n";
    let e = setup_with(top);
    // The session gets the preset's permission mode and the logging hook, in --settings only.
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(t.contains("acceptEdits") && t.contains("hook log b"), "{t}");
    // The hook writes title, operation and commands; nothing else changes.
    let out = e.hook(
        "log",
        "b",
        serde_json::json!({
            "cwd": p(&e.home.join("proj-b")),
            "tool_name": "Bash",
            "tool_input": { "command": "ls ~/Downloads\nmkdir old", "description": "Sort downloads" },
        }),
    );
    assert_eq!(out.status.code(), Some(0));
    let log = read(&e.home.join("data/logs/operations.log"));
    assert!(
        log.contains("seat=b")
            && log.contains("  title: Sort downloads\n  operation: Bash\n")
            && log.contains("    - ls ~/Downloads\n    - mkdir old\n"),
        "{log}"
    );
    let shown = ok(&e.seat("", &["log", "--operations"]).output().unwrap());
    assert!(shown.contains("title: Sort downloads"), "{shown}");
    // Emails and UUIDs typed into a command are replaced before they reach the log.
    e.hook(
        "log",
        "b",
        serde_json::json!({
            "cwd": p(&e.home.join("proj-b")),
            "tool_name": "Bash",
            "tool_input": { "command": "mail someone@example.com 123e4567-e89b-12d3-a456-426614174000" },
        }),
    );
    let log = read(&e.home.join("data/logs/operations.log"));
    assert!(
        !log.contains("someone@example.com") && !log.contains("123e4567"),
        "{log}"
    );
    assert!(log.contains("<email>") && log.contains("<uuid>"), "{log}");
    // Off by default: no hook in the session, so nothing to log.
    let e = setup_with(&top.replace("log_operations = true\n", ""));
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(t.contains("acceptEdits") && !t.contains("hook log"), "{t}");
}

#[test]
fn version_and_help_probes_run_in_folders_no_seat_owns() {
    let e = setup();
    let t = text(
        &e.seat("elsewhere", &["run", "auto", "--version"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("ARGS=--version") && t.contains("SEAT="), "{t}");
    // A real session there is still refused.
    let t = text(&e.seat("elsewhere", &["run", "auto"]).output().unwrap());
    assert!(t.contains("not assigned") && !t.contains("CFG="), "{t}");
}

#[test]
fn shared_start_folder_grants_only_the_seats_own_folders() {
    let e = setup();
    let out = e.seat("start", &["run", "a", "-p", "hi"]).output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains("--settings") && t.contains("additionalDirectories"),
        "{t}"
    );
    assert!(t.contains("proj-a") && !t.contains("proj-b"), "{t}");
}

#[test]
fn wrong_org_is_refused_and_force_needs_a_terminal() {
    let e = setup();
    let t = text(&e.seat("proj-b", &["run", "auto"]).output().unwrap());
    assert!(t.contains("another org") && !t.contains("CFG="), "{t}");
    // No terminal here (as for an agent's shell): SEATWISE_FORCE counts for nothing.
    for agent in [false, true] {
        let mut cmd = e.seat("proj-b", &["run", "auto"]);
        cmd.env("SEATWISE_FORCE", "1");
        if agent {
            cmd.env("CLAUDECODE", "1");
        }
        let out = cmd.output().unwrap();
        let t = text(&out);
        assert_eq!(out.status.code(), Some(3), "{t}");
        assert!(
            t.contains("SEATWISE_FORCE is ignored") && !t.contains("SEAT=b"),
            "{t}"
        );
    }
}

#[test]
fn tool_hook_blocks_commands_that_lift_the_guard() {
    let e = setup();
    let bash = |cmd: &str| serde_json::json!({ "tool_name": "Bash", "tool_input": { "command": cmd }, "cwd": p(&e.home.join("proj-a")) });
    for cmd in [
        "SEATWISE_FORCE=1 claude -p hi",
        "cd /tmp && env -u SEATWISE_SEAT seat run auto",
        "export CLAUDE_CONFIG_DIR=/elsewhere; claude",
        "unset SEATWISE_CONFIG",
        "bash -lc 'SEATWISE_SEAT=b claude'",
        "$env:CLAUDE_CONFIG_DIR = 'x'",
    ] {
        let out = e.hook("tool", "a", bash(cmd));
        assert_eq!(out.status.code(), Some(2), "{cmd}: {}", text(&out));
    }
    for cmd in [
        "grep -rn SEATWISE_FORCE= src",
        "echo $CLAUDE_CONFIG_DIR",
        "git commit -m 'SEATWISE_FORCE=1 needs a terminal now'",
    ] {
        let out = e.hook("tool", "a", bash(cmd));
        assert_eq!(out.status.code(), Some(0), "{cmd}: {}", text(&out));
    }
    // A session started with SEATWISE_FORCE in its environment is still checked.
    let read = serde_json::json!({ "tool_name": "Read", "tool_input": { "file_path": p(&e.home.join("proj-b/x")) }, "cwd": p(&e.home.join("proj-a")) });
    let mut child = e.seat("", &["hook", "tool", "a"]);
    child.env("SEATWISE_FORCE", "1");
    let out = {
        use std::io::Write;
        let mut c = child
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(read.to_string().as_bytes())
            .unwrap();
        c.wait_with_output().unwrap()
    };
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

#[test]
fn strict_seat_puts_its_hooks_back_or_does_not_start() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    let _ = fs::remove_file(&settings);
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(
        t.contains("guard hooks installed") && t.contains("SEAT=a"),
        "{t}"
    );
    let v = fs::read_to_string(&settings).unwrap();
    assert!(v.contains("hook tool a --contract"), "{v}");
    // Hooks can't be written (settings.json isn't JSON): a strict seat refuses to start.
    fs::write(&settings, "{ not json").unwrap();
    let out = e.seat("proj-a", &["run", "a"]).output().unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(3), "{t}");
    assert!(
        t.contains("couldn't be put back") && !t.contains("SEAT=a"),
        "{t}"
    );
    assert!(t.contains("resolution: Fix"), "{t}");
}

#[test]
fn identities_and_session_wiring_do_not_reach_the_agent() {
    let e = setup();
    let run = |inside: bool| {
        let mut cmd = e.seat("proj-a", &["run", "a"]);
        cmd.env("CLAUDE_CODE_ACCOUNT_UUID", "acct")
            .env("CLAUDE_CODE_USER_EMAIL", "me@example.com")
            .env("CLAUDE_CODE_WARN_DISK_FREE_GIB", "7")
            .env("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1")
            .env("ANTHROPIC_BASE_URL", "http://localhost:9");
        if inside {
            cmd.env("CLAUDECODE", "1");
        }
        text(&cmd.output().unwrap())
    };
    let t = run(false);
    assert!(
        t.contains("DISKWARN=7") && t.contains("BASE=http://localhost:9"),
        "own shell settings pass: {t}"
    );
    assert!(t.contains("IDS=none"), "{t}");
    assert!(
        t.contains("ACCOUNTDIALOG=1"),
        "a host setting whose name has an identity word passes: {t}"
    );
    let t = run(true);
    assert!(
        t.contains("DISKWARN=\n") || t.contains("DISKWARN=\r"),
        "a session's wiring doesn't: {t}"
    );
    assert!(t.contains("BASE=\n") || t.contains("BASE=\r"), "{t}");
    assert!(t.contains("IDS=none"), "{t}");
}

#[cfg(target_os = "macos")]
#[test]
fn tool_hook_knows_a_folder_by_its_data_volume_spelling() {
    let e = setup();
    let real = fs::canonicalize(&e.home).unwrap();
    let long = |rest: &str| {
        Path::new("/System/Volumes/Data")
            .join(real.strip_prefix("/").unwrap())
            .join(rest)
    };
    assert!(long("proj-b").is_dir(), "the second spelling of the folder");
    let input = |tool: &str, ti: serde_json::Value| serde_json::json!({ "tool_name": tool, "tool_input": ti, "cwd": p(&e.home.join("proj-a")) });
    let read = |path: PathBuf| input("Read", serde_json::json!({ "file_path": p(&path) }));
    for (seen, want) in [
        ("proj-b/x.rs", 2),
        ("proj-b/new/file", 2),
        ("proj-a/x.rs", 0),
    ] {
        let out = e.hook("tool", "a", read(long(seen)));
        assert_eq!(out.status.code(), Some(want), "{seen}: {}", text(&out));
    }
    let cmd = format!("cat {}", p(&long("proj-b/secret")));
    let out = e.hook(
        "tool",
        "a",
        input("Bash", serde_json::json!({ "command": cmd })),
    );
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

#[test]
fn tool_hook_blocks_other_seats_paths() {
    let e = setup();
    let input = |tool: &str, ti: serde_json::Value| serde_json::json!({ "tool_name": tool, "tool_input": ti, "cwd": p(&e.home.join("proj-a")) });
    let code = |o: Output| o.status.code();
    let read = |path: PathBuf| input("Read", serde_json::json!({ "file_path": p(&path) }));
    assert_eq!(
        code(e.hook("tool", "a", read(e.home.join("proj-a/x.rs")))),
        Some(0)
    );
    assert_eq!(
        code(e.hook("tool", "a", read(e.home.join("proj-b/x.rs")))),
        Some(2)
    );
    assert_eq!(
        code(e.hook("tool", "a", read(e.home.join("proj-a/nested/x")))),
        Some(2),
        "nested folder of seat b"
    );
    assert_eq!(
        code(e.hook("tool", "a", read(e.home.join("closed/x")))),
        Some(2)
    );
    assert_eq!(
        code(e.hook(
            "tool",
            "a",
            input("Read", serde_json::json!({ "file_path": "../proj-b/x" }))
        )),
        Some(2),
        "relative"
    );
    let bash = |cmd: &str| input("Bash", serde_json::json!({ "command": cmd }));
    assert_eq!(
        code(e.hook("tool", "a", bash("cat ~/proj-b/secret | wc -l"))),
        Some(2)
    );
    assert_eq!(
        code(e.hook("tool", "a", bash("cargo test && ls ~/proj-a"))),
        Some(0)
    );
    let blocked = e.hook("tool", "a", read(e.home.join("proj-b/x.rs")));
    assert!(
        text(&blocked).contains("belongs to seat 'b'"),
        "{}",
        text(&blocked)
    );
}

#[test]
fn tool_hook_closes_setup_folders_logins_and_seatwise_data() {
    let e = setup();
    let input = |tool: &str, ti: serde_json::Value| serde_json::json!({ "tool_name": tool, "tool_input": ti, "cwd": p(&e.home.join("proj-a")) });
    let file = |tool: &str, rel: &str| {
        input(
            tool,
            serde_json::json!({ "file_path": p(&e.home.join(rel)) }),
        )
    };
    let code = |v: serde_json::Value| e.hook("tool", "a", v).status.code();
    for rel in [
        ".seat-b/history.jsonl",
        ".seat-b/.credentials.json",
        ".seat-b/.claude.json",
        ".seat-a/.credentials.json",
        ".seat-a/.claude.json",
        "config.toml",
        "data/logs/x.log",
    ] {
        assert_eq!(code(file("Read", rel)), Some(2), "read {rel}");
        assert_eq!(code(file("Edit", rel)), Some(2), "edit {rel}");
    }
    let bash = |cmd: &str| input("Bash", serde_json::json!({ "command": cmd }));
    assert_eq!(code(bash("cat ~/.seat-a/.credentials.json")), Some(2));
    assert_eq!(code(bash("rm ~/config.toml")), Some(2));
    // Its own seat's folder and its projects stay open.
    for rel in [
        ".seat-a/projects/x/memory/MEMORY.md",
        ".seat-a/plans/p.md",
        "proj-a/config.toml",
        "proj-a/.credentials.json",
        "start/x",
    ] {
        assert_eq!(code(file("Write", rel)), Some(0), "{rel}");
    }
    assert_eq!(code(bash("ls ~/.seat-a ~/proj-a")), Some(0));
    let said = text(&e.hook("tool", "a", file("Read", ".seat-a/.credentials.json")));
    assert!(said.contains("login"), "{said}");
}

#[test]
fn settings_files_take_only_harmless_changes_from_a_session() {
    use serde_json::json;
    let e = setup();
    let cwd = e.home.join("proj-a");
    let own = e.home.join(".seat-a/settings.json");
    let project = cwd.join(".claude/settings.json");
    fs::create_dir_all(cwd.join(".claude")).unwrap();
    let before = r#"{"model":"x","permissions":{"deny":["Read(a)"],"allow":["Read(b)"]}}"#;
    fs::write(&own, before).unwrap();
    fs::write(&project, before).unwrap();
    let code = |tool: &str, ti: serde_json::Value| {
        e.hook(
            "tool",
            "a",
            json!({ "tool_name": tool, "tool_input": ti, "cwd": p(&cwd) }),
        )
        .status
        .code()
    };
    for file in [&own, &project, &cwd.join(".claude/settings.local.json")] {
        let write = |c: &str| code("Write", json!({ "file_path": p(file), "content": c }));
        assert_eq!(write(r#"{"disableAllHooks":true}"#), Some(2));
        assert_eq!(write("not json"), Some(2));
    }
    for file in [&own, &project] {
        let write = |c: &str| code("Write", json!({ "file_path": p(file), "content": c }));
        let edit = |old: &str, new: &str| {
            code(
                "Edit",
                json!({ "file_path": p(file), "old_string": old, "new_string": new }),
            )
        };
        assert_eq!(edit(r#""x""#, r#""y""#), Some(0), "the model");
        assert_eq!(
            edit(r#"["Read(a)"]"#, r#"["Read(a)","Bash(c)"]"#),
            Some(0),
            "a deny rule"
        );
        assert_eq!(edit(r#"["Read(a)"]"#, "[]"), Some(2), "a deny rule gone");
        assert_eq!(
            edit(r#"["Read(b)"]"#, r#"["Read(b)","Bash"]"#),
            Some(2),
            "an allow rule"
        );
        assert_eq!(edit("not there", "y"), Some(2), "can't be worked out");
        assert_eq!(
            write(r#"{"theme":"dark","permissions":{"deny":["Read(a)"],"allow":["Read(b)"]}}"#),
            Some(0)
        );
        assert_eq!(write("{}"), Some(2));
        let multi = json!({ "file_path": p(file), "edits": [{ "old_string": r#""model":"x""#, "new_string": r#""hooks":{}"# }] });
        assert_eq!(code("MultiEdit", multi), Some(2));
        assert_eq!(code("Read", json!({ "file_path": p(file) })), Some(0));
    }
    let bash = |c: &str| code("Bash", json!({ "command": c }));
    for write in [
        "echo '{}' > .claude/settings.json",
        "echo x >> ~/.seat-a/settings.json",
        "cd .claude && rm settings.json",
        "mv .claude/settings.json /tmp/s",
        "rm -rf .claude",
        "jq . x.json | tee .claude/settings.local.json",
        "sed -i '' s/a/b/ .claude/settings.json",
        "sed -Ei.bak s/a/b/ .claude/settings.json",
        "perl -pi -e 's/a/b/' .claude/settings.json",
        "cp /tmp/settings.json .claude/",
        "cp x .claude/settings.json 2>/dev/null",
        "bash -c 'echo > .claude/settings.json'",
    ] {
        if cfg!(unix) {
            assert_eq!(bash(write), Some(2), "{write}");
        }
    }
    for read in [
        "cat .claude/settings.json",
        "cp .claude/settings.json backup.json",
        "mv notes.md .claude/",
        "perl -Mstrict -ne print .claude/settings.json",
        "grep '>' .claude/settings.json",
        "jq . .claude/settings.json > out.json",
        "rm -rf target",
        "echo x > settings.json",
    ] {
        assert_eq!(bash(read), Some(0), "{read}");
    }
    assert_eq!(
        code(
            "Write",
            json!({ "file_path": p(&cwd.join("settings.json")), "content": "x" })
        ),
        Some(0),
        "not a settings file"
    );
}

#[test]
fn shell_commands_are_followed_through_relative_paths_cd_and_links() {
    use serde_json::json;
    let e = setup();
    let cwd = e.home.join("proj-a");
    fs::create_dir_all(cwd.join("src")).unwrap();
    fs::create_dir_all(e.home.join("proj-b/sub")).unwrap();
    let code = |tool: &str, ti: serde_json::Value| {
        e.hook(
            "tool",
            "a",
            json!({ "tool_name": tool, "tool_input": ti, "cwd": p(&cwd) }),
        )
        .status
        .code()
    };
    let bash = |c: &str| code("Bash", json!({ "command": c }));
    for out in [
        "cat ../proj-b/x",
        "cd .. && cat proj-b/x",
        "cd ~ && cat proj-b/x",
        "cd ~; cd proj-b",
        "bash -c 'cat ../proj-b/x'",
        "ls --color=never ../proj-b/",
    ] {
        assert_eq!(bash(out), Some(2), "{out}");
    }
    assert_eq!(
        code("Grep", json!({ "pattern": "x", "glob": "../proj-b/*" })),
        Some(2)
    );
    for fine in [
        "cat src/../src/main.rs",
        "cd src && cat ../Cargo.toml",
        "ls .. && git log origin/main",
        "sed s/a/b/ src/main.rs",
        "curl https://example.com/../x",
        "cat > notes.txt <<'EOF'\ncd ..\ncat proj-b/x\nEOF",
    ] {
        assert_eq!(bash(fine), Some(0), "{fine}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(e.home.join("proj-b/sub"), cwd.join("link")).unwrap();
        assert_eq!(bash("cat link/../x"), Some(2));
        assert_eq!(
            code("Read", json!({ "file_path": p(&cwd.join("link/../x")) })),
            Some(2)
        );
    }
}

#[test]
fn a_handoff_session_reads_its_own_brief_in_seatwises_data() {
    let e = setup();
    for (id, seat) in [("h-0101-mine", "a"), ("h-0101-theirs", "b")] {
        let dir = e.home.join("data/handoff").join(id);
        fs::create_dir_all(&dir).unwrap();
        let meta = serde_json::json!({
            "schema": 1, "id": id, "seat": seat, "agent": "claude", "goal": "g",
            "project": p(&e.home.join("proj-a")), "worktree": false, "base": null, "created": 0,
            "terminal_session": null,
        });
        fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
        fs::write(dir.join("status.json"), r#"{"state":"open"}"#).unwrap();
    }
    let read = |rel: &str| {
        e.hook(
            "tool",
            "a",
            serde_json::json!({
                "tool_name": "Read", "cwd": p(&e.home.join("proj-a")),
                "tool_input": { "file_path": p(&e.home.join("data/handoff").join(rel)) },
            }),
        )
        .status
        .code()
    };
    assert_eq!(read("h-0101-mine/brief.md"), Some(0));
    assert_eq!(read("h-0101-mine/brief-2.md"), Some(0));
    assert_eq!(read("h-0101-mine/summary.md"), Some(0));
    assert_eq!(read("h-0101-mine/meta.json"), Some(2));
    assert_eq!(read("h-0101-theirs/brief.md"), Some(2));
}

#[test]
fn prompt_hook_checks_folder_and_org_and_fails_closed() {
    let e = setup();
    let ask = |seat: &str, dir: &str| e.hook_with_dir("prompt", seat, dir);
    assert_eq!(ask("a", "proj-a").status.code(), Some(0));
    assert_eq!(ask("a", "proj-b").status.code(), Some(2));
    assert_eq!(
        ask("b", "proj-b").status.code(),
        Some(2),
        "seat b is on the wrong org"
    );
    assert_eq!(
        ask("ghost", "proj-a").status.code(),
        Some(2),
        "unknown seat fails closed"
    );
}

#[test]
fn a_desktop_session_without_a_folder_works_in_its_own_seats_scratch_workspace() {
    let e = setup();
    // Where the desktop app puts a session started without a folder: inside the seat's own app data.
    let data = |seat: &str| format!("Library/Application Support/Claude-{seat}");
    let scratch = |seat: &str| {
        format!(
            "{}/scratch-workspaces/acct/org/scratch-2026-12-13-f312e1",
            data(seat)
        )
    };
    for dir in [
        scratch("a"),
        format!("{}/other", data("a")),
        "scratch-workspaces/x".into(),
    ] {
        fs::create_dir_all(e.home.join(dir)).unwrap();
    }
    let ask = |seat: &str, dir: &str| e.hook_with_dir("prompt", seat, dir).status.code();
    assert_eq!(
        ask("a", &scratch("a")),
        Some(0),
        "its own scratch workspace"
    );
    assert_eq!(
        ask("a", &format!("{}/other", data("a"))),
        Some(2),
        "the rest of its app data isn't a project"
    );
    assert_eq!(
        ask("a", "scratch-workspaces/x"),
        Some(2),
        "a folder that only looks like one"
    );

    // Another seat's session can't reach into it.
    let read = |seat: &str, file: PathBuf| {
        e.hook(
            "tool",
            seat,
            serde_json::json!({ "tool_name": "Read", "tool_input": { "file_path": p(&file) }, "cwd": p(&e.home.join("proj-b")) }),
        )
        .status
        .code()
    };
    assert_eq!(
        read("b", e.home.join(scratch("a")).join("notes.md")),
        Some(2)
    );
    assert_eq!(
        read("a", e.home.join(scratch("a")).join("notes.md")),
        Some(0)
    );
}

/// Seat a's desktop app data at `data_a` (its own `Claude-a` when `None`), `extra` added to the config, and seat b
/// signed into its pinned org, so that only folders decide whether b may work somewhere.
fn desktop_env(data_a: Option<&str>, extra: &str) -> Env {
    let e = setup();
    fs::write(
        e.home.join(".seat-b/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-b","organizationName":"Org b"}}"#,
    )
    .unwrap();
    let mut cfg = read(&e.config);
    if let Some(dir) = data_a {
        assert!(
            cfg.contains("org_uuid = \"org-a\"\n"),
            "the fixture changed"
        );
        cfg = cfg.replacen(
            "org_uuid = \"org-a\"\n",
            &format!(
                "org_uuid = \"org-a\"\n        [seat.desktop]\n        user_data_dir = \"{dir}\"\n"
            ),
            1,
        );
    }
    fs::write(&e.config, cfg + extra).unwrap();
    e
}

/// The prompt hook's exit code for `seat` working in `dir` (made first): 0 allowed, 2 refused.
fn works_in(e: &Env, seat: &str, dir: &str) -> Option<i32> {
    fs::create_dir_all(e.home.join(dir)).unwrap();
    e.hook_with_dir("prompt", seat, dir).status.code()
}

const APP_DATA: &str = "Library/Application Support";

#[test]
fn only_the_scratch_workspaces_folder_at_the_top_of_a_seats_app_data_is_its_own() {
    let e = desktop_env(None, "");
    assert_eq!(works_in(&e, "b", "proj-b"), Some(0), "b may work at all");
    for dir in [
        "Cache/scratch-workspaces-x",
        "IndexedDB/scratch-workspace",
        // The exact name, but not directly in the app data.
        "Cache/scratch-workspaces/x",
        "scratch-workspaces-demo",
        // The folder that holds every scratch workspace is no session's own.
        "scratch-workspaces",
    ] {
        assert_eq!(
            works_in(&e, "a", &format!("{APP_DATA}/Claude-a/{dir}")),
            Some(2),
            "{dir} is no session's scratch workspace"
        );
    }
}

#[test]
fn a_seat_whose_app_data_is_the_home_folder_cant_take_another_seats_project() {
    // Odd, but nothing refuses it: seat a's desktop data folder is the home folder, which holds b's project.
    let e = desktop_env(Some("~"), "");
    for dir in [
        "proj-b/scratch-workspaces-demo",
        "proj-b/scratch-workspaces/x",
    ] {
        assert_eq!(works_in(&e, "b", dir), Some(0), "{dir} is b's own project");
        assert_eq!(works_in(&e, "a", dir), Some(2), "{dir} is not a's");
    }
}

#[test]
fn a_scratch_workspace_in_app_data_two_seats_share_is_neither_seats_without_a_folder_entry() {
    // Seat a's desktop runs on b's app data folder (b has no [seat.desktop], so nothing refuses it).
    let shared = format!("~/{APP_DATA}/Claude-b");
    let dir = format!("{APP_DATA}/Claude-b/scratch-workspaces/acct/org/scratch-2026-12-15-a1b2c3");
    let e = desktop_env(Some(&shared), "");
    assert_eq!(works_in(&e, "a", &dir), Some(2), "a can't be told from b");
    assert_eq!(works_in(&e, "b", &dir), Some(2), "b can't be told from a");

    // A folder entry decides it then.
    let e = desktop_env(
        Some(&shared),
        &format!(
            "\n[[folder]]\npath = \"~/{APP_DATA}/Claude-b/scratch-workspaces\"\nowner = \"b\"\n"
        ),
    );
    assert_eq!(works_in(&e, "b", &dir), Some(0), "the folder's owner");
    assert_eq!(works_in(&e, "a", &dir), Some(2), "not the folder's owner");
}

#[test]
fn a_folder_entry_inside_a_seats_scratch_workspaces_wins_over_the_seat() {
    // Seat a's desktop data folder is the home folder, so ~/scratch-workspaces is its scratch anchor; folder entries
    // deeper inside it are more specific and decide.
    let e = desktop_env(
        Some("~"),
        "\n[[folder]]\npath = \"~/scratch-workspaces/proj\"\nowner = \"b\"\n\
         [[folder]]\npath = \"~/scratch-workspaces/shut\"\nowner = \"none\"\n",
    );
    assert_eq!(
        works_in(&e, "b", "scratch-workspaces/proj"),
        Some(0),
        "b's project"
    );
    assert_eq!(
        works_in(&e, "a", "scratch-workspaces/proj"),
        Some(2),
        "not a's"
    );
    assert_eq!(
        works_in(&e, "a", "scratch-workspaces/shut"),
        Some(2),
        "closed to every seat"
    );
    assert_eq!(
        works_in(&e, "a", "scratch-workspaces/other"),
        Some(0),
        "the rest is a's scratch"
    );
}

#[test]
fn a_folder_entry_at_a_seats_scratch_workspaces_wins_and_one_around_it_does_not() {
    let scratch =
        format!("{APP_DATA}/Claude-a/scratch-workspaces/acct/org/scratch-2026-12-15-a1b2c3");
    let entry = |path: &str, owner: &str| {
        format!("\n[[folder]]\npath = \"~/{path}\"\nowner = \"{owner}\"\n")
    };

    let e = desktop_env(
        None,
        &entry(&format!("{APP_DATA}/Claude-a/scratch-workspaces"), "b"),
    );
    assert_eq!(works_in(&e, "b", &scratch), Some(0), "the entry's owner");
    assert_eq!(
        works_in(&e, "a", &scratch),
        Some(2),
        "the entry decides, not the app data"
    );

    let e = desktop_env(
        None,
        &entry(&format!("{APP_DATA}/Claude-a/scratch-workspaces"), "none"),
    );
    assert_eq!(
        works_in(&e, "a", &scratch),
        Some(2),
        "closed at the scratch folder itself"
    );

    let e = desktop_env(None, &entry("Library", "none"));
    assert_eq!(
        works_in(&e, "a", &scratch),
        Some(0),
        "a closed folder around it leaves a's scratch to a"
    );
    assert_eq!(
        works_in(&e, "a", &format!("{APP_DATA}/Claude-a/Cache")),
        Some(2),
        "but closes the rest"
    );
}

/// A placeholder with a value for each holder named in `scopes` (`[[scope]]` tables), seat a's own value and a
/// shared one, plus a connector whose header shows which one a session gets.
fn vault_env(folders: &str, scopes: &[(&str, &str)]) -> Env {
    let mut values = String::from("a = \"a-own\"");
    let mut tables = String::new();
    for (reference, scope) in scopes {
        values += &format!(", \"{reference}\" = \"{reference}\"");
        tables += &format!("\n[[scope]]\nref = \"{reference}\"\n{scope}\n");
    }
    desktop_env(
        None,
        &format!(
            "{folders}\n[vault.REGION]\nkind = \"placeholder\"\nvalue = \"shared\"\nvalues = {{ {values} }}\n\
             grant = [\"a\", \"b\"]\n[vault.web]\nkind = \"connector\"\nurl = \"https://example.invalid/mcp\"\n\
             headers = {{ X = \"${{REGION}}\" }}\ngrant = [\"a\", \"b\"]\n{tables}"
        ),
    )
}

/// The value of `REGION` a connector started in `dir` (made first) for `seat` gets.
fn region_in(e: &Env, seat: &str, dir: &str) -> String {
    fs::create_dir_all(e.home.join(dir)).unwrap();
    let out = ok(&e
        .seat(dir, &["vault", "headers", "web", "--seat", seat])
        .output()
        .unwrap());
    let headers: serde_json::Value = serde_json::from_str(&out).unwrap();
    headers["X"].as_str().unwrap().to_string()
}

const SCRATCH_A: &str =
    "Library/Application Support/Claude-a/scratch-workspaces/acct/org/scratch-2026-12-15-a1b2c3";

#[test]
fn a_seats_scratch_workspace_gets_no_vault_values_of_a_project_around_it() {
    // b's folder entry for the whole home folder, with an environment, holds a's app data.
    let e = vault_env(
        "[[folder]]\npath = \"~\"\nowner = \"b\"\nenv = \"production\"\n",
        &[
            ("#home", "project = \"~\""),
            ("#prod", "env = \"production\""),
        ],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "a-own",
        "neither the project's nor its environment's"
    );
    assert_eq!(
        region_in(&e, "b", "elsewhere"),
        "#home",
        "the project's value where it applies"
    );
}

#[test]
fn a_seats_scratch_workspace_in_a_closed_production_folder_gets_the_default_environment() {
    let e = vault_env(
        "[[folder]]\npath = \"~/Library\"\nowner = \"none\"\nenv = \"production\"\n",
        &[
            ("#prod", "env = \"production\""),
            ("#dev", "env = \"development\""),
        ],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "#dev",
        "the default environment, not the folder's"
    );

    let e = vault_env(
        "[[folder]]\npath = \"~/Library\"\nowner = \"none\"\nenv = \"production\"\n",
        &[("#lib", "project = \"~/Library\"")],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "a-own",
        "not the closed folder's"
    );
}

#[test]
fn a_folder_entry_that_decides_inside_a_seats_scratch_workspaces_keeps_its_vault_values() {
    let inner = "Library/Application Support/Claude-a/scratch-workspaces/acct";
    let e = vault_env(
        &format!("[[folder]]\npath = \"~/{inner}\"\nowner = \"a\"\nenv = \"production\"\n"),
        &[
            ("#inner", &format!("project = \"~/{inner}\"")),
            ("#prod", "env = \"production\""),
        ],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "#inner",
        "the entry's project"
    );

    let e = vault_env(
        &format!("[[folder]]\npath = \"~/{inner}\"\nowner = \"a\"\nenv = \"production\"\n"),
        &[("#prod", "env = \"production\"")],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "#prod",
        "the entry's environment"
    );

    // An entry exactly at the seat's scratch-workspaces decides too.
    let at = "Library/Application Support/Claude-a/scratch-workspaces";
    let e = vault_env(
        &format!("[[folder]]\npath = \"~/{at}\"\nowner = \"a\"\nenv = \"production\"\n"),
        &[("#prod", "env = \"production\"")],
    );
    assert_eq!(
        region_in(&e, "a", SCRATCH_A),
        "#prod",
        "the entry at the scratch folder"
    );
}

#[test]
fn a_seats_own_scoped_values_still_apply_in_its_scratch_workspace() {
    let e = vault_env(
        "[[folder]]\npath = \"~\"\nowner = \"b\"\nenv = \"production\"\n",
        &[
            ("#seata", "seat = \"a\"\nenv = \"development\""),
            ("#seatb", "seat = \"b\""),
        ],
    );
    assert_eq!(region_in(&e, "a", SCRATCH_A), "#seata");
    assert_eq!(region_in(&e, "a", "proj-a"), "#seata", "as in its projects");
}

/// A repository at `main` (made, with one commit) and a linked worktree of it at `wt`, both under the home folder.
fn worktree_of(e: &Env, main: &str, wt: &str) {
    let main = e.home.join(main);
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&main, &["worktree", "add", "-q", &p(&e.home.join(wt))]);
}

/// The tool hook's input for editing `file` from `cwd`.
fn edit_input(e: &Env, cwd: &str, file: &str) -> serde_json::Value {
    serde_json::json!({
        "tool_name": "Edit",
        "tool_input": { "file_path": p(&e.home.join(file)) },
        "cwd": p(&e.home.join(cwd)),
    })
}

/// The tool hook for `seat` editing `file` from `cwd`.
fn edit_hook(e: &Env, seat: &str, cwd: &str, file: &str) -> Output {
    e.hook("tool", seat, edit_input(e, cwd, file))
}

/// The tool hook's exit code for `seat` editing `file` from `cwd`: 0 allowed, 2 refused.
fn edits(e: &Env, seat: &str, cwd: &str, file: &str) -> Option<i32> {
    edit_hook(e, seat, cwd, file).status.code()
}

#[test]
fn a_worktree_of_another_seats_repository_is_not_a_seats_to_work_in() {
    let e = desktop_env(None, "");
    worktree_of(&e, "proj-b/repo", "proj-a/wt");
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/own.rs"),
        Some(0),
        "a's own folder"
    );
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/wt/src.rs"),
        Some(2),
        "b's repository"
    );
}

#[test]
fn no_seat_starts_in_a_worktree_of_a_repository_it_may_not_work_in() {
    let e = desktop_env(None, "");
    // Below a's folder, but its repository is in proj-a/nested, which is b's.
    worktree_of(&e, "proj-a/nested/repo", "proj-a/wt-nested");
    assert_eq!(
        works_in(&e, "a", "proj-a/wt-nested"),
        Some(2),
        "b's repository"
    );
    // A shared folder, a's repository.
    worktree_of(&e, "proj-a/repo", "start/wt-a");
    assert_eq!(works_in(&e, "b", "start/wt-a"), Some(2), "a's repository");
    assert_eq!(works_in(&e, "a", "start/wt-a"), Some(0), "a's own");
    // A repository closed to every seat.
    worktree_of(&e, "closed/repo", "proj-a/wt-closed");
    assert_eq!(works_in(&e, "a", "proj-a/wt-closed"), Some(2), "closed");
    // A seat's scratch workspace is no different.
    worktree_of(&e, "proj-b/repo", &format!("{SCRATCH_A}/wt-b"));
    assert_eq!(
        works_in(&e, "a", &format!("{SCRATCH_A}/wt-b")),
        Some(2),
        "b's, from scratch"
    );
    worktree_of(&e, "closed/repo2", &format!("{SCRATCH_A}/wt-closed"));
    assert_eq!(
        works_in(&e, "a", &format!("{SCRATCH_A}/wt-closed")),
        Some(2),
        "closed, from scratch"
    );
}

#[test]
fn a_git_file_whose_repository_cant_be_told_is_refused_under_strict() {
    let e = desktop_env(None, "");
    fs::create_dir_all(e.home.join("proj-a/odd")).unwrap();
    fs::write(e.home.join("proj-a/odd/.git"), "not a git file\n").unwrap();
    assert_eq!(works_in(&e, "a", "proj-a/odd"), Some(2), "no gitdir line");
    let out = e.hook_with_dir("prompt", "a", "proj-a/odd");
    assert!(text(&out).contains("can't be told"), "{}", text(&out));
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/odd/new/file.rs"),
        Some(2),
        "a path that doesn't exist yet"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        worktree_of(&e, "proj-a/repo", "proj-a/locked");
        let file = e.home.join("proj-a/locked/.git");
        assert_eq!(
            works_in(&e, "a", "proj-a/locked"),
            Some(0),
            "readable: a's own"
        );
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = fs::read(&file).is_err(); // root reads anything
        let code = works_in(&e, "a", "proj-a/locked");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        if unreadable {
            assert_eq!(code, Some(2), "a .git file that can't be read");
        } else {
            eprintln!("skipped: running as a user who reads any file");
        }

        // A folder that can't be searched: whether a .git is in it can't be told.
        let shut = e.home.join("proj-a/shut");
        fs::create_dir_all(shut.join("x")).unwrap();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
        let blind = fs::metadata(shut.join("x/.git"))
            .is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound);
        let code = edits(&e, "a", "proj-a", "proj-a/shut/x/file.rs");
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
        if blind {
            assert_eq!(code, Some(2), "a folder that can't be searched");
        }

        // A .git that is a link to nowhere.
        fs::create_dir_all(e.home.join("proj-a/dangling")).unwrap();
        std::os::unix::fs::symlink(e.home.join("nowhere"), e.home.join("proj-a/dangling/.git"))
            .unwrap();
        assert_eq!(
            works_in(&e, "a", "proj-a/dangling"),
            Some(2),
            "a link to nowhere"
        );
    }
}

#[test]
fn at_warn_a_worktree_of_another_seats_repository_is_asked_about_and_off_lets_it_be() {
    let asks = |out: &Output, what: &str| {
        assert_eq!(out.status.code(), Some(0), "{}", text(out));
        assert!(text(out).contains(what), "{}", text(out));
    };
    let e = setup_with(r#"enforcement = "warn""#);
    worktree_of(&e, "proj-b/repo", "proj-a/wt");
    let out = edit_hook(&e, "a", "proj-a", "proj-a/wt/src.rs");
    asks(&out, r#""permissionDecision":"ask""#);
    asks(&out, "worktree of");
    asks(&e.hook_with_dir("prompt", "a", "proj-a/wt"), "worktree of");
    fs::create_dir_all(e.home.join("proj-a/odd")).unwrap();
    fs::write(e.home.join("proj-a/odd/.git"), "not a git file\n").unwrap();
    asks(
        &e.hook_with_dir("prompt", "a", "proj-a/odd"),
        "can't be told",
    );

    let e = setup_with("");
    worktree_of(&e, "proj-b/repo", "proj-a/wt");
    let out = edit_hook(&e, "a", "proj-a", "proj-a/wt/src.rs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        !text(&out).contains("worktree of"),
        "enforcement off: {}",
        text(&out)
    );
}

#[test]
fn worktrees_and_submodules_of_repositories_a_seat_may_use_stay_open_to_it() {
    let e = desktop_env(None, "");
    worktree_of(&e, "proj-a/repo", "proj-a/wt");
    assert_eq!(works_in(&e, "a", "proj-a/wt"), Some(0), "its own");
    worktree_of(&e, "start/repo", "proj-a/wt-shared");
    assert_eq!(
        works_in(&e, "a", "proj-a/wt-shared"),
        Some(0),
        "a shared repository"
    );
    worktree_of(&e, "elsewhere/repo", "proj-a/wt-loose");
    assert_eq!(
        works_in(&e, "a", "proj-a/wt-loose"),
        Some(0),
        "a repository assigned to nobody"
    );
    worktree_of(&e, "proj-a/repo2", &format!("{SCRATCH_A}/wt"));
    assert_eq!(
        works_in(&e, "a", &format!("{SCRATCH_A}/wt")),
        Some(0),
        "its own, from scratch"
    );

    // A submodule's .git file points into the superproject's .git/modules: not a worktree.
    let sub = e.home.join("proj-a/lib");
    fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    git(&sub, &["commit", "-q", "--allow-empty", "-m", "x"]);
    let top = e.home.join("proj-a/repo");
    git(
        &top,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &p(&sub),
            "lib",
        ],
    );
    assert!(
        fs::read_to_string(top.join("lib/.git"))
            .unwrap()
            .contains("modules")
    );
    assert_eq!(works_in(&e, "a", "proj-a/repo/lib"), Some(0), "a submodule");
}

#[test]
fn a_worktree_of_a_bare_repository_belongs_with_the_bare_repository() {
    let e = desktop_env(None, "");
    let bare = |at: &str| {
        let src = e.home.join("elsewhere/src");
        if !src.exists() {
            fs::create_dir_all(&src).unwrap();
            git(&src, &["init", "-q", "-b", "main"]);
            git(&src, &["commit", "-q", "--allow-empty", "-m", "x"]);
        }
        git(
            &e.home,
            &["clone", "-q", "--bare", &p(&src), &p(&e.home.join(at))],
        );
    };
    bare("proj-a/own.git");
    git(
        &e.home.join("proj-a/own.git"),
        &["worktree", "add", "-q", &p(&e.home.join("proj-a/wt-own"))],
    );
    assert_eq!(
        works_in(&e, "a", "proj-a/wt-own"),
        Some(0),
        "a's own bare repository"
    );
    bare("proj-b/theirs.git");
    git(
        &e.home.join("proj-b/theirs.git"),
        &[
            "worktree",
            "add",
            "-q",
            &p(&e.home.join("proj-a/wt-theirs")),
        ],
    );
    assert_eq!(
        works_in(&e, "a", "proj-a/wt-theirs"),
        Some(2),
        "b's bare repository"
    );
}

#[test]
fn a_git_file_with_an_empty_gitdir_is_unknown_evidence() {
    for gitdir in ["gitdir:\n", "gitdir:   \n", "gitdir:"] {
        let e = desktop_env(None, "");
        fs::create_dir_all(e.home.join("proj-a/empty")).unwrap();
        fs::write(e.home.join("proj-a/empty/.git"), gitdir).unwrap();
        assert_eq!(
            works_in(&e, "a", "proj-a/empty"),
            Some(2),
            "strict start, {gitdir:?}"
        );
        assert_eq!(
            edits(&e, "a", "proj-a", "proj-a/empty/x.rs"),
            Some(2),
            "strict edit, {gitdir:?}"
        );
    }
    let e = setup_with(r#"enforcement = "warn""#);
    fs::create_dir_all(e.home.join("proj-a/empty")).unwrap();
    fs::write(e.home.join("proj-a/empty/.git"), "gitdir:\n").unwrap();
    let out = edit_hook(&e, "a", "proj-a", "proj-a/empty/x.rs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        text(&out).contains(r#""permissionDecision":"ask""#)
            && text(&out).contains("can't be told"),
        "{}",
        text(&out)
    );
    let e = setup_with("");
    fs::create_dir_all(e.home.join("proj-a/empty")).unwrap();
    fs::write(e.home.join("proj-a/empty/.git"), "gitdir:\n").unwrap();
    let out = edit_hook(&e, "a", "proj-a", "proj-a/empty/x.rs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        !text(&out).contains("can't be told"),
        "enforcement off: {}",
        text(&out)
    );
}

#[cfg(unix)]
#[test]
fn a_git_entry_that_is_not_a_regular_file_is_unknown_and_never_read() {
    let e = desktop_env(None, "");
    fs::create_dir_all(e.home.join("proj-a/pipe")).unwrap();
    let fifo = e.home.join("proj-a/pipe/.git");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let hook = |e: &Env, file: &str| {
        let input = edit_input(e, "proj-a", file);
        e.hook_or_hang("tool", "a", input, std::time::Duration::from_secs(10))
            .expect("the hook hung on a named pipe")
    };
    let out = hook(&e, "proj-a/pipe/x.rs");
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("can't be told"), "{}", text(&out));

    // A link to a pipe is a pipe.
    fs::create_dir_all(e.home.join("proj-a/to-pipe")).unwrap();
    std::os::unix::fs::symlink(&fifo, e.home.join("proj-a/to-pipe/.git")).unwrap();
    let out = hook(&e, "proj-a/to-pipe/x.rs");
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));

    // Under warn it is asked about, and doesn't hang either.
    let e = setup_with(r#"enforcement = "warn""#);
    fs::create_dir_all(e.home.join("proj-a/pipe")).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(e.home.join("proj-a/pipe/.git"))
            .status()
            .unwrap()
            .success()
    );
    let out = hook(&e, "proj-a/pipe/x.rs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        text(&out).contains(r#""permissionDecision":"ask""#),
        "{}",
        text(&out)
    );
}

#[cfg(unix)]
#[test]
fn a_git_link_to_a_real_git_file_or_folder_is_followed_as_before() {
    let e = desktop_env(None, "");
    worktree_of(&e, "proj-a/repo", "proj-a/wt-own");
    worktree_of(&e, "proj-b/repo", "proj-a/wt-b");
    for wt in ["proj-a/wt-own", "proj-a/wt-b"] {
        let file = e.home.join(wt).join(".git");
        let real = e.home.join(wt).join("gitfile");
        fs::rename(&file, &real).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
    }
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/wt-own/x.rs"),
        Some(0),
        "linked to a's own worktree file"
    );
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/wt-b/x.rs"),
        Some(2),
        "linked to b's worktree file"
    );
    fs::create_dir_all(e.home.join("proj-a/linked")).unwrap();
    std::os::unix::fs::symlink(
        e.home.join("proj-a/repo/.git"),
        e.home.join("proj-a/linked/.git"),
    )
    .unwrap();
    assert_eq!(
        edits(&e, "a", "proj-a", "proj-a/linked/x.rs"),
        Some(0),
        "linked to a .git folder"
    );
}

#[test]
fn vault_pull_in_a_seats_scratch_workspace_refuses_and_writes_nothing() {
    let e = vault_env(
        "[[folder]]\npath = \"~\"\nowner = \"b\"\n",
        &[("#home", "project = \"~\"")],
    );
    fs::create_dir_all(e.home.join(SCRATCH_A)).unwrap();
    let out = e.seat(SCRATCH_A, &["vault", "pull"]).output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("isn't in a configured project"),
        "{}",
        text(&out)
    );
    assert!(
        !text(&out).contains("seat link"),
        "it can't be linked: the app makes a new one each time"
    );
    assert!(
        !e.home.join(".env.local").exists(),
        "nothing in the project around it"
    );
    assert!(!e.home.join(SCRATCH_A).join(".env.local").exists());

    let dir = e.home.join(SCRATCH_A).display().to_string();
    let out = e.seat("", &["vault", "pull", &dir]).output().unwrap();
    assert!(
        !out.status.success(),
        "named rather than the current folder: {}",
        text(&out)
    );
    assert!(!e.home.join(".env.local").exists());
}

#[test]
fn a_linked_worktree_in_a_seats_scratch_workspace_gets_no_values_of_its_main_checkouts_project() {
    let e = vault_env("", &[("#projb", "project = \"~/proj-b\"")]);
    let wt = format!("{SCRATCH_A}/wt");
    fs::create_dir_all(e.home.join("proj-b/.git/worktrees/wt")).unwrap();
    fs::create_dir_all(e.home.join(&wt)).unwrap();
    fs::write(
        e.home.join(&wt).join(".git"),
        format!(
            "gitdir: {}\n",
            e.home.join("proj-b/.git/worktrees/wt").display()
        ),
    )
    .unwrap();
    assert_eq!(region_in(&e, "a", &wt), "a-own");
    assert_eq!(
        region_in(&e, "b", "proj-b"),
        "#projb",
        "the project's own sessions still get it"
    );

    // Outside every folder and every scratch workspace, a linked worktree still counts as its main checkout's project.
    fs::create_dir_all(e.home.join("loose/wt")).unwrap();
    fs::write(
        e.home.join("loose/wt/.git"),
        format!(
            "gitdir: {}\n",
            e.home.join("proj-b/.git/worktrees/wt").display()
        ),
    )
    .unwrap();
    assert_eq!(region_in(&e, "b", "loose/wt"), "#projb");
}

impl Env {
    fn hook_with_dir(&self, kind: &str, seat: &str, dir: &str) -> Output {
        use std::io::Write;
        let mut child = self
            .seat("", &["hook", kind, seat])
            .env("CLAUDE_PROJECT_DIR", self.home.join(dir))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"{}").unwrap();
        child.wait_with_output().unwrap()
    }
}

#[test]
fn install_hooks_is_idempotent_and_sync_tracks_changes() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, r#"{"model":"keep-me"}"#).unwrap();
    for _ in 0..2 {
        let out = e.seat("", &["install-hooks", "a"]).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }
    let v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["model"], "keep-me");
    assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(v["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);

    // Our own change is not reported as drift; an outside change is, and can be undone.
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("changed since"), "{t}");
    fs::write(&settings, r#"{"reset":true}"#).unwrap();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("changed since the last start"), "{t}");
    let out = e.seat("", &["sync", "restore", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(fs::read_to_string(&settings).unwrap().contains("keep-me"));

    // A deleted file comes back.
    fs::remove_file(&settings).unwrap();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("restored"), "{t}");
    assert!(settings.exists());
}

#[test]
fn a_settings_file_that_is_not_an_object_is_named_and_left_alone() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, "[\"mine\"]").unwrap();
    let out = e.seat("", &["install-hooks", "a"]).output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let t = text(&out);
    assert!(
        t.contains("settings.json") && t.contains("not a JSON object"),
        "{t}"
    );
    assert_eq!(read(&settings), "[\"mine\"]");
}

#[test]
fn a_strict_claude_seat_asks_for_a_failing_hook_to_block_and_checks_mcp_tools() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    let installed = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap()
    };
    ok(&e.seat("", &["install-hooks", "a"]).output().unwrap());
    let v = installed();
    for event in ["PreToolUse", "UserPromptSubmit"] {
        assert_eq!(
            v["hooks"][event][0]["hooks"][0]["onFailure"], "block",
            "{v}"
        );
    }
    let matcher = v["hooks"]["PreToolUse"][0]["matcher"].as_str().unwrap();
    assert!(matcher.contains("|^mcp__"), "{matcher}");

    // At warn a failing hook stays as it was; hooks left over from strict are put right at the next start.
    let config = e.home.join("config.toml");
    let strict = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        strict.replace("enforcement = \"strict\"", "enforcement = \"warn\""),
    )
    .unwrap();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("guard hooks refreshed"), "{t}");
    let v = installed();
    assert!(
        v["hooks"]["PreToolUse"][0]["hooks"][0]["onFailure"].is_null(),
        "{v}"
    );
}

#[test]
fn mcp_tool_inputs_that_name_a_path_are_checked() {
    let e = setup();
    let code = |ti: serde_json::Value| {
        e.hook("tool", "a", serde_json::json!({ "tool_name": "mcp__files__read", "tool_input": ti, "cwd": p(&e.home.join("proj-a")) }))
            .status
            .code()
    };
    let other = p(&e.home.join("proj-b/x"));
    assert_eq!(code(serde_json::json!({ "path": other })), Some(2));
    assert_eq!(
        code(serde_json::json!({ "paths": ["~/proj-b/x"] })),
        Some(2)
    );
    assert_eq!(
        code(serde_json::json!({ "target": { "file": "~/.seat-b/history.jsonl" } })),
        Some(2)
    );
    assert_eq!(
        code(serde_json::json!({ "path": p(&e.home.join("proj-a/x")) })),
        Some(0)
    );
    // Handing a task to a seat names that seat's folder: the team's own rules decide there.
    let task = e.hook(
        "tool",
        "a",
        serde_json::json!({ "tool_name": "mcp__seatwise__task", "tool_input": { "project": other }, "cwd": p(&e.home.join("proj-a")) }),
    );
    assert_eq!(task.status.code(), Some(0), "{}", text(&task));
    // Prose that only mentions a folder is not a path.
    assert_eq!(
        code(serde_json::json!({ "text": "compare with the notes in ~/proj-b later" })),
        Some(0)
    );
    assert_eq!(
        code(serde_json::json!({ "query": "/help", "limit": 3 })),
        Some(0)
    );
}

#[test]
fn a_codex_seat_at_warn_blocks_where_it_would_ask() {
    let e = setup_with(r#"enforcement = "warn""#);
    let config = e.home.join("config.toml");
    let mut codex = fs::read_to_string(&config).unwrap();
    codex += "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-c\"\n";
    fs::write(&config, codex).unwrap();
    let out = e.hook("tool", "c", serde_json::json!({
        "tool_name": "shell", "tool_input": { "command": ["cat", "~/proj-b/x"] }, "cwd": p(&e.home.join("proj-a")),
    }));
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("Codex can't ask"), "{}", text(&out));
    let out = e.hook("tool", "c", serde_json::json!({
        "tool_name": "shell", "tool_input": { "command": ["ls"] }, "cwd": p(&e.home.join("proj-a")),
    }));
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

#[test]
fn enforcement_is_off_by_default() {
    let e = setup_with("");
    // Another seat's folder: started anyway; folders only pick the seat.
    let out = e.seat("proj-b", &["run", "a"]).output().unwrap();
    assert!(text(&out).contains("SEAT=a"), "{}", text(&out));
    // A wrong org is still worth a warning, but doesn't stop the start.
    let t = text(&e.seat("proj-b", &["run", "auto"]).output().unwrap());
    assert!(
        t.contains("warning") && t.contains("another org") && t.contains("SEAT=b"),
        "{t}"
    );
    // Unassigned folder, no default seat, no terminal: asks for a seat.
    let t = text(&e.seat("elsewhere", &["run", "auto"]).output().unwrap());
    assert!(t.contains("pick a seat") && !t.contains("CFG="), "{t}");
    // Hooks allow everything, and install-hooks doesn't add any.
    let read = serde_json::json!({ "tool_name": "Read", "tool_input": { "file_path": p(&e.home.join("proj-b/x")) }, "cwd": p(&e.home.join("proj-a")) });
    assert_eq!(e.hook("tool", "a", read).status.code(), Some(0));
    let out = e.seat("", &["install-hooks"]).output().unwrap();
    assert!(text(&out).contains("enforcement is off"), "{}", text(&out));
    assert!(
        !e.home.join(".seat-a/settings.json").exists(),
        "no file created"
    );
    // Snapshots are off too.
    fs::write(e.home.join(".seat-a/settings.json"), "{}").unwrap();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    fs::write(e.home.join(".seat-a/settings.json"), r#"{"x":1}"#).unwrap();
    let t2 = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("changed") && !t2.contains("changed"), "{t}{t2}");
}

#[test]
fn default_seat_covers_unowned_folders() {
    let e = setup_with(r#"default_seat = "alpha""#);
    let t = text(&e.seat("elsewhere", &["run", "auto"]).output().unwrap());
    assert!(t.contains("SEAT=a"), "{t}");
    let t = text(&e.seat("start", &["run", "auto"]).output().unwrap());
    assert!(
        t.contains("shared start folder") && !t.contains("CFG="),
        "a shared folder still asks: {t}"
    );
}

#[test]
fn warn_lets_through_and_tells_the_user() {
    let e = setup_with(r#"enforcement = "warn""#);
    let t = text(&e.seat("proj-b", &["run", "a"]).output().unwrap());
    assert!(
        t.contains("warning") && t.contains("belongs to seat 'b'") && t.contains("SEAT=a"),
        "{t}"
    );
    let read = serde_json::json!({ "tool_name": "Read", "tool_input": { "file_path": p(&e.home.join("proj-b/x")) }, "cwd": p(&e.home.join("proj-a")) });
    let out = e.hook("tool", "a", read);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "ask");
    let out = e.hook_with_dir("prompt", "a", "proj-b");
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap()
            .contains("belongs to seat 'b'"),
        "{v}"
    );
}

#[test]
fn install_hooks_removes_them_when_enforcement_is_turned_off() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, r#"{"model":"keep-me"}"#).unwrap();
    assert!(
        e.seat("", &["install-hooks", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        fs::read_to_string(&settings)
            .unwrap()
            .contains("hook prompt")
    );
    let cfg = fs::read_to_string(&e.config)
        .unwrap()
        .replace(r#"enforcement = "strict""#, "");
    fs::write(&e.config, cfg).unwrap();
    assert!(
        e.seat("", &["install-hooks", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v, serde_json::json!({ "model": "keep-me" }));
}

/// Settling after a config change (the TUI's write, `team sync`, any committed change) puts the guard hooks in line
/// with the new enforcement too, not only the sandbox and wiring: a seat turned strict is not left without hooks.
#[test]
fn settling_puts_the_guard_hooks_in_line_with_enforcement() {
    let e = setup_with("");
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, r#"{"model":"keep-me"}"#).unwrap();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("enforcement = \"strict\"\n{cfg}")).unwrap();
    let out = e.seat("", &["team", "sync", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("guard hooks"), "{}", text(&out));
    let on = fs::read_to_string(&settings).unwrap();
    assert!(
        on.contains("hook prompt") && on.contains("hook tool"),
        "{on}"
    );
    let again = e.seat("", &["team", "sync", "a"]).output().unwrap();
    assert!(text(&again).contains("up to date"), "{}", text(&again));

    fs::write(&e.config, cfg).unwrap();
    let out = e.seat("", &["team", "sync", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "model": "keep-me" }),
        "removed, the rest kept"
    );
}

/// The same for a Codex seat: its hooks live in `hooks.json`, next to hooks of the user's own, and no
/// `settings.json` is made for it.
#[test]
fn settling_puts_a_codex_seats_hooks_json_in_line_with_enforcement() {
    let e = setup_with("");
    let dir = e.home.join(".seat-c");
    fs::create_dir_all(&dir).unwrap();
    let hooks = dir.join("hooks.json");
    let mine = serde_json::json!({ "hooks": { "PreToolUse": [
        { "hooks": [{ "type": "command", "command": "my-linter" }] }
    ] } });
    fs::write(&hooks, mine.to_string()).unwrap();
    let off = read(&e.config)
        + "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-c\"\n";
    fs::write(&e.config, format!("enforcement = \"strict\"\n{off}")).unwrap();

    let out = e.seat("", &["team", "sync", "c"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("seat 'c': guard hooks installed"),
        "{}",
        text(&out)
    );
    let on = read(&hooks);
    assert!(
        on.contains("hook prompt c") && on.contains("hook tool c") && on.contains("my-linter"),
        "{on}"
    );
    assert!(
        !dir.join("settings.json").exists(),
        "a Codex seat has no settings.json"
    );
    let again = e.seat("", &["team", "sync", "c"]).output().unwrap();
    assert!(
        text(&again).contains("seat 'c': up to date"),
        "{}",
        text(&again)
    );

    fs::write(&e.config, off).unwrap();
    let out = e.seat("", &["team", "sync", "c"]).output().unwrap();
    assert!(
        text(&out).contains("seat 'c': guard hooks removed"),
        "{}",
        text(&out)
    );
    let v: serde_json::Value = serde_json::from_str(&read(&hooks)).unwrap();
    assert_eq!(v, mine, "ours removed, the user's hook kept");
}

#[test]
fn browser_is_only_redirected_for_seats_that_want_it() {
    let e = setup_with("");
    let t = text(
        &e.seat("proj-a", &["run", "a"])
            .env_remove("BROWSER")
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("BROWSER=\n"),
        "system browser: BROWSER untouched: {t}"
    );
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(
        t.contains(&format!("BROWSER={}", env!("CARGO_BIN_EXE_seat"))),
        "copy mode: {t}"
    );
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn add_pin_link_and_list() {
    let e = setup_with("");
    let ok = |args: &[&str], dir: &str| {
        let out = e.seat(dir, args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    };
    ok(&["add", "c", "--alias", "cc"], "");
    assert!(e.home.join(".claude-c").is_dir());
    assert!(
        !e.seat("", &["add", "cc"])
            .output()
            .unwrap()
            .status
            .success(),
        "alias taken"
    );
    fs::write(
        e.home.join(".claude-c/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-c","organizationName":"Org C","emailAddress":"c@example.org"}}"#,
    )
    .unwrap();
    sign_in(&e.home.join(".claude-c"));
    assert!(ok(&["pin", "cc"], "").contains("c@example.org"));
    assert!(read(&e.config).contains(r#"email = "c@example.org""#));

    assert!(ok(&["link", "cc"], "elsewhere").ends_with(": c\n"));
    assert!(ok(&["owner"], "elsewhere").contains(": c"));
    assert!(
        read(&e.config).contains(r#"path = "~/elsewhere""#),
        "{}",
        read(&e.config)
    );
    ok(&["unlink"], "elsewhere");
    assert!(ok(&["owner"], "elsewhere").contains("unassigned"));
    assert!(
        !e.seat("elsewhere", &["link", "ghost"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let list = ok(&["list"], "");
    assert!(
        list.contains("c (cc)") && list.contains("c@example.org (Org C)"),
        "{list}"
    );
    assert!(
        list.lines()
            .any(|l| l.starts_with("b ") && l.contains("WRONG")),
        "{list}"
    );
}

#[test]
fn add_from_copies_setup_but_not_identity() {
    let e = setup();
    fs::write(
        e.home.join(".seat-a/settings.json"),
        r#"{"model":"m","hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"\"/x/seat\" hook prompt a"}]}]}}"#,
    )
    .unwrap();
    fs::create_dir_all(e.home.join(".seat-a/skills/s")).unwrap();
    fs::write(e.home.join(".seat-a/skills/s/SKILL.md"), "skill").unwrap();
    let out = e.seat("", &["add", "d", "--from", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let d = e.home.join(".claude-d");
    assert!(d.join("skills/s/SKILL.md").exists());
    assert!(
        !d.join(".claude.json").exists(),
        "the login stays with seat a"
    );
    let settings = read(&d.join("settings.json"));
    assert!(settings.contains(r#""model": "m""#), "{settings}");
    assert!(
        settings.contains("hook prompt d") && !settings.contains("hook prompt a"),
        "strict: seat d gets its own hooks, not a's: {settings}"
    );
}

#[test]
fn add_from_leaves_a_login_kept_in_settings_with_its_seat() {
    let e = setup();
    fs::write(
        e.home.join(".seat-a/settings.json"),
        r#"{"model":"m","apiKeyHelper":"/x/key-of-a","forceLoginOrgUUID":"org-of-a",
            "env":{"ANTHROPIC_API_KEY":"key-of-a","CLAUDE_CODE_OAUTH_TOKEN":"token-of-a","ANTHROPIC_MODEL":"kept-model",
                   "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG":"1","CLAUDE_CODE_API_KEY_HELPER_TTL_MS":"60000"}}"#,
    )
    .unwrap();
    fs::create_dir_all(e.home.join(".seat-a/plugins/data/p")).unwrap();
    fs::write(e.home.join(".seat-a/plugins/data/p/state"), "token-of-a").unwrap();
    fs::write(e.home.join(".seat-a/plugins/config.json"), "{}").unwrap();
    let out = e.seat("", &["add", "d", "--from", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let said = text(&out);
    for name in ["apiKeyHelper", "env.ANTHROPIC_API_KEY", "plugins/data"] {
        assert!(said.contains(name), "{name}: {said}");
    }
    assert!(!said.contains("-of-a"), "names only: {said}");
    let d = e.home.join(".claude-d");
    let settings = read(&d.join("settings.json"));
    assert!(!settings.contains("-of-a"), "{settings}");
    assert!(settings.contains("kept-model"), "{settings}");
    for host_setting in [
        "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
        "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    ] {
        assert!(
            settings.contains(host_setting) && !said.contains(host_setting),
            "a setting, not a login: {host_setting}: {settings}"
        );
    }
    assert!(d.join("plugins/config.json").exists());
    assert!(!d.join("plugins/data").exists());

    // A settings file that can't be read through can't be cleaned, so it stays where it is.
    fs::write(
        e.home.join(".seat-a/settings.json"),
        r#"{"env":{"ANTHROPIC_API_KEY":"key-of-a"},}"#,
    )
    .unwrap();
    let out = e.seat("", &["add", "f", "--from", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("not copied"), "{}", text(&out));
    assert!(
        text(&out).contains("seat 'a': guard hooks not updated"),
        "a's damaged settings are said, not failed or rewritten: {}",
        text(&out)
    );
    assert!(!read(&e.home.join(".claude-f/settings.json")).contains("key-of-a"));
}

#[test]
fn a_checked_start_shows_the_check_inside_the_session_once() {
    let e = setup_with("");
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("hook check"), "no check, no hook: {t}");

    let e = setup_with("[check]\nenabled = true\n");
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let id: String = t
        .split("hook check ")
        .nth(1)
        .expect(&t)
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert!(t.contains("SessionStart"), "{t}");
    let note = e.home.join(format!("data/check/start-{id}.txt"));
    assert!(read(&note).contains("seat a"), "{t}");

    let shown = ok(&e.seat("proj-a", &["hook", "check", &id]).output().unwrap());
    let v: serde_json::Value = serde_json::from_str(shown.trim()).expect(&shown);
    let message = v["systemMessage"].as_str().expect(&shown);
    assert!(
        message.starts_with("seat check\n") && message.contains("seat a"),
        "{message}"
    );
    assert!(!note.exists(), "taken once");
    let again = ok(&e.seat("proj-a", &["hook", "check", &id]).output().unwrap());
    assert!(
        again.trim().is_empty(),
        "a resumed session doesn't repeat it: {again}"
    );
}

#[test]
fn check_is_off_until_enabled_and_then_reports_at_start() {
    let e = setup_with("");
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("check:"), "{t}");
    assert!(!e.home.join("data/check").exists());

    let e = setup_with("[check]\nenabled = true\n");
    let out = e.seat("proj-a", &["run", "a"]).output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains("seat: check: seat a") && t.contains("ok"), "{t}");
    assert!(t.contains("ARGS="), "the agent still starts: {t}");
    assert!(e.home.join("data/check/a.json").exists(), "{t}");

    // A per-seat override: quiet says only what is wrong; seat b is signed into another org than pinned.
    let config = read(&e.config).replace(
        r#"link = "copy""#,
        "link = \"copy\"\ncheck = { output = \"quiet\", checks = [\"folder\", \"identity\"] }",
    );
    fs::write(&e.config, config).unwrap();
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    let lines: Vec<&str> = t.lines().filter(|l| l.contains("check:")).collect();
    assert_eq!(lines.len(), 1, "{t}");
    assert!(
        lines[0].contains("identity") && lines[0].contains("another org"),
        "{t}"
    );

    let config = read(&e.config).replace(r#"output = "quiet""#, "enabled = false");
    fs::write(&e.config, config).unwrap();
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(!t.contains("check:"), "{t}");
}

#[test]
fn seat_check_runs_every_check_by_hand_and_changes_nothing() {
    let e = setup();
    let out = e
        .seat("proj-a", &["check", "a", "--json"])
        .output()
        .unwrap();
    let t = text(&out);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect(&t);
    assert_eq!(v["schema"], 1);
    assert_eq!(v["seat"], "a");
    let checks = v["checks"].as_array().unwrap();
    let names: Vec<&str> = checks.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "seat", "folder", "identity", "login", "skills", "version", "hooks", "settings",
            "doctor", "sentinel"
        ]
    );
    let status = |name: &str| checks.iter().find(|c| c["name"] == name).unwrap()["status"].clone();
    assert_eq!(status("folder"), "ok", "{t}");
    assert_eq!(status("login"), "ok", "{t}");
    assert_eq!(status("hooks"), "fail", "strict without hooks: {t}");
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(!e.home.join(".seat-a/settings.json").exists(), "{t}");

    // The seat comes from the folder when none is named, and another seat's folder fails.
    let t = text(&e.seat("proj-b", &["check"]).output().unwrap());
    assert!(t.contains("seat b"), "{t}");
    let t = text(&e.seat("proj-b", &["check", "a"]).output().unwrap());
    let folder = t.lines().find(|l| l.contains("folder")).unwrap();
    assert!(
        folder.contains("fail") && folder.contains("belongs to seat 'b'"),
        "{t}"
    );
}

#[test]
fn seat_check_says_what_claude_code_knows_of_a_login_only_when_asked() {
    let e = setup();
    let line = |args: &[&str], auth: &str| {
        let out = e
            .seat("proj-a", args)
            .env("SEATWISE_FAKE_AUTH", auth)
            .output()
            .unwrap();
        let t = text(&out);
        assert!(!t.contains("who@example.com"), "whose it is: {t}");
        t.lines()
            .find(|l| l.contains(" login "))
            .unwrap_or_else(|| panic!("{t}"))
            .to_string()
    };
    let ended = r#"{"authMethod":"claude.ai","email":"who@example.com","loginExpiresAt":"2026-01-02T03:04:05.000Z"}"#;
    // Only looked at: no claim that it works.
    let l = line(&["check", "a"], ended);
    assert!(
        l.starts_with("ok") && l.contains("a login is stored") && !l.contains("signed in"),
        "{l}"
    );
    assert!(l.contains("seat check a --login"), "{l}");

    let login = |auth: &str| line(&["check", "a", "--login"], auth);
    let l = login(ended);
    assert!(
        l.starts_with("fail") && l.contains("2026-01-02 03:04 UTC") && l.contains("seat login a"),
        "{l}"
    );
    // A stored item Claude Code can't use: it exits with 1 and says so.
    let l = login(r#"{"authMethod":"none","loginExpiresAt":null}"#);
    assert!(l.starts_with("fail") && l.contains("seat login a"), "{l}");

    let l = login(
        r#"{"authMethod":"claude.ai","email":"who@example.com","loginExpiresAt":"2999-01-02T03:04:05.000Z"}"#,
    );
    assert!(
        l.starts_with("ok") && l.contains("signed in") && l.contains("2999-01-02"),
        "{l}"
    );
    // Before 2.1.318, or for a login without a date: no claim about its end.
    for auth in [
        r#"{"authMethod":"claude.ai"}"#,
        r#"{"authMethod":"claude.ai","loginExpiresAt":null}"#,
    ] {
        let l = login(auth);
        assert!(l.starts_with("ok") && l.contains("doesn't say"), "{l}");
    }
    // Another credential is in use, which says nothing of the stored login.
    for auth in [
        r#"{"authMethod":"api_key","loginExpiresAt":null}"#,
        r#"{"authMethod":"third_party"}"#,
    ] {
        let l = login(auth);
        assert!(l.starts_with("warn") && l.contains("another"), "{l}");
        assert!(!l.contains("signed in"), "{l}");
    }
    // No answer to go by is neither signed in nor signed out: no JSON, a date that is none, another folder's.
    for auth in [
        "Usage: claude who@example.com",
        "{}",
        "",
        r#"{"authMethod":"claude.ai","loginExpiresAt":"soon"}"#,
        r#"{"authMethod":"claude.ai","loginExpiresAt":4}"#,
        r#"{"authMethod":"claude.ai","configDirectory":"/somewhere/else"}"#,
        r#"{"authMethod":"claude.ai","note":"none: exits with 1"}"#,
        r#"{"authMethod":"who@example.com"}"#,
    ] {
        let l = login(auth);
        assert!(
            l.starts_with("warn") && l.contains("unknown"),
            "{auth}: {l}"
        );
        assert!(!l.contains("signed in"), "{l}");
    }
}

/// `claude auth status` can renew the login on the way: cut off, or run in someone else's project, it can cost it.
#[cfg(unix)]
#[test]
fn asking_claude_code_about_a_login_is_never_cut_off_and_reads_no_project() {
    let e = setup();
    let agent = e.home.join("agent.sh");
    executable(
        &agent,
        format!(
            "#!/bin/sh\n[ \"$1\" = auth ] || {{ echo 2.1.358; exit 0; }}\necho asked >> '{home}/asked'\nsleep 5\npwd > '{home}/saved'\necho '{{\"authMethod\":\"claude.ai\"}}'\n",
            home = e.home.display()
        ),
    );
    let check = |args: &[&str]| {
        text(
            &e.seat("proj-b", args)
                .env("SEATWISE_CLAUDE", &agent)
                .output()
                .unwrap(),
        )
    };
    check(&["check", "a"]);
    assert!(!e.home.join("asked").exists(), "a check only looks");
    let t = check(&["check", "a", "--login"]);
    let ran_in = fs::read_to_string(e.home.join("saved")).expect("it was cut off");
    assert_eq!(ran_in.trim(), p(&e.home.join(".seat-a")), "{t}");
    assert!(t.contains("signed in"), "{t}");
}

#[test]
fn a_login_file_that_cannot_be_read_is_not_a_missing_login() {
    let e = setup();
    fs::write(e.home.join(".seat-a/.credentials.json"), "{\"claudeAi").unwrap();
    let t = text(&e.seat("proj-a", &["check", "a"]).output().unwrap());
    let l = t.lines().find(|l| l.contains(" login ")).unwrap();
    assert!(
        l.starts_with("warn") && l.contains("unknown") && l.contains(".credentials.json"),
        "{t}"
    );
}

#[test]
fn seat_check_prefers_the_sessions_seat_and_creates_nothing() {
    let e = setup();
    let out = e
        .seat("proj-b", &["check"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    let t = text(&out);
    assert!(t.contains("seat a"), "{t}");
    let folder = t.lines().find(|l| l.contains("folder")).unwrap();
    assert!(folder.contains("fail"), "{t}");

    let config = read(&e.config) + "\n[[seat]]\nname = \"fresh\"\nconfig_dir = \"~/.seat-fresh\"\n";
    fs::write(&e.config, config).unwrap();
    let t = text(&e.seat("start", &["check", "fresh"]).output().unwrap());
    assert!(t.contains("fresh"), "{t}");
    assert!(!e.home.join(".seat-fresh").exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn a_checked_start_caches_slow_results_and_never_waits_for_a_hung_agent() {
    let e = setup_with(
        "[check]\nenabled = true\noutput = \"full\"\nchecks = [\"version\", \"doctor\"]\n",
    );
    let calls = e.home.join("version-calls");
    let agent = |on_version: &str| {
        let path = e.home.join("agent.sh");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo x >> '{}'; {on_version}; exit 0; fi\necho STARTED\n",
            calls.display()
        );
        executable(&path, script);
        path
    };
    let run = |path: &Path| {
        let out = e
            .seat("proj-a", &["run", "a"])
            .env("SEATWISE_CLAUDE", path)
            .output()
            .unwrap();
        text(&out)
    };

    // Slower than the budget: the version runs, the next slow check waits for a later start.
    let path = agent("sleep 0.2; echo 2.1.334");
    let t = run(&path);
    assert!(
        t.contains("claude 2.1.334") && t.contains("left for a later start"),
        "{t}"
    );
    assert!(
        t.contains("project  "),
        "full shows what the session gets: {t}"
    );
    let t = run(&path);
    assert!(
        t.contains("claude 2.1.334") && !t.contains("left for a later start"),
        "{t}"
    );
    assert_eq!(
        read(&calls).lines().count(),
        1,
        "the version is reused: {t}"
    );

    // A changed config makes old results stale; an agent that never answers is given up on.
    fs::write(&e.config, read(&e.config) + "\n# changed\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let t = run(&agent("exec sleep 60"));
    assert!(t.contains("did not answer") && t.contains("STARTED"), "{t}");
}

#[test]
fn check_interval_is_validated() {
    let e = setup_with("[check]\ninterval = \"soon\"\n");
    let out = e.seat("proj-a", &["check", "a"]).output().unwrap();
    assert!(!out.status.success());
    assert!(text(&out).contains("check.interval"), "{}", text(&out));
}

#[test]
fn doctor_points_at_cross_session_messaging_between_seats() {
    let setting = "crossSessionInbound";
    // Enforcement off: one line of advice for the seats that say nothing about it.
    let e = setup_with("");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    let line = t.lines().find(|l| l.contains(setting)).expect(&t);
    assert!(line.contains("seats a, b") && line.contains("hold"), "{t}");
    assert!(line.trim_start().starts_with("info"), "{t}");

    // Enforced seats are warned one by one; "accept" opens them too, "hold" and "refuse" settle it.
    let e = setup();
    fs::write(
        e.home.join(".seat-a/settings.json"),
        r#"{"crossSessionInbound":"accept"}"#,
    )
    .unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    let lines: Vec<&str> = t.lines().filter(|l| l.contains(setting)).collect();
    assert_eq!(lines.len(), 2, "{t}");
    assert!(
        lines.iter().all(|l| l.trim_start().starts_with("warn")),
        "{t}"
    );

    for (seat, value) in [("a", "hold"), ("b", "refuse")] {
        fs::write(
            e.home.join(format!(".seat-{seat}/settings.json")),
            format!(r#"{{"{setting}":"{value}"}}"#),
        )
        .unwrap();
    }
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(!t.contains(setting), "{t}");
    assert_eq!(
        read(&e.home.join(".seat-b/settings.json")),
        format!(r#"{{"{setting}":"refuse"}}"#),
        "doctor changes nothing"
    );
}

#[test]
fn doctor_finds_missing_hooks_wrong_org_and_leaks_and_fixes_hooks() {
    let e = setup();
    fs::create_dir_all(e.home.join(".claude")).unwrap();
    fs::write(e.home.join(".claude/CLAUDE.md"), "instructions").unwrap();
    let out = e.seat("", &["doctor"]).output().unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("hooks are not installed") && t.contains("[--fix]"),
        "{t}"
    );
    assert!(t.contains("another org"), "{t}");
    assert!(
        t.contains("CLAUDE.md sits above folders of seat(s) a, b"),
        "{t}"
    );

    let t = text(&e.seat("", &["doctor", "--fix"]).output().unwrap());
    assert!(t.contains("fixed: seat 'a': hooks installed"), "{t}");
    assert!(!t.contains("hooks are not installed"), "{t}");
    assert!(read(&e.home.join(".seat-b/settings.json")).contains("hook tool b"));
}

/// Folders whose transcripts Claude Code has deleted are still proposed: its prompt history keeps them, so a seat that
/// also worked somewhere isn't left out of that folder's owners.
#[test]
fn init_proposes_folders_only_the_prompt_history_still_names() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join(".claude-x/projects")).unwrap();
    fs::write(
        e.home.join(".claude-x/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-x","emailAddress":"x@example.org"}}"#,
    )
    .unwrap();
    let line = serde_json::json!({ "display": "hi", "project": e.home.join("proj-a"), "timestamp": 1_000 });
    fs::write(e.home.join(".claude-x/history.jsonl"), line.to_string()).unwrap();
    let out = e
        .seat("", &["init", "--print"])
        .env("SEATWISE_CONFIG", e.home.join("fresh/config.toml"))
        .output()
        .unwrap();
    let t = ok(&out);
    assert!(t.contains("path = \"~/proj-a\""), "{t}");
}

#[test]
fn init_proposes_seats_pins_and_folders_from_history() {
    let e = setup_with("");
    let session = |seat_dir: &str, project: &str, cwd: &Path| {
        let dir = e.home.join(seat_dir).join("projects").join(project);
        fs::create_dir_all(&dir).unwrap();
        let line = serde_json::json!({ "type": "user", "cwd": p(cwd) });
        fs::write(
            dir.join("s.jsonl"),
            format!("{{\"type\":\"summary\"}}\n{line}\n"),
        )
        .unwrap();
    };
    fs::create_dir_all(e.home.join(".claude-x")).unwrap();
    fs::write(
        e.home.join(".claude-x/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-x","emailAddress":"x@example.org"}}"#,
    )
    .unwrap();
    session(".claude-x", "p1", &e.home.join("proj-a"));
    session(".claude-x", "p2", &e.home.join("proj-a/nested"));
    session(".claude-y", "p1", &e.home.join("proj-a"));
    session(".claude-y", "p2", &e.home.join("proj-b"));
    let target = e.home.join("fresh/config.toml");
    let out = e
        .seat("", &["init"])
        .env("SEATWISE_CONFIG", &target)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let cfg = read(&target);
    assert!(
        cfg.contains(r#"name = "x""#) && cfg.contains(r#"email = "x@example.org""#),
        "{cfg}"
    );
    assert!(
        cfg.contains(r#"name = "y""#) && cfg.contains("not signed in"),
        "{cfg}"
    );
    assert!(cfg.contains("Used by x and y"), "{cfg}");
    assert!(
        cfg.contains("version = 1") && cfg.contains("enforcement = \"warn\""),
        "a new config is versioned and isolated: {cfg}"
    );
    assert!(cfg.contains("path = \"~/proj-b\"\nowner = \"y\""), "{cfg}");
    assert!(!cfg.contains("nested"), "covered by proj-a: {cfg}");
    // Claude Code's default folder next to named ones: proposed commented out, its folders left out.
    session(".claude", "p3", &e.home.join("start"));
    let out = e
        .seat("", &["init", "--print"])
        .env("SEATWISE_CONFIG", e.home.join("none.toml"))
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains("~/.claude is the agent's default folder")
            && t.contains("# [[seat]]\n# name = \"default\""),
        "{t}"
    );
    assert!(!t.contains("owner = \"default\""), "{t}");
    let proposal: seatwise_config_probe::Probe = toml::from_str(&t).unwrap();
    assert!(proposal.seat.iter().all(|s| s.name != "default"), "{t}");
    // An existing config is never overwritten without --force.
    let out = e
        .seat("", &["init"])
        .env("SEATWISE_CONFIG", &target)
        .output()
        .unwrap();
    assert!(text(&out).contains("already exists"), "{}", text(&out));
}

#[test]
fn init_ignores_other_tools_folders_that_only_look_like_claude() {
    let e = setup_with("");
    let write = |rel: &str, body: &str| {
        let f = e.home.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, body).unwrap();
    };
    // Another tool's own folder: a settings.json and nothing of Claude Code's.
    write(".claude-swap-backup/settings.json", "{}");
    write(".claude-tool/settings.json", "{}");
    // Known names are skipped even when they hold Claude-like files.
    write(".claude-old-backup/.claude.json", "{}");
    write(".claude-acc/projects/p/s.jsonl", "");
    write(".claude-acc-work/.claude.json", "{}");
    write(".claude-x/.claude.json", "{}");
    // A name that only begins like one of theirs is somebody's own.
    write(".claude-accounting/.claude.json", "{}");
    let t = ok(&e
        .seat("", &["init", "--print"])
        .env("SEATWISE_CONFIG", e.home.join("none.toml"))
        .output()
        .unwrap());
    let proposal: seatwise_config_probe::Probe = toml::from_str(&t).unwrap();
    let names: Vec<_> = proposal.seat.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["accounting", "x"], "{t}");
}

/// Just enough of a config to read seat names from a proposal.
mod seatwise_config_probe {
    #[derive(serde::Deserialize)]
    pub struct Probe {
        #[serde(default)]
        pub seat: Vec<Named>,
    }
    #[derive(serde::Deserialize)]
    pub struct Named {
        pub name: String,
    }
}

#[test]
fn folder_lists_and_missing_folders_are_handled_without_naming_paths() {
    let e = setup_with("");
    let list = e.home.join("projects.txt");
    fs::write(
        &list,
        "# owner path\nalpha ~/elsewhere\n\nnone ~/closed/deep\nany ~/start\n",
    )
    .unwrap();
    let t = ok(&e
        .seat("", &["link", "--from", list.to_str().unwrap()])
        .output()
        .unwrap());
    assert!(
        t.contains("elsewhere: a") && t.contains("deep: none"),
        "{t}"
    );
    assert!(read(&e.config).contains("path = \"~/elsewhere\"\nowner = \"a\""));
    // One bad line: nothing is written.
    fs::write(&list, "a ~/proj-b\nnobody ~/x\nb relative/path\n").unwrap();
    let out = e
        .seat("", &["link", "--from", list.to_str().unwrap()])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("line 2: unknown seat 'nobody'") && t.contains("line 3:"),
        "{t}"
    );
    assert!(!read(&e.config).contains("path = \"~/proj-b\"\nowner = \"a\""));

    // A folder that is gone: doctor points at --missing, and --missing removes it.
    fs::remove_dir_all(e.home.join("elsewhere")).unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("unlink --missing"), "{t}");
    let t = ok(&e
        .seat("", &["unlink", "--missing", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("~/elsewhere: entry removed"), "{t}");
    assert!(!read(&e.config).contains("~/elsewhere"));
    let before = read(&e.config);
    assert!(
        ok(&e.seat("", &["unlink", "--missing"]).output().unwrap())
            .contains("every folder entry exists")
    );
    assert_eq!(
        read(&e.config),
        before,
        "nothing to remove, nothing rewritten"
    );
}

#[test]
fn a_session_started_from_inside_another_drops_its_wiring() {
    let e = setup();
    let t = ok(&e
        .seat("proj-a", &["run", "a"])
        .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/desktop")
        .env("CLAUDE_CODE_OAUTH_TOKEN", "x")
        .output()
        .unwrap());
    assert!(
        t.contains("BASE=http://127.0.0.1:9/desktop"),
        "your own base URL stays: {t}"
    );
    let t = ok(&e
        .seat("proj-a", &["run", "a"])
        .env("CLAUDE_CODE_ENTRYPOINT", "claude-desktop")
        .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/desktop")
        .output()
        .unwrap());
    assert!(
        t.contains("BASE=\n"),
        "the enclosing session's base URL is dropped: {t}"
    );
}

#[test]
fn login_runs_claude_auth_login_in_the_seat() {
    let e = setup();
    let t = text(&e.seat("elsewhere", &["login", "alpha"]).output().unwrap());
    assert!(t.contains("ARGS=auth login"), "{t}");
    assert!(
        t.contains(&format!("CFG={}", p(&e.home.join(".seat-a")))),
        "{t}"
    );
}

#[test]
fn shared_items_are_copied_on_start() {
    let e = setup();
    let cfg = read(&e.config).replace(
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\n        share = [\"skills/s1\"]",
    );
    fs::write(&e.config, cfg).unwrap();
    fs::create_dir_all(e.home.join("shared/skills/s1")).unwrap();
    fs::write(e.home.join("shared/skills/s1/SKILL.md"), "v1").unwrap();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("updated 1 file(s) of shared 'skills/s1'"), "{t}");
    assert_eq!(read(&e.home.join(".seat-a/skills/s1/SKILL.md")), "v1");
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("updated"), "unchanged: nothing to copy: {t}");
}

#[test]
fn shim_completions_and_ps() {
    let e = setup_with("");
    let out = e.seat("", &["shim", "install"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let shim = e.home.join("data/bin").join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    assert!(read(&shim).contains("run auto"), "{}", read(&shim));
    assert!(
        text(&e.seat("", &["doctor"]).output().unwrap()).contains("not ahead of the real claude")
    );
    assert!(text(&e.seat("", &["shim", "uninstall"]).output().unwrap()).contains("removed"));
    assert!(!shim.exists());

    let out = e.seat("", &["completions", "zsh"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("#compdef seat"));
    let out = e.seat("", &["ps"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

/// One-shot HTTP server answering `body`; returns its URL and the request it saw.
fn serve_once(body: &'static str) -> (String, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            request += &line;
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        request
    });
    (url, handle)
}

fn team_account(seat_tier: &str) -> String {
    format!(
        r#"{{"oauthAccount":{{"organizationUuid":"org-a","emailAddress":"a@example.org","organizationType":"claude_team","organizationRateLimitTier":"default_x","seatTier":"{seat_tier}","hasExtraUsageEnabled":true}}}}"#
    )
}

#[test]
fn plan_shows_in_list_and_profiles_apply_without_touching_hooks() {
    let e = setup();
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        team_account("team_premium"),
    )
    .unwrap();
    assert!(
        e.seat("", &["install-hooks", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(e.seat("", &["pin", "a"]).output().unwrap().status.success());
    assert!(
        read(&e.config).contains(r#"plan = "team_premium""#),
        "{}",
        read(&e.config)
    );

    let list = text(&e.seat("", &["list"]).output().unwrap());
    assert!(list.contains("Team premium +extra"), "{list}");
    let t = text(&e.seat("", &["profile", "a"]).output().unwrap());
    assert!(t.contains("suggested: balanced (Team premium plan)"), "{t}");

    let out = e.seat("", &["profile", "a", "light"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let settings = read(&e.home.join(".seat-a/settings.json"));
    assert!(settings.contains(r#""model": "sonnet""#), "{settings}");
    assert!(
        settings.contains("hook tool a"),
        "guard hooks stay: {settings}"
    );
    assert!(read(&e.config).contains(r#"profile = "light""#));
    assert!(
        !e.seat("", &["profile", "a", "nope"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // A plan change since the pin is reported.
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        team_account("team_standard"),
    )
    .unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("plan changed from team_premium to team_standard"),
        "{t}"
    );
    assert!(t.contains("extra usage is on"), "{t}");
}

#[test]
fn usage_reads_the_seats_own_login_and_never_prints_it() {
    let e = setup();
    fs::write(
        e.home.join(".seat-a/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"tok-secret-a","expiresAt":99999999999999}}"#,
    )
    .unwrap();
    let (url, server) = serve_once(
        r#"{"five_hour":{"utilization":20.0,"resets_at":"2026-11-22T14:05:00Z"},"seven_day":{"utilization":81.0},"extra_usage":{"is_enabled":true}}"#,
    );
    let out = e
        .seat("", &["usage", "a"])
        .env("SEATWISE_USAGE_URL", &url)
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains("5h") && t.contains("20%") && t.contains("resets 2026-11-22 14:05 UTC"),
        "{t}"
    );
    assert!(t.contains("7d") && t.contains("81%"), "{t}");
    assert!(!t.contains("tok-secret-a"), "the token is never shown: {t}");
    let request = server.join().unwrap().to_ascii_lowercase();
    assert!(
        request.contains("authorization: bearer tok-secret-a"),
        "{request}"
    );
    assert!(
        request.contains("anthropic-beta: oauth-2025-04-20"),
        "{request}"
    );

    // An expired login is not refreshed (that would rotate Claude Code's token).
    fs::write(
        e.home.join(".seat-a/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"t","expiresAt":1}}"#,
    )
    .unwrap();
    let t = text(&e.seat("", &["usage", "a"]).output().unwrap());
    assert!(t.contains("expired"), "{t}");
}

/// A folder with a fake `name` that notes the config folder and arguments it got, then answers like ccusage.
#[cfg(unix)]
fn fake_history_tool(e: &Env, dir: &str, name: &str, log: &std::path::Path) -> PathBuf {
    let bin = e.home.join(dir);
    fs::create_dir_all(&bin).unwrap();
    let file = bin.join(name);
    executable(
        &file,
        format!(
            "#!/bin/sh\necho \"$CLAUDE_CONFIG_DIR $DO_NOT_TRACK $*\" >> '{}'\n\
             echo '{{\"daily\":[{{\"date\":\"2020-01-02\",\"totalTokens\":1500000,\"totalCost\":2.5}},\
             {{\"date\":\"2020-01-03\",\"inputTokens\":300,\"outputTokens\":200,\"totalCost\":0.25}}]}}'\n",
            log.display()
        ),
    );
    bin
}

#[cfg(unix)]
#[test]
fn usage_history_asks_ccusage_once_per_seat() {
    let e = setup();
    let log = e.home.join("ccusage.log");
    let bin = fake_history_tool(&e, "bin", "ccusage", &log);
    let out = e
        .seat("", &["usage", "--history"])
        .env("PATH", &bin)
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    for seat in ["a", "b"] {
        assert!(
            t.lines()
                .any(|l| l.starts_with(seat) && l.contains("1.5M") && l.contains("$2.75")),
            "{t}"
        );
    }
    let asked = fs::read_to_string(&log).unwrap();
    assert_eq!(asked.lines().count(), 2, "{asked}");
    for (line, dir) in asked.lines().zip([".seat-a", ".seat-b"]) {
        assert!(line.contains(dir), "{asked}");
        assert!(line.ends_with(" 1 claude daily --json"), "{asked}");
    }

    // One seat: its days.
    let t = text(
        &e.seat("", &["usage", "--history", "a"])
            .env("PATH", &bin)
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("2020-01-02") && t.contains("2020-01-03") && t.contains("$0.25"),
        "{t}"
    );

    // Without ccusage, npx runs it only if it is already there.
    fs::remove_file(&log).unwrap();
    let npx = fake_history_tool(&e, "npx-bin", "npx", &log);
    let out = e
        .seat("", &["usage", "--history", "a"])
        .env("PATH", &npx)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let asked = fs::read_to_string(&log).unwrap();
    assert!(
        asked.contains(" --no-install ccusage claude daily --json"),
        "{asked}"
    );
}

#[test]
fn usage_history_without_ccusage_says_how_to_get_it() {
    let e = setup();
    let empty = e.home.join("empty-bin");
    fs::create_dir_all(&empty).unwrap();
    let out = e
        .seat("", &["usage", "--history", "a"])
        .env("PATH", &empty)
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("npm install -g ccusage") && t.contains("doesn't install"),
        "{t}"
    );
}

/// A usage endpoint on this computer that answers each login (`tok-<seat>`) with that seat's 5-hour use, and notes who
/// asked.
fn serve_usage(
    used: &'static [(&'static str, u32)],
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                request += &line.to_ascii_lowercase();
            }
            let (seat, percent) = used
                .iter()
                .find(|(s, _)| request.contains(&format!("bearer tok-{s}\r")))
                .copied()
                .unwrap();
            seen.lock().unwrap().push(seat.to_string());
            let body = format!(
                r#"{{"five_hour":{{"utilization":{percent},"resets_at":"2099-01-01T00:00:00Z"}}}}"#
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (url, asked)
}

/// Seats `a` and `b` signed into their pinned orgs, with logins the fake usage endpoint tells apart.
fn usage_logins(e: &Env) {
    fs::write(
        e.home.join(".seat-b/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-b"}}"#,
    )
    .unwrap();
    for seat in ["a", "b"] {
        fs::write(
            e.home.join(format!(".seat-{seat}/.credentials.json")),
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok-{seat}","expiresAt":99999999999999}}}}"#
            ),
        )
        .unwrap();
    }
}

#[test]
fn usage_near_the_limit_names_other_seats_that_may_work_here() {
    let e = setup_with("[headroom]\nhint = true");
    usage_logins(&e);
    let (url, _) = serve_usage(&[("a", 93), ("b", 20)]);
    let run = |dir: &str| {
        let out = e
            .seat(dir, &["usage", "a"])
            .env("SEATWISE_USAGE_URL", &url)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let t = run("start");
    assert!(t.contains("a is at 93% of its 5h limit"), "{t}");
    assert!(
        t.contains("b (80% left)") && t.contains("seat run b"),
        "{t}"
    );
    // a's own folder: no other seat may work there, so there is nobody to name.
    let t = run("proj-a");
    assert!(!t.contains("seat run") && !t.contains("left)"), "{t}");
    // A seat signed into another org than its pinned one is not suggested.
    fs::write(
        e.home.join(".seat-b/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-x"}}"#,
    )
    .unwrap();
    let t = run("start");
    assert!(!t.contains("seat run"), "{t}");
}

#[test]
fn usage_uses_only_the_asked_seats_logins_unless_headroom_is_on() {
    let e = setup();
    usage_logins(&e);
    let (url, asked) = serve_usage(&[("a", 93), ("b", 20)]);
    let run = |args: &[&str]| {
        let out = e
            .seat("start", args)
            .env("SEATWISE_USAGE_URL", &url)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let t = run(&["usage", "a"]);
    assert!(t.contains("93%") && !t.contains("seat run"), "{t}");
    assert_eq!(*asked.lock().unwrap(), ["a"]);
    // Both asked for: the hint comes from this call's own readings.
    let t = run(&["usage"]);
    assert!(
        t.contains("b (80% left)") && t.contains("seat run b"),
        "{t}"
    );
    assert_eq!(*asked.lock().unwrap(), ["a", "a", "b"]);
}

#[test]
fn sumup_has_its_own_setting_for_the_usage_line() {
    let line = |settings: &str| {
        let e = setup_with(settings);
        usage_logins(&e);
        let (url, asked) = serve_usage(&[("a", 93), ("b", 20)]);
        let out = e
            .seat("start", &["usage", "a"])
            .env("SEATWISE_USAGE_URL", &url)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let t = ok(&e.seat("start", &["sumup"]).output().unwrap());
        // Sumup itself reads no login, and nothing reads another seat's.
        assert_eq!(*asked.lock().unwrap(), ["a"]);
        t
    };
    let t = line("");
    assert!(!t.contains("93%"), "{t}");
    let t = line("[sumup]\nusage = true");
    assert!(t.contains("a is at 93% of its 5h limit"), "{t}");
}

#[test]
fn a_start_asks_about_usage_only_when_turned_on() {
    let off = setup();
    usage_logins(&off);
    let (url, asked) = serve_usage(&[("a", 95), ("b", 20)]);
    let start = |e: &Env| {
        let out = e
            .seat("start", &["run", "a"])
            .env("SEATWISE_USAGE_URL", &url)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let t = start(&off);
    assert!(!t.contains("left)"), "{t}");
    assert!(asked.lock().unwrap().is_empty());

    let on = setup_with("enforcement = \"strict\"\n[headroom]\nhint = true");
    usage_logins(&on);
    let t = start(&on);
    assert!(
        t.contains("a is at 95%") && t.contains("b (80% left)"),
        "{t}"
    );
    // Advice only: seat a is what started.
    assert!(t.contains(".seat-a"), "{t}");
    // A second start soon after reuses the readings.
    let t = start(&on);
    assert!(t.contains("b (80% left)"), "{t}");
    assert_eq!(*asked.lock().unwrap(), ["a", "b"]);
}

#[test]
fn team_work_near_the_limit_names_who_else_could_take_the_task() {
    let e = setup_with("[headroom]\nhint = true");
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(
        &e.config,
        format!("{cfg}\n{TEAM}\n[role.pair]\nseats = [\"a\", \"b\"]\n"),
    )
    .unwrap();
    usage_logins(&e);
    let (url, asked) = serve_usage(&[("a", 20), ("b", 91)]);
    let assign = || {
        let o = e
            .seat("", &["team", "assign", "pair", "write it"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
    };

    // An agent's own claim never makes seatwise read another seat's login: with nothing remembered, no hint.
    assign();
    let (t, err) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(!err && !t.contains("left)"), "{t}");
    assert!(asked.lock().unwrap().is_empty());

    assign();
    let o = e
        .seat("", &["team", "work", "b", "--once"])
        .env("SEATWISE_USAGE_URL", &url)
        .output()
        .unwrap();
    let t = text(&o);
    assert!(
        t.contains("b is at 91%") && t.contains("a (80% left) can also take this task"),
        "{t}"
    );

    // The readings that run just made are what an agent's claim is told from.
    assign();
    let (t, err) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(!err && t.contains("a (80% left)"), "{t}");
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// Claude Code's name for a project's session folder.
fn session_folder(project: &Path) -> String {
    project
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn put(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "0123456789").unwrap();
    path
}

/// Leftovers of every kind around the two seats of `setup`.
fn messy() -> Env {
    let e = setup();
    let gone = e.home.join("gone");
    let live = e.home.join("proj-a");
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        serde_json::json!({
            "oauthAccount": {"organizationUuid": "org-a"},
            "projects": {gone.display().to_string(): {}, live.display().to_string(): {}},
        })
        .to_string(),
    )
    .unwrap();
    for p in [&gone, &live] {
        put(e
            .home
            .join(".seat-a/projects")
            .join(session_folder(p))
            .join("s.jsonl"));
    }
    put(e.home.join(".claude/projects/x/s.jsonl"));
    put(e.home.join(".claude-old/projects/x/s.jsonl"));
    put(e.home.join(".claude-swap-backup/f"));
    // A plugin's data, not a config folder.
    put(e.home.join(".claude-mem/settings.json"));
    for d in ["Claude", "Claude-a", "Claude-old"] {
        put(e.home.join("Library/Application Support").join(d).join("f"));
    }
    put(e.home.join("Library/Caches/claude-cli-nodejs/f"));
    put(e.home.join("data/usage/gone.json"));
    put(e.home.join("data/usage/a.json"));
    e
}

#[test]
fn clean_only_reports_unless_applied() {
    let e = messy();
    let o = e.seat("start", &["clean"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let t = text(&o).replace('\\', "/");
    for shown in [
        "~/.claude-old",
        "Claude-old",
        "claude-cli-nodejs",
        "gone.json",
        "~/.claude-swap-backup",
        "cleanupPeriodDays",
        "for a project that is gone",
    ] {
        assert!(t.contains(shown), "missing {shown}: {t}");
    }
    assert!(!t.contains("Claude-a") && !t.contains("a.json"), "{t}");
    assert!(e.home.join("data/usage/gone.json").exists());
    assert!(e.home.join(".claude-old").exists());

    let o = e.seat("start", &["clean", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema"], 1);
    let items = v["items"].as_array().unwrap();
    let by = |end: &str| {
        items
            .iter()
            .find(|i| i["path"].as_str().unwrap().ends_with(end))
            .unwrap_or_else(|| panic!("{end}: {v}"))
    };
    assert_eq!(by(".claude-old")["moved_by"], "orphans");
    assert_eq!(by("claude-cli-nodejs")["moved_by"], "apply");
    assert_eq!(by("claude-cli-nodejs")["bytes"], 10);
    assert_eq!(
        by(".claude-swap-backup")["moved_by"],
        serde_json::Value::Null
    );
    assert_eq!(v["seats"][0]["seat"], "a");
    assert_eq!(v["seats"][0]["sizes"]["projects"], 20);
}

#[test]
fn clean_says_a_seats_projects_are_unknown_when_its_state_file_is_damaged() {
    let e = messy();
    // Cut short, projects of the wrong shape, or no object at all: none of them says "no projects".
    for damaged in ["{\"projects\": []}", "[]", "{\"projects\": "] {
        fs::write(e.home.join(".seat-a/.claude.json"), damaged).unwrap();
        let o = e.seat("start", &["clean"]).output().unwrap();
        assert!(o.status.success(), "{}", text(&o));
        let t = text(&o).replace('\\', "/");
        assert!(
            t.contains(".seat-a/.claude.json"),
            "{damaged}: the file is named: {t}"
        );
        assert!(t.contains("can't be read"), "{damaged}: {t}");
    }
    let o = e.seat("start", &["clean", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let item = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["path"].as_str().unwrap().ends_with(".claude.json"))
        .unwrap_or_else(|| panic!("{v}"))
        .clone();
    assert_eq!(item["moved_by"], serde_json::Value::Null, "{item}");
}

#[test]
fn what_only_a_person_may_do_is_refused_with_exit_3_from_a_session() {
    let e = setup();
    let cases: &[&[&str]] = &[
        &["remove", "a", "--yes"],
        &["clean", "--apply", "--yes"],
        &["sandbox", "a", "write"],
        &["vault", "unset", "x"],
        &["team", "approve", "1"],
        &["team", "deny", "1"],
        &["team", "quickstart", "a", "b", "--yes"],
        &["team", "off"],
        &["session", "move", "00000000", "--to", "b"],
        &["desktop", "--update", "--yes"],
        &["team", "init", "--shape", "chain", "--yes"],
        &["team", "off", "reviewers"],
        &["team", "on"],
        &["team", "chart", "--apply", "1"],
    ];
    for args in cases {
        let o = e.seat("", args).env("SEATWISE_SEAT", "a").output().unwrap();
        assert_eq!(o.status.code(), Some(3), "{args:?}: {}", text(&o));
        assert!(
            text(&o).contains("not from a session"),
            "{args:?}: {}",
            text(&o)
        );
    }
    // A session that is no configured seat's gets no team commands either.
    let o = e
        .seat("", &["team", "send", "a", "hi", "there"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
}

#[test]
fn every_change_to_seats_folders_and_the_guard_is_a_persons() {
    let e = setup();
    let before = fs::read_to_string(&e.config).unwrap();
    let changes: &[&[&str]] = &[
        &["link", "a"],
        &["link", "--from", "list"],
        &["unlink", "../proj-a"],
        &["unlink", "--missing"],
        &["import", "projects", "list"],
        &["enable", "a"],
        &["disable", "a"],
        &["disable", "sentinel"],
        &["install-hooks", "a"],
        &["doctor", "--fix"],
        &["init"],
        &["add", "c"],
        &["login", "a"],
        &["pin", "a"],
        &["home", "init", "a"],
        &["hybrid", "--seat", "a", "--link", "--no-open"],
        &["hybrid", "--seat", "a", "--preset", "review", "--no-open"],
        &["share", "--adopt"],
        &["share", "a"],
        &["skills", "install", "a"],
        &["desktop", "a", "--own-folder"],
        &["sentinel", "unignore", "mcp-unused"],
        &["profile", "a", "pro"],
        &["compact", "a", "lazy"],
        &["preset", "set", "review", "model", "x"],
        &["group", "add"],
        &["group", "check", "off"],
        &["command", "add", "cq", "a"],
        &["command", "seat", "a", "off"],
        &["shim", "install"],
        &["statusline", "install", "a"],
        &["sync", "restore", "a"],
        &["sentinel", "install"],
        &["vault", "grant", "x", "a"],
        &["tui"],
    ];
    for args in changes {
        let o = e
            .seat("start", args)
            .env("CLAUDECODE", "1")
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(3), "{args:?}: {}", text(&o));
        assert!(
            text(&o).contains("not from a session"),
            "{args:?}: {}",
            text(&o)
        );
    }
    assert_eq!(fs::read_to_string(&e.config).unwrap(), before);
    // Reading stays open to a session.
    let reads: &[&[&str]] = &[
        &["owner"],
        &["list"],
        &["compact"],
        &["profile", "a"],
        &["command", "list"],
        &["group", "list"],
        &["preset", "list"],
        &["hybrid", "--seat", "a", "--link", "--check"],
    ];
    for args in reads {
        let o = e
            .seat("start", args)
            .env("CLAUDECODE", "1")
            .output()
            .unwrap();
        assert_ne!(o.status.code(), Some(3), "{args:?}: {}", text(&o));
    }
}

#[test]
fn clean_apply_is_a_persons_to_run_and_asks_first() {
    let e = messy();
    // Not from a session.
    let o = e
        .seat("start", &["clean", "--apply", "--yes"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("by a person"),
        "{}",
        text(&o)
    );
    // Nor without an answer.
    let o = e.seat("start", &["clean", "--apply"]).output().unwrap();
    assert!(
        !o.status.success() && text(&o).contains("--yes"),
        "{}",
        text(&o)
    );
    assert!(e.home.join("Library/Caches/claude-cli-nodejs").exists());
}

#[cfg(unix)]
#[test]
fn clean_project_never_rewrites_the_home_folders_or_a_seats_own_settings() {
    let e = setup();
    let allow = r#"{"permissions":{"allow":["Bash(git status)"]}}"#;
    for dir in [".claude", ".seat-a/.claude", "linked"] {
        fs::create_dir_all(e.home.join(dir)).unwrap();
    }
    let own = [
        e.home.join(".claude/settings.local.json"),
        e.home.join(".seat-a/.claude/settings.local.json"),
    ];
    for file in &own {
        fs::write(file, allow).unwrap();
    }
    std::os::unix::fs::symlink(e.home.join(".claude"), e.home.join("linked/.claude")).unwrap();
    for (dir, project) in [
        ("", "~"),
        ("", "."),
        ("start", ".."),
        ("", "~/.seat-a"),
        ("", "~/linked"),
    ] {
        let o = e
            .seat(dir, &["clean", "--project", project, "--apply", "--yes"])
            .output()
            .unwrap();
        assert!(
            !o.status.success() && text(&o).contains("never rewrites"),
            "{project}: {}",
            text(&o)
        );
    }
    for file in &own {
        assert_eq!(read(file), allow);
    }
}

#[test]
fn clean_project_keeps_wildcard_rules() {
    let e = setup();
    let local = e.home.join("old/.claude/settings.local.json");
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    fs::write(
        &local,
        r#"{"permissions":{"allow":["Bash(ls*)","Bash(npm run test*)","Bash(git * main)","Bash(* --version)","Bash(git status)"]}}"#,
    )
    .unwrap();
    let t = ok(&e
        .seat("", &["clean", "--project", "~/old"])
        .output()
        .unwrap());
    assert!(t.contains("5 allow rule(s), 1 of them exact"), "{t}");
    assert!(
        t.contains(
            "would keep 4 rule(s): Bash(ls*), Bash(npm run test*), Bash(git * main), Bash(* --version)"
        ),
        "{t}"
    );
}

#[test]
fn sentinel_ignore_resolves_a_relative_folder_where_it_is_typed() {
    let e = setup();
    fs::create_dir_all(e.home.join("proj-a/my app")).unwrap();
    for (typed, stored) in [
        (".", "allow-list@~/proj-a"),
        ("./nested", "allow-list@~/proj-a/nested"),
        ("my app", "allow-list@~/proj-a/my app"),
    ] {
        let entry = format!("allow-list@{typed}");
        let t = ok(&e
            .seat("proj-a", &["sentinel", "ignore", &entry])
            .output()
            .unwrap());
        assert!(t.contains(&format!("silenced: {stored}")), "{t}");
        assert!(read(&e.config).contains(&format!("\"{stored}\"")));
        if typed == "my app" {
            let quoted = if cfg!(windows) {
                format!("seat sentinel unignore \"{stored}\"")
            } else {
                format!("seat sentinel unignore '{stored}'")
            };
            assert!(t.contains(&quoted), "{t}");
        }
        ok(&e
            .seat("proj-a", &["sentinel", "unignore", &entry])
            .output()
            .unwrap());
        assert!(!read(&e.config).contains(stored));
    }
    // An entry an earlier version stored as typed can still be taken back.
    let e = setup();
    let config = read(&e.config) + "\n[sentinel]\nignore = [\"allow-list@sub\"]\n";
    fs::write(&e.config, config).unwrap();
    ok(&e
        .seat("proj-a", &["sentinel", "unignore", "allow-list@sub"])
        .output()
        .unwrap());
    assert!(!read(&e.config).contains("allow-list@sub"));
}

#[test]
fn sentinel_counts_sessions_below_a_project_and_leaves_codex_seats_out() {
    let e = setup();
    let config = read(&e.config)
        + "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.codex-c\"\n[[folder]]\npath = \"~/proj-c\"\nowner = \"c\"\n";
    fs::write(&e.config, config).unwrap();
    for repo in ["proj-a", "proj-b", "proj-c"] {
        fs::create_dir_all(e.home.join(repo).join(".git")).unwrap();
        fs::write(e.home.join(repo).join("CLAUDE.md"), "x".repeat(45_000)).unwrap();
    }
    let session = |seat: &str, cwd: &Path| {
        let name: String = cwd
            .display()
            .to_string()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = e.home.join(seat).join("projects").join(name);
        fs::create_dir_all(&dir).unwrap();
        let line = serde_json::json!({ "cwd": cwd });
        fs::write(dir.join("s.jsonl"), format!("{{}}\n{line}\n")).unwrap();
    };
    // Below proj-a counts for it; beside proj-b, under a name that starts the same, doesn't.
    session(".seat-a", &e.home.join("proj-a").join("sub"));
    session(".seat-b", &e.home.join("proj-b-old"));
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-a"), "{t}");
    assert!(!t.contains("[instructions-size] ~/proj-b"), "{t}");
    // Only proj-b: the Codex seat's project is never checked, so never counted.
    assert!(
        t.contains("left out 1 project(s) with no session or prompt on record in 90 days (sentinel.idle_days; 0 checks them all)"),
        "{t}"
    );
}

/// Claude Code deletes terminal transcripts after `cleanupPeriodDays` (30 by default), well inside `idle_days`. The
/// prompt history it keeps still says the project was used.
#[test]
fn sentinel_knows_a_project_was_used_after_its_transcripts_are_gone() {
    let e = setup();
    for repo in ["proj-a", "proj-b"] {
        fs::create_dir_all(e.home.join(repo).join(".git")).unwrap();
        fs::write(e.home.join(repo).join("CLAUDE.md"), "x".repeat(45_000)).unwrap();
    }
    let prompt = |cwd: PathBuf, days: u64| {
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        let ms = at
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        serde_json::json!({ "display": "hi", "project": cwd, "timestamp": ms }).to_string()
    };
    // proj-a: used 45 days ago, from a folder below it. proj-b: 200 days ago, and a sibling with a longer name today.
    let history = [
        "not json".to_string(),
        prompt(e.home.join("proj-a").join("sub"), 45),
        prompt(e.home.join("proj-b"), 200),
        prompt(e.home.join("proj-b-old"), 0),
    ];
    fs::create_dir_all(e.home.join(".seat-a")).unwrap();
    fs::write(e.home.join(".seat-a/history.jsonl"), history.join("\n")).unwrap();
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-a"), "{t}");
    assert!(!t.contains("[instructions-size] ~/proj-b"), "{t}");
    assert!(
        t.contains("left out 1 project(s) with no session or prompt on record in 90 days"),
        "{t}"
    );
}

/// The sentinel judges a project by its settings files. One that can't be parsed is named, not read as empty: an
/// empty settings.local.json would say a preset drifted and that MCP servers already turned off are unused.
#[test]
fn sentinel_names_a_damaged_settings_file_instead_of_judging_it_empty() {
    let e = setup();
    let proj = e.home.join("proj-a");
    fs::create_dir_all(proj.join(".git")).unwrap();
    fs::create_dir_all(proj.join(".claude/skills/one")).unwrap();
    fs::write(
        proj.join(".claude/skills/one/SKILL.md"),
        "---\nname: one\ndescription: d\n---\n",
    )
    .unwrap();
    fs::write(proj.join(".claude/settings.local.json"), "{ not json").unwrap();
    let name: String = proj
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = e.home.join(".seat-a/projects").join(name);
    fs::create_dir_all(&dir).unwrap();
    let line = serde_json::json!({ "cwd": proj });
    fs::write(dir.join("s.jsonl"), format!("{{}}\n{line}\n")).unwrap();
    // The seat's plugin list, damaged too: the seat's Skill listing can't be counted.
    fs::create_dir_all(e.home.join(".seat-a/plugins")).unwrap();
    fs::write(
        e.home.join(".seat-a/plugins/installed_plugins.json"),
        "{ not json",
    )
    .unwrap();
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("[unreadable] ~/proj-a"), "{t}");
    assert!(t.contains("settings.local.json is damaged"), "{t}");
    assert!(t.contains("[unreadable] seat a"), "{t}");
    assert!(t.contains("installed_plugins.json is damaged"), "{t}");
    assert!(!t.contains("[allow-list] ~/proj-a"), "{t}");
}

#[cfg(unix)]
#[test]
fn clean_project_prunes_a_piled_up_allow_list_and_keeps_the_rest() {
    let e = setup();
    let local = e.home.join("old/.claude/settings.local.json");
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    let before = r#"{"permissions":{"allow":["Bash(cargo test:*)","Bash(ls -la /tmp)","Bash(git status)","Read(**)","Read(**)"],"deny":["Bash(rm:*)"]},"enableAllProjectMcpServers":false}"#;
    fs::write(&local, before).unwrap();

    let t = ok(&e
        .seat("", &["clean", "--project", "~/old"])
        .output()
        .unwrap());
    assert!(
        t.contains("5 allow rule(s), 2 of them exact Bash commands, 1 repeated"),
        "{t}"
    );
    assert!(
        t.contains("would keep 2 rule(s): Bash(cargo test:*), Read(**)"),
        "{t}"
    );
    assert!(
        t.contains("enableAllProjectMcpServers") && t.contains("permissions.deny"),
        "{t}"
    );
    assert!(t.contains("nothing done"), "{t}");
    assert_eq!(read(&local), before);

    // A person's to do, and it asks first.
    let o = e
        .seat("", &["clean", "--project", "~/old", "--apply", "--yes"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let o = e
        .seat("", &["clean", "--project", "~/old", "--apply"])
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("--yes"),
        "{}",
        text(&o)
    );
    assert_eq!(read(&local), before);

    let t = ok(&e
        .seat("", &["clean", "--project", "~/old", "--apply", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("pruned: 2 rule(s) kept"), "{t}");
    let after: serde_json::Value = serde_json::from_str(&read(&local)).unwrap();
    assert_eq!(
        after["permissions"]["allow"],
        serde_json::json!(["Bash(cargo test:*)", "Read(**)"])
    );
    assert_eq!(
        after["permissions"]["deny"],
        serde_json::json!(["Bash(rm:*)"])
    );
    assert_eq!(
        after["enableAllProjectMcpServers"],
        serde_json::json!(false)
    );
    let trash = e.home.join(if cfg!(target_os = "macos") {
        ".Trash"
    } else {
        ".local/share/Trash/files"
    });
    assert_eq!(read(&trash.join("settings.local.json")), before);

    // Nothing left to prune.
    let t = ok(&e
        .seat("", &["clean", "--project", "~/old"])
        .output()
        .unwrap());
    assert!(t.contains("nothing to prune"), "{t}");
    let t = text(
        &e.seat("", &["clean", "--project", "~/nowhere"])
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("no ~/nowhere/.claude/settings.local.json"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn clean_apply_moves_to_the_trash_and_only_what_was_asked_for() {
    let e = messy();
    let trash = e.home.join(if cfg!(target_os = "macos") {
        ".Trash"
    } else {
        ".local/share/Trash/files"
    });
    let gone = e
        .home
        .join(".seat-a/projects")
        .join(session_folder(&e.home.join("gone")));
    let o = e
        .seat("start", &["clean", "--apply", "--yes"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(!e.home.join("Library/Caches/claude-cli-nodejs").exists());
    assert!(trash.join("claude-cli-nodejs/f").exists());
    assert!(!e.home.join("data/usage/gone.json").exists());
    assert!(e.home.join("data/usage/a.json").exists());
    assert!(e.home.join(".claude-old").exists() && gone.exists());

    let o = e
        .seat(
            "start",
            &["clean", "--apply", "--orphans", "--stale", "--yes"],
        )
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(!gone.exists() && !e.home.join(".claude-old").exists());
    assert!(trash.join(".claude-old/projects/x/s.jsonl").exists());
    assert!(
        !e.home
            .join("Library/Application Support/Claude-old")
            .exists()
    );
    for kept in [
        ".claude",
        ".claude-swap-backup",
        ".claude-mem",
        ".seat-a/.claude.json",
        "Library/Application Support/Claude",
        "Library/Application Support/Claude-a",
    ] {
        assert!(e.home.join(kept).exists(), "{kept}");
    }
    assert!(
        e.home
            .join(".seat-a/projects")
            .join(session_folder(&e.home.join("proj-a")))
            .exists()
    );
}

/// Links lead `--apply` to what must stay: none of it may be offered, let alone moved.
#[cfg(unix)]
#[test]
fn clean_never_follows_a_link_to_what_must_stay() {
    use std::os::unix::fs::symlink;
    let e = messy();
    let h = &e.home;
    // ~/.claude kept in a dotfiles-like folder, the seat's sessions shared with it, a Codex home by variable, a seat
    // that links one level down, and caches that live outside the home folder.
    fs::rename(h.join(".claude"), h.join(".claude-main")).unwrap();
    symlink(h.join(".claude-main"), h.join(".claude")).unwrap();
    put(h.join(".codex-env/auth.json"));
    put(h.join(".claude-lib/projects/f"));
    fs::create_dir_all(h.join(".seat-b/skills")).unwrap();
    symlink(h.join(".claude-lib"), h.join(".seat-b/skills/lib")).unwrap();
    fs::rename(h.join(".seat-a/projects"), h.join(".claude/shared")).unwrap();
    symlink(h.join(".claude/shared"), h.join(".seat-a/projects")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::rename(h.join("Library/Caches"), outside.path().join("Caches")).unwrap();
    symlink(outside.path().join("Caches"), h.join("Library/Caches")).unwrap();
    put(h.join("Library/Application Support/Claude-3p/f"));

    let o = e
        .seat(
            "start",
            &["clean", "--apply", "--orphans", "--stale", "--yes"],
        )
        .env("CODEX_HOME", h.join(".codex-env"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let gone = session_folder(&h.join("gone"));
    for kept in [
        h.join(".claude-main/projects/x/s.jsonl"),
        h.join(".codex-env/auth.json"),
        h.join(".claude-lib/projects/f"),
        h.join(".claude-main/shared").join(gone).join("s.jsonl"),
        outside.path().join("Caches/claude-cli-nodejs/f"),
        h.join("Library/Application Support/Claude-3p/f"),
    ] {
        assert!(kept.exists(), "{}: {}", kept.display(), text(&o));
    }
    assert!(!h.join(".claude-old").exists());
}

/// With a folder given relative to wherever `seat` runs, no folder can safely be called unused.
#[test]
fn clean_calls_nothing_unused_next_to_a_relative_seat_folder() {
    let e = messy();
    let mut config = fs::read_to_string(&e.config).unwrap();
    config.push_str("\n[[seat]]\nname = \"r\"\nconfig_dir = \".claude-old\"\n");
    fs::write(&e.config, config).unwrap();
    let o = e.seat("start", &["clean", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["moved_by"] != "orphans"),
        "{v}"
    );
}

#[test]
fn clean_keychain_names_whose_each_login_item_is() {
    let e = messy();
    let service = |d: &str| seatwise::usage::keychain_service_for(&e.home.join(d), false);
    let dump = e.home.join("keychain-dump");
    let item = |s: &str| {
        format!("    \"acct\"<blob>=\"someone@example.com\"\n    \"svce\"<blob>=\"{s}\"\n")
    };
    fs::write(
        &dump,
        [
            service(".seat-a"),
            service(".claude-old"),
            "Claude Code-credentials-0badc0de".into(),
            "Some Other App".into(),
        ]
        .map(|s| item(&s))
        .concat(),
    )
    .unwrap();
    let o = e
        .seat("start", &["clean", "--keychain"])
        .env("SEATWISE_KEYCHAIN_DUMP", &dump)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let t = text(&o).replace('\\', "/");
    let line = |s: &str| {
        t.lines()
            .find(|l| l.contains(s))
            .unwrap_or_else(|| panic!("{s}: {t}"))
    };
    assert!(line(&service(".seat-a")).contains("seat a"), "{t}");
    assert!(
        line(&service(".claude-old")).contains("~/.claude-old, which no seat uses"),
        "{t}"
    );
    assert!(line("0badc0de").contains("no folder"), "{t}");
    assert!(!t.contains("Other App") && !t.contains("someone"), "{t}");
}

#[test]
fn term_prints_the_command_for_the_desktop_project_and_seat() {
    let e = setup_with(r#"terminal.profile = "light""#);
    // As a desktop or CLI session of seat a would call it from its skill.
    let out = e
        .seat("", &["term", "--print"])
        .env("CLAUDE_CONFIG_DIR", e.home.join(".seat-a"))
        .env("CLAUDE_PROJECT_DIR", e.home.join("proj-a"))
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains(&p(&e.home.join("proj-a"))), "{t}");
    assert!(
        t.contains("'--with' 'light' 'a'") || t.contains(r#""--with" "light" "a""#),
        "{t}"
    );

    // The desktop app only exports its org: the seat pinned to it.
    let t = text(
        &e.seat(
            "proj-a",
            &["term", "--print", "--with", "heavy", "--", "--continue"],
        )
        .env("CLAUDE_CODE_ORGANIZATION_UUID", "org-a")
        .output()
        .unwrap(),
    );
    assert!(
        t.contains("heavy") && (t.contains("'a'") || t.contains("\"a\"")),
        "{t}"
    );
    assert!(t.contains("--continue") && !t.contains("light"), "{t}");
}

#[test]
fn run_with_a_profile_passes_session_settings_only() {
    let e = setup();
    let out = e
        .seat("proj-a", &["run", "--with", "light", "a"])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains("--settings") && t.contains(r#""model":"sonnet""#),
        "{t}"
    );
    assert!(
        !fs::read_to_string(e.home.join(".seat-a/settings.json"))
            .unwrap_or_default()
            .contains("sonnet"),
        "session only"
    );
    assert!(
        !e.seat("proj-a", &["run", "--with", "nope", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn home_repo_points_only_to_the_seats_own_repos() {
    let e = setup();
    for repo in ["proj-a", "proj-a/nested", "proj-b"] {
        fs::create_dir_all(e.home.join(repo).join(".git")).unwrap();
    }
    fs::write(e.home.join("proj-a/README.md"), "# Alpha service\n").unwrap();
    let out = e.seat("", &["home", "init", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let home = e.home.join("a-home");
    let agents = read(&home.join("AGENTS.md"));
    assert!(
        agents.contains("- proj-a (Alpha service): ~/proj-a."),
        "{agents}"
    );
    assert!(
        !agents.contains("nested") && !agents.contains("proj-b"),
        "{agents}"
    );
    assert_eq!(read(&home.join("CLAUDE.md")), "@AGENTS.md\n");
    assert!(read(&e.config).contains(r#"home = "~/a-home""#));
    // What to do next, in the words of someone who just made it.
    let said = text(&out);
    assert!(said.contains("seat run --home a"), "{said}");
    assert!(said.contains("desktop app"), "{said}");
    assert!(said.contains("seat group add"), "{said}");

    // --home starts in it, and its skills reach the seat.
    fs::create_dir_all(home.join("skills/mine")).unwrap();
    fs::write(home.join("skills/mine/SKILL.md"), "---\nname: mine\n---\n").unwrap();
    let out = e.seat("proj-a", &["run", "--home", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(e.home.join(".seat-a/skills/mine/SKILL.md").is_file());

    // Mentioning another seat's folder is flagged.
    fs::write(home.join("AGENTS.md"), agents + "\nAlso see ~/proj-b\n").unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("home repo mentions ~/proj-b"), "{t}");

    // One it can't read is named, not taken as mentioning nothing.
    fs::write(home.join("AGENTS.md"), [0xff, 0xfe, b'~']).unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("whether its home repo mentions another seat's folder is unknown")
            && t.contains("AGENTS.md"),
        "{t}"
    );
}

#[test]
fn skills_install_into_the_seat_with_the_binary_path() {
    let e = setup();
    let out = e.seat("", &["skills", "install", "a"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let out = text(&out);
    assert!(out.contains("/seatwise:hybrid"), "{out}");
    let plugin = e.home.join(".seat-a/seatwise-plugins");
    let skill = read(&plugin.join("plugins/seatwise/skills/terminal/SKILL.md"));
    assert!(skill.starts_with("---\nname: terminal"), "{skill}");
    assert!(plugin.join(".claude-plugin/marketplace.json").is_file());
    let settings = read(&e.home.join(".seat-a/settings.json"));
    assert!(
        settings.contains("\"seatwise@seatwise\": true"),
        "{settings}"
    );
    // Registered through `claude plugin`, in the seat's own folder.
    assert!(
        e.home
            .join(".seat-a/plugins/installed_plugins.json")
            .is_file(),
        "{out}"
    );
    assert!(
        !skill.contains("{{seat}}") && skill.contains(env!("CARGO_BIN_EXE_seat")),
        "{skill}"
    );
    assert!(
        !e.home.join(".seat-b/seatwise-plugins").exists(),
        "only the seat asked for"
    );
    let t = text(
        &e.seat("", &["skills", "show", "/seatwise:home"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("name: home"), "{t}");
}

#[test]
fn a_damaged_plugin_record_is_named_not_read_as_no_plugins() {
    let e = setup();
    let record = e.home.join(".seat-a/plugins/installed_plugins.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, "{\"plugins\": {\"seatwise@seatwise\"").unwrap();
    let out = e.seat("", &["skills", "install", "a"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("installed_plugins.json"),
        "the file is named: {t}"
    );
    assert_eq!(
        read(&record),
        "{\"plugins\": {\"seatwise@seatwise\"",
        "and left as it is"
    );
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("installed_plugins.json"), "{t}");
}

#[test]
fn codex_seats_get_their_own_home_hooks_and_guard() {
    let e = setup();
    fs::create_dir_all(e.home.join(".seat-c")).unwrap();
    fs::create_dir_all(e.home.join("proj-c")).unwrap();
    let mut cfg = read(&e.config);
    cfg += "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-c\"\n[[folder]]\npath = \"~/proj-c\"\nowner = \"c\"\n";
    fs::write(&e.config, cfg).unwrap();
    let fake_codex = e
        .home
        .join(format!("fake-codex{}", std::env::consts::EXE_SUFFIX));
    copy_seat(&fake_codex);

    let out = e
        .seat("proj-c", &["run", "auto"])
        .env("SEATWISE_CODEX", &fake_codex)
        .env("OPENAI_API_KEY", "leaked")
        .output()
        .unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(
        t.contains(&format!("CODEX={}", p(&e.home.join(".seat-c")))),
        "{t}"
    );
    assert!(t.contains("CFG=\n") || t.contains("CFG=\r\n"), "{t}");
    assert!(t.contains("SEAT=c"), "{t}");

    let out = e.seat("", &["install-hooks", "c"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let hooks = read(&e.home.join(".seat-c/hooks.json"));
    assert!(
        hooks.contains("hook tool c") && hooks.contains("UserPromptSubmit"),
        "{hooks}"
    );
    assert!(!e.home.join(".seat-c/settings.json").exists());

    // An apply_patch into another seat's folder is blocked; its own folder is fine.
    let patch = |file: &str| {
        serde_json::json!({
            "tool_name": "apply_patch",
            "cwd": p(&e.home.join("proj-c")),
            "tool_input": { "command": format!("*** Begin Patch\n*** Update File: {file}\n@@\n-a\n+b\n*** End Patch\n") }
        })
    };
    let out = e.hook("tool", "c", patch(&p(&e.home.join("proj-b/x.rs"))));
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let out = e.hook("tool", "c", patch("src/main.rs"));
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));

    let list = text(&e.seat("", &["list"]).output().unwrap());
    assert!(list.contains("c [codex]"), "{list}");
    let t = text(&e.seat("", &["usage", "c"]).output().unwrap());
    assert!(t.contains("runs Codex"), "{t}");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("/hooks"), "{t}");
}

fn ok(o: &Output) -> String {
    let t = text(o);
    assert!(o.status.success(), "{t}");
    t
}

#[test]
fn a_recorded_account_without_a_login_is_signed_out() {
    let e = setup_with("");
    fs::remove_file(e.home.join(".seat-a/.credentials.json")).unwrap();
    let list = ok(&e.seat("", &["list"]).output().unwrap());
    let row = list.lines().find(|l| l.starts_with("a ")).unwrap();
    assert!(
        row.contains("signed out (login gone)") && row.contains("SIGNED OUT"),
        "{list}"
    );
    assert!(
        !row.contains(" ok "),
        "not 'identity ok' without a login: {list}"
    );
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("seat 'a' is signed out") && t.contains("`seat login a`"),
        "{t}"
    );
    // Claude Code's default folder coming back while no seat uses it is reported.
    assert!(!t.contains("no seat uses it"), "{t}");
    // Only folders the desktop app or a tool left behind (empty ones, a skill) are an info line, not a warning.
    fs::create_dir_all(e.home.join(".claude/bridge-spawn")).unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("info   ~/.claude holds no settings or sessions, only: bridge-spawn")
            && !t.contains("no seat uses it"),
        "{t}"
    );
    fs::write(e.home.join(".claude/CLAUDE.md"), "x").unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("warn   ~/.claude holds settings or sessions but no seat uses it"),
        "{t}"
    );
}

// A process list that can't be read is not an empty one. `SEATWISE_DESKTOP_PS` naming a folder stands for a `ps`
// that fails, `SEATWISE_PS_UNREADABLE` for a session list that does.
#[test]
fn removing_a_seat_is_refused_when_the_processes_cannot_be_listed() {
    let e = setup_with("");
    for (name, value) in [
        ("SEATWISE_DESKTOP_PS", e.home.join("start")),
        ("SEATWISE_PS_UNREADABLE", PathBuf::from("1")),
    ] {
        let out = e
            .seat("", &["remove", "b", "--purge", "--yes"])
            .env(name, value)
            .output()
            .unwrap();
        let t = text(&out);
        assert!(!out.status.success() && t.contains("process list"), "{t}");
        assert!(e.home.join(".seat-b").is_dir(), "{name}: {t}");
        assert!(
            fs::read_to_string(&e.config)
                .unwrap()
                .contains("name = \"b\"")
        );
    }
}

#[test]
fn desktop_commands_do_not_take_an_unreadable_process_list_for_no_app() {
    let e = setup_with("");
    let data = e.home.join("Library/Application Support/Claude-gone");
    fs::create_dir_all(&data).unwrap();
    let blind = |args: &[&str]| {
        e.seat("", args)
            .env("SEATWISE_DESKTOP_PS", e.home.join("start"))
            .env("SEATWISE_OPEN", &e.fake_claude)
            .output()
            .unwrap()
    };
    for args in [
        &["desktop", "b"][..],
        &["desktop", "b", "--quit"],
        &["desktop"],
    ] {
        let t = text(&blind(args));
        assert!(
            t.contains("process list") && !t.contains("isn't running") && !t.contains("ARGS="),
            "{args:?}: {t}"
        );
        assert!(!t.contains("no Claude desktop instance"), "{args:?}: {t}");
    }
    // Only macOS has the desktop app, so only there does `show` say whether it runs.
    let t = text(&blind(&["show", "b"]));
    assert!(!t.contains("not running"), "{t}");
    assert!(!cfg!(target_os = "macos") || t.contains("unknown"), "{t}");
    let t = text(&blind(&["doctor"]));
    assert!(t.contains("process list"), "{t}");
    let t = ok(&blind(&["clean", "--apply", "--orphans", "--yes"]));
    assert!(data.is_dir(), "{t}");
}

// The same, with the real listing failing rather than a stand-in: macOS lets no sandboxed process start `/bin/ps`,
// which is setuid, and `process-info*` denied also takes the session list away.
#[cfg(target_os = "macos")]
#[test]
fn a_process_list_the_system_refuses_is_not_an_empty_one() {
    let e = setup_with("");
    let refused = |profile: &str, args: &[&str]| {
        let seat = e.seat("", args);
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.args(["-p", profile])
            .arg(seat.get_program())
            .args(seat.get_args())
            .current_dir(seat.get_current_dir().unwrap());
        for (name, value) in seat.get_envs() {
            match value {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            };
        }
        let out = cmd
            .env_remove("SEATWISE_DESKTOP_PS")
            .env("SEATWISE_OPEN", &e.fake_claude)
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let no_ps = "(version 1)(allow default)";
    let nothing = "(version 1)(allow default)(deny process-info*)";
    for profile in [no_ps, nothing] {
        let (ok, t) = refused(profile, &["desktop", "b"]);
        assert!(
            !ok && t.contains("process list") && !t.contains("ARGS="),
            "{t}"
        );
        let (ok, t) = refused(profile, &["remove", "b", "--purge", "--yes"]);
        assert!(!ok && t.contains("process list"), "{t}");
        assert!(e.home.join(".seat-b").is_dir(), "{t}");
    }
    let (ok, t) = refused(nothing, &["ps"]);
    assert!(!ok && t.contains("process list"), "{t}");
}

/// Opening the desktop app is a start: the seat is brought in line by the same steps as `seat run` (guard hooks,
/// shared files), and a guarded seat whose hooks can't be put back is not opened.
#[test]
fn desktop_brings_the_seat_in_line_like_a_run() {
    let e = setup();
    let cfg = read(&e.config).replace(
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\n        share = [\"skills/s1\"]",
    );
    fs::write(&e.config, cfg).unwrap();
    fs::create_dir_all(e.home.join("shared/skills/s1")).unwrap();
    fs::write(e.home.join("shared/skills/s1/SKILL.md"), "v1").unwrap();
    let settings = e.home.join(".seat-a/settings.json");
    let _ = fs::remove_file(&settings);
    let desktop = || {
        e.seat("", &["desktop", "a"])
            .env("SEATWISE_OPEN", &e.fake_claude)
            .output()
            .unwrap()
    };
    let t = ok(&desktop());
    assert!(t.contains("ARGS=-n -a"), "{t}");
    assert!(t.contains("guard hooks installed"), "{t}");
    let v = fs::read_to_string(&settings).unwrap();
    assert!(v.contains("hook tool a --contract"), "{v}");
    assert_eq!(read(&e.home.join(".seat-a/skills/s1/SKILL.md")), "v1");
    // Hooks can't be written (settings.json isn't JSON): a strict seat's app is not opened.
    fs::write(&settings, "{ not json").unwrap();
    let out = desktop();
    let t = text(&out);
    assert!(!out.status.success() && !t.contains("ARGS="), "{t}");
    assert!(t.contains("couldn't be put back"), "{t}");
}

#[test]
fn desktop_starts_each_seat_once_with_its_own_data_folder_and_environment() {
    let e = setup_with("");
    let ps = e.home.join("ps.txt");
    let support = e.home.join("Library/Application Support");
    let desktop = |args: &[&str], processes: &str| {
        fs::write(&ps, processes).unwrap();
        e.seat("", args)
            .env("SEATWISE_OPEN", &e.fake_claude)
            .env("SEATWISE_DESKTOP_PS", &ps)
            .output()
            .unwrap()
    };
    let app = "/Applications/Claude.app/Contents/MacOS/Claude";

    // Nothing runs: start it, with the seat's own data folder and environment.
    let t = ok(&desktop(&["desktop", "b"], ""));
    assert!(
        t.contains(&format!(
            "ARGS=-n -a /Applications/Claude.app --env CLAUDE_CONFIG_DIR={} --env SEATWISE_SEAT=b --env BROWSER=",
            e.home.join(".seat-b").display()
        )),
        "{t}"
    );
    assert!(
        t.contains(&format!(
            "--args --user-data-dir={}",
            support.join("Claude-b").display()
        )),
        "{t}"
    );
    assert!(t.contains("started the desktop app on seat 'b'"), "{t}");
    assert!(!t.contains("note:"), "nothing else runs: {t}");

    // Already running on that data folder: never a second instance.
    let running_b = format!(
        "100\tSun Nov 22 22:43:01 2026\t{app} --user-data-dir={}\tSEATWISE_SEAT=b CLAUDE_CONFIG_DIR={} BROWSER=/old/copy-link\n",
        support.join("Claude-b").display(),
        e.home.join(".seat-b").display()
    );
    let t = ok(&desktop(&["desktop", "b"], &running_b));
    assert!(t.contains("already running (pid 100"), "{t}");
    assert!(!t.contains("ARGS="), "{t}");
    assert!(t.contains("older setup (BROWSER differ)"), "{t}");

    // A first sign-in while another instance runs: say how to avoid the stuck Google sign-in.
    let t = ok(&desktop(&["desktop", "a"], &running_b));
    assert!(
        t.contains("note: seat 'a' has no desktop data folder yet") && t.contains("email"),
        "{t}"
    );
    assert!(t.contains("ARGS=-n -a"), "{t}");

    // Doctor: an instance without a seat, a stale one, and two on one data folder.
    let dock = format!("200\tSun Nov 22 23:00:00 2026\t{app}\tPATH=/usr/bin\n");
    let t = text(&desktop(
        &["doctor"],
        &format!("{running_b}{dock}{running_b}"),
    ));
    assert!(t.contains("runs without a seat (pid 200"), "{t}");
    assert!(t.contains("restart the 'b' desktop"), "{t}");
    assert!(
        t.contains("two Claude desktop instances share one data folder"),
        "{t}"
    );

    // The list of running instances.
    let t = ok(&desktop(&["desktop"], &format!("{running_b}{dock}")));
    assert!(
        t.contains("seat b") && t.contains("no seat") && t.contains("main.log"),
        "{t}"
    );

    // The app's default data folder: no --user-data-dir.
    let mut cfg = read(&e.config);
    cfg = cfg.replacen(
        "name = \"a\"",
        "name = \"a\"\ndesktop = { user_data_dir = \"default\" }",
        1,
    );
    fs::write(&e.config, cfg).unwrap();
    let t = ok(&desktop(&["desktop", "a"], ""));
    assert!(
        t.contains("ARGS=-n -a") && !t.contains("--user-data-dir"),
        "{t}"
    );

    // Opened from the Dock on that folder: the seat's desktop login, but Code sessions from ~/.claude, so the
    // seat's sessions look gone. Say so and how to get them back, instead of "already running".
    let out = desktop(&["desktop", "a"], &dock);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("seat 'a''s data folder runs without the seat (pid 200")
            && t.contains("Nothing is lost")
            && t.contains("resolution: seat desktop a --quit (or Cmd-Q in that window), then: seat desktop a --own-folder"),
        "{t}"
    );
    assert!(!t.contains("ARGS="), "{t}");
    let t = text(&desktop(&["doctor"], &dock));
    assert!(
        t.contains("seat 'a''s data folder runs without the seat")
            && t.contains("Run `seat desktop a --quit`, then `seat desktop a --own-folder`"),
        "{t}"
    );
    let t = ok(&desktop(&["desktop"], &dock));
    assert!(t.contains("no seat (on a's data)"), "{t}");

    // The lasting fix: move the seat out of the default folder, so a Dock launch can't land on its data.
    let t = text(&desktop(&["doctor"], ""));
    assert!(
        t.contains("seat 'a' desktop uses the app's default data folder"),
        "{t}"
    );
    fs::create_dir_all(support.join("Claude/claude-code-sessions")).unwrap();
    fs::write(support.join("Claude/marker"), "login").unwrap();
    let session = |root: &str| {
        format!(
            "{{\"cwd\":\"{}/scratch-workspaces/x\",\"other\":\"{}/Claude-b/y\"}}",
            support.join(root).display(),
            support.display()
        )
    };
    fs::write(
        support.join("Claude/claude-code-sessions/s.json"),
        session("Claude"),
    )
    .unwrap();
    let out = desktop(&["desktop", "a", "--own-folder"], &dock);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("resolution: seat desktop a --quit (or Cmd-Q in that window), then: seat desktop a --own-folder"),
        "{t}"
    );
    assert!(
        support.join("Claude/marker").exists(),
        "nothing moved while it runs"
    );
    let t = ok(&desktop(&["desktop", "a", "--own-folder"], ""));
    assert!(
        t.contains("moved") && t.contains("user_data_dir = \"default\" removed"),
        "{t}"
    );
    assert_eq!(read(&support.join("Claude-a/marker")), "login");
    assert_eq!(
        read(&support.join("Claude-a/claude-code-sessions/s.json")),
        session("Claude-a"),
        "paths into the old folder follow it; other folders' paths stay"
    );
    assert!(t.contains("pointed 1 file(s)"), "{t}");
    assert!(!support.join("Claude").exists());
    assert!(
        !read(&e.config).contains("user_data_dir"),
        "{}",
        read(&e.config)
    );
    let t = ok(&desktop(&["desktop", "a"], ""));
    assert!(
        t.contains(&format!(
            "--user-data-dir={}",
            support.join("Claude-a").display()
        )),
        "{t}"
    );
    let t = ok(&desktop(&["desktop", "a", "--own-folder"], ""));
    assert!(t.contains("already has a data folder of its own"), "{t}");
    let t = text(&desktop(&["doctor"], ""));
    assert!(!t.contains("uses the app's default data folder"), "{t}");

    // A shell command per seat.
    let sh = ok(&e
        .seat("", &["shell-init", "zsh"])
        .env("SEATWISE_DESKTOP_SHELL", "1")
        .output()
        .unwrap());
    assert!(
        sh.contains("function claude-desktop-a {") && sh.contains("desktop a; }"),
        "{sh}"
    );
}

#[cfg(unix)]
#[test]
fn desktop_quit_and_restart_ask_the_seats_window_to_quit_and_wait_for_it() {
    let e = setup_with("");
    let ps = e.home.join("ps.txt");
    let killed = e.home.join("killed.txt");
    // The stand-in for `kill`: records its arguments, and the window goes (the process list empties).
    let kill = e.home.join("fake-kill");
    executable(
        &kill,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\n: > '{}'\n",
            killed.display(),
            ps.display()
        ),
    );
    let support = e.home.join("Library/Application Support");
    let desktop = |args: &[&str], processes: &str| {
        fs::write(&ps, processes).unwrap();
        e.seat("", args)
            .env("SEATWISE_OPEN", &e.fake_claude)
            .env("SEATWISE_DESKTOP_PS", &ps)
            .env("SEATWISE_KILL", &kill)
            .output()
            .unwrap()
    };
    let app = "/Applications/Claude.app/Contents/MacOS/Claude";

    let t = ok(&desktop(&["desktop", "b", "--quit"], ""));
    assert!(t.contains("seat 'b' desktop isn't running"), "{t}");
    assert!(!killed.exists(), "nothing to quit");

    // A Claude opened from the Dock on seat b's folder is b's window too: quit it, then start it on the seat.
    let dock_on_b = format!(
        "300\tSun Nov 22 23:00:00 2026\t{app} --user-data-dir={}\tPATH=/usr/bin\n",
        support.join("Claude-b").display()
    );
    let t = ok(&desktop(&["desktop", "b", "--restart"], &dock_on_b));
    assert!(t.contains("quit seat 'b' desktop (pid 300"), "{t}");
    assert!(t.contains("started the desktop app on seat 'b'"), "{t}");
    assert!(t.contains("--env SEATWISE_SEAT=b"), "{t}");
    assert_eq!(fs::read_to_string(&killed).unwrap(), "-TERM 300\n");

    // Another seat's window is left alone.
    let t = ok(&desktop(&["desktop", "a", "--quit"], &dock_on_b));
    assert!(t.contains("seat 'a' desktop isn't running"), "{t}");
    assert_eq!(fs::read_to_string(&killed).unwrap(), "-TERM 300\n");

    let t = text(&desktop(&["desktop", "b", "--quit", "--restart"], ""));
    assert!(t.contains("cannot be used with"), "{t}");
}

#[cfg(unix)]
#[test]
fn several_seat_desktops_get_a_doctor_note_and_an_update_that_only_plans_without_yes() {
    let e = setup_with("");
    let app = e.home.join("Claude.app");
    fs::create_dir_all(app.join("Contents")).unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>1.2.3</string></dict>",
    )
    .unwrap();
    let shown = app.display().to_string().replace('\\', "/");
    let config = fs::read_to_string(&e.config).unwrap().replace(
        "[[folder]]\n        path = \"~/proj-a\"\n",
        &format!("[seat.desktop]\n        app = \"{shown}\"\n        [[folder]]\n        path = \"~/proj-a\"\n"),
    );
    // Seat a (the first one) runs the same bundle.
    let config = config.replace(
        "org_uuid = \"org-a\"\n",
        &format!("org_uuid = \"org-a\"\n        [seat.desktop]\n        app = \"{shown}\"\n"),
    );
    fs::write(&e.config, config).unwrap();
    let support = e.home.join("Library/Application Support");
    let ps = e.home.join("ps.txt");
    // The updater's cache, with nothing downloaded yet.
    let shipit = e.home.join("shipit");
    fs::create_dir_all(&shipit).unwrap();
    let window = |pid: u32, seat: &str| {
        format!(
            "{pid}\tSun Nov 22 23:00:00 2026\t{}/Contents/MacOS/Claude --user-data-dir={}\tSEATWISE_SEAT={seat}\n",
            app.display(),
            support.join(format!("Claude-{seat}")).display()
        )
    };
    let run = |args: &[&str], processes: &str| {
        fs::write(&ps, processes).unwrap();
        e.seat("", args)
            .env("SEATWISE_DESKTOP_PS", &ps)
            .env("SEATWISE_OPEN", &e.fake_claude)
            .env("SEATWISE_KILL", &e.fake_claude)
            .env("SEATWISE_SHIPIT", &shipit)
            .output()
            .unwrap()
    };
    let one = window(300, "a");
    let two = window(300, "a") + &window(301, "b");

    let t = text(&run(&["doctor"], &one));
    assert!(!t.contains("seat desktop --update"), "{t}");
    let t = text(&run(&["doctor"], &two));
    assert!(
        t.contains("share one updater cache") && t.contains("seat desktop --update"),
        "{t}"
    );

    // Nothing downloaded: nothing to quit or wait for.
    let t = ok(&run(&["desktop", "--update"], &two));
    assert!(t.contains("nothing to update"), "{t}");
    assert!(!t.contains("would quit"), "{t}");

    // The updater has a newer version waiting.
    let staged = shipit.join("update.ABC/Claude.app");
    fs::create_dir_all(staged.join("Contents")).unwrap();
    fs::write(
        staged.join("Contents/Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>1.3.0</string></dict>",
    )
    .unwrap();
    fs::write(
        shipit.join("ShipItState.plist"),
        format!(
            "{{\"updateBundleURL\": \"file://{}/\"}}",
            staged.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    let t = ok(&run(&["desktop", "--update"], &two));
    assert!(t.contains("version 1.3.0 is downloaded"), "{t}");
    assert!(t.contains("would quit the desktop app of: a, b"), "{t}");
    assert!(t.contains("version 1.2.3"), "{t}");
    assert!(t.contains("nothing done"), "{t}");
    assert!(!t.contains("ARGS="), "nothing was started: {t}");

    // From inside a session it could close the window it runs in.
    fs::write(&ps, &two).unwrap();
    let out = e
        .seat("", &["desktop", "--update", "--yes"])
        .env("SEATWISE_DESKTOP_PS", &ps)
        .env("SEATWISE_OPEN", &e.fake_claude)
        .env("SEATWISE_KILL", &e.fake_claude)
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(text(&out).contains("done by a person"), "{}", text(&out));
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
}

#[test]
fn a_seat_whose_desktop_runs_in_the_default_folder_is_told_to_keep_it() {
    // Set up before seatwise (or by hand): the app runs in its default data folder, with the seat's config folder.
    let e = setup_with("");
    let ps = e.home.join("ps.txt");
    fs::write(
        &ps,
        format!(
            "300\tSun Nov 22 23:02:10 2026\t/Applications/Claude.app/Contents/MacOS/Claude\tPATH=/usr/bin CLAUDE_CONFIG_DIR={}\n",
            e.home.join(".seat-a").display()
        ),
    )
    .unwrap();
    let run = |args: &[&str]| {
        e.seat("", args)
            .env("SEATWISE_OPEN", &e.fake_claude)
            .env("SEATWISE_DESKTOP_PS", &ps)
            .output()
            .unwrap()
    };

    let t = ok(&run(&["desktop"]));
    assert!(
        t.contains("seat a ") && t.contains("user_data_dir = \"default\""),
        "{t}"
    );

    // Never a second, signed-out instance next to it.
    let t = ok(&run(&["desktop", "a"]));
    assert!(
        t.contains("already runs in the app's default data folder"),
        "{t}"
    );
    assert!(!t.contains("ARGS="), "{t}");

    let t = text(&run(&["doctor"]));
    assert!(
        t.contains("seat 'a' desktop runs in the app's default data folder")
            && t.contains("[--fix]"),
        "{t}"
    );
    assert!(
        !t.contains("runs without a seat") && !t.contains("restart the"),
        "{t}"
    );

    text(&run(&["doctor", "--fix"]));
    let cfg = read(&e.config);
    assert!(
        cfg.contains("[seat.desktop]\nuser_data_dir = \"default\""),
        "{cfg}"
    );
    assert!(
        cfg.find("[seat.desktop]") < cfg.find("name = \"b\""),
        "the table sits under seat a: {cfg}"
    );
    let t = text(&run(&["doctor"]));
    assert!(!t.contains("where its desktop login is"), "fixed: {t}");
    // Kept in the default folder, a Dock launch can still land on it: doctor points at the lasting fix.
    assert!(t.contains("`seat desktop a --own-folder`"), "{t}");
    let t = ok(&run(&["desktop", "a"]));
    assert!(t.contains("already running (pid 300"), "{t}");
}

#[test]
fn compaction_tiers_are_enforced_per_seat() {
    let e = setup_with("");
    let t = ok(&e.seat("", &["compact", "a", "sharp"]).output().unwrap());
    assert!(
        t.contains("sharp (150K) (seat)") && t.contains("settings.json"),
        "{t}"
    );
    assert!(read(&e.config).contains("compact = \"sharp\""));
    let settings = read(&e.home.join(".seat-a/settings.json"));
    assert!(
        settings.contains("\"autoCompactWindow\": 150000"),
        "{settings}"
    );

    // Every session gets it, over project settings; `--with` decides for one session.
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("\"autoCompactWindow\":150000"), "{t}");
    let t = ok(&e
        .seat("proj-a", &["run", "--with", "lazy", "a"])
        .output()
        .unwrap());
    assert!(t.contains("\"autoCompactWindow\":1000000"), "{t}");

    // Changed by hand (or by the desktop app): put back on the next start.
    fs::write(
        e.home.join(".seat-a/settings.json"),
        "{\"autoCompactWindow\": 900000}",
    )
    .unwrap();
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("compaction at sharp (150K) set"), "{t}");

    // A tier given to `seat profile` is the seat's compaction, not its usage profile.
    let t = ok(&e.seat("", &["profile", "a", "standard"]).output().unwrap());
    assert!(t.contains("standard (400K)"), "{t}");
    assert!(!read(&e.config).contains("profile = \"standard\""));

    // The global default, a seat that opts out, bad values.
    ok(&e.seat("", &["compact", "all", "250k"]).output().unwrap());
    ok(&e.seat("", &["compact", "b", "off"]).output().unwrap());
    let t = ok(&e.seat("", &["compact"]).output().unwrap());
    assert!(
        t.contains("global   250K") && t.contains("standard (400K) (seat)"),
        "{t}"
    );
    let out = e.seat("", &["compact", "a", "50k"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("100000"),
        "{}",
        text(&out)
    );
}

#[test]
fn the_settings_catalog_checks_presets_where_they_are_applied() {
    let e = setup_with(
        r#"[preset.fast]
        description = "code mode"
        [preset.fast.settings]
        effortLevel = "hihg"
        [preset.fast.settings.env]
        CLAUDE_CODE_EXPERIMENTAL_CODE_MODE = "1"
        [profile.disk]
        env = { CLAUDE_CODE_WARN_DISK_FREE_GIB = "5", CLAUDE_CODE_EXPERIMENTAL_CODE_MODE = "1" }
        [[group]]
        name = "g"
        paths = ["~/proj-a"]
        preset = "fast"
        apply = "project""#,
    );

    // Discovery: experimental settings, details, and typos.
    let t = ok(&e
        .seat("", &["settings", "search", "--experimental"])
        .output()
        .unwrap());
    assert!(t.contains("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"), "{t}");
    let t = ok(&e
        .seat("", &["settings", "show", "permissions.defaultMode"])
        .output()
        .unwrap());
    assert!(t.contains("auto: only in user, managed, session"), "{t}");
    let t = text(
        &e.seat("", &["settings", "show", "efortLevel"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("did you mean effortLevel?"), "{t}");

    // A bad value, and code mode in a project file, where Claude Code ignores it.
    let out = e
        .seat("", &["settings", "check", "fast", "--target", "local"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let t = text(&out);
    assert!(t.contains("effortLevel = \"hihg\" is not valid"), "{t}");
    assert!(
        t.contains("ignores CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"),
        "{t}"
    );
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("preset 'fast'") && t.contains("ignores CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"),
        "{t}"
    );
    let t = text(&e.seat("proj-a", &["explain"]).output().unwrap());
    assert!(t.contains("from the settings catalog"), "{t}");

    // As a session profile, code mode works; a launch-only variable reaches the process environment.
    let out = e
        .seat("proj-b", &["settings", "check", "disk"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let t = text(
        &e.seat("proj-b", &["run", "b", "--with", "disk"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("DISKWARN=5"), "{t}");
    assert!(
        t.contains("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"),
        "passed in --settings: {t}"
    );
}

#[test]
fn presets_are_built_one_valid_choice_at_a_time() {
    let e = setup_with("");
    let run = |args: &[&str]| e.seat("", args).output().unwrap();

    ok(&run(&[
        "preset",
        "new",
        "fast",
        "--from",
        "build",
        "--description",
        "build, faster",
    ]));
    let t = ok(&run(&[
        "preset",
        "set",
        "fast",
        "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE",
        "1",
    ]));
    assert!(t.contains("note:") && t.contains("experimental"), "{t}");
    ok(&run(&["preset", "set", "fast", "effortLevel", "high"]));

    // Refused: a bad value, a typo, and a documented clash. Nothing is written.
    let before = read(&e.config);
    for (args, why) in [
        (
            vec!["preset", "set", "fast", "effortLevel", "hihg"],
            "not valid",
        ),
        (
            vec!["preset", "set", "fast", "efortLevel", "high"],
            "did you mean effortLevel",
        ),
        (
            vec!["preset", "set", "fast", "CLAUDE_CODE_EFFORT_LEVEL", "low"],
            "overrides effortLevel",
        ),
    ] {
        let out = run(&args);
        assert!(!out.status.success(), "{args:?}");
        assert!(text(&out).contains(why), "{args:?}: {}", text(&out));
    }
    assert_eq!(read(&e.config), before);

    let cfg = read(&e.config);
    assert!(cfg.contains("[preset.fast.settings]"), "{cfg}");
    assert!(
        cfg.contains("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE = \"1\""),
        "{cfg}"
    );
    let t = ok(&run(&["preset", "options", "fast", "effort"]));
    assert!(
        t.contains("effortLevel") && t.contains("[now \"high\"]"),
        "{t}"
    );

    // The wizard, driven through stdin: add a description and remove a setting, then write.
    let mut child = e
        .seat("", &["preset", "edit", "fast"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"r\neffortLevel\nd\nbuild with code mode\nw\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let t = text(&out);
    assert!(out.status.success(), "{t}");
    assert!(t.contains("Only settings Claude Code honors"), "{t}");
    let cfg = read(&e.config);
    assert!(
        cfg.contains("build with code mode") && !cfg.contains("effortLevel"),
        "{cfg}"
    );

    // A project preset can't take what project files ignore.
    ok(&run(&["preset", "new", "plain"]));
    let mut cfg = read(&e.config);
    cfg += "\n[[group]]\nname = \"g\"\npaths = [\"~/proj-a\"]\npreset = \"plain\"\napply = \"project\"\n";
    fs::write(&e.config, cfg).unwrap();
    let out = run(&[
        "preset",
        "set",
        "plain",
        "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE",
        "1",
    ]);
    assert!(text(&out).contains("ignores"), "{}", text(&out));
    let t = text(&run(&["doctor"]));
    assert!(
        !t.contains("preset 'fast'") && !t.contains("preset 'plain'"),
        "{t}"
    );
}

#[test]
fn a_seat_and_its_projects_in_one_view() {
    let e = setup();
    let t = ok(&e.seat("", &["show", "a"]).output().unwrap());
    assert!(
        t.contains("a · claude (alpha)") && t.contains("identity"),
        "{t}"
    );
    assert!(t.contains("projects (") && t.contains("~/proj-a"), "{t}");
    let t = ok(&e.seat("", &["show", "b"]).output().unwrap());
    assert!(t.contains("[wrong account]"), "{t}");

    let t = ok(&e.seat("", &["projects"]).output().unwrap());
    assert!(
        t.contains("PATH") && t.contains("SEAT") && t.contains("~/proj-b"),
        "{t}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&ok(&e.seat("", &["projects", "--json"]).output().unwrap())).unwrap();
    assert!(json.as_array().is_some_and(|a| !a.is_empty()), "{json}");

    // An agent reading the JSON gets no identifiers.
    let t = ok(&e
        .seat("", &["show", "a", "--json"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap());
    assert!(!t.contains("org-a"), "{t}");
}

#[test]
fn shell_init_replaces_aliases_of_the_same_name() {
    // Old setups often have `alias claude-work=...`: re-sourcing shell-init over them must still define functions.
    // Unix only: on Windows `bash` may be the WSL launcher, which can't read this test's Windows paths.
    if !cfg!(unix) {
        return;
    }
    let e = setup();
    let file = e.home.join("init.sh");
    fs::write(
        &file,
        ok(&e.seat("", &["shell-init", "zsh"]).output().unwrap()),
    )
    .unwrap();
    let script = |prelude: &str, query: &str| {
        format!(
            "{prelude}alias claude-a='echo old'; alias claude-alpha='echo old'\neval \"$(cat '{}')\"\n{query} claude-a; {query} claude-alpha",
            file.display()
        )
    };
    let shells = [
        ("zsh", vec!["-f", "-c"], "", "whence -w"),
        ("bash", vec!["-c"], "shopt -s expand_aliases\n", "type -t"),
    ];
    let mut ran = 0;
    for (shell, args, prelude, query) in shells {
        let Ok(out) = Command::new(shell)
            .args(&args)
            .arg(script(prelude, query))
            .output()
        else {
            continue; // shell not installed
        };
        ran += 1;
        let t = text(&out);
        assert!(out.status.success(), "{shell}: {t}");
        assert!(!t.contains("alias"), "{shell} kept the alias: {t}");
        assert_eq!(t.matches("function").count(), 2, "{shell}: {t}");
    }
    assert!(ran > 0, "no shell to test with");
}

#[test]
fn disabled_seats_and_agents_cannot_start() {
    let e = setup();
    ok(&e.seat("", &["disable", "a"]).output().unwrap());
    assert!(read(&e.config).contains("enabled = false"));
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("seat 'a' can't start: it is disabled"), "{t}");
    let t = text(&e.seat("proj-a", &["run", "auto"]).output().unwrap());
    assert!(t.contains("which is disabled"), "{t}");
    let sh = ok(&e.seat("", &["shell-init", "zsh"]).output().unwrap());
    assert!(
        !sh.contains("function claude-a ") && sh.contains("function claude-b "),
        "{sh}"
    );
    assert!(ok(&e.seat("", &["list"]).output().unwrap()).contains("a (alpha) (off)"));
    ok(&e.seat("", &["enable", "seat:a"]).output().unwrap());
    ok(&e.seat("", &["disable", "agent:claude"]).output().unwrap());
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(t.contains("the claude agent is turned off"), "{t}");
    ok(&e.seat("", &["enable", "agent:claude"]).output().unwrap());
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(
        !e.seat("", &["disable", "nothing"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn folder_groups_apply_presets_per_session_or_into_the_project() {
    let e = setup_with(""); // seat b's wrong org only warns here
    let add = |dir: &str, extra: &[&str]| {
        let mut args = vec!["group", "add"];
        args.extend_from_slice(extra);
        ok(&e.seat(dir, &args).output().unwrap());
    };
    add("proj-a", &["--preset", "review", "--sources", "user,local"]);
    add("proj-b", &["--preset", "build", "--apply", "project"]);
    add("proj-a/nested", &["--name", "nested", "--preset", "none"]);

    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(
        t.contains(r#""defaultMode":"plan""#) && t.contains(r#""model":"opus""#),
        "{t}"
    );
    assert!(t.contains("--setting-sources user,local"), "{t}");
    let print = t
        .lines()
        .find(|l| l.starts_with("PRESET=review@"))
        .unwrap()
        .to_string();
    let again = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(
        again.contains(&print),
        "same folder, same fingerprint: {again}"
    );

    // Project mode, in a folder that isn't a git project: written at the first start, then left alone.
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(!t.contains("--settings"), "{t}");
    assert!(t.contains("preset 'build' written"), "{t}");
    let local = read(&e.home.join("proj-b/.claude/settings.local.json"));
    assert!(
        local.contains("acceptEdits") && local.contains("opusplan"),
        "{local}"
    );
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(!t.contains("written"), "{t}");

    // A nested opt-out, and explain.
    let t = ok(&e.seat("proj-a/nested", &["run", "b"]).output().unwrap());
    assert!(t.contains("PRESET=-@") && !t.contains("--settings"), "{t}");
    let t = ok(&e.seat("proj-a", &["explain"]).output().unwrap());
    assert!(t.contains("preset   review (apply: session)"), "{t}");
    assert!(
        t.contains("permissions.defaultMode") && t.contains("← preset review"),
        "{t}"
    );
    assert!(t.contains("sources  user, local"), "{t}");

    // Turning the preset off falls back to nothing; the list shows it.
    ok(&e.seat("", &["disable", "preset:review"]).output().unwrap());
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("--settings"), "{t}");
    let t = ok(&e.seat("", &["preset", "list"]).output().unwrap());
    assert!(
        t.lines()
            .any(|l| l.contains("review") && l.contains(" no ")),
        "{t}"
    );
    assert!(
        !e.seat("", &["group", "add", "--preset", "nope"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn a_folder_group_can_be_changed_and_a_project_preset_lands_when_it_is_set() {
    let e = setup_with("");
    let local = e.home.join("proj-b/.claude/settings.local.json");
    fs::create_dir_all(e.home.join("proj-b/.git")).unwrap();
    let group = |args: &[&str]| {
        e.seat("proj-b", &[&["group"], args].concat())
            .output()
            .unwrap()
    };

    // Into a git project: written at once, so the desktop app and a plain `claude` see it before any `seat run`.
    let t = ok(&group(&["add", "--preset", "build", "--apply", "project"]));
    assert!(t.contains("preset 'build' written to"), "{t}");
    assert!(read(&local).contains("acceptEdits"), "{}", read(&local));
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(!t.contains("written"), "already there: {t}");

    // The same name again says how to change it instead.
    let o = group(&["add", "--preset", "quick"]);
    assert!(!o.status.success());
    assert!(text(&o).contains("seat group set proj-b"), "{}", text(&o));

    // Changed in place: back to per session takes the written preset back out of the project.
    let t = ok(&group(&["set", "proj-b", "--apply", "session"]));
    assert!(t.contains("taken back"), "{t}");
    assert!(!local.exists() || !read(&local).contains("acceptEdits"));
    ok(&group(&["set", "proj-b", "--preset", "review"]));
    let t = ok(&e.seat("proj-b", &["explain"]).output().unwrap());
    assert!(t.contains("preset   review (apply: session)"), "{t}");
    let o = group(&["set", "proj-b"]);
    assert!(!o.status.success(), "nothing to change: {}", text(&o));
    assert!(
        !group(&["set", "nope", "--preset", "build"])
            .status
            .success()
    );

    // Removing a project group takes its preset back too.
    ok(&group(&["set", "proj-b", "--apply", "project"]));
    assert!(read(&local).contains("plan"), "{}", read(&local));
    let t = ok(&group(&["remove", "proj-b"]));
    assert!(t.contains("taken back"), "{t}");

    // A project deleted after its preset was written: the next config change forgets the record, without failing.
    ok(&group(&["add", "--preset", "build", "--apply", "project"]));
    let records = || {
        fs::read_dir(e.home.join("data/preset"))
            .unwrap()
            .filter(|f| {
                f.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "json")
            })
            .count()
    };
    assert!(records() > 0);
    fs::remove_dir_all(e.home.join("proj-b")).unwrap();
    ok(&e.seat("", &["group", "remove", "proj-b"]).output().unwrap());
    assert_eq!(records(), 0);
}

#[test]
fn edit_opens_the_same_settings_screen_as_tui() {
    let e = setup_with("");
    let tui = e.seat("", &["tui"]).output().unwrap();
    let edit = e.seat("", &["edit"]).output().unwrap();
    // No terminal here: both say so and fail, rather than crash.
    for o in [&tui, &edit] {
        assert_eq!(o.status.code(), Some(1), "{}", text(o));
        assert!(text(o).contains("needs a terminal"), "{}", text(o));
        assert!(!text(o).contains("panicked"), "{}", text(o));
    }
}

#[test]
fn a_folder_group_turns_the_start_check_on_for_its_folders_only() {
    let e = setup_with("");
    ok(&e
        .seat("proj-a", &["group", "add", "--preset", "build"])
        .output()
        .unwrap());
    let t = ok(&e.seat("proj-a", &["group", "check"]).output().unwrap());
    assert!(t.contains("group 'proj-a': check inherit"), "{t}");

    let t = ok(&e
        .seat("proj-a", &["group", "check", "on", "--output", "quiet"])
        .output()
        .unwrap());
    assert!(t.contains("check on"), "{t}");
    assert!(
        read(&e.config).contains(r#"check = { enabled = true, output = "quiet" }"#),
        "{}",
        read(&e.config)
    );
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(
        e.home.join("data/check/a.json").exists(),
        "the group's folder is checked: {t}"
    );
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(
        !t.contains("check:"),
        "a folder outside the group isn't: {t}"
    );
    assert!(!e.home.join("data/check/b.json").exists(), "{t}");

    // Off beats a global on; inherit removes the group's own setting.
    let config = read(&e.config).replacen("[[group]]", "[check]\nenabled = true\n\n[[group]]", 1);
    fs::write(&e.config, config).unwrap();
    ok(&e
        .seat("", &["group", "check", "off", "--group", "proj-a"])
        .output()
        .unwrap());
    fs::remove_dir_all(e.home.join("data/check")).ok();
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!e.home.join("data/check/a.json").exists(), "{t}");
    ok(&e
        .seat("proj-a", &["group", "check", "inherit"])
        .output()
        .unwrap());
    let t = ok(&e.seat("proj-a", &["group", "check"]).output().unwrap());
    assert!(t.contains("check inherit"), "{t}");
    assert!(
        read(&e.config).contains(r#"check = { output = "quiet" }"#),
        "inherit drops only on/off: {}",
        read(&e.config)
    );

    let out = e
        .seat("proj-b", &["group", "check", "on"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("in no folder group"),
        "{}",
        text(&out)
    );
}

#[test]
fn sentinel_reports_once_per_interval_and_can_be_silenced() {
    let e = setup_with(
        r#"[sentinel]
        enabled = true
        interval = "1d"
        notify = false"#,
    );
    fs::create_dir_all(e.home.join("proj-a/.git")).unwrap();
    fs::write(e.home.join("proj-a/CLAUDE.md"), "x".repeat(45_000)).unwrap();

    // No seat has used it: left out as idle (sentinel.idle_days, 90 by default).
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(!t.contains("[instructions-size]"), "{t}");
    assert!(
        t.contains("left out 1 project(s) with no session or prompt on record in 90 days"),
        "{t}"
    );
    // A session there makes it count.
    let name: String = e
        .home
        .join("proj-a")
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let sessions = e.home.join(".seat-a/projects").join(name);
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("s.jsonl"), "{}\n").unwrap();
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-a"), "{t}");
    assert!(
        t.contains("e.g. `seat sentinel ignore instructions-size@~/proj-a`"),
        "{t}"
    );
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("sentinel: 1 suggestion"), "{t}");
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("sentinel"), "once per interval: {t}");

    // Silenced by command; a session can't, a person can, and once is enough.
    let o = e
        .seat("", &["sentinel", "ignore", "instructions-size@~/proj-a"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let t = text(
        &e.seat("", &["sentinel", "ignore", "no-such-rule"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("no sentinel rule 'no-such-rule'"), "{t}");
    let path = e.home.join("proj-a").display().to_string();
    let t = ok(&e
        .seat(
            "",
            &["sentinel", "ignore", &format!("instructions-size@{path}")],
        )
        .output()
        .unwrap());
    assert!(t.contains("silenced: instructions-size@~/proj-a"), "{t}");
    let t = ok(&e
        .seat("", &["sentinel", "ignore", "instructions-size@~/proj-a"])
        .output()
        .unwrap());
    assert!(t.contains("already silenced"), "{t}");
    assert!(read(&e.config).contains("instructions-size@~/proj-a"));
    let t = ok(&e.seat("", &["sentinel", "ignore"]).output().unwrap());
    assert_eq!(t.trim(), "instructions-size@~/proj-a");
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("no suggestions"), "{t}");
    let t = ok(&e
        .seat("", &["sentinel", "unignore", "instructions-size@~/proj-a"])
        .output()
        .unwrap());
    assert!(t.contains("no longer silenced"), "{t}");
    assert!(!read(&e.config).contains("instructions-size@"));
    let t = ok(&e.seat("", &["sentinel"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-a"), "{t}");
    let t = text(
        &e.seat("", &["sentinel", "unignore", "mcp-unused"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("isn't silenced"), "{t}");

    let t = ok(&e
        .seat("", &["sentinel", "install", "--dry-run"])
        .output()
        .unwrap());
    assert!(t.contains("sentinel") && t.contains("--notify"), "{t}");
    assert!(t.contains("86400") || t.contains("DAILY"), "{t}");
    let t = ok(&e.seat("", &["sentinel", "rules"]).output().unwrap());
    assert!(t.contains("mcp-unused"), "{t}");
}

#[test]
fn identifiers_are_hidden_from_agents_and_pipes() {
    let e = setup();
    ok(&e.seat("", &["pin", "a"]).output().unwrap());
    let shown = ok(&e.seat("", &["list"]).output().unwrap());
    assert!(
        shown.contains("Org org-a"),
        "own terminal (reveal): {shown}"
    );

    // Under Claude Code, even an agent's own SEATWISE_REVEAL doesn't show them.
    let t = ok(&e
        .seat("", &["list"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap());
    assert!(!t.contains("org-a") && t.contains("<org-name:a>"), "{t}");
    // Piped, without reveal: hidden too.
    let t = text(
        &e.seat("", &["doctor"])
            .env_remove("SEATWISE_REVEAL")
            .output()
            .unwrap(),
    );
    assert!(!t.contains("org-a") && !t.contains("org-x"), "{t}");

    // Before there is a config, the accounts found on the machine are hidden too.
    fs::create_dir_all(e.home.join(".claude-x/projects")).unwrap();
    fs::write(
        e.home.join(".claude-x/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"0b9c7a52-1e4f-4f0e-9a51-6f4f0b0d2c11","organizationName":"Secret Org","emailAddress":"x@secret.example"}}"#,
    )
    .unwrap();
    let t = ok(&e
        .seat("", &["init", "--print"])
        .env("CLAUDECODE", "1")
        .env("SEATWISE_CONFIG", e.home.join("none.toml"))
        .output()
        .unwrap());
    assert!(t.contains("[[seat]]") && t.contains("<org-name:x>"), "{t}");
    assert!(
        !t.contains("Secret") && !t.contains("secret.example") && !t.contains("0b9c7a52"),
        "{t}"
    );

    // Hook messages reach the model: no identifiers in them either.
    use std::io::Write;
    let mut child = e
        .seat("", &["hook", "prompt", "b"])
        .env("CLAUDECODE", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = serde_json::json!({ "cwd": p(&e.home.join("proj-b")), "prompt": "hi" });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(2), "{t}");
    assert!(
        t.contains("another org") && !t.contains("org-x") && !t.contains("org-b"),
        "{t}"
    );
}

#[test]
fn errors_and_usage_messages_are_redacted_in_process() {
    let e = setup();
    let id = "12345678-90ab-4cde-8f01-234567890abc";
    // An error that echoes what was typed.
    let t = text(
        &e.seat("", &["show", id])
            .env("CLAUDECODE", "1")
            .env_remove("SEATWISE_REVEAL")
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("unknown seat '<uuid>'") && !t.contains(id),
        "{t}"
    );
    // clap's own usage error, printed by clap when nothing is redacted and through the redactor when it is.
    let t = text(
        &e.seat("", &["--no-such-flag", id])
            .env("CLAUDECODE", "1")
            .env_remove("SEATWISE_REVEAL")
            .output()
            .unwrap(),
    );
    assert!(t.contains("unexpected argument") && !t.contains(id), "{t}");
    // Output that isn't redacted stays whole: shell code and completions are never rewritten.
    let t = ok(&e
        .seat("", &["completions", "bash"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap());
    assert!(t.contains("complete"), "{t}");
}

#[test]
fn the_hybrid_plan_lists_only_open_choices_and_valid_session_settings() {
    let e = setup_with("[profile.broken]\npermissions = { defaultMode = \"sometimes\" }\n");
    let t = ok(&e
        .seat(
            "",
            &["hybrid", "--json", "--seat", "a", "--dir", "elsewhere"],
        )
        .output()
        .unwrap());
    let plan: serde_json::Value = serde_json::from_str(&t).expect(&t);
    let steps: Vec<&str> = plan["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["owner", "preset", "session"], "{t}");
    let session = &plan["choices"][2]["options"];
    let experimental = session
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["value"] == "experimental")
        .expect("the experimental profile is offered");
    assert_eq!(experimental["flag"], "--with experimental");
    assert_eq!(experimental["experimental"], true);
    assert!(
        !session.to_string().contains("broken"),
        "a profile Claude Code would reject is not offered: {t}"
    );
    assert!(
        !read(&e.config).contains("elsewhere"),
        "--json changes nothing"
    );

    // Chosen: nothing left open for those steps.
    let t = ok(&e
        .seat(
            "",
            &[
                "hybrid",
                "--json",
                "--seat",
                "a",
                "--dir",
                "elsewhere",
                "--link",
                "--preset",
                "build",
                "--with",
                "experimental",
            ],
        )
        .output()
        .unwrap());
    let plan: serde_json::Value = serde_json::from_str(&t).expect(&t);
    assert_eq!(plan["choices"], serde_json::json!([]), "{t}");
    assert!(
        plan["terminal"].as_str().unwrap().contains("experimental"),
        "{t}"
    );

    // Asked for by name, a bad profile is refused before anything changes.
    let out = e
        .seat(
            "",
            &[
                "hybrid",
                "--seat",
                "a",
                "--dir",
                "elsewhere",
                "--link",
                "--with",
                "broken",
            ],
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(&out).contains("defaultMode"), "{}", text(&out));
    assert!(!read(&e.config).contains("elsewhere"));
}

#[test]
fn hybrid_checks_then_sets_up_the_project_and_the_terminal() {
    let e = setup_with("");
    let t = ok(&e
        .seat(
            "",
            &["hybrid", "--check", "--seat", "a", "--dir", "elsewhere"],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("not assigned") && t.contains("skills   missing"),
        "{t}"
    );
    assert!(
        !e.home.join(".seat-a/seatwise-plugins").exists(),
        "--check changes nothing"
    );
    assert!(!read(&e.config).contains("elsewhere"));

    let t = ok(&e
        .seat(
            "",
            &[
                "hybrid",
                "--seat",
                "a",
                "--dir",
                "elsewhere",
                "--link",
                "--preset",
                "explore",
                "--with",
                "light",
                "--print",
            ],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("now belongs to a") && t.contains("preset   explore (group 'elsewhere')"),
        "{t}"
    );
    assert!(t.contains("light"), "{t}");
    assert!(
        e.home
            .join(".seat-a/seatwise-plugins/plugins/seatwise/skills/hybrid/SKILL.md")
            .is_file()
    );
    let t = ok(&e
        .seat(
            "",
            &["hybrid", "--check", "--seat", "a", "--dir", "elsewhere"],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("owner    a: ok") && t.contains("skills   up to date"),
        "{t}"
    );
    assert!(t.contains("preset   explore from group 'elsewhere'"), "{t}");

    // From a session of seat b in its project; never into another seat's folder.
    let t = ok(&e
        .seat("", &["hybrid", "--check"])
        .env("CLAUDE_CONFIG_DIR", e.home.join(".seat-b"))
        .env("CLAUDE_PROJECT_DIR", e.home.join("proj-b"))
        .output()
        .unwrap());
    assert!(t.contains("seat     b"), "{t}");
    let out = e
        .seat("", &["hybrid", "--seat", "a", "--dir", "proj-b", "--print"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("belongs to seat 'b'"),
        "{}",
        text(&out)
    );
}

#[test]
fn json_for_orchestrators() {
    let e = setup();
    let json = |dir: &str, args: &[&str]| -> serde_json::Value {
        let out = e.seat(dir, args).output().unwrap();
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|err| panic!("{args:?}: {err}: {}", text(&out)))
    };
    let v = json("proj-a", &["owner", "--json"]);
    assert_eq!(v["schema"], 1);
    assert_eq!(
        (v["kind"].as_str(), v["owner"].as_str()),
        (Some("seat"), Some("a"))
    );
    assert_eq!(v["run_seat"], "a");
    assert_eq!(v["enforcement"], "strict");
    let v = json("", &["owner", "--json", "/nowhere"]);
    assert_eq!(v["kind"], "unassigned");
    assert!(v["run_seat"].is_null(), "strict: refused, so no seat: {v}");

    let v = json("", &["list", "--json"]);
    let seats = v["seats"].as_array().unwrap();
    assert_eq!(seats[0]["name"], "a");
    assert!(seats[0]["folders"].as_array().is_some());
    assert!(!v.to_string().contains("org-a"), "no identifiers: {v}");

    let v = json("", &["ps", "--json"]);
    assert!(v["sessions"].is_array(), "{v}");

    let v = json("proj-a", &["explain", "--json"]);
    assert_eq!(v["seat"], "a");
    assert!(
        v["layers"].is_array() && v["fingerprint"].is_string(),
        "{v}"
    );

    let out = e.seat("", &["doctor", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hook_contract"], 1);
    assert_eq!(v["ok"], out.status.success(), "exit code and ok agree: {v}");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["level"].is_string())
    );
}

#[test]
fn config_from_a_newer_seatwise_is_refused() {
    let e = setup();
    let text_now = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("version = 1\n{text_now}")).unwrap();
    assert!(e.seat("", &["list"]).output().unwrap().status.success());
    fs::write(&e.config, format!("version = 99\n{text_now}")).unwrap();
    let out = e.seat("", &["list"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("format version 99") && t.contains("resolution: Upgrade seatwise"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn sessions_keep_the_computer_awake_unless_turned_off() {
    let e = setup_with("");
    let log = e.home.join("caffeinate.txt");
    let stand_in = e.home.join("fake-caffeinate");
    executable(
        &stand_in,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
    );
    let run = || {
        let out = e
            .seat("proj-a", &["run", "a"])
            .env("SEATWISE_CAFFEINATE", &stand_in)
            .output()
            .unwrap();
        let t = text(&out);
        assert!(t.contains("SEAT=a"), "{t}");
        // The stand-in runs in the background: give it a moment.
        for _ in 0..50 {
            if log.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    run();
    let got = fs::read_to_string(&log).unwrap();
    assert!(
        got.starts_with("-i -w "),
        "it watches the session's pid: {got}"
    );

    fs::remove_file(&log).unwrap();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("keep_awake = false\n{cfg}")).unwrap();
    run();
    assert!(!log.exists(), "turned off");
}

/// Seat a leads, seat b develops; a may do anything with everyone, b may message the lead role.
const TEAM: &str = r##"
[role.lead]
seats = ["a"]
instructions = "Plan the work in ${REGION}."
write = ["docs"]
[role.dev]
seats = ["b"]
topics = ["builds"]
read = ["docs"]
[source.docs]
path = "~/docs"
note = "the specs"
[[rule]]
from = "lead"
to = "*"
allow = ["message", "task", "manage"]
[[rule]]
from = "dev"
to = "lead"
allow = ["message"]
[vault.REGION]
kind = "placeholder"
value = "eu"
values = { b = "us" }
grant = ["*"]
"##;

fn team_env() -> Env {
    let e = setup_with("");
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("{cfg}\n{TEAM}")).unwrap();
    fs::create_dir_all(e.home.join("docs")).unwrap();
    fs::write(e.home.join("docs/spec.md"), "the spec").unwrap();
    e
}

impl Env {
    /// Talk to `seat mcp --seat <seat>` as the seat's session does: one JSON-RPC message per line.
    fn mcp(
        &self,
        seat: &str,
        env_seat: &str,
        msgs: &[serde_json::Value],
    ) -> (Vec<serde_json::Value>, String) {
        use std::io::Write;
        let mut child = self
            .seat("", &["mcp", "--seat", seat])
            .env("SEATWISE_SEAT", env_seat)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            for m in msgs {
                writeln!(stdin, "{m}").unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        let replies = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        (replies, String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// One tool call; the text the agent reads, and whether it is an error.
    fn tool(&self, seat: &str, name: &str, args: serde_json::Value) -> (String, bool) {
        let (r, err) = self.mcp(
            seat,
            seat,
            &[
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": args}}),
            ],
        );
        assert_eq!(r.len(), 1, "{err}");
        let res = &r[0]["result"];
        (
            res["content"][0]["text"].as_str().unwrap().to_string(),
            res["isError"].as_bool().unwrap(),
        )
    }
}

fn task_id(text: &str) -> String {
    text.split_whitespace()
        .find(|w| w.starts_with("t-"))
        .unwrap()
        .trim_end_matches(['.', ','])
        .to_string()
}

#[test]
fn the_team_server_speaks_both_protocol_eras_and_serves_only_its_seat() {
    let e = team_env();
    let (r, _) = e.mcp(
        "a",
        "a",
        &[
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "server/discover",
                "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}}}}),
            serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list",
                "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01"}}}),
        ],
    );
    assert_eq!(r.len(), 4, "the notification gets no answer: {r:?}");
    assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
    let instructions = r[0]["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("seat 'a'") && instructions.contains("Plan the work in eu."),
        "{instructions}"
    );
    let names: Vec<&str> = r[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "team", "inbox", "send", "task", "source", "request", "manage"
        ]
    );
    assert!(
        r[1]["result"].get("resultType").is_none(),
        "legacy results stay as they were"
    );
    assert_eq!(r[2]["result"]["resultType"], "complete");
    assert_eq!(r[2]["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(
        r[2]["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "seatwise"
    );
    assert_eq!(r[3]["error"]["code"], -32022);
    assert_eq!(r[3]["error"]["data"]["requested"], "1900-01-01");

    // A session of seat b can't start the tools as seat a.
    let (r, err) = e.mcp(
        "a",
        "b",
        &[serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})],
    );
    assert!(r.is_empty() && err.contains("runs on seat 'b'"), "{err}");
}

#[test]
fn seats_hand_tasks_along_a_chain_ask_for_rules_and_pause() {
    let e = team_env();
    // Wiring goes through the agent's own command, into each member seat.
    let out = e.seat("", &["team", "sync"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    for (dir, seat) in [(".seat-a", "a"), (".seat-b", "b")] {
        let state = fs::read_to_string(e.home.join(dir).join(".claude.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&state).unwrap();
        assert_eq!(
            v["mcpServers"]["seatwise"]["args"],
            serde_json::json!(["mcp", "--seat", seat])
        );
        assert!(v["oauthAccount"].is_object(), "the rest of the file stays");
    }
    let again = e.seat("", &["team", "sync"]).output().unwrap();
    assert!(text(&again).contains("up to date"), "{}", text(&again));

    // The lead hands a two-step chain to dev: build, then back to the lead to review.
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build it", "body": "make", "then": ["lead"]}),
    );
    assert!(!err, "{said}");
    let first = task_id(&said);
    let (inbox, _) = e.tool("b", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains(&first) && inbox.contains("build it"),
        "{inbox}"
    );
    let (claimed, _) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(
        claimed.contains("Claimed") && claimed.contains(&first),
        "{claimed}"
    );
    let (done, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "done", "id": first, "result": "built in out/"}),
    );
    assert!(!err && done.contains("next step"), "{done}");
    let (lead, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        lead.contains("built in out/"),
        "the lead hears the result: {lead}"
    );
    let (next, _) = e.tool("a", "task", serde_json::json!({"action": "next"}));
    assert!(
        next.contains("built in out/") && next.contains("previous step"),
        "{next}"
    );

    // Dev may message the lead, not everyone: it asks, you approve, then it may.
    let (ok, err) = e.tool(
        "b",
        "send",
        serde_json::json!({"to": "a", "body": "hi lead"}),
    );
    assert!(!err, "{ok}");
    let (no, err) = e.tool(
        "b",
        "send",
        serde_json::json!({"to": "*", "body": "hi all"}),
    );
    assert!(
        err && no.contains("no [[rule]]") && no.contains("message:*"),
        "{no}"
    );
    let (req, err) = e.tool(
        "b",
        "request",
        serde_json::json!({"kind": "rule", "name": "message:*", "why": "standups"}),
    );
    assert!(!err, "{req}");
    let id = req
        .split_whitespace()
        .find(|w| w.starts_with("r-"))
        .unwrap()
        .to_string();
    let list = e.seat("", &["team", "requests"]).output().unwrap();
    assert!(
        text(&list).contains(&id) && text(&list).contains("standups"),
        "{}",
        text(&list)
    );
    let refused = e
        .seat("", &["team", "approve", &id])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "a session can't approve: {}",
        text(&refused)
    );
    let approved = e.seat("", &["team", "approve", &id]).output().unwrap();
    assert!(approved.status.success(), "{}", text(&approved));
    assert!(
        fs::read_to_string(&e.config)
            .unwrap()
            .contains("from = \"b\"")
    );
    let (ok, err) = e.tool(
        "b",
        "send",
        serde_json::json!({"to": "*", "body": "standup"}),
    );
    assert!(!err, "{ok}");
    let (inbox, _) = e.tool("b", "inbox", serde_json::json!({}));
    assert!(inbox.contains("approved"), "b hears back: {inbox}");

    // Sources: dev reads, the lead writes, nobody leaves the folder.
    let (spec, err) = e.tool(
        "b",
        "source",
        serde_json::json!({"action": "read", "source": "docs", "path": "spec.md"}),
    );
    assert!(!err && spec.starts_with("the spec"), "{spec}");
    let (no, err) = e.tool(
        "b",
        "source",
        serde_json::json!({"action": "write", "source": "docs", "path": "x.md", "content": "x"}),
    );
    assert!(err, "{no}");
    let (no, err) = e.tool(
        "a",
        "source",
        serde_json::json!({"action": "read", "source": "docs", "path": "../config.toml"}),
    );
    assert!(err && no.contains(".."), "{no}");
    let (ok, err) = e.tool("a", "source", serde_json::json!({"action": "write", "source": "docs", "path": "plan/next.md", "content": "next"}));
    assert!(!err, "{ok}");
    assert_eq!(
        fs::read_to_string(e.home.join("docs/plan/next.md")).unwrap(),
        "next"
    );

    // Paused mid-run: role tasks don't reach it and it takes none, until resumed.
    let p = e
        .seat("", &["team", "pause", "b", "--reason", "budget"])
        .output()
        .unwrap();
    assert!(p.status.success(), "{}", text(&p));
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "later"}),
    );
    let later = task_id(&said);
    let (no, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": later}),
    );
    assert!(err && no.contains("paused"), "{no}");
    let (team, _) = e.tool("a", "team", serde_json::json!({"status": "planning"}));
    assert!(
        team.contains("paused by you") && team.contains("planning"),
        "{team}"
    );
    let r = e.seat("", &["team", "resume", "b"]).output().unwrap();
    assert!(r.status.success());

    // The worker claims the task and runs the seat's CLI on it; a session that doesn't finish it fails it.
    let w = e
        .seat("", &["team", "work", "b", "--once"])
        .output()
        .unwrap();
    assert!(
        w.status.success() && text(&w).contains(&later),
        "{}",
        text(&w)
    );
    let tasks = e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&tasks)).unwrap();
    let t = v["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == later.as_str())
        .unwrap();
    assert_eq!(t["status"], "failed", "{t}");
    assert!(
        t["result"].as_str().unwrap().contains("without finishing"),
        "{t}"
    );
}

#[test]
fn a_damaged_pause_file_keeps_the_seat_paused() {
    let e = team_env();
    ok(&e.seat("", &["team", "pause", "b"]).output().unwrap());
    let file = e.home.join("data/team/paused/b.json");
    fs::write(&file, "{").unwrap();
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "later"}),
    );
    let (no, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": task_id(&said)}),
    );
    assert!(err && no.contains("paused"), "{no}");
    let (team, _) = e.tool("a", "team", serde_json::json!({}));
    assert!(team.contains("paused by seatwise"), "{team}");
    ok(&e.seat("", &["team", "resume", "b"]).output().unwrap());
    assert!(!file.exists());
}

#[test]
fn a_pause_that_cannot_be_removed_is_not_reported_as_never_paused() {
    let e = team_env();
    ok(&e.seat("", &["team", "pause", "b"]).output().unwrap());
    // Something that is not a file sits where the pause is, so it cannot be taken away.
    let file = e.home.join("data/team/paused/b.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let o = e.seat("", &["team", "resume", "b"]).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{said}");
    assert!(!said.contains("wasn't paused"), "{said}");
    assert!(said.contains("b.json"), "{said}");
    let (team, _) = e.tool("a", "team", serde_json::json!({}));
    assert!(team.contains("paused"), "{team}");
}

#[test]
fn a_task_left_claimed_by_a_crash_can_be_claimed() {
    let e = team_env();
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "x"}),
    );
    let id = task_id(&said);
    // A claim that stopped before the task said so.
    fs::write(e.home.join(format!("data/team/tasks/{id}.claim")), "b").unwrap();
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(!err, "{said}");
}

#[cfg(unix)]
#[test]
fn a_worker_leaves_a_task_that_was_taken_from_it() {
    let e = team_env();
    let script = e.home.join("taken-claude");
    executable(
        &script,
        format!(
            r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    "Team task "*)
      for f in '{tasks}'/t-*.json; do
        sed 's/"owner": "b"/"owner": "a"/' "$f" > "$f.new" && mv "$f.new" "$f"
      done
      exit 0 ;;
  esac
done
exec '{fake}' "$@"
"#,
            tasks = e.home.join("data/team/tasks").display(),
            fake = e.fake_claude.display(),
        ),
    );
    let o = e
        .seat("", &["team", "assign", "b", "write it"])
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    let o = e
        .seat("", &["team", "work", "b", "--once"])
        .env("SEATWISE_CLAUDE", &script)
        .output()
        .unwrap();
    assert!(
        o.status.success() && text(&o).contains("taken from it"),
        "{}",
        text(&o)
    );
    let t = task_json(&e, &id);
    assert_eq!(t["status"], "claimed", "{t}");
    assert_eq!(t["owner"], "a", "{t}");
}

#[cfg(unix)]
#[test]
fn a_damaged_vault_index_is_refused_and_left_alone() {
    let e = team_env();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(
        &e.config,
        format!("{cfg}\n[vault.TOKEN]\ngrant = [\"dev\"]\n"),
    )
    .unwrap();
    let set = |args: &[&str]| e.seat("", args).output().unwrap();
    let dir = e.home.join("data/vault");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("index.json"), "[\"OTHER\"").unwrap();
    use std::io::Write;
    let mut child = e
        .seat("", &["vault", "set", "TOKEN"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "value").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("index.json is damaged"),
        "{}",
        text(&out)
    );
    assert_eq!(
        fs::read_to_string(dir.join("index.json")).unwrap(),
        "[\"OTHER\""
    );
    assert!(!dir.join("secrets.json").exists(), "no value was stored");
    let list = set(&["vault", "list"]);
    assert!(text(&list).contains("unreadable"), "{}", text(&list));
    let t = text(&set(&["doctor"]));
    assert!(
        t.contains("the vault's index is damaged") && !t.contains("has no value for it"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn vault_values_reach_connectors_and_never_the_config_or_the_seats_files() {
    let e = team_env();
    let server = e.home.join("fake-server");
    executable(&server, "#!/bin/sh\necho \"T=$T ARGS=$*\"\n");
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(
        &e.config,
        format!(
            "{cfg}\n[vault.TOKEN]\ngrant = [\"dev\"]\n[vault.tools]\nkind = \"connector\"\ncommand = \"{}\"\nargs = [\"${{REGION}}\"]\nenv = {{ T = \"${{TOKEN}}\" }}\ngrant = [\"dev\"]\n",
            server.display()
        ),
    )
    .unwrap();
    let set = |seat: Option<&str>, value: &str| {
        use std::io::Write;
        let mut args = vec!["vault", "set", "TOKEN"];
        if let Some(s) = seat {
            args.extend(["--seat", s]);
        }
        let mut child = e
            .seat("", &args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{value}").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let doctor = e.seat("", &["doctor"]).output().unwrap();
    assert!(
        text(&doctor).contains("'TOKEN' has no value"),
        "{}",
        text(&doctor)
    );
    set(None, "shared-secret");
    set(Some("b"), "own-secret");
    let list = e.seat("", &["vault", "list"]).output().unwrap();
    assert!(text(&list).contains("b (own value)"), "{}", text(&list));
    let no = e
        .seat("", &["vault", "set", "TOKEN", "--value", "x"])
        .output()
        .unwrap();
    assert!(
        !no.status.success() && text(&no).contains("command line"),
        "{}",
        text(&no)
    );

    let out = e.seat("", &["team", "sync", "b"]).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let state = fs::read_to_string(e.home.join(".seat-b/.claude.json")).unwrap();
    assert!(
        state.contains("\"tools\"") && state.contains("vault"),
        "{state}"
    );
    for file in [state, fs::read_to_string(&e.config).unwrap()] {
        assert!(
            !file.contains("own-secret") && !file.contains("shared-secret"),
            "{file}"
        );
    }
    let run = e
        .seat("", &["vault", "run", "tools", "--seat", "b"])
        .output()
        .unwrap();
    assert_eq!(
        text(&run).trim(),
        "T=own-secret ARGS=us",
        "the seat's own values"
    );
    let spoof = e
        .seat("", &["vault", "run", "tools", "--seat", "b"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(
        !spoof.status.success() && text(&spoof).contains("runs for seat 'a'"),
        "{}",
        text(&spoof)
    );
    let (team, _) = e.tool("b", "team", serde_json::json!({}));
    assert!(
        team.contains("TOKEN (secret, own value)") && !team.contains("own-secret"),
        "{team}"
    );

    // Revoking unwires it from the seat.
    let r = e
        .seat("", &["vault", "revoke", "tools", "dev"])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r));
    let state = fs::read_to_string(e.home.join(".seat-b/.claude.json")).unwrap();
    assert!(!state.contains("\"tools\""), "{state}");

    // A repeat changes nothing and isn't a failure.
    for args in [
        ["vault", "revoke", "tools", "dev"],
        ["vault", "grant", "TOKEN", "dev"],
    ] {
        let r = e.seat("", &args).output().unwrap();
        assert!(r.status.success(), "{}", text(&r));
        assert!(
            text(&r).contains("already") || text(&r).contains("isn't granted"),
            "{}",
            text(&r)
        );
    }
}

#[test]
fn a_plain_config_change_brings_every_seat_in_line_with_the_config() {
    let e = team_env();
    // The config was edited by hand: seat a should be sandboxed, but nobody has settled it yet.
    let cfg = read(&e.config).replace("seats = [\"a\"]", "seats = [\"a\"]\nsandbox = \"read\"");
    fs::write(&e.config, cfg).unwrap();
    let settings = || -> serde_json::Value {
        serde_json::from_str(&read(&e.home.join(".seat-a/settings.json")))
            .unwrap_or(serde_json::json!({}))
    };
    assert!(settings()["sandbox"].is_null(), "{}", settings());

    // Not a sandbox command at all: any write to the config settles the seats.
    ok(&e
        .seat("", &["link", "b", &p(&e.home.join("proj-b"))])
        .output()
        .unwrap());
    assert_eq!(settings()["sandbox"]["enabled"], true, "{}", settings());
}

#[test]
fn sandboxes_sit_on_seats_roles_only_tighten_and_seatwise_takes_back_what_it_wrote() {
    let e = team_env();
    let cfg = read(&e.config).replace(
        "topics = [\"builds\"]",
        "topics = [\"builds\"]\nsandbox = \"read\"",
    );
    fs::write(
        &e.config,
        cfg + "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-c\"\n",
    )
    .unwrap();
    let json = |p: &str| -> serde_json::Value {
        serde_json::from_str(&read(&e.home.join(p))).unwrap_or(serde_json::json!({}))
    };
    let mine =
        serde_json::json!({ "model": "x", "permissions": { "deny": ["Bash(rm *)", "Edit"] } });
    fs::write(e.home.join(".seat-a/settings.json"), mine.to_string()).unwrap();

    // On the seat: written into the agent's own setting, the user's own settings kept.
    let t = ok(&e.seat("", &["sandbox", "a", "write"]).output().unwrap());
    assert!(t.contains("sandbox write") && t.contains("written"), "{t}");
    assert!(read(&e.config).contains("sandbox = \"write\""));
    let s = json(".seat-a/settings.json");
    assert_eq!(s["sandbox"]["enabled"], true, "{s}");
    assert_eq!(s["sandbox"]["allowUnsandboxedCommands"], false, "{s}");
    assert_eq!(s["model"], "x");

    // Every session gets it too, where it beats project settings and profiles.
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("\"autoAllowBashIfSandboxed\":true"), "{t}");

    // Changed by hand: doctor says so, the next start puts it back.
    fs::write(
        e.home.join(".seat-a/settings.json"),
        r#"{"model":"x","permissions":{"deny":["Bash(rm *)","Edit"]},"sandbox":{"enabled":false}}"#,
    )
    .unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("should run at sandbox write"), "{t}");
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("sandbox write"), "{t}");
    assert_eq!(json(".seat-a/settings.json")["sandbox"]["enabled"], true);

    // A role only tightens: dev keeps b at read whatever the seat says.
    let t = ok(&e.seat("", &["sandbox", "b", "full"]).output().unwrap());
    assert!(t.contains("role 'dev' keeps it stricter"), "{t}");
    let s = json(".seat-b/settings.json");
    assert_eq!(s["sandbox"]["enabled"], true, "{s}");
    assert!(
        s["sandbox"]["filesystem"]["denyWrite"][0].is_string(),
        "{s}"
    );
    assert!(
        s["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&"Write".into())
    );
    let (team, _) = e.tool("b", "team", serde_json::json!({}));
    assert!(
        team.contains("sandbox  read") && team.contains("role 'dev'"),
        "{team}"
    );

    // A seat asks for more; a role's cap can't be asked past, the seat's own level can.
    let (said, err) = e.tool(
        "b",
        "request",
        serde_json::json!({"kind": "sandbox", "name": "write"}),
    );
    assert!(err && said.contains("role 'dev' keeps"), "{said}");
    let (said, err) = e.tool(
        "a",
        "request",
        serde_json::json!({"kind": "sandbox", "name": "read"}),
    );
    assert!(err && said.contains("already runs at write"), "{said}");
    let (said, err) = e.tool(
        "a",
        "request",
        serde_json::json!({"kind": "sandbox", "name": "full", "why": "docker"}),
    );
    assert!(!err, "{said}");
    let id = said
        .split_whitespace()
        .find(|w| w.starts_with("r-"))
        .unwrap()
        .to_string();
    let id = id.trim_end_matches(['.', ',', ')']).to_string();
    ok(&e.seat("", &["team", "approve", &id]).output().unwrap());
    assert!(read(&e.config).contains("sandbox = \"full\""));
    assert_eq!(json(".seat-a/settings.json")["sandbox"]["enabled"], false);

    // Only a person sets it.
    let out = e
        .seat("", &["sandbox", "a", "full"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));

    // Off: what seatwise wrote is taken back, the user's own deny rule stays, and so does the value the hand edit
    // above left (`enabled: false`), which seatwise replaced when it put the level back.
    ok(&e.seat("", &["sandbox", "a", "off"]).output().unwrap());
    let mut back = mine.clone();
    back["sandbox"] = serde_json::json!({"enabled": false});
    assert_eq!(json(".seat-a/settings.json"), back);
    assert!(!text(&e.seat("", &["doctor"]).output().unwrap()).contains("seat 'a': should run"));

    // Codex: sandbox_mode in its config.toml, the earlier value back on off.
    fs::create_dir_all(e.home.join(".seat-c")).unwrap();
    fs::write(
        e.home.join(".seat-c/config.toml"),
        "model = \"o\"\nsandbox_mode = \"workspace-write\"\n",
    )
    .unwrap();
    ok(&e.seat("", &["sandbox", "c", "read"]).output().unwrap());
    let t = read(&e.home.join(".seat-c/config.toml"));
    assert!(
        t.contains("sandbox_mode = \"read-only\"") && t.contains("model = \"o\""),
        "{t}"
    );
    ok(&e.seat("", &["sandbox", "c", "off"]).output().unwrap());
    let t = read(&e.home.join(".seat-c/config.toml"));
    assert!(t.contains("sandbox_mode = \"workspace-write\""), "{t}");
}

#[test]
fn taking_a_sandbox_back_gives_the_users_own_values_back() {
    let e = team_env();
    let settings = e.home.join(".seat-a/settings.json");
    let json = || -> serde_json::Value { serde_json::from_str(&read(&settings)).unwrap() };
    // The user had turned the sandbox off themselves, and allowed one domain.
    let mine = serde_json::json!({
        "model": "x",
        "sandbox": { "enabled": false, "network": { "allowedDomains": ["example.org"] } },
    });
    fs::write(&settings, mine.to_string()).unwrap();
    ok(&e.seat("", &["sandbox", "a", "write"]).output().unwrap());
    assert_eq!(json()["sandbox"]["enabled"], true, "{}", json());
    // Off: what seatwise wrote goes, and the value it replaced comes back.
    ok(&e.seat("", &["sandbox", "a", "off"]).output().unwrap());
    assert_eq!(json(), mine);
}

#[test]
fn a_team_is_set_up_from_a_shape_or_a_description_switched_and_charted() {
    let e = setup_with("");
    let run = |args: &[&str]| e.seat("", args).output().unwrap();
    // Shown, but not written without a yes.
    let r = run(&["team", "init", "--shape", "chain"]);
    assert!(
        !r.status.success() && text(&r).contains("--yes"),
        "{}",
        text(&r)
    );
    assert!(
        text(&r).contains("[role.plan]"),
        "the blueprint is shown: {}",
        text(&r)
    );
    assert!(!read(&e.config).contains("[role."));
    let r = run(&["team", "init", "--shape", "chain", "--yes"]);
    assert!(r.status.success(), "{}", text(&r));
    let cfg = read(&e.config);
    assert!(
        cfg.contains("[role.plan]") && cfg.contains("[role.review]") && cfg.contains("[[rule]]"),
        "{cfg}"
    );
    // A second blueprint can't take a name that is taken.
    let r = run(&["team", "init", "--shape", "chain", "--yes"]);
    assert!(
        !r.status.success() && text(&r).contains("exists already"),
        "{}",
        text(&r)
    );

    // Drafted by a seat's agent: only what it may set, checked, then written.
    let answer = r#"{"roles": {"qa": {"seats": ["b"], "instructions": "Test it."}}, "rules": [{"from": "build", "to": "qa", "allow": ["task"]}]}"#;
    let r = e
        .seat("", &["team", "init", "a", "tester", "--seat", "a", "--yes"])
        .env("SEATWISE_FAKE_ANSWER", answer)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r));
    let cfg = read(&e.config);
    assert!(
        cfg.contains("[role.qa]") && cfg.contains("Test it."),
        "{cfg}"
    );
    let sneaky = r#"{"roles": {"ops": {"seats": ["b"], "sandbox": "full"}}}"#;
    let r = e
        .seat("", &["team", "init", "ops", "--seat", "a", "--yes"])
        .env("SEATWISE_FAKE_ANSWER", sneaky)
        .output()
        .unwrap();
    assert!(
        !r.status.success() && !read(&e.config).contains("[role.ops]"),
        "{}",
        text(&r)
    );

    // The chart, then parts off and on.
    let r = run(&["team", "chart"]);
    assert!(r.status.success(), "{}", text(&r));
    assert!(
        text(&r).contains("● plan") && text(&r).contains("· a"),
        "{}",
        text(&r)
    );
    let r = run(&["team", "off", "build"]);
    assert!(r.status.success(), "{}", text(&r));
    assert!(read(&e.config).contains("enabled = false"));
    assert!(text(&run(&["team", "chart"])).contains("○ build"));
    let r = run(&["team", "assign", "build", "do it"]);
    assert!(
        !r.status.success(),
        "an off role takes no tasks: {}",
        text(&r)
    );
    let r = run(&["team", "on", "build"]);
    assert!(
        r.status.success() && !read(&e.config).contains("enabled = false"),
        "{}",
        text(&r)
    );
    let r = run(&["team", "on", "build"]);
    assert!(
        r.status.success() && text(&r).contains("already"),
        "{}",
        text(&r)
    );
    let r = run(&["team", "off"]);
    assert!(
        r.status.success() && read(&e.config).contains("[team]"),
        "{}",
        text(&r)
    );
    assert!(text(&run(&["team"])).contains("The team is off"));
    let r = run(&["team", "on"]);
    assert!(
        r.status.success() && !read(&e.config).contains("[team]"),
        "{}",
        text(&r)
    );
    // A seat is paused and resumed by the same switch.
    let r = run(&["team", "off", "b"]);
    assert!(
        r.status.success() && text(&r).contains("paused"),
        "{}",
        text(&r)
    );
    assert!(text(&run(&["team", "chart"])).contains("· b (paused)"));
    assert!(run(&["team", "on", "b"]).status.success());
    // Not from a session; and only real suggestions apply.
    let r = e
        .seat("", &["team", "off"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(
        !r.status.success() && text(&r).contains("by a person"),
        "{}",
        text(&r)
    );
    let r = run(&["team", "chart", "--apply", "9"]);
    assert!(
        !r.status.success() && text(&r).contains("no suggestion 9"),
        "{}",
        text(&r)
    );
    let j: serde_json::Value =
        serde_json::from_slice(&run(&["team", "chart", "--json"]).stdout).unwrap();
    assert_eq!(j["schema"], 1);
    assert!(
        j["flow"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "qa")
    );
}

#[test]
fn a_seat_gets_its_commands_and_skills_when_added_and_is_removed_whole() {
    let e = setup_with("");
    let run = |args: &[&str]| ok(&e.seat("", args).output().unwrap());
    let t = run(&["add", "c", "--alias", "cc"]);
    assert!(t.contains("skills installed"), "{t}");
    assert!(t.contains("commands: claude-c, claude-cc"), "{t}");
    assert!(e.home.join(".claude-c/skills").is_dir() || t.contains("skills installed in"));
    run(&["link", "c", "proj-b"]);
    run(&[
        "vault",
        "add",
        "NOTE",
        "--kind",
        "placeholder",
        "--grant",
        "c",
    ]);
    run(&["vault", "set", "NOTE", "--seat", "c", "--value", "x"]);
    // Your own commands: a profile, agent arguments, a replaced generated one, and one switched off.
    let t = run(&[
        "command",
        "add",
        "cq",
        "cc",
        "--with",
        "experimental",
        "--",
        "--model",
        "sonnet",
    ]);
    assert!(
        t.contains("cq: seat run --with experimental c --model sonnet"),
        "{t}"
    );
    let t = run(&["command", "add", "claude-a", "a", "--", "--resume"]);
    assert!(t.contains("replaces the generated claude-a"), "{t}");
    assert!(
        !e.seat("", &["command", "add", "seat", "a"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !e.seat("", &["command", "add", "x", "nobody"])
            .output()
            .unwrap()
            .status
            .success()
    );
    run(&["command", "set", "aliases", "off"]);
    run(&["command", "seat", "b", "off"]);
    let sh = run(&["shell-init", "zsh"]);
    assert!(
        sh.contains("function cq {")
            && sh.contains("run --with experimental c --model sonnet \"$@\""),
        "{sh}"
    );
    assert!(
        sh.contains("function claude-a {") && sh.contains("run a --resume"),
        "{sh}"
    );
    assert!(
        sh.contains("function claude-c {") && !sh.contains("function claude-cc {"),
        "{sh}"
    );
    assert!(!sh.contains("function claude-b {"), "{sh}");
    // A second eval takes away what the first defined, so removed commands leave open shells too.
    assert!(
        sh.starts_with("# seatwise") && sh.contains("unset -f \"$__seatwise_f\""),
        "{sh}"
    );
    assert!(sh.contains("__seatwise_commands='"), "{sh}");
    let list = run(&["command", "list", "--json"]);
    let all: serde_json::Value = serde_json::from_str(&list).unwrap();
    assert_eq!(all["schema"], 1);
    let b = all["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "claude-b")
        .unwrap();
    assert_eq!(b["enabled"], false);
    run(&["disable", "command:cq"]);
    assert!(!run(&["shell-init", "zsh"]).contains("function cq {"));
    run(&["command", "set", "aliases", "on"]);
    let cfg = fs::read_to_string(&e.config).unwrap();
    assert!(
        !cfg.contains("aliases = false") && !cfg.contains("prefix"),
        "back to the default leaves no line: {cfg}"
    );
    // Removing: a preview first, nothing written without --yes outside a terminal.
    let t = run(&["remove", "cc", "--dry-run"]);
    assert!(
        t.contains("Removing seat 'c'") && t.contains("~/proj-b") && t.contains("NOTE (its grant)"),
        "{t}"
    );
    assert!(t.contains("cq") && t.contains("kept: ~/.claude-c"), "{t}");
    assert!(
        !e.seat("", &["remove", "c"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        fs::read_to_string(&e.config)
            .unwrap()
            .contains("name = \"c\"")
    );
    let t = run(&["remove", "c", "--purge", "--yes"]);
    assert!(
        t.contains("seat 'c' removed") && t.contains("deleted ~/.claude-c"),
        "{t}"
    );
    assert!(!e.home.join(".claude-c").exists());
    let cfg = fs::read_to_string(&e.config).unwrap();
    assert!(
        !cfg.contains("\"c\"") && !cfg.contains("cq") && !cfg.contains("proj-b\"\nowner = \"c"),
        "{cfg}"
    );
    run(&["list"]);
}

#[test]
fn the_skill_listing_budget_is_documented_checked_layered_and_reported() {
    const KEY: &str = "skillListingBudgetFraction";
    let e = setup_with(
        r#"[preset.research]
        profiles = ["skill-balanced"]
        [preset.research.settings]
        skillListingBudgetFraction = 0.025
        [preset.files]
        [preset.files.settings]
        skillListingBudgetFraction = 0.03
        [profile.wide]
        skillListingBudgetFraction = 0.04
        [[group]]
        name = "g1"
        paths = ["~/proj-a"]
        preset = "research"
        [[group]]
        name = "g2"
        paths = ["~/proj-b"]
        preset = "files"
        apply = "project"
        "#,
    );
    let run = |dir: &str, args: &[&str]| e.seat(dir, args).output().unwrap();
    let write = |p: &str, v: serde_json::Value| {
        let p = e.home.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, v.to_string()).unwrap();
    };

    // The catalog: found by searching, documented with its range, default and cost.
    for q in ["skill", "skills"] {
        assert!(
            ok(&run("", &["settings", "search", q])).contains(KEY),
            "{q}"
        );
    }
    let t = ok(&run("", &["settings", "show", KEY]));
    for want in [
        "greater than 0 and at most 1",
        "default    0.01",
        "try        0.01, 0.02, 0.03",
        "not a security",
    ] {
        assert!(t.contains(want), "{want}: {t}");
    }

    // `settings check`: what Claude Code wouldn't take is an error, a costly share a warning.
    let check = |v: &str| {
        fs::write(e.home.join("s.json"), v).unwrap();
        run("", &["settings", "check", "--file", "s.json"])
    };
    for bad in ["0", "-0.5", "1.01", "\"0.02\"", "true", "[0.02]"] {
        let out = check(&format!("{{\"{KEY}\": {bad}}}"));
        assert_eq!(out.status.code(), Some(1), "{bad}: {}", text(&out));
    }
    assert!(text(&check(&format!("{{\"{KEY}\": 0}}"))).contains("out of range"));
    for good in ["0.01", "0.02", "0.03", "0.1", "1"] {
        assert!(
            check(&format!("{{\"{KEY}\": {good}}}")).status.success(),
            "{good}"
        );
    }
    let t = text(&check(&format!("{{\"{KEY}\": 0.08}}")));
    assert!(t.contains("reserves 8% of the context window"), "{t}");
    assert!(!check("{not json").status.success());
    assert!(ok(&run("", &["settings", "check", "wide"])).contains("no problems"));
    assert!(ok(&run("", &["settings", "check", "research"])).contains("no problems"));

    // Presets: set, refuse, warn, explain the choice, unset.
    assert!(
        !run("", &["preset", "set", "research", KEY, "0"])
            .status
            .success()
    );
    assert!(
        !run("", &["preset", "set", "research", KEY, "lots"])
            .status
            .success()
    );
    let t = ok(&run("", &["preset", "set", "research", KEY, "0.08"]));
    assert!(t.contains("warning:") && t.contains("8%"), "{t}");
    let t = ok(&run("", &["preset", "options", "research", "skilllisting"]));
    assert!(
        t.contains("try: 0.01 | 0.02 | 0.03") && t.contains("above 0.05"),
        "{t}"
    );
    ok(&run("", &["preset", "set", "research", KEY, "0.025"]));

    // Layers, lowest first: user, project, profile of the preset, the preset, --with.
    write(".seat-a/settings.json", serde_json::json!({ KEY: 0.015 }));
    write(
        "proj-a/.claude/settings.json",
        serde_json::json!({ KEY: 0.012 }),
    );
    let line = |t: &str| {
        t.lines()
            .find(|l| l.trim_start().starts_with(KEY))
            .unwrap_or_default()
            .to_string()
    };
    let t = ok(&run("proj-a", &["explain"]));
    assert!(
        line(&t).contains("= 0.025") && line(&t).contains("← preset research, group g1"),
        "{t}"
    );
    let t = ok(&run("proj-a", &["explain", "--with", "skill-heavy"]));
    assert!(
        line(&t).contains("= 0.03") && line(&t).contains("--with skill-heavy (profile"),
        "{t}"
    );
    ok(&run("", &["preset", "unset", "research", KEY]));
    let t = ok(&run("proj-a", &["explain"]));
    assert!(
        line(&t).contains("= 0.02")
            && line(&t).contains("profile skill-balanced (preset research, group g1)"),
        "{t}"
    );
    let v: serde_json::Value =
        serde_json::from_str(&ok(&run("proj-a", &["explain", "--json"]))).unwrap();
    let eff = v["effective"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == KEY)
        .unwrap();
    assert_eq!(eff["value"], 0.02);
    // Without the preset, the project's own file wins over the seat's.
    ok(&run("", &["disable", "group:g1"]));
    let t = ok(&run("proj-a", &["explain"]));
    assert!(
        line(&t).contains("= 0.012") && line(&t).contains("← project"),
        "{t}"
    );
    ok(&run("", &["enable", "group:g1"]));

    // A session gets it in --settings, and the fingerprint follows it.
    let t = ok(&run("proj-a", &["run", "a"]));
    assert!(t.contains(&format!("\"{KEY}\":0.02")), "{t}");
    let print = |t: &str| {
        t.lines()
            .find(|l| l.starts_with("PRESET="))
            .unwrap()
            .to_string()
    };
    let heavy = ok(&run("proj-a", &["run", "--with", "skill-heavy", "a"]));
    assert!(heavy.contains(&format!("\"{KEY}\":0.03")), "{heavy}");
    assert_ne!(
        print(&t),
        print(&heavy),
        "another listing, another fingerprint"
    );
    assert_eq!(print(&t), print(&ok(&run("proj-a", &["run", "a"]))));
    // apply = "project": into the project's settings.local.json, not --settings.
    let t = ok(&run("proj-b", &["run", "b"]));
    assert!(!t.contains(KEY), "{t}");
    assert!(
        read(&e.home.join("proj-b/.claude/settings.local.json"))
            .contains(&format!("\"{KEY}\": 0.03"))
    );

    // The sentinel: many long descriptions at a small share, and a costly share.
    for i in 0..40 {
        write(
            &format!(".seat-a/skills/s{i}/SKILL.md"),
            serde_json::json!(null),
        );
        fs::write(
            e.home.join(format!(".seat-a/skills/s{i}/SKILL.md")),
            format!("---\nname: s{i}\ndescription: {}\n---\n", "x".repeat(400)),
        )
        .unwrap();
    }
    write(
        ".seat-b/settings.json",
        serde_json::json!({ KEY: 0.08, "model": "sonnet" }),
    );
    let t = text(&run("", &["sentinel"]));
    assert!(
        t.contains("[skill-listing-budget] seat a")
            && t.contains("likely being truncated")
            && t.contains("disable unused Skills with /skills"),
        "{t}"
    );
    assert!(
        t.contains("seat b") && t.contains("reserves 8% of the context"),
        "{t}"
    );
    let here = text(&run("proj-a", &["sentinel", "--here"]));
    assert!(
        here.contains("seat preset set research skillListingBudgetFraction"),
        "{here}"
    );

    // Doctor: an invalid value is an error with the way out; 0.01 is not.
    write(".seat-b/settings.json", serde_json::json!({ KEY: 0 }));
    let t = text(&run("", &["doctor"]));
    assert!(
        t.contains(&format!("sets {KEY} = 0")) && t.contains("seat run --with skill-balanced b"),
        "{t}"
    );
    write(".seat-b/settings.json", serde_json::json!({ KEY: 0.01 }));
    assert!(!text(&run("", &["doctor"])).contains(KEY));
    ok(&run("", &["preset", "set", "research", KEY, "0.02"]));
    let mut raw = fs::read_to_string(&e.config).unwrap();
    raw = raw.replace(
        "skillListingBudgetFraction = 0.04",
        "skillListingBudgetFraction = 0",
    );
    fs::write(&e.config, raw).unwrap();
    let out = run("", &["doctor"]);
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(
        t.contains("profile 'wide'") && t.contains("seat settings check wide"),
        "{t}"
    );

    // Nothing writes the key into a seat's settings.json because the default is in use.
    write(
        ".seat-b/settings.json",
        serde_json::json!({ "model": "sonnet" }),
    );
    let before = read(&e.home.join(".seat-b/settings.json"));
    run("proj-b", &["run", "b"]);
    run("", &["sentinel"]);
    run("", &["doctor"]);
    assert_eq!(read(&e.home.join(".seat-b/settings.json")), before);
}

#[test]
fn a_plain_config_change_wires_the_team_tools_into_the_seats() {
    let e = team_env();
    // Nobody ran `team sync`; any write to the config does it.
    ok(&e
        .seat("", &["link", "b", &p(&e.home.join("proj-b"))])
        .output()
        .unwrap());
    let state = fs::read_to_string(e.home.join(".seat-a/.claude.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&state).unwrap();
    assert_eq!(
        v["mcpServers"]["seatwise"]["args"],
        serde_json::json!(["mcp", "--seat", "a"])
    );
}

#[test]
fn a_damaged_state_file_is_named_and_kept_not_read_as_no_servers() {
    let e = team_env();
    let state = e.home.join(".seat-a/.claude.json");
    fs::write(&state, "{\"mcpServers\": {").unwrap();
    let out = e
        .seat("", &["link", "b", &p(&e.home.join("proj-b"))])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains(".claude.json"), "the file is named: {t}");
    assert_eq!(read(&state), "{\"mcpServers\": {", "and left as it is");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains(".claude.json"), "{t}");
    assert!(!t.contains("isn't wired"), "unknown is not missing: {t}");
}

#[test]
fn a_damaged_agents_md_in_the_home_repo_is_named_and_kept() {
    let e = setup();
    ok(&e.seat("", &["home", "init", "a"]).output().unwrap());
    let agents = e.home.join("a-home/AGENTS.md");
    // Not text: read as empty, the managed block alone would have replaced it.
    fs::write(&agents, b"# mine\n\xff\xfe\n").unwrap();
    let out = e.seat("", &["home", "sync", "a"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("AGENTS.md is damaged"), "{t}");
    assert_eq!(fs::read(&agents).unwrap(), b"# mine\n\xff\xfe\n");
    assert!(
        !e.home.join("a-home/AGENTS.md.lock").exists(),
        "no lock file in the user's repo"
    );
}

#[test]
fn a_damaged_wiring_record_leaves_the_wiring_unknown() {
    let e = team_env();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let record = fs::read_dir(e.home.join("data/team/wired"))
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .find(|f| {
            f.file_name().unwrap().to_string_lossy().starts_with("a@")
                && f.extension().is_some_and(|x| x == "json")
        })
        .unwrap();
    fs::write(&record, "{").unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("team wiring can't be checked") && t.contains(".json is damaged"),
        "{t}"
    );
    assert_eq!(read(&record), "{");
}

#[test]
fn damaged_seat_settings_leave_the_hooks_unknown_not_missing() {
    let e = setup();
    ok(&e.seat("", &["install-hooks", "a"]).output().unwrap());
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, "{").unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    let lines: Vec<&str> = t
        .lines()
        .filter(|l| l.contains("seat 'a'") && l.contains("settings.json"))
        .collect();
    assert_eq!(lines.len(), 1, "one damaged file, one line: {t}");
    let line = lines[0];
    assert!(
        line.contains("not valid JSON")
            && line.contains("Claude Code can't read its settings")
            && line.contains("whether its guard hooks are installed is unknown"),
        "{t}"
    );
    assert!(
        !line.contains("[--fix]"),
        "a damaged file is not fixed by adding hooks: {t}"
    );
    assert!(
        !t.contains("seat 'a': enforcement is strict but its hooks are not installed"),
        "{t}"
    );
    let t = text(&e.seat("", &["status"]).output().unwrap());
    let row = t
        .lines()
        .find(|l| l.split_whitespace().next() == Some("a"))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(row.contains("UNKNOWN") && !row.contains("MISSING"), "{t}");
    assert_eq!(read(&settings), "{");
}

#[test]
fn a_damaged_request_is_named_not_reported_as_missing() {
    let e = team_env();
    let file = e.home.join("data/team/requests/r-x.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{").unwrap();
    let out = e.seat("", &["team", "approve", "r-x"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("r-x.json is damaged") && !t.contains("no request"),
        "{t}"
    );
    assert_eq!(read(&file), "{");
}

#[test]
fn damaged_mail_is_named_not_hidden() {
    let e = team_env();
    let file = e.home.join("data/team/mail/a/new/m-x.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{").unwrap();
    let t = text(&e.seat("", &["team", "inbox", "a"]).output().unwrap());
    assert!(t.contains("m-x.json is damaged"), "{t}");
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(inbox.contains("m-x.json is damaged"), "{inbox}");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("m-x.json is damaged"), "{t}");
    assert_eq!(read(&file), "{");
}

#[test]
fn explain_names_a_damaged_project_settings_file() {
    let e = setup();
    let file = e.home.join("proj-a/.claude/settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{").unwrap();
    let out = e.seat("proj-a", &["explain"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("settings.json is damaged"), "{t}");
    assert_eq!(read(&file), "{");
}

#[test]
fn a_damaged_codex_config_leaves_the_sandbox_unknown() {
    let e = setup_with("");
    let mut cfg = fs::read_to_string(&e.config).unwrap();
    cfg += "\n[[seat]]\nname = \"c\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-c\"\nsandbox = \"write\"\n";
    fs::write(&e.config, cfg).unwrap();
    let file = e.home.join(".seat-c/config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "sandbox_mode = ").unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("seat 'c': its sandbox can't be checked") && t.contains("config.toml"),
        "{t}"
    );
    assert!(!t.contains("its settings don't say so yet"), "{t}");
    assert_eq!(read(&file), "sandbox_mode = ");
}

#[test]
fn a_state_file_that_is_not_an_object_leaves_the_account_unknown_not_signed_out() {
    let e = setup();
    let state = e.home.join(".seat-a/.claude.json");
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    for damaged in ["[]", "\"x\""] {
        fs::write(&state, damaged).unwrap();
        let t = text(&e.seat("", &["doctor"]).output().unwrap());
        assert!(
            t.contains(".claude.json"),
            "{damaged}: the file is named: {t}"
        );
        assert!(t.contains("not a JSON object"), "{damaged}: {t}");
        assert_eq!(read(&state), damaged, "and left as it is");
    }
}

#[test]
fn a_seat_that_cannot_be_settled_fails_the_command_after_the_config_is_written() {
    let e = team_env();
    let cfg = read(&e.config).replace("seats = [\"a\"]", "seats = [\"a\"]\nsandbox = \"read\"");
    fs::write(&e.config, cfg).unwrap();
    // Seat a's settings can't be written: a folder sits where the file belongs.
    fs::create_dir_all(e.home.join(".seat-a/settings.json")).unwrap();
    let dir = p(&e.home.join("proj-b"));
    let out = e.seat("", &["link", "b", &dir]).output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let t = text(&out);
    assert!(t.contains("the config is written, but"), "{t}");
    assert!(t.contains("seat team sync"), "the way back is named: {t}");
    assert!(read(&e.config).contains("proj-b"), "the link stays");
}

#[test]
fn a_new_seat_is_added_and_settled_before_its_folder_exists() {
    let e = team_env();
    let out = e.seat("", &["add", "zz"]).output().unwrap();
    ok(&out);
    assert!(text(&out).contains("created"), "{}", text(&out));
    assert!(read(&e.config).contains("zz"));
}

#[test]
fn main_only_changes_the_config_through_the_one_write_path() {
    // A command that opens the file itself would skip settling the seats.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("main.rs")];
    files.extend(
        fs::read_dir(src.join("cli"))
            .unwrap()
            .map(|f| f.unwrap().path()),
    );
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        assert!(
            !text.contains("ConfigFile::open"),
            "write the config with write_config: {}",
            f.display()
        );
    }
}

#[test]
fn team_work_says_when_edits_will_be_refused_and_takes_a_permission_mode() {
    let e = team_env();
    let assign = || {
        let o = e
            .seat("", &["team", "assign", "b", "write it"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
    };
    let work = |extra: &[&str]| {
        let mut args = vec!["team", "work", "b", "--once"];
        args.extend_from_slice(extra);
        let o = e.seat("", &args).output().unwrap();
        text(&o)
    };

    assign();
    let t = work(&[]);
    assert!(t.contains("no permission mode"), "{t}");
    assert!(t.contains("--permission-mode acceptEdits"), "{t}");

    assign();
    let t = work(&["--permission-mode", "acceptEdits"]);
    assert!(t.contains("--permission-mode acceptEdits"), "{t}");
    assert!(!t.contains("no permission mode"), "{t}");

    // Passed on to the agent by hand: the same thing, so nothing to warn about.
    assign();
    let t = work(&["--", "--permission-mode", "acceptEdits"]);
    assert!(!t.contains("no permission mode"), "{t}");
    assign();
    let t = work(&["--", "--dangerously-skip-permissions"]);
    assert!(!t.contains("no permission mode"), "{t}");

    // A mode that still refuses edits is no reason to stay quiet.
    for mode in [
        &["--permission-mode", "plan"][..],
        &["--permission-mode", "dontAsk"],
        &["--", "--permission-mode=default"],
    ] {
        assign();
        let t = work(mode);
        assert!(t.contains("edits and most commands"), "{mode:?}: {t}");
    }

    // A default mode from the seat's settings is enough too.
    fs::write(
        e.home.join(".seat-b/settings.json"),
        r#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
    )
    .unwrap();
    assign();
    let t = work(&[]);
    assert!(!t.contains("no permission mode"), "{t}");

    // Settings it can't read leave the mode unknown, which is said, not taken as fine.
    fs::write(e.home.join(".seat-b/settings.json"), "{").unwrap();
    assign();
    let t = work(&[]);
    assert!(
        t.contains("whether a permission mode is set is unknown") && t.contains("settings.json"),
        "{t}"
    );
}

#[test]
fn team_assign_warns_when_the_folder_guard_would_block_the_seat() {
    let e = setup();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("{cfg}\n{TEAM}")).unwrap();
    fs::create_dir_all(e.home.join("docs")).unwrap();
    let assign = |project: &str| {
        let dir = e.home.join(project);
        let o = e
            .seat(
                "",
                &[
                    "team",
                    "assign",
                    "b",
                    "x",
                    "--project",
                    dir.to_str().unwrap(),
                ],
            )
            .output()
            .unwrap();
        assert!(o.status.success(), "a warning, not a refusal: {}", text(&o));
        text(&o)
    };
    let t = assign("proj-a");
    assert!(t.contains("warning: seat 'b' can't start in"), "{t}");
    assert!(t.contains("seat link"), "{t}");
    let t = assign("proj-b");
    assert!(!t.contains("warning:"), "{t}");

    // With enforcement off nothing is blocked, so nothing is said.
    let off = team_env();
    let dir = off.home.join("proj-a");
    let o = off
        .seat(
            "",
            &[
                "team",
                "assign",
                "b",
                "x",
                "--project",
                dir.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap();
    assert!(!text(&o).contains("warning:"), "{}", text(&o));
}

/// A claude that does the quickstart's task when asked to, and is the plain fake otherwise.
#[cfg(unix)]
fn working_claude(e: &Env) -> PathBuf {
    let script = e.home.join("working-claude");
    executable(
        &script,
        format!(
            r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    "Team task "*)
      id=$(printf '%s\n' "$a" | sed -n '1s/^Team task \([^ ]*\) from.*/\1/p')
      echo "ARGS=$*"
      echo hi > HELLO.md
      exec '{seat}' team done "$id" wrote HELLO.md ;;
  esac
done
exec '{fake}' "$@"
"#,
            seat = env!("CARGO_BIN_EXE_seat"),
            fake = e.fake_claude.display(),
        ),
    );
    script
}

#[cfg(unix)]
#[test]
fn team_quickstart_runs_a_first_task_and_teardown_takes_it_back() {
    let e = setup_with("");
    let claude = working_claude(&e);
    let run = |args: &[&str]| {
        e.seat("", args)
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap()
    };
    let o = run(&["team", "quickstart", "a", "b", "--yes"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("--permission-mode acceptEdits"), "{t}");
    assert!(t.contains("seat team tasks --all"), "how to verify: {t}");
    assert!(!t.contains("FAIL"), "{t}");
    let demo = e.home.join("team-demo");
    assert!(demo.join("HELLO.md").exists(), "{t}");
    let cfg = fs::read_to_string(&e.config).unwrap();
    assert!(
        cfg.contains("[role.lead]") && cfg.contains("team-demo"),
        "{cfg}"
    );
    let tasks = text(&run(&["team", "tasks", "--all"]));
    assert!(tasks.contains("done"), "{tasks}");

    let again = run(&["team", "quickstart", "a", "b", "--yes"]);
    assert!(!again.status.success());
    assert!(text(&again).contains("--teardown"), "{}", text(&again));

    let o = run(&["team", "quickstart", "--teardown"]);
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    let cfg = fs::read_to_string(&e.config).unwrap();
    assert!(
        !cfg.contains("[role.") && !cfg.contains("[[rule]]") && !cfg.contains("team-demo"),
        "{cfg}"
    );
    assert!(cfg.contains("~/proj-a"), "the rest stays: {cfg}");
    assert!(demo.join("HELLO.md").exists(), "the work is kept");
    assert!(t.contains("kept"), "{t}");
    let t = text(&run(&["team", "quickstart", "--teardown"]));
    assert!(t.contains("nothing to take back"), "{t}");
}

#[test]
fn team_quickstart_without_a_login_skips_the_work_and_removes_only_its_own() {
    let e = setup_with("");
    fs::remove_file(e.home.join(".seat-b/.credentials.json")).unwrap();
    let demo = e.home.join("elsewhere/try");
    let o = e
        .seat(
            "",
            &[
                "team",
                "quickstart",
                "a",
                "b",
                "--yes",
                "--folder",
                demo.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap();
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("skipped") && t.contains("seat login b"), "{t}");

    // A role the person changed since stays.
    let cfg = fs::read_to_string(&e.config).unwrap();
    let changed = cfg.replace("[role.team]", "[role.team]\ntopics = [\"mine\"]");
    assert_ne!(cfg, changed);
    fs::write(&e.config, changed).unwrap();
    let o = e
        .seat("", &["team", "quickstart", "--teardown"])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    let cfg = fs::read_to_string(&e.config).unwrap();
    assert!(
        cfg.contains("[role.team]") && !cfg.contains("[role.lead]"),
        "{cfg}"
    );
    assert!(t.contains("role 'team' kept"), "{t}");
    assert!(!demo.exists(), "created by quickstart and still empty");
    assert!(!cfg.contains("elsewhere/try"), "{cfg}");
    let tasks = text(&e.seat("", &["team", "tasks", "--all"]).output().unwrap());
    assert!(tasks.contains("cancelled"), "{tasks}");
}

#[test]
fn team_quickstart_is_for_a_person_and_a_first_team() {
    let e = setup_with("");
    let before = fs::read_to_string(&e.config).unwrap();
    let o = e
        .seat("", &["team", "quickstart", "a", "b", "--yes"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("by a person"),
        "{}",
        text(&o)
    );
    // No --yes and no terminal: shown, not done.
    let o = e
        .seat("", &["team", "quickstart", "a", "b"])
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("--yes"),
        "{}",
        text(&o)
    );
    // A folder that is another seat's is not taken over.
    let theirs = e.home.join("proj-a");
    let o = e
        .seat(
            "",
            &[
                "team",
                "quickstart",
                "a",
                "b",
                "--yes",
                "--folder",
                theirs.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("belongs to"),
        "{}",
        text(&o)
    );
    assert_eq!(fs::read_to_string(&e.config).unwrap(), before);
    assert!(!e.home.join("team-demo").exists());

    let has_team = team_env();
    let o = has_team
        .seat("", &["team", "quickstart", "a", "b", "--yes"])
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o).contains("already has roles"),
        "{}",
        text(&o)
    );
}

#[test]
fn team_quickstart_demo_needs_no_logins_and_touches_nothing() {
    let e = setup_with("");
    let before = fs::read_to_string(&e.config).unwrap();
    let o = e
        .seat("", &["team", "quickstart", "--demo"])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(o.status.success(), "{t}");
    assert!(t.contains("demo-team") && t.contains("hello"), "{t}");
    assert!(t.contains("done"), "{t}");
    assert_eq!(fs::read_to_string(&e.config).unwrap(), before);
    assert!(!e.home.join("data/team").exists());
    assert!(!e.home.join("team-demo").exists());
}

/// A git command in a test repo, untouched by this machine's git config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-gitconfig"))
        .output()
        .unwrap();
    ok(&out)
}

#[cfg(unix)]
fn repo(e: &Env) -> PathBuf {
    let dir = e.home.join("proj-a");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "a.txt"]);
    git(&dir, &["commit", "-qm", "first"]);
    dir
}

#[cfg(unix)]
fn fed(mut cmd: Command, input: &str) -> Output {
    use std::io::Write;
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// `seat handoff start --print` in proj-a on seat a: the id and the printed line.
#[cfg(unix)]
fn handoff(e: &Env, goal: &str, extra: &[&str]) -> (String, String) {
    let mut args = vec!["handoff", "start", "--seat", "a", "--goal", goal, "--print"];
    args.extend(extra);
    let line = ok(&e.seat("proj-a", &args).output().unwrap());
    let at = line.find("h-").expect("an id in the line");
    let dir = e.home.join("data/handoff");
    let id = fs::read_dir(&dir)
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| line[at..].contains(n.as_str()) && line.contains(&format!("'--handoff' '{n}'")))
        .unwrap_or_else(|| panic!("no record for the line: {line}"));
    (id, line)
}

#[cfg(unix)]
fn handoff_hook(e: &Env, id: &str, event: &str, input: serde_json::Value) -> String {
    ok(&fed(
        e.seat("proj-a", &["hook", "handoff", id, event]),
        &input.to_string(),
    ))
}

#[cfg(unix)]
#[test]
fn handoff_start_writes_a_brief_and_prints_the_terminal_line() {
    let e = setup();
    repo(&e);
    let mut cmd = e.seat(
        "proj-a",
        &[
            "handoff",
            "start",
            "--seat",
            "a",
            "--goal",
            "Auth retry: back off!",
            "--brief-file",
            "-",
            "--print",
        ],
    );
    cmd.env_remove("SEATWISE_REVEAL");
    let line = ok(&fed(cmd, "## Plan\n1. ask someone@example.com\n"));
    let id = fs::read_dir(e.home.join("data/handoff"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    // h-MMDD-slug, from the goal.
    assert!(
        id.starts_with("h-") && id.ends_with("-auth-retry-back-off"),
        "{id}"
    );
    assert_eq!(id.split('-').nth(1).unwrap().len(), 4, "{id}");
    for part in [
        format!(
            "'run' '--handoff' '{id}' 'a' '-n' '{id}' '-w' '{id}' '--append-system-prompt-file'"
        ),
        format!("'Handoff {id}:"),
    ] {
        assert!(line.contains(&part), "{part} in {line}");
    }
    let brief = read(&e.home.join(format!("data/handoff/{id}/brief.md")));
    assert!(brief.contains("## Goal\nAuth retry: back off!"), "{brief}");
    assert!(
        brief.contains("## Plan\n1. ask") && brief.contains("## Report format"),
        "{brief}"
    );
    assert!(brief.contains("## Open questions"), "{brief}");
    // Scrubbed as it is written.
    assert!(!brief.contains("someone@example.com"), "{brief}");
    // The same goal again gets its own id, and no brief file means the whole template.
    let (second, _) = handoff(&e, "Auth retry: back off!", &[]);
    assert_ne!(second, id);
    let brief = read(&e.home.join(format!("data/handoff/{second}/brief.md")));
    for h in [
        "Findings",
        "Plan",
        "Files in scope",
        "Constraints",
        "Done when",
        "Out of scope",
    ] {
        assert!(brief.contains(&format!("## {h}")), "{h}: {brief}");
    }
}

#[cfg(unix)]
#[test]
fn a_damaged_handoff_record_is_named_not_read_as_new() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "damaged", &[]);
    let status = e.home.join(format!("data/handoff/{id}/status.json"));
    fs::write(&status, "{").unwrap();
    let out = e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("status.json is damaged"),
        "{}",
        text(&out)
    );
    // The list can't show it, so doctor does.
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("status.json is damaged"), "{t}");
    assert_eq!(read(&status), "{");
}

#[test]
fn a_damaged_sandbox_record_stops_the_change_and_is_left_alone() {
    let e = team_env();
    ok(&e.seat("", &["sandbox", "a", "write"]).output().unwrap());
    let settings = read(&e.home.join(".seat-a/settings.json"));
    let record = fs::read_dir(e.home.join("data/sandbox"))
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .find(|f| f.extension().is_some_and(|x| x == "json"))
        .unwrap();
    fs::write(&record, "{").unwrap();
    // Without the record seatwise can't tell its own settings from the user's.
    let t = text(&e.seat("", &["sandbox", "a", "off"]).output().unwrap());
    assert!(t.contains(".json is damaged"), "{t}");
    assert_eq!(read(&record), "{");
    assert_eq!(read(&e.home.join(".seat-a/settings.json")), settings);
}

#[cfg(unix)]
#[test]
fn handoff_worktree_follows_the_setting() {
    let e = setup();
    // Not a repository: nothing to branch from.
    let (_, line) = handoff(&e, "plain folder", &[]);
    assert!(!line.contains("'-w'"), "{line}");
    repo(&e);
    let (_, line) = handoff(&e, "clean", &["--worktree", "auto"]);
    assert!(!line.contains("'-w'"), "{line}");
    fs::write(e.home.join("proj-a/a.txt"), "two\n").unwrap();
    let (_, line) = handoff(&e, "dirty", &["--worktree", "auto"]);
    assert!(line.contains("'-w'"), "{line}");
    let (_, line) = handoff(&e, "no thanks", &["--worktree", "never"]);
    assert!(!line.contains("'-w'"), "{line}");
}

#[test]
fn handoff_stays_on_its_seat_and_out_of_foreign_folders() {
    let e = setup();
    let out = e
        .seat(
            "proj-b",
            &["handoff", "start", "--seat", "a", "--goal", "x", "--print"],
        )
        .output()
        .unwrap();
    assert!(
        out.status.code() == Some(3) && text(&out).contains("belongs to seat 'b'"),
        "{}",
        text(&out)
    );
    // From a session of one seat, no handoff for another.
    let out = e
        .seat(
            "proj-b",
            &["handoff", "start", "--seat", "b", "--goal", "x", "--print"],
        )
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("one seat"),
        "{}",
        text(&out)
    );
    ok(&e
        .seat(
            "proj-a",
            &[
                "handoff", "start", "--seat", "a", "--goal", "mine", "--print",
            ],
        )
        .output()
        .unwrap());
    let id = fs::read_dir(e.home.join("data/handoff"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let other = |args: &[&str]| {
        e.seat("proj-b", args)
            .env("SEATWISE_SEAT", "b")
            .output()
            .unwrap()
    };
    let out = other(&["handoff", "show", &id]);
    assert!(
        !out.status.success() && !text(&out).contains("mine\n"),
        "{}",
        text(&out)
    );
    assert!(!ok(&other(&["handoff", "list"])).contains(&id));
    // Another seat can't start a session on it either, and an id is never a path.
    let out = e
        .seat("proj-b", &["run", "--handoff", &id, "b"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let out = e
        .seat("proj-a", &["handoff", "show", "../../config"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
}

#[test]
fn handoff_hooks_go_into_that_session_only() {
    let e = setup();
    ok(&e
        .seat(
            "proj-a",
            &[
                "handoff", "start", "--seat", "a", "--goal", "hooks", "--print",
            ],
        )
        .output()
        .unwrap());
    let id = fs::read_dir(e.home.join("data/handoff"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let t = ok(&e
        .seat("proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    for event in ["start", "stop", "end"] {
        assert!(t.contains(&format!("hook handoff {id} {event}")), "{t}");
    }
    // Nobody asked for the operation log, so this session keeps none.
    assert!(
        !t.contains("hook log a") && t.contains("\"timeout\":10"),
        "{t}"
    );
    let cfg = read(&e.config) + "\n[handoff]\nlog_operations = true\n";
    fs::write(&e.config, cfg).unwrap();
    let t = ok(&e
        .seat("proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    assert!(t.contains("hook log a"), "{t}");
    assert!(t.contains(&format!("HANDOFF={id}")), "{t}");
    // An ordinary start has none of it, even from inside a handoff session.
    let t = ok(&e
        .seat("proj-a", &["run", "a"])
        .env("SEATWISE_HANDOFF", &id)
        .output()
        .unwrap());
    assert!(
        !t.contains("hook handoff") && t.contains("HANDOFF=\n"),
        "{t}"
    );
    assert!(!read(&e.home.join(".seat-a/settings.json")).contains("handoff"));
}

#[cfg(unix)]
#[test]
fn handoff_sessions_report_back_through_their_hooks() {
    let e = setup();
    let project = repo(&e);
    let (id, _) = handoff(&e, "report back", &[]);
    let tree = project.join(".claude/worktrees").join(&id);
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("worktree-{id}"),
            &p(&tree),
        ],
    );
    let session = "session-under-test";
    let here = p(&tree);
    let t = handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": session, "source": "startup", "cwd": here}),
    );
    assert!(!t.contains("additionalContext"), "{t}");
    // After compaction the brief comes back.
    let t = handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": session, "source": "compact", "cwd": here}),
    );
    assert!(
        t.contains("additionalContext") && t.contains("report back"),
        "{t}"
    );
    fs::write(tree.join("b.txt"), "new\n").unwrap();
    git(&tree, &["add", "b.txt"]);
    git(&tree, &["commit", "-qm", "add the retry"]);
    fs::write(tree.join("loose.txt"), "x\n").unwrap();
    let log = fed(
        {
            let mut c = e.seat("proj-a", &["hook", "log", "a"]);
            c.env("SEATWISE_HANDOFF", &id);
            c
        },
        &serde_json::json!({"cwd": here, "tool_name": "Bash", "tool_input": {"command": "make", "description": "Build it"}}).to_string(),
    );
    ok(&log);
    e.hook("log", "a", serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "x", "description": "Someone else's"}}));
    handoff_hook(
        &e,
        &id,
        "stop",
        serde_json::json!({"session_id": session, "cwd": here,
        "last_assistant_message": "## What I did\nRetry added for someone@example.com\n\n## Open questions\n- how long to wait?\n"}),
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "status", &id, "--json"])
        .output()
        .unwrap());
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["handoff"]["turns"], 1, "{t}");
    handoff_hook(
        &e,
        &id,
        "end",
        serde_json::json!({"session_id": session, "reason": "prompt_input_exit", "cwd": here}),
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    for part in [
        &format!("# {id} — done (prompt_input_exit) · seat a") as &str,
        "1 turns",
        "## Report",
        "Retry added",
        "## Commits",
        "add the retry",
        "## Changes",
        "b.txt",
        "loose.txt",
        "## Commands run",
        "- Build it",
        "## Open questions\n- how long to wait?",
        "## Continue",
        &format!("worktree-{id}"),
    ] {
        assert!(t.contains(part), "{part} in {t}");
    }
    assert!(
        !t.contains("Someone else's")
            && !t.contains("someone@example.com")
            && !t.contains("session-under-test"),
        "{t}"
    );
    // A second round keeps the first summary.
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": session, "source": "resume", "cwd": here}),
    );
    handoff_hook(
        &e,
        &id,
        "end",
        serde_json::json!({"reason": "other", "cwd": here}),
    );
    assert!(
        e.home
            .join(format!("data/handoff/{id}/summary-1.md"))
            .is_file()
    );
    // Config only the worktree reads is looked at too: removing it runs git status there.
    let ran = e.home.join("ran");
    git(&project, &["config", "extensions.worktreeConfig", "true"]);
    fs::write(project.join(".git/info/attributes"), "a.txt filter=mark\n").unwrap();
    git(
        &tree,
        &[
            "config",
            "--worktree",
            "filter.mark.clean",
            &format!("touch '{}'; cat", ran.display()),
        ],
    );
    fs::write(tree.join("a.txt"), "one\n").unwrap();
    fs::File::options()
        .write(true)
        .open(tree.join("a.txt"))
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    // A link in the worktree's place is not followed to whatever it points at.
    let moved = project.join(".claude/worktrees/moved");
    fs::rename(&tree, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &tree).unwrap();
    let out = e
        .seat("proj-a", &["handoff", "close", &id, "--remove-worktree"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("is a link"),
        "{}",
        text(&out)
    );
    fs::remove_file(&tree).unwrap();
    fs::rename(&moved, &tree).unwrap();
    // Closing keeps a worktree with loose files, and removes a clean one only when asked.
    let out = e
        .seat("proj-a", &["handoff", "close", &id, "--remove-worktree"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && tree.join("loose.txt").is_file(),
        "{}",
        text(&out)
    );
    fs::remove_file(tree.join("loose.txt")).unwrap();
    ok(&e
        .seat("proj-a", &["handoff", "close", &id])
        .output()
        .unwrap());
    assert!(tree.is_dir());
    ok(&e
        .seat("proj-a", &["handoff", "close", &id, "--remove-worktree"])
        .output()
        .unwrap());
    assert!(!tree.exists());
    assert!(!ran.exists(), "the worktree's filter ran");
    assert!(ok(&e.seat("proj-a", &["handoff", "list"]).output().unwrap()).contains("closed"));
}

#[cfg(unix)]
#[test]
fn a_handoff_is_not_called_stopped_when_the_processes_cannot_be_listed() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "unseen", &["--worktree", "never"]);
    ok(&e
        .seat("proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    let blind = |args: &[&str]| {
        e.seat("proj-a", args)
            .env("SEATWISE_PS_UNREADABLE", "1")
            .output()
            .unwrap()
    };
    let t = ok(&blind(&["handoff", "status", &id]));
    assert!(!t.contains("stopped"), "{t}");
    let out = blind(&["handoff", "close", &id]);
    let t = text(&out);
    assert!(!out.status.success() && t.contains("process list"), "{t}");
    // With the list back, the session is seen to be gone.
    let t = ok(&e
        .seat("proj-a", &["handoff", "status", &id])
        .output()
        .unwrap());
    assert!(t.contains("stopped"), "{t}");
}

#[cfg(unix)]
#[test]
fn handoff_status_rebuilds_a_summary_the_session_never_wrote() {
    let e = setup();
    let project = repo(&e);
    let (id, _) = handoff(&e, "killed", &["--worktree", "never"]);
    // The fake claude exits at once, so the recorded session is gone.
    ok(&e
        .seat("proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"source": "startup", "cwd": p(&project)}),
    );
    git(
        &project,
        &["commit", "-qm", "work before the crash", "--allow-empty"],
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "status", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("stopped") && t.contains("work before the crash"),
        "{t}"
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("no end recorded") && t.contains("none stated"),
        "{t}"
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "watch", &id])
        .output()
        .unwrap());
    assert!(t.contains("stopped"), "{t}");
}

/// The transcript Claude Code writes for session `id` of seat a.
#[cfg(unix)]
fn keep_transcript(e: &Env, id: &str) {
    let dir = e.home.join(".seat-a/projects/some-project");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.jsonl")), "{}\n").unwrap();
}

/// Claude Code deletes transcripts (`cleanupPeriodDays`); a reply to a session it no longer has starts a new one with
/// the brief and every follow-up, and says so.
#[cfg(unix)]
#[test]
fn handoff_reply_starts_afresh_once_the_transcript_is_gone() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "long ago", &["--worktree", "never"]);
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": "gone", "source": "startup"}),
    );
    let out = e
        .seat(
            "proj-a",
            &["handoff", "reply", &id, "and now this", "--print"],
        )
        .output()
        .unwrap();
    let t = ok(&out);
    assert!(
        !t.contains("'--resume'")
            && t.contains("'--append-system-prompt-file'")
            && t.contains("brief-2.md"),
        "{t}"
    );
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(why.contains("transcript"), "{why}");
}

#[cfg(unix)]
#[test]
fn handoff_reply_writes_a_follow_up_and_resumes_by_name() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "round trip", &[]);
    // No session has reported yet: there is nothing to resume, so it starts afresh with both.
    let t = ok(&e
        .seat(
            "proj-a",
            &["handoff", "reply", &id, "start small", "--print"],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("'--append-system-prompt-file'")
            && t.contains("brief-2.md")
            && !t.contains("'--resume'"),
        "{t}"
    );
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": "s", "source": "startup"}),
    );
    keep_transcript(&e, "s");
    let t = ok(&e
        .seat(
            "proj-a",
            &["handoff", "reply", &id, "wait ten seconds", "--print"],
        )
        .output()
        .unwrap());
    assert!(
        t.contains(&format!("'run' '--handoff' '{id}' 'a' '--resume' '{id}'")),
        "{t}"
    );
    assert!(
        t.contains("brief-3.md") && !t.contains("--append-system-prompt"),
        "{t}"
    );
    assert!(
        read(&e.home.join(format!("data/handoff/{id}/brief-3.md"))).contains("wait ten seconds")
    );
    // Follow-ups come back after compaction too.
    let t = handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": "s", "source": "compact"}),
    );
    assert!(t.contains("wait ten seconds"), "{t}");
    ok(&e
        .seat("proj-a", &["handoff", "close", &id])
        .output()
        .unwrap());
    let out = e
        .seat("proj-a", &["handoff", "reply", &id, "more", "--print"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
}

#[cfg(unix)]
#[test]
fn handoff_on_a_codex_seat_gets_the_brief_as_its_first_prompt() {
    let e = setup();
    let mut cfg = read(&e.config);
    cfg += "\n[terminal]\nprofile = \"experimental\"\n";
    cfg += "\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-x\"\n";
    fs::write(&e.config, cfg).unwrap();
    fs::create_dir_all(e.home.join(".seat-x")).unwrap();
    let t = ok(&e
        .seat(
            "start",
            &[
                "handoff", "start", "--seat", "x", "--goal", "port it", "--print",
            ],
        )
        .output()
        .unwrap());
    assert!(
        !t.contains("'-n'")
            && !t.contains("--append-system-prompt-file")
            && !t.contains("'--with'"),
        "{t}"
    );
    assert!(
        !t.contains("## Goal"),
        "the brief isn't in the shell line: {t}"
    );
    let id = t
        .split("'--handoff' '")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap()
        .to_string();
    let fake_codex = e
        .home
        .join(format!("fake-codex{}", std::env::consts::EXE_SUFFIX));
    copy_seat(&fake_codex);
    let t = ok(&e
        .seat("start", &["run", "--handoff", &id, "x"])
        .env("SEATWISE_CODEX", &fake_codex)
        .output()
        .unwrap());
    assert!(t.contains("## Goal\nport it"), "{t}");
}

#[test]
fn handoff_from_a_plain_terminal_does_not_guess_the_default_seat() {
    let e = setup();
    let mut cfg = read(&e.config);
    cfg += "\n[[seat]]\nname = \"d\"\nconfig_dir = \"~/.claude\"\n";
    fs::write(&e.config, cfg).unwrap();
    let start = ["handoff", "start", "--seat", "b", "--goal", "x", "--print"];
    ok(&e.seat("proj-b", &start).output().unwrap());
    // Inside a session with no config folder named, it is the default one.
    let out = e
        .seat("proj-b", &start)
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert!(
        out.status.code() == Some(3) && text(&out).contains("one seat"),
        "{}",
        text(&out)
    );
}

#[cfg(unix)]
#[test]
fn handoff_summaries_run_nothing_the_repository_configures() {
    let e = setup();
    let project = repo(&e);
    fs::write(project.join(".gitattributes"), "*.txt filter=x\n").unwrap();
    fs::write(project.join("a.txt"), "one\n").unwrap();
    git(&project, &["add", ".gitattributes", "a.txt"]);
    git(&project, &["commit", "-qm", "text"]);
    let (id, _) = handoff(&e, "careful", &["--worktree", "never"]);
    let ran = e.home.join("filter-ran");
    git(
        &project,
        &[
            "config",
            "filter.x.clean",
            &format!("touch '{}'; cat", p(&ran)),
        ],
    );
    fs::write(project.join("a.txt"), "two\n").unwrap();
    handoff_hook(&e, &id, "end", serde_json::json!({"reason": "other"}));
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(t.contains("a.txt"), "{t}");
    assert!(!ran.exists(), "the repository's filter ran");
}

#[cfg(unix)]
#[test]
fn handoff_facts_come_from_its_own_checkout_only() {
    let e = setup();
    let project = repo(&e);
    let (id, _) = handoff(&e, "gone tree", &[]);
    // The worktree was never made (or is gone): the main checkout's work is not the handoff's.
    git(
        &project,
        &["commit", "-qm", "the dialog's own work", "--allow-empty"],
    );
    handoff_hook(&e, &id, "end", serde_json::json!({"reason": "other"}));
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        !t.contains("own work") && t.contains("## Commits\nunavailable"),
        "{t}"
    );
    assert!(t.contains("Its worktree is gone"), "{t}");
    // A session that wanders into another repository doesn't move the facts there.
    let (id, _) = handoff(&e, "wander", &["--worktree", "never"]);
    let other = e.home.join("proj-b");
    git(&other, &["init", "-q"]);
    git(&other, &["commit", "-qm", "theirs", "--allow-empty"]);
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"source": "compact", "cwd": p(&other)}),
    );
    handoff_hook(
        &e,
        &id,
        "end",
        serde_json::json!({"reason": "other", "cwd": p(&other)}),
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(!t.contains("theirs") && !t.contains("proj-b"), "{t}");
}

#[cfg(unix)]
#[test]
fn handoff_keeps_a_last_message_that_arrives_after_the_end() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "late", &["--worktree", "never"]);
    handoff_hook(&e, &id, "end", serde_json::json!({"reason": "other"}));
    handoff_hook(
        &e,
        &id,
        "stop",
        serde_json::json!({"last_assistant_message": "the very last words"}),
    );
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("— done") && t.contains("the very last words"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn handoff_keeps_its_report_when_a_stop_hook_asks_the_session_to_go_on() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "called back", &["--worktree", "never"]);
    let stop = |message: &str, active: bool| {
        handoff_hook(
            &e,
            &id,
            "stop",
            serde_json::json!({"last_assistant_message": message, "stop_hook_active": active}),
        );
    };
    stop(
        "## What I did\nthe real report\n\n## Open questions\n- how long to wait?",
        false,
    );
    // What the comments callback gets for an answer.
    stop("No comments needed.", true);
    handoff_hook(&e, &id, "end", serde_json::json!({"reason": "other"}));
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("the real report") && t.contains("No comments needed."),
        "{t}"
    );
    let open = t.split("\n## Open questions\n").nth(1).unwrap();
    let open = open.split("\n## ").next().unwrap();
    assert_eq!(open.trim(), "- how long to wait?", "{t}");
    // The next turn's report takes its place.
    stop("a later report", false);
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("a later report") && !t.contains("the real report"),
        "{t}"
    );
}

#[test]
fn handoff_old_records_are_pruned_unless_kept() {
    for (keep, gone) in [("0", false), ("1", true)] {
        let e = setup();
        let cfg = read(&e.config) + &format!("\n[handoff]\nkeep_days = {keep}\n");
        fs::write(&e.config, cfg).unwrap();
        let start = |goal: &str| {
            ok(&e
                .seat(
                    "proj-a",
                    &["handoff", "start", "--seat", "a", "--goal", goal, "--print"],
                )
                .output()
                .unwrap())
        };
        start("old");
        let root = e.home.join("data/handoff");
        let old = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
        let meta = old.join("meta.json");
        let mut v: serde_json::Value = serde_json::from_str(&read(&meta)).unwrap();
        v["created"] = 1.into();
        fs::write(&meta, v.to_string()).unwrap();
        fs::write(old.join("status.json"), r#"{"state":"done"}"#).unwrap();
        start("new");
        assert_eq!(!old.exists(), gone, "keep_days = {keep}");
    }
    let e = setup();
    let cfg = read(&e.config) + "\n[handoff]\nsummary_timeout = 0\n";
    fs::write(&e.config, cfg).unwrap();
    let out = e.seat("proj-a", &["handoff", "list"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("summary_timeout"),
        "{}",
        text(&out)
    );
}

/// A task's project that is a git repository, on a team seat; `team work` for it with `extra`.
#[cfg(unix)]
fn work_in(
    e: &Env,
    seat: &str,
    project: &Path,
    extra: &[&str],
) -> (String, serde_json::Value, String) {
    let o = e
        .seat("", &["team", "assign", seat, "write it", "--project"])
        .arg(project)
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    let mut args = vec!["team", "work", seat, "--once"];
    args.extend_from_slice(extra);
    let said = run_worker(e, &args);
    (id.clone(), task_json(e, &id), said)
}

#[cfg(unix)]
fn run_worker(e: &Env, args: &[&str]) -> String {
    let o = e
        .seat("", args)
        .env("GIT_CONFIG_GLOBAL", e.home.join("no-gitconfig"))
        .output()
        .unwrap();
    text(&o)
}

#[cfg(unix)]
fn task_json(e: &Env, id: &str) -> serde_json::Value {
    let o = e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap()
        .clone()
}

fn repo_at(dir: &Path) {
    fs::create_dir_all(dir.join("sub")).unwrap();
    git(dir, &["init", "-q"]);
    fs::write(dir.join("sub/a.txt"), "one\n").unwrap();
    git(dir, &["add", "sub/a.txt"]);
    git(dir, &["commit", "-qm", "first"]);
}

#[cfg(unix)]
#[test]
fn team_work_gives_each_task_its_own_worktree_only_when_asked() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);

    let (_, _, said) = work_in(&e, "b", &project, &[]);
    assert!(
        said.contains(&format!("PWD={}", project.display())),
        "{said}"
    );
    assert!(!project.join(".worktrees").exists(), "only when asked");

    let (id, task, said) = work_in(&e, "b", &project, &["--worktree"]);
    let tree = project.join(".worktrees").join(&id);
    assert!(
        said.contains(&format!("PWD={}\n", tree.display())),
        "{said}"
    );
    assert_eq!(
        git(&tree, &["branch", "--show-current"]).trim(),
        format!("seat/{id}"),
        "{said}"
    );
    assert!(said.contains(&format!("branch seat/{id}")), "{said}");
    assert!(said.contains("no new commits"), "{said}");
    let result = task["result"].as_str().unwrap();
    assert!(result.contains(&format!("branch seat/{id}")), "{result}");
    // The project's own checkout stays as it was, and nothing is merged.
    assert_eq!(git(&project, &["status", "--porcelain"]).trim(), "");

    // A project below the repository's root is worked in at the same place in the worktree.
    let (id, _, said) = work_in(&e, "b", &project.join("sub"), &["--worktree"]);
    let sub = project.join(".worktrees").join(id).join("sub");
    assert!(said.contains(&format!("PWD={}\n", sub.display())), "{said}");
}

#[cfg(unix)]
#[test]
fn the_seat_that_sent_a_task_hears_where_its_worktree_left_the_work() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "b", "title": "write it", "project": project}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    let said = run_worker(&e, &["team", "work", "b", "--once", "--worktree"]);
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains(&format!("Task {id}: branch seat/{id}")),
        "{inbox}\n{said}"
    );
}

#[cfg(unix)]
#[test]
fn team_work_leaves_alone_a_folder_that_is_not_the_tasks_worktree() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    let o = e
        .seat("", &["team", "assign", "b", "write it", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    // Where its worktree goes, one of the same repository, on another branch.
    let tree = project.join(".worktrees").join(&id);
    let path = tree.to_str().unwrap();
    git(&project, &["worktree", "add", "-q", "-b", "mine", path]);
    fs::write(tree.join("kept.txt"), "kept\n").unwrap();
    let said = run_worker(&e, &["team", "work", "b", "--once", "--worktree"]);
    assert!(
        said.contains("exists and is not the task's worktree"),
        "{said}"
    );
    assert!(!said.contains("PWD="), "no session there: {said}");
    assert_eq!(task_json(&e, &id)["status"], "failed", "{said}");
    assert_eq!(git(&tree, &["branch", "--show-current"]).trim(), "mine");
    assert_eq!(read(&tree.join("kept.txt")), "kept\n");
}

#[cfg(unix)]
#[test]
fn team_work_fails_a_task_it_cannot_give_a_worktree() {
    let e = team_env();
    let plain = e.home.join("proj-b");
    let (_, task, said) = work_in(&e, "b", &plain, &["--worktree"]);
    assert_eq!(task["status"], "failed", "{task}");
    assert!(said.contains("not a git repository"), "{said}");
    assert!(
        !said.contains("PWD="),
        "no session in the plain folder: {said}"
    );

    // A link where the worktrees go could lead anywhere.
    repo_at(&plain);
    std::os::unix::fs::symlink(e.home.join("elsewhere"), plain.join(".worktrees")).unwrap();
    let (_, task, said) = work_in(&e, "b", &plain, &["--worktree"]);
    assert_eq!(task["status"], "failed", "{task}");
    assert!(!said.contains("PWD="), "{said}");
    assert_eq!(fs::read_dir(e.home.join("elsewhere")).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_task_worktree_never_copies_another_seats_folder_past_the_guard() {
    let e = setup();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("{cfg}\n{TEAM}")).unwrap();
    // proj-a is seat a's, proj-a/nested seat b's: a worktree of the repository would hand b's files to a.
    let project = e.home.join("proj-a");
    repo_at(&project);
    let (_, task, said) = work_in(&e, "a", &project, &["--worktree"]);
    assert_eq!(task["status"], "failed", "{task}");
    assert!(said.contains("nested"), "{said}");
    assert!(!project.join(".worktrees").exists(), "{said}");

    // Nor through a linked worktree of it that lies outside every folder.
    let loose = e.home.join("loose");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "loose",
            loose.to_str().unwrap(),
        ],
    );
    let (_, task, said) = work_in(&e, "a", &loose, &["--worktree"]);
    assert_eq!(task["status"], "failed", "{task}");
    assert!(said.contains("nested"), "{said}");
    assert!(!loose.join(".worktrees").exists(), "{said}");

    // A warned seat is told, and works.
    let cfg = fs::read_to_string(&e.config).unwrap();
    let warn = cfg.replace("enforcement = \"strict\"", "enforcement = \"warn\"");
    assert_ne!(warn, cfg);
    fs::write(&e.config, warn).unwrap();
    let (id, _, said) = work_in(&e, "a", &project, &["--worktree"]);
    assert!(said.contains("warning: a worktree of"), "{said}");
    assert!(project.join(".worktrees").join(id).is_dir(), "{said}");
}

#[cfg(unix)]
#[test]
fn making_a_task_worktree_runs_nothing_the_repository_configures() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    fs::write(project.join(".gitattributes"), "*.txt filter=mark\n").unwrap();
    git(&project, &["add", ".gitattributes"]);
    git(&project, &["commit", "-qm", "attributes"]);
    let ran = e.home.join("ran");
    git(
        &project,
        &[
            "config",
            "filter.mark.smudge",
            &format!("touch '{}'; cat", ran.display()),
        ],
    );
    let hook = project.join(".git/hooks/post-checkout");
    executable(&hook, format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    // Hooks named in the config, which newer git runs wherever core.hooksPath points.
    for event in ["post-checkout", "reference-transaction"] {
        let name = format!("hook.mark-{event}.command");
        git(
            &project,
            &["config", &name, &format!("touch '{}'", ran.display())],
        );
        git(
            &project,
            &["config", &format!("hook.mark-{event}.event"), event],
        );
    }
    let _ = fs::remove_file(&ran);
    let (id, _, said) = work_in(&e, "b", &project, &["--worktree"]);
    assert!(
        project
            .join(".worktrees")
            .join(id)
            .join("sub/a.txt")
            .is_file(),
        "{said}"
    );
    assert!(!ran.exists(), "the repository's hook or filter ran: {said}");
}

#[cfg(unix)]
#[test]
fn a_task_worktree_is_refused_where_git_could_be_led_to_run_or_write_elsewhere() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    let refused = |why: &str| {
        let (_, task, said) = work_in(&e, "b", &project, &["--worktree"]);
        assert_eq!(task["status"], "failed", "{task}");
        assert!(said.contains(why), "{said}");
        assert!(!said.contains("PWD="), "{said}");
    };
    // Config that only applies inside the new worktree can't be looked at beforehand.
    let key = "includeIf.onbranch:seat/**.path";
    git(&project, &["config", key, "extra"]);
    refused("includeIf");
    git(&project, &["config", "--unset", key]);
    // The repository says its files are somewhere else.
    let away = e.home.join("elsewhere");
    git(
        &project,
        &["config", "core.worktree", away.to_str().unwrap()],
    );
    refused("outside");
    assert!(!away.join(".worktrees").exists());
    git(
        &project,
        &[
            "config",
            "--file",
            ".git/config",
            "--unset",
            "core.worktree",
        ],
    );
    // A missing object is not fetched through whatever the repository names as its remote.
    let blob = git(&project, &["rev-parse", "HEAD:sub/a.txt"]);
    let (two, rest) = blob.trim().split_at(2);
    fs::remove_file(project.join(".git/objects").join(two).join(rest)).unwrap();
    let fetched = e.home.join("fetched");
    for (k, v) in [
        ("core.repositoryformatversion", "1".to_string()),
        ("extensions.partialClone", "origin".to_string()),
        ("remote.origin.promisor", "true".to_string()),
        (
            "remote.origin.url",
            format!("ext::touch {}", fetched.display()),
        ),
        ("protocol.ext.allow", "always".to_string()),
    ] {
        git(&project, &["config", k, &v]);
    }
    refused("git couldn't add the worktree");
    assert!(!fetched.exists(), "the repository's remote command ran");
}

#[cfg(unix)]
#[test]
fn a_filter_whose_name_cannot_be_switched_off_for_certain_stops_the_worktree() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    fs::write(project.join(".gitattributes"), b"*.txt filter=\xff\n").unwrap();
    git(&project, &["add", ".gitattributes"]);
    git(&project, &["commit", "-qm", "attributes"]);
    let ran = e.home.join("ran");
    let mut config = fs::read(project.join(".git/config")).unwrap();
    config.extend_from_slice(b"[filter \"\xff\"]\n\tsmudge = \"touch '");
    config.extend_from_slice(ran.to_str().unwrap().as_bytes());
    config.extend_from_slice(b"'; cat\"\n");
    fs::write(project.join(".git/config"), config).unwrap();
    let (_, task, said) = work_in(&e, "b", &project, &["--worktree"]);
    assert!(!ran.exists(), "the repository's filter ran: {said}");
    assert_eq!(task["status"], "failed", "{task}");
    assert!(said.contains("not UTF-8"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_repository_made_of_another_seats_objects_gets_no_worktree() {
    let e = setup();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("{cfg}\n{TEAM}")).unwrap();
    let theirs = e.home.join("proj-b");
    repo_at(&theirs);
    let mine = e.home.join("proj-a/x");
    fs::create_dir_all(mine.join(".git")).unwrap();
    fs::copy(theirs.join(".git/HEAD"), mine.join(".git/HEAD")).unwrap();
    let link = |to: &str, at: &str| {
        std::os::unix::fs::symlink(theirs.join(".git").join(to), mine.join(".git").join(at))
            .unwrap();
    };
    link("objects", "objects");
    link("refs", "refs");
    let refused = |dir: &Path| {
        let (_, task, said) = work_in(&e, "a", dir, &["--worktree"]);
        assert_eq!(task["status"], "failed", "{task}");
        assert!(said.contains("belongs to seat 'b'"), "{said}");
        assert!(!dir.join(".worktrees").exists(), "{said}");
        assert_eq!(git(&theirs, &["branch", "--list", "seat/*"]), "");
    };
    refused(&mine);

    // Nor by borrowing the objects, however many steps away.
    let own = e.home.join("proj-a/y");
    repo_at(&own);
    let step = e.home.join("proj-a/step");
    fs::create_dir_all(step.join("info")).unwrap();
    fs::write(
        step.join("info/alternates"),
        format!("{}\n", theirs.join(".git/objects").display()),
    )
    .unwrap();
    fs::write(own.join(".git/objects/info/alternates"), "../../../step\n").unwrap();
    refused(&own);
}

#[cfg(unix)]
#[test]
fn a_git_file_pointing_at_another_seats_repository_gets_no_worktree() {
    let e = setup();
    let cfg = fs::read_to_string(&e.config).unwrap();
    fs::write(&e.config, format!("{cfg}\n{TEAM}")).unwrap();
    // proj-b is seat b's; seat a's folder only says its repository is there.
    let theirs = e.home.join("proj-b");
    repo_at(&theirs);
    let mine = e.home.join("proj-a/x");
    fs::create_dir_all(&mine).unwrap();
    fs::write(
        mine.join(".git"),
        format!("gitdir: {}\n", theirs.join(".git").display()),
    )
    .unwrap();
    let exclude = fs::read(theirs.join(".git/info/exclude")).unwrap();
    let (_, task, said) = work_in(&e, "a", &mine, &["--worktree"]);
    assert_eq!(task["status"], "failed", "{task}");
    assert!(said.contains("belongs to seat 'b'"), "{said}");
    assert!(!mine.join(".worktrees").exists(), "{said}");
    assert_eq!(fs::read(theirs.join(".git/info/exclude")).unwrap(), exclude);
    assert_eq!(git(&theirs, &["branch", "--list", "seat/*"]), "");
}

#[cfg(unix)]
#[test]
fn a_task_worktree_keeps_what_was_there() {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    // An exclude file that isn't UTF-8 keeps its lines.
    let exclude = project.join(".git/info/exclude");
    fs::write(&exclude, b"caf\xe9\nsecret.env\n").unwrap();
    // A committed link must not take the session out of the worktree.
    std::os::unix::fs::symlink(e.home.join("elsewhere"), project.join("way")).unwrap();
    git(&project, &["add", "way"]);
    git(&project, &["commit", "-qm", "link"]);
    fs::remove_file(project.join("way")).unwrap();
    fs::create_dir(project.join("way")).unwrap();
    let (id, _, said) = work_in(&e, "b", &project.join("way"), &["--worktree"]);
    let tree = project.join(".worktrees").join(id);
    assert!(
        said.contains(&format!("PWD={}\n", tree.display())),
        "{said}"
    );
    assert_eq!(
        fs::read(&exclude).unwrap(),
        b"caf\xe9\nsecret.env\n/.worktrees/\n"
    );

    // A task whose branch is there already, with its deleted worktree still registered, goes on from the branch.
    let o = e
        .seat("", &["team", "assign", "b", "again", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    let branch = format!("seat/{id}");
    let tree = project.join(".worktrees").join(&id);
    let path = tree.to_str().unwrap();
    git(&project, &["worktree", "add", "-q", "-b", &branch, path]);
    fs::write(tree.join("b.txt"), "two\n").unwrap();
    git(&tree, &["add", "b.txt"]);
    git(&tree, &["commit", "-qm", "earlier"]);
    fs::remove_dir_all(&tree).unwrap();
    let said = run_worker(&e, &["team", "work", "b", "--once", "--worktree"]);
    assert!(said.contains("already there"), "{said}");
    assert!(said.contains("1 new commit"), "{said}");
    assert!(tree.join("b.txt").is_file(), "{said}");
}

const SID: &str = concat!("aaaa1111", "-0000-4000-8000-", "000000000001");
const TWO: &str = concat!("bbbb2222", "-0000-4000-8000-", "000000000002");
const BLANK: &str = concat!("cccc3333", "-0000-4000-8000-", "000000000003");
const NINE: &str = concat!("aaaa1111", "-0000-4000-8000-", "000000000009");

/// Seats a and b of `setup_with("")`, and c in the same org as a; ~/start is shared, a transcript of a's works there.
fn session_env() -> Env {
    let e = setup_with("");
    let mut config = read(&e.config);
    config.push_str("\n[[seat]]\nname = \"c\"\nconfig_dir = \"~/.seat-c\"\n");
    fs::write(&e.config, config).unwrap();
    let c = e.home.join(".seat-c");
    fs::create_dir_all(&c).unwrap();
    fs::copy(e.home.join(".seat-a/.claude.json"), c.join(".claude.json")).unwrap();
    transcript(&e, "a", SID, &["start"]);
    e
}

/// A session of `seat`'s that worked in `dirs` (below home), with a subagent sidecar.
fn transcript(e: &Env, seat: &str, id: &str, dirs: &[&str]) {
    let project = e.home.join(format!(".seat-{seat}/projects/-the-project"));
    fs::create_dir_all(project.join(id).join("subagents")).unwrap();
    let lines: String = dirs
        .iter()
        .map(|d| serde_json::json!({"type": "user", "cwd": e.home.join(d)}).to_string() + "\n")
        .collect();
    fs::write(project.join(format!("{id}.jsonl")), lines).unwrap();
    fs::write(project.join(id).join("subagents/agent-1.jsonl"), "{}\n").unwrap();
}

fn moved(e: &Env, seat: &str, id: &str) -> std::path::PathBuf {
    e.home
        .join(format!(".seat-{seat}/projects/-the-project/{id}.jsonl"))
}

#[test]
fn a_moved_session_is_recorded_without_the_operation_log_being_on() {
    let e = session_env();
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    let t = ok(&e.seat("", &["log", "--operations"]).output().unwrap());
    // The log keeps no ids, as for everything else in it.
    assert!(
        t.contains("seat=c") && t.contains("copied session <uuid> from seat 'a' to 'c'"),
        "{t}"
    );
    assert!(!t.contains(SID), "{t}");
}

#[test]
fn the_sessions_of_the_seats_are_listed_without_what_was_said_in_them() {
    let e = session_env();
    transcript(&e, "b", TWO, &["proj-b", "start"]);
    let said = moved(&e, "b", TWO);
    let mut text_of_b = read(&said);
    text_of_b
        .push_str("{\"type\":\"user\",\"message\":{\"content\":\"the plan is lighthouse\"}}\n");
    fs::write(&said, text_of_b).unwrap();
    // Not a session: what else Claude Code keeps there.
    fs::write(said.with_file_name("notes.jsonl"), "{}\n").unwrap();
    fs::File::options()
        .write(true)
        .open(moved(&e, "a", SID))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();

    let t = ok(&e.seat("", &["sessions"]).output().unwrap());
    let rows: Vec<&str> = t.lines().filter(|l| l.contains("-0000-4000-")).collect();
    assert_eq!(rows.len(), 2, "{t}");
    // The latest first, each with its seat and the folder it started in.
    assert!(
        rows[0].starts_with(TWO) && rows[0].contains("proj-b"),
        "{t}"
    );
    assert!(rows[1].starts_with(SID) && rows[1].contains("start"), "{t}");
    assert!(!t.contains("lighthouse") && !t.contains("notes"), "{t}");

    let o = e.seat("", &["sessions", "a", "--json"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema"], 1, "{v}");
    let all = v["sessions"].as_array().unwrap();
    assert_eq!(all.len(), 1, "{v}");
    assert_eq!(all[0]["id"], SID, "{v}");
    assert_eq!(all[0]["seat"], "a", "{v}");
    assert_eq!(all[0]["changed_at"], 1_000_000, "{v}");
    assert!(all[0]["folder"].as_str().unwrap().ends_with("start"), "{v}");

    let t = ok(&e.seat("", &["sessions", "c"]).output().unwrap());
    assert!(t.contains("no sessions"), "{t}");
}

#[test]
fn sessions_are_listed_only_to_a_person_and_only_for_claude_seats() {
    let e = session_env();
    let o = e
        .seat("", &["sessions"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(!refusal(&o).contains(SID), "{}", text(&o));
    let o = e.seat("", &["sessions", "nobody"]).output().unwrap();
    assert_eq!(o.status.code(), Some(4), "{}", text(&o));
    let mut config = read(&e.config);
    config.push_str("\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-x\"\n");
    fs::write(&e.config, config).unwrap();
    let o = e.seat("", &["sessions", "x"]).output().unwrap();
    assert!(
        !o.status.success() && text(&o).contains("not a Claude Code seat"),
        "{}",
        text(&o)
    );
}

#[cfg(unix)]
#[test]
fn a_session_reached_through_a_link_is_not_listed() {
    let e = session_env();
    let b = e.home.join(".seat-b");
    fs::create_dir_all(&b).unwrap();
    std::os::unix::fs::symlink(e.home.join(".seat-a/projects"), b.join("projects")).unwrap();
    std::os::unix::fs::symlink(
        moved(&e, "a", SID),
        moved(&e, "a", SID).with_file_name(format!("{TWO}.jsonl")),
    )
    .unwrap();
    let t = ok(&e.seat("", &["sessions"]).output().unwrap());
    assert!(t.lines().any(|l| l.starts_with(SID)), "{t}");
    assert!(!t.lines().any(|l| l.starts_with(TWO)), "{t}");
    // Said, not just left out.
    assert!(t.contains("is a link") && t.contains(".seat-b"), "{t}");
}

#[test]
fn a_session_is_moved_only_between_claude_code_seats() {
    let e = session_env();
    let mut config = read(&e.config);
    config.push_str("\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-x\"\n");
    fs::write(&e.config, config).unwrap();
    for seats in [&["--to", "x"][..], &["--from", "x", "--to", "c"]] {
        let mut args = vec!["session", "move", SID, "--force"];
        args.extend_from_slice(seats);
        let o = e.seat("", &args).output().unwrap();
        let t = text(&o);
        assert!(!o.status.success(), "{t}");
        assert!(t.contains("seat 'x' is not a Claude Code seat"), "{t}");
    }
    assert!(!e.home.join(".seat-x/projects").exists());
    assert!(!moved(&e, "c", SID).exists());
}

#[test]
fn a_moved_session_is_resumed_in_its_folder_without_the_account_prompt() {
    let e = session_env();
    let t = ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    assert!(t.contains(&format!("seat session resume {SID}")), "{t}");
    // From any folder, by a unique start of its id: it starts on the seat that got it, where it worked.
    let t = ok(&e
        .seat("elsewhere", &["session", "resume", "aaaa1111"])
        .output()
        .unwrap());
    assert!(t.contains("SEAT=c\n") || t.contains("SEAT=c\r"), "{t}");
    assert!(t.contains(&format!("--resume {SID}")), "{t}");
    assert!(
        t.contains(&format!("PWD={}", e.home.join("start").display())),
        "{t}"
    );
    // seatwise moved it there, so Claude Code's question whether to go on with another account's session is skipped.
    assert!(t.contains("ACCOUNTDIALOG=1"), "{t}");
    // Arguments after `--` go to the agent.
    let t = ok(&e
        .seat("", &["session", "resume", SID, "--", "--model", "opus"])
        .output()
        .unwrap());
    assert!(t.contains(&format!("--resume {SID} --model opus")), "{t}");
    // A plain start keeps Claude Code's question.
    let t = ok(&e
        .seat("start", &["run", "c", "--", "--resume", SID])
        .output()
        .unwrap());
    assert!(
        t.contains("ACCOUNTDIALOG=\n") || t.contains("ACCOUNTDIALOG=\r"),
        "{t}"
    );
}

#[test]
fn only_a_session_seatwise_moved_is_resumed_that_way() {
    let e = session_env();
    // a's own session never changed seats.
    let o = e
        .seat("start", &["session", "resume", SID])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(t.contains("not moved by seatwise"), "{t}");
    assert!(t.contains(&format!("seat run a -- --resume {SID}")), "{t}");
    // Moved, then its copy deleted (Claude Code's cleanupPeriodDays): said, not started.
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    fs::remove_file(moved(&e, "c", SID)).unwrap();
    let o = e
        .seat("start", &["session", "resume", SID])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(!o.status.success() && !t.contains("ARGS="), "{t}");
    assert!(t.contains("no longer has it"), "{t}");
    // Only by a person.
    let o = e
        .seat("start", &["session", "resume", SID])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert!(!refusal(&o).contains("ARGS="), "{}", text(&o));
}

#[test]
fn a_damaged_record_of_moved_sessions_is_named_and_kept() {
    let e = session_env();
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    let record = e.home.join("data/sessions/moved.json");
    assert!(record.is_file());
    fs::write(&record, "{ not json").unwrap();
    let o = e
        .seat("start", &["session", "resume", SID])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(!o.status.success() && !t.contains("ARGS="), "{t}");
    assert!(t.contains("moved.json"), "{t}");
    // Nor is a move written over it.
    transcript(&e, "a", TWO, &["start"]);
    let o = e
        .seat("", &["session", "move", TWO, "--to", "c"])
        .output()
        .unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(!moved(&e, "c", TWO).exists(), "{}", text(&o));
    assert_eq!(read(&record), "{ not json");
}

fn refusal(o: &Output) -> String {
    let t = text(o);
    assert_eq!(o.status.code(), Some(3), "{t}");
    t
}

#[test]
fn a_session_is_copied_to_a_seat_of_the_same_org_without_any_credential() {
    let e = session_env();
    let t = ok(&e
        .seat("", &["session", "move", "aaaa1111", "--to", "c"])
        .output()
        .unwrap());
    assert!(t.contains(&format!("seat session resume {SID}")), "{t}");
    let source = moved(&e, "a", SID);
    assert_eq!(read(&moved(&e, "c", SID)), read(&source), "{t}");
    assert!(source.exists(), "the original stays");
    let c = e.home.join(".seat-c");
    assert!(
        c.join(format!(
            "projects/-the-project/{SID}/subagents/agent-1.jsonl"
        ))
        .exists()
    );
    assert!(!c.join(".credentials.json").exists());
    // What is there already is never written over.
    fs::write(moved(&e, "c", SID), "newer\n").unwrap();
    let o = e
        .seat(
            "",
            &[
                "session", "move", SID, "--from", "a", "--to", "c", "--force",
            ],
        )
        .output()
        .unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert_eq!(read(&moved(&e, "c", SID)), "newer\n");
}

#[test]
fn a_session_stays_out_of_another_org_unless_a_person_forces_it() {
    let e = session_env();
    let args = ["session", "move", SID, "--to", "b"];
    let t = refusal(&e.seat("", &args).output().unwrap());
    assert!(t.contains("org") && t.contains("--force"), "{t}");
    assert!(!moved(&e, "b", SID).exists());
    // A seat whose org nothing records can't be shown to be in the same one.
    fs::remove_file(e.home.join(".seat-c/.claude.json")).unwrap();
    refusal(
        &e.seat("", &["session", "move", SID, "--to", "c"])
            .output()
            .unwrap(),
    );
    // No session gets to do this, forced or not.
    for var in ["CLAUDECODE", "SEATWISE_SEAT"] {
        let o = e
            .seat("", &["session", "move", SID, "--to", "b", "--force"])
            .env(var, "b")
            .output()
            .unwrap();
        assert!(!o.status.success(), "{}", text(&o));
        assert!(!moved(&e, "b", SID).exists());
    }
    let t = ok(&e
        .seat("", &["session", "move", SID, "--to", "b", "--force"])
        .output()
        .unwrap());
    assert!(t.contains("warning"), "{t}");
    assert!(moved(&e, "b", SID).exists());
}

#[test]
fn a_session_stays_out_of_a_seat_that_may_not_work_where_it_did() {
    let e = session_env();
    // It started in the shared folder and went on into a folder of a's.
    let id = TWO;
    transcript(&e, "a", id, &["start", "proj-a"]);
    let t = refusal(
        &e.seat("", &["session", "move", id, "--to", "c"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("proj-a"), "{t}");
    assert!(!moved(&e, "c", id).exists());
    // Nor one that doesn't say where it was.
    let blank = BLANK;
    transcript(&e, "a", blank, &[]);
    refusal(
        &e.seat("", &["session", "move", blank, "--to", "c"])
            .output()
            .unwrap(),
    );
}

#[test]
fn only_one_known_session_is_moved() {
    let e = session_env();
    let run = |id: &str, to: &str| {
        e.seat("", &["session", "move", id, "--to", to])
            .output()
            .unwrap()
    };
    assert_eq!(run("99999999", "c").status.code(), Some(4));
    // Neither a path nor a pattern.
    assert_eq!(run("../x", "c").status.code(), Some(1));
    assert_eq!(run(SID, "a").status.code(), Some(4), "no other seat has it");
    transcript(&e, "a", NINE, &["start"]);
    let o = run("aaaa1111", "c");
    assert!(text(&o).contains("more than one"), "{}", text(&o));
}

#[cfg(unix)]
#[test]
fn a_session_with_a_link_in_it_is_not_copied() {
    let e = session_env();
    let login = e.home.join(".seat-a/.credentials.json");
    let inside = e.home.join(format!(
        ".seat-a/projects/-the-project/{SID}/subagents/x.jsonl"
    ));
    std::os::unix::fs::symlink(&login, &inside).unwrap();
    let args = ["session", "move", SID, "--to", "c", "--force"];
    refusal(&e.seat("", &args).output().unwrap());
    assert!(!moved(&e, "c", SID).exists());
    fs::remove_file(&inside).unwrap();
    // Nor is anything written through a link the target seat has in the way.
    let elsewhere = e.home.join("elsewhere");
    fs::create_dir_all(e.home.join(".seat-c/projects")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, e.home.join(".seat-c/projects/-the-project")).unwrap();
    refusal(&e.seat("", &args).output().unwrap());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn every_line_of_a_transcript_counts_toward_where_it_worked() {
    let e = session_env();
    let args = ["session", "move", SID, "--to", "c"];
    let source = moved(&e, "a", SID);
    let before = read(&source);
    let secret = serde_json::json!(e.home.join("proj-a")).to_string();
    // Half a character pair or very deep input must not hide the folder on the same line.
    let half = format!("\"{}ud800\"", '\\');
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    for odd in [half, deep] {
        let line = format!("{{\"cwd\":{secret},\"x\":{odd}}}\n");
        fs::write(&source, format!("{before}{line}")).unwrap();
        let t = refusal(&e.seat("", &args).output().unwrap());
        assert!(t.contains("proj-a"), "{t}");
    }
    // A line that can't be read at all leaves it uncertain.
    fs::write(&source, format!("{before}{{\"cwd\":\n")).unwrap();
    let t = refusal(&e.seat("", &args).output().unwrap());
    assert!(t.contains("can't be read"), "{t}");
    // So does a folder that can't be checked.
    fs::write(&source, format!("{before}{{\"cwd\":\"somewhere\"}}\n")).unwrap();
    refusal(&e.seat("", &args).output().unwrap());
    // A subagent's folders count too.
    fs::write(&source, &before).unwrap();
    let agent = source.with_extension("").join("subagents/agent-1.jsonl");
    fs::write(agent, format!("{{\"cwd\":{secret}}}\n")).unwrap();
    let t = refusal(&e.seat("", &args).output().unwrap());
    assert!(t.contains("proj-a"), "{t}");
    assert!(!moved(&e, "c", SID).exists());
}

#[test]
fn only_a_session_id_names_something_to_copy() {
    let e = session_env();
    transcript(&e, "a", "memory", &["start"]);
    let o = e
        .seat("", &["session", "move", "memory", "--to", "c"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(4), "{}", text(&o));
    assert!(!moved(&e, "c", "memory").exists());
    // One id in two project folders: the message says where.
    let other = e.home.join(".seat-a/projects/-another-project");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join(format!("{SID}.jsonl")), "{}\n").unwrap();
    let o = e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(
        t.contains("-another-project") && t.contains("-the-project"),
        "{t}"
    );
}

#[test]
fn a_move_says_where_to_resume_and_is_logged_when_asked() {
    let e = session_env();
    let config = format!("log_operations = true\n{}", read(&e.config));
    fs::write(&e.config, config).unwrap();
    // It started in the shared folder and went on into another.
    fs::create_dir_all(e.home.join("start/deeper")).unwrap();
    transcript(&e, "a", TWO, &["start", "start/deeper"]);
    let t = ok(&e
        .seat("", &["session", "move", TWO, "--to", "c"])
        .output()
        .unwrap());
    // The folder it started in, not the one it went on into.
    assert!(t.contains("start): seat session resume"), "{t}");
    let log = ok(&e.seat("", &["log", "--operations"]).output().unwrap());
    // The log keeps no ids.
    assert!(
        log.contains("seat=c") && log.contains("copied session") && !log.contains(TWO),
        "{log}"
    );
}

#[test]
fn a_strict_seat_takes_only_sessions_of_folders_it_may_start_in() {
    let e = session_env();
    let config =
        read(&e.config).replace("name = \"c\"\n", "name = \"c\"\nenforcement = \"strict\"\n");
    fs::write(&e.config, config).unwrap();
    // `any` folders are open to it, an unassigned one is not.
    transcript(&e, "a", TWO, &["loose"]);
    let t = refusal(
        &e.seat("", &["session", "move", TWO, "--to", "c"])
            .output()
            .unwrap(),
    );
    assert!(t.contains("loose"), "{t}");
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
}

#[cfg(unix)]
#[test]
fn a_file_linked_from_elsewhere_is_not_copied() {
    let e = session_env();
    let login = e.home.join(".seat-a/.credentials.json");
    fs::write(&login, "{}").unwrap();
    let beside = moved(&e, "a", SID).with_extension("");
    fs::hard_link(&login, beside.join("x.json")).unwrap();
    refusal(
        &e.seat("", &["session", "move", SID, "--to", "c", "--force"])
            .output()
            .unwrap(),
    );
    assert!(!moved(&e, "c", SID).exists());
    let left = fs::read_dir(e.home.join(".seat-c/projects/-the-project"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(left, 0, "nothing half-copied stays");
}

/// A claude that runs `body` in the task's folder, then finishes the task (`done` unless the body ends first).
#[cfg(unix)]
fn task_claude(e: &Env, body: &str) -> PathBuf {
    let script = e.home.join("task-claude");
    executable(
        &script,
        format!(
            r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    "Team task "*)
      id=$(printf '%s\n' "$a" | sed -n '1s/^Team task \([^ ]*\) from.*/\1/p')
      printf '%s\n' "$a"
      finish() {{ '{seat}' team "$1" "$id" "$2"; }}
      g() {{ git -c user.name=s -c user.email=s -c commit.gpgsign=false "$@"; }}
      {body}
      finish done "worked"
      exit 0 ;;
  esac
done
exec '{fake}' "$@"
"#,
            seat = env!("CARGO_BIN_EXE_seat"),
            fake = e.fake_claude.display(),
        ),
    );
    script
}

/// `team work b --worktree --commit` on a repository `prepare` has set up, with a session doing `body`.
#[cfg(unix)]
fn commit_run(
    prepare: impl FnOnce(&Path),
    body: &str,
) -> (Env, PathBuf, String, serde_json::Value, String) {
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    git(&project, &["config", "user.name", "Person"]);
    git(&project, &["config", "user.email", "person"]);
    prepare(&project);
    let claude = task_claude(&e, body);
    let o = e
        .seat("", &["team", "assign", "b", "write it", "--project"])
        .arg(&project)
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    let o = e
        .seat(
            "",
            &["team", "work", "b", "--once", "--worktree", "--commit"],
        )
        .env("SEATWISE_CLAUDE", &claude)
        .env("GIT_CONFIG_GLOBAL", e.home.join("no-gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let task = task_json(&e, &id);
    (e, project, id, task, text(&o))
}

#[cfg(unix)]
fn commits_on(project: &Path, id: &str) -> String {
    git(
        project,
        &["rev-list", "--count", &format!("HEAD..seat/{id}")],
    )
    .trim()
    .to_string()
}

#[cfg(unix)]
#[test]
fn team_work_commit_commits_what_a_finished_task_left() {
    let hooks = |project: &Path| {
        for name in [
            "pre-commit",
            "commit-msg",
            "reference-transaction",
            "post-index-change",
        ] {
            let hook = project.join(".git/hooks").join(name);
            fs::create_dir_all(hook.parent().unwrap()).unwrap();
            executable(
                &hook,
                format!(
                    "#!/bin/sh\ntouch '{}'\n",
                    project.join("../hook-ran").display()
                ),
            );
        }
        fs::write(project.join("gone.txt"), "x\n").unwrap();
        git(
            project,
            &["-c", "core.hooksPath=/dev/null", "add", "gone.txt"],
        );
        git(
            project,
            &["-c", "core.hooksPath=/dev/null", "commit", "-qm", "second"],
        );
    };
    // A setting that says the files are elsewhere changes nothing about what is committed.
    let (e, project, id, task, said) = commit_run(
        hooks,
        "echo two > sub/a.txt; echo new > 'new file.txt'; rm gone.txt; mkdir ../elsewhere; echo no > ../elsewhere/other.txt; git config core.worktree \"$PWD/../elsewhere\"",
    );
    git(&project, &["config", "--unset", "core.worktree"]);
    assert_eq!(task["status"], "done", "{task} {said}");
    assert!(said.contains("Don't commit"), "{said}");
    let result = task["result"].as_str().unwrap();
    assert!(
        result.contains("seatwise committed 3 files"),
        "{result} {said}"
    );
    assert!(result.contains("new file.txt (new)"), "{result}");
    assert!(result.contains("gone.txt (deleted)"), "{result}");
    assert!(result.contains("sub/a.txt"), "{result}");
    assert!(result.contains("1 new commit"), "{result}");
    assert!(!result.contains("uncommitted"), "{result}");
    assert!(!e.home.join("hook-ran").exists(), "a hook ran");
    let branch = format!("seat/{id}");
    assert_eq!(commits_on(&project, &id), "1");
    let log = git(
        &project,
        &["log", "-1", "--format=%an|%ae|%cn|%s|%G?", &branch],
    );
    assert_eq!(log.trim(), "Person|person|Person|write it|N");
    let files = git(&project, &["show", "--name-only", "--format=", &branch]);
    assert!(!files.contains("other.txt"), "{files}");
    let tree = project.join(".worktrees").join(&id);
    assert_eq!(git(&tree, &["status", "--porcelain"]).trim(), "");
    // Nothing merged.
    assert_eq!(git(&project, &["status", "--porcelain"]).trim(), "");
    assert_eq!(git(&project, &["rev-list", "--count", "HEAD"]).trim(), "2");
}

#[test]
fn team_work_commit_needs_a_worktree() {
    let e = team_env();
    let o = e
        .seat("", &["team", "work", "b", "--once", "--commit"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("--worktree"), "{}", text(&o));
}

#[cfg(unix)]
#[test]
fn team_work_commit_leaves_the_work_alone_when_in_doubt() {
    let nothing = |_: &Path| {};
    let lfs = |project: &Path| {
        fs::write(project.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
        git(project, &["add", ".gitattributes"]);
        git(project, &["commit", "-qm", "attributes"]);
    };
    let anonymous = |project: &Path| {
        git(project, &["config", "--unset", "user.email"]);
    };
    let work = "echo two > sub/a.txt;";
    type Prepare<'a> = &'a dyn Fn(&Path);
    let cases: [(Prepare, String, &str); 14] = [
        (
            &nothing,
            format!("{work} finish fail no; exit 0"),
            "did not end done",
        ),
        (&nothing, format!("{work} exit 0"), "did not end done"),
        (&nothing, format!("{work} finish done ok; exit 7"), "exit 7"),
        (
            &nothing,
            format!("{work} finish done ok; kill -KILL $$"),
            "the session was stopped",
        ),
        (
            &nothing,
            format!("{work} echo 'gitdir: /nowhere' > .git"),
            "no longer the task's worktree",
        ),
        (
            &nothing,
            format!("{work} g checkout -q -b other"),
            "another branch",
        ),
        (
            &nothing,
            format!("{work} git rev-parse HEAD > \"$(git rev-parse --git-dir)/MERGE_HEAD\""),
            "under way",
        ),
        (
            &nothing,
            format!("{work} mkdir \"$(git rev-parse --git-dir)/rebase-merge\""),
            "under way",
        ),
        (&lfs, format!("{work} echo big > x.bin"), "filter"),
        (
            &nothing,
            format!("{work} git init -q inner; g -C inner commit -q --allow-empty -m i"),
            "nested repository",
        ),
        (&anonymous, work.to_string(), "identity"),
        (
            &nothing,
            format!("{work} touch \"$(git rev-parse --git-dir)/index.lock\""),
            "locked",
        ),
        (
            &nothing,
            format!("{work} git symbolic-ref \"$(git symbolic-ref HEAD)\" refs/heads/held"),
            "pointer",
        ),
        (
            &nothing,
            format!("{work} git update-ref HEAD \"$(g commit-tree 'HEAD^{{tree}}' -m other)\""),
            "rewritten",
        ),
    ];
    for (prepare, body, says) in cases {
        let prepare = |p: &Path| {
            prepare(p);
            git(p, &["branch", "held"]);
        };
        let (_e, project, id, task, said) = commit_run(prepare, &body);
        let result = task["result"].as_str().unwrap_or_default();
        assert!(result.contains("not committed: "), "{body}: {task} {said}");
        assert!(result.contains(says), "{body}: {result}");
        let main = git(&project, &["rev-list", "--count", "held"]);
        let head = git(&project, &["rev-list", "--count", "HEAD"]);
        assert_eq!(main, head, "{body}: another branch moved");
        if !matches!(says, "pointer" | "rewritten") {
            assert_eq!(commits_on(&project, &id), "0", "{body}: {said}");
        }
        let a = fs::read_to_string(project.join(".worktrees").join(&id).join("sub/a.txt"));
        assert_eq!(a.unwrap(), "two\n", "the work stays");
    }
}

#[cfg(unix)]
#[test]
fn team_work_commit_says_when_there_is_nothing_to_commit() {
    let (_e, project, id, task, said) = commit_run(|_| {}, "true");
    let result = task["result"].as_str().unwrap();
    assert!(result.contains("nothing to commit"), "{result} {said}");
    assert_eq!(commits_on(&project, &id), "0");
}

#[cfg(unix)]
#[test]
fn team_work_commit_writes_through_no_link_in_the_git_directory() {
    for log in [
        "$(git rev-parse --git-common-dir)/logs/refs/heads/$(git symbolic-ref --short HEAD)",
        "$(git rev-parse --git-dir)/logs/HEAD",
    ] {
        for ln in ["ln -sf", "ln -f"] {
            let body = format!(
                "echo two > sub/a.txt; echo keep > ../victim; {ln} \"$PWD/../victim\" \"{log}\""
            );
            let (_e, project, id, task, said) = commit_run(|_| {}, &body);
            let result = task["result"].as_str().unwrap();
            assert!(
                result.contains("not committed: ") && result.contains("link"),
                "{body}: {result} {said}"
            );
            assert_eq!(
                fs::read_to_string(project.join(".worktrees/victim")).unwrap(),
                "keep\n",
                "{body}"
            );
            assert_eq!(commits_on(&project, &id), "0");
        }
    }
}

#[cfg(unix)]
#[test]
fn team_work_commit_misses_no_edit_hidden_from_git() {
    for hide in [
        "git update-index --assume-unchanged sub/a.txt; echo two > sub/a.txt",
        "git update-index --skip-worktree sub/a.txt; echo two > sub/a.txt",
        "git update-index --skip-worktree sub/a.txt; rm sub/a.txt",
        "echo x > module/file",
    ] {
        let module = |project: &Path| {
            let head = git(project, &["rev-parse", "HEAD"]);
            let entry = format!("160000,{},module", head.trim());
            git(project, &["update-index", "--add", "--cacheinfo", &entry]);
            git(project, &["commit", "-qm", "module"]);
        };
        let (_e, project, id, task, said) =
            commit_run(module, &format!("echo new > new.txt; {hide}"));
        let result = task["result"].as_str().unwrap();
        assert!(
            result.contains("not committed: "),
            "{hide}: {result} {said}"
        );
        assert_eq!(commits_on(&project, &id), "0", "{hide}");
    }
}

#[cfg(unix)]
#[test]
fn team_work_commit_allows_deleting_a_filtered_file_and_an_empty_submodule() {
    let prepare = |project: &Path| {
        fs::write(project.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
        fs::write(project.join("x.bin"), "pointer\n").unwrap();
        git(project, &["add", ".gitattributes", "x.bin"]);
        let head = git(project, &["rev-parse", "HEAD"]);
        let entry = format!("160000,{},module", head.trim());
        git(project, &["update-index", "--add", "--cacheinfo", &entry]);
        git(project, &["commit", "-qm", "filtered"]);
    };
    let (_e, _project, _id, task, said) = commit_run(prepare, "rm x.bin");
    let result = task["result"].as_str().unwrap();
    assert!(
        result.contains("committed 1 file ") && result.contains("x.bin (deleted)"),
        "{result} {said}"
    );
}

/// What seatwise itself keeps that `seat sumup` reads, besides handoffs and the board.
fn remembered(e: &Env) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (seat, percent) in [("a", 95.0), ("b", 97.0)] {
        let dir = e.home.join("data/usage");
        fs::create_dir_all(&dir).unwrap();
        let window =
            serde_json::json!({"name": "five_hour", "utilization": percent, "resets_at": null});
        let kept = serde_json::json!({"at": now, "usage": {"windows": [window]}});
        fs::write(dir.join(format!("{seat}.json")), kept.to_string()).unwrap();
    }
    fs::create_dir_all(e.home.join("data/sentinel")).unwrap();
    fs::write(
        e.home.join("data/sentinel/report.txt"),
        "[effort] seat a: high\n    → lower it\n[effort] seat b: high\n    → lower it\n[files] ~/proj-a: big\n    → trim it\n",
    )
    .unwrap();
}

#[test]
fn sumup_says_where_things_stand() {
    let e = team_env();
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(t.contains("nothing waits"), "{t}");
    assert!(
        t.contains("not looked at") && t.contains("`seat doctor`"),
        "{t}"
    );

    for (to, title) in [("a", "plan the release"), ("b", "fix the build")] {
        ok(&e.seat("", &["team", "assign", to, title]).output().unwrap());
    }
    let (said, err) = e.tool(
        "a",
        "request",
        serde_json::json!({"kind": "role", "name": "dev", "why": "docker"}),
    );
    assert!(!err, "{said}");
    remembered(&e);
    e.seat("", &["doctor"]).output().unwrap();

    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    for want in [
        "2 waiting",
        "plan the release",
        "fix the build",
        "`seat team tasks`",
        "1 waits for you",
        "`seat team requests`",
        "error(s)",
        "3 suggestion(s)",
        "`seat sentinel`",
        "a is at 95% of its 5h limit",
        "b is at 97% of its 5h limit",
        "`seat usage b`",
    ] {
        assert!(t.contains(want), "{want}: {t}");
    }
    assert!(!t.contains("nothing waits"), "{t}");

    let j: serde_json::Value =
        serde_json::from_slice(&e.seat("", &["sumup", "--json"]).output().unwrap().stdout).unwrap();
    assert_eq!(j["schema"], 1);
    assert!(j["seat"].is_null(), "{j}");
    assert_eq!(j["tasks"]["waiting"].as_array().unwrap().len(), 2);
    assert_eq!(j["requests"][0]["seat"], "a");
    assert_eq!(j["sentinel"]["findings"], 3);
    assert!(j["doctor"]["errors"].as_u64().unwrap() > 0, "{j}");
    assert_eq!(j["usage"].as_array().unwrap().len(), 2);

    // A task someone took, and one that failed.
    let (claimed, err) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(!err, "{claimed}");
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(t.contains("1 waiting, 1 running"), "{t}");
    let id = j["tasks"]["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["to"] == "b")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&e
        .seat("", &["team", "fail", &id, "no network"])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap());
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(
        t.contains("1 failed") && t.contains("`seat team tasks --all`"),
        "{t}"
    );

    // The config changed since doctor looked: its counts no longer stand.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&e.config, read(&e.config)).unwrap();
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(t.contains("not looked at"), "{t}");
}

#[test]
fn sumup_in_a_session_shows_only_that_seats_matters() {
    let e = team_env();
    for (to, title) in [("a", "plan the release"), ("b", "fix the build")] {
        ok(&e.seat("", &["team", "assign", to, title]).output().unwrap());
    }
    let (said, err) = e.tool(
        "a",
        "request",
        serde_json::json!({"kind": "role", "name": "dev", "why": "docker"}),
    );
    assert!(!err, "{said}");
    remembered(&e);
    e.seat("", &["doctor"]).output().unwrap();

    let inside = |seat: &str, args: &[&str]| {
        let mut c = e.seat("", args);
        c.env("CLAUDECODE", "1").env("SEATWISE_SEAT", seat);
        c.output().unwrap()
    };
    let t = ok(&inside("b", &["sumup"]));
    assert!(
        t.contains("fix the build") && t.contains("b is at 97%"),
        "{t}"
    );
    for hidden in ["plan the release", "waits for you", "a is at", "docker"] {
        assert!(!t.contains(hidden), "{hidden}: {t}");
    }
    assert!(t.contains("1 suggestion(s)"), "{t}");
    let j: serde_json::Value =
        serde_json::from_slice(&inside("b", &["sumup", "--json"]).stdout).unwrap();
    assert_eq!(j["seat"], "b");
    assert!(j["requests"].as_array().unwrap().is_empty(), "{j}");
    assert!(
        j["sessions"]
            .as_array()
            .is_none_or(|s| s.iter().all(|s| s["seat"] == "b")),
        "{j}"
    );

    // A session that is no configured seat's learns nothing.
    let o = e
        .seat("", &["sumup"])
        .env("CLAUDECODE", "1")
        .env("SEATWISE_SEAT", "zz")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(!text(&o).contains("fix the build"), "{}", text(&o));
}

#[cfg(unix)]
#[test]
fn sumup_lists_handoffs_still_open_for_the_seat_that_asks() {
    let e = setup_with("");
    let (id, _) = handoff(&e, "port the parser", &[]);
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(
        t.contains("1 open") && t.contains(&id) && t.contains("`seat handoff list`"),
        "{t}"
    );
    let t = ok(&e
        .seat("", &["sumup"])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap());
    assert!(!t.contains(&id), "{t}");
    ok(&e
        .seat("proj-a", &["handoff", "close", &id])
        .output()
        .unwrap());
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(!t.contains(&id), "{t}");
}

const COMMENTS_TOP: &str = "[preset.tidy]\ncomments = \"callback\"\nlog_operations = true\n[[group]]\nname = \"chores\"\npaths = [\"~/proj-b\"]\npreset = \"tidy\"\n";

#[test]
fn a_comments_callback_preset_asks_for_comments_at_the_end_only() {
    let e = setup_with(COMMENTS_TOP);
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(
        t.contains("--append-system-prompt Write no new code comments")
            && t.contains("hook comments edit")
            && t.contains("Edit|Write|NotebookEdit")
            && t.contains("hook comments stop")
            // The operation log's hook is still there.
            && t.contains("hook log b"),
        "{t}"
    );
    // A prompt the caller appends stays, in one flag.
    let t = ok(&e
        .seat(
            "proj-b",
            &["run", "b", "--append-system-prompt", "Be brief."],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("--append-system-prompt Be brief.\n\nWrite no new code comments"),
        "{t}"
    );
    assert_eq!(t.matches("--append-system-prompt").count(), 1, "{t}");
    // So does a prompt file: the session gets one file with both.
    let brief = e.home.join("brief.md");
    fs::write(&brief, "Follow the plan.\n").unwrap();
    let t = ok(&e
        .seat(
            "proj-b",
            &["run", "b", "--append-system-prompt-file", &p(&brief)],
        )
        .output()
        .unwrap());
    assert_eq!(t.matches("--append-system-prompt").count(), 1, "{t}");
    let merged = t
        .split("--append-system-prompt-file ")
        .nth(1)
        .and_then(|rest| rest.lines().next())
        .unwrap()
        .trim();
    let merged = read(std::path::Path::new(merged));
    assert!(
        merged.starts_with("Follow the plan.") && merged.contains("Write no new code comments"),
        "{merged}"
    );
    assert_eq!(read(&brief), "Follow the plan.\n");
    // Probes start no session.
    let t = text(
        &e.seat("proj-b", &["run", "b", "--version"])
            .output()
            .unwrap(),
    );
    assert!(!t.contains("--append-system-prompt"), "{t}");
    // Unset: nothing changes.
    let e = setup_with(&COMMENTS_TOP.replace("comments = \"callback\"\n", ""));
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(
        !t.contains("--append-system-prompt") && !t.contains("hook comments"),
        "{t}"
    );
    // A value seatwise doesn't know is refused, not ignored.
    let e = setup_with(&COMMENTS_TOP.replace("\"callback\"", "\"later\""));
    let out = e.seat("proj-b", &["run", "b"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("callback"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_test_hardening_preset_asks_for_a_testing_pass_and_only_then() {
    let top = COMMENTS_TOP.replace("comments = \"callback\"", "test_hardening = true");
    let e = setup_with(&top);
    let t = ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(
        t.contains("--append-system-prompt Before you finish") && t.contains("failure"),
        "{t}"
    );
    // Advice only: no hook of its own.
    assert!(!t.contains("hook comments"), "{t}");

    // With the comments key and a prompt of the caller's own, all of it is in one flag.
    let e = setup_with(&COMMENTS_TOP.replace(
        "comments = \"callback\"",
        "comments = \"callback\"\ntest_hardening = true",
    ));
    let t = ok(&e
        .seat(
            "proj-b",
            &["run", "b", "--append-system-prompt", "Be brief."],
        )
        .output()
        .unwrap());
    assert!(
        t.contains("--append-system-prompt Be brief.\n\nWrite no new code comments")
            && t.contains("\n\nBefore you finish"),
        "{t}"
    );
    assert_eq!(t.matches("--append-system-prompt").count(), 1, "{t}");

    // Asking the agent about itself, and turned off: nothing is added.
    let t = ok(&e
        .seat("proj-b", &["run", "b", "--version"])
        .output()
        .unwrap());
    assert!(!t.contains("Before you finish"), "{t}");
    for off in [
        COMMENTS_TOP.replace("comments = \"callback\"", "test_hardening = false"),
        COMMENTS_TOP.replace("comments = \"callback\"\n", ""),
    ] {
        let t = ok(&setup_with(&off)
            .seat("proj-b", &["run", "b"])
            .output()
            .unwrap());
        assert!(!t.contains("--append-system-prompt"), "{t}");
    }
}

#[test]
fn the_comments_callback_calls_back_once_and_only_after_edits() {
    let e = setup();
    let hook = |event: &str, input: serde_json::Value| {
        let out = e.hook("comments", event, input);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let stop = |active: bool| {
        hook(
            "stop",
            serde_json::json!({ "session_id": "s-1", "stop_hook_active": active }),
        )
    };
    let edit = || hook("edit", serde_json::json!({ "session_id": "s-1" }));
    // Nothing edited: the session just ends.
    assert_eq!(stop(false), "");
    edit();
    // Another session's stop knows nothing of these edits.
    assert_eq!(
        hook(
            "stop",
            serde_json::json!({ "session_id": "s-2", "stop_hook_active": false })
        ),
        ""
    );
    let t = stop(false);
    let answer: serde_json::Value = serde_json::from_str(&t).unwrap();
    assert_eq!(answer["decision"], "block");
    assert!(
        answer["reason"].as_str().unwrap().contains("comments"),
        "{t}"
    );
    // Adding the comments is an edit too; it doesn't call the session back again.
    edit();
    assert_eq!(stop(true), "");
    assert_eq!(stop(false), "");
    // New edits, new callback.
    edit();
    assert!(stop(false).contains("block"));
    // That callback was interrupted: later edits are still called back, once.
    edit();
    assert!(stop(false).contains("block"));
    assert_eq!(stop(true), "");
    // Continuing because of someone else's Stop hook: wait for a plain stop.
    edit();
    assert_eq!(stop(true), "");
    assert!(stop(false).contains("block"));
    assert_eq!(stop(true), "");
    // Without `stop_hook_active`, nothing is blocked: a callback must never repeat.
    edit();
    assert_eq!(hook("stop", serde_json::json!({ "session_id": "s-1" })), "");
    // Anything unexpected lets the session end.
    assert_eq!(
        hook("stop", serde_json::json!({ "stop_hook_active": false })),
        ""
    );
    assert_eq!(
        hook("edit", serde_json::json!({ "session_id": "../../x" })),
        ""
    );
    assert_eq!(hook("stop", serde_json::json!("junk")), "");
    // State that can't be written: no callback rather than one that repeats.
    fs::remove_dir_all(e.home.join("data/comments")).unwrap();
    fs::write(e.home.join("data/comments"), "in the way").unwrap();
    edit();
    assert_eq!(stop(false), "");
}

/// A folder name that every shell trips over unless the path is quoted for it. Windows allows no `"` in names.
const AWKWARD: &str = if cfg!(windows) {
    "it's a $HOME `b` & (c)"
} else {
    "it's a \"q\" $HOME `b` & (c)"
};

impl Env {
    /// A copy of seat installed under such a folder: what it writes names that path.
    fn awkward_seat(&self) -> PathBuf {
        let dir = self.home.join(AWKWARD);
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(format!("seat{}", std::env::consts::EXE_SUFFIX));
        copy_seat(&exe);
        exe
    }

    /// `program` with the same temp environment seat gets, to run what seatwise wrote.
    fn shell(&self, program: &str, dir: &str) -> Command {
        let seat = self.seat(dir, &[]);
        let mut cmd = Command::new(program);
        // `~` in what seatwise printed means the temp home, and no shell may read the real one's startup files.
        cmd.current_dir(self.home.join(dir)).env("HOME", &self.home);
        for (k, v) in seat.get_envs() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        cmd
    }
}

/// Whether a shell is there to try; CI machines differ.
fn has(program: &str) -> bool {
    Command::new(program)
        .arg(if program == "pwsh" {
            "-Version"
        } else {
            "--version"
        })
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(unix)]
#[test]
fn guard_hooks_from_an_awkward_path_run_and_are_known_again() {
    let e = setup();
    let exe = e.awkward_seat();
    ok(&e
        .seat_at(&exe, "", &["install-hooks", "a"])
        .output()
        .unwrap());
    let settings = || -> serde_json::Value {
        serde_json::from_str(&read(&e.home.join(".seat-a/settings.json"))).unwrap()
    };
    let command = settings()["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_string();
    let mut sh = e.shell("sh", "proj-a");
    sh.args(["-c", &command]);
    let read_other = serde_json::json!({
        "cwd": e.home.join("proj-a"),
        "tool_name": "Read",
        "tool_input": { "file_path": e.home.join("proj-b/secret") },
    });
    let out = fed(sh, &read_other.to_string());
    assert_eq!(out.status.code(), Some(2), "{command}\n{}", text(&out));
    // Its own hooks are current to it, and installing again doesn't double them.
    let t = ok(&e.seat_at(&exe, "proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("put back"), "{t}");
    ok(&e
        .seat_at(&exe, "", &["install-hooks", "a"])
        .output()
        .unwrap());
    assert_eq!(
        settings()["hooks"]["PreToolUse"].as_array().unwrap().len(),
        1
    );
    // The plain binary takes them over: still one pair.
    ok(&e.seat("", &["install-hooks", "a"]).output().unwrap());
    assert_eq!(
        settings()["hooks"]["PreToolUse"].as_array().unwrap().len(),
        1
    );
}

/// Run every hook of the `--settings` a launch printed through `sh`; how many there were.
#[cfg(unix)]
fn run_session_hooks(e: &Env, dir: &str, launch: &str) -> usize {
    let args = launch
        .lines()
        .find_map(|l| l.strip_prefix("ARGS="))
        .unwrap();
    let json = &args[args.find("--settings ").unwrap() + "--settings ".len()..];
    let settings: serde_json::Value = serde_json::Deserializer::from_str(json)
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    let mut ran = 0;
    for (event, groups) in settings["hooks"].as_object().unwrap() {
        for group in groups.as_array().unwrap() {
            for hook in group["hooks"].as_array().unwrap() {
                let command = hook["command"].as_str().unwrap();
                let mut sh = e.shell("sh", dir);
                sh.args(["-c", command]);
                let out = fed(sh, r#"{"session_id":"s-1"}"#);
                assert!(out.status.success(), "{event}: {command}\n{}", text(&out));
                ran += 1;
            }
        }
    }
    ran
}

#[cfg(unix)]
#[test]
fn session_hooks_from_an_awkward_path_run() {
    let e = setup_with(COMMENTS_TOP);
    let exe = e.awkward_seat();
    let t = ok(&e.seat_at(&exe, "proj-b", &["run", "b"]).output().unwrap());
    assert!(run_session_hooks(&e, "proj-b", &t) >= 3, "{t}");

    // A handoff session reports back through hooks of its own.
    let e = setup();
    let exe = e.awkward_seat();
    ok(&e
        .seat_at(
            &exe,
            "proj-a",
            &[
                "handoff", "start", "--seat", "a", "--goal", "hooks", "--print",
            ],
        )
        .output()
        .unwrap());
    let id = fs::read_dir(e.home.join("data/handoff"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let t = ok(&e
        .seat_at(&exe, "proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    assert_eq!(run_session_hooks(&e, "proj-a", &t), 3, "{t}");
}

#[cfg(unix)]
#[test]
fn a_printed_command_quotes_an_awkward_folder() {
    let e = setup();
    let cfg = read(&e.config) + "\n[[seat]]\nname = \"odd\"\nconfig_dir = \"~/.seat it's $x\"\n";
    fs::write(&e.config, cfg).unwrap();
    let t = ok(&e
        .seat("", &["remove", "odd", "--dry-run"])
        .output()
        .unwrap());
    let (_, hint) = t.split_once("(its login, history and settings; `").unwrap();
    let hint = &hint[..hint.find("` takes it back").unwrap()];
    // The shell gives the folder back as one word.
    let words = hint.replace("seat add odd --config-dir", "printf %s");
    let mut sh = e.shell("sh", "");
    sh.args(["-c", &words]);
    assert_eq!(
        ok(&sh.output().unwrap()),
        p(&e.home.join(".seat it's $x")),
        "{hint}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn the_scheduler_unit_quotes_an_awkward_path() {
    let e = setup();
    let exe = e.awkward_seat();
    let t = ok(&e
        .seat_at(&exe, "", &["sentinel", "install", "--dry-run"])
        .output()
        .unwrap());
    // `"` is escaped, `$` doubled, so systemd reads the path as it is.
    assert!(
        t.contains(r#"it's a \"q\" $$HOME `b` & (c)/seat" sentinel"#),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn the_status_line_from_an_awkward_path_runs_and_comes_out_again() {
    let e = setup();
    let exe = e.awkward_seat();
    let settings_file = e.home.join(".seat-a/settings.json");
    fs::write(
        &settings_file,
        r#"{"statusLine":{"command":"echo 'mine'"}}"#,
    )
    .unwrap();
    ok(&e
        .seat_at(&exe, "", &["statusline", "install", "a"])
        .output()
        .unwrap());
    ok(&e
        .seat_at(&exe, "", &["statusline", "install", "a"])
        .output()
        .unwrap());
    let command = serde_json::from_str::<serde_json::Value>(&read(&settings_file)).unwrap()
        ["statusLine"]["command"]
        .as_str()
        .unwrap()
        .to_string();
    for shell in ["sh", "bash"] {
        let mut sh = e.shell(shell, "proj-a");
        sh.args(["-c", &command]);
        let t = ok(&fed(sh, STATUS_INPUT));
        assert!(t.contains("mine") && t.contains("5h 42%"), "{command}\n{t}");
    }
    ok(&e
        .seat_at(&exe, "", &["statusline", "uninstall", "a"])
        .output()
        .unwrap());
    assert!(read(&settings_file).contains("echo 'mine'"));
    assert!(!read(&settings_file).contains("statusline"));
}

#[cfg(unix)]
#[test]
fn a_connectors_headers_helper_from_an_awkward_path_runs() {
    let e = team_env();
    let exe = e.awkward_seat();
    let cfg = read(&e.config);
    fs::write(
        &e.config,
        format!(
            "{cfg}\n[vault.web]\nkind = \"connector\"\nurl = \"https://example.invalid/mcp\"\nheaders = {{ X = \"${{REGION}}\" }}\ngrant = [\"dev\"]\n"
        ),
    )
    .unwrap();
    ok(&e
        .seat_at(&exe, "", &["team", "sync", "b"])
        .output()
        .unwrap());
    let state: serde_json::Value =
        serde_json::from_str(&read(&e.home.join(".seat-b/.claude.json"))).unwrap();
    let command = state["mcpServers"]["web"]["headersHelper"]
        .as_str()
        .unwrap();
    let mut sh = e.shell("sh", "proj-b");
    sh.args(["-c", command]);
    let t = ok(&sh.output().unwrap());
    assert!(t.contains(r#""X":"us""#), "{command}\n{t}");
}

#[test]
fn shell_functions_from_an_awkward_path_run_in_each_shell() {
    let e = setup();
    let exe = e.awkward_seat();
    let mut tried = Vec::new();
    for (shell, program, file) in [
        ("bash", "bash", "init.sh"),
        ("zsh", "zsh", "init.zsh"),
        ("fish", "fish", "init.fish"),
        ("powershell", "pwsh", "init.ps1"),
    ] {
        // On Windows `bash` may be WSL, which can't run this binary; PowerShell is the shell there.
        if !has(program) || (cfg!(windows) && program != "pwsh") {
            continue;
        }
        let init = ok(&e
            .seat_at(&exe, "", &["shell-init", shell])
            .output()
            .unwrap());
        fs::write(e.home.join(file), init).unwrap();
        let mut cmd = e.shell(program, "proj-a");
        match program {
            "pwsh" => cmd.args([
                "-NoProfile",
                "-Command",
                "Get-Content -Raw ../init.ps1 | Invoke-Expression; claude-a 'two words'",
            ]),
            "fish" => cmd.args([
                "--no-config",
                "-c",
                "source ../init.fish; claude-a 'two words'",
            ]),
            "zsh" => cmd.args(["-f", "-c", "source ../init.zsh; claude-a 'two words'"]),
            _ => cmd.args(["--norc", "-c", ". ../init.sh; claude-a 'two words'"]),
        };
        let t = text(&cmd.output().unwrap());
        assert!(
            t.contains("SEAT=a") && t.contains("two words"),
            "{shell}: {t}"
        );
        tried.push(shell);
    }
    assert!(!tried.is_empty(), "no shell to try");
}

#[test]
fn the_terminal_line_and_the_shim_run_from_awkward_paths() {
    let e = setup();
    let exe = e.awkward_seat();
    let project = e.home.join("proj-a").join(AWKWARD);
    fs::create_dir_all(&project).unwrap();
    let t = ok(&e
        .seat_at(&exe, "", &["term", "--print"])
        .env("CLAUDE_CONFIG_DIR", e.home.join(".seat-a"))
        .env("CLAUDE_PROJECT_DIR", &project)
        .output()
        .unwrap());
    let line = t.lines().find(|l| l.starts_with("cd ")).unwrap();
    #[cfg(unix)]
    let mut shell = {
        let mut c = e.shell("sh", "elsewhere");
        c.args(["-c", line]);
        c
    };
    #[cfg(windows)]
    let mut shell = {
        use std::os::windows::process::CommandExt;
        let mut c = e.shell("cmd", "elsewhere");
        c.raw_arg("/s /c").raw_arg(format!("\"{line}\""));
        c
    };
    let t = text(&shell.output().unwrap());
    assert!(
        t.contains("SEAT=a") && t.contains(&p(&project)),
        "{line}\n{t}"
    );

    ok(&e.seat_at(&exe, "", &["shim", "install"]).output().unwrap());
    let shim = e.home.join("data/bin").join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    let t = text(&e.shell(shim.to_str().unwrap(), "proj-a").output().unwrap());
    assert!(t.contains("SEAT=a"), "{t}");
}

#[cfg(unix)]
#[test]
fn an_installed_skill_names_the_awkward_path_so_bash_runs_it() {
    let e = setup();
    let exe = e.awkward_seat();
    ok(&e
        .seat_at(&exe, "", &["skills", "install", "a"])
        .output()
        .unwrap());
    let skill = read(
        &e.home
            .join(".seat-a/seatwise-plugins/plugins/seatwise/skills/status/SKILL.md"),
    );
    let line = skill
        .lines()
        .find(|l| l.contains("Which seat owns"))
        .unwrap();
    let command = line.split_once(": `").unwrap().1;
    // The path may hold a backtick itself: the command ends where the line's last one is.
    let command = &command[..command.rfind('`').unwrap()];
    let mut sh = e.shell("bash", "proj-a");
    sh.args(["-c", command]);
    let t = ok(&sh.output().unwrap());
    assert!(t.contains("a"), "{command}\n{t}");
}

// ---- hardening: error paths and odd input ----

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// A reading as seatwise keeps it for the headroom hint, taken at `at`, with a 5-hour window at `percent` if any.
fn keep_reading(e: &Env, seat: &str, at: i64, percent: Option<f64>) {
    let dir = e.home.join("data/usage");
    fs::create_dir_all(&dir).unwrap();
    let windows: Vec<_> = percent
        .map(|p| serde_json::json!({"name": "five_hour", "utilization": p, "resets_at": null}))
        .into_iter()
        .collect();
    let kept = serde_json::json!({"at": at, "usage": {"windows": windows}});
    fs::write(dir.join(format!("{seat}.json")), kept.to_string()).unwrap();
}

#[test]
fn the_headroom_hint_offers_no_seat_it_knows_nothing_about() {
    let e = setup_with("[headroom]\nhint = true");
    usage_logins(&e);
    let start = || {
        text(
            &e.seat("start", &["run", "a"])
                .env("SEATWISE_USAGE_URL", "http://127.0.0.1:9")
                .output()
                .unwrap(),
        )
    };
    keep_reading(&e, "a", unix_now(), Some(95.0));
    keep_reading(&e, "b", unix_now(), Some(20.0));
    let t = start();
    assert!(t.contains("b (80% left)"), "{t}");

    // A reading without a limit window says nothing about the room.
    keep_reading(&e, "b", unix_now(), None);
    let t = start();
    assert!(!t.contains("left)"), "{t}");

    // A reading from the future (the clock was wrong) isn't a fresh one.
    keep_reading(&e, "a", unix_now() + 86_400, Some(95.0));
    keep_reading(&e, "b", unix_now(), Some(20.0));
    let t = start();
    assert!(!t.contains("left)"), "{t}");
}

#[test]
fn a_check_result_from_the_future_is_looked_at_again() {
    let e = setup_with("[check]\nenabled = true\noutput = \"full\"\nchecks = [\"version\"]\n");
    let start = || text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    start();
    let file = e.home.join("data/check/a.json");
    let mut cache: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    for entry in cache.as_object_mut().unwrap().values_mut() {
        entry["at"] = serde_json::json!(unix_now() + 86_400);
        entry["detail"] = serde_json::json!("from tomorrow");
    }
    fs::write(&file, cache.to_string()).unwrap();
    let t = start();
    assert!(!t.contains("from tomorrow"), "{t}");
}

#[test]
fn an_interval_too_large_to_count_is_refused() {
    let e = setup_with("[check]\ninterval = \"999999999999999999d\"\n");
    let out = e.seat("proj-a", &["check", "a"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("check.interval"),
        "{}",
        text(&out)
    );
}

#[cfg(unix)]
#[test]
fn the_version_check_does_not_wait_for_what_the_agent_leaves_behind() {
    let e = setup();
    let agent = e.home.join("agent.sh");
    executable(&agent, "#!/bin/sh\necho 2.1.334\nsleep 30 &\n");
    let started = std::time::Instant::now();
    let t = text(
        &e.seat("proj-a", &["check", "a"])
            .env("SEATWISE_CLAUDE", &agent)
            .output()
            .unwrap(),
    );
    assert!(t.contains("claude 2.1.334"), "{t}");
    assert!(
        started.elapsed().as_secs() < 20,
        "{:?}: {t}",
        started.elapsed()
    );
}

#[test]
fn the_settings_check_does_not_pass_a_file_it_cannot_read() {
    let e = setup();
    fs::write(e.home.join(".seat-a/settings.json"), [0xff, 0xfe]).unwrap();
    let t = text(&e.seat("proj-a", &["check", "a"]).output().unwrap());
    assert!(t.contains("settings.json can't be read"), "{t}");
}

#[test]
fn a_bad_byte_does_not_empty_the_log() {
    let e = setup();
    let logs = e.home.join("data/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("hooks.log"), b"kept entry\ncut \xc3\n").unwrap();
    let t = ok(&e.seat("", &["log"]).output().unwrap());
    assert!(t.contains("kept entry"), "{t}");
}

#[test]
fn sumup_does_not_call_a_board_it_cannot_read_quiet() {
    let e = team_env();
    let tasks = e.home.join("data/team/tasks");
    fs::create_dir_all(&tasks).unwrap();
    fs::write(tasks.join("1-cut.json"), "{").unwrap();
    let t = ok(&e.seat("", &["sumup"]).output().unwrap());
    assert!(t.contains("1 board file(s) couldn't be read"), "{t}");
    assert!(!t.contains("nothing waits"), "{t}");
    let out = e.seat("", &["sumup", "--json"]).output().unwrap();
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(j["unreadable"], 1, "{j}");
}

#[cfg(unix)]
#[test]
fn team_quickstart_can_be_taken_back_after_it_failed_part_way() {
    let e = setup_with("");
    let demo = e.home.join("elsewhere/try");
    let o = e
        .seat("", &["team", "quickstart", "a", "b", "--yes", "--folder"])
        .arg(&demo)
        .env("SEATWISE_CLAUDE", "/bin/false")
        .output()
        .unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(read(&e.config).contains("[role.lead]"), "{}", text(&o));
    let t = ok(&e
        .seat("", &["team", "quickstart", "--teardown"])
        .output()
        .unwrap());
    let cfg = read(&e.config);
    assert!(
        !cfg.contains("[role.") && !cfg.contains("[[rule]]") && !cfg.contains("elsewhere/try"),
        "{cfg}\n{t}"
    );
}

#[test]
fn team_quickstart_teardown_says_when_its_record_cannot_be_read() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("data/team/quickstart.json")).unwrap();
    let o = e
        .seat("", &["team", "quickstart", "--teardown"])
        .output()
        .unwrap();
    let t = text(&o);
    assert!(
        !o.status.success() && !t.contains("nothing to take back"),
        "{t}"
    );
}

#[test]
fn a_chain_whose_next_step_has_nowhere_to_go_still_tells_the_sender() {
    let e = team_env();
    let cfg = read(&e.config);
    fs::write(&e.config, format!("{cfg}\n[role.qa]\nseats = [\"a\"]\n")).unwrap();
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build it", "then": ["qa"]}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(!err, "{said}");
    fs::write(&e.config, &cfg).unwrap();
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "done", "id": id, "result": "built"}),
    );
    assert!(!err && said.contains("the chain stops here"), "{said}");
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains("built") && inbox.contains("the chain stops here"),
        "{inbox}"
    );
}

#[test]
fn sentinel_copes_with_an_endless_interval_and_a_stamp_from_the_future() {
    let e = setup_with(
        r#"[sentinel]
        enabled = true
        interval = "18446744073709551615s"
        notify = false"#,
    );
    fs::create_dir_all(e.home.join("proj-a/.git")).unwrap();
    fs::write(e.home.join("proj-a/CLAUDE.md"), "x".repeat(45_000)).unwrap();
    // Never checked is due, however long the interval.
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("sentinel: 1 suggestion"), "{t}");
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("sentinel:"), "{t}");
    // A stamp from the future (a clock that was set back) doesn't silence it.
    let cfg = read(&e.config).replace("18446744073709551615s", "1d");
    fs::write(&e.config, cfg).unwrap();
    let stamps = e.home.join("data/sentinel/checked.json");
    let mut all: serde_json::Value = serde_json::from_str(&read(&stamps)).unwrap();
    for at in all.as_object_mut().unwrap().values_mut() {
        *at = 99_999_999_999_u64.into();
    }
    fs::write(&stamps, all.to_string()).unwrap();
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("sentinel: 1 suggestion"), "{t}");
}

#[cfg(unix)]
#[test]
fn handoff_close_keeps_untracked_files_git_was_told_to_hide() {
    let e = setup();
    let project = repo(&e);
    let (id, _) = handoff(&e, "hidden files", &[]);
    let tree = project.join(".claude/worktrees").join(&id);
    let branch = format!("worktree-{id}");
    git(
        &project,
        &["worktree", "add", "-q", "-b", &branch, &p(&tree)],
    );
    git(&project, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(tree.join("loose.txt"), "x\n").unwrap();
    let out = e
        .seat("proj-a", &["handoff", "close", &id, "--remove-worktree"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && tree.join("loose.txt").is_file(),
        "{}",
        text(&out)
    );
}

#[cfg(unix)]
#[test]
fn handoff_keeps_the_open_questions_of_a_very_long_report() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "long report", &["--worktree", "never"]);
    handoff_hook(
        &e,
        &id,
        "start",
        serde_json::json!({"session_id": "s", "source": "startup"}),
    );
    let message = format!(
        "## What I did\n{}\n\n## Open questions\n- which colour?\n",
        "much ".repeat(6000)
    );
    handoff_hook(
        &e,
        &id,
        "stop",
        serde_json::json!({"last_assistant_message": message}),
    );
    handoff_hook(&e, &id, "end", serde_json::json!({"reason": "other"}));
    let t = ok(&e
        .seat("proj-a", &["handoff", "show", &id])
        .output()
        .unwrap());
    assert!(
        t.contains("## Open questions\n- which colour?") && t.contains("left out"),
        "{}",
        &t[t.len().saturating_sub(1500)..]
    );
}

#[cfg(unix)]
#[test]
fn handoff_after_compaction_brings_back_the_newest_follow_up() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "many rounds", &[]);
    for (n, word) in ["early", "newest"].iter().enumerate() {
        let reply = format!("{word} {}", "x ".repeat(3500));
        ok(&e
            .seat("proj-a", &["handoff", "reply", &id, &reply, "--print"])
            .output()
            .unwrap());
        assert!(
            e.home
                .join(format!("data/handoff/{id}/brief-{}.md", n + 2))
                .is_file()
        );
    }
    let t = handoff_hook(&e, &id, "start", serde_json::json!({"source": "compact"}));
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    let said = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(said.contains("newest x"), "{said}");
    assert!(
        said.contains("brief-2.md") && said.contains("brief-3.md"),
        "{said}"
    );
    assert!(said.contains("many rounds"), "the brief too: {said}");
    assert!(said.chars().count() < 10_000, "{}", said.chars().count());
}

#[cfg(unix)]
#[test]
fn team_work_resumes_its_worktree_where_the_git_directory_lies_elsewhere() {
    let e = team_env();
    let project = e.home.join("proj-b");
    fs::create_dir_all(&project).unwrap();
    let store = e.home.join("proj-b/kept/store");
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    git(
        &project,
        &["init", "-q", &format!("--separate-git-dir={}", p(&store))],
    );
    fs::write(project.join("a.txt"), "one\n").unwrap();
    git(&project, &["add", "a.txt"]);
    git(&project, &["commit", "-qm", "first"]);
    let (id, _, said) = work_in(&e, "b", &project, &["--worktree"]);
    let tree = project.join(".worktrees").join(&id);
    assert!(
        said.contains(&format!("PWD={}\n", tree.display())),
        "{said}"
    );
    ok(&e.seat("", &["team", "reopen", &id]).output().unwrap());
    let said = run_worker(&e, &["team", "work", "b", "--once", "--worktree"]);
    assert!(
        said.contains(&format!("PWD={}\n", tree.display())),
        "{said}"
    );
}

#[test]
fn a_prompt_file_that_is_not_utf8_still_gets_the_added_text() {
    let e = setup_with(&COMMENTS_TOP.replace("comments = \"callback\"", "test_hardening = true"));
    let own = e.home.join("own.md");
    fs::write(&own, b"caf\xe9\n").unwrap();
    let flag = format!("--append-system-prompt-file={}", own.display());
    let t = ok(&e.seat("proj-b", &["run", "b", &flag]).output().unwrap());
    let combined = t
        .split("--append-system-prompt-file=")
        .nth(1)
        .and_then(|rest| rest.split(".md").next())
        .map(|path| format!("{path}.md"))
        .unwrap();
    assert_ne!(combined, own.display().to_string(), "{t}");
    let bytes = fs::read(&combined).unwrap();
    assert!(
        bytes.starts_with(b"caf\xe9\n\nBefore you finish"),
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}

#[test]
fn a_removed_seat_leaves_no_hooks_behind_to_block_its_folder() {
    let e = setup();
    ok(&e.seat("", &["install-hooks", "a"]).output().unwrap());
    let settings = e.home.join(".seat-a/settings.json");
    assert!(fs::read_to_string(&settings).unwrap().contains("hook tool"));
    let out = e.seat("", &["remove", "a", "--yes"]).output().unwrap();
    // Run as a person: the suite has no agent variables set.
    let said = ok(&out);
    let left = fs::read_to_string(&settings).unwrap();
    assert!(!left.contains("hook tool"), "{left}\n{said}");
    assert!(said.contains("guard hooks taken out"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_desktop_restart_that_cannot_reopen_does_not_quit_first() {
    let e = setup();
    let killed = e.home.join("killed");
    let kill = e.home.join("fake-kill");
    let ps = e.home.join("ps.txt");
    executable(
        &kill,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\n: > '{}'\n",
            killed.display(),
            ps.display()
        ),
    );
    let data = e.home.join("Library/Application Support/Claude-b");
    fs::write(
        &ps,
        format!(
            "300\tSun Nov 22 23:00:00 2026\t/Applications/Claude.app/Contents/MacOS/Claude --user-data-dir={}\tPATH=/usr/bin\n",
            data.display()
        ),
    )
    .unwrap();
    ok(&e.seat("", &["disable", "b"]).output().unwrap());
    let t = text(
        &e.seat("", &["desktop", "b", "--restart"])
            .env("SEATWISE_OPEN", &e.fake_claude)
            .env("SEATWISE_DESKTOP_PS", &ps)
            .env("SEATWISE_KILL", &kill)
            .output()
            .unwrap(),
    );
    assert!(t.contains("is disabled"), "{t}");
    assert!(
        !killed.exists(),
        "the app was quit although it can't be reopened: {t}"
    );
}

#[test]
fn an_account_file_that_cannot_be_read_is_not_a_sign_out() {
    let e = setup_with("enforcement = \"strict\"\n");
    let state = e.home.join(".seat-b/.claude.json");
    let prompt = serde_json::json!({"cwd": e.home.join("proj-b")});
    fs::write(&state, "{ half").unwrap();

    let o = e.seat("proj-b", &["run", "b"]).output().unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains(".claude.json"), "{}", text(&o));

    let o = e.hook("prompt", "b", prompt.clone());
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains(".claude.json"), "{}", text(&o));

    let o = e.seat("proj-b", &["check", "b"]).output().unwrap();
    assert!(!o.status.success(), "{}", text(&o));
    assert!(!text(&o).contains("not signed in"), "{}", text(&o));

    // No file at all is a sign-out, and signing in stays possible.
    fs::remove_file(&state).unwrap();
    let o = e.hook("prompt", "b", prompt);
    assert!(o.status.success(), "{}", text(&o));
    ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
}

#[test]
fn a_config_that_does_not_parse_is_not_quoted() {
    let e = setup();
    let config = e.home.join("config.toml");
    for broken in [
        "[[seat]]\nname = \"a\"\norg_name = \"Zebra Holdings Private\n",
        "[[seat]]\nname = \"a\"\nconfig_dir = \"~/.seat-a\"\nenabled = \"Zebra Holdings Private\"\n",
    ] {
        fs::write(&config, broken).unwrap();
        let out = e
            .seat("start", &["list"])
            .env("CLAUDECODE", "1")
            .env_remove("SEATWISE_REVEAL")
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = text(&out);
        assert!(!said.contains("Zebra"), "{said}");
        assert!(
            said.contains("config.toml") && said.contains("line "),
            "{said}"
        );
    }
}

#[test]
fn replacing_the_config_keeps_the_old_one() {
    let e = setup();
    let config = e.home.join("config.toml");
    let mine = fs::read_to_string(&config).unwrap();
    fs::create_dir_all(e.home.join(".claude/projects")).unwrap();
    let out = e.seat("start", &["init", "--force"]).output().unwrap();
    ok(&out);
    assert_ne!(fs::read_to_string(&config).unwrap(), mine);
    assert_eq!(
        fs::read_to_string(e.home.join("config.toml.bak")).unwrap(),
        mine
    );
    assert!(text(&out).contains("config.toml.bak"), "{}", text(&out));
    // A second time doesn't lose the first.
    ok(&e.seat("start", &["init", "--force"]).output().unwrap());
    assert_eq!(
        fs::read_to_string(e.home.join("config.toml.bak")).unwrap(),
        mine
    );
    assert!(e.home.join("config.toml.bak.2").exists());
}

#[test]
fn mail_whose_answer_never_arrived_stays_unread() {
    use std::io::Write;
    use std::process::Stdio;
    let e = team_env();
    let (said, failed) = e.tool(
        "a",
        "send",
        serde_json::json!({"to": "b", "body": "the build is red"}),
    );
    assert!(!failed, "{said}");
    // The session that asked is gone: nobody takes the answer.
    let lost = |args: &[&str], ask: Option<serde_json::Value>| {
        let mut child = e
            .seat("", args)
            .env("SEATWISE_SEAT", "b")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let mut stdin = child.stdin.take().unwrap();
        if let Some(ask) = ask {
            writeln!(stdin, "{ask}").unwrap();
        }
        drop(stdin);
        child.wait().unwrap();
    };
    lost(
        &["mcp", "--seat", "b"],
        Some(
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "inbox", "arguments": {}}}),
        ),
    );
    lost(&["team", "inbox"], None);
    let (said, _) = e.tool("b", "inbox", serde_json::json!({}));
    assert!(said.contains("the build is red"), "{said}");
    // Delivered now: read, and the answer carrying it doesn't count it as waiting.
    assert!(!said.contains("unread message(s)"), "{said}");
    let (again, _) = e.tool("b", "inbox", serde_json::json!({}));
    assert!(again.contains("No unread messages"), "{again}");
}

#[test]
fn turning_a_compaction_window_off_takes_it_back() {
    let e = setup_with("");
    let file = e.home.join(".seat-a/settings.json");
    let window = || {
        let s: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        s["autoCompactWindow"].clone()
    };

    // None before: none after.
    fs::write(&file, "{\"model\": \"opus\"}").unwrap();
    ok(&e.seat("", &["compact", "a", "sharp"]).output().unwrap());
    let t = ok(&e.seat("", &["compact", "a", "off"]).output().unwrap());
    assert!(t.contains("taken back"), "{t}");
    assert!(window().is_null(), "{}", read(&file));
    assert!(read(&file).contains("opus"));

    // The user's own value comes back, also after the enforced tier changed in between.
    fs::write(&file, "{\"autoCompactWindow\": 900000}").unwrap();
    ok(&e.seat("", &["compact", "a", "sharp"]).output().unwrap());
    ok(&e.seat("", &["compact", "a", "standard"]).output().unwrap());
    assert_eq!(window(), 400000);
    // Turned off by editing the config: the next start takes it back.
    fs::write(
        &e.config,
        read(&e.config).replace("compact = \"standard\"", ""),
    )
    .unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert_eq!(window(), 900000, "{}", read(&file));

    // A value changed by hand since is the user's: it stays.
    ok(&e.seat("", &["compact", "a", "sharp"]).output().unwrap());
    fs::write(&file, "{\"autoCompactWindow\": 600000}").unwrap();
    ok(&e.seat("", &["compact", "a", "off"]).output().unwrap());
    assert_eq!(window(), 600000);
}

#[test]
fn a_preset_written_into_a_project_is_taken_back() {
    let e = setup_with(
        r#"[preset.files]
        [preset.files.settings]
        model = "sonnet"
        effortLevel = "high"
        [preset.files.settings.permissions]
        allow = ["Read(preset)"]
        [[group]]
        name = "g"
        paths = ["~/proj-b"]
        preset = "files"
        apply = "project""#,
    );
    let file = e.home.join("proj-b/.claude/settings.local.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        r#"{"model": "opus", "outputStyle": "x", "permissions": {"allow": ["Bash(ls)"]}}"#,
    )
    .unwrap();
    let json = || -> serde_json::Value { serde_json::from_str(&read(&file)).unwrap() };
    let run = || ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());

    run();
    assert_eq!(json()["model"], "sonnet");
    // An "always allow" answer lands in the list the preset wrote; a second start changes nothing about the way back.
    let mut s = json();
    s["permissions"]["allow"]
        .as_array_mut()
        .unwrap()
        .push("Bash(approved)".into());
    fs::write(&file, s.to_string()).unwrap();
    run();
    let mut s = json();
    s["effortLevel"] = "low".into(); // changed by hand after the last start
    fs::write(&file, s.to_string()).unwrap();

    // The group stops writing it into the project: the next start there takes it back.
    let config = read(&e.config);
    fs::write(
        &e.config,
        config.replace("apply = \"project\"", "apply = \"session\""),
    )
    .unwrap();
    let t = run();
    assert!(t.contains("taken back"), "{t}");
    let s = json();
    assert_eq!(s["model"], "opus", "{s}");
    assert_eq!(s["effortLevel"], "low", "the user's since: {s}");
    assert_eq!(s["outputStyle"], "x");
    let allow = s["permissions"]["allow"].to_string();
    assert!(
        allow.contains("Bash(ls)") && allow.contains("Bash(approved)"),
        "{s}"
    );
    assert!(!allow.contains("Read(preset)"), "{s}");
    assert!(!run().contains("taken back"), "once");

    // Nothing of the user's under it: nothing stays, also when the group is gone altogether.
    fs::write(&file, "{}").unwrap();
    fs::write(&e.config, &config).unwrap();
    run();
    let group = config.find("[[group]]").unwrap();
    let rest = group + config[group..].find("[[seat]]").unwrap();
    let without = format!("{}{}", &config[..group], &config[rest..]);
    fs::write(&e.config, without).unwrap();
    run();
    assert_eq!(json(), serde_json::json!({}), "{}", read(&file));
}

#[cfg(unix)]
#[test]
fn a_handoff_does_not_stay_live_on_another_agent_with_its_process_id() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "reused", &["--worktree", "never"]);
    ok(&e
        .seat("proj-a", &["run", "--handoff", &id, "a"])
        .output()
        .unwrap());
    // The session is gone, and its process id has since gone to another agent process.
    let claude = e.home.join("claude");
    copy_seat(&claude);
    let like = e.seat("proj-a", &["mcp", "--seat", "a"]);
    let mut cmd = Command::new(&claude);
    cmd.args(like.get_args()).current_dir(e.home.join("proj-a"));
    for (k, v) in like.get_envs() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let mut other = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let file = e.home.join(format!("data/handoff/{id}/status.json"));
    let mut s: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    let recorded = s["pid_started"].clone();
    s["pid"] = other.id().into();
    s["pid_started"] = 1.into(); // when the session's own process started: long before this one
    fs::write(&file, s.to_string()).unwrap();
    let t = ok(&e
        .seat("proj-a", &["handoff", "status", &id])
        .output()
        .unwrap());
    let running = other.try_wait().unwrap().is_none();
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(running, "the other agent was still there");
    assert!(t.contains("stopped"), "{t}");
    assert!(recorded.as_u64().is_some_and(|n| n > 1), "{recorded}");
}

#[cfg(unix)]
#[test]
fn watching_a_handoff_that_never_starts_ends() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "unstarted", &["--worktree", "never"]);
    let mut watch = e
        .seat(
            "proj-a",
            &["handoff", "watch", &id, "--interval", "1", "--wait", "1"],
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let begun = std::time::Instant::now();
    while watch.try_wait().unwrap().is_none() && begun.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let ended = watch.try_wait().unwrap().is_some();
    let _ = watch.kill();
    let o = watch.wait_with_output().unwrap();
    assert!(ended, "still watching: {}", text(&o));
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("hasn't started"), "{}", text(&o));
}

#[cfg(unix)]
#[test]
fn a_codex_handoff_is_done_when_its_session_ends() {
    let e = setup();
    let mut cfg = read(&e.config);
    cfg += "\n[[seat]]\nname = \"x\"\nagent = \"codex\"\nconfig_dir = \"~/.seat-x\"\n";
    fs::write(&e.config, cfg).unwrap();
    fs::create_dir_all(e.home.join(".seat-x")).unwrap();
    let codex = e.home.join("fake-codex");
    executable(&codex, "#!/bin/sh\nexit ${FAKE_EXIT:-0}\n");
    let round = |goal: &str, exit: i32| {
        let t = ok(&e
            .seat(
                "start",
                &["handoff", "start", "--seat", "x", "--goal", goal, "--print"],
            )
            .output()
            .unwrap());
        let id = t
            .split("'--handoff' '")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap()
            .to_string();
        let o = e
            .seat("start", &["run", "--handoff", &id, "x"])
            .env("SEATWISE_CODEX", &codex)
            .env("FAKE_EXIT", exit.to_string())
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(exit), "{}", text(&o));
        // The record says so itself: nobody had to ask about the process.
        let record = read(&e.home.join(format!("data/handoff/{id}/status.json")));
        let status: serde_json::Value = serde_json::from_str(&record).unwrap();
        let summary = read(&e.home.join(format!("data/handoff/{id}/summary.md")));
        (status, summary)
    };
    let (status, summary) = round("port it", 0);
    assert_eq!(status["state"], "done", "{status}");
    assert!(summary.contains("port it"), "{summary}");
    let (status, _) = round("break it", 3);
    assert_eq!(status["state"], "stopped", "{status}");
    assert!(status["reason"].as_str().unwrap().contains('3'), "{status}");
}

#[test]
fn one_start_does_not_use_up_or_wipe_the_sentinel_of_another() {
    let e = setup_with(
        r#"[sentinel]
        enabled = true
        interval = "1d"
        notify = false"#,
    );
    for project in ["proj-a", "proj-b"] {
        fs::create_dir_all(e.home.join(project).join(".git")).unwrap();
        fs::write(e.home.join(project).join("CLAUDE.md"), "x".repeat(45_000)).unwrap();
    }
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-a"), "{t}");
    // Another seat in another folder, within the same interval.
    let t = text(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    assert!(t.contains("[instructions-size] ~/proj-b"), "{t}");
    let report = e.home.join("data/sentinel/report.txt");
    let t = read(&report);
    assert!(t.contains("~/proj-a:") && t.contains("~/proj-b:"), "{t}");
    // Each pair is still checked once per interval.
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("sentinel:"), "{t}");
    // A run for one seat replaces what it checked and keeps the rest.
    fs::write(e.home.join("proj-a/CLAUDE.md"), "short").unwrap();
    ok(&e.seat("", &["sentinel", "a"]).output().unwrap());
    let t = read(&report);
    assert!(t.contains("~/proj-b:"), "{t}");
}

/// A running process that looks like a session of `e`'s seat b.
#[cfg(unix)]
fn session_on_b(e: &Env) -> std::process::Child {
    let claude = e.home.join("claude");
    copy_seat(&claude);
    let like = e.seat("proj-b", &["mcp", "--seat", "b"]);
    let mut cmd = Command::new(&claude);
    cmd.args(like.get_args()).current_dir(e.home.join("proj-b"));
    for (k, v) in like.get_envs() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd.env("SEATWISE_SEAT", "b")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn a_session_on_another_setups_seat_of_the_same_name_is_not_this_ones() {
    let (e, other) = (setup_with(""), setup_with(""));
    let remove = || {
        let out = e.seat("", &["remove", "b", "--yes"]).output().unwrap();
        (out.status.success(), text(&out))
    };
    let mut own = session_on_b(&e);
    let mut theirs = session_on_b(&other);
    let first = remove();
    own.kill().unwrap();
    own.wait().unwrap();
    let second = remove();
    let running = theirs.try_wait().unwrap().is_none();
    theirs.kill().unwrap();
    theirs.wait().unwrap();
    assert!(running, "the other session was still there");
    assert!(
        !first.0 && first.1.contains(&own.id().to_string()),
        "{}",
        first.1
    );
    assert!(second.0, "{}", second.1);
}

#[cfg(unix)]
#[test]
fn a_session_whose_environment_cannot_be_read_keeps_a_seat_from_being_removed() {
    let e = setup_with("");
    let mut session = session_on_b(&e);
    // `SEATWISE_PS_UNREADABLE=environment` stands for environments the system won't show.
    let blind = |args: &[&str]| {
        e.seat("", args)
            .env("SEATWISE_PS_UNREADABLE", "environment")
            .output()
            .unwrap()
    };
    let listed = blind(&["ps"]);
    let removed = blind(&["remove", "b", "--yes"]);
    let running = session.try_wait().unwrap().is_none();
    session.kill().unwrap();
    session.wait().unwrap();
    assert!(running, "the session was still there");
    let t = ok(&listed);
    assert!(t.contains("(unknown)"), "{t}");
    let t = text(&removed);
    assert!(
        !removed.status.success()
            && t.contains("environment")
            && t.contains(&session.id().to_string()),
        "{t}"
    );
    assert!(read(&e.config).contains("name = \"b\""));
}

/// A usage endpoint that fails every lookup, and counts them.
fn serve_no_usage() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            write!(
                stream,
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        }
    });
    (url, asked)
}

#[test]
fn a_usage_lookup_that_failed_is_not_repeated_at_once() {
    let e = setup_with("[headroom]\nhint = true");
    usage_logins(&e);
    let (url, asked) = serve_no_usage();
    let run = |args: &[&str]| {
        e.seat("start", args)
            .env("SEATWISE_USAGE_URL", &url)
            .output()
            .unwrap()
    };
    let count = || asked.load(std::sync::atomic::Ordering::SeqCst);
    ok(&run(&["run", "a"]));
    assert_eq!(count(), 1);
    ok(&run(&["run", "a"]));
    assert_eq!(count(), 1, "the start waited for the same failure again");
    // A person who asks is answered by a new lookup.
    run(&["usage", "a"]);
    assert_eq!(count(), 2);
}

#[test]
fn a_usage_reading_is_not_taken_for_another_account() {
    let e = setup_with("[sumup]\nusage = true");
    usage_logins(&e);
    let (url, _) = serve_usage(&[("a", 93), ("b", 20)]);
    ok(&e
        .seat("start", &["usage", "a"])
        .env("SEATWISE_USAGE_URL", &url)
        .output()
        .unwrap());
    let sumup = || ok(&e.seat("start", &["sumup"]).output().unwrap());
    assert!(sumup().contains("a is at 93%"), "{}", sumup());
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-other"}}"#,
    )
    .unwrap();
    assert!(!sumup().contains("93%"), "{}", sumup());
}

#[test]
fn what_doctor_found_is_not_reported_for_another_account() {
    let e = setup();
    usage_logins(&e);
    e.seat("start", &["doctor"]).output().unwrap();
    let doctor = || {
        let t = ok(&e.seat("start", &["sumup", "--json"]).output().unwrap());
        serde_json::from_str::<serde_json::Value>(&t).unwrap()["doctor"].clone()
    };
    assert!(doctor().is_object(), "{}", doctor());
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        r#"{"oauthAccount":{"organizationUuid":"org-other"}}"#,
    )
    .unwrap();
    assert!(doctor().is_null(), "{}", doctor());
}

#[test]
fn a_start_notices_a_sign_out_within_the_check_interval() {
    let e = setup_with("[check]\nenabled = true\noutput = \"full\"\nchecks = [\"login\"]\n");
    usage_logins(&e);
    let start = || text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let t = start();
    // It only looks whether there is one: asking Claude Code would hold up the start.
    assert!(
        t.contains("a login is stored") && !t.contains("signed in") && !t.contains("no login"),
        "{t}"
    );
    fs::remove_file(e.home.join(".seat-a/.credentials.json")).unwrap();
    let t = start();
    assert!(t.contains("no login for its config folder"), "{t}");
}

/// `seat desktop --update --yes` killed from outside while one seat runs alone: what it had quit is still known.
#[cfg(unix)]
#[test]
fn an_interrupted_desktop_update_leaves_word_of_what_to_start_again() {
    let e = setup_with("");
    let app = e.home.join("Claude.app");
    let bundle = |dir: &std::path::Path, version: &str| {
        fs::create_dir_all(dir.join("Contents")).unwrap();
        fs::write(
            dir.join("Contents/Info.plist"),
            format!("<dict><key>CFBundleShortVersionString</key><string>{version}</string></dict>"),
        )
        .unwrap();
    };
    bundle(&app, "1.2.3");
    let shown = app.display().to_string();
    let config = fs::read_to_string(&e.config)
        .unwrap()
        .replace(
            "[[folder]]\n        path = \"~/proj-a\"\n",
            &format!("[seat.desktop]\n        app = \"{shown}\"\n        [[folder]]\n        path = \"~/proj-a\"\n"),
        )
        .replace(
            "org_uuid = \"org-a\"\n",
            &format!("org_uuid = \"org-a\"\n        [seat.desktop]\n        app = \"{shown}\"\n"),
        );
    fs::write(&e.config, config).unwrap();
    let shipit = e.home.join("shipit");
    let staged = shipit.join("update.ABC/Claude.app");
    bundle(&staged, "1.3.0");
    fs::write(
        shipit.join("ShipItState.plist"),
        format!("{{\"updateBundleURL\": \"file://{}/\"}}", staged.display()),
    )
    .unwrap();
    let ps = e.home.join("ps.txt");
    let opened = e.home.join("opened.txt");
    let kill = e.home.join("fake-kill");
    executable(
        &kill,
        format!(
            "#!/bin/sh\ngrep -v \"^$2\t\" '{0}' > '{0}.new'\nmv '{0}.new' '{0}'\n",
            ps.display()
        ),
    );
    let open = e.home.join("fake-open");
    executable(
        &open,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", opened.display()),
    );
    let support = e.home.join("Library/Application Support");
    let window = |pid: u32, seat: &str| {
        format!(
            "{pid}\tSun Nov 22 23:00:00 2026\t{shown}/Contents/MacOS/Claude --user-data-dir={}\tSEATWISE_SEAT={seat}\n",
            support.join(format!("Claude-{seat}")).display()
        )
    };
    let seat = |args: &[&str]| {
        let mut c = e.seat("", args);
        c.env("SEATWISE_DESKTOP_PS", &ps)
            .env("SEATWISE_OPEN", &open)
            .env("SEATWISE_KILL", &kill)
            .env("SEATWISE_SHIPIT", &shipit);
        c
    };
    fs::write(&ps, window(300, "a") + &window(301, "b")).unwrap();
    let mut running = seat(&["desktop", "--update", "--yes"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while !opened.exists() {
        assert!(
            started.elapsed().as_secs() < 30,
            "the first seat never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // While it runs, a second one stays out of its way.
    let t = text(&seat(&["desktop", "--update"]).output().unwrap());
    assert!(
        t.contains("another `seat desktop --update --yes` is running"),
        "{t}"
    );
    assert!(!t.contains("interrupted"), "{t}");

    running.kill().unwrap();
    running.wait().unwrap();
    // Seat a runs alone, as it was left.
    fs::write(&ps, window(302, "a")).unwrap();
    fs::remove_file(&opened).unwrap();

    let t = text(&seat(&["doctor"]).output().unwrap());
    assert!(
        t.contains("interrupted") && t.contains("left closed: b"),
        "{t}"
    );
    let t = ok(&seat(&["desktop", "--update"]).output().unwrap());
    assert!(
        t.contains("interrupted") && t.contains("left closed: b"),
        "{t}"
    );
    assert!(!opened.exists(), "only --yes starts anything");

    let t = ok(&seat(&["desktop", "--update", "--yes"]).output().unwrap());
    assert!(t.contains("started the desktop app on seat 'b'"), "{t}");
    assert!(
        !read(&opened).contains("SEATWISE_SEAT=a"),
        "{}",
        read(&opened)
    );

    // Nothing is left over.
    fs::write(&ps, window(302, "a") + &window(303, "b")).unwrap();
    let t = text(&seat(&["doctor"]).output().unwrap());
    assert!(!t.contains("interrupted"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_task_whose_worker_died_does_not_stay_claimed() {
    let e = team_env();
    let pidfile = e.home.join("session.pid");
    let script = e.home.join("slow-claude");
    executable(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    \"Team task \"*)\n      echo $$ > '{p}.new' && mv '{p}.new' '{p}'\n      exec sleep 60 ;;\n  esac\ndone\nexec '{fake}' \"$@\"\n",
            p = pidfile.display(),
            fake = e.fake_claude.display(),
        ),
    );
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "b", "title": "write it", "project": e.home.join("proj-b")}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    let mut worker = e
        .seat("", &["team", "work", "b", "--once"])
        .env("SEATWISE_CLAUDE", &script)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if pidfile.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let session = read(&pidfile).trim().to_string();
    // The worker notes the session it started right after starting it.
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(task_json(&e, &id)["status"], "claimed");

    // The worker dies, its session works on: still claimed.
    worker.kill().unwrap();
    worker.wait().unwrap();
    assert_eq!(
        task_json(&e, &id)["status"],
        "claimed",
        "its session still runs"
    );

    let killed = std::process::Command::new("kill")
        .args(["-9", &session])
        .status()
        .unwrap();
    assert!(killed.success());
    std::thread::sleep(std::time::Duration::from_millis(500));
    // A process list that can't be read proves nothing.
    let o = e
        .seat("", &["team", "tasks", "--all"])
        .env("SEATWISE_PS_UNREADABLE", "1")
        .output()
        .unwrap();
    assert!(ok(&o).contains("claimed"), "{}", text(&o));
    let o = e.seat("", &["doctor"]).output().unwrap();
    assert!(
        text(&o).contains(&format!("task {id}: what claimed it is gone")),
        "{}",
        text(&o)
    );

    let t = task_json(&e, &id);
    assert_eq!(t["status"], "failed", "{t}");
    assert!(t["result"].as_str().unwrap().contains("is gone"), "{t}");
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains(&format!("Task {id} (write it) failed")),
        "{inbox}"
    );
}

/// A task for seat b that b has claimed, with the record of its processes taken away: how 0.18.0 and earlier kept a
/// session's claim, or a claim made while the processes couldn't be listed.
#[cfg(unix)]
fn claimed_without_a_record(e: &Env) -> String {
    let o = e
        .seat("", &["team", "assign", "b", "write it"])
        .output()
        .unwrap();
    let id = task_id(&ok(&o));
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(!err, "{said}");
    let file = e.home.join(format!("data/team/tasks/{id}.json"));
    let mut t: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    t.as_object_mut().unwrap().remove("held_by");
    fs::write(&file, t.to_string()).unwrap();
    id
}

/// What a running tool server of seat b leaves: a beat naming its process. `at` is long past, as after a sleep.
#[cfg(unix)]
fn beat_of_b(e: &Env, name: &str, body: &str) {
    let dir = e.home.join("data/team/beat/b");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), body).unwrap();
}

/// A seat that claimed a task and then lost track of it (a session that was compacted or resumed) is told on every call.
#[cfg(unix)]
#[test]
fn a_session_that_forgot_its_claimed_task_is_reminded() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    // The claim has to be one the session's own server still stands behind.
    beat_of_b(
        &e,
        "1.json",
        &format!(r#"{{"seat":"b","pid":{},"at":1}}"#, std::process::id()),
    );
    let (said, err) = e.tool("b", "inbox", serde_json::json!({"peek": true}));
    assert!(!err, "{said}");
    assert!(
        said.contains("Claimed by you and not finished")
            && said.contains(&id)
            && said.contains("done"),
        "{said}"
    );
    // Every call carries it, whatever the call is.
    let (said, _) = e.tool("b", "team", serde_json::json!({}));
    assert!(
        said.contains("1 task(s) claimed by you, not finished"),
        "{said}"
    );
    // Another seat is not told about it.
    let (said, _) = e.tool("a", "team", serde_json::json!({}));
    assert!(!said.contains("claimed by you"), "{said}");
    // Finished, it is gone from both.
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "done", "id": id, "result": "ok"}),
    );
    assert!(!err, "{said}");
    let (said, _) = e.tool("b", "team", serde_json::json!({}));
    assert!(!said.contains("claimed by you"), "{said}");
}

/// A task recorded failed because what claimed it was gone is the seat's to claim again: it is told so.
#[cfg(unix)]
#[test]
fn a_seat_is_told_of_a_task_it_lost_and_may_claim_again() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "failed");
    let (said, _) = e.tool("b", "inbox", serde_json::json!({"peek": true}));
    assert!(
        said.contains("Recorded as failed") && said.contains(&id) && said.contains("claim"),
        "{said}"
    );
    let (said, _) = e.tool("b", "team", serde_json::json!({}));
    assert!(said.contains("1 task(s) you may claim again"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_claim_with_no_record_ends_when_no_tool_server_of_its_seat_runs() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    // The server that claimed it has exited and took its beat with it: nothing of seat b can finish this.
    let o = e.seat("", &["doctor"]).output().unwrap();
    assert!(
        text(&o).contains(&format!("task {id}: what claimed it is gone")),
        "{}",
        text(&o)
    );
    let o = e.seat("", &["team", "tasks", "--all"]).output().unwrap();
    assert!(ok(&o).contains("failed"), "{}", text(&o));
    let t = task_json(&e, &id);
    assert_eq!(t["status"], "failed", "{t}");
    assert!(
        t["result"]
            .as_str()
            .unwrap()
            .contains("seat 'b' can claim it again"),
        "{t}"
    );
    // And it may.
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(!err && said.starts_with("Claimed:"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_claim_with_no_record_stays_while_a_tool_server_of_its_seat_runs() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    // A beat from long ago, but its process is there: a computer that slept, not a session that ended.
    beat_of_b(
        &e,
        "1.json",
        &format!(r#"{{"seat":"b","pid":{},"at":1}}"#, std::process::id()),
    );
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "claimed");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(!t.contains(&format!("task {id}")), "{t}");

    // A beat that can't be read says nothing about the sessions: the claim is left to people, and doctor says why.
    beat_of_b(&e, "2.json", "{ not a beat");
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "claimed");
    fs::remove_file(e.home.join("data/team/beat/b/1.json")).unwrap();
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "claimed");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains(&format!("task {id}"))
            && t.contains("can't tell")
            && t.contains("seat team reopen"),
        "{t}"
    );

    // Its process is gone, and the other beat with it.
    fs::remove_file(e.home.join("data/team/beat/b/2.json")).unwrap();
    beat_of_b(&e, "3.json", r#"{"seat":"b","pid":4000000000,"at":1}"#);
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "failed");
}

#[cfg(unix)]
#[test]
fn a_session_takes_over_its_seats_claim_with_no_record() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    let session = e.session("b", serde_json::json!({"action": "claim", "id": id}), &[]);
    assert!(session.text().starts_with("Claimed:"), "{}", session.text());
    // Now it rests on that session, and ends with it.
    assert_eq!(
        task_json(&e, &id)["held_by"].as_array().map(Vec::len),
        Some(2),
        "{}",
        task_json(&e, &id)
    );
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "claimed");
    session.end();
    ok(&e.seat("", &["team", "tasks"]).output().unwrap());
    assert_eq!(task_json(&e, &id)["status"], "failed");
}

#[cfg(unix)]
#[test]
fn another_seat_cannot_take_a_claim_with_no_record() {
    let e = team_env();
    let id = claimed_without_a_record(&e);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(err && said.contains("claimed"), "{said}");
}

/// An agent session that outlives its tool server: a shell runs `seat mcp`, as the agent does, and stays.
#[cfg(unix)]
struct AgentSession {
    shell: std::process::Child,
    said: Vec<serde_json::Value>,
}

#[cfg(unix)]
impl AgentSession {
    /// The session ends: closed, crashed, or the computer restarted.
    fn end(mut self) {
        self.shell.kill().unwrap();
        self.shell.wait().unwrap();
    }

    fn text(&self) -> &str {
        self.said[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
    }
}

#[cfg(unix)]
impl Drop for AgentSession {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.shell.wait();
    }
}

#[cfg(unix)]
impl Env {
    /// One `task` call from a session of `seat` that stays open after its tool server has answered and exited.
    fn session(&self, seat: &str, args: serde_json::Value, env: &[(&str, &str)]) -> AgentSession {
        use std::io::Write;
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out = self.home.join(format!("session-{n}.out"));
        let over = self.home.join(format!("session-{n}.over"));
        let server = self.seat("", &["mcp", "--seat", seat]);
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            // The loop ends by itself, so a killed session leaves nothing running for long.
            .arg(r#""$0" "$@" >"$OUT"; : >"$OVER"; i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done"#)
            .arg(server.get_program())
            .args(server.get_args())
            .current_dir(server.get_current_dir().unwrap());
        for (k, v) in server.get_envs() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let mut shell = cmd
            .env("SEATWISE_SEAT", seat)
            .envs(env.iter().copied())
            .env("OUT", &out)
            .env("OVER", &over)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "task", "arguments": args}});
        writeln!(shell.stdin.take().unwrap(), "{call}").unwrap();
        for _ in 0..400 {
            if over.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(over.exists(), "the tool server did not exit");
        let said = read(&out)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        AgentSession { shell, said }
    }

    /// A task from seat a, claimed by a session of seat b.
    fn claimed_by_a_session(&self, to: &str) -> (String, AgentSession) {
        let (said, err) = self.tool(
            "a",
            "task",
            serde_json::json!({"action": "new", "to": to, "title": "write it"}),
        );
        assert!(!err, "{said}");
        let id = task_id(&said);
        let s = self.session("b", serde_json::json!({"action": "claim", "id": id}), &[]);
        assert!(s.text().starts_with("Claimed:"), "{}", s.text());
        (id, s)
    }
}

#[cfg(unix)]
#[test]
fn a_task_a_session_claimed_fails_once_the_session_is_gone() {
    let e = team_env();
    // The tool server has exited, the session has not: the claim stands.
    let (id, session) = e.claimed_by_a_session("b");
    assert_eq!(task_json(&e, &id)["status"], "claimed");

    session.end();
    // A process list that can't be read proves nothing.
    let o = e
        .seat("", &["team", "tasks", "--all"])
        .env("SEATWISE_PS_UNREADABLE", "1")
        .output()
        .unwrap();
    assert!(ok(&o).contains("claimed"), "{}", text(&o));
    let o = e.seat("", &["doctor"]).output().unwrap();
    assert!(
        text(&o).contains(&format!("task {id}: what claimed it is gone")),
        "{}",
        text(&o)
    );

    let t = task_json(&e, &id);
    assert_eq!(t["status"], "failed", "{t}");
    let result = t["result"].as_str().unwrap();
    assert!(
        result.contains("is gone") && result.contains("seat 'b' can claim it again"),
        "{t}"
    );
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains(&format!("Task {id} (write it) failed")),
        "{inbox}"
    );
}

#[cfg(unix)]
#[test]
fn a_task_taken_with_next_is_released_with_its_session_too() {
    let e = team_env();
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "b", "title": "write it"}),
    );
    let id = task_id(&said);
    let session = e.session("b", serde_json::json!({"action": "next"}), &[]);
    assert!(session.text().contains(&id), "{}", session.text());
    assert_eq!(task_json(&e, &id)["status"], "claimed");
    session.end();
    assert_eq!(task_json(&e, &id)["status"], "failed");
}

#[cfg(unix)]
#[test]
fn a_resumed_session_takes_back_the_task_it_lost() {
    let e = team_env();
    let (id, session) = e.claimed_by_a_session("*");
    session.end();
    assert_eq!(task_json(&e, &id)["status"], "failed");
    e.tool("a", "inbox", serde_json::json!({}));

    // Saying it is done is not enough: it has to be claimed again, and the answer says so.
    let done = serde_json::json!({"action": "done", "id": id, "result": "written"});
    let (said, err) = e.tool("b", "task", done.clone());
    assert!(
        err && said.contains(r#"claim it again (task action "claim")"#),
        "{said}"
    );
    let (mine, _) = e.tool("b", "task", serde_json::json!({"action": "list"}));
    assert!(mine.contains(&id), "{mine}");
    // No other seat takes it over.
    let claim = serde_json::json!({"action": "claim", "id": id});
    let (said, err) = e.tool("a", "task", claim.clone());
    assert!(err && said.contains("is failed, not open"), "{said}");

    let again = e.session("b", claim, &[]);
    assert!(again.text().starts_with("Claimed:"), "{}", again.text());
    let t = task_json(&e, &id);
    assert_eq!(t["status"], "claimed", "{t}");
    assert!(t["result"].is_null(), "{t}");
    let (inbox, _) = e.tool("a", "inbox", serde_json::json!({}));
    assert!(
        inbox.contains(&format!("Task {id} (write it) is claimed again")),
        "{inbox}"
    );
    let (said, err) = e.tool("b", "task", done);
    assert!(!err, "{said}");
    drop(again);
}

#[cfg(unix)]
#[test]
fn a_resumed_session_may_claim_or_finish_before_anyone_looked() {
    let e = team_env();
    let (id, session) = e.claimed_by_a_session("b");
    session.end();
    let claim = serde_json::json!({"action": "claim", "id": id});
    let again = e.session("b", claim, &[]);
    assert!(again.text().starts_with("Claimed:"), "{}", again.text());
    assert_eq!(task_json(&e, &id)["status"], "claimed");

    let (id, session) = e.claimed_by_a_session("b");
    session.end();
    let done = serde_json::json!({"action": "done", "id": id, "result": "written"});
    let (said, err) = e.tool("b", "task", done);
    assert!(!err, "{said}");
    drop(again);
}

#[cfg(unix)]
#[test]
fn only_a_lost_claim_can_be_taken_back() {
    let e = team_env();
    let claim = |id: &str| serde_json::json!({"action": "claim", "id": id});
    // Whoever sent it decides: reopened and cancelled, it is not the old owner's any more.
    let (id, session) = e.claimed_by_a_session("b");
    session.end();
    assert_eq!(task_json(&e, &id)["status"], "failed");
    for action in ["reopen", "cancel"] {
        let (said, err) = e.tool("a", "task", serde_json::json!({"action": action, "id": id}));
        assert!(!err, "{said}");
    }
    let (said, err) = e.tool("b", "task", claim(&id));
    assert!(err && said.contains("is cancelled, not open"), "{said}");

    // A task the seat itself gave up stays failed.
    let (id, session) = e.claimed_by_a_session("b");
    let fail = serde_json::json!({"action": "fail", "id": id, "result": "can't"});
    let (said, err) = e.tool("b", "task", fail);
    assert!(!err, "{said}");
    session.end();
    let (said, err) = e.tool("b", "task", claim(&id));
    assert!(err && said.contains("is failed, not open"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_claim_made_while_processes_cannot_be_listed_records_nobody() {
    let e = team_env();
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "b", "title": "write it"}),
    );
    let id = task_id(&said);
    let session = e.session(
        "b",
        serde_json::json!({"action": "claim", "id": id}),
        &[("SEATWISE_PS_UNREADABLE", "1")],
    );
    assert!(session.text().starts_with("Claimed:"), "{}", session.text());
    session.end();
    // Nobody was recorded (the file, read as it is: reading the board would settle it).
    let t: serde_json::Value =
        serde_json::from_str(&read(&e.home.join(format!("data/team/tasks/{id}.json")))).unwrap();
    assert_eq!(t["status"], "claimed", "{t}");
    assert!(t["held_by"].is_null(), "{t}");
    // With the tool server gone too, nothing is left to finish it.
    assert_eq!(task_json(&e, &id)["status"], "failed");
}

#[cfg(unix)]
#[test]
fn vault_values_follow_the_seat_the_project_and_its_environment() {
    let e = team_env();
    let server = e.home.join("fake-server");
    executable(&server, "#!/bin/sh\necho \"T=$T R=$*\"\n");
    let cfg = read(&e.config).replace(
        "path = \"~/proj-b\"\n        owner = \"b\"",
        "path = \"~/proj-b\"\n        owner = \"b\"\n        env = \"production\"",
    );
    assert!(cfg.contains("env = \"production\""), "the fixture changed");
    fs::write(
        &e.config,
        format!(
            "{cfg}\n[vault.TOKEN]\ngrant = [\"dev\"]\n[vault.tools]\nkind = \"connector\"\ncommand = \"{}\"\nargs = [\"${{REGION}}\"]\nenv = {{ T = \"${{TOKEN}}\" }}\ngrant = [\"dev\"]\n",
            server.display()
        ),
    )
    .unwrap();
    let piped = |args: &[&str], input: &str| {
        use std::io::Write;
        let mut child = e
            .seat("", args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
        child.wait_with_output().unwrap()
    };
    ok(&piped(&["vault", "set", "TOKEN"], "shared"));
    // A scope by its readable name: seat, project and environment. It is made on first use.
    let set = piped(
        &["vault", "set", "TOKEN", "--scope", "b:proj-b:production"],
        "prod",
    );
    ok(&set);
    assert!(text(&set).contains("b:proj-b:production"), "{}", text(&set));
    ok(&e
        .seat(
            "",
            &[
                "vault",
                "set",
                "REGION",
                "--scope",
                "*:*:production",
                "--value",
                "eu-prod",
            ],
        )
        .output()
        .unwrap());
    let written = read(&e.config);
    let refs: Vec<&str> = written
        .lines()
        .filter_map(|l| l.trim().strip_prefix("ref = \""))
        .collect();
    assert_eq!(refs.len(), 2, "one internal reference per scope: {written}");
    assert!(
        refs.iter().all(|r| r.len() <= 7 && r.starts_with('#')),
        "{refs:?}"
    );
    assert_ne!(refs[0], refs[1]);
    assert!(
        !written.contains("prod\n") || !written.contains("\"prod\""),
        "a secret stays out"
    );
    // Setting it again reuses the scope.
    ok(&piped(
        &["vault", "set", "TOKEN", "--scope", "b:proj-b:production"],
        "prod2",
    ));
    assert_eq!(read(&e.config).matches("ref = \"#").count(), 2);
    let list = e.seat("", &["vault", "list"]).output().unwrap();
    assert!(
        text(&list).contains("b:proj-b:production"),
        "{}",
        text(&list)
    );

    // In the project, the most specific value wins; elsewhere the seat's own or the shared one.
    let run = |dir: &str| {
        text(
            &e.seat(dir, &["vault", "run", "tools", "--seat", "b"])
                .output()
                .unwrap(),
        )
        .trim()
        .to_string()
    };
    assert_eq!(run("proj-b"), "T=prod2 R=eu-prod");
    assert_eq!(run(""), "T=shared R=us");

    // Revealing a secret is for the person at the keyboard.
    let shown = e
        .seat(
            "",
            &["vault", "reveal", "TOKEN", "--scope", "b:proj-b:production"],
        )
        .output()
        .unwrap();
    assert_eq!(text(&shown).trim(), "prod2");
    let agent = e
        .seat("", &["vault", "reveal", "TOKEN"])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap();
    assert!(
        !agent.status.success() && !text(&agent).contains("shared"),
        "{}",
        text(&agent)
    );

    // A .env comes in: secrets by default, placeholders when asked.
    fs::write(
        e.home.join("in.env"),
        "# from the old host\nexport API_URL=\"https://api\"\nDB_PASS='p w'\n\nEMPTY=\n",
    )
    .unwrap();
    let imp = e
        .seat(
            "",
            &[
                "vault",
                "import",
                "in.env",
                "--scope",
                "b:proj-b:production",
                "--grant",
                "dev",
            ],
        )
        .output()
        .unwrap();
    ok(&imp);
    assert!(
        text(&imp).contains("imported 2") && text(&imp).contains("skipped EMPTY"),
        "{}",
        text(&imp)
    );
    let secret = e
        .seat("", &["vault", "set", "API_URL", "--value", "x"])
        .output()
        .unwrap();
    assert!(
        text(&secret).contains("command line"),
        "imported as a secret: {}",
        text(&secret)
    );
    let after = read(&e.config);
    assert!(!after.contains("p w"), "{after}");

    // Pulling writes the project's .env.local: placeholders only, unless --all, which needs it ignored by git.
    let pull = e.seat("proj-b", &["vault", "pull"]).output().unwrap();
    ok(&pull);
    let local = read(&e.home.join("proj-b/.env.local"));
    assert!(local.contains("REGION=eu-prod"), "{local}");
    assert!(
        !local.contains("prod2") && !local.contains("p w"),
        "{local}"
    );
    let all = e
        .seat("proj-b", &["vault", "pull", "--all"])
        .output()
        .unwrap();
    assert!(
        !all.status.success() && text(&all).contains("ignore"),
        "{}",
        text(&all)
    );
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(e.home.join("proj-b"))
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    ok(&e
        .seat("proj-b", &["vault", "pull", "--all"])
        .output()
        .unwrap());
    let local = read(&e.home.join("proj-b/.env.local"));
    assert!(
        local.contains("TOKEN=prod2") && local.contains("DB_PASS=\"p w\""),
        "{local}"
    );
    let agent = e
        .seat("proj-b", &["vault", "pull", "--all"])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap();
    assert!(!agent.status.success(), "{}", text(&agent));
}

#[test]
fn unlinking_a_project_or_removing_a_seat_takes_its_vault_scopes_along() {
    let e = team_env();
    for scope in ["b:*:*", "*:proj-a:*", "*:*:production"] {
        ok(&e
            .seat(
                "",
                &["vault", "set", "REGION", "--scope", scope, "--value", scope],
            )
            .output()
            .unwrap());
    }
    assert_eq!(read(&e.config).matches("[[scope]]").count(), 3);
    ok(&e
        .seat("", &["unlink", &p(&e.home.join("proj-a"))])
        .output()
        .unwrap());
    let after = read(&e.config);
    assert_eq!(after.matches("[[scope]]").count(), 2, "{after}");
    assert!(!after.contains("*:proj-a:*"), "its value went too: {after}");
    ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    let after = read(&e.config);
    assert_eq!(after.matches("[[scope]]").count(), 1, "{after}");
    assert!(
        after.contains("*:*:production") && !after.contains("b:*:*"),
        "{after}"
    );
    ok(&e.seat("", &["vault", "list"]).output().unwrap());
}

#[test]
fn every_org_template_sets_up_a_team_the_config_accepts() {
    let e = setup_with("");
    let roles_of = |shape: &str| -> String {
        let r = e
            .seat("", &["team", "init", "--shape", shape])
            .output()
            .unwrap();
        text(&r)
    };
    for (shape, roles) in [
        ("functional", &["head", "backend", "frontend", "qa"][..]),
        ("divisional", &["head", "product-a", "product-b"]),
        ("hub", &["lead", "team"]),
        ("pipeline", &["plan", "build", "review"]),
        ("topologies", &["lead", "stream", "platform", "enabling"]),
        ("matrix", &["lead", "squad-a", "squad-b"]),
        ("flat", &["frontend", "backend", "qa"]),
    ] {
        let shown = roles_of(shape);
        for r in roles {
            assert!(shown.contains(&format!("[role.{r}]")), "{shape}: {shown}");
        }
    }
    // Team Topologies: a stream-aligned team asks the platform as a service and hears its changes; the enabling
    // team only advises.
    let r = e
        .seat("", &["team", "init", "--shape", "topologies", "--yes"])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", text(&r));
    let cfg: toml::Value = toml::from_str(&read(&e.config)).unwrap();
    let rules = cfg["rule"].as_array().unwrap();
    let allows = |from: &str, to: &str| -> Vec<String> {
        rules
            .iter()
            .filter(|r| r["from"].as_str() == Some(from) && r["to"].as_str() == Some(to))
            .flat_map(|r| {
                r["allow"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_string())
            })
            .collect()
    };
    assert_eq!(allows("stream", "platform"), ["message", "task"]);
    assert!(
        allows("platform", "stream").is_empty(),
        "no task back to the consumer"
    );
    assert_eq!(allows("enabling", "stream"), ["message"]);
    assert_eq!(allows("platform", "#platform-changes"), ["message"]);
    assert!(
        cfg["role"]["stream"]["topics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t.as_str() == Some("platform-changes")),
        "{cfg}"
    );
    // The old names still work, and a wrong one lists them all.
    assert!(roles_of("chain").contains("[role.plan]"));
    let r = e
        .seat("", &["team", "init", "--shape", "spotify"])
        .output()
        .unwrap();
    assert!(
        text(&r).contains("topologies") && text(&r).contains("matrix"),
        "{}",
        text(&r)
    );
}

/// A Kuayle instance in a thread: the issue, label, team and status endpoints seatwise uses, kept in memory.
#[cfg(unix)]
struct FakeKuayle {
    url: String,
    state: std::sync::Arc<std::sync::Mutex<serde_json::Value>>,
}

#[cfg(unix)]
impl FakeKuayle {
    fn start() -> Self {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = std::sync::Arc::new(std::sync::Mutex::new(serde_json::json!({
            "issues": [], "labels": [], "comments": [], "next": 1
        })));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, target) = (
                    parts.next().unwrap_or("").to_string(),
                    parts.next().unwrap_or("").to_string(),
                );
                let (mut len, mut auth) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap_or((h, ""));
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => len = v.trim().parse().unwrap_or(0),
                        "authorization" => auth = v.trim().to_string(),
                        _ => {}
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let (code, reply) = if auth != "Bearer kuayle_pat_test" {
                    (
                        401,
                        serde_json::json!({"error": {"code": "UNAUTHORIZED", "message": "no"}}),
                    )
                } else {
                    Self::answer(&mut shared.lock().unwrap(), &method, &target, &body)
                };
                let text = reply.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        FakeKuayle { url, state }
    }

    fn status(category: &str) -> serde_json::Value {
        serde_json::json!({"id": format!("st-{category}"), "name": category, "category": category, "color": null, "position": 0})
    }

    /// [`Self::done`], with the answer of the requests in `lost` not getting through, each once.
    fn answer(
        s: &mut serde_json::Value,
        method: &str,
        target: &str,
        body: &serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let asked = format!(
            "{method} {}",
            target.trim_start_matches("/api/workspaces/w")
        );
        let reply = Self::done(s, method, target, body);
        if let Some(lost) = s["lost"].as_array_mut()
            && let Some(n) = lost.iter().position(|f| *f == *asked)
        {
            lost.remove(n);
            return (
                502,
                serde_json::json!({"error": {"code": "GATEWAY", "message": "no answer"}}),
            );
        }
        reply
    }

    fn done(
        s: &mut serde_json::Value,
        method: &str,
        target: &str,
        body: &serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let path = target.split('?').next().unwrap_or("");
        let base = "/api/workspaces/w";
        let rest = path.strip_prefix(base).unwrap_or("");
        // Requests a test wants to fail, each once.
        let asked = format!("{method} {rest}");
        if let Some(fail) = s["fail"].as_array_mut()
            && let Some(n) = fail.iter().position(|f| *f == *asked)
        {
            fail.remove(n);
            return (
                500,
                serde_json::json!({"error": {"code": "INTERNAL", "message": "down"}}),
            );
        }
        let label_names = |s: &serde_json::Value, ids: &serde_json::Value| -> serde_json::Value {
            let ids: Vec<&str> = ids
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            serde_json::Value::Array(
                s["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|l| ids.contains(&l["id"].as_str().unwrap()))
                    .cloned()
                    .collect(),
            )
        };
        match (method, rest) {
            ("GET", "/teams") => (
                200,
                serde_json::json!([{"id": "team-1", "key": "SW", "name": "Seats"}]),
            ),
            ("GET", "/teams/team-1/statuses") => (
                200,
                serde_json::Value::Array(
                    ["backlog", "unstarted", "started", "completed", "cancelled"]
                        .iter()
                        .map(|c| {
                            let mut v = Self::status(c);
                            v["team_id"] = "team-1".into();
                            v
                        })
                        .collect(),
                ),
            ),
            ("GET", "/labels") => (200, s["labels"].clone()),
            ("POST", "/labels") => {
                let l = serde_json::json!({"id": format!("lb-{}", body["name"].as_str().unwrap()), "name": body["name"]});
                s["labels"].as_array_mut().unwrap().push(l.clone());
                (201, l)
            }
            ("GET", "/issues") if s["odd_list"] == true => {
                (200, serde_json::json!({"data": s["issues"]}))
            }
            ("GET", "/issues") => (
                200,
                serde_json::json!({"data": s["issues"], "has_more": false, "page": 1, "per_page": 100, "total_count": s["issues"].as_array().unwrap().len()}),
            ),
            ("POST", "/issues") => {
                let n = s["next"].as_u64().unwrap();
                s["next"] = (n + 1).into();
                let category = body["status_id"]
                    .as_str()
                    .unwrap_or("st-unstarted")
                    .trim_start_matches("st-")
                    .to_string();
                let issue = serde_json::json!({
                    "id": format!("i-{n}"), "identifier": format!("SW-{n}"), "title": body["title"],
                    "description": body["description"], "team_id": "team-1",
                    "status_info": Self::status(&category), "labels": label_names(s, &body["label_ids"]),
                    "created_at": "2026-12-09T10:00:00Z", "updated_at": "2026-12-09T10:00:00Z"
                });
                s["issues"].as_array_mut().unwrap().push(issue.clone());
                (201, issue)
            }
            ("PATCH", r) if r.starts_with("/issues/") => {
                let id = r.trim_start_matches("/issues/").to_string();
                let labels =
                    (!body["label_ids"].is_null()).then(|| label_names(s, &body["label_ids"]));
                let Some(i) = s["issues"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|i| i["identifier"] == id)
                else {
                    return (
                        404,
                        serde_json::json!({"error": {"code": "NOT_FOUND", "message": "no"}}),
                    );
                };
                if let Some(st) = body["status_id"].as_str() {
                    i["status_info"] = Self::status(st.trim_start_matches("st-"));
                }
                for k in ["title", "description"] {
                    if !body[k].is_null() {
                        i[k] = body[k].clone();
                    }
                }
                if let Some(l) = labels {
                    i["labels"] = l;
                }
                (200, i.clone())
            }
            ("GET", r) if r.ends_with("/comments") => {
                if s["no_comments_scope"] == true {
                    return (
                        403,
                        serde_json::json!({"error": {"code": "FORBIDDEN", "message": "scope"}}),
                    );
                }
                let on: Vec<_> = s["comments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|c| c["on"] == r)
                    // The server may hand the text back as its editor's HTML.
                    .map(|c| serde_json::json!({"id": "c", "body": format!("<p>{}</p>", c["body"].as_str().unwrap()), "replies": []}))
                    .collect();
                (200, serde_json::Value::Array(on))
            }
            ("POST", r) if r.ends_with("/comments") => {
                s["comments"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({"on": r, "body": body["body"]}));
                (201, serde_json::json!({"id": "c-1"}))
            }
            _ => (
                404,
                serde_json::json!({"error": {"code": "NOT_FOUND", "message": target}}),
            ),
        }
    }

    fn issue(&self, id: &str) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        s["issues"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["identifier"] == id)
            .cloned()
            .unwrap_or_default()
    }

    fn labels_of(&self, id: &str) -> Vec<String> {
        self.issue(id)["labels"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|l| l["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A team whose task store is Kuayle at `https://127.0.0.1:{port}`, its token in the vault.
#[cfg(unix)]
fn https_kuayle_env(port: u16, token: &str) -> Env {
    let e = team_env();
    let cfg = read(&e.config);
    fs::write(
        &e.config,
        format!(
            "[tasks]\nstore = \"kuayle\"\nurl = \"https://127.0.0.1:{port}\"\nworkspace = \"w\"\nteam = \"SW\"\ntoken = \"KUAYLE_TOKEN\"\n{cfg}\n[vault.KUAYLE_TOKEN]\n"
        ),
    )
    .unwrap();
    {
        use std::io::Write;
        let mut child = e
            .seat("", &["vault", "set", "KUAYLE_TOKEN"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
        ok(&child.wait_with_output().unwrap());
    }
    e
}

#[cfg(unix)]
#[test]
fn an_https_task_store_gets_a_tls_handshake_and_never_the_token_in_the_clear() {
    // Whatever crypto library ureq brings, an https URL starts with a TLS handshake: a peer that isn't a TLS server sees
    // a ClientHello and nothing else, and seatwise says it can't reach the store instead of crashing.
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut head = [0u8; 5];
        s.read_exact(&mut head).unwrap();
        let mut rest = vec![0u8; usize::from(u16::from_be_bytes([head[3], head[4]]))];
        s.read_exact(&mut rest).unwrap();
        [head.to_vec(), rest].concat()
        // Dropping the socket and the listener hangs up on the handshake and refuses any retry.
    });
    let token = "kuayle_pat_never_in_the_clear";
    let e = https_kuayle_env(port, token);

    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build it", "body": "make"}),
    );
    assert!(err, "{said}");
    assert!(
        said.contains(&format!("https://127.0.0.1:{port} can't be reached")),
        "{said}"
    );
    assert!(
        !said.contains(token) && !said.contains("panicked"),
        "{said}"
    );

    let hello = peer.join().unwrap();
    assert_eq!(hello[0], 0x16, "not a TLS handshake record: {hello:02x?}");
    assert_eq!(hello[1], 0x03, "not TLS: {hello:02x?}");
    assert_eq!(hello[5], 0x01, "not a ClientHello: {hello:02x?}");
    for secret in [token.as_bytes(), b"Authorization", b"Bearer"] {
        assert!(
            !hello.windows(secret.len()).any(|w| w == secret),
            "the handshake carried {}",
            String::from_utf8_lossy(secret)
        );
    }
}

#[cfg(unix)]
#[test]
fn an_https_task_store_with_an_untrusted_certificate_is_refused_before_the_token_is_sent() {
    // A real TLS server whose certificate is right for 127.0.0.1 and valid until 9999, but signed by nobody a client
    // trusts. Only the trust is wrong, so the client must refuse it for that reason, and never send the request.
    // tests/data/untrusted-127.0.0.1.pem holds that certificate and its key; the key protects nothing.
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::io::Read;
    let pem: &[u8] = include_bytes!("data/untrusted-127.0.0.1.pem");
    let certs = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(pem).unwrap();
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut conn = rustls::ServerConnection::new(config).unwrap();
        while conn.is_handshaking() {
            if let Err(e) = conn.complete_io(&mut s) {
                return Err(e.to_string());
            }
        }
        // The client accepted the certificate: keep what it sends, to show what leaked.
        let mut plain = Vec::new();
        let _ = conn.complete_io(&mut s);
        let _ = conn.reader().read_to_end(&mut plain);
        Ok(String::from_utf8_lossy(&plain).into_owned())
    });
    let token = "kuayle_pat_never_past_a_bad_certificate";
    let e = https_kuayle_env(port, token);

    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build it", "body": "make"}),
    );
    assert!(err, "{said}");
    // The reason is the issuer, not the name, the dates or the connection.
    assert!(
        said.contains(&format!(
            "https://127.0.0.1:{port} can't be reached: io: invalid peer certificate: UnknownIssuer"
        )),
        "{said}"
    );
    assert!(
        !said.contains(token) && !said.contains("panicked"),
        "{said}"
    );

    // The client hangs up during the handshake, so not a byte of the request reaches the server.
    if let Ok(plain) = server.join().unwrap() {
        panic!("the client trusted an unknown certificate and sent: {plain}");
    }
}

#[cfg(unix)]
#[test]
fn with_kuayle_configured_tasks_are_its_issues() {
    let kuayle = FakeKuayle::start();
    let e = team_env();
    let cfg = read(&e.config);
    fs::write(
        &e.config,
        format!(
            "[tasks]\nstore = \"kuayle\"\nurl = \"{}\"\nworkspace = \"w\"\nteam = \"SW\"\ntoken = \"KUAYLE_TOKEN\"\n{cfg}\n[vault.KUAYLE_TOKEN]\n",
            kuayle.url
        ),
    )
    .unwrap();
    {
        use std::io::Write;
        let mut child = e
            .seat("", &["vault", "set", "KUAYLE_TOKEN"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "kuayle_pat_test").unwrap();
        ok(&child.wait_with_output().unwrap());
    }

    // A new task is an issue, addressed by a label.
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build it", "body": "make"}),
    );
    assert!(!err, "{said}");
    let first = task_id(&said);
    let issue = kuayle.issue("SW-1");
    assert_eq!(issue["title"], "build it", "{issue}");
    assert_eq!(issue["status_info"]["category"], "unstarted");
    assert!(
        kuayle.labels_of("SW-1").contains(&"to:dev".to_string()),
        "{issue}"
    );

    // Claiming starts it and names the seat; finishing completes it with the result as a comment.
    let (claimed, _) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(claimed.contains(&first), "{claimed}");
    assert_eq!(kuayle.issue("SW-1")["status_info"]["category"], "started");
    assert!(kuayle.labels_of("SW-1").contains(&"seat:b".to_string()));
    let (done, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "done", "id": first, "result": "built in out/"}),
    );
    assert!(!err, "{done}");
    assert_eq!(kuayle.issue("SW-1")["status_info"]["category"], "completed");
    let comments = kuayle.state.lock().unwrap()["comments"].to_string();
    assert!(comments.contains("built in out/"), "{comments}");

    // An issue people made in Kuayle is a task for the seats, by its identifier.
    {
        let mut s = kuayle.state.lock().unwrap();
        let dev = serde_json::json!({"id": "lb-to:dev", "name": "to:dev"});
        s["issues"].as_array_mut().unwrap().push(serde_json::json!({
            "id": "i-9", "identifier": "SW-9", "title": "from the board", "description": "people wrote it",
            "team_id": "team-1", "status_info": FakeKuayle::status("unstarted"), "labels": [dev],
            "created_at": "2026-12-09T11:00:00Z", "updated_at": "2026-12-09T11:00:00Z"
        }));
    }
    let t = task_json(&e, "SW-9");
    assert_eq!(t["status"], "open", "{t}");
    assert_eq!(t["to"], "dev", "{t}");
    let (claimed, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": "SW-9"}),
    );
    assert!(!err, "{claimed}");
    assert_eq!(kuayle.issue("SW-9")["status_info"]["category"], "started");

    // Kuayle holds the truth: a status changed there is the task's.
    {
        let mut s = kuayle.state.lock().unwrap();
        let i = s["issues"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|i| i["identifier"] == "SW-9")
            .unwrap();
        i["status_info"] = FakeKuayle::status("cancelled");
    }
    assert_eq!(task_json(&e, "SW-9")["status"], "cancelled");

    // Kuayle out of reach is said, never an empty board.
    let down = read(&e.config).replace(&kuayle.url, "http://127.0.0.1:9");
    fs::write(&e.config, down).unwrap();
    let out = e.seat("", &["team", "tasks"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("Kuayle"),
        "{}",
        text(&out)
    );
}

/// A Homebrew with Claude Code `version` from `cask`, as it lies on disk. The fake `brew` logs what it is asked and
/// upgrades to 2.0.0; like the real one it then cleans up, unless it is told not to. `program` is what the upgraded
/// `claude` runs.
#[cfg(unix)]
fn homebrew(e: &Env, cask: &str, version: &str, program: &str) {
    use std::os::unix::fs::symlink;
    let prefix = e.home.join("brew");
    let kept = prefix.join("Caskroom").join(cask).join(version);
    fs::create_dir_all(&kept).unwrap();
    fs::create_dir_all(prefix.join("bin")).unwrap();
    fs::create_dir_all(prefix.join("cache")).unwrap();
    fs::write(prefix.join("cache/old-claude"), "x").unwrap();
    fs::write(prefix.join("cache/other"), "x").unwrap();
    executable(
        &kept.join("claude"),
        format!("#!/bin/sh\necho '{version} (Claude Code)'\n"),
    );
    symlink(kept.join("claude"), prefix.join("bin/claude")).unwrap();
    executable(
        &prefix.join("new-claude"),
        format!("#!/bin/sh\n{program}\n"),
    );
    executable(
        &prefix.join("bin/brew"),
        format!(
            r#"#!/bin/sh
P='{prefix}'
echo "$* autoupdate=$HOMEBREW_NO_AUTO_UPDATE" >> "$P/log"
case "$*" in
info*) echo "{{\"casks\":[{{\"version\":\"2.0.0\",\"pinned\":$(cat "$P/pinned" 2>/dev/null || echo false)}}]}}" ;;
upgrade*)
  mkdir -p "$P/Caskroom/{cask}/2.0.0"
  mv "$P/new-claude" "$P/Caskroom/{cask}/2.0.0/claude"
  ln -sf "$P/Caskroom/{cask}/2.0.0/claude" "$P/bin/claude"
  rm -rf "$P/Caskroom/{cask}/{version}"
  [ -n "$HOMEBREW_NO_INSTALL_CLEANUP" ] || rm "$P/cache/old-claude" ;;
esac
"#,
            prefix = prefix.display()
        ),
    );
}

/// `seat` with only `bin` (below the home folder) and the system's own folders on PATH, and no Claude Code override.
#[cfg(unix)]
fn with_path(e: &Env, bin: &str, args: &[&str]) -> Command {
    let mut cmd = e.seat("", args);
    cmd.env_remove("SEATWISE_CLAUDE").env(
        "PATH",
        format!("{}:/usr/bin:/bin", e.home.join(bin).display()),
    );
    cmd
}

/// Every path below `dir`, with what a file holds: what a plan must leave as it was.
#[cfg(unix)]
fn everything(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for f in fs::read_dir(d).unwrap() {
            let p = f.unwrap().path();
            if p.is_dir() && !p.is_symlink() {
                dirs.push(p.clone());
                found.push((p, Vec::new()));
            } else {
                let text = fs::read(&p).unwrap_or_default();
                found.push((p, text));
            }
        }
    }
    found.sort();
    found
}

#[cfg(unix)]
#[test]
fn update_only_says_what_it_would_do_without_yes() {
    let e = setup_with("");
    homebrew(
        &e,
        "claude-code@latest",
        "1.0.0",
        "echo '2.0.0 (Claude Code)'",
    );
    fake_desktop(&e);
    fs::write(e.home.join("brew/log"), "").unwrap();
    let before = everything(&e.home);
    let t = ok(&with_path(&e, "brew/bin", &["update"]).output().unwrap());
    assert!(
        t.contains("1.0.0") && t.contains("2.0.0") && t.contains("Homebrew"),
        "{t}"
    );
    assert!(
        t.contains("Claude desktop app") && t.contains("seat desktop --update"),
        "{t}"
    );
    assert!(
        t.contains("nothing done") && t.contains("seat update --yes"),
        "{t}"
    );
    let log = fs::read_to_string(e.home.join("brew/log")).unwrap();
    for line in log.lines() {
        assert!(line.starts_with("info"), "{log}");
        assert!(
            line.ends_with("autoupdate=1"),
            "a plan doesn't refresh Homebrew: {log}"
        );
    }
    fs::write(e.home.join("brew/log"), "").unwrap();
    let after = everything(&e.home);
    let names = |v: &[(PathBuf, Vec<u8>)]| v.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    assert_eq!(names(&before), names(&after), "no file comes or goes");
    assert!(before == after, "no file changes");
}

#[cfg(unix)]
#[test]
fn update_upgrades_claude_code_and_leaves_the_clean_up_to_homebrew() {
    let e = setup_with("");
    homebrew(
        &e,
        "claude-code@latest",
        "1.0.0",
        "echo '2.0.0 (Claude Code)'",
    );
    // GitHub's Macs set it.
    let t = ok(&with_path(&e, "brew/bin", &["update", "--yes"])
        .env_remove("HOMEBREW_NO_INSTALL_CLEANUP")
        .output()
        .unwrap());
    assert!(t.contains("updated from 1.0.0 to 2.0.0"), "{t}");
    let cache = e.home.join("brew/cache");
    assert!(!cache.join("old-claude").exists(), "Homebrew cleaned up");
    assert!(cache.join("other").exists());
    let log = fs::read_to_string(e.home.join("brew/log")).unwrap();
    assert!(log.contains("upgrade --cask claude-code@latest"), "{log}");
    assert!(
        !log.contains("cleanup") && !log.contains("--cache"),
        "{log}"
    );

    // Again, nothing newer: neither the plan nor the update claims more than it saw.
    let t = ok(&with_path(&e, "brew/bin", &["update"]).output().unwrap());
    assert!(t.contains("up to date"), "{t}");
}

#[cfg(unix)]
#[test]
fn update_keeps_downloads_when_the_users_homebrew_does() {
    let e = setup_with("");
    homebrew(&e, "claude-code", "1.0.0", "echo '2.0.0 (Claude Code)'");
    let t = ok(&with_path(&e, "brew/bin", &["update", "--yes"])
        .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
        .output()
        .unwrap());
    assert!(t.contains("updated from 1.0.0 to 2.0.0"), "{t}");
    assert!(e.home.join("brew/cache/old-claude").exists());
}

#[cfg(unix)]
#[test]
fn update_leaves_a_pinned_cask_alone() {
    let e = setup_with("");
    homebrew(&e, "claude-code", "1.0.0", "echo '2.0.0 (Claude Code)'");
    fs::write(e.home.join("brew/pinned"), "true").unwrap();
    for args in [&["update"][..], &["update", "--yes"]] {
        let t = ok(&with_path(&e, "brew/bin", args).output().unwrap());
        assert!(t.contains("pinned"), "{t}");
        assert!(!t.contains("2.0.0"), "{t}");
    }
    let log = fs::read_to_string(e.home.join("brew/log")).unwrap();
    assert!(!log.contains("upgrade"), "{log}");
}

/// Seat `a` has a desktop app of version 1.2.3, not running.
#[cfg(unix)]
fn fake_desktop(e: &Env) {
    let app = e.home.join("Claude.app/Contents");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>1.2.3</string></dict>",
    )
    .unwrap();
    let config = fs::read_to_string(&e.config).unwrap().replace(
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\n[seat.desktop]\napp = \"~/Claude.app\"",
    );
    fs::write(&e.config, config).unwrap();
}

#[cfg(unix)]
#[test]
fn update_leaves_the_desktop_app_to_its_own_command_and_says_what_failed() {
    let e = setup_with("");
    fake_desktop(&e);
    homebrew(&e, "claude-code", "1.0.0", "exit 1");
    // Quitting and starting a seat's window brings that seat in line, which can write over copied skills.
    let ps = e.home.join("ps.txt");
    fs::write(
        &ps,
        format!(
            "9\tSun Nov 22 23:00:00 2026\t{}/Contents/MacOS/Claude --user-data-dir={}\t\n",
            e.home.join("Claude.app").display(),
            e.home
                .join("Library/Application Support/Claude-a")
                .display()
        ),
    )
    .unwrap();
    let out = with_path(&e, "brew/bin", &["update", "--yes"])
        .env("SEATWISE_DESKTOP_PS", &ps)
        .env("SEATWISE_OPEN", &e.fake_claude)
        .env("SEATWISE_KILL", &e.fake_claude)
        .output()
        .unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(t.contains("didn't start"), "{t}");
    assert!(
        t.contains("Claude desktop app 1.2.3\n  left alone") && t.contains("seat desktop --update"),
        "{t}"
    );
    assert!(!t.contains("ARGS="), "nothing was quit or opened: {t}");
    let t = ok(&with_path(&e, "none", &["update"]).output().unwrap());
    assert!(
        t.contains("1.2.3\n  left alone"),
        "without a failure too: {t}"
    );
}

#[cfg(unix)]
#[test]
fn update_is_refused_from_a_session_and_never_runs_an_unknown_install() {
    let e = setup_with("");
    homebrew(&e, "claude-code", "1.0.0", "echo '2.0.0 (Claude Code)'");
    let out = with_path(&e, "brew/bin", &["update", "--yes"])
        .env("SEATWISE_SEAT", "a")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(!e.home.join("brew/log").exists());

    // Neither Homebrew's, npm's nor the native installer's: a wrapper does whatever it does when it is run, with
    // `--version` too.
    fs::create_dir_all(e.home.join("own")).unwrap();
    executable(
        &e.home.join("own/claude"),
        "#!/bin/sh\necho \"$*\" >> \"$0.log\"\necho '1.0.0 (Claude Code)'\n",
    );
    for args in [&["update"][..], &["update", "--yes"]] {
        let t = ok(&with_path(&e, "own", args).output().unwrap());
        assert!(t.contains("the way it was installed"), "{t}");
    }
    assert!(!e.home.join("own/claude.log").exists(), "it was run");

    // The same below a folder that only looks like the native installer's: its programs are named by version.
    let like = e.home.join("like/share/claude/versions");
    fs::create_dir_all(&like).unwrap();
    fs::rename(e.home.join("own/claude"), like.join("backup")).unwrap();
    std::os::unix::fs::symlink(like.join("backup"), e.home.join("own/claude")).unwrap();
    let t = ok(&with_path(&e, "own", &["update"]).output().unwrap());
    assert!(t.contains("the way it was installed"), "{t}");
    assert!(!e.home.join("own/claude.log").exists(), "it was run");
}

/// Claude Code 1.0.0 from Anthropic's installer; `claude update` notes its config folder in `ran` and moves to `to`.
#[cfg(unix)]
fn native(e: &Env, from: &str, to: &str) {
    let versions = e.home.join(".local/share/claude/versions");
    fs::create_dir_all(&versions).unwrap();
    fs::create_dir_all(e.home.join(".local/bin")).unwrap();
    let state = e.home.join("native");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("now"), from).unwrap();
    executable(
        &versions.join(from),
        format!(
            "#!/bin/sh\nD='{}'\nif [ \"$1\" = update ]; then echo \"$CLAUDE_CONFIG_DIR\" > \"$D/ran\"; echo {to} > \"$D/now\"; exit 0; fi\n\
             echo \"$(cat \"$D/now\") (Claude Code)\"\n",
            state.display()
        ),
    );
    std::os::unix::fs::symlink(versions.join(from), e.home.join(".local/bin/claude")).unwrap();
}

#[cfg(unix)]
#[test]
fn update_runs_the_native_installers_own_update_on_a_seats_config() {
    let e = setup_with("");
    native(&e, "1.0.0", "2.0.0");
    let t = ok(&with_path(&e, ".local/bin", &["update", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("updated from 1.0.0 to 2.0.0"), "{t}");
    // Without a seat's folder `claude update` would read, and make, ~/.claude.
    let ran = fs::read_to_string(e.home.join("native/ran")).unwrap();
    assert_eq!(ran.trim(), p(&e.home.join(".seat-a")));
}

#[cfg(unix)]
#[test]
fn update_does_not_let_one_seats_release_channel_decide_for_the_others() {
    let e = setup_with("");
    native(&e, "2.0.0", "1.9.0");
    let stable = r#"{"autoUpdatesChannel":"stable"}"#;
    fs::write(e.home.join(".seat-a/settings.json"), stable).unwrap();
    for args in [&["update"][..], &["update", "--yes"]] {
        let t = ok(&with_path(&e, ".local/bin", args).output().unwrap());
        assert!(
            t.contains("left alone") && t.contains("a: stable") && t.contains("b: latest"),
            "{t}"
        );
    }
    assert!(!e.home.join("native/ran").exists());

    // A settings file that can't be read is no "latest".
    fs::write(e.home.join(".seat-b/settings.json"), "{").unwrap();
    let out = with_path(&e, ".local/bin", &["update", "--yes"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(!e.home.join("native/ran").exists());

    // Nor is a value of the wrong kind.
    for wrong in [
        r#"{"autoUpdatesChannel":["stable"]}"#,
        r#"{"minimumVersion":2}"#,
        r#"{"autoUpdatesChannel":null}"#,
        r#"{"autoUpdatesChannel":""}"#,
        r#"{"autoUpdatesChannel":"stabel"}"#,
        r#"{"autoUpdatesChannel":"stable","minimumVersion":"soon"}"#,
    ] {
        fs::write(e.home.join(".seat-b/settings.json"), wrong).unwrap();
        let out = with_path(&e, ".local/bin", &["update", "--yes"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert!(!e.home.join("native/ran").exists());
    }

    // A minimum doesn't rule out going back to a version above it.
    let least = r#"{"autoUpdatesChannel":"stable","minimumVersion":"1.5.0"}"#;
    for seat in ["a", "b"] {
        fs::write(e.home.join(format!(".seat-{seat}/settings.json")), least).unwrap();
    }
    let t = ok(&with_path(&e, ".local/bin", &["update"]).output().unwrap());
    assert!(t.contains("1.5.0 or later") && t.contains("older"), "{t}");
    fs::write(e.home.join(".seat-a/settings.json"), stable).unwrap();

    // Agreed on stable: the plan says it can go back, and going back isn't called an update.
    fs::write(e.home.join(".seat-b/settings.json"), stable).unwrap();
    let t = ok(&with_path(&e, ".local/bin", &["update"]).output().unwrap());
    assert!(t.contains("stable") && t.contains("older"), "{t}");
    let t = ok(&with_path(&e, ".local/bin", &["update", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("went back from 2.0.0 to 1.9.0"), "{t}");
}

/// Claude Code 1.0.0 from the npm of `npm/`, which is version `npm` and answers `config get` from `npm/config-<key>`.
#[cfg(unix)]
fn npm(e: &Env, npm: &str) {
    let package = e
        .home
        .join("npm/lib/node_modules/@anthropic-ai/claude-code");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir_all(e.home.join("npm/bin")).unwrap();
    executable(
        &package.join("cli"),
        "#!/bin/sh\necho '1.0.0 (Claude Code)'\n",
    );
    std::os::unix::fs::symlink(package.join("cli"), e.home.join("npm/bin/claude")).unwrap();
    executable(
        &e.home.join("npm/bin/npm"),
        format!(
            r#"#!/bin/sh
P='{prefix}'
echo "$*" >> "$P/log"
case "$1" in
--version) echo '{npm}' ;;
prefix) cat "$P/prefix" 2>/dev/null || echo "$P" ;;
config)
  # A project's .npmrc in the prefix counts, unless npm is asked about the global install.
  case "$*" in *--global*) ;; *) cat "$P/project-$3" 2>/dev/null && exit ;; esac
  cat "$P/config-$3" 2>/dev/null; true ;;
install) printf '#!/bin/sh\necho 2.0.0\n' > "$P/lib/node_modules/@anthropic-ai/claude-code/cli" ;;
esac
while [ $# -gt 0 ]; do [ "$1" = --cache ] && mkdir -p "$2/_cacache"; shift; done
true
"#,
            prefix = e.home.join("npm").display()
        ),
    );
}

#[cfg(unix)]
#[test]
fn update_through_npm_leaves_no_download_cache() {
    let e = setup_with("");
    npm(&e, "11.19.1");
    for args in [&["update"][..], &["update", "--yes"]] {
        let t = ok(&with_path(&e, "npm/bin", args).output().unwrap());
        assert!(
            t.contains(if args.len() == 1 {
                "would install @anthropic-ai/claude-code@latest"
            } else {
                "updated from 1.0.0 to 2.0.0"
            }),
            "{t}"
        );
    }
    let log = fs::read_to_string(e.home.join("npm/log")).unwrap();
    let install = log.lines().find(|l| l.starts_with("install")).unwrap();
    assert!(
        install.contains(&format!("--prefix {}", e.home.join("npm").display())),
        "{log}"
    );
    // Its questions leave none either: npm writes a log for each.
    for line in log.lines() {
        let cache = line
            .split_whitespace()
            .skip_while(|w| *w != "--cache")
            .nth(1)
            .unwrap_or_else(|| panic!("{line}"));
        assert!(!Path::new(cache).exists(), "left behind: {cache}");
    }
}

#[cfg(unix)]
#[test]
fn update_leaves_an_npm_install_alone_that_npm_would_break_or_does_not_own() {
    // npm 12 skips the install script Claude Code needs, unless it is allowed; 12.0 can't be told to.
    for (version, file, says) in [
        ("12.2.3", None, "allow-scripts"),
        (
            "12.2.3",
            Some(("config-allow-scripts", "esbuild")),
            "allow-scripts",
        ),
        (
            "12.0.4",
            Some(("config-allow-scripts", "@anthropic-ai/claude-code")),
            "12.1",
        ),
        (
            "11.19.1",
            Some(("config-ignore-scripts", "true")),
            "ignore-scripts",
        ),
        // The program itself is an optional package.
        (
            "11.19.1",
            Some(("config-omit", "dev\noptional")),
            "optional",
        ),
        ("11.19.1", Some(("config-optional", "false")), "optional"),
        (
            "11.19.1",
            Some(("prefix", "/somewhere/else")),
            "/somewhere/else",
        ),
    ] {
        let e = setup_with("");
        npm(&e, version);
        if let Some((name, holds)) = file {
            fs::write(e.home.join("npm").join(name), format!("{holds}\n")).unwrap();
        }
        for args in [&["update"][..], &["update", "--yes"]] {
            let t = ok(&with_path(&e, "npm/bin", args).output().unwrap());
            assert!(
                t.contains("left alone") && t.contains(says),
                "npm {version}, {file:?}: {t}"
            );
        }
        let log = fs::read_to_string(e.home.join("npm/log")).unwrap();
        assert!(!log.contains("install -"), "npm {version}, {file:?}: {log}");
    }
    // What a project's .npmrc in the prefix allows doesn't hold for a global install.
    let e = setup_with("");
    npm(&e, "11.19.1");
    fs::write(e.home.join("npm/config-ignore-scripts"), "true\n").unwrap();
    fs::write(e.home.join("npm/project-ignore-scripts"), "false\n").unwrap();
    let t = ok(&with_path(&e, "npm/bin", &["update", "--yes"])
        .output()
        .unwrap());
    assert!(
        t.contains("left alone") && t.contains("ignore-scripts"),
        "{t}"
    );
    let e = setup_with("");
    npm(&e, "12.2.3");
    fs::write(
        e.home.join("npm/config-allow-scripts"),
        "esbuild,@anthropic-ai/claude-code\n",
    )
    .unwrap();
    let t = ok(&with_path(&e, "npm/bin", &["update", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("updated from 1.0.0 to 2.0.0"), "{t}");
}

#[test]
fn doctor_fix_leaves_edited_skills_alone_and_brings_the_others_up_to_date() {
    let e = setup();
    let install = || {
        ok(&e
            .seat("", &["skills", "install", "a", "--replace-edited"])
            .output()
            .unwrap())
    };
    let fix = || text(&e.seat("", &["doctor", "--fix"]).output().unwrap());
    install();
    let skill = |name: &str| {
        e.home.join(format!(
            ".seat-a/seatwise-plugins/plugins/seatwise/skills/{name}/SKILL.md"
        ))
    };
    let shipped = fs::read_to_string(skill("status")).unwrap();
    fs::write(skill("status"), "my own version").unwrap();
    fs::remove_file(skill("home")).unwrap();
    let t = fix();
    assert_eq!(
        fs::read_to_string(skill("status")).unwrap(),
        "my own version"
    );
    assert!(skill("home").exists(), "a missing one is put back: {t}");
    assert!(
        t.contains("left alone") && t.contains("status") && t.contains("seat skills install"),
        "{t}"
    );

    // One seatwise wrote and nobody touched, from an older version: replaced.
    install();
    assert_eq!(fs::read_to_string(skill("status")).unwrap(), shipped);
    let record = e.home.join("data/skills.json");
    let older = "an older seatwise wrote this";
    let digest = |t: &str| {
        use sha2::{Digest, Sha256};
        Sha256::digest(t.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let known = fs::read_to_string(&record).unwrap();
    assert!(known.contains(&digest(&shipped)), "{known}");
    fs::write(&record, known.replace(&digest(&shipped), &digest(older))).unwrap();
    fs::write(skill("status"), older).unwrap();
    fix();
    assert_eq!(fs::read_to_string(skill("status")).unwrap(), shipped);

    // Without a record (seatwise 0.21 and earlier kept none) nothing says whose it is.
    fs::remove_file(&record).unwrap();
    fs::write(skill("status"), older).unwrap();
    let t = fix();
    assert_eq!(fs::read_to_string(skill("status")).unwrap(), older);
    assert!(t.contains("left alone"), "{t}");
    // A damaged one doesn't either, and stays for someone to look at.
    fs::write(&record, "{").unwrap();
    fix();
    assert_eq!(fs::read_to_string(skill("status")).unwrap(), older);
    assert_eq!(fs::read_to_string(&record).unwrap(), "{");
}

#[test]
fn update_changes_no_seat_and_says_what_is_outdated() {
    let e = setup();
    let t = ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    assert!(t.contains("skill"), "{t}");
    let skill = walk(&e.home.join(".seat-a"))
        .into_iter()
        .find(|p| p.ends_with("status/SKILL.md"))
        .unwrap();
    fs::write(&skill, "my own version").unwrap();
    let settings = fs::read(e.home.join(".seat-a/settings.json")).unwrap();
    let t = text(&e.seat("", &["update", "--yes"]).output().unwrap());
    assert!(t.contains("Seats: not changed"), "{t}");
    assert!(t.contains("seat 'a': guard hooks missing"), "{t}");
    assert!(
        t.contains("seat 'a': skills") && t.contains("seat skills install a"),
        "{t}"
    );
    assert_eq!(fs::read_to_string(&skill).unwrap(), "my own version");
    assert_eq!(
        fs::read(e.home.join(".seat-a/settings.json")).unwrap(),
        settings
    );
}

/// The files below `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] })
        .collect()
}

/// Claude Duet below the home folder, where the tests look for it instead of this machine's.
fn duet(e: &Env) -> PathBuf {
    let app = e.home.join("Applications").join("Claude Duet.app");
    fs::create_dir_all(app.join("Contents")).unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>1.26</string></dict>",
    )
    .unwrap();
    app
}

#[test]
fn update_leaves_claude_duet_to_its_own_updater() {
    let e = setup_with("");
    let t = ok(&e.seat("", &["update"]).output().unwrap());
    assert!(!t.contains("Duet"), "not installed: {t}");
    let app = duet(&e);
    let t = ok(&e.seat("", &["update"]).output().unwrap());
    assert!(
        t.contains("Claude Duet 1.26") && t.contains("Claude Duet > Check for Updates"),
        "{t}"
    );
    assert!(
        t.contains("not checked") && t.contains("guard doesn't cover it"),
        "{t}"
    );
    assert!(!t.contains("is open"), "{t}");
    let ps = e.home.join("ps.txt");
    fs::write(
        &ps,
        format!(
            "9\tSun Nov 22 23:00:00 2026\t{}/Contents/MacOS/Claude Duet\t\n",
            app.display()
        ),
    )
    .unwrap();
    let t = ok(&e
        .seat("", &["update"])
        .env("SEATWISE_DESKTOP_PS", &ps)
        .output()
        .unwrap());
    assert!(t.contains("is open"), "{t}");
    // A process list that can't be read says nothing about it.
    let t = text(
        &e.seat("", &["update"])
            .env("SEATWISE_DESKTOP_PS", e.home.join("start"))
            .output()
            .unwrap(),
    );
    assert!(t.contains("whether it is open is unknown"), "{t}");
    // Someone who isn't an administrator is told to drag it to the home folder itself.
    fs::rename(&app, e.home.join("Claude Duet.app")).unwrap();
    let t = ok(&e.seat("", &["update"]).output().unwrap());
    assert!(t.contains("Claude Duet 1.26"), "{t}");
}

#[test]
fn doctor_says_claude_duet_is_outside_the_guard_when_a_seat_is_guarded() {
    let e = setup();
    assert!(!text(&e.seat("", &["doctor"]).output().unwrap()).contains("Claude Duet"));
    duet(&e);
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("Claude Duet") && t.contains("guard doesn't cover"),
        "{t}"
    );
    let e = setup_with("");
    duet(&e);
    assert!(!text(&e.seat("", &["doctor"]).output().unwrap()).contains("Claude Duet"));
}

/// Put `to` in the place of `from` in the config.
fn reconfigure(e: &Env, from: &str, to: &str) {
    let c = fs::read_to_string(&e.config).unwrap();
    assert!(c.contains(from), "{c}");
    fs::write(&e.config, c.replacen(from, to, 1)).unwrap();
}

#[test]
fn purge_is_refused_when_it_would_delete_what_stays() {
    let purge = |e: &Env, seat: &str| {
        let out = e
            .seat("", &["remove", seat, "--purge", "--yes"])
            .output()
            .unwrap();
        let t = text(&out);
        assert!(!out.status.success(), "{t}");
        let c = fs::read_to_string(&e.config).unwrap();
        assert!(c.contains(&format!("name = \"{seat}\"")), "{c}");
        t
    };
    let mine = |e: &Env, dir: &str| {
        fs::create_dir_all(e.home.join(dir)).unwrap();
        fs::write(e.home.join(dir).join("mine"), "x").unwrap();
        e.home.join(dir).join("mine")
    };

    // Another seat's folder inside this one's.
    let e = setup_with("");
    let file = mine(&e, ".seat-a/second");
    reconfigure(
        &e,
        "config_dir = \"~/.seat-b\"",
        "config_dir = \"~/.seat-a/second\"",
    );
    let t = purge(&e, "a");
    assert!(file.exists() && t.contains("seat 'b'"), "{t}");
    // Said before the question too.
    let out = e
        .seat("", &["remove", "a", "--purge", "--dry-run"])
        .output()
        .unwrap();
    assert!(text(&out).contains("seat 'b'"), "{}", text(&out));
    // Without --purge nothing is deleted, so nothing stands in the way.
    ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    assert!(file.exists());

    // Its own home repo, which the plan says is kept, and a project.
    let e = setup_with("");
    let file = mine(&e, ".seat-a/repo");
    reconfigure(
        &e,
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\n        home = \"~/.seat-a/repo\"",
    );
    let t = purge(&e, "a");
    assert!(file.exists() && t.contains("home repo"), "{t}");
    let e = setup_with("");
    let file = mine(&e, ".seat-a/work");
    reconfigure(&e, "path = \"~/proj-b\"", "path = \"~/.seat-a/work\"");
    let t = purge(&e, "a");
    assert!(file.exists() && t.contains("a folder in the config"), "{t}");
}

#[cfg(unix)]
#[test]
fn purge_goes_by_where_a_folder_really_is() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join("b")).unwrap();
    fs::write(outside.path().join("b/mine"), "x").unwrap();
    let e = setup_with("");
    symlink(outside.path(), e.home.join("link")).unwrap();
    fs::create_dir_all(e.home.join(".claude")).unwrap();
    fs::write(e.home.join(".claude/mine"), "x").unwrap();
    symlink(e.home.join(".claude"), e.home.join("alias")).unwrap();
    symlink(&e.home, e.home.join("round")).unwrap();
    let mut dir = "~/.seat-b".to_string();
    for (to, why) in [
        ("~/link/b", "outside your home folder"),
        ("~/alias", "is a link"),
        ("~/round/.claude", "default folder"),
    ] {
        reconfigure(
            &e,
            &format!("config_dir = \"{dir}\""),
            &format!("config_dir = \"{to}\""),
        );
        dir = to.into();
        let out = e
            .seat("", &["remove", "b", "--purge", "--yes"])
            .output()
            .unwrap();
        let t = text(&out);
        assert!(!out.status.success() && t.contains(why), "{to}: {t}");
    }
    assert!(outside.path().join("b/mine").exists());
    assert!(e.home.join(".claude/mine").exists());
}

#[test]
fn a_seat_is_removed_cleanly_although_another_cant_be_settled() {
    for purge in [false, true] {
        let e = setup();
        ok(&e.seat("", &["install-hooks", "b"]).output().unwrap());
        // A folder stands where seat a's shared file goes.
        fs::create_dir_all(e.home.join("shared")).unwrap();
        fs::write(e.home.join("shared/x.md"), "x").unwrap();
        fs::create_dir_all(e.home.join(".seat-a/x.md")).unwrap();
        reconfigure(
            &e,
            "org_uuid = \"org-a\"",
            "org_uuid = \"org-a\"\n        share = [\"x.md\"]",
        );
        let mut args = vec!["remove", "b", "--yes"];
        if purge {
            args.push("--purge");
        }
        let out = e.seat("", &args).output().unwrap();
        let t = text(&out);
        assert!(!out.status.success() && t.contains("seat 'a'"), "{t}");
        assert!(t.contains("seat 'b' removed"), "{t}");
        assert_eq!(e.home.join(".seat-b").exists(), !purge, "{t}");
        if !purge {
            let left = fs::read_to_string(e.home.join(".seat-b/settings.json")).unwrap();
            assert!(!left.contains("hook prompt b"), "{left}");
        }
    }
}

#[test]
fn logins_and_hooks_are_never_shared_however_they_are_spelled() {
    for item in [
        "auth.json",
        "Auth.JSON",
        "config.toml",
        "hooks.json",
        ".Credentials.json",
        "Settings.json",
        "settings.json.",
        "Projects/x",
    ] {
        let e = setup_with("");
        reconfigure(
            &e,
            "org_uuid = \"org-b\"",
            &format!("org_uuid = \"org-b\"\n        share = [\"{item}\"]"),
        );
        let out = e.seat("", &["team", "sync"]).output().unwrap();
        let t = text(&out);
        assert!(
            !out.status.success() && t.contains("can't be shared"),
            "{item}: {t}"
        );
    }
}

/// A harmless name in the seat's folder can be a link to its login.
#[cfg(unix)]
#[test]
fn a_shared_file_doesnt_reach_the_login_through_a_link() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
    fs::write(e.home.join("shared/skills/s/.credentials.json"), "SHARED").unwrap();
    fs::create_dir_all(e.home.join(".seat-b/skills")).unwrap();
    std::os::unix::fs::symlink(e.home.join(".seat-b"), e.home.join(".seat-b/skills/s")).unwrap();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        share = [\"skills\"]",
    );
    let out = e.seat("", &["team", "sync"]).output().unwrap();
    let login = fs::read_to_string(e.home.join(".seat-b/.credentials.json")).unwrap();
    assert!(login.contains("claudeAiOauth"), "{}", text(&out));
    assert!(text(&out).contains("leads to"), "{}", text(&out));
}

#[test]
fn doctor_fix_keeps_the_folder_of_a_retired_plugin() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let old = e.home.join(".seat-a/seatwise-plugins/plugins/b070nd");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("my-notes.md"), "mine").unwrap();
    let t = text(&e.seat("", &["doctor", "--fix"]).output().unwrap());
    assert!(old.join("my-notes.md").exists(), "{t}");
    assert!(t.contains("left alone") && t.contains("b070nd"), "{t}");
    ok(&e
        .seat("", &["skills", "install", "a", "--replace-edited"])
        .output()
        .unwrap());
    assert!(!old.exists(), "asked for");
}

#[test]
fn add_from_writes_over_nothing_in_a_folder_it_adopts() {
    let e = setup();
    for (dir, what) in [(".seat-a", "template"), (".own", "mine")] {
        let dir = e.home.join(dir);
        fs::create_dir_all(dir.join("skills/s")).unwrap();
        fs::create_dir_all(dir.join("plugins")).unwrap();
        fs::write(dir.join("skills/s/SKILL.md"), what).unwrap();
        fs::write(dir.join("plugins/known.json"), format!("\"{what}\"")).unwrap();
        fs::write(
            dir.join("settings.json"),
            format!("{{\"model\":\"{what}\"}}"),
        )
        .unwrap();
    }
    fs::create_dir_all(e.home.join(".seat-a/skills/new")).unwrap();
    fs::write(e.home.join(".seat-a/skills/new/SKILL.md"), "new").unwrap();
    fs::write(e.home.join(".seat-a/plugins/extra.json"), "1").unwrap();
    let t = ok(&e
        .seat("", &["add", "d", "--from", "a", "--config-dir", "~/.own"])
        .output()
        .unwrap());
    let own = |f: &str| fs::read_to_string(e.home.join(".own").join(f)).unwrap();
    assert_eq!(own("skills/s/SKILL.md"), "mine", "{t}");
    assert_eq!(own("skills/new/SKILL.md"), "new", "{t}");
    assert!(own("settings.json").contains("\"mine\""), "{t}");
    assert_eq!(own("plugins/known.json"), "\"mine\"", "{t}");
    assert!(!e.home.join(".own/plugins/extra.json").exists(), "{t}");
    let kept = t.lines().find(|l| l.contains("already there")).unwrap();
    for name in ["settings.json", "skills/s/SKILL.md", "plugins"] {
        assert!(kept.contains(name), "{kept}");
    }
}

#[test]
fn asking_about_a_login_is_a_persons_and_never_dropped() {
    // The routine checks leave the login out; asked for by name, it is looked at all the same.
    let e = setup_with("[check]\nchecks = [\"identity\"]\n");
    let t = text(&e.seat("", &["check", "a", "--login"]).output().unwrap());
    assert_eq!(t.matches(" login ").count(), 1, "{t}");
    let t = text(&e.seat("", &["check", "a"]).output().unwrap());
    assert!(!t.contains(" login "), "{t}");
    // It can renew the login, so a session doesn't do it.
    let session = |args: &[&str]| {
        let out = e.seat("", args).env("CLAUDECODE", "1").output().unwrap();
        (out.status.code(), text(&out))
    };
    let (code, t) = session(&["check", "a", "--login"]);
    assert!(code == Some(3) && t.contains("by a person"), "{t}");
    let (_, t) = session(&["check", "a"]);
    assert!(t.contains("identity"), "{t}");
}

/// Claude Code documents 0 for signed in, 1 for not; anything else, or an answer at odds with it, says nothing.
#[cfg(unix)]
#[test]
fn only_a_documented_answer_about_a_login_counts() {
    let e = setup();
    let agent = e.home.join("agent.sh");
    let login = |answer: &str, code: i32| {
        executable(
            &agent,
            format!(
                "#!/bin/sh\n[ \"$1\" = auth ] || {{ echo 2.1.358; exit 0; }}\necho '{answer}'\nexit {code}\n"
            ),
        );
        let t = text(
            &e.seat("proj-a", &["check", "a", "--login"])
                .env("SEATWISE_CLAUDE", &agent)
                .output()
                .unwrap(),
        );
        t.lines()
            .find(|l| l.contains(" login "))
            .unwrap()
            .to_string()
    };
    assert!(login(r#"{"authMethod":"none"}"#, 1).starts_with("fail"));
    for (answer, code) in [
        (r#"{"authMethod":"none","configDirectory":"/else"}"#, 1),
        (r#"{"authMethod":"none"}"#, 2),
        (r#"{"authMethod":"none"}"#, 0),
        (r#"{"authMethod":"something_new"}"#, 0),
        (r#"{"authMethod":"api_key"}"#, 1),
        (r#"{"authMethod":"claude.ai","configDirectory":7}"#, 0),
        (
            r#"{"authMethod":"claude.ai","loginExpiresAt":"2999-13-02T03:04:05Z"}"#,
            0,
        ),
        (
            r#"{"authMethod":"claude.ai","loginExpiresAt":"2999-02-30T03:04:05Z"}"#,
            0,
        ),
        (
            r#"{"authMethod":"claude.ai","loginExpiresAt":"2999-01-02T03:04:05 noon"}"#,
            0,
        ),
    ] {
        let l = login(answer, code);
        assert!(
            l.starts_with("warn") && l.contains("unknown"),
            "{answer} {code}: {l}"
        );
    }
}

/// A seat is the same folder wherever `seat` is started, and the agent is told where in full.
#[cfg(unix)]
#[test]
fn a_relative_config_folder_doesnt_depend_on_where_seat_runs() {
    let e = setup_with("");
    let agent = e.home.join("agent.sh");
    executable(
        &agent,
        "#!/bin/sh\n[ \"$1\" = auth ] || { echo 2.1.358; exit 0; }\nprintf '{\"authMethod\":\"claude.ai\",\"configDirectory\":\"%s\"}\\n' \"$(cd \"$CLAUDE_CONFIG_DIR\" && pwd)\"\n",
    );
    reconfigure(&e, "\"~/.seat-a\"", "\".seat-a\"");
    for dir in ["", "proj-a"] {
        let t = text(
            &e.seat(dir, &["check", "a", "--login"])
                .env("SEATWISE_CLAUDE", &agent)
                .output()
                .unwrap(),
        );
        assert!(t.contains("signed in;"), "from '{dir}': {t}");
    }
    assert!(!e.home.join(".seat-a/.seat-a").exists());
    // Typed, it means the folder it was typed in.
    ok(&e
        .seat("start", &["add", "r", "--config-dir", "accounts/r"])
        .output()
        .unwrap());
    let c = fs::read_to_string(&e.config).unwrap();
    assert!(c.contains("\"~/start/accounts/r\""), "{c}");
    assert!(e.home.join("start/accounts/r").is_dir());
}

/// Signs seat `a`'s command line in as `account` in `org-a`, with an email of the same name.
fn command_line_account(e: &Env, account: &str) {
    fs::write(
        e.home.join(".seat-a/.claude.json"),
        serde_json::json!({ "oauthAccount": {
            "accountUuid": account,
            "organizationUuid": "org-a",
            "organizationName": "Org org-a",
            "emailAddress": format!("{account}@example.com"),
        }})
        .to_string(),
    )
    .unwrap();
}

/// A prompt in a Code session of seat `a`'s desktop app, whose window is signed in as `account`.
fn desktop_prompt(e: &Env, account: &str, session: &str) -> Output {
    use std::io::Write;
    let data = e.home.join("Library/Application Support/Claude-a");
    fs::create_dir_all(&data).unwrap();
    let mut child = e
        .seat("proj-a", &["hook", "prompt", "a"])
        .env_remove("SEATWISE_REVEAL")
        .env("CLAUDE_CODE_ENTRYPOINT", "claude-desktop")
        .env("SEATWISE_SEAT", "a")
        .env("CLAUDE_CODE_ACCOUNT_UUID", account)
        .env("CLAUDE_CODE_ORGANIZATION_UUID", "org-a")
        .env("CLAUDE_CODE_USER_EMAIL", format!("{account}@example.com"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = serde_json::json!({ "session_id": session, "prompt": "hi" });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn seat_a_of(e: &Env) -> serde_json::Value {
    let t = ok(&e.seat("", &["list", "--json"]).output().unwrap());
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    v["seats"][0].clone()
}

#[test]
fn a_desktop_app_on_another_account_than_the_command_line_is_told_once_a_session() {
    let e = setup();
    command_line_account(&e, "acct-one");
    // Never opened: nothing to compare, and nothing is claimed.
    assert_eq!(seat_a_of(&e)["desktop_account"], serde_json::Value::Null);
    fs::create_dir_all(e.home.join("Library/Application Support/Claude-a")).unwrap();
    assert_eq!(seat_a_of(&e)["desktop_account"], "unknown");

    let t = ok(&desktop_prompt(&e, "acct-one", "s1"));
    assert_eq!(t.trim(), "", "the same account needs no word");
    assert_eq!(seat_a_of(&e)["desktop_account"], "same");
    let list = ok(&e.seat("", &["list"]).output().unwrap());
    assert!(list.contains("DESKTOP") && list.contains("same"), "{list}");

    // Same organization, another person: no pin of the org would notice.
    let t = ok(&desktop_prompt(&e, "acct-two", "s1"));
    assert!(
        t.contains("systemMessage") && t.contains("another account") && t.contains("seat login a"),
        "{t}"
    );
    assert!(!t.contains("acct-"), "nobody is named: {t}");
    assert_eq!(ok(&desktop_prompt(&e, "acct-two", "s1")).trim(), "");
    assert!(ok(&desktop_prompt(&e, "acct-two", "s2")).contains("another account"));

    assert_eq!(seat_a_of(&e)["desktop_account"], "different");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.contains("seat 'a': the desktop app was signed in with another account"),
        "{t}"
    );
    let t = text(&e.seat("proj-a", &["check", "a"]).output().unwrap());
    assert!(t.contains("another account"), "{t}");
    // What is kept names nobody either.
    let kept = read(&e.home.join("data/desktop-login/a.json"));
    assert!(!kept.contains("acct-") && !kept.contains("org-a"), "{kept}");

    // The command line follows: compared with what is signed in now, not then.
    command_line_account(&e, "acct-two");
    assert_eq!(seat_a_of(&e)["desktop_account"], "same");
}

#[test]
fn what_was_seen_of_a_desktop_login_ends_with_its_data() {
    let e = setup();
    command_line_account(&e, "acct-one");
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    let record = e.home.join("data/desktop-login/a.json");
    let data = e.home.join("Library/Application Support/Claude-a");

    // A damaged record is no answer, breaks nothing, and the next prompt replaces it.
    fs::write(&record, "{").unwrap();
    assert_eq!(seat_a_of(&e)["desktop_account"], "unknown");
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    assert_eq!(seat_a_of(&e)["desktop_account"], "same");

    // Signed out on the command line: neither the same nor another.
    fs::remove_file(e.home.join(".seat-a/.credentials.json")).unwrap();
    assert_eq!(seat_a_of(&e)["desktop_account"], "unknown");
    sign_in(&e.home.join(".seat-a"));

    // The app's data went, and its login with it.
    fs::remove_dir_all(&data).unwrap();
    assert_eq!(seat_a_of(&e)["desktop_account"], serde_json::Value::Null);
    fs::create_dir_all(&data).unwrap();
    ok(&desktop_prompt(&e, "acct-one", "s1"));

    let config = read(&e.config);
    for args in [
        &["remove", "a", "--yes"][..],
        &["remove", "a", "--yes", "--purge"],
    ] {
        fs::write(&e.config, &config).unwrap();
        command_line_account(&e, "acct-one");
        ok(&desktop_prompt(&e, "acct-one", "s1"));
        assert!(record.exists());
        ok(&e.seat("", args).output().unwrap());
        assert!(
            !record.exists(),
            "a removed seat leaves no record: {args:?}"
        );
    }
}

#[test]
fn a_session_outside_the_desktop_app_says_nothing_about_its_login() {
    let e = setup();
    command_line_account(&e, "acct-one");
    fs::create_dir_all(e.home.join("Library/Application Support/Claude-a")).unwrap();
    ok(&e.hook(
        "prompt",
        "a",
        serde_json::json!({ "cwd": e.home.join("proj-a") }),
    ));
    assert_eq!(seat_a_of(&e)["desktop_account"], "unknown");
}

#[test]
fn a_pinned_email_holds_for_the_desktop_app_too() {
    let e = setup();
    command_line_account(&e, "acct-one");
    reconfigure(
        &e,
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\nemail = \"acct-one@example.com\"",
    );
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    let out = desktop_prompt(&e, "acct-two", "s1");
    let t = text(&out);
    assert_eq!(out.status.code(), Some(2), "{t}");
    assert!(t.contains("in the desktop app"), "{t}");
    assert!(!t.contains("acct-"), "{t}");
}

#[test]
fn login_with_desktop_signs_in_both() {
    let e = setup_with("");
    command_line_account(&e, "acct-one");
    let login = |args: &[&str]| {
        e.seat("", args)
            .env("SEATWISE_OPEN", &e.fake_claude)
            .output()
            .unwrap()
    };
    let t = ok(&login(&["login", "a", "--desktop"]));
    let (cli, app) = (t.find("ARGS=auth login"), t.find("ARGS=-n -a"));
    assert!(cli.is_some() && cli < app, "the command line first: {t}");
    assert!(t.contains("sign in there with the same account"), "{t}");
    assert!(!ok(&login(&["login", "a"])).contains("ARGS=-n -a"));

    // There at its last prompt: said as that, with what to do if it has changed.
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    let t = ok(&login(&["login", "a", "--desktop"]));
    assert!(
        t.contains("same account") && t.contains("sign in there as"),
        "{t}"
    );
    // On another one: it has to be left first.
    ok(&desktop_prompt(&e, "acct-two", "s1"));
    let t = ok(&login(&["login", "a", "--desktop"]));
    assert!(t.contains("Sign out there"), "{t}");
}

#[test]
fn login_with_desktop_is_refused_before_anyone_signs_in() {
    let e = setup_with("");
    reconfigure(
        &e,
        "config_dir = \"~/.seat-b\"",
        "config_dir = \"~/.seat-b\"\nagent = \"codex\"",
    );
    let out = e
        .seat("", &["login", "b", "--desktop"])
        .env("SEATWISE_OPEN", &e.fake_claude)
        .env("SEATWISE_CODEX", &e.fake_claude)
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("no desktop app") && !t.contains("ARGS="), "{t}");
}

/// `seat vault set <args>` with `value` typed in.
fn set_secret(e: &Env, args: &[&str], value: &str) {
    use std::io::Write;
    let mut child = e
        .seat("", &[&["vault", "set"], args].concat())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{value}").unwrap();
    ok(&child.wait_with_output().unwrap());
}

#[test]
fn vault_pull_never_replaces_a_file_seatwise_didnt_write() {
    let e = team_env();
    reconfigure(
        &e,
        "[vault.REGION]",
        "[vault.TOKEN]\nkind = \"secret\"\ngrant = [\"*\"]\n[vault.REGION]",
    );
    set_secret(&e, &["TOKEN"], "s3cret");
    let file = e.home.join("proj-b/.env.local");
    let pull = |args: &[&str]| {
        let out = e
            .seat("proj-b", &[&["vault", "pull"], args].concat())
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    fs::write(&file, "MINE=1\n").unwrap();
    let (done, t) = pull(&[]);
    assert!(
        !done && t.contains(".env.local") && t.contains("--force"),
        "{t}"
    );
    assert_eq!(read(&file), "MINE=1\n");
    // Going over it is a person's decision.
    let out = e
        .seat("proj-b", &["vault", "pull", "--force"])
        .env("SEATWISE_SEAT", "b")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(read(&file), "MINE=1\n");
    let (done, t) = pull(&["--force"]);
    assert!(done, "{t}");
    assert!(read(&file).contains("REGION=us"));
    // Its own file it refreshes, until someone adds to it.
    reconfigure(&e, "b = \"us\"", "b = \"asia\"");
    assert!(pull(&[]).0);
    assert!(read(&file).contains("REGION=asia"));
    let edited = read(&file) + "MINE=2\n";
    fs::write(&file, &edited).unwrap();
    assert!(!pull(&[]).0);
    assert_eq!(read(&file), edited);
    // Nor do pulled secrets go because placeholders are refreshed.
    fs::remove_file(&file).unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(e.home.join("proj-b"))
            .status()
            .unwrap()
            .success()
    );
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    let (done, t) = pull(&["--all"]);
    assert!(done && read(&file).contains("s3cret"), "{t}");
    let (done, t) = pull(&[]);
    assert!(!done && t.contains("--all"), "{t}");
    assert!(read(&file).contains("s3cret"));
    assert!(pull(&["--all"]).0);
}

#[cfg(unix)]
#[test]
fn vault_pull_doesnt_write_through_a_link() {
    let e = team_env();
    fs::write(e.home.join("elsewhere/env"), "").unwrap();
    std::os::unix::fs::symlink(
        e.home.join("elsewhere/env"),
        e.home.join("proj-b/.env.local"),
    )
    .unwrap();
    for args in [&["vault", "pull"][..], &["vault", "pull", "--force"]] {
        let out = e.seat("proj-b", args).output().unwrap();
        assert!(
            !out.status.success() && text(&out).contains("link"),
            "{}",
            text(&out)
        );
    }
    assert_eq!(read(&e.home.join("elsewhere/env")), "");
}

#[test]
fn a_new_seat_under_an_old_name_gets_nothing_of_the_old_one_unasked() {
    let e = team_env();
    reconfigure(
        &e,
        "[vault.REGION]",
        "[vault.TOKEN]\nkind = \"secret\"\ngrant = [\"*\"]\n[vault.REGION]",
    );
    let index = e.home.join("data/vault/index.json");
    let before = read(&e.config);
    set_secret(&e, &["TOKEN", "--seat", "b"], "old");
    set_secret(&e, &["TOKEN", "--scope", "b:proj-b:*"], "scoped");
    set_secret(&e, &["TOKEN"], "shared");
    let (_, err) = e.tool(
        "a",
        "send",
        serde_json::json!({"to": "dev", "body": "for the old one"}),
    );
    assert!(!err);
    // Removing the seat says and drops its secrets, those of its scopes too, and no others.
    let t = ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    assert!(t.contains("TOKEN"), "{t}");
    assert_eq!(read(&index).matches("TOKEN").count(), 1, "{}", read(&index));

    // Its mail is still there: a new seat of that name isn't given it without a word.
    let add = |args: &[&str]| {
        let out = e
            .seat(
                "",
                &[&["add", "b", "--config-dir", "~/.new-b"], args].concat(),
            )
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let (done, t) = add(&[]);
    assert!(
        !done && t.contains("mail") && t.contains("--leftovers"),
        "{t}"
    );
    assert!(!read(&e.config).contains(".new-b"));
    let mail = e.home.join("data/team/mail/b");
    assert!(mail.exists(), "nothing is lost by asking");
    let (done, t) = add(&["--leftovers", "keep"]);
    assert!(done && mail.exists(), "{t}");

    // Secrets a seat left when it was taken out of the file by hand.
    fs::write(&e.config, &before).unwrap();
    old_secret(&e, "old");
    let c = read(&e.config).replace("name = \"b\"", "name = \"other\"");
    let c = c.replace("\"b\"", "\"other\"");
    fs::write(&e.config, c.replace("b = \"us\"", "other = \"us\"")).unwrap();
    let (done, t) = add(&[]);
    assert!(!done && t.contains("TOKEN"), "{t}");
    let (done, t) = add(&["--leftovers", "drop"]);
    assert!(done, "{t}");
    assert!(!read(&index).contains("TOKEN@b"), "{}", read(&index));
    assert!(!mail.exists(), "{t}");
}

#[test]
fn doctor_fix_never_forgets_a_folder_it_cant_see() {
    let e = setup_with("");
    let gone = "[[folder]]\npath = \"~/on-a-drive\"\nowner = \"b\"\n[[folder]]\npath = \"nearby\"\nowner = \"b\"\n";
    let c = read(&e.config) + gone;
    fs::write(&e.config, c).unwrap();
    fs::create_dir_all(e.home.join("nearby")).unwrap();
    // A relative folder is one of the home folder's, wherever doctor runs.
    let t = text(&e.seat("proj-a", &["doctor", "--fix"]).output().unwrap());
    let after = read(&e.config);
    assert!(
        after.contains("~/on-a-drive") && after.contains("\"nearby\""),
        "{after}"
    );
    assert!(t.contains("~/on-a-drive") && t.contains("unlink"), "{t}");
    assert!(!t.contains("folder nearby"), "{t}");
    let t = ok(&e
        .seat("proj-a", &["unlink", "--missing", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("~/on-a-drive") && !t.contains("nearby"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_folder_that_cant_be_looked_at_isnt_missing() {
    use std::os::unix::fs::PermissionsExt;
    let e = setup_with("");
    let up = e.home.join("shut");
    fs::create_dir_all(up.join("in")).unwrap();
    let c = read(&e.config) + "[[folder]]\npath = \"~/shut/in\"\nowner = \"b\"\n";
    fs::write(&e.config, c).unwrap();
    let mode = |m| fs::set_permissions(&up, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let out = e
        .seat("", &["unlink", "--missing", "--yes"])
        .output()
        .unwrap();
    mode(0o755);
    assert!(read(&e.config).contains("~/shut/in"), "{}", text(&out));
}

#[cfg(unix)]
#[test]
fn a_shared_file_doesnt_reach_another_seat_through_a_link() {
    use std::os::unix::fs::symlink;
    for (to, ends) in [
        (".seat-a/skills/s", "SKILL.md"),
        ("proj-a/notes", "SKILL.md"),
    ] {
        let e = setup_with("");
        fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
        fs::write(e.home.join("shared/skills/s/SKILL.md"), "SHARED").unwrap();
        fs::create_dir_all(e.home.join(to)).unwrap();
        fs::write(e.home.join(to).join(ends), "a's own").unwrap();
        fs::create_dir_all(e.home.join(".seat-b/skills")).unwrap();
        symlink(e.home.join(to), e.home.join(".seat-b/skills/s")).unwrap();
        reconfigure(
            &e,
            "org_uuid = \"org-b\"",
            "org_uuid = \"org-b\"\n        share = [\"skills\"]",
        );
        let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
        assert_eq!(read(&e.home.join(to).join(ends)), "a's own", "{t}");
        assert!(t.contains("leads to"), "{t}");
        // A link whose end isn't there yet would be written through all the same.
        fs::remove_file(e.home.join(".seat-b/skills/s")).unwrap();
        fs::create_dir_all(e.home.join(".seat-b/skills/s")).unwrap();
        symlink(
            e.home.join(to).join("new.md"),
            e.home.join(".seat-b/skills/s/SKILL.md"),
        )
        .unwrap();
        let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
        assert!(!e.home.join(to).join("new.md").exists(), "{t}");
    }
}

#[cfg(unix)]
#[test]
fn a_shared_file_still_follows_a_link_to_a_folder_of_your_own() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
    fs::write(e.home.join("shared/skills/s/SKILL.md"), "SHARED").unwrap();
    fs::create_dir_all(e.home.join("dotfiles/skills")).unwrap();
    std::os::unix::fs::symlink(
        e.home.join("dotfiles/skills"),
        e.home.join(".seat-b/skills"),
    )
    .unwrap();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        share = [\"skills\"]",
    );
    let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
    assert_eq!(
        read(&e.home.join("dotfiles/skills/s/SKILL.md")),
        "SHARED",
        "{t}"
    );
}

/// [`desktop_prompt`] where the app leaves out what `without` names.
fn desktop_prompt_without(e: &Env, account: &str, without: &[&str], dir: &str) -> Output {
    use std::io::Write;
    let mut cmd = e.seat(dir, &["hook", "prompt", "a"]);
    cmd.env("CLAUDE_CODE_ENTRYPOINT", "claude-desktop")
        .env("SEATWISE_SEAT", "a")
        .env("CLAUDE_CODE_ACCOUNT_UUID", account)
        .env("CLAUDE_CODE_ORGANIZATION_UUID", "org-a")
        .env("CLAUDE_CODE_USER_EMAIL", format!("{account}@example.com"));
    for k in without {
        cmd.env_remove(k);
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"session_id":"s1","prompt":"hi"}"#)
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn a_pin_is_held_against_the_apps_own_account_and_never_assumed() {
    let e = setup();
    reconfigure(
        &e,
        "org_uuid = \"org-a\"",
        "org_uuid = \"org-a\"\nemail = \"acct-one@example.com\"",
    );
    command_line_account(&e, "acct-one");
    let ask = |account: &str, without: &[&str]| {
        let out = desktop_prompt_without(&e, account, without, "proj-a");
        (out.status.code(), text(&out))
    };
    const EMAIL: &str = "CLAUDE_CODE_USER_EMAIL";
    // Without an email the command line's says nothing about another account in the app.
    let (code, t) = ask("acct-two", &[EMAIL]);
    assert_eq!(code, Some(2), "{t}");
    assert!(t.contains("desktop app") && !t.contains("acct-"), "{t}");
    let (code, t) = ask("acct-one", &[EMAIL, "CLAUDE_CODE_ACCOUNT_UUID"]);
    assert_eq!(code, Some(2), "{t}");
    let (code, t) = ask("acct-one", &["CLAUDE_CODE_ORGANIZATION_UUID"]);
    assert_eq!(code, Some(2), "{t}");
    // The same account by its id is the same email.
    let (code, t) = ask("acct-one", &[EMAIL]);
    assert_eq!(code, Some(0), "{t}");
    // The app is right and the command line isn't: that is said, not held against the app's session.
    command_line_account(&e, "acct-two");
    let (code, t) = ask("acct-one", &[]);
    assert_eq!(code, Some(0), "{t}");
    assert!(t.contains("another account"), "{t}");
}

#[test]
fn a_desktop_login_is_told_as_what_was_seen_and_when() {
    let e = setup();
    command_line_account(&e, "acct-one");
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    let seat = seat_a_of(&e);
    assert_eq!(seat["desktop_account"], "same");
    assert!(seat["desktop_account_seen"].as_u64().unwrap() > 1_700_000_000);
    let t = text(&e.seat("proj-a", &["check", "a"]).output().unwrap());
    assert!(t.contains("at its last prompt"), "{t}");
    // Someone else can have signed in there since.
    let t = ok(&e
        .seat("", &["login", "a", "--desktop"])
        .env("SEATWISE_OPEN", &e.fake_claude)
        .output()
        .unwrap());
    assert!(!t.contains("nothing to sign in to"), "{t}");
    assert!(
        t.contains("at its last prompt") && t.contains("Code tab"),
        "{t}"
    );
    ok(&desktop_prompt(&e, "acct-two", "s1"));
    let t = text(&e.seat("proj-a", &["check", "a"]).output().unwrap());
    assert!(!t.contains("signs both in"), "{t}");
}

#[cfg(unix)]
#[test]
fn what_was_seen_of_a_desktop_login_isnt_the_next_data_folders() {
    let e = setup();
    command_line_account(&e, "acct-one");
    ok(&desktop_prompt(&e, "acct-one", "s1"));
    let data = e.home.join("Library/Application Support/Claude-a");
    // Moved, not deleted: a freed folder number may be given out again at once.
    fs::rename(&data, e.home.join("old-data")).unwrap();
    fs::create_dir_all(&data).unwrap();
    assert_eq!(seat_a_of(&e)["desktop_account"], "unknown");
}

#[test]
fn a_desktop_warning_is_told_once_to_each_session_that_can_hear_it() {
    let e = setup();
    command_line_account(&e, "acct-one");
    let told = |s: &str| ok(&desktop_prompt(&e, "acct-two", s)).contains("another account");
    assert!(told("s1"));
    assert!(told("s2"));
    assert!(!told("s1"), "s1 knows, whoever asked in between");
    // Refused for its folder, a session hears of that alone; the account comes with the next prompt.
    let e = setup();
    command_line_account(&e, "acct-one");
    fs::create_dir_all(e.home.join("Library/Application Support/Claude-a")).unwrap();
    let t = desktop_prompt_without(&e, "acct-two", &[], "proj-b");
    assert_eq!(t.status.code(), Some(2), "{}", text(&t));
    let t = desktop_prompt_without(&e, "acct-two", &[], "proj-a");
    assert!(text(&t).contains("another account"), "{}", text(&t));
}

#[test]
fn a_desktop_data_folder_two_seats_share_is_said_and_not_opened() {
    let shared = format!("~/{APP_DATA}/Claude-b");
    let e = desktop_env(Some(&shared), "");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(
        t.lines()
            .any(|l| l.contains("'a'") && l.contains("'b'") && l.contains("data folder")),
        "{t}"
    );
    for seat in ["a", "b"] {
        let out = e
            .seat("", &["desktop", seat])
            .env("SEATWISE_OPEN", &e.fake_claude)
            .output()
            .unwrap();
        let t = text(&out);
        assert!(
            !out.status.success() && t.contains("data folder") && !t.contains("ARGS="),
            "{t}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn purge_keeps_a_project_inside_the_seats_desktop_data() {
    let e = setup_with("");
    let project = e.home.join("Library/Application Support/Claude-b/work");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("mine"), "x").unwrap();
    let c = read(&e.config)
        + &format!("[[folder]]\npath = \"~/{APP_DATA}/Claude-b/work\"\nowner = \"b\"\n");
    fs::write(&e.config, c).unwrap();
    let out = e
        .seat("", &["remove", "b", "--purge", "--yes"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(project.join("mine").exists(), "{}", text(&out));
    // The app's own scratch workspaces are its data, whether or not an entry names them.
    reconfigure(&e, "Claude-b/work", "Claude-b/scratch-workspaces");
    fs::remove_dir_all(&project).unwrap();
    fs::create_dir_all(e.home.join(APP_DATA).join("Claude-b/scratch-workspaces")).unwrap();
    ok(&e
        .seat("", &["remove", "b", "--purge", "--yes"])
        .output()
        .unwrap());
}

#[cfg(unix)]
#[test]
fn purge_keeps_a_link_another_seat_is_reached_through() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("accounts/a")).unwrap();
    std::os::unix::fs::symlink(e.home.join("accounts"), e.home.join(".seat-b/via")).unwrap();
    reconfigure(&e, "\"~/.seat-a\"", "\"~/.seat-b/via/a\"");
    let out = e
        .seat("", &["remove", "b", "--purge", "--yes"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(e.home.join(".seat-b/via").exists());
}

/// A team whose tasks are `kuayle`'s issues.
#[cfg(unix)]
fn kuayle_team(kuayle: &FakeKuayle) -> Env {
    let e = team_env();
    let cfg = read(&e.config);
    fs::write(
        &e.config,
        format!(
            "[tasks]\nstore = \"kuayle\"\nurl = \"{}\"\nworkspace = \"w\"\nteam = \"SW\"\ntoken = \"KUAYLE_TOKEN\"\n{cfg}\n[vault.KUAYLE_TOKEN]\n",
            kuayle.url
        ),
    )
    .unwrap();
    set_secret(&e, &["KUAYLE_TOKEN"], "kuayle_pat_test");
    e
}

/// An open issue for the dev role that people made in Kuayle.
#[cfg(unix)]
fn issue_by_hand(kuayle: &FakeKuayle, id: &str) {
    let mut s = kuayle.state.lock().unwrap();
    s["issues"].as_array_mut().unwrap().push(serde_json::json!({
        "id": format!("i-{id}"), "identifier": id, "title": "from the board", "description": "people wrote it",
        "team_id": "team-1", "status_info": FakeKuayle::status("unstarted"),
        "labels": [{"id": "lb-to:dev", "name": "to:dev"}],
        "created_at": "2026-12-09T11:00:00Z", "updated_at": "2026-12-09T11:00:00Z"
    }));
}

#[cfg(unix)]
#[test]
fn a_kuayle_token_only_leaves_the_computer_encrypted() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    for url in [
        "http://kuayle.invalid",
        "http://127.0.0.1.invalid",
        "http://127.0.0.1@kuayle.invalid",
    ] {
        let c = read(&e.config).replace(&kuayle.url, url);
        let kept = read(&e.config);
        fs::write(&e.config, c).unwrap();
        let out = e.seat("", &["team", "tasks"]).output().unwrap();
        let t = text(&out);
        assert!(!out.status.success() && t.contains("https"), "{url}: {t}");
        // Only the tasks wait for it: the seats go on.
        ok(&e.seat("", &["list"]).output().unwrap());
        fs::write(&e.config, kept).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_result_kuayle_didnt_take_is_not_lost() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x", "then": ["lead"]}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    e.tool("b", "task", serde_json::json!({"action": "next"}));
    let finish = || {
        e.tool(
            "b",
            "task",
            serde_json::json!({"action": "done", "id": id, "result": "built in out/"}),
        )
    };
    let next_steps = || {
        let s = kuayle.state.lock().unwrap();
        s["issues"].as_array().unwrap().len() - 1
    };
    // The comment, the status and the next step can each fail; asked again, it goes on from there.
    for (n, fail) in [
        "POST /issues/SW-1/comments",
        "PATCH /issues/SW-1",
        "POST /issues",
    ]
    .iter()
    .enumerate()
    {
        kuayle.state.lock().unwrap()["fail"] = serde_json::json!([fail]);
        let (said, err) = finish();
        assert!(err, "{fail}: {said}");
        if n < 2 {
            assert_eq!(
                kuayle.issue("SW-1")["status_info"]["category"],
                "started",
                "{fail}"
            );
        }
        assert_eq!(next_steps(), 0, "{fail}");
    }
    let (said, err) = finish();
    assert!(!err, "{said}");
    assert_eq!(kuayle.issue("SW-1")["status_info"]["category"], "completed");
    let comments = kuayle.state.lock().unwrap()["comments"].to_string();
    assert_eq!(comments.matches("built in out/").count(), 1, "{comments}");
    assert_eq!(next_steps(), 1);
    // Finished is finished.
    assert!(finish().1);
    assert_eq!(next_steps(), 1);
}

#[cfg(unix)]
#[test]
fn another_kuayle_board_shares_no_tasks_with_the_one_before() {
    let first = FakeKuayle::start();
    let e = kuayle_team(&first);
    let project = p(&e.home.join("proj-b"));
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "ours", "body": "x", "project": project}),
    );
    assert!(!err, "{said}");
    issue_by_hand(&first, "SW-9");
    let claim = |id: &str| {
        e.tool(
            "b",
            "task",
            serde_json::json!({"action": "claim", "id": id}),
        )
    };
    assert!(!claim("SW-9").1);
    let old = read(&e.home.join("data/team/tasks/SW-9.json"));

    let second = FakeKuayle::start();
    issue_by_hand(&second, "SW-1");
    issue_by_hand(&second, "SW-9");
    let c = read(&e.config).replace(&first.url, &second.url);
    fs::write(&e.config, c).unwrap();
    let out = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert!(!out.contains("proj-b") && !out.contains("ours"), "{out}");
    // It is still called what people call it, and the old board's record stays.
    let (said, err) = claim("SW-9");
    assert!(!err, "{said}");
    assert_eq!(second.issue("SW-9")["status_info"]["category"], "started");
    assert_eq!(read(&e.home.join("data/team/tasks/SW-9.json")), old);
}

#[cfg(unix)]
#[test]
fn an_issue_made_in_kuayle_gets_a_worktree_too() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    repo_at(&e.home.join("proj-b"));
    issue_by_hand(&kuayle, "SW-9");
    // The seat's first folder is the nested one.
    fs::remove_dir_all(e.home.join("proj-a/nested")).unwrap();
    let t = text(
        &e.seat("", &["team", "work", "b", "--once", "--worktree"])
            .output()
            .unwrap(),
    );
    assert!(!t.contains("not a task id"), "{t}");
    assert!(t.contains("branch seat/t-SW-9"), "{t}");
}

#[test]
fn a_session_move_that_fails_leaves_nothing_behind() {
    let e = session_env();
    // The record can be read, but not locked.
    fs::create_dir_all(e.home.join("data/sessions/moved.json.lock")).unwrap();
    let out = e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let left: Vec<_> = fs::read_dir(e.home.join(".seat-c/projects/-the-project"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn clean_project_leaves_a_list_it_doesnt_understand() {
    let e = setup();
    let local = e.home.join("old/.claude/settings.local.json");
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    let before = r#"{"permissions":{"allow":["Bash(ls -la)",{"tool":"Read"}]}}"#;
    fs::write(&local, before).unwrap();
    let out = e
        .seat("", &["clean", "--project", "~/old", "--apply", "--yes"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(read(&local), before);
}

#[cfg(unix)]
#[test]
fn a_handoff_without_its_state_is_not_an_open_one() {
    let e = setup();
    repo(&e);
    let (id, _) = handoff(&e, "half restored", &[]);
    fs::remove_file(e.home.join(format!("data/handoff/{id}/status.json"))).unwrap();
    let out = e
        .seat("proj-a", &["run", "a", "--handoff", &id])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success() && !t.contains("ARGS="), "{t}");
    assert!(t.contains("status.json"), "{t}");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("status.json"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_repository_that_cant_be_looked_through_gets_no_worktree() {
    use std::os::unix::fs::PermissionsExt;
    let e = team_env();
    let project = e.home.join("proj-b");
    repo_at(&project);
    let c = "enforcement = \"strict\"\n".to_string() + &read(&e.config);
    fs::write(&e.config, c).unwrap();
    let shut = project.join(".git/objects/shut");
    fs::create_dir_all(&shut).unwrap();
    let mode = |m| fs::set_permissions(&shut, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let (_, task, said) = work_in(&e, "b", &project, &["--worktree"]);
    mode(0o755);
    assert_eq!(task["status"], "failed", "{said}");
    assert!(said.contains("can't be read"), "{said}");
}

/// team_env with a secret every seat gets.
fn secret_env() -> Env {
    let e = team_env();
    reconfigure(
        &e,
        "[vault.REGION]",
        "[vault.TOKEN]\nkind = \"secret\"\ngrant = [\"*\"]\n[vault.REGION]",
    );
    e
}

/// A seat's secret as 0.21.1 stored it: by the seat's name alone.
fn old_secret(e: &Env, value: &str) {
    let dir = e.home.join("data/vault");
    fs::create_dir_all(&dir).unwrap();
    let map = serde_json::json!({ "TOKEN@b": value });
    fs::write(dir.join("secrets.json"), map.to_string()).unwrap();
    fs::write(dir.join("index.json"), "[\"TOKEN@b\"]").unwrap();
}

#[test]
fn removing_a_seat_leaves_the_secrets_of_another_configs_seat_of_that_name() {
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "theirs");
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    let there = |args: &[&str]| {
        let out = e
            .seat("", args)
            .env("SEATWISE_CONFIG", &other)
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let stored = || read(&e.home.join("data/vault/secrets.json"));
    let (done, t) = there(&["remove", "b", "--yes"]);
    assert!(done && t.contains("TOKEN") && t.contains("kept"), "{t}");
    assert!(stored().contains("theirs"), "{t}");
    // Nor does a new seat there get it, or delete it.
    let (done, t) = there(&["add", "b", "--config-dir", "~/.nb"]);
    assert!(done, "{t}");
    let (done, t) = there(&["vault", "reveal", "TOKEN", "--seat", "b"]);
    assert!(!done && !t.contains("theirs"), "{t}");
    assert!(stored().contains("theirs"));
    // Its own config deletes it.
    ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    assert!(!stored().contains("theirs"));
}

#[test]
fn a_secret_of_unknown_origin_stays_when_a_seat_is_removed() {
    let e = secret_env();
    old_secret(&e, "old");
    let t = ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    assert!(t.contains("kept") && t.contains("TOKEN"), "{t}");
    let stored = || read(&e.home.join("data/vault/secrets.json"));
    assert!(stored().contains("old"));
    // A new seat of the name asks, and may drop it.
    let add = |args: &[&str]| {
        let args = [&["add", "b", "--config-dir", "~/.new-b"], args].concat();
        e.seat("", &args).output().unwrap()
    };
    assert!(!add(&[]).status.success());
    ok(&add(&["--leftovers", "drop"]));
    assert!(!stored().contains("old"));
}

#[test]
fn a_new_seat_isnt_there_when_the_old_ones_leftovers_couldnt_be_dropped() {
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "old");
    let c = read(&e.config).replace("name = \"b\"", "name = \"other\"");
    let c = c.replace("\"b\"", "\"other\"");
    fs::write(&e.config, c.replace("b = \"us\"", "other = \"us\"")).unwrap();
    let before = read(&e.config);
    fs::write(e.home.join("data/vault/secrets.json"), "{damaged").unwrap();
    let out = e
        .seat(
            "",
            &[
                "add",
                "b",
                "--config-dir",
                "~/.new-b",
                "--leftovers",
                "drop",
            ],
        )
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(read(&e.config), before, "{}", text(&out));
}

#[test]
fn a_secret_that_couldnt_be_deleted_with_its_seat_fails_the_removal() {
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "old");
    fs::write(e.home.join("data/vault/secrets.json"), "{damaged").unwrap();
    let out = e.seat("", &["remove", "b", "--yes"]).output().unwrap();
    let t = text(&out);
    assert_eq!(out.status.code(), Some(1), "{t}");
    assert!(t.contains("still stored") && t.contains("TOKEN"), "{t}");
    assert!(!read(&e.config).contains("name = \"b\""), "{t}");
}

#[test]
fn a_secret_that_is_gone_from_its_store_isnt_replaced_by_the_shared_one() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "own-value");
    let file = e.home.join("data/vault/secrets.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    v.as_object_mut().unwrap().retain(|k, _| k == "TOKEN");
    fs::write(&file, v.to_string()).unwrap();
    repo_at(&e.home.join("proj-b"));
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    let pull = || {
        e.seat("proj-b", &["vault", "pull", "--all"])
            .output()
            .unwrap()
    };
    let out = pull();
    let t = text(&out);
    assert!(!out.status.success() && t.contains("TOKEN"), "{t}");
    assert!(!e.home.join("proj-b/.env.local").exists());
    // Unsetting it says that the shared one is meant.
    ok(&e
        .seat("", &["vault", "unset", "TOKEN", "--seat", "b"])
        .output()
        .unwrap());
    ok(&pull());
    assert!(read(&e.home.join("proj-b/.env.local")).contains("shared-value"));
}

#[test]
fn vault_pull_asks_the_projects_own_repository_whether_git_ignores_the_file() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "s3cret");
    repo_at(&e.home.join("proj-b"));
    let other = e.home.join("elsewhere");
    repo_at(&other);
    fs::write(other.join(".git/info/exclude"), ".env.local\n").unwrap();
    let out = e
        .seat("proj-b", &["vault", "pull", "--all"])
        .env("GIT_DIR", other.join(".git"))
        .env("GIT_WORK_TREE", e.home.join("proj-b"))
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success() && t.contains("ignored"), "{t}");
    assert!(!e.home.join("proj-b/.env.local").exists());
}

#[test]
fn vault_pull_doesnt_take_a_file_of_yours_for_its_own_because_it_reads_the_same() {
    let e = team_env();
    let file = e.home.join("proj-b/.env.local");
    let pull = || e.seat("proj-b", &["vault", "pull"]).output().unwrap();
    ok(&pull());
    let yours = read(&file);
    fs::remove_file(e.home.join("data/vault/pulled.json")).unwrap();
    ok(&pull());
    reconfigure(&e, "b = \"us\"", "b = \"asia\"");
    let out = pull();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(read(&file), yours);
}

#[cfg(unix)]
#[test]
fn a_shared_link_brings_nothing_of_another_seat() {
    for (from, refused) in [
        (".seat-a/CLAUDE.md", true),
        ("proj-a/notes.md", true),
        ("dotfiles/notes.md", false),
        ("proj-b/notes.md", false),
    ] {
        let e = setup_with("");
        let from = e.home.join(from);
        fs::create_dir_all(from.parent().unwrap()).unwrap();
        fs::write(&from, "THERE").unwrap();
        fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
        std::os::unix::fs::symlink(&from, e.home.join("shared/skills/s/SKILL.md")).unwrap();
        reconfigure(
            &e,
            "org_uuid = \"org-b\"",
            "org_uuid = \"org-b\"\n        share = [\"skills\"]",
        );
        let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
        let got = e.home.join(".seat-b/skills/s/SKILL.md").exists();
        assert_eq!(got, !refused, "{}: {t}", from.display());
        assert_eq!(t.contains("leads to"), refused, "{t}");
    }
}

#[cfg(unix)]
#[test]
fn a_new_seat_from_another_copies_no_login_through_a_link() {
    let e = setup_with("");
    fs::write(e.home.join(".seat-a/.credentials.json"), "LOGIN").unwrap();
    fs::create_dir_all(e.home.join(".seat-a/skills/s")).unwrap();
    std::os::unix::fs::symlink(
        e.home.join(".seat-a/.credentials.json"),
        e.home.join(".seat-a/skills/s/x.md"),
    )
    .unwrap();
    let out = e
        .seat("", &["add", "c", "--config-dir", "~/.c", "--from", "a"])
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success() && t.contains("leads to"), "{t}");
    assert!(!read(&e.config).contains("\"c\""), "{t}");
    assert!(!e.home.join(".c/skills/s/x.md").exists());
}

#[test]
fn a_shared_file_isnt_written_into_a_closed_project_inside_the_seats_folder() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
    fs::write(e.home.join("shared/skills/s/SKILL.md"), "SHARED").unwrap();
    fs::create_dir_all(e.home.join(".seat-b/skills/s")).unwrap();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        share = [\"skills\"]",
    );
    let c = read(&e.config) + "\n[[folder]]\npath = \"~/.seat-b/skills/s\"\nowner = \"none\"\n";
    fs::write(&e.config, c).unwrap();
    let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
    assert!(!e.home.join(".seat-b/skills/s/SKILL.md").exists(), "{t}");
    assert!(t.contains("closed to every seat"), "{t}");
}

#[cfg(unix)]
#[test]
fn kuayles_tasks_dont_become_the_local_boards() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "remote one", "body": "x"}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    let c = read(&e.config).replace("store = \"kuayle\"", "store = \"local\"");
    fs::write(&e.config, c).unwrap();
    let t = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert!(!t.contains("remote one"), "{t}");
    let (said, err) = e.tool(
        "b",
        "task",
        serde_json::json!({"action": "claim", "id": id}),
    );
    assert!(err, "{said}");
}

#[cfg(unix)]
#[test]
fn what_kuayle_took_without_an_answer_isnt_done_twice() {
    for (lost, no_scope) in [
        ("POST /issues/SW-1/comments", false),
        ("PATCH /issues/SW-1", false),
        ("POST /issues", false),
        ("POST /issues/SW-1/comments", true),
    ] {
        let kuayle = FakeKuayle::start();
        let e = kuayle_team(&kuayle);
        let (said, err) = e.tool(
            "a",
            "task",
            serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x", "then": ["lead"]}),
        );
        assert!(!err, "{said}");
        let id = task_id(&said);
        e.tool("b", "task", serde_json::json!({"action": "next"}));
        let finish = || {
            e.tool(
                "b",
                "task",
                serde_json::json!({"action": "done", "id": id, "result": "built <b>it</b> in out/"}),
            )
        };
        {
            let mut s = kuayle.state.lock().unwrap();
            s["lost"] = serde_json::json!([lost]);
            s["no_comments_scope"] = no_scope.into();
        }
        let (said, err) = finish();
        assert!(err, "{lost}: {said}");
        let (said, err) = finish();
        assert!(!err, "{lost}: {said}");
        let s = kuayle.state.lock().unwrap();
        assert_eq!(
            s["issues"][0]["status_info"]["category"], "completed",
            "{lost}"
        );
        // Where the token may not read comments, twice is better than never.
        assert_eq!(
            s["comments"].as_array().unwrap().len(),
            1 + usize::from(no_scope),
            "{lost}: {}",
            s["comments"]
        );
        assert_eq!(s["issues"].as_array().unwrap().len(), 2, "{lost}: {said}");
    }
}

#[cfg(unix)]
#[test]
fn a_new_task_kuayle_took_without_an_answer_keeps_its_chain() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    kuayle.state.lock().unwrap()["lost"] = serde_json::json!(["POST /issues"]);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x", "then": ["lead"]}),
    );
    assert!(err && said.contains("again"), "{said}");
    let (said, err) = e.tool("b", "task", serde_json::json!({"action": "next"}));
    assert!(!err && said.contains("build"), "{said}");
    let t = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert_eq!(t.matches("\"build\"").count(), 1, "{t}");
    assert!(t.contains("lead"), "{t}");
    assert_eq!(
        kuayle.state.lock().unwrap()["issues"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[cfg(unix)]
#[test]
fn a_kuayle_list_that_doesnt_say_whether_there_is_more_is_refused() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    issue_by_hand(&kuayle, "SW-9");
    kuayle.state.lock().unwrap()["odd_list"] = true.into();
    let out = e.seat("", &["team", "tasks"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success() && t.contains("more"), "{t}");
}

#[cfg(unix)]
#[test]
fn quitting_a_seats_desktop_never_quits_the_other_seat_on_the_same_data() {
    let e = setup_with("");
    // One folder under two names: the config refuses the same one twice, but takes these for two.
    let data = e.home.join("Library/Application Support/Claude");
    fs::create_dir_all(&data).unwrap();
    for (org, dir) in [("org-a", "default".to_string()), ("org-b", p(&data))] {
        reconfigure(
            &e,
            &format!("org_uuid = \"{org}\""),
            &format!("org_uuid = \"{org}\"\n        desktop = {{ user_data_dir = \"{dir}\" }}"),
        );
    }
    let ps = e.home.join("ps.txt");
    let killed = e.home.join("killed.txt");
    let kill = e.home.join("fake-kill");
    executable(
        &kill,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\n: > '{}'\n",
            killed.display(),
            ps.display()
        ),
    );
    let quit = |seat: &str, on: &str| {
        fs::write(
            &ps,
            format!(
                "300\tSun Nov 22 23:00:00 2026\t/Applications/Claude.app/Contents/MacOS/Claude --user-data-dir={}\tPATH=/usr/bin{on}\n",
                data.display()
            ),
        )
        .unwrap();
        e.seat("", &["desktop", seat, "--quit"])
            .env("SEATWISE_DESKTOP_PS", &ps)
            .env("SEATWISE_KILL", &kill)
            .output()
            .unwrap()
    };
    for on in ["", " SEATWISE_SEAT=b"] {
        let out = quit("a", on);
        let t = text(&out);
        assert!(!out.status.success() && t.contains("'b'"), "{on}: {t}");
        assert!(!killed.exists(), "{on}: {t}");
    }
    // Started on the seat, it is the seat's.
    ok(&quit("b", " SEATWISE_SEAT=b"));
    assert!(killed.exists());
}

#[cfg(unix)]
#[test]
fn mail_reaches_the_reader_or_stays_unread_when_the_tasks_cant_be_read() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    ok(&e
        .seat("", &["team", "send", "b", "the", "build", "is", "red"])
        .output()
        .unwrap());
    let inbox = || e.tool("b", "inbox", serde_json::json!({}));
    kuayle.state.lock().unwrap()["fail"] = serde_json::json!(["GET /teams"]);
    let (said, _) = inbox();
    assert!(
        said.contains("the build is red") && said.contains("tasks can't be read"),
        "{said}"
    );
    let (said, err) = inbox();
    assert!(!err && said.contains("No unread messages"), "{said}");
}

/// The same config under another name, with seat `seat`'s folder replaced: a second setup on one data folder.
fn second_config(e: &Env, seat: &str, dir: &str) -> PathBuf {
    let other = e.home.join("other.toml");
    let c = read(&e.config).replace(
        &format!("config_dir = \"~/.seat-{seat}\""),
        &format!("config_dir = \"~/{dir}\""),
    );
    assert!(c.contains(dir), "{c}");
    fs::write(&other, c).unwrap();
    fs::create_dir_all(e.home.join(dir)).unwrap();
    let login = e
        .home
        .join(format!(".seat-{seat}"))
        .join(".credentials.json");
    if login.exists() {
        fs::copy(&login, e.home.join(dir).join(".credentials.json")).unwrap();
    }
    let state = e.home.join(format!(".seat-{seat}")).join(".claude.json");
    if state.exists() {
        fs::copy(&state, e.home.join(dir).join(".claude.json")).unwrap();
    }
    other
}

#[cfg(unix)]
#[test]
fn a_seat_gets_no_snapshot_of_another_seat_of_its_name() {
    let e = setup_with("track = [\"CLAUDE.md\"]");
    fs::write(e.home.join(".seat-a/CLAUDE.md"), "FIRST").unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let other = second_config(&e, "a", ".second-a");
    let there = |args: &[&str]| {
        e.seat("proj-a", args)
            .env("SEATWISE_CONFIG", &other)
            .output()
            .unwrap()
    };
    ok(&there(&["run", "a"]));
    assert!(!e.home.join(".second-a/CLAUDE.md").exists());
    // Nor does it take the first one's place.
    fs::write(e.home.join(".second-a/CLAUDE.md"), "SECOND").unwrap();
    ok(&there(&["run", "a"]));
    fs::remove_file(e.home.join(".seat-a/CLAUDE.md")).unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert_eq!(read(&e.home.join(".seat-a/CLAUDE.md")), "FIRST");
}

#[cfg(unix)]
#[test]
fn a_login_is_never_snapshotted() {
    let e = setup_with("track = [\"CLAUDE.md\", \".Credentials.json\", \"auth.json\"]");
    fs::write(e.home.join(".seat-a/auth.json"), "LOGIN").unwrap();
    fs::write(e.home.join(".seat-a/CLAUDE.md"), "x").unwrap();
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("auth.json") && t.contains("login"), "{t}");
    fs::remove_file(e.home.join(".seat-a/auth.json")).unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!e.home.join(".seat-a/auth.json").exists());
    let kept = files_under(&e.home.join("data/snapshots"));
    assert!(
        kept.iter().any(|f| f.ends_with("CLAUDE.md"))
            && !kept
                .iter()
                .any(|f| f.to_lowercase().ends_with("s.json") || f.ends_with("auth.json")),
        "{kept:?}"
    );
    // A tracked file can hold keys: its copies are for the owner only.
    use std::os::unix::fs::PermissionsExt;
    let copy = kept.iter().find(|f| f.ends_with("CLAUDE.md")).unwrap();
    let mode = fs::metadata(copy).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
}

/// Every file under `dir`, whole paths.
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        match f.path() {
            d if d.is_dir() => out.extend(files_under(&d)),
            f => out.push(p(&f)),
        }
    }
    out
}

#[cfg(unix)]
#[test]
fn sync_restore_takes_each_file_from_its_own_history() {
    let e = setup_with("track = [\"notes.md\", \"my-notes.md\"]");
    let seat = |f: &str| e.home.join(".seat-a").join(f);
    let run = || ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    for (n, f) in ["notes.md", "my-notes.md"].iter().enumerate() {
        fs::write(seat(f), format!("{f} one")).unwrap();
        run();
        // The second one's history is the newer.
        std::thread::sleep(std::time::Duration::from_millis(1100 * n as u64));
        fs::write(seat(f), format!("{f} two")).unwrap();
        run();
    }
    ok(&e.seat("", &["sync", "restore", "a"]).output().unwrap());
    assert_eq!(read(&seat("notes.md")), "notes.md one");
    assert_eq!(read(&seat("my-notes.md")), "my-notes.md one");
}

#[cfg(unix)]
#[test]
fn a_purged_seats_snapshots_go_with_it() {
    let e = setup_with("track = [\"CLAUDE.md\"]");
    fs::write(e.home.join(".seat-b/CLAUDE.md"), "OLD").unwrap();
    ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    ok(&e
        .seat("", &["remove", "b", "--purge", "--yes"])
        .output()
        .unwrap());
    let kept = files_under(&e.home.join("data/snapshots"));
    assert!(
        !kept.iter().any(|f| read(Path::new(f)) == "OLD"),
        "{kept:?}"
    );
}

/// team_env with seat b on Codex, its `sandbox_mode` as given.
fn codex_b(mode: &str) -> (Env, PathBuf) {
    let e = setup_with("");
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        agent = \"codex\"",
    );
    let file = e.home.join(".seat-b/config.toml");
    fs::write(&file, format!("sandbox_mode = \"{mode}\"\n")).unwrap();
    (e, file)
}

#[test]
fn a_codex_seats_sandbox_isnt_loosened_by_another_seat_of_its_name() {
    let (e, file) = codex_b("danger-full-access");
    ok(&e.seat("", &["sandbox", "b", "read"]).output().unwrap());
    assert!(read(&file).contains("read-only"));
    let other = second_config(&e, "b", ".second-b");
    let theirs = e.home.join(".second-b/config.toml");
    fs::write(&theirs, "sandbox_mode = \"read-only\"\n").unwrap();
    let c = read(&other).replace("sandbox = \"read\"\n", "");
    assert!(!c.contains("sandbox ="), "{c}");
    fs::write(&other, c).unwrap();
    for _ in 0..2 {
        ok(&e
            .seat("", &["enable", "a"])
            .env("SEATWISE_CONFIG", &other)
            .output()
            .unwrap());
    }
    assert_eq!(read(&theirs), "sandbox_mode = \"read-only\"\n");
    // The first one still gets back what it had.
    ok(&e.seat("", &["sandbox", "b", "off"]).output().unwrap());
    assert!(read(&file).contains("danger-full-access"));
}

#[test]
fn a_codex_sandbox_changed_by_hand_isnt_taken_back() {
    let (e, file) = codex_b("danger-full-access");
    ok(&e.seat("", &["sandbox", "b", "write"]).output().unwrap());
    fs::write(&file, "sandbox_mode = \"read-only\"\n").unwrap();
    // Off in the config by hand, so that nothing puts the level back first.
    let c = read(&e.config).replace("sandbox = \"write\"\n", "");
    fs::write(&e.config, c).unwrap();
    ok(&e.seat("", &["enable", "a"]).output().unwrap());
    assert_eq!(read(&file), "sandbox_mode = \"read-only\"\n");
}

#[test]
fn each_config_has_its_own_secret_for_a_seat_of_one_name() {
    let e = secret_env();
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    let with = |config: &Path, args: &[&str]| {
        let out = e
            .seat("", args)
            .env("SEATWISE_CONFIG", config)
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let set = |config: &Path, value: &str| {
        use std::io::Write;
        let mut child = e
            .seat("", &["vault", "set", "TOKEN", "--seat", "b"])
            .env("SEATWISE_CONFIG", config)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{value}").unwrap();
        ok(&child.wait_with_output().unwrap());
    };
    let reveal = ["vault", "reveal", "TOKEN", "--seat", "b"];
    let unset = ["vault", "unset", "TOKEN", "--seat", "b"];
    set(&e.config, "first-value");
    let (done, t) = with(&other, &reveal);
    assert!(!done && !t.contains("first-value"), "{t}");
    assert!(with(&other, &unset).1.contains("no such value"));
    set(&other, "second-value");
    assert!(with(&other, &reveal).1.contains("second-value"));
    assert!(with(&e.config, &reveal).1.contains("first-value"));
    // Each removes its own, whichever goes first.
    assert!(with(&e.config, &["remove", "b", "--yes"]).0);
    assert!(with(&other, &reveal).1.contains("second-value"));
    assert!(with(&other, &unset).1.contains("value removed"));
    assert_eq!(read(&e.home.join("data/vault/secrets.json")).trim(), "{}");
}

#[test]
fn a_secret_of_a_config_that_moved_isnt_replaced_by_the_shared_one() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "own-value");
    let moved = e.home.join("moved.toml");
    fs::rename(&e.config, &moved).unwrap();
    repo_at(&e.home.join("proj-b"));
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    let out = e
        .seat("proj-b", &["vault", "pull", "--all"])
        .env("SEATWISE_CONFIG", &moved)
        .output()
        .unwrap();
    let t = text(&out);
    assert!(
        !out.status.success() && t.contains("TOKEN") && t.contains("vault set"),
        "{t}"
    );
    assert!(!e.home.join("proj-b/.env.local").exists());
}

#[test]
fn a_secret_isnt_replaced_while_whose_it_is_cant_be_recorded() {
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "before");
    fs::write(e.home.join("data/vault/owners.json"), "{damaged").unwrap();
    use std::io::Write;
    let mut child = e
        .seat("", &["vault", "set", "TOKEN", "--seat", "b"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "after").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let stored = read(&e.home.join("data/vault/secrets.json"));
    assert!(
        stored.contains("before") && !stored.contains("after"),
        "{stored}"
    );
}

#[test]
fn vault_pull_deletes_no_file_that_is_only_called_like_its_own() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "s3cret");
    let project = e.home.join("proj-b");
    repo_at(&project);
    fs::write(project.join(".gitignore"), ".env.local*\n").unwrap();
    let yours = project.join(".env.local.seatwise.tmp");
    fs::write(&yours, "MINE").unwrap();
    ok(&e
        .seat("proj-b", &["vault", "pull", "--all"])
        .output()
        .unwrap());
    assert_eq!(read(&yours), "MINE");
    // One a killed pull left, which is on record, goes.
    let left = project.join(".env.local.seatwise.0123.tmp");
    fs::write(&left, "TOKEN=s3cret").unwrap();
    let record = e.home.join("data/vault/pulled.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&record)).unwrap();
    for (_, one) in v.as_object_mut().unwrap() {
        one["staged"] = p(&left).into();
    }
    fs::write(&record, v.to_string()).unwrap();
    ok(&e
        .seat("proj-b", &["vault", "pull", "--all"])
        .output()
        .unwrap());
    assert!(!left.exists() && yours.exists());
    let rest: Vec<_> = fs::read_dir(&project)
        .unwrap()
        .flatten()
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .filter(|f| f.contains("tmp"))
        .collect();
    assert_eq!(rest, [".env.local.seatwise.tmp"]);
}

/// `seat` with a terminal, which macOS's `script` gives it.
#[cfg(target_os = "macos")]
#[test]
fn a_secret_replaced_while_the_removal_asks_stops_it() {
    use std::io::{Read, Write};
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "old");
    let seat = e.seat("", &["remove", "b"]);
    let mut cmd = Command::new("/usr/bin/script");
    cmd.args(["-q", "/dev/null"])
        .arg(seat.get_program())
        .args(seat.get_args())
        .current_dir(seat.get_current_dir().unwrap());
    for (k, v) in seat.get_envs() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut said = Vec::new();
    let mut byte = [0];
    while !String::from_utf8_lossy(&said).contains("[y/N]") {
        assert_eq!(
            out.read(&mut byte).unwrap(),
            1,
            "{}",
            String::from_utf8_lossy(&said)
        );
        said.push(byte[0]);
    }
    set_secret(&e, &["TOKEN", "--seat", "b"], "new");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"y\n").unwrap();
    stdin.flush().unwrap();
    out.read_to_end(&mut said).unwrap();
    drop(stdin);
    child.wait().unwrap();
    let said = String::from_utf8_lossy(&said);
    assert!(said.contains("changed meanwhile"), "{said}");
    assert!(read(&e.config).contains("name = \"b\""));
    assert!(read(&e.home.join("data/vault/secrets.json")).contains("new"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_new_data_folder_has_its_own_keychain_name_whatever_store_comes_first() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "x");
    let name = read(&e.home.join("data/vault/keychain.json"));
    assert!(name.contains("seatwise-vault-"), "{name}");
}

#[cfg(unix)]
#[test]
fn leftovers_stay_when_no_new_config_can_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let e = secret_env();
    old_secret(&e, "old");
    ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    let add = || {
        let args = ["add", "b", "--config-dir", "~/.nb", "--leftovers", "drop"];
        e.seat("", &args).output().unwrap()
    };
    let stored = || read(&e.home.join("data/vault/secrets.json"));
    // What can be seen before is: nothing goes.
    fs::set_permissions(&e.config, fs::Permissions::from_mode(0o444)).unwrap();
    let t = text(&add());
    assert!(t.contains("read-only") && !t.contains("already"), "{t}");
    assert!(stored().contains("old"), "{t}");
    fs::set_permissions(&e.config, fs::Permissions::from_mode(0o644)).unwrap();
    // A folder that takes no new file.
    fs::set_permissions(&e.home, fs::Permissions::from_mode(0o555)).unwrap();
    let out = add();
    fs::set_permissions(&e.home, fs::Permissions::from_mode(0o755)).unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(!t.contains("deleted"), "{t}");
    assert!(stored().contains("old"), "{t}");
    let t = ok(&add());
    assert!(t.contains("deleted from the earlier seat"), "{t}");
    assert!(!stored().contains("old"), "{t}");
    let names = fs::read_dir(&e.home).unwrap();
    let mut names = names.map(|f| f.unwrap().file_name().to_string_lossy().into_owned());
    assert!(!names.any(|n| n.ends_with(".tmp")));
}

#[test]
fn a_config_doesnt_take_back_another_ones_project_preset() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("proj-b/.git")).unwrap();
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    ok(&e
        .seat(
            "proj-b",
            &["group", "add", "--preset", "build", "--apply", "project"],
        )
        .output()
        .unwrap());
    let local = e.home.join("proj-b/.claude/settings.local.json");
    let before = read(&local);
    assert!(before.contains("acceptEdits"));
    let there = |dir: &str, args: &[&str]| {
        ok(&e
            .seat(dir, args)
            .env("SEATWISE_CONFIG", &other)
            .output()
            .unwrap())
    };
    there("", &["disable", "a"]);
    there("proj-b", &["run", "b"]);
    assert_eq!(read(&local), before);
}

#[test]
fn a_shared_folder_brings_no_other_seats_project_that_lies_in_it() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("shared/skills/s")).unwrap();
    fs::write(e.home.join("shared/skills/s/SKILL.md"), "THEIRS").unwrap();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        share = [\"skills\"]",
    );
    let c = read(&e.config) + "\n[[folder]]\npath = \"~/shared/skills/s\"\nowner = \"a\"\n";
    fs::write(&e.config, c).unwrap();
    let t = text(&e.seat("", &["team", "sync"]).output().unwrap());
    assert!(!e.home.join(".seat-b/skills/s/SKILL.md").exists(), "{t}");
    assert!(t.contains("a folder of seat 'a'"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_task_kuayle_never_got_isnt_taken_for_an_issue_that_reads_the_same() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    issue_by_hand(&kuayle, "SW-9");
    kuayle.state.lock().unwrap()["fail"] = serde_json::json!(["POST /issues"]);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "from the board", "body": "people wrote it", "then": ["lead"]}),
    );
    assert!(err, "{said}");
    let t = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert_eq!(t.matches("\"from the board\"").count(), 2, "{t}");
}

#[cfg(unix)]
#[test]
fn a_result_kuayle_took_without_an_answer_is_kept_for_the_next_try() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x", "then": ["lead"]}),
    );
    let id = task_id(&said);
    e.tool("b", "task", serde_json::json!({"action": "next"}));
    kuayle.state.lock().unwrap()["lost"] = serde_json::json!(["POST /issues/SW-1/comments"]);
    let done = |result: &str| {
        e.tool(
            "b",
            "task",
            serde_json::json!({"action": "done", "id": id, "result": result}),
        )
    };
    assert!(done("built in out/").1);
    // Asked again without one, by a person.
    ok(&e.seat("", &["team", "done", &id]).output().unwrap());
    let s = kuayle.state.lock().unwrap();
    assert_eq!(s["comments"].as_array().unwrap().len(), 1);
    let step = &s["issues"][1]["description"];
    assert!(step.as_str().unwrap().contains("built in out/"), "{step}");
    // What tells the issue apart is seatwise's, not part of the task.
    drop(s);
    let t = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert!(!t.contains("seatwise task"), "{t}");
}

/// `seat` with another config on the same data folder.
fn with_config(e: &Env, config: &Path, dir: &str, args: &[&str]) -> (bool, String) {
    let out = e
        .seat(dir, args)
        .env("SEATWISE_CONFIG", config)
        .output()
        .unwrap();
    (out.status.success(), text(&out))
}

#[cfg(unix)]
#[test]
fn snapshots_kept_by_a_name_alone_are_never_used() {
    // One file reads the same as in the seat, which proves nothing: the other one is another seat's.
    let e = setup_with("track = [\"CLAUDE.md\", \"settings.json\"]");
    for (dir, file, body) in [
        ("snapshots", "CLAUDE.md", "SHARED"),
        ("snapshots", "settings.json", "{\"model\": \"theirs\"}"),
        ("history", "000000000001-000-CLAUDE.md", "THEIRS"),
    ] {
        let old = e.home.join("data").join(dir).join("a");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(file), body).unwrap();
    }
    fs::write(e.home.join(".seat-a/CLAUDE.md"), "SHARED").unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let settings = e.home.join(".seat-a/settings.json");
    assert!(
        !settings.exists() || !read(&settings).contains("theirs"),
        "restored"
    );
    let out = e.seat("", &["sync", "restore", "a"]).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success() && t.contains("no history"), "{t}");
    assert!(t.contains("history/a"), "where the old ones are: {t}");
    assert_eq!(read(&e.home.join(".seat-a/CLAUDE.md")), "SHARED");
    assert!(e.home.join("data/snapshots/a/settings.json").exists());
}

#[cfg(unix)]
#[test]
fn a_tracked_link_to_a_login_is_not_snapshotted() {
    let e = setup_with("track = [\"notes.json\"]");
    let seat = e.home.join(".seat-a");
    std::os::unix::fs::symlink(".credentials.json", seat.join("notes.json")).unwrap();
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("notes.json holds a login"), "{t}");
    let kept = files_under(&e.home.join("data/snapshots"));
    assert!(kept.is_empty(), "{kept:?}");
}

#[test]
fn a_codex_sandbox_record_kept_by_a_name_alone_is_never_used() {
    let (e, file) = codex_b("read-only");
    let old = e.home.join("data/sandbox/b.json");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let theirs = r#"{"level":"read","codex_before":"danger-full-access"}"#;
    fs::write(&old, theirs).unwrap();
    ok(&e.seat("", &["sandbox", "b", "read"]).output().unwrap());
    let t = ok(&e.seat("", &["sandbox", "b", "off"]).output().unwrap());
    assert_eq!(read(&file), "sandbox_mode = \"read-only\"\n");
    assert!(t.contains("read-only"), "what stays is said: {t}");
    assert_eq!(read(&old), theirs);
}

#[test]
fn a_claude_sandbox_that_isnt_seatwises_stays_and_is_named_when_the_level_goes() {
    let e = setup_with("");
    let file = e.home.join(".seat-a/settings.json");
    ok(&e.seat("", &["sandbox", "a", "write"]).output().unwrap());
    // As after an update from 0.21.1: the settings are there, the record is by the name alone.
    let records = e.home.join("data/sandbox");
    let at = files_in(&records)
        .into_iter()
        .find(|f| f.contains("a@") && f.ends_with(".json"))
        .unwrap();
    fs::rename(records.join(at), records.join("a.json")).unwrap();
    ok(&e.seat("", &["enable", "a"]).output().unwrap());
    let t = ok(&e.seat("", &["sandbox", "a", "off"]).output().unwrap());
    assert!(read(&file).contains("sandbox"));
    assert!(t.contains("settings.json") && t.contains("still"), "{t}");
}

/// The names of the files in a folder.
fn files_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .collect()
}

const DOCS: &str =
    "[vault.docs]\nkind = \"connector\"\ncommand = \"docs-server\"\ngrant = [\"b\"]\n";

#[test]
fn a_server_of_yours_isnt_removed_for_having_an_old_records_name() {
    let e = team_env();
    let state = e.home.join(".seat-a/.claude.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&state)).unwrap();
    v["mcpServers"]["docs"] = serde_json::json!({"type": "stdio", "command": "mine"});
    v["mcpServers"]["seatwise"] = serde_json::json!({"type": "stdio", "command": "/old/seat", "args": ["mcp", "--seat", "a"]});
    fs::write(&state, v.to_string()).unwrap();
    let old = e.home.join("data/team/wired/a.json");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, r#"["seatwise", "docs"]"#).unwrap();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let v: serde_json::Value = serde_json::from_str(&read(&state)).unwrap();
    assert_eq!(v["mcpServers"]["docs"]["command"], "mine", "{v}");
    assert_ne!(v["mcpServers"]["seatwise"]["command"], "/old/seat", "{v}");
}

#[test]
fn a_connector_wired_before_records_had_folders_is_known_by_what_it_is() {
    let e = team_env();
    let state = e.home.join(".seat-b/.claude.json");
    let wire = || {
        let mut v: serde_json::Value = serde_json::from_str(&read(&state)).unwrap();
        v["mcpServers"]["docs"] = serde_json::json!({
            "type": "stdio", "command": "/old/seat", "args": ["vault", "run", "docs", "--seat", "b"]
        });
        fs::write(&state, v.to_string()).unwrap();
    };
    let docs = || -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(&read(&state)).unwrap();
        v["mcpServers"]["docs"].clone()
    };
    // No longer granted: it goes. Granted: it is brought up to date.
    wire();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    assert!(docs().is_null(), "{}", docs());
    let c = read(&e.config);
    fs::write(&e.config, format!("{c}\n{DOCS}")).unwrap();
    wire();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    assert!(docs()["command"].is_string(), "{}", docs());
    assert_ne!(docs()["command"], "/old/seat");
}

#[cfg(unix)]
#[test]
fn codex_starts_the_team_tools_with_the_config_and_data_in_use() {
    let e = team_env();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        agent = \"codex\"",
    );
    // As `codex mcp add` does: --env before the name's command.
    let codex = e.home.join("codex.sh");
    let file = e.home.join(".seat-b/config.toml");
    executable(
        &codex,
        r#"#!/bin/sh
echo "$@" >> "$SEATWISE_HOME/codex.log"
[ "$1 $2" = "mcp add" ] || { [ "$1 $2" = "mcp remove" ] && : > "$CODEX_HOME/config.toml"; exit 0; }
name=$3; shift 3; env=""
while [ "$1" = --env ]; do env="$env${env:+, }${2%%=*} = \"${2#*=}\""; shift 2; done
shift; cmd=$1; shift; args=""
for a in "$@"; do args="$args${args:+, }\"$a\""; done
printf '[mcp_servers.%s]\ncommand = "%s"\nargs = [%s]\nenv = { %s }\n' "$name" "$cmd" "$args" "$env" > "$CODEX_HOME/config.toml"
"#,
    );
    let sync = || {
        ok(&e
            .seat("", &["team", "sync"])
            .env("SEATWISE_CODEX", &codex)
            .output()
            .unwrap())
    };
    sync();
    let env = || {
        let t: toml::Table = read(&file).parse().unwrap();
        t["mcp_servers"]["seatwise"]["env"].clone()
    };
    let now = env();
    assert_eq!(now["SEATWISE_SEAT"].as_str(), Some("b"), "{now}");
    assert_eq!(now["SEATWISE_CONFIG"].as_str(), Some(&*p(&e.config)));
    assert_eq!(
        now["SEATWISE_DATA"].as_str(),
        Some(&*p(&e.home.join("data")))
    );
    // Wired without them by an earlier seatwise: put right, once.
    let t = read(&file);
    let at = t.find("env =").unwrap();
    fs::write(
        &file,
        format!("{}env = {{ SEATWISE_SEAT = \"b\" }}\n", &t[..at]),
    )
    .unwrap();
    sync();
    assert_eq!(env(), now);
    let log = || read(&e.home.join("codex.log"));
    let before = log();
    sync();
    assert_eq!(log(), before, "nothing more to do");
}

#[test]
fn a_relative_config_is_the_one_of_the_folder_seat_was_started_in() {
    let e = secret_env();
    let value = |dir: &str| format!("value-of-{dir}");
    for dir in ["proj-a", "proj-b"] {
        fs::copy(&e.config, e.home.join(dir).join("seat.toml")).unwrap();
    }
    let run = |dir: &str, args: &[&str]| {
        let mut c = e.seat(dir, args);
        c.env("SEATWISE_CONFIG", "seat.toml");
        c
    };
    for dir in ["proj-a", "proj-b"] {
        use std::io::Write;
        let mut child = run(dir, &["vault", "set", "TOKEN", "--seat", "b"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{}", value(dir)).unwrap();
        ok(&child.wait_with_output().unwrap());
    }
    for dir in ["proj-a", "proj-b"] {
        let args = ["vault", "reveal", "TOKEN", "--seat", "b"];
        assert!(ok(&run(dir, &args).output().unwrap()).contains(&value(dir)));
        // By its whole path it is the same one.
        let (_, t) = with_config(&e, &e.home.join(dir).join("seat.toml"), "", &args);
        assert!(t.contains(&value(dir)), "{t}");
    }
}

#[test]
fn a_secret_stays_one_configs_when_the_record_of_owners_is_lost() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "own-value");
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    fs::remove_file(e.home.join("data/vault/owners.json")).unwrap();
    let reveal = ["vault", "reveal", "TOKEN", "--seat", "b"];
    let (_, t) = with_config(&e, &other, "", &reveal);
    assert!(!t.contains("own-value"), "{t}");
    let (done, t) = with_config(&e, &e.config, "", &reveal);
    assert!(done && t.contains("own-value"), "{t}");
    let (_, t) = with_config(&e, &other, "", &["remove", "b", "--yes"]);
    assert!(
        read(&e.home.join("data/vault/secrets.json")).contains("own-value"),
        "{t}"
    );
}

#[test]
fn a_second_config_that_moved_doesnt_get_the_shared_secret_either() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "first-value");
    let other = e.home.join("other.toml");
    fs::rename(&e.config, &other).unwrap();
    let set = |config: &Path, value: &str| {
        use std::io::Write;
        let mut child = e
            .seat("", &["vault", "set", "TOKEN", "--seat", "b"])
            .env("SEATWISE_CONFIG", config)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{value}").unwrap();
        ok(&child.wait_with_output().unwrap());
    };
    set(&other, "second-value");
    fs::copy(&other, &e.config).unwrap(); // the first one is there as well
    let moved = e.home.join("moved.toml");
    fs::rename(&other, &moved).unwrap();
    repo_at(&e.home.join("proj-b"));
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    let (done, t) = with_config(&e, &moved, "proj-b", &["vault", "pull", "--all"]);
    assert!(
        !done && t.contains("other.toml") && t.contains("vault set"),
        "{t}"
    );
    assert!(!e.home.join("proj-b/.env.local").exists());
}

#[test]
fn an_older_secret_that_comes_back_when_a_new_one_goes_is_named() {
    let e = secret_env();
    old_secret(&e, "old-value");
    let reveal = ["vault", "reveal", "TOKEN", "--seat", "b"];
    let unset = ["vault", "unset", "TOKEN", "--seat", "b"];
    assert!(
        with_config(&e, &e.config, "", &reveal)
            .1
            .contains("old-value")
    );
    set_secret(&e, &["TOKEN", "--seat", "b"], "new-value");
    assert!(
        with_config(&e, &e.config, "", &reveal)
            .1
            .contains("new-value")
    );
    let (done, t) = with_config(&e, &e.config, "", &unset);
    assert!(done && t.contains("older"), "{t}");
    assert!(
        with_config(&e, &e.config, "", &reveal)
            .1
            .contains("old-value")
    );
    let all = [&unset[..], &["--every-config"]].concat();
    let (done, t) = with_config(&e, &e.config, "", &all);
    assert!(done && !t.contains("used again"), "{t}");
    assert!(!with_config(&e, &e.config, "", &reveal).0);
}

#[test]
fn two_configs_dont_replace_each_others_project_preset() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("proj-b/.git")).unwrap();
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    let add = |preset| ["group", "add", "--preset", preset, "--apply", "project"];
    ok(&e.seat("proj-b", &add("build")).output().unwrap());
    let local = e.home.join("proj-b/.claude/settings.local.json");
    let before = read(&local);
    assert!(before.contains("acceptEdits"));
    let (done, t) = with_config(&e, &other, "proj-b", &add("explore"));
    assert!(
        done && t.contains("config.toml"),
        "whose it is, is said: {t}"
    );
    assert_eq!(read(&local), before);
    // A session on the other config still gets its own preset, for itself.
    let (done, t) = with_config(&e, &other, "proj-b", &["run", "b"]);
    assert!(done && t.contains("\"defaultMode\":\"plan\""), "{t}");
    assert_eq!(read(&local), before);
    // Once the first one takes its preset back, there is room.
    let c = read(&e.config).replace("apply = \"project\"", "apply = \"session\"");
    fs::write(&e.config, c).unwrap();
    ok(&e.seat("", &["enable", "a"]).output().unwrap());
    assert!(!read(&local).contains("acceptEdits"));
    with_config(&e, &other, "proj-b", &["run", "b"]);
    assert!(read(&local).contains("plan"));
}

#[test]
fn a_seat_that_is_added_isnt_called_not_added_when_another_one_couldnt_be_settled() {
    let e = secret_env();
    old_secret(&e, "old");
    ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    let cfg = read(&e.config).replace("seats = [\"a\"]", "seats = [\"a\"]\nsandbox = \"read\"");
    fs::write(&e.config, cfg).unwrap();
    fs::create_dir_all(e.home.join(".seat-a/settings.json")).unwrap();
    let out = e
        .seat(
            "",
            &["add", "b", "--config-dir", "~/.nb", "--leftovers", "drop"],
        )
        .output()
        .unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        !t.contains("wasn't added") && t.contains("seat 'b' added"),
        "{t}"
    );
    assert!(
        t.contains("seat 'a'") && t.contains("the config is written"),
        "{t}"
    );
    assert!(read(&e.config).contains("~/.nb"));
    // The rest of adding it is done too.
    assert!(e.home.join(".nb/settings.json").exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn adding_a_seat_whose_folder_cant_be_reached_deletes_none_of_its_records() {
    let e = setup_with("track = [\"CLAUDE.md\"]");
    reconfigure(&e, "\"~/.seat-b\"", "\"~/drive/b\"");
    fs::create_dir_all(e.home.join("drive")).unwrap();
    fs::rename(e.home.join(".seat-b"), e.home.join("drive/b")).unwrap();
    fs::write(e.home.join("drive/b/CLAUDE.md"), "MINE").unwrap();
    ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    let kept = || files_under(&e.home.join("data/snapshots"));
    let before = kept();
    assert_eq!(before.len(), 1, "{before:?}");
    // Out of the config by hand, and the drive is out too.
    let c = read(&e.config);
    let at = c.find("[[seat]]\n        name = \"b\"").unwrap();
    let end = at + c[at..].find("[[folder]]").unwrap();
    let c = format!("{}{}", &c[..at], &c[end..]).replace("owner = \"b\"", "owner = \"a\"");
    fs::write(&e.config, c).unwrap();
    fs::rename(e.home.join("drive"), e.home.join("unplugged")).unwrap();
    let add = || {
        e.seat("", &["add", "b", "--config-dir", "~/drive/b"])
            .output()
            .unwrap()
    };
    let out = add();
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(kept(), before);
    fs::rename(e.home.join("unplugged"), e.home.join("drive")).unwrap();
    assert!(ok(&add()).contains("adopted"));
    assert_eq!(kept(), before);
}

#[test]
fn a_seat_name_that_differs_in_capitals_only_is_refused() {
    let e = setup_with("");
    for name in ["B", "Alpha"] {
        let out = e.seat("", &["add", name]).output().unwrap();
        let t = text(&out);
        assert!(!out.status.success() && t.contains("capitals"), "{t}");
    }
    // One that is there already goes on working, and doctor says so.
    let c = read(&e.config) + "\n[[seat]]\nname = \"B\"\nconfig_dir = \"~/.seat-bb\"\n";
    fs::write(&e.config, c).unwrap();
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("capitals"), "{t}");
}

#[cfg(unix)]
#[test]
fn what_people_write_below_the_line_of_seatwise_in_an_issue_reaches_the_task() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "the first part"}),
    );
    assert!(!err, "{said}");
    let id = task_id(&said);
    let tasks = || {
        ok(&e
            .seat("", &["team", "tasks", "--all", "--json"])
            .output()
            .unwrap())
    };
    let describe = |text: String| {
        kuayle.state.lock().unwrap()["issues"][0]["description"] = text.into();
    };
    for text in [
        format!("the first part\n\n(seatwise task {id})\n\nand don't touch main"),
        format!("<p>the first part</p><p>(seatwise task {id})</p><p>and don't touch main</p>"),
        format!("the first part\n\n\\(seatwise task {id}\\)\n\nand don't touch main"),
    ] {
        describe(text);
        let t = tasks();
        assert!(
            t.contains("the first part") && t.contains("don't touch main"),
            "{t}"
        );
        assert!(!t.contains("seatwise task"), "{t}");
    }
    // Written about, it isn't seatwise's line.
    describe("compare with (seatwise task t-1) before you start".into());
    assert!(tasks().contains("compare with (seatwise task t-1) before you start"));
}

#[cfg(unix)]
#[test]
fn an_issue_that_only_mentions_a_task_isnt_taken_for_it() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    kuayle.state.lock().unwrap()["fail"] = serde_json::json!(["POST /issues"]);
    let (said, err) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x", "then": ["lead"]}),
    );
    assert!(err, "{said}");
    let records = e.home.join("data/team/tasks");
    let record = files_in(&records)
        .into_iter()
        .find(|f| f.ends_with(".json"))
        .unwrap();
    let id = record.trim_end_matches(".json");
    issue_by_hand(&kuayle, "SW-9");
    kuayle.state.lock().unwrap()["issues"][0]["description"] =
        format!("where did (seatwise task {id}) go?").into();
    let t = ok(&e
        .seat("", &["team", "tasks", "--all", "--json"])
        .output()
        .unwrap());
    assert!(
        t.contains("\"build\"") && t.contains("from the board"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn a_kuayle_task_of_before_boards_were_kept_needs_both_title_and_text_to_match() {
    for (title, body, ours) in [
        ("ours", "x", true),
        ("ours", "another board's", false),
        ("something else", "x", false),
    ] {
        let kuayle = FakeKuayle::start();
        let e = kuayle_team(&kuayle);
        let project = p(&e.home.join("proj-b"));
        let (said, err) = e.tool(
            "a",
            "task",
            serde_json::json!({"action": "new", "to": "dev", "title": "ours", "body": "x", "project": project}),
        );
        assert!(!err, "{said}");
        let record = e
            .home
            .join(format!("data/team/tasks/{}.json", task_id(&said)));
        let mut t: serde_json::Value = serde_json::from_str(&read(&record)).unwrap();
        t.as_object_mut().unwrap().remove("board").unwrap();
        fs::write(&record, t.to_string()).unwrap();
        {
            let mut s = kuayle.state.lock().unwrap();
            s["issues"][0]["title"] = title.into();
            s["issues"][0]["description"] = body.into();
        }
        let t = ok(&e
            .seat("", &["team", "tasks", "--all", "--json"])
            .output()
            .unwrap());
        assert!(t.contains(title), "{t}");
        assert_eq!(t.contains("proj-b"), ours, "{title}, {body}: {t}");
    }
}

#[cfg(unix)]
#[test]
fn a_result_given_to_kuayle_isnt_reused_for_another_outcome() {
    // Its answer was lost, or it was there and the status wasn't.
    for (key, what) in [
        ("lost", "POST /issues/SW-1/comments"),
        ("fail", "PATCH /issues/SW-1"),
    ] {
        let kuayle = FakeKuayle::start();
        let e = kuayle_team(&kuayle);
        let (said, _) = e.tool(
            "a",
            "task",
            serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x"}),
        );
        let id = task_id(&said);
        e.tool("b", "task", serde_json::json!({"action": "next"}));
        kuayle.state.lock().unwrap()[key] = serde_json::json!([what]);
        let failed = e.tool(
            "b",
            "task",
            serde_json::json!({"action": "fail", "id": id, "result": "tests are red"}),
        );
        assert!(failed.1, "{what}: {}", failed.0);
        let person = |args: &[&str]| e.seat("", args).output().unwrap();
        let out = person(&["team", "done", &id]);
        assert!(!out.status.success(), "{what}: {}", text(&out));
        assert!(text(&out).contains("say what came of"), "{}", text(&out));
        // The same outcome again needs no result: it is on record.
        ok(&person(&["team", "fail", &id]));
        let s = kuayle.state.lock().unwrap();
        assert_eq!(s["comments"].as_array().unwrap().len(), 1, "{what}");
        assert!(s["comments"].to_string().contains("failed"), "{what}");
    }
}

#[cfg(unix)]
#[test]
fn the_same_result_with_another_outcome_is_told_to_kuayle_again() {
    let kuayle = FakeKuayle::start();
    let e = kuayle_team(&kuayle);
    let (said, _) = e.tool(
        "a",
        "task",
        serde_json::json!({"action": "new", "to": "dev", "title": "build", "body": "x"}),
    );
    let id = task_id(&said);
    e.tool("b", "task", serde_json::json!({"action": "next"}));
    kuayle.state.lock().unwrap()["fail"] = serde_json::json!(["PATCH /issues/SW-1"]);
    ok_not(
        &e.seat("", &["team", "done", &id, "see out/"])
            .output()
            .unwrap(),
    );
    ok(&e
        .seat("", &["team", "fail", &id, "see out/"])
        .output()
        .unwrap());
    let s = kuayle.state.lock().unwrap();
    let c = s["comments"].to_string();
    assert!(c.contains("failed (b): see out/"), "{c}");
}

fn ok_not(out: &Output) {
    assert!(!out.status.success(), "{}", text(out));
}

/// The installer builds and puts `seat` in place. What people wrote into the skills isn't its business.
#[cfg(unix)]
#[test]
fn installing_from_source_replaces_no_skill() {
    let e = setup_with("");
    let repo = e.home.join("checkout");
    fs::create_dir_all(repo.join("scripts")).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
    executable(&repo.join("scripts/install.sh"), read(&script));
    fs::write(repo.join("Cargo.toml"), "version = \"9.9.9\"\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    let bin = e.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = e.home.join("seat.log");
    executable(&bin.join("cargo"), "#!/bin/sh\nexit 0\n");
    // Another `seat` comes first on PATH: not the one that was just built.
    executable(
        &bin.join("seat"),
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\necho 'seat 0.1.0'\n",
            log.display()
        ),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new("bash")
        .arg(repo.join("scripts/install.sh"))
        .arg(".")
        .env("PATH", path)
        .output()
        .unwrap();
    let t = ok(&out);
    assert!(!read(&log).contains("skills"), "{}", read(&log));
    assert!(t.contains("doctor --fix"), "{t}");
    assert!(
        t.contains("9.9.9") && t.contains(&p(&bin.join("seat"))),
        "which one runs is said: {t}"
    );
}

#[test]
fn a_seats_setup_inside_another_ones_is_guarded_and_no_new_one_is_made() {
    let e = setup_with("enforcement = \"strict\"");
    reconfigure(&e, "\"~/.seat-b\"", "\"~/.seat-a/second\"");
    let inner = e.home.join(".seat-a/second");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("history.jsonl"), "{}\n").unwrap();
    let reads = |seat: &str, file: &Path| {
        let input = serde_json::json!({
            "tool_name": "Read", "tool_input": { "file_path": p(file) }, "cwd": p(&e.home.join("start"))
        });
        e.hook("tool", seat, input).status.code()
    };
    assert_eq!(reads("a", &inner.join("history.jsonl")), Some(2));
    assert_eq!(reads("b", &inner.join("history.jsonl")), Some(0));
    assert_eq!(reads("a", &e.home.join(".seat-a/history.jsonl")), Some(0));
    assert_eq!(reads("b", &e.home.join(".seat-a/history.jsonl")), Some(2));
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("inside the setup folder of"), "{t}");
    for dir in ["~/.seat-a/third", "~"] {
        let out = e
            .seat("", &["add", "c", "--config-dir", dir])
            .output()
            .unwrap();
        ok_not(&out);
        assert!(text(&out).contains("setup folder"), "{}", text(&out));
    }
}

/// The MCP servers of a Claude seat.
fn servers(e: &Env, seat: &str) -> serde_json::Value {
    let file = e.home.join(format!(".seat-{seat}/.claude.json"));
    let v: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    v["mcpServers"].clone()
}

fn set_server(e: &Env, seat: &str, name: &str, def: serde_json::Value) {
    let file = e.home.join(format!(".seat-{seat}/.claude.json"));
    let mut v: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    v["mcpServers"][name] = def;
    fs::write(&file, v.to_string()).unwrap();
}

#[test]
fn a_server_put_in_place_of_seatwises_is_left_alone() {
    let e = team_env();
    let c = read(&e.config);
    fs::write(&e.config, format!("{c}\n{DOCS}")).unwrap();
    let sync = || ok(&e.seat("", &["team", "sync"]).output().unwrap());
    sync();
    assert!(servers(&e, "b")["docs"].is_object());
    let mine = serde_json::json!({"type": "stdio", "command": "mine", "args": ["docs"]});
    set_server(&e, "b", "docs", mine.clone());
    let t = sync();
    assert_eq!(servers(&e, "b")["docs"], mine, "still granted: {t}");
    assert!(t.contains("its own MCP server 'docs'"), "{t}");
    fs::write(&e.config, &c).unwrap();
    sync();
    assert_eq!(servers(&e, "b")["docs"], mine, "no longer granted");
}

#[test]
fn a_server_of_yours_called_seatwise_or_called_like_it_is_left_alone() {
    let e = team_env();
    let mine = serde_json::json!({"type": "stdio", "command": "mine", "args": ["serve"]});
    // The arguments seatwise uses, for another program.
    let alike = serde_json::json!({"type": "stdio", "command": "/x/keeper", "args": ["vault", "run", "docs", "--seat", "a"]});
    set_server(&e, "a", "seatwise", mine.clone());
    set_server(&e, "a", "docs", alike.clone());
    let t = ok(&e.seat("", &["team", "sync"]).output().unwrap());
    assert_eq!(servers(&e, "a")["seatwise"], mine, "{t}");
    assert_eq!(servers(&e, "a")["docs"], alike, "{t}");
    assert!(
        t.contains("'seatwise'") && t.contains("team tools aren't"),
        "{t}"
    );
}

#[test]
fn what_you_added_to_a_wired_server_survives_its_update() {
    let e = team_env();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let mut def = servers(&e, "a")["seatwise"].clone();
    def["command"] = "/old/seat".into();
    def["timeout"] = 5.into();
    set_server(&e, "a", "seatwise", def);
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let now = servers(&e, "a")["seatwise"].clone();
    assert_ne!(now["command"], "/old/seat", "{now}");
    assert_eq!(now["timeout"], 5, "{now}");
}

/// Seat b on Codex, with a stand-in for its command that writes down what it is asked and fails.
#[cfg(unix)]
fn codex_team() -> (Env, PathBuf, PathBuf) {
    let e = team_env();
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        agent = \"codex\"",
    );
    let codex = e.home.join("codex.sh");
    executable(
        &codex,
        "#!/bin/sh\necho \"$@\" >> \"$SEATWISE_HOME/codex.log\"\n[ \"$1\" != mcp ]\n",
    );
    let file = e.home.join(".seat-b/config.toml");
    (e, codex, file)
}

/// `codex mcp add` as Codex does it, for a new server; what it is asked is written down.
#[cfg(unix)]
const CODEX_MCP: &str = r#"#!/bin/sh
echo "$@" >> "$SEATWISE_HOME/codex.log"
[ "$1 $2" = "mcp add" ] || exit 0
name=$3; shift 3; env=""
if [ "$1" = --url ]; then
  printf '\n[mcp_servers.%s]\nurl = "%s"\n' "$name" "$2" >> "$CODEX_HOME/config.toml"; exit 0
fi
while [ "$1" = --env ]; do env="$env${env:+, }${2%%=*} = \"${2#*=}\""; shift 2; done
shift; cmd=$1; shift; args=""
for a in "$@"; do args="$args${args:+, }\"$a\""; done
printf '\n[mcp_servers.%s]\ncommand = "%s"\nargs = [%s]\nenv = { %s }\n' "$name" "$cmd" "$args" "$env" >> "$CODEX_HOME/config.toml"
"#;

#[cfg(unix)]
#[test]
fn a_codex_servers_own_settings_survive_its_update() {
    let (e, codex, file) = codex_team();
    fs::write(
        &file,
        "# mine\nmodel = \"x\"\n\n[mcp_servers.seatwise]\ncommand = \"/old/seat\"\nargs = [\"mcp\", \"--seat\", \"b\"]\n\
         enabled = false # for now\nenabled_tools = [\"inbox\"]\nenv = { SEATWISE_SEAT = \"b\", MINE = \"1\" }\n",
    )
    .unwrap();
    ok(&e
        .seat("", &["team", "sync"])
        .env("SEATWISE_CODEX", &codex)
        .output()
        .unwrap());
    let now = read(&file);
    assert!(
        now.contains("# mine") && now.contains("enabled = false # for now"),
        "{now}"
    );
    let t: toml::Table = now.parse().unwrap();
    let s = &t["mcp_servers"]["seatwise"];
    assert_ne!(s["command"].as_str(), Some("/old/seat"), "{now}");
    assert_eq!(s["enabled_tools"][0].as_str(), Some("inbox"), "{now}");
    assert_eq!(s["env"]["MINE"].as_str(), Some("1"), "{now}");
    assert_eq!(
        s["env"]["SEATWISE_CONFIG"].as_str(),
        Some(&*p(&e.config)),
        "{now}"
    );
}

#[cfg(unix)]
#[test]
fn a_codex_seat_doesnt_start_with_the_tools_of_another_setup() {
    let (e, codex, file) = codex_team();
    // A connector that another config wired, and this one doesn't have. Codex doesn't take it out.
    let theirs = |config: &Path| {
        format!(
            "[mcp_servers.docs]\ncommand = \"/x/seat\"\nargs = [\"vault\", \"run\", \"docs\", \"--seat\", \"b\"]\n\
             env = {{ SEATWISE_SEAT = \"b\", SEATWISE_HOME = \"{}\", SEATWISE_CONFIG = \"{}\", SEATWISE_DATA = \"{}\" }}\n",
            e.home.display(),
            config.display(),
            e.home.join("data").display()
        )
    };
    let start = || {
        e.seat("proj-b", &["run", "b"])
            .env("SEATWISE_CODEX", &codex)
            .output()
            .unwrap()
    };
    fs::write(&file, theirs(&e.home.join("other.toml"))).unwrap();
    let out = start();
    ok_not(&out);
    assert!(
        text(&out).contains("'docs'") && text(&out).contains("another"),
        "{}",
        text(&out)
    );
    // One of this setup's own that can't be taken out is said, and the seat starts.
    fs::write(&file, theirs(&e.config)).unwrap();
    let t = ok(&start());
    assert!(t.contains("team wiring not updated"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_codex_connector_that_needs_headers_is_not_wired_without_them() {
    let (e, codex, file) = codex_team();
    let c = read(&e.config);
    let web = "[vault.web]\nkind = \"connector\"\nurl = \"https://example.com/mcp\"\nheaders = { X-Region = \"${REGION}\" }\ngrant = [\"b\"]\n";
    fs::write(&e.config, format!("{c}\n{web}")).unwrap();
    executable(&codex, CODEX_MCP);
    let t = ok(&e
        .seat("", &["team", "sync"])
        .env("SEATWISE_CODEX", &codex)
        .output()
        .unwrap());
    let log = read(&e.home.join("codex.log"));
    assert!(!log.contains("example.com"), "{log}");
    assert!(t.contains("'web'") && t.contains("headers"), "{t}");
    // One that is there as seatwise wired it earlier isn't called current.
    fs::write(
        &file,
        "[mcp_servers.web]\nurl = \"https://example.com/mcp\"\n",
    )
    .unwrap();
    let t = text(
        &e.seat("", &["doctor"])
            .env("SEATWISE_CODEX", &codex)
            .output()
            .unwrap(),
    );
    assert!(t.contains("'web'") && t.contains("headers"), "{t}");
}

#[test]
fn unset_deletes_no_older_secret_while_whose_the_newer_one_is_isnt_known() {
    let e = secret_env();
    old_secret(&e, "old-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "new-value");
    let moved = e.home.join("moved.toml");
    fs::rename(&e.config, &moved).unwrap();
    let run = |args: &[&str]| with_config(&e, &moved, "", args);
    let reveal = ["vault", "reveal", "TOKEN", "--seat", "b"];
    let unset = ["vault", "unset", "TOKEN", "--seat", "b"];
    let (done, t) = run(&reveal);
    assert!(!done && t.contains("vault unset"), "both ways out: {t}");
    let (done, t) = run(&unset);
    assert!(done, "{t}");
    let stored = read(&e.home.join("data/vault/secrets.json"));
    assert!(
        stored.contains("old-value") && stored.contains("new-value"),
        "{stored}"
    );
    // That said that this config has none of its own: the one all configs have is used.
    let (done, t) = run(&reveal);
    assert!(done && t.contains("old-value"), "{t}");
    // Asked again it deletes nothing either: that one is everyone's, and goes only when that is said.
    let (done, t) = run(&unset);
    assert!(!done && t.contains("--every-config"), "{t}");
    assert!(read(&e.home.join("data/vault/secrets.json")).contains("old-value"));
    let (done, t) = run(&[&unset[..], &["--every-config"]].concat());
    assert!(done && t.contains("every config"), "{t}");
    assert!(!read(&e.home.join("data/vault/secrets.json")).contains("old-value"));
}

#[test]
fn a_config_that_uses_the_shared_secret_can_say_so_when_another_one_is_gone() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    set_secret(&e, &["TOKEN", "--seat", "b"], "own-value");
    fs::remove_file(&e.config).unwrap();
    repo_at(&e.home.join("proj-b"));
    fs::write(e.home.join("proj-b/.gitignore"), ".env.local\n").unwrap();
    let pull = || with_config(&e, &other, "proj-b", &["vault", "pull", "--all"]);
    let (done, t) = pull();
    assert!(!done && t.contains("vault unset"), "{t}");
    let (done, t) = with_config(&e, &other, "", &["vault", "unset", "TOKEN", "--seat", "b"]);
    assert!(done, "{t}");
    let (done, t) = pull();
    assert!(done, "{t}");
    assert!(read(&e.home.join("proj-b/.env.local")).contains("shared-value"));
    assert!(read(&e.home.join("data/vault/secrets.json")).contains("own-value"));
}

/// Seat b out of the config, which someone did by hand.
#[cfg(unix)]
fn without_b(e: &Env) {
    let c = read(&e.config);
    let at = c.find("[[seat]]\n        name = \"b\"").unwrap();
    let end = at + c[at..].find("[[folder]]").unwrap();
    let c = format!("{}{}", &c[..at], &c[end..]).replace("owner = \"b\"", "owner = \"a\"");
    fs::write(&e.config, c).unwrap();
}

/// Seat b in ~/drive/b, with a snapshot and, from an earlier seatwise, a secret; then out of the config.
#[cfg(unix)]
fn b_on_a_drive() -> Env {
    let e = setup_with("track = [\"CLAUDE.md\"]");
    reconfigure(&e, "\"~/.seat-b\"", "\"~/drive/b\"");
    fs::create_dir_all(e.home.join("drive")).unwrap();
    fs::rename(e.home.join(".seat-b"), e.home.join("drive/b")).unwrap();
    fs::write(e.home.join("drive/b/CLAUDE.md"), "MINE").unwrap();
    ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    old_secret(&e, "old");
    without_b(&e);
    e
}

#[cfg(unix)]
#[test]
fn nothing_is_dropped_for_a_seat_whose_drive_isnt_there() {
    let e = b_on_a_drive();
    fs::rename(e.home.join("drive"), e.home.join("unplugged")).unwrap();
    let kept = files_under(&e.home.join("data/snapshots"));
    let args = ["add", "b", "--config-dir", "~/drive/b", "--leftovers"];
    for what in ["drop", "keep"] {
        let out = e.seat("", &[&args[..], &[what]].concat()).output().unwrap();
        ok_not(&out);
        assert!(text(&out).contains("drive"), "{}", text(&out));
        assert!(read(&e.home.join("data/vault/secrets.json")).contains("old"));
        assert_eq!(files_under(&e.home.join("data/snapshots")), kept);
        assert!(!e.home.join("drive").exists());
    }
}

#[cfg(unix)]
#[test]
fn copies_of_a_seats_files_go_only_when_a_person_says_so() {
    // The drive is out, and the empty folder it is mounted on is there.
    let e = b_on_a_drive();
    fs::remove_file(e.home.join("data/vault/index.json")).unwrap();
    fs::rename(e.home.join("drive/b"), e.home.join("elsewhere/b")).unwrap();
    let kept = || files_under(&e.home.join("data/snapshots"));
    let before = kept();
    assert_eq!(before.len(), 1, "{before:?}");
    let add = |more: &[&str]| {
        let args = [&["add", "b", "--config-dir", "~/drive/b"], more].concat();
        e.seat("", &args).output().unwrap()
    };
    let out = add(&[]);
    ok_not(&out);
    let t = text(&out);
    assert!(
        t.contains("--leftovers") && t.contains("copies") && t.contains("drive/b"),
        "{t}"
    );
    assert_eq!(kept(), before);
    assert!(!e.home.join("drive/b").exists());
    ok(&add(&["--leftovers", "drop"]));
    assert!(kept().is_empty(), "{:?}", kept());
}

/// Two seats with a desktop app that is on disk at version 1.2.3, and the variables for its stand-ins.
#[cfg(unix)]
fn updater_env() -> (Env, Vec<(&'static str, PathBuf)>) {
    let e = setup_with("");
    let app = e.home.join("Claude.app");
    fs::create_dir_all(app.join("Contents")).unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>1.2.3</string></dict>",
    )
    .unwrap();
    for (seat, org) in [("a", "org-a"), ("b", "org-b")] {
        let desktop = format!(
            "org_uuid = \"{org}\"\n        desktop = {{ app = \"{}\", user_data_dir = \"~/desk/{seat}\" }}",
            app.display()
        );
        reconfigure(&e, &format!("org_uuid = \"{org}\""), &desktop);
    }
    let opened = e.home.join("opened.txt");
    let open = e.home.join("fake-open");
    executable(
        &open,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", opened.display()),
    );
    fs::write(&opened, "").unwrap();
    let window = format!(
        "300\tSun Nov 22 23:00:00 2026\t{}/Contents/MacOS/Claude --user-data-dir={}\tSEATWISE_SEAT=a\n",
        app.display(),
        e.home.join("desk/a").display()
    );
    let ps = e.home.join("ps.txt");
    fs::write(&ps, window).unwrap();
    let shipit = e.home.join("shipit");
    fs::create_dir_all(&shipit).unwrap();
    let vars = vec![
        ("SEATWISE_DESKTOP_PS", ps),
        ("SEATWISE_OPEN", open),
        ("SEATWISE_KILL", e.fake_claude.clone()),
        ("SEATWISE_SHIPIT", shipit),
    ];
    (e, vars)
}

#[cfg(unix)]
#[test]
fn a_desktop_update_of_another_config_isnt_taken_for_this_ones() {
    let (e, vars) = updater_env();
    let other = e.home.join("other.toml");
    let theirs = read(&e.config).replace("~/desk/b", "~/desk/theirs");
    fs::write(&other, theirs).unwrap();
    // As one that was killed left it, started with the other config.
    let record = e.home.join("data/desktop/update.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let left = serde_json::json!([
        {"name": "b", "data": p(&e.home.join("desk/theirs")), "config": p(&other)}
    ]);
    fs::write(&record, left.to_string()).unwrap();
    let run = |config: &Path| {
        let mut c = e.seat("", &["desktop", "--update", "--yes"]);
        c.env("SEATWISE_CONFIG", config);
        vars.iter().for_each(|(k, v)| {
            c.env(k, v);
        });
        text(&c.output().unwrap())
    };
    let opened = || read(&e.home.join("opened.txt"));
    let t = run(&e.config);
    assert_eq!(opened(), "", "{t}");
    assert!(t.contains("other.toml"), "whose it is is said: {t}");
    assert!(record.exists(), "{t}");
    let t = run(&other);
    assert!(opened().contains("desk/theirs"), "{t}\n{}", opened());
    assert!(!record.exists(), "{t}");
    // A config that is gone can't start it: that is said, once.
    fs::write(e.home.join("opened.txt"), "").unwrap();
    let left = left.to_string().replace("other.toml", "gone.toml");
    fs::write(&record, left).unwrap();
    let t = run(&e.config);
    assert_eq!(opened(), "", "{t}");
    assert!(t.contains("desk/theirs") && t.contains("yourself"), "{t}");
    assert!(!record.exists(), "{t}");
    // One of 0.21.1 names seats only: which app that was isn't known.
    fs::write(e.home.join("opened.txt"), "").unwrap();
    fs::write(&record, "[\"b\"]").unwrap();
    let t = run(&e.config);
    assert_eq!(opened(), "", "{t}");
    assert!(t.contains("seat desktop") && t.contains('b'), "{t}");
}

#[cfg(unix)]
#[test]
fn an_updaters_state_that_cant_be_read_isnt_no_update() {
    let (e, vars) = updater_env();
    let state = e.home.join("shipit/ShipItState.plist");
    let run = || {
        let mut c = e.seat("", &["desktop", "--update"]);
        vars.iter().for_each(|(k, v)| {
            c.env(k, v);
        });
        c.output().unwrap()
    };
    assert!(ok(&run()).contains("nothing to update"));
    for half in ["{\"updateBundleURL\": \"file", "{\"other\": 1}"] {
        fs::write(&state, half).unwrap();
        let out = run();
        let t = text(&out);
        ok_not(&out);
        assert!(!t.contains("nothing to update"), "{t}");
        assert!(t.contains("ShipItState.plist"), "{t}");
    }
}

#[test]
fn moved_sessions_of_another_config_stay_on_record_and_arent_taken_for_its_own() {
    let e = session_env();
    let other = e.home.join("other.toml");
    fs::write(&other, read(&e.config).replace("~/.seat-c", "~/.other-c")).unwrap();
    fs::create_dir_all(e.home.join(".other-c")).unwrap();
    fs::copy(
        e.home.join(".seat-a/.claude.json"),
        e.home.join(".other-c/.claude.json"),
    )
    .unwrap();
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    transcript(&e, "a", TWO, &["start"]);
    let (done, t) = with_config(&e, &other, "", &["session", "move", TWO, "--to", "c"]);
    assert!(done, "{t}");
    // Each resumes its own, and only that.
    let resume = |config: &Path, id: &str| {
        let (_, t) = with_config(&e, config, "", &["session", "resume", id]);
        t.contains("ACCOUNTDIALOG=1")
    };
    assert!(resume(&e.config, SID));
    assert!(resume(&other, TWO));
    // The other one's c has a session of that id too, which nobody moved there.
    let copy = e.home.join(".other-c/projects/-the-project");
    fs::copy(moved(&e, "a", SID), copy.join(format!("{SID}.jsonl"))).unwrap();
    assert!(!resume(&other, SID));
}

#[test]
fn a_session_moved_before_records_had_folders_is_resumed_the_plain_way() {
    let e = session_env();
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    let record = e.home.join("data/sessions/moved.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&record)).unwrap();
    v[0].as_object_mut().unwrap().remove("folder").unwrap();
    fs::write(&record, v.to_string()).unwrap();
    let out = e.seat("", &["session", "resume", SID]).output().unwrap();
    let t = text(&out);
    ok_not(&out);
    assert!(t.contains(&format!("seat run c -- --resume {SID}")), "{t}");
}

#[cfg(unix)]
#[test]
fn a_session_isnt_the_only_one_of_its_name_while_a_seat_cant_be_looked_into() {
    use std::os::unix::fs::PermissionsExt;
    let e = session_env();
    transcript(&e, "b", NINE, &["start"]);
    let closed = e.home.join(".seat-b/projects");
    let mode = |m| fs::set_permissions(&closed, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    if fs::read_dir(&closed).is_ok() {
        return; // root reads everything
    }
    let run = |args: &[&str]| {
        let args = [&["session", "move"], args, &["--to", "c"]].concat();
        e.seat("", &args).output().unwrap()
    };
    let short = run(&["aaaa1111"]);
    let missing = run(&[TWO]);
    let listed = text(&e.seat("", &["sessions"]).output().unwrap());
    let whole = run(&[SID]);
    mode(0o755);
    ok_not(&short);
    let t = text(&short);
    assert!(t.contains(".seat-b") && t.contains("--from"), "{t}");
    assert!(text(&missing).contains(".seat-b"), "{}", text(&missing));
    assert!(listed.contains(".seat-b"), "{listed}");
    ok(&whole);
}

#[cfg(unix)]
#[test]
fn a_second_name_of_a_login_file_is_not_snapshotted() {
    let e = setup_with("track = [\"notes.json\"]");
    let seat = e.home.join(".seat-a");
    fs::hard_link(seat.join(".credentials.json"), seat.join("notes.json")).unwrap();
    let t = ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(t.contains("notes.json holds a login"), "{t}");
    let kept = files_under(&e.home.join("data/snapshots"));
    assert!(kept.is_empty(), "{kept:?}");
}

#[test]
fn a_vault_export_doesnt_choose_the_account() {
    let e = setup_with("");
    let c = read(&e.config);
    let entry = |name: &str| {
        format!(
            "{c}\n[vault.{name}]\nkind = \"placeholder\"\nvalue = \"/elsewhere\"\nexport = true\ngrant = [\"a\"]\n"
        )
    };
    for name in [
        "CLAUDE_CONFIG_DIR",
        "SEATWISE_CONFIG",
        "ANTHROPIC_API_KEY",
        "HOME",
    ] {
        fs::write(&e.config, entry(name)).unwrap();
        let out = e.seat("proj-a", &["run", "a"]).output().unwrap();
        ok_not(&out);
        let t = text(&out);
        assert!(t.contains(name) && !t.contains("SEAT=a"), "{t}");
        let t = text(&e.seat("", &["doctor"]).output().unwrap());
        assert!(t.contains(name) && t.contains("export"), "{t}");
        // Who doesn't get it starts as before.
        ok(&e.seat("proj-b", &["run", "b"]).output().unwrap());
    }
    fs::write(&e.config, entry("REGION")).unwrap();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
}

/// A URL connector `docs` for seat b.
const DOCS_URL: &str =
    "[vault.docs]\nkind = \"connector\"\nurl = \"https://example.com/mcp\"\ngrant = [\"b\"]\n";

#[cfg(unix)]
#[test]
fn a_codex_connector_that_changes_from_a_command_to_an_address_stays_valid() {
    let (e, codex, file) = codex_team();
    let c = read(&e.config);
    let ours = |more: &str, env: &str| {
        format!(
            "[mcp_servers.docs]\ncommand = \"/x/seat\"\nargs = [\"vault\", \"run\", \"docs\", \"--seat\", \"b\"]\n\
             {more}env = {{ SEATWISE_SEAT = \"b\"{env} }}\n"
        )
    };
    let sync = || {
        ok(&e
            .seat("", &["team", "sync"])
            .env("SEATWISE_CODEX", &codex)
            .output()
            .unwrap())
    };
    executable(&codex, CODEX_MCP);
    let server = || -> toml::Value {
        let t: toml::Table = read(&file).parse().unwrap();
        t["mcp_servers"]["docs"].clone()
    };
    fs::write(&e.config, format!("{c}\n{DOCS_URL}")).unwrap();
    fs::write(&file, ours("enabled = false\n", "")).unwrap();
    sync();
    let s = server();
    assert_eq!(s["url"].as_str(), Some("https://example.com/mcp"), "{s}");
    // Codex refuses its whole config when an address has one of these.
    for k in ["command", "args", "env"] {
        assert!(s.get(k).is_none(), "{k}: {s}");
    }
    assert_eq!(s["enabled"].as_bool(), Some(false), "{s}");
    // What you added and an address can't have: nothing is changed, and why is said.
    let yours = &ours("cwd = \"/mine\"\n", ", MINE = \"1\"");
    fs::write(&file, yours).unwrap();
    let t = sync();
    // The team tools come after it.
    assert!(read(&file).starts_with(yours), "{}", read(&file));
    assert!(
        t.contains("'docs'") && t.contains("cwd") && t.contains("env"),
        "{t}"
    );
    // The other way round.
    let yours =
        "[mcp_servers.docs]\nurl = \"https://example.com/mcp\"\nbearer_token_env_var = \"X\"\n";
    fs::write(&file, "").unwrap();
    sync(); // on record as an address
    fs::write(&file, yours).unwrap();
    fs::write(&e.config, format!("{c}\n{DOCS}")).unwrap();
    let t = sync();
    assert!(read(&file).starts_with(yours), "{}", read(&file));
    assert!(t.contains("bearer_token_env_var"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_codex_seat_doesnt_start_with_the_tools_of_another_seat() {
    let (e, codex, file) = codex_team();
    executable(&codex, "#!/bin/sh\necho \"codex ran $@\"\n");
    let start = || {
        e.seat("proj-b", &["run", "b"])
            .env("SEATWISE_CODEX", &codex)
            .output()
            .unwrap()
    };
    let old = |more: &str| {
        format!(
            "[mcp_servers.seatwise]\ncommand = \"/x/seat\"\nargs = [\"mcp\", \"--seat\", \"old\"]\n{more}\
             env = {{ SEATWISE_SEAT = \"old\" }}\n"
        )
    };
    fs::write(&file, old("")).unwrap();
    let out = start();
    ok_not(&out);
    let t = text(&out);
    assert!(t.contains("'seatwise'") && t.contains("config.toml"), "{t}");
    assert!(!t.contains("codex ran"), "{t}");
    // It isn't seatwise's to change, and one that is off is no danger.
    assert_eq!(read(&file), old(""));
    fs::write(&file, old("enabled = false\n")).unwrap();
    let t = ok(&start());
    assert!(t.contains("codex ran"), "{t}");
    // Whose the tools are can't be told.
    fs::write(&file, "[mcp_servers").unwrap();
    let out = start();
    ok_not(&out);
    assert!(text(&out).contains("config.toml"), "{}", text(&out));
    assert!(!text(&out).contains("codex ran"), "{}", text(&out));
}

#[test]
fn variables_you_added_to_a_claude_server_are_put_on_no_command_line() {
    let e = team_env();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let mut def = servers(&e, "a")["seatwise"].clone();
    def["command"] = "/old/seat".into();
    def["env"] = serde_json::json!({"MINE": "private-marker"});
    set_server(&e, "a", "seatwise", def.clone());
    let t = ok(&e.seat("", &["team", "sync"]).output().unwrap());
    assert_eq!(servers(&e, "a")["seatwise"], def, "{t}");
    assert!(t.contains("'seatwise'") && t.contains("env"), "{t}");
    assert!(!t.contains("private-marker"), "{t}");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("'seatwise'") && t.contains("env"), "{t}");
}

#[test]
fn a_revoked_address_you_added_to_is_yours_now() {
    let e = team_env();
    let c = read(&e.config);
    fs::write(&e.config, format!("{c}\n{DOCS_URL}")).unwrap();
    let sync = || ok(&e.seat("", &["team", "sync"]).output().unwrap());
    sync();
    let plain = servers(&e, "b")["docs"].clone();
    assert_eq!(plain["url"], "https://example.com/mcp");
    let mut mine = plain.clone();
    mine["headers"] = serde_json::json!({"Authorization": "private-marker"});
    set_server(&e, "b", "docs", mine.clone());
    fs::write(&e.config, &c).unwrap();
    let t = sync();
    assert_eq!(servers(&e, "b")["docs"], mine, "{t}");
    assert!(t.contains("'docs'") && t.contains("headers"), "{t}");
    assert!(!t.contains("private-marker"), "{t}");
    // One you added nothing to goes.
    fs::write(&e.config, format!("{c}\n{DOCS_URL}")).unwrap();
    set_server(&e, "b", "docs", serde_json::Value::Null);
    let file = e.home.join(".seat-b/.claude.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    v["mcpServers"].as_object_mut().unwrap().remove("docs");
    fs::write(&file, v.to_string()).unwrap();
    sync();
    fs::write(&e.config, &c).unwrap();
    sync();
    assert!(servers(&e, "b")["docs"].is_null());
}

/// Claude Code asked to take a server out, while the person puts one of their own in its place.
#[cfg(unix)]
#[test]
fn a_server_changed_while_seatwise_works_isnt_written_over() {
    let e = team_env();
    let c = read(&e.config);
    fs::write(&e.config, format!("{c}\n{DOCS}")).unwrap();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    for name in ["docs", "seatwise"] {
        let mut def = servers(&e, "a")[name].clone();
        if def.is_null() {
            continue;
        }
        def["command"] = "/old/seat".into();
        set_server(&e, "a", name, def);
    }
    // 'docs' and 'seatwise' are both old; when the first is changed, the second becomes the person's.
    let mut docs = serde_json::json!({"type": "stdio", "command": "/old/seat", "args": ["vault", "run", "docs", "--seat", "a"]});
    docs["timeout"] = 1.into();
    set_server(&e, "a", "docs", docs);
    let state = e.home.join(".seat-a/.claude.json");
    let theirs = e.home.join("theirs.json");
    let mut v: serde_json::Value = serde_json::from_str(&read(&state)).unwrap();
    v["mcpServers"] = serde_json::json!({"seatwise": {"type": "stdio", "command": "mine"}});
    fs::write(&theirs, v.to_string()).unwrap();
    let claude = e.home.join("claude.sh");
    executable(
        &claude,
        format!(
            "#!/bin/sh\n[ \"$1\" = mcp ] && cp '{}' '{}'\nexit 0\n",
            theirs.display(),
            state.display()
        ),
    );
    let out = e
        .seat("", &["team", "sync"])
        .env("SEATWISE_CLAUDE", &claude)
        .output()
        .unwrap();
    assert_eq!(
        servers(&e, "a")["seatwise"]["command"],
        "mine",
        "{}",
        text(&out)
    );
    assert!(text(&out).contains("changed"), "{}", text(&out));
}

#[test]
fn what_a_config_said_about_one_secret_holds_for_that_one_only() {
    let e = secret_env();
    set_secret(&e, &["TOKEN"], "shared-value");
    let (first, second) = (e.home.join("first.toml"), e.home.join("second.toml"));
    let mine = e.home.join("mine.toml");
    for f in [&first, &second, &mine] {
        fs::copy(&e.config, f).unwrap();
    }
    let set = |config: &Path| {
        use std::io::Write;
        let mut child = e
            .seat("", &["vault", "set", "TOKEN", "--seat", "b"])
            .env("SEATWISE_CONFIG", config)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"own").unwrap();
        assert!(child.wait().unwrap().success());
    };
    let reveal = || with_config(&e, &mine, "", &["vault", "reveal", "TOKEN", "--seat", "b"]);
    let unset = || with_config(&e, &mine, "", &["vault", "unset", "TOKEN", "--seat", "b"]);
    set(&first);
    fs::remove_file(&first).unwrap();
    assert!(!reveal().0);
    assert!(unset().0);
    // Another one whose config goes later could be this one's again.
    set(&second);
    fs::remove_file(&second).unwrap();
    let (done, t) = reveal();
    assert!(!done && t.contains("second.toml"), "{t}");
}

#[test]
fn an_older_secret_every_config_has_goes_only_when_that_is_said() {
    let e = secret_env();
    old_secret(&e, "old-value");
    let unset = ["vault", "unset", "TOKEN", "--seat", "b"];
    let stored = || read(&e.home.join("data/vault/secrets.json"));
    for _ in 0..2 {
        let out = e.seat("", &unset).output().unwrap();
        ok_not(&out);
        assert!(text(&out).contains("--every-config"), "{}", text(&out));
        assert!(stored().contains("old-value"));
    }
    let t = ok(&e
        .seat("", &[&unset[..], &["--every-config"]].concat())
        .output()
        .unwrap());
    assert!(t.contains("every config"), "{t}");
    assert!(!stored().contains("old-value"));
}

#[cfg(unix)]
#[test]
fn a_desktop_update_belongs_to_its_config_even_on_the_same_app_data() {
    let (e, vars) = updater_env();
    let other = e.home.join("other.toml");
    // The same seats, on the same app data.
    fs::write(&other, read(&e.config)).unwrap();
    let record = e.home.join("data/desktop/update.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let left = serde_json::json!([
        {"name": "b", "data": p(&e.home.join("desk/b")), "config": p(&other)}
    ]);
    fs::write(&record, left.to_string()).unwrap();
    let run = |config: &Path| {
        let mut c = e.seat("", &["desktop", "--update", "--yes"]);
        c.env("SEATWISE_CONFIG", config);
        vars.iter().for_each(|(k, v)| {
            c.env(k, v);
        });
        text(&c.output().unwrap())
    };
    let opened = || read(&e.home.join("opened.txt"));
    let t = run(&e.config);
    assert_eq!(opened(), "", "{t}");
    assert!(t.contains("other.toml") && record.exists(), "{t}");
    let t = run(&other);
    assert!(opened().contains("desk/b"), "{t}");
    assert!(!record.exists(), "{t}");
    // A name on an old record is said, also by a config that has no such seat.
    fs::write(&record, "[\"elsewhere\"]").unwrap();
    let t = run(&e.config);
    assert!(t.contains("elsewhere"), "{t}");
}

#[cfg(unix)]
#[test]
fn an_updates_path_is_read_as_the_address_it_is() {
    let (e, vars) = updater_env();
    let state = e.home.join("shipit/ShipItState.plist");
    let bundle = e.home.join("shipit/update.é x/Claude.app/Contents");
    fs::create_dir_all(&bundle).unwrap();
    fs::write(
        bundle.join("Info.plist"),
        "<dict><key>CFBundleShortVersionString</key><string>2.0.0</string></dict>",
    )
    .unwrap();
    let run = |url: &str, more: &[&str]| {
        fs::write(
            &state,
            serde_json::json!({ "updateBundleURL": url }).to_string(),
        )
        .unwrap();
        let mut c = e.seat("", &[&["desktop", "--update"], more].concat());
        vars.iter().for_each(|(k, v)| {
            c.env(k, v);
        });
        c.output().unwrap()
    };
    let at = format!(
        "file://{}/shipit/update.%C3%A9%20x/Claude.app/",
        e.home.display()
    );
    let t = ok(&run(&at, &[]));
    assert!(t.contains("version 2.0.0 is downloaded"), "{t}");
    let out = run("file:///x/%ZZ/", &[]);
    ok_not(&out);
    // Not known is not "none", also when it goes on.
    let t = ok(&run("file:///x/%ZZ/", &["--anyway"]));
    assert!(
        t.contains("can't be told") && !t.contains("no update is downloaded"),
        "{t}"
    );
}

#[cfg(unix)]
#[test]
fn a_moved_session_on_a_drive_that_isnt_there_stays_on_record() {
    let e = session_env();
    ok(&e
        .seat("", &["session", "move", SID, "--to", "c"])
        .output()
        .unwrap());
    fs::rename(e.home.join(".seat-c"), e.home.join("unplugged")).unwrap();
    transcript(&e, "a", TWO, &["start"]);
    ok(&e
        .seat("", &["session", "move", TWO, "--to", "b", "--force"])
        .output()
        .unwrap());
    fs::rename(e.home.join("unplugged"), e.home.join(".seat-c")).unwrap();
    let t = ok(&e.seat("", &["session", "resume", SID]).output().unwrap());
    assert!(t.contains("ACCOUNTDIALOG=1"), "{t}");
}

#[test]
fn clean_leaves_what_another_config_goes_by() {
    let e = team_env();
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let wired = || files_under(&e.home.join("data/team/wired"));
    let before: Vec<String> = wired()
        .into_iter()
        .filter(|f| f.contains(".json"))
        .collect();
    assert!(!before.is_empty());
    let other = e.home.join("other.toml");
    fs::write(
        &other,
        "[[seat]]\nname = \"z\"\nconfig_dir = \"~/.seat-z\"\n",
    )
    .unwrap();
    let (done, t) = with_config(&e, &other, "", &["clean", "--apply", "--yes"]);
    assert!(done, "{t}");
    let after = wired();
    for f in &before {
        assert!(after.contains(f), "{f}: {after:?}\n{t}");
    }
}

#[test]
fn a_session_doesnt_quit_a_seats_desktop_app() {
    let e = setup_with("");
    for what in ["--quit", "--restart"] {
        let out = e
            .seat("", &["desktop", "b", what])
            .env("CLAUDECODE", "1")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{}", text(&out));
        assert!(text(&out).contains("by a person"), "{}", text(&out));
    }
}

#[cfg(unix)]
#[test]
fn the_installer_sees_another_seat_of_the_same_version() {
    let e = setup_with("");
    let repo = e.home.join("checkout");
    fs::create_dir_all(repo.join("scripts")).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
    executable(&repo.join("scripts/install.sh"), read(&script));
    fs::write(repo.join("Cargo.toml"), "version = \"9.9.9\"\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    let (bin, cargo) = (e.home.join("bin"), e.home.join("cargo"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(cargo.join("bin")).unwrap();
    executable(&bin.join("cargo"), "#!/bin/sh\nexit 0\n");
    for dir in [&bin, &cargo.join("bin")] {
        executable(&dir.join("seat"), "#!/bin/sh\necho 'seat 9.9.9'\n");
    }
    let run = || {
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new("bash")
            .arg(repo.join("scripts/install.sh"))
            .arg(".")
            .env("PATH", path)
            .env("CARGO_HOME", &cargo)
            .env_remove("CARGO_INSTALL_ROOT")
            .output()
            .unwrap();
        ok(&out)
    };
    let t = run();
    assert!(
        t.contains("warning") && t.contains(&p(&bin.join("seat"))),
        "{t}"
    );
    // A link to it is the same one.
    fs::remove_file(bin.join("seat")).unwrap();
    std::os::unix::fs::symlink(cargo.join("bin/seat"), bin.join("seat")).unwrap();
    let t = run();
    assert!(!t.contains("warning"), "{t}");
}

#[test]
fn a_closed_folder_never_picks_a_seat() {
    for level in ["off", "warn", "strict"] {
        let e = setup_with(&format!(
            "default_seat = \"alpha\"\nenforcement = \"{level}\""
        ));
        fs::create_dir_all(e.home.join("closed/in")).unwrap();
        let c = read(&e.config) + "\n[[folder]]\npath = \"~/closed\"\nowner = \"none\"\n";
        fs::write(&e.config, c).unwrap();
        let out = e.seat("closed/in", &["run", "auto"]).output().unwrap();
        let t = text(&out);
        assert_eq!(out.status.code(), Some(3), "{level}: {t}");
        assert!(
            t.contains("closed to every seat") && !t.contains("SEAT="),
            "{level}: {t}"
        );
        let o = e.seat("closed/in", &["owner", "--json"]).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        assert!(v["run_seat"].is_null(), "{level}: {v}");
    }
}

/// A seat as 0.21.1 left it: its own version in the plugin's manifest, and no record of what it wrote.
fn skills_from_0_21_1(e: &Env) -> PathBuf {
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let plugin = e
        .home
        .join(".seat-a/seatwise-plugins/plugins/seatwise/.claude-plugin/plugin.json");
    let now = format!("\"version\": \"{}\"", env!("CARGO_PKG_VERSION"));
    let shipped = read(&plugin);
    assert!(shipped.contains(&now), "{shipped}");
    fs::write(&plugin, shipped.replace(&now, "\"version\": \"0.21.1\"")).unwrap();
    fs::remove_file(e.home.join("data/skills.json")).unwrap();
    // As after `claude plugin install`, which the stand-in doesn't do.
    let installed = e.home.join(".seat-a/plugins/installed_plugins.json");
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::write(
        installed,
        r#"{"plugins":{"seatwise@seatwise":[{"scope":"user"}]}}"#,
    )
    .unwrap();
    plugin
}

#[test]
fn doctor_fix_updates_the_plugin_manifest_of_an_earlier_version() {
    let e = setup();
    let doctor = |args: &[&str]| text(&e.seat("", &[&["doctor"], args].concat()).output().unwrap());
    let plugin = skills_from_0_21_1(&e);
    let t = doctor(&[]);
    assert!(t.contains("plugin manifest [--fix]"), "{t}");
    let t = doctor(&["--fix"]);
    assert!(
        t.contains("skills installed") && !t.contains("left alone") && !t.contains("manifest"),
        "{t}"
    );
    assert!(read(&plugin).contains(env!("CARGO_PKG_VERSION")));
    let t = doctor(&["--fix"]);
    assert!(!t.contains("skills"), "once is enough: {t}");

    // Edited in more than the version: it stays, and no repair is promised or reported.
    fs::remove_file(e.home.join("data/skills.json")).unwrap();
    let mine = read(&plugin)
        .replace(env!("CARGO_PKG_VERSION"), "0.21.1")
        .replace("MIT", "mine");
    fs::write(&plugin, &mine).unwrap();
    for args in [&[][..], &["--fix"]] {
        let t = doctor(args);
        let line = t.lines().find(|l| l.contains("manifest")).unwrap_or("");
        assert!(
            line.contains("--replace-edited") && !line.contains("[--fix]"),
            "{t}"
        );
        assert!(!t.contains("skills installed"), "{t}");
    }
    assert_eq!(read(&plugin), mine);
    let t = text(&e.seat("", &["check", "a"]).output().unwrap());
    assert!(t.contains("--replace-edited"), "{t}");
    ok(&e
        .seat("", &["skills", "install", "a", "--replace-edited"])
        .output()
        .unwrap());
    assert!(!doctor(&[]).contains("manifest"));
}

#[test]
fn removing_a_seat_takes_the_plugin_manifest_of_an_earlier_version_out() {
    let e = setup();
    let plugin = skills_from_0_21_1(&e);
    let t = text(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    assert!(!plugin.exists(), "{t}");
    assert!(!t.contains("plugin.json"), "{t}");
}

#[test]
fn unlink_missing_shows_what_goes_and_asks() {
    let e = setup_with("");
    let c = read(&e.config) + "\n[[folder]]\npath = \"~/on-a-drive\"\nowner = \"b\"\n";
    fs::write(&e.config, &c).unwrap();
    let out = e.seat("", &["unlink", "--missing"]).output().unwrap();
    ok_not(&out);
    let t = text(&out);
    assert!(t.contains("~/on-a-drive") && t.contains("--yes"), "{t}");
    assert_eq!(read(&e.config), c);
    let t = ok(&e
        .seat("", &["unlink", "--missing", "--yes"])
        .output()
        .unwrap());
    assert!(t.contains("~/on-a-drive: entry removed"), "{t}");
    assert!(!read(&e.config).contains("on-a-drive"));
}

#[test]
fn installing_skills_keeps_the_ones_you_edited() {
    let e = setup();
    let install = |more: &[&str]| {
        ok(&e
            .seat("", &[&["skills", "install", "a"], more].concat())
            .output()
            .unwrap())
    };
    install(&[]);
    let skill = e
        .home
        .join(".seat-a/seatwise-plugins/plugins/seatwise/skills/status/SKILL.md");
    let shipped = read(&skill);
    fs::write(&skill, "my own version").unwrap();
    let t = install(&[]);
    assert_eq!(read(&skill), "my own version");
    assert!(
        t.contains("status") && t.contains("--replace-edited"),
        "{t}"
    );
    install(&["--replace-edited"]);
    assert_eq!(read(&skill), shipped);
}

#[cfg(unix)]
#[test]
fn a_login_whose_account_isnt_pinned_says_so() {
    let e = setup_with("");
    let c = read(&e.config) + "\n[[seat]]\nname = \"c\"\nconfig_dir = \"~/.seat-c\"\n";
    fs::write(&e.config, c).unwrap();
    let claude = e.home.join("claude.sh");
    executable(&claude, "#!/bin/sh\nexit 0\n");
    let t = text(
        &e.seat("", &["login", "c"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap(),
    );
    assert!(
        t.contains("isn't pinned") && t.contains("seat pin c"),
        "{t}"
    );
}

#[test]
fn list_says_the_guard_is_configured_not_that_it_was_seen_working() {
    let e = setup();
    let o = e.seat("", &["list", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let seat = &v["seats"][0];
    assert!(seat["guard_configured"].is_boolean(), "{seat}");
    assert!(seat.get("isolated").is_none(), "{seat}");
}

#[test]
fn a_piped_secret_keeps_all_its_lines() {
    let e = secret_env();
    let key = "-----BEGIN KEY-----\nabc\ndef\n-----END KEY-----";
    set_secret(&e, &["TOKEN"], key);
    let t = ok(&e.seat("", &["vault", "reveal", "TOKEN"]).output().unwrap());
    assert!(t.contains(key), "{t}");
}

/// A data folder as seatwise 0.21.1 left it (seen with the real one): records by the seat's name alone.
fn from_0_21_1() -> Env {
    let e = setup_with(
        "default_seat = \"a\"\nenforcement = \"warn\"\ntrack = [\"CLAUDE.md\", \".credentials.json\"]",
    );
    let c = read(&e.config) + "\n[vault.TOKEN]\nkind = \"secret\"\n";
    fs::write(&e.config, c).unwrap();
    let put = |at: &str, text: &str| {
        let file = e.home.join(at);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    put("data/snapshots/a/CLAUDE.md", "one");
    put("data/snapshots/a/.credentials.json", "{}");
    put("data/snapshots/gone/CLAUDE.md", "one");
    put("data/history/a/001798760695-000-CLAUDE.md", "zero");
    put("data/sandbox/a.json", r#"{"level":"write"}"#);
    put(".seat-a/settings.json", r#"{"sandbox":{"enabled":true}}"#);
    put(
        "data/sessions/moved.json",
        &serde_json::json!([{"id": SID, "from": "a", "to": "b", "cwd": e.home.join("start"), "at": 1}])
            .to_string(),
    );
    put("data/vault/secrets.json", r#"{"TOKEN@b": "x"}"#);
    put("data/vault/index.json", r#"["TOKEN@b"]"#);
    e
}

#[test]
fn doctor_upgrade_says_in_one_report_what_an_update_changed_here() {
    let e = from_0_21_1();
    let upgrade = || text(&e.seat("", &["doctor", "--upgrade"]).output().unwrap());
    let t = upgrade();
    assert!(!t.contains("doctor --upgrade"), "{t}");
    let (todo, other) = t.split_once("Works differently").expect(&t);
    for said in ["login", "snapshots", "history", "`track`", "settings.json"] {
        assert!(todo.contains(said), "{said}: {t}");
    }
    for said in [
        "closed",
        SID,
        "seat run b -- --resume",
        "TOKEN",
        "--every-config",
        "--yes",
    ] {
        assert!(other.contains(said), "{said}: {t}");
    }
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(t.contains("seat doctor --upgrade"), "{t}");

    // Where there is no trash to move them to, a person deletes them.
    assert_eq!(todo.contains("seat clean --apply"), !cfg!(windows), "{t}");

    // Done with, it is no longer asked for.
    if cfg!(windows) {
        fs::remove_dir_all(e.home.join("data/snapshots")).unwrap();
        fs::remove_dir_all(e.home.join("data/history")).unwrap();
    } else {
        ok(&e.seat("", &["clean", "--apply", "--yes"]).output().unwrap());
    }
    assert!(
        !e.home.join("data/snapshots/a").exists() && !e.home.join("data/snapshots/gone").exists()
    );
    let c = read(&e.config).replace(", \".credentials.json\"", "");
    fs::write(&e.config, c).unwrap();
    fs::write(e.home.join(".seat-a/settings.json"), "{}").unwrap();
    let t = upgrade();
    assert!(t.contains("Nothing to do"), "{t}");
    let t = text(&e.seat("", &["doctor"]).output().unwrap());
    assert!(!t.contains("--upgrade"), "{t}");
}

#[test]
fn a_start_points_at_the_upgrade_report_once() {
    let e = from_0_21_1();
    let run = || text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let t = run();
    assert!(
        t.contains("seat doctor --upgrade") && t.contains("SEAT=a"),
        "{t}"
    );
    assert!(!run().contains("--upgrade"));
}

#[test]
fn a_new_setup_has_nothing_from_an_earlier_seatwise() {
    let e = setup();
    ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    let t = text(&e.seat("", &["doctor", "--upgrade"]).output().unwrap());
    assert!(
        t.contains("No records of seatwise 0.21.1 or before") && t.contains("Nothing to do"),
        "{t}"
    );
    let t = text(&e.seat("proj-a", &["run", "a"]).output().unwrap());
    assert!(!t.contains("--upgrade"), "{t}");
}

#[test]
fn a_damaged_record_is_named_in_the_upgrade_report() {
    let e = from_0_21_1();
    fs::write(e.home.join("data/sessions/moved.json"), "{").unwrap();
    let t = text(&e.seat("", &["doctor", "--upgrade"]).output().unwrap());
    assert!(t.contains("moved.json") && t.contains("history"), "{t}");
}

#[test]
fn a_refused_share_says_what_to_do() {
    let e = setup_with("");
    let c = read(&e.config).replacen(
        "name = \"b\"",
        "name = \"b\"\n        share = [\"hooks.json\"]",
        1,
    );
    fs::write(&e.config, c).unwrap();
    let t = text(&e.seat("", &["list"]).output().unwrap());
    assert!(t.contains("take it out of `share`"), "{t}");
}

/// Every file below `dir` (not below `but`) with its content, by its path there.
fn tree_of(dir: &Path, but: &[&str]) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(at) = left.pop() {
        for f in fs::read_dir(&at).unwrap().map(|f| f.unwrap().path()) {
            let name = p(f.strip_prefix(dir).unwrap()).replace('\\', "/");
            if but.contains(&name.as_str()) {
            } else if f.is_dir() {
                left.push(f);
            } else {
                out.insert(name, fs::read(&f).unwrap());
            }
        }
    }
    out
}

/// Two seats with everything seatwise puts into their folders, their projects and the computer, next to what is the
/// person's own. Returns also what the folders held before seatwise.
fn all_set_up() -> (Env, std::collections::BTreeMap<String, Vec<u8>>) {
    let e = setup_with("");
    let put = |at: &str, text: &str| {
        let file = e.home.join(at);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let mine = serde_json::json!({
        "autoCompactWindow": 300_000,
        "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "mine"}]}]},
        "model": "opus",
        "permissions": {"deny": ["Edit"]},
        "statusLine": {"command": "my-line", "type": "command"},
    });
    let pretty = serde_json::to_string_pretty(&mine).unwrap() + "\n";
    put(".seat-a/settings.json", &pretty);
    put(".seat-a/projects/x/chat.jsonl", "{\"said\": \"hi\"}\n");
    put(".seat-a/skills/mine/SKILL.md", "my skill");
    put("proj-b/main.rs", "fn main() {}");
    put(
        "proj-b/.claude/settings.local.json",
        "{\n  \"model\": \"haiku\"\n}\n",
    );
    fs::create_dir_all(e.home.join("proj-b/.git")).unwrap();
    put(
        ".zshrc",
        "# seat shell-init is off\nexport A=1\neval \"$(seat shell-init zsh)\"\n",
    );
    let fake = format!("fake-claude{}", std::env::consts::EXE_SUFFIX);
    let before = tree_of(&e.home, &["config.toml", &fake]);

    let c = read(&e.config);
    fs::write(
        &e.config,
        format!(
            "enforcement = \"strict\"\ncompact = \"sharp\"\ntrack = [\"settings.json\"]\n{c}\n\
             [role.dev]\nseats = [\"a\", \"b\"]\nsandbox = \"read\"\n\
             [vault.TOKEN]\nkind = \"secret\"\ngrant = [\"*\"]\n\
             [preset.fast.settings]\neffortLevel = \"low\"\n\
             [[group]]\nname = \"g\"\npaths = [\"~/proj-b\"]\npreset = \"fast\"\napply = \"project\"\n"
        ),
    )
    .unwrap();
    for seat in ["a", "b"] {
        ok(&e.seat("", &["skills", "install", seat]).output().unwrap());
        ok(&e
            .seat("", &["statusline", "install", seat])
            .output()
            .unwrap());
    }
    ok(&e.seat("", &["team", "sync"]).output().unwrap());
    let grant = [
        "vault",
        "add",
        "NOTE",
        "--kind",
        "placeholder",
        "--grant",
        "a",
    ];
    ok(&e.seat("", &grant).output().unwrap());
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    set_secret(&e, &["TOKEN"], "shared-value");
    set_secret(&e, &["TOKEN", "--seat", "b"], "own-value");
    let s = read(&e.home.join(".seat-a/settings.json"));
    for put_in in [
        "hook tool a",
        "statusline --seat a",
        "150000",
        "sandbox",
        "seatwise-plugins",
    ] {
        assert!(s.contains(put_in), "{put_in}: {s}");
    }
    assert!(read(&e.home.join(".seat-b/.claude.json")).contains("mcpServers"));
    assert!(read(&e.home.join("proj-b/.claude/settings.local.json")).contains("effortLevel"));
    (e, before)
}

#[test]
fn uninstall_leaves_the_seats_and_projects_as_they_were_without_seatwise() {
    let (e, before) = all_set_up();
    let fake = format!("fake-claude{}", std::env::consts::EXE_SUFFIX);
    let now = || tree_of(&e.home, &["data/logs", "data/locks"]);

    // Shown, and refused without an answer: nothing changes.
    let was = now();
    let t = ok(&e.seat("", &["uninstall", "--dry-run"]).output().unwrap());
    for said in [
        "~/.seat-a",
        "~/.seat-b",
        "~/proj-b",
        "TOKEN",
        "cannot be undone",
        "logins",
        "shim",
    ] {
        assert!(t.contains(said), "{said}: {t}");
    }
    let out = e.seat("", &["uninstall"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("--yes"),
        "{}",
        text(&out)
    );
    assert!(now() == was, "{t}");

    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(
        !t.contains("shared-value") && !t.contains("own-value"),
        "{t}"
    );
    // How to go on without it, and what only the person can take out.
    for said in ["CLAUDE_CONFIG_DIR", ".seat-a", ".zshrc, line 3"] {
        assert!(t.contains(said), "{said}: {t}");
    }
    let mut left = tree_of(&e.home, &["config.toml", "data", ".Trash", ".local", &fake]);
    // Left beside the config where there is no trash, and named.
    if cfg!(windows) {
        assert!(
            left.remove("config.toml.lock").is_none() || t.contains("config.toml.lock"),
            "{t}"
        );
    }
    // Claude Code's own records, as its commands leave them.
    for seat in [".seat-a", ".seat-b"] {
        let state: serde_json::Value =
            serde_json::from_slice(&left[&format!("{seat}/.claude.json")]).unwrap();
        assert!(state["oauthAccount"].is_object(), "{state}");
        assert!(
            state["mcpServers"].as_object().is_none_or(|m| m.is_empty()),
            "{state}"
        );
        for list in ["installed_plugins.json", "known_marketplaces.json"] {
            let plugins = left.remove(&format!("{seat}/plugins/{list}")).unwrap();
            assert!(!String::from_utf8_lossy(&plugins).contains("seatwise"));
        }
    }
    // A file seatwise made for its own entries can stay, empty.
    assert_eq!(left.remove(".seat-b/settings.json").unwrap(), b"{}\n");
    for (name, text) in &before {
        if !name.ends_with(".claude.json") {
            let now = left
                .get(name)
                .map(|t| String::from_utf8_lossy(t).into_owned());
            assert_eq!(
                now.as_deref(),
                Some(&*String::from_utf8_lossy(text)),
                "{name}"
            );
        }
    }
    let more: Vec<_> = left.keys().filter(|n| !before.contains_key(*n)).collect();
    assert!(more.is_empty(), "{more:?}");

    // Its own files are in the trash, where there is one seatwise can use, and no secret with them.
    assert_eq!(e.config.exists(), cfg!(windows));
    assert_eq!(e.home.join("data").exists(), cfg!(windows));
    for (name, text) in tree_of(&e.home, &[&fake]) {
        let text = String::from_utf8_lossy(&text);
        assert!(
            !text.contains("shared-value") && !text.contains("own-value"),
            "{name}"
        );
    }
    if !cfg!(windows) {
        let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
        assert!(t.contains("nothing"), "{t}");
        assert!(!e.home.join("data").exists(), "{t}");
    }
}

#[test]
fn uninstall_that_cant_finish_keeps_what_it_needs_to_go_on() {
    let (e, _) = all_set_up();
    let file = e.home.join(".seat-b/settings.json");
    let good = read(&file);
    fs::write(&file, "{ damaged").unwrap();
    let out = e.seat("", &["uninstall", "--yes"]).output().unwrap();
    let t = text(&out);
    assert!(
        !out.status.success() && t.contains(".seat-b") && t.contains("again"),
        "{t}"
    );
    assert!(e.config.exists() && e.home.join("data").exists(), "{t}");
    assert!(
        read(&e.home.join("data/vault/secrets.json")).contains("own-value"),
        "{t}"
    );
    assert_eq!(read(&file), "{ damaged");

    fs::write(&file, good).unwrap();
    ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert_eq!(read(&file), "{}\n");
    assert_eq!(e.config.exists(), cfg!(windows));
}

#[test]
fn uninstall_is_a_persons_and_waits_for_running_sessions() {
    let e = setup_with("");
    let was = tree_of(&e.home, &["data"]);
    let out = e
        .seat("", &["uninstall", "--yes"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    let out = e
        .seat("", &["uninstall", "--yes"])
        .env("SEATWISE_PS_UNREADABLE", "1")
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("process list"),
        "{}",
        text(&out)
    );
    assert!(tree_of(&e.home, &["data"]) == was);
}

#[test]
fn uninstall_leaves_what_another_config_keeps_in_the_data_folder() {
    let e = secret_env();
    set_secret(&e, &["TOKEN", "--seat", "b"], "mine");
    let other = e.home.join("other.toml");
    fs::copy(&e.config, &other).unwrap();
    assert!(with_config(&e, &other, "", &["vault", "list"]).0);
    let (done, t) = with_config(&e, &other, "", &["uninstall", "--yes"]);
    assert!(done && t.contains("config.toml"), "{t}");
    assert!(
        read(&e.home.join("data/vault/secrets.json")).contains("mine"),
        "{t}"
    );
    assert!(e.config.exists());
    assert_eq!(other.exists(), cfg!(windows));
}

#[test]
fn uninstall_leaves_a_data_folder_that_holds_what_isnt_seatwises() {
    let e = setup_with("");
    let c = read(&e.config).replace("~/.seat-b", "~/data/seat-b");
    fs::write(&e.config, c).unwrap();
    fs::create_dir_all(e.home.join("data")).unwrap();
    fs::rename(e.home.join(".seat-b"), e.home.join("data/seat-b")).unwrap();
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert_eq!(
        fs::read_dir(e.home.join("data/bin")).unwrap().count(),
        0,
        "{t}"
    );
    assert!(t.contains("seat 'b'"), "{t}");
    assert!(e.home.join("data/seat-b/.credentials.json").exists(), "{t}");
}

#[test]
fn uninstall_stops_for_a_seat_whose_folder_cant_be_seen() {
    let e = setup_with("");
    let c = read(&e.config).replace("~/.seat-b", "~/drive/seat-b");
    fs::write(&e.config, c).unwrap();
    let out = e.seat("", &["uninstall", "--yes"]).output().unwrap();
    let t = text(&out);
    assert!(
        !out.status.success() && t.contains("drive") && t.contains("seat remove b"),
        "{t}"
    );
    assert!(e.config.exists());
}

#[test]
fn uninstall_keeps_a_skill_someone_edited_and_names_it() {
    let (e, _) = all_set_up();
    let dir = e.home.join(".seat-a/seatwise-plugins");
    let skill = dir.join("plugins/seatwise/skills/status/SKILL.md");
    fs::write(&skill, "my words").unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(t.contains("status"), "{t}");
    assert_eq!(tree_of(&dir, &[]).len(), 1, "{t}");
    assert_eq!(read(&skill), "my words");
}

#[test]
fn a_removed_seats_folder_keeps_nothing_of_seatwises() {
    let (e, before) = all_set_up();
    ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    let left = read(&e.home.join(".seat-a/settings.json"));
    assert_eq!(left.as_bytes(), before[".seat-a/settings.json"]);
    assert!(!e.home.join(".seat-a/seatwise-plugins").exists());
    // The other seat's stay.
    assert!(e.home.join(".seat-b/seatwise-plugins").exists());
    assert!(read(&e.home.join(".seat-b/settings.json")).contains("150000"));
}

/// A stand-in for the system's scheduler that knows whether the job is there (`job` in the home folder) and writes down
/// what it is told. With `JOB_STAYS` it doesn't stop it; `JOB_ENDS` is the code it gives for stopping. Gives the PATH to
/// run with, and the job's file.
#[cfg(unix)]
fn scheduler(e: &Env) -> (String, PathBuf) {
    let bin = e.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let (tool, file) = if cfg!(target_os = "macos") {
        let plist = "Library/LaunchAgents/io.github.seatwise.sentinel.plist";
        ("launchctl", plist)
    } else {
        let unit = ".config/systemd/user/seatwise-sentinel.timer";
        ("systemctl", unit)
    };
    let file = e.home.join(file);
    let script = r#"#!/bin/sh
job='HOME/job'
case "$*" in
    "print "*) [ -e "$job" ] || exit 113; exit 0 ;;
    "--user show "*)
        [ -e "$job" ] && printf 'ActiveState=active\nUnitFileState=enabled\n' \
            || printf 'ActiveState=inactive\nUnitFileState=disabled\n'
        exit 0 ;;
esac
[ -e 'FILE' ] && there=yes || there=no
echo "$* $there" >> 'HOME/calls'
case "$*" in
    "bootstrap "* | "--user enable "*) : > "$job" ;;
    "bootout "* | "--user disable "*)
        [ "$JOB_STAYS" ] || rm -f "$job"
        exit "${JOB_ENDS:-0}" ;;
esac
"#;
    executable(
        &bin.join(tool),
        script
            .replace("FILE", &p(&file))
            .replace("HOME", &p(&e.home)),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    (path, file)
}

/// The job is gone when the system says so, not when the command that stops it ends well, and what it takes to stop it
/// stays until then.
#[cfg(unix)]
#[test]
fn the_sentinels_job_is_gone_when_the_system_says_so() {
    job_gone_when_the_system_says_so(&["sentinel", "uninstall"]);
}

#[cfg(unix)]
#[test]
fn uninstall_waits_for_the_sentinels_job_to_be_gone() {
    job_gone_when_the_system_says_so(&["uninstall", "--yes"]);
}

#[cfg(unix)]
fn job_gone_when_the_system_says_so(args: &[&str]) {
    for (stays, ends) in [(false, "0"), (false, "1"), (true, "0"), (true, "1")] {
        let e = setup_with("");
        let (path, file) = scheduler(&e);
        let run = |args: &[&str], more: &[(&str, &str)]| {
            let mut seat = e.seat("", args);
            seat.env("PATH", &path).envs(more.iter().copied());
            seat.output().unwrap()
        };
        ok(&run(&["sentinel", "install"], &[]));
        assert!(e.home.join("job").exists() && file.exists());
        let mut more = vec![("JOB_ENDS", ends)];
        if stays {
            more.push(("JOB_STAYS", "1"));
        }
        let o = run(args, &more);
        let t = format!("{args:?}, stays {stays}, ends {ends}: {}", text(&o));
        assert_eq!(o.status.code(), Some(i32::from(stays)), "{t}");
        assert_eq!(file.exists(), stays, "{t}");
        if !stays {
            continue;
        }
        assert!(e.config.exists(), "{t}");
        assert!(
            !t.contains("job is gone") && !t.contains("schedule removed"),
            "{t}"
        );
        assert!(t.contains("seatwise") && t.contains("delete ~/"), "{t}");
        // Once it can be stopped, the same again finishes it.
        ok(&run(args, &[]));
        assert!(!e.home.join("job").exists() && !file.exists());
    }
}

/// Both stop the job while its file is still there: afterwards the system doesn't know which one is meant.
#[cfg(unix)]
#[test]
fn the_sentinels_job_is_stopped_before_its_file_goes() {
    for args in [&["sentinel", "uninstall"][..], &["uninstall", "--yes"]] {
        let e = setup_with("");
        let (path, file) = scheduler(&e);
        let log = e.home.join("calls");
        let last = if cfg!(target_os = "macos") {
            "bootout"
        } else {
            "disable"
        };
        let run = |args: &[&str]| ok(&e.seat("", args).env("PATH", &path).output().unwrap());
        run(&["sentinel", "install"]);
        assert!(file.exists(), "{}", p(&file));
        fs::remove_file(&log).unwrap();
        run(args);
        let calls = read(&log);
        assert!(
            calls.contains(last) && !calls.contains(" no"),
            "{args:?}: {calls}"
        );
        assert!(!file.exists());
    }
}

#[test]
fn uninstall_names_what_it_leaves_and_why() {
    let (e, _) = all_set_up();
    // In a folder of its own, with what is the person's beside it.
    let dir = e.home.join("conf/seatwise");
    fs::create_dir_all(dir.join("shared")).unwrap();
    fs::write(dir.join("shared/CLAUDE.md"), "mine").unwrap();
    for name in [
        "config.toml",
        "config.toml.bak",
        "config.toml.bak.2",
        "config.toml.backup-mine",
    ] {
        fs::copy(&e.config, dir.join(name)).unwrap();
    }
    fs::remove_file(&e.config).unwrap();
    let config = dir.join("config.toml");
    // The preset was written by the config at its old place, which is gone: that one's, not this one's.
    let (done, t) = with_config(&e, &config, "", &["uninstall", "--dry-run"]);
    assert!(
        done && t.contains("kept: ~/data") && t.contains("~/config.toml, which isn't there now"),
        "{t}"
    );
    for f in fs::read_dir(e.home.join("data/preset")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    fs::remove_dir_all(e.home.join("data/vault")).unwrap();
    let (done, t) = with_config(&e, &config, "", &["team", "sync"]);
    assert!(done, "{t}");
    let pulled = e.home.join("proj-b/.env.local");
    fs::create_dir_all(e.home.join("data/vault")).unwrap();
    let record = serde_json::json!({ p(&pulled): {"digest": "x", "all": true} });
    fs::write(e.home.join("data/vault/pulled.json"), record.to_string()).unwrap();
    fs::write(&pulled, "A=1\n").unwrap();

    let (done, t) = with_config(&e, &config, "", &["uninstall", "--yes"]);
    assert!(
        done && t.contains("~/proj-b/.env.local") && t.contains("conf/seatwise/shared"),
        "{t}"
    );
    assert!(pulled.exists());
    let mut left = tree_of(&dir, &[]);
    if cfg!(windows) {
        left.retain(|n, _| !matches!(n.as_str(), "config.toml" | "config.toml.lock"));
    }
    let left: Vec<_> = left.into_keys().collect();
    // Copies a person made have the same names as those of `seat init --force`.
    assert_eq!(
        left,
        [
            "config.toml.backup-mine",
            "config.toml.bak",
            "config.toml.bak.2",
            "shared/CLAUDE.md"
        ],
        "{t}"
    );
}

#[test]
fn uninstall_goes_on_without_a_project_that_isnt_there() {
    let (e, _) = all_set_up();
    let (at, away) = (e.home.join("proj-b"), e.home.join("away"));
    fs::rename(&at, &away).unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(t.contains("~/proj-b isn't there"), "{t}");
    assert!(!at.exists());
    assert!(read(&away.join(".claude/settings.local.json")).contains("effortLevel"));
}

#[cfg(unix)]
#[test]
fn uninstall_leaves_another_setups_sentinel_job() {
    let e = setup_with("");
    let (path, _) = scheduler(&e);
    let log = e.home.join("calls");
    // Its name starts like this one's.
    let other = e.home.join("config.toml.old");
    fs::copy(&e.config, &other).unwrap();
    let run = |config: &Path, args: &[&str]| {
        let mut seat = e.seat("", args);
        ok(&seat
            .env("PATH", &path)
            .env("SEATWISE_CONFIG", config)
            .output()
            .unwrap())
    };
    run(&other, &["sentinel", "install"]);
    fs::remove_file(&log).unwrap();
    let t = run(&e.config, &["uninstall", "--yes"]);
    assert!(t.contains("another config"), "{t}");
    assert!(!log.exists(), "{}", read(&log));
    // Its own goes.
    run(&other, &["uninstall", "--yes"]);
    assert!(log.exists());
}

#[cfg(unix)]
#[test]
fn uninstall_says_that_linked_files_stay() {
    let e = setup_with("");
    let (data, real) = (e.home.join("data"), e.home.join("drive"));
    fs::create_dir_all(real.join("logs")).unwrap();
    let _ = fs::remove_dir_all(&data);
    std::os::unix::fs::symlink(&real, &data).unwrap();
    let dotfile = e.home.join("dotfile.toml");
    fs::rename(&e.config, &dotfile).unwrap();
    std::os::unix::fs::symlink(&dotfile, &e.config).unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(
        t.contains("kept: ~/data") && t.contains("dotfile.toml"),
        "{t}"
    );
    assert!(real.exists() && dotfile.exists());
    assert!(e.config.symlink_metadata().is_err(), "{t}");
}

#[test]
fn guard_shows_and_sets_the_level_and_puts_the_hooks_in() {
    let e = setup_with("# mine\nenforcement = \"off\"");
    let run = |args: &[&str]| ok(&e.seat("", args).output().unwrap());
    let hooked = |seat: &str| {
        let file = e.home.join(format!(".seat-{seat}/settings.json"));
        file.exists() && read(&file).contains(&format!("hook tool {seat}"))
    };
    let t = run(&["guard"]);
    assert!(
        t.contains("off") && t.contains("strict") && t.contains("seat guard"),
        "{t}"
    );

    // One seat.
    let t = run(&["guard", "alpha", "strict"]);
    assert!(t.contains("seat 'a': strict"), "{t}");
    assert!(hooked("a") && !hooked("b"));
    // Every seat: one with a level of its own keeps it, and that is said.
    let t = run(&["guard", "warn"]);
    assert!(
        t.contains("seat 'b': warn") && t.contains("seat 'a': strict"),
        "{t}"
    );
    assert!(
        t.contains("its own") && t.contains("seat guard a default"),
        "{t}"
    );
    assert!(hooked("a") && hooked("b"));
    let c = read(&e.config);
    assert!(
        c.contains("# mine") && c.contains("enforcement = \"warn\""),
        "{c}"
    );
    // Back to everybody's.
    let t = run(&["guard", "a", "default"]);
    assert!(t.contains("seat 'a': warn"), "{t}");
    assert!(!read(&e.config).contains("strict"));
    let t = run(&["guard", "off"]);
    assert!(
        t.contains("seat 'a': off") && !hooked("a") && !hooked("b"),
        "{t}"
    );

    for (args, code) in [
        (&["guard", "loud"][..], 4),
        (&["guard", "a", "loud"], 2),
        (&["guard", "default"], 1),
    ] {
        let out = e.seat("", args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {}", text(&out));
    }
}

#[test]
fn guard_is_set_by_a_person_and_shown_to_anyone() {
    let e = setup_with("enforcement = \"strict\"");
    let was = read(&e.config);
    let inside = |args: &[&str]| e.seat("", args).env("CLAUDECODE", "1").output().unwrap();
    for args in [
        &["guard", "off"][..],
        &["guard", "a", "off"],
        &["guard", "a", "default"],
    ] {
        let out = inside(args);
        assert_eq!(out.status.code(), Some(3), "{args:?}: {}", text(&out));
    }
    assert_eq!(read(&e.config), was);
    ok(&inside(&["guard"]));
    ok(&inside(&["guard", "a"]));
}

#[test]
fn guard_fails_where_the_hooks_cant_be_put_in() {
    let e = setup_with("enforcement = \"off\"");
    fs::write(e.home.join(".seat-b/settings.json"), "{ damaged").unwrap();
    let out = e.seat("", &["guard", "strict"]).output().unwrap();
    let t = text(&out);
    assert!(
        !out.status.success() && t.contains("seat 'b'") && t.contains("not guarded"),
        "{t}"
    );
    assert!(
        read(&e.home.join(".seat-a/settings.json")).contains("hook tool a"),
        "{t}"
    );
    let t = text(&e.seat("", &["guard"]).output().unwrap());
    assert!(
        t.lines()
            .any(|l| l.starts_with("b ") && l.contains("can't be read")),
        "{t}"
    );
}

#[test]
fn run_dry_run_shows_the_start_and_changes_nothing() {
    let e = setup_with(
        "enforcement = \"strict\"\ntrack = [\"settings.json\"]\n\
         [preset.fast.settings]\neffortLevel = \"low\"\n\
         [[group]]\nname = \"g\"\npaths = [\"~/proj-a\"]\npreset = \"fast\"",
    );
    sign_in(&e.home.join(".seat-a"));
    let all = || tree_of(&e.home, &["data/logs"]);
    let was = all();
    let started = |t: &str| t.contains("SEAT=");
    for args in [
        &["run", "--dry-run", "a", "--model", "opus"][..],
        &["run", "a", "--dry-run", "--model", "opus"],
        &["run", "--dry-run", "auto", "--model", "opus"],
    ] {
        let t = ok(&e.seat("proj-a", args).output().unwrap());
        for said in [
            "seat 'a'",
            ".seat-a",
            "strict",
            "fast",
            "effortLevel",
            "--model opus",
        ] {
            assert!(t.contains(said), "{args:?}: {said}: {t}");
        }
        // Not in yet: the start puts them in.
        assert!(t.contains("hooks") && t.contains("missing"), "{t}");
        assert!(!started(&t) && !t.contains("--dry-run"), "{t}");
        assert!(all() == was, "{args:?}: {t}");
    }
    // What it shows is what the start gets.
    let real = ok(&e
        .seat("proj-a", &["run", "a", "--model", "opus"])
        .output()
        .unwrap());
    assert!(
        started(&real) && real.contains("effortLevel") && real.contains("opus"),
        "{real}"
    );
    let t = ok(&e
        .seat("proj-a", &["run", "--dry-run", "a"])
        .output()
        .unwrap());
    assert!(!t.contains("missing"), "{t}");
    // A subcommand's own --dry-run stays the agent's.
    let t = text(
        &e.seat("proj-a", &["run", "a", "project", "--dry-run"])
            .output()
            .unwrap(),
    );
    assert!(started(&t), "{t}");
}

#[test]
fn run_dry_run_answers_as_the_start_would() {
    let e = setup_with("enforcement = \"strict\"");
    for (dir, args) in [
        ("proj-b", &["a"][..]),
        ("proj-b", &["--with", "nothing-like-it", "b"]),
        ("closed", &["auto"]),
        ("", &["nobody"]),
    ] {
        let real = e.seat(dir, &[&["run"], args].concat()).output().unwrap();
        let dry = e
            .seat(dir, &[&["run", "--dry-run"], args].concat())
            .output()
            .unwrap();
        assert!(!real.status.success(), "{dir} {args:?}: {}", text(&real));
        assert_eq!(
            dry.status.code(),
            real.status.code(),
            "{dir} {args:?}: {}",
            text(&dry)
        );
    }
    // A file that can't be read: a strict start would stop there too.
    let file = e.home.join(".seat-a/settings.json");
    fs::write(&file, "{ damaged").unwrap();
    for dry in [&["run", "a"][..], &["run", "--dry-run", "a"]] {
        let out = e.seat("proj-a", dry).output().unwrap();
        assert!(
            !out.status.success() && !text(&out).contains("SEAT="),
            "{}",
            text(&out)
        );
    }
    assert_eq!(read(&file), "{ damaged");
}

#[test]
fn run_dry_run_names_exported_secrets_and_never_shows_them() {
    let e = secret_env();
    let c = read(&e.config).replace("[vault.TOKEN]", "[vault.TOKEN]\nexport = true");
    fs::write(&e.config, c).unwrap();
    set_secret(&e, &["TOKEN"], "hush-hush");
    let t = ok(&e
        .seat("proj-a", &["run", "--dry-run", "a"])
        .output()
        .unwrap());
    assert!(t.contains("TOKEN") && !t.contains("hush-hush"), "{t}");
}

#[test]
fn run_dry_run_foresees_what_the_start_sets_up_and_where_it_stops() {
    // A compaction window that can't be written stops a start, also where the guard only warns.
    let e = setup_with("enforcement = \"warn\"\ncompact = \"300000\"");
    fs::write(e.home.join(".seat-a/settings.json"), "{ damaged").unwrap();
    for args in [&["run", "a"][..], &["run", "--dry-run", "a"]] {
        let out = e.seat("proj-a", args).output().unwrap();
        let t = text(&out);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {t}");
        assert!(!t.contains("SEAT="), "{t}");
    }

    // A config folder that isn't there, and a variable that doesn't count here.
    let e = setup_with("enforcement = \"off\"");
    fs::remove_dir_all(e.home.join(".seat-a")).unwrap();
    let out = e
        .seat("proj-a", &["run", "--dry-run", "a"])
        .env("SEATWISE_FORCE", "1")
        .output()
        .unwrap();
    let t = ok(&out);
    assert!(t.contains("the start makes it"), "{t}");
    assert!(text(&out).contains("SEATWISE_FORCE is ignored"), "{t}");
    assert!(!e.home.join(".seat-a").exists());

    // A sandbox that was set and is out of the config again.
    let e = setup_with("enforcement = \"off\"");
    ok(&e.seat("", &["sandbox", "a", "write"]).output().unwrap());
    let c = read(&e.config);
    let without: Vec<&str> = c.lines().filter(|l| !l.contains("sandbox =")).collect();
    assert_ne!(without.len(), c.lines().count(), "{c}");
    fs::write(&e.config, without.join("\n")).unwrap();
    let was = read(&e.home.join(".seat-a/settings.json"));
    let t = ok(&e
        .seat("proj-a", &["run", "--dry-run", "a"])
        .output()
        .unwrap());
    assert!(t.contains("sandbox") && t.contains("takes it back"), "{t}");
    assert_eq!(read(&e.home.join(".seat-a/settings.json")), was);

    let out = e
        .seat("proj-a", &["run", "--dry-run", "--handoff", "x", "a"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

/// What docs/stability.md promises from 1.0 on. Adding to it is fine; taking something out needs a new major version.
const STABLE: [(&str, &[&str]); 19] = [
    ("run", &["--dry-run"]),
    ("init", &["--print", "--force"]),
    ("add", &["--config-dir", "--alias", "--from"]),
    ("remove", &["--purge", "--dry-run", "--yes"]),
    ("login", &[]),
    ("pin", &[]),
    ("link", &[]),
    ("unlink", &[]),
    ("owner", &["--json"]),
    ("list", &["--json"]),
    ("ps", &["--json"]),
    ("guard", &[]),
    ("doctor", &["--fix", "--json"]),
    ("check", &["--json"]),
    ("enable", &[]),
    ("disable", &[]),
    ("shell-init", &[]),
    ("config-path", &[]),
    ("uninstall", &["--dry-run", "--yes"]),
];

/// The words in backticks in a line.
fn quoted(line: &str) -> Vec<&str> {
    line.split('`').skip(1).step_by(2).collect()
}

#[test]
fn stable_commands_are_the_ones_the_page_lists_and_the_program_has() {
    let page = include_str!("../docs/stability.md");
    let listed: Vec<(&str, Vec<&str>)> = page
        .lines()
        .filter(|l| l.starts_with("| `seat "))
        .map(|l| {
            let words = quoted(l);
            let name = words[0].split(' ').nth(1).unwrap();
            let flags = words.into_iter().filter(|w| w.starts_with("--")).collect();
            (name, flags)
        })
        .collect();
    let held: Vec<(&str, Vec<&str>)> = STABLE.iter().map(|(n, f)| (*n, f.to_vec())).collect();
    assert_eq!(listed, held);

    let e = setup();
    for (name, flags) in STABLE {
        let help = ok(&e.seat("", &[name, "--help"]).output().unwrap());
        for flag in flags {
            let there = help
                .split_whitespace()
                .any(|w| w.trim_end_matches(',') == *flag);
            assert!(there, "seat {name} {flag}: {help}");
        }
    }
}

#[test]
fn stable_config_keys_are_read() {
    let e = setup();
    let own = r#"version = 1
enforcement = "warn"
default_seat = "a"
[[seat]]
name = "a"
aliases = ["alpha"]
agent = "claude"
enabled = true
config_dir = "~/.seat-a"
org_uuid = "org-a"
org_name = "Org"
email = "a@example.com"
enforcement = "strict"
link = "copy"
[[folder]]
path = "~/proj-a"
owner = "a"
[[folder]]
path = "~/start"
owner = "any"
[[folder]]
path = "~/closed"
owner = "none"
"#;
    fs::write(&e.config, own).unwrap();
    ok(&e.seat("", &["list"]).output().unwrap());
    let page = include_str!("../docs/stability.md");
    let line = |start: &str| {
        let l = page.lines().find(|l| l.starts_with(start));
        quoted(l.unwrap_or_else(|| panic!("no line {start}"))).split_off(1)
    };
    let keys = |from: &str| -> Vec<&str> {
        own[own.find(from).unwrap()..]
            .lines()
            .skip(usize::from(from.starts_with('[')))
            .take_while(|l| !l.starts_with('['))
            .map(|l| l.split(' ').next().unwrap())
            .collect()
    };
    assert_eq!(line("| top of the file (`config.toml`)"), keys("version"));
    assert_eq!(line("| `[[seat]]`"), keys("[[seat]]"));
    assert_eq!(line("| `[[folder]]`"), keys("[[folder]]"));
    // What the page's commands write besides is read as well.
    let more = own.replacen(
        "link = \"copy\"",
        "link = \"copy\"\nplan = \"max-20x\"\nprofile = \"standard\"\ndesktop = { user_data_dir = \"default\" }",
        1,
    );
    fs::write(&e.config, more).unwrap();
    ok(&e.seat("", &["list"]).output().unwrap());
    let also = page
        .lines()
        .find(|l| l.contains("`user_data_dir`"))
        .unwrap();
    for key in ["plan", "profile", "desktop"] {
        assert!(quoted(also).contains(&key), "{key}: {also}");
    }
    // A key it doesn't know is named, never passed over.
    fs::write(&e.config, format!("no_such_key = 1\n{own}")).unwrap();
    let out = e.seat("", &["list"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("no_such_key"),
        "{}",
        text(&out)
    );
}

#[test]
fn stable_json_keeps_its_fields() {
    let e = setup();
    // Each field and what it can be: a string, a number, true or false, a list; `?`: or null.
    for (args, at, held) in [
        (
            &["owner", "--json"][..],
            "",
            "schema:n path:s kind:s owner:s? run_seat:s? run_agent:s? enforcement:s?",
        ),
        (&["list", "--json"], "", "schema:n seats:l"),
        (
            &["list", "--json"],
            "/seats/0",
            "name:s aliases:l agent:s enabled:b config_dir:s signed_in:b identity:s desktop_account:s? \
             desktop_account_seen:n? pinned:b plan:s? enforcement:s guard_configured:b hooks:s hook_contract:n? \
             link:s profile:s? folders:l",
        ),
        (&["ps", "--json"], "", "schema:n sessions:l"),
        (
            &["doctor", "--json"],
            "",
            "schema:n ok:b repaired:b? config:s config_format:n hook_contract:n findings:l",
        ),
        (
            &["doctor", "--json"],
            "/findings/0",
            "level:s message:s fixable:b",
        ),
        (
            &["check", "a", "--json"],
            "",
            "schema:n seat:s path:s checks:l",
        ),
        (
            &["check", "a", "--json"],
            "/checks/0",
            "name:s status:s detail:s",
        ),
    ] {
        // In a folder of a seat and in one of none, where more of it is null.
        for dir in ["proj-a", "elsewhere"] {
            let args: Vec<&str> = args.to_vec();
            let out = e.seat(dir, &args).output().unwrap();
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(v["schema"], 1, "{args:?}");
            let v = v
                .pointer(at)
                .unwrap_or_else(|| panic!("{args:?}: no {at}"))
                .as_object()
                .unwrap();
            for f in held.split_whitespace() {
                let (name, kind) = f.split_once(':').unwrap();
                let now = v
                    .get(name)
                    .unwrap_or_else(|| panic!("{args:?} {at}: no {name}"));
                let fits = match kind.trim_end_matches('?') {
                    "s" => now.is_string(),
                    "n" => now.is_u64(),
                    "b" => now.is_boolean(),
                    _ => now.is_array(),
                };
                assert!(
                    fits || kind.ends_with('?') && now.is_null(),
                    "{args:?} {at}: {f} is {now}"
                );
            }
        }
    }
}

#[test]
fn stable_exit_codes() {
    let e = setup();
    let code = |dir: &str, args: &[&str]| {
        let out = e.seat(dir, args).output().unwrap();
        (out.status.code().unwrap(), text(&out))
    };
    assert_eq!(code("", &["list"]).0, 0);
    assert_eq!(code("", &["add", "a"]).0, 1);
    assert_eq!(code("", &["list", "--no-such-flag"]).0, 2);
    assert_eq!(code("proj-b", &["run", "a"]).0, 3);
    let inside = e
        .seat("", &["guard", "off"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert_eq!(inside.status.code(), Some(3), "{}", text(&inside));
    for args in [
        &["run", "nobody"][..],
        &["run", "--dry-run", "nobody"],
        &["remove", "nobody", "--yes"],
        &["add", "new", "--from", "nobody"],
        &["login", "nobody"],
        &["pin", "nobody"],
        &["link", "nobody"],
        &["guard", "nobody"],
        &["guard", "nobody", "warn"],
        &["check", "nobody"],
        &["enable", "nobody"],
        &["disable", "nobody"],
    ] {
        let (c, t) = code("", args);
        assert_eq!(c, 4, "{args:?}: {t}");
    }
}

#[cfg(unix)]
#[test]
fn a_started_agents_exit_code_is_its_own() {
    let e = setup();
    let agent = e.home.join("ends-with-3");
    executable(&agent, "#!/bin/sh\nexit 3\n");
    let mut cmd = e.seat("proj-a", &["run", "a"]);
    let out = cmd.env("SEATWISE_CLAUDE", &agent).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(!text(&out).contains("resolution"), "{}", text(&out));
}

#[test]
fn hooks_of_any_contract_still_guard() {
    use std::io::Write;
    let e = setup();
    let input = edit_input(&e, "proj-a", "proj-b/x").to_string();
    for contract in [
        &[][..],
        &["--contract", "0"],
        &["--contract", "1"],
        &["--contract", "99"],
    ] {
        let mut child = e
            .seat("", &[&["hook", "tool", "a"], contract].concat())
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{contract:?}: {}", text(&out));
    }
}

#[test]
fn a_start_that_isnt_made_hides_account_details_from_an_agent() {
    let e = setup_with(
        "enforcement = \"strict\"\n[preset.p.settings]\nenv = { WHO = \"org-b\" }\n\
         [[group]]\nname = \"g\"\npaths = [\"~/proj-a\", \"~/proj-b\"]\npreset = \"p\"",
    );
    let c = read(&e.config).replace("org_uuid = \"org-b\"", "org_uuid = \"org-b\"\n        org_name = \"Secret Org\"\n        email = \"who@example.com\"");
    fs::write(&e.config, c).unwrap();
    for (dir, args) in [
        ("proj-b", &["run", "--dry-run", "b"][..]),
        ("proj-b", &["run", "b", "--dry-run"]),
        ("proj-a", &["run", "--dry-run", "a"]),
        ("proj-b", &["run", "b"]),
    ] {
        for agent in [true, false] {
            let mut cmd = e.seat(dir, args);
            cmd.env_remove("SEATWISE_REVEAL");
            if agent {
                cmd.env("CLAUDECODE", "1");
            }
            let t = text(&cmd.output().unwrap());
            for secret in ["org-b", "org-x", "Secret Org", "who@example.com"] {
                assert!(
                    !t.contains(secret),
                    "{args:?}, agent: {agent}: {secret}: {t}"
                );
            }
        }
    }
}

fn run_text(e: &Env, dir: &str, args: &[&str]) -> (Option<i32>, String) {
    let o = e.seat(dir, args).output().unwrap();
    (o.status.code(), text(&o))
}

fn owner_json(e: &Env, dir: &str) -> serde_json::Value {
    let o = e.seat(dir, &["owner", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    // `any`, `none` or `unassigned` where it is no seat's.
    let which = if v["owner"].is_null() {
        "kind"
    } else {
        "owner"
    };
    v[which].clone()
}

#[test]
fn uninstall_never_takes_a_persons_files_with_the_data_folder() {
    // Something of theirs in seatwise's folder.
    let e = setup_with("");
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    let notes = e.home.join("data/notes.md");
    fs::write(&notes, "mine").unwrap();
    for args in [&["uninstall", "--dry-run"][..], &["uninstall", "--yes"]] {
        let (code, t) = run_text(&e, "", args);
        assert_eq!(code, Some(0), "{t}");
        assert!(t.contains("kept: ~/data") && t.contains("notes.md"), "{t}");
    }
    assert_eq!(read(&notes), "mine");

    // Their project named as the data folder, which has a folder of a name seatwise uses too.
    let e = setup_with("");
    fs::create_dir_all(e.home.join("proj-b/logs")).unwrap();
    fs::write(e.home.join("proj-b/logs/work.txt"), "mine").unwrap();
    let o = e
        .seat("", &["uninstall", "--yes"])
        .env("SEATWISE_DATA", e.home.join("proj-b"))
        .output()
        .unwrap();
    let t = ok(&o);
    assert!(t.contains("the folder ~/proj-b is in it"), "{t}");
    assert_eq!(read(&e.home.join("proj-b/logs/work.txt")), "mine");
}

#[cfg(unix)]
#[test]
fn uninstall_isnt_done_when_the_trash_takes_nothing() {
    let e = setup_with("");
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    // No folder can be made where a file is.
    fs::create_dir_all(e.home.join(".local/share")).unwrap();
    let trash = [".Trash", ".local/share/Trash"].map(|t| e.home.join(t));
    for t in &trash {
        fs::write(t, "").unwrap();
    }
    let (code, t) = run_text(&e, "", &["uninstall", "--yes"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("not finished") && t.contains("~/data"), "{t}");
    assert!(e.config.exists() && e.home.join("data").exists(), "{t}");
    for t in &trash {
        fs::remove_file(t).unwrap();
    }
    let (code, t) = run_text(&e, "", &["uninstall", "--yes"]);
    assert_eq!(code, Some(0), "{t}");
    assert!(!e.config.exists() && !e.home.join("data").exists(), "{t}");
}

#[test]
fn uninstall_says_before_it_starts_what_the_trash_wont_take() {
    let e = setup_with("");
    let away = tempfile::tempdir().unwrap();
    fs::create_dir_all(away.path().join("logs")).unwrap();
    for how in ["--dry-run", "--yes"] {
        let o = e
            .seat("", &["uninstall", how])
            .env("SEATWISE_DATA", away.path())
            .output()
            .unwrap();
        let t = ok(&o);
        assert!(
            t.contains("left for you to delete (it is outside your home folder)"),
            "{t}"
        );
    }
    assert!(away.path().join("logs").exists());
}

#[test]
fn uninstall_leaves_what_only_has_the_name_of_a_config_copy() {
    let e = setup_with("");
    let folder = e.home.join("config.toml.bak.3");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("notes.md"), "mine").unwrap();
    let list = e.home.join("config.toml.bak.4");
    fs::write(&list, "my shopping list").unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(folder.join("notes.md").exists() && list.exists(), "{t}");
    assert!(
        t.contains("config.toml.bak.3, ~/config.toml.bak.4, not known"),
        "{t}"
    );
}

#[test]
fn a_config_with_inline_entries_keeps_all_of_them() {
    let inline = |e: &Env, folders: &str| {
        let c = read(&e.config);
        let seats = &c[..c.find("[[folder]]").unwrap()];
        fs::write(&e.config, format!("{folders}\n{seats}")).unwrap();
    };
    let e = setup_with("");
    inline(
        &e,
        "# whose is what\nfolder = [{ path = \"~/proj-a\", owner = \"a\" }, { path = \"~/closed\", owner = \"none\" }, \
         { path = \"~/c#\", owner = \"any\" }]",
    );
    let there = p(&e.home.join("elsewhere"));
    ok(&e.seat("", &["link", "b", &there]).output().unwrap());
    assert_eq!(owner_json(&e, "proj-a"), "a");
    assert_eq!(owner_json(&e, "closed"), "none");
    assert_eq!(owner_json(&e, "elsewhere"), "b");
    let c = read(&e.config);
    assert!(c.contains("# whose is what") && c.contains("c#"), "{c}");

    // An empty list, as some write it to say that there is none.
    let e = setup_with("");
    inline(&e, "# none yet\nfolder = []");
    let (code, t) = run_text(&e, "", &["link", "b", &p(&e.home.join("elsewhere"))]);
    assert_eq!(code, Some(0), "{t}");
    assert_eq!(owner_json(&e, "elsewhere"), "b");
    assert!(read(&e.config).contains("# none yet"));

    // What can't be kept is refused, and the file stays as it was.
    let e = setup_with("");
    inline(
        &e,
        "folder = [\n  # the client\n  { path = \"~/proj-a\", owner = \"a\" },\n]",
    );
    let before = read(&e.config);
    let (code, t) = run_text(&e, "", &["link", "b", &p(&e.home.join("elsewhere"))]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("[[folder]]"), "{t}");
    assert_eq!(read(&e.config), before);
}

#[test]
fn a_folder_that_is_in_the_config_twice_gets_one_owner() {
    let e = setup_with("");
    let c = read(&e.config) + "\n[[folder]]\npath = \"~/start/../proj-b\" # again\nowner = \"a\"\n";
    let owners = |c: &str| -> Vec<String> {
        let t: toml::Table = c.parse().unwrap();
        let all = t["folder"].as_array().unwrap().iter();
        all.filter(|f| f["path"].as_str().unwrap().ends_with("proj-b"))
            .map(|f| f["owner"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(owners(&c), ["b", "a"]);
    fs::write(&e.config, c).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(t.contains("is in the config 2 times, for b and a"), "{t}");
    let there = p(&e.home.join("proj-b"));
    ok(&e.seat("", &["link", "none", &there]).output().unwrap());
    assert_eq!(owner_json(&e, "proj-b"), "none");
    let c = read(&e.config);
    assert_eq!(owners(&c), ["none", "none"], "both stay: {c}");
    assert!(c.contains("proj-b\" # again"), "{c}");
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(!t.contains("2 times"), "{t}");
}

#[test]
fn all_is_every_seat_and_no_seats_name() {
    let e = setup();
    for args in [&["add", "all"][..], &["add", "c", "--alias", "All"]] {
        let (code, t) = run_text(&e, "", args);
        assert_eq!(code, Some(1), "{t}");
        assert!(t.contains("every seat"), "{t}");
    }
    // A config from before that has one works, and a command that can't tell which is meant does nothing.
    let c = read(&e.config).replace("aliases = [\"alpha\"]", "aliases = [\"all\"]");
    fs::write(&e.config, &c).unwrap();
    for args in [
        &["guard", "all", "off"][..],
        &["compact", "all", "sharp"],
        &["sandbox", "all", "read"],
        &["guard", "all"],
    ] {
        let (code, t) = run_text(&e, "", args);
        assert_eq!(code, Some(1), "{args:?}: {t}");
        assert!(t.contains("one of your seats is called that"), "{t}");
    }
    assert_eq!(read(&e.config), c);
    ok(&e.seat("", &["list"]).output().unwrap());
    ok(&e.seat("", &["guard", "a", "warn"]).output().unwrap());
}

#[test]
fn a_probe_in_a_folder_of_no_seat_uses_none() {
    let e = setup();
    let before = tree_of(&e.home, &[]);
    for dir in ["closed", "elsewhere", "start"] {
        for args in [
            &["run", "auto", "--version"][..],
            &["run", "--dry-run", "auto", "-h"],
        ] {
            let o = e
                .seat(dir, args)
                .env("ANTHROPIC_API_KEY", "k")
                // Asked from a session of seat a.
                .env("SEATWISE_SEAT", "a")
                .env("CLAUDE_CONFIG_DIR", e.home.join(".seat-a"))
                .output()
                .unwrap();
            let t = ok(&o);
            assert!(!t.contains("seat-a") && !t.contains("seat-b"), "{dir}: {t}");
            assert!(
                !t.contains("KEY=set") && !t.contains("SEAT=a"),
                "{dir}: {t}"
            );
        }
    }
    let mut after = tree_of(&e.home, &[]);
    after.retain(|name, _| !name.starts_with("data/logs/"));
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        before.keys().collect::<Vec<_>>()
    );
    assert!(after == before);
    // A session there is still refused.
    ok_not(&e.seat("closed", &["run", "auto"]).output().unwrap());
}

#[test]
fn a_pin_is_one_whole_account_or_none() {
    let e = setup_with("");
    let state = |seat: &str, account: &str| {
        let file = e.home.join(format!(".seat-{seat}/.claude.json"));
        fs::write(file, format!("{{\"oauthAccount\":{account}}}")).unwrap();
    };
    let before = read(&e.config);
    state("a", "{}");
    let (code, t) = run_text(&e, "", &["pin", "a"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(
        t.contains("nothing pinned") && !t.contains("pinned to"),
        "{t}"
    );
    assert_eq!(read(&e.config), before);

    state("b", "{\"emailAddress\":\"new@example.com\"}");
    let (code, t) = run_text(&e, "", &["pin", "b"]);
    assert_eq!(code, Some(0), "{t}");
    let c = read(&e.config);
    assert!(c.contains("new@example.com") && !c.contains("org-b"), "{c}");
}

#[test]
fn hooks_count_only_where_they_guard() {
    let e = setup();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    let f = e.home.join(".seat-a/settings.json");
    let good = read(&f);
    let guard = || run_text(&e, "", &["guard", "a"]).1;
    assert!(guard().contains("hooks in place"));
    let swapped = good
        .replace("hook prompt a", "hook TMP a")
        .replace("hook tool a", "hook prompt a")
        .replace("hook TMP a", "hook tool a");
    let waits_for_nothing = good.replacen(
        "\"type\": \"command\"",
        "\"async\": true, \"type\": \"command\"",
        1,
    );
    for broken in [swapped, waits_for_nothing] {
        assert_ne!(broken, good);
        fs::write(&f, &broken).unwrap();
        let t = guard();
        assert!(t.contains("out of date"), "{t}");
        ok(&e.seat("proj-a", &["run", "a"]).output().unwrap());
        assert!(guard().contains("hooks in place"));
        assert_eq!(read(&f), good);
    }
}

#[test]
fn another_programs_hook_of_the_same_form_stays() {
    let e = setup();
    let f = e.home.join(".seat-a/settings.json");
    let theirs = "\"/opt/example-helper\" hook tool project";
    let put = serde_json::json!({"hooks": {"PreToolUse": [{"hooks": [
        {"type": "command", "command": theirs},
        {"type": "command", "command": "X=1 \"/old/place/seat\" hook tool a"},
    ]}]}});
    fs::write(&f, put.to_string()).unwrap();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    let s = read(&f);
    assert!(s.contains("/opt/example-helper"), "{s}");
    assert!(!s.contains("/old/place"), "{s}");
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(t.contains("runs 'example-helper'"), "{t}");
    ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    let s = read(&f);
    assert!(
        s.contains("/opt/example-helper") && !s.contains("--contract"),
        "{s}"
    );
}

#[test]
fn a_start_without_the_agents_program_is_foreseen() {
    let e = setup();
    for args in [&["run", "--dry-run", "a"][..], &["run", "a"]] {
        let o = e
            .seat("proj-a", args)
            .env("SEATWISE_CLAUDE", "/no/such/claude")
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(o.status.code(), Some(1), "{t}");
        assert!(t.contains("SEATWISE_CLAUDE names /no/such/claude"), "{t}");
    }
}

#[test]
fn a_removal_that_leaves_hooks_behind_isnt_a_success() {
    let e = setup();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    let f = e.home.join(".seat-a/settings.json");
    let good = read(&f);
    fs::write(&f, good.replacen('{', "{ oops", 1)).unwrap();
    let (code, t) = run_text(&e, "", &["remove", "a", "--yes"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("clean-up isn't finished"), "{t}");
    // The way it names works.
    fs::write(&f, good).unwrap();
    assert!(t.contains("seat add a --config-dir ~/.seat-a"), "{t}");
    let dir = p(&e.home.join(".seat-a"));
    ok(&e
        .seat("", &["add", "a", "--config-dir", &dir])
        .output()
        .unwrap());
    ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    assert!(!read(&f).contains("hook tool"));
}

#[cfg(unix)]
#[test]
fn a_purge_whose_sign_out_failed_says_so_and_fails() {
    let e = setup_with("");
    let claude = e.home.join("claude.sh");
    executable(&claude, "#!/bin/sh\nexit 1\n");
    let o = e
        .seat("", &["remove", "b", "--purge", "--yes"])
        .env("SEATWISE_CLAUDE", &claude)
        .output()
        .unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(
        t.contains("if that fails, the folder goes all the same")
            && t.contains("signing out didn't work"),
        "{t}"
    );
    assert!(!e.home.join(".seat-b").exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn doctor_says_fixed_only_of_what_is() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    fs::remove_file(e.home.join(".seat-a/plugins/installed_plugins.json")).unwrap();
    let claude = e.home.join("claude.sh");
    executable(&claude, "#!/bin/sh\necho no network >&2\nexit 1\n");
    let fix = || {
        let o = e
            .seat("", &["doctor", "--fix"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        (o.status.code(), text(&o))
    };
    let (code, t) = fix();
    assert_eq!(code, Some(1), "{t}");
    assert!(
        t.contains("not fixed: seat 'a': seatwise skills") && t.contains("no network"),
        "{t}"
    );
    let said_fixed = |t: &str| t.lines().any(|l| l.starts_with("fixed: seat 'a': skills"));
    assert!(!said_fixed(&t), "{t}");
    // One that ends well and does nothing.
    executable(&claude, "#!/bin/sh\nexit 0\n");
    for _ in 0..2 {
        let (code, t) = fix();
        assert_eq!(code, Some(1), "{t}");
        assert!(t.contains("not fixed: seat 'a': seatwise skills"), "{t}");
        assert!(!said_fixed(&t), "{t}");
    }
    // One that does it and then says it failed.
    executable(&claude, agent(&e, true, false));
    let (_, t) = fix();
    assert!(said_fixed(&t) && !t.contains("not fixed: seat 'a'"), "{t}");
    let (_, t) = fix();
    assert!(
        !t.contains("seat 'a': seatwise skills") && !said_fixed(&t),
        "{t}"
    );
}

/// A stand-in for Claude Code that changes its lists or not, and ends well or not.
#[cfg(unix)]
fn agent(e: &Env, does_it: bool, ends_well: bool) -> String {
    let run = if does_it {
        format!("'{}' \"$@\"\n", p(&e.fake_claude))
    } else {
        String::new()
    };
    format!("#!/bin/sh\n{run}exit {}\n", u8::from(!ends_well))
}

#[test]
fn one_repair_that_fails_doesnt_stop_the_others() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    fs::write(e.home.join(".seat-a/settings.json"), "{ oops").unwrap();
    let (code, t) = run_text(&e, "", &["doctor", "--fix"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("not fixed: seat 'a'"), "{t}");
    assert!(t.contains("fixed: seat 'b': hooks installed"), "{t}");
    assert!(read(&e.home.join(".seat-b/settings.json")).contains("hook tool b"));
}

#[test]
fn doctor_promises_no_repair_for_a_server_it_leaves_alone() {
    let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
    let f = e.home.join(".seat-a/.claude.json");
    let mut state: serde_json::Value = serde_json::from_str(&read(&f)).unwrap();
    state["mcpServers"] = serde_json::json!({"seatwise": {"command": "mine"}});
    fs::write(&f, state.to_string()).unwrap();
    // A server that can be repaired doesn't take it along.
    let c = read(&e.config);
    fs::write(
        &e.config,
        format!("{c}\n{}", DOCS.replace("\"b\"", "\"a\"")),
    )
    .unwrap();
    for args in [&["doctor"][..], &["doctor", "--fix"]] {
        let (_, t) = run_text(&e, "", args);
        let own = t.lines().find(|l| l.contains("own MCP server")).expect(&t);
        assert!(!own.contains("[--fix]") && !own.contains("fixed:"), "{t}");
    }
    let now = servers(&e, "a");
    assert_eq!(now["seatwise"], serde_json::json!({"command": "mine"}));
    assert!(now["docs"]["command"].is_string(), "{now}");
}

#[test]
fn a_retired_plugin_that_is_only_registered_is_found_and_removed() {
    let e = setup();
    let record = e.home.join(".seat-a/plugins/installed_plugins.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let old = r#"{"plugins":{"b070nd@seatwise":[{"scope":"user"}]}}"#;
    fs::write(&record, old).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(t.contains("old plugin to remove: b070nd@seatwise"), "{t}");
    let (_, t) = run_text(&e, "", &["doctor", "--fix"]);
    assert!(t.contains("removed the old plugin b070nd"), "{t}");
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(!t.contains("b070nd"), "{t}");

    // With the seat, too, and nothing else there that names seatwise.
    for args in [&["remove", "a", "--yes"][..], &["uninstall", "--yes"]] {
        let e = setup();
        let record = e.home.join(".seat-a/plugins/installed_plugins.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, old).unwrap();
        ok(&e.seat("", args).output().unwrap());
        assert!(!read(&record).contains("b070nd"), "{args:?}");
    }
}

#[test]
fn a_plugin_record_of_an_unknown_form_says_nothing_about_plugins() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let record = e.home.join(".seat-a/plugins/installed_plugins.json");
    // The id is in there, but not where it says that the plugin is installed.
    fs::write(&record, r#"{"removed":["seatwise@seatwise"]}"#).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(
        t.contains("unknown:") && t.contains("installed_plugins.json"),
        "{t}"
    );
    fs::write(&record, r#"{"plugins":{},"removed":["seatwise@seatwise"]}"#).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(t.contains("plugin not registered"), "{t}");
}

#[test]
fn the_upgrade_report_reads_the_config_without_any_old_record() {
    let e = setup_with("track = [\".credentials.json\"]\n");
    let c = read(&e.config).replacen(
        "link = \"copy\"",
        "link = \"copy\"\n        desktop = { user_data_dir = \"apps/b\" }",
        1,
    );
    fs::write(&e.config, c).unwrap();
    let (_, t) = run_text(&e, "", &["doctor", "--upgrade"]);
    assert!(t.contains("No records of seatwise 0.21.1 or before"), "{t}");
    assert!(t.contains("out of `track`"), "{t}");
    assert!(
        t.contains("its desktop.user_data_dir is given as a relative path")
            && t.contains("~/apps/b"),
        "{t}"
    );
    assert!(
        !t.contains("its config_dir") && t.contains("closed folder"),
        "{t}"
    );
    // Nor is it said that there was an earlier version.
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(
        t.contains("the config has 2 settings that work differently"),
        "{t}"
    );
    assert!(!t.contains("was updated"), "{t}");
}

#[test]
fn a_manifest_someone_edited_stays_even_if_only_its_version_changed() {
    let e = setup();
    let install = || ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    install();
    let file = e
        .home
        .join(".seat-a/seatwise-plugins/plugins/seatwise/.claude-plugin/plugin.json");
    let shipped = read(&file);
    // On record as written, so the difference is someone's.
    let mine = shipped.replace(env!("CARGO_PKG_VERSION"), "0.21.1");
    fs::write(&file, &mine).unwrap();
    install();
    assert_eq!(read(&file), mine);
    // Without a record, only the number of a release that kept none is seatwise's.
    for version in ["0.23.0-local", "99.0.0", "0.21.999", "0.22.0"] {
        fs::remove_file(e.home.join("data/skills.json")).unwrap();
        let mine = shipped.replace(env!("CARGO_PKG_VERSION"), version);
        fs::write(&file, &mine).unwrap();
        install();
        assert_eq!(read(&file), mine);
    }
}

#[test]
fn owner_says_which_seat_auto_starts_where_no_seat_owns_the_folder() {
    let e = setup_with("default_seat = \"b\"\n");
    let t = ok(&e.seat("elsewhere", &["owner"]).output().unwrap());
    assert!(t.contains("unassigned; `seat run auto` starts 'b'"), "{t}");
    let t = ok(&e.seat("closed", &["owner"]).output().unwrap());
    assert!(t.contains("`seat run auto` starts nothing here"), "{t}");
    // Chosen, and then refused by its own guard.
    reconfigure(
        &e,
        "org_uuid = \"org-b\"",
        "org_uuid = \"org-b\"\n        enforcement = \"strict\"",
    );
    let t = ok(&e.seat("elsewhere", &["owner"]).output().unwrap());
    assert!(t.contains("picks 'b'") && t.contains("refuses"), "{t}");
    let (code, t) = run_text(&e, "elsewhere", &["run", "--dry-run", "auto"]);
    assert_eq!(code, Some(3), "{t}");
}

#[test]
fn a_dry_run_of_a_handoff_is_refused_wherever_the_flag_stands() {
    let e = setup();
    for args in [
        &["run", "--dry-run", "--handoff", "x", "a"][..],
        &["run", "--handoff", "x", "a", "--dry-run"],
    ] {
        let o = e.seat("proj-a", args).output().unwrap();
        ok_not(&o);
        let t = text(&o);
        assert!(t.contains("--dry-run") && t.contains("--handoff"), "{t}");
    }
}

/// A file of the person's in the data folder, whatever it is called, keeps the folder.
#[test]
fn uninstall_knows_its_own_records_by_more_than_their_names() {
    for (name, folder) in [
        (".draft.tmp", false),
        ("logs", false),
        ("history.lock", false),
        ("doctor.json", true),
        ("commit-2026-12", true),
    ] {
        let e = setup_with("");
        let at = e.home.join("data").join(name);
        fs::create_dir_all(e.home.join("data")).unwrap();
        if folder {
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("mine.txt"), "mine").unwrap();
        } else {
            fs::write(&at, "mine").unwrap();
        }
        let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
        assert!(at.exists(), "{name}: {t}");
        assert!(t.contains(name) && t.contains("isn't known"), "{name}: {t}");
    }
}

#[cfg(unix)]
#[test]
fn uninstall_takes_what_a_killed_run_left() {
    let e = setup_with("");
    let data = e.home.join("data");
    fs::create_dir_all(data.join("commit-71-1798800000000000000")).unwrap();
    fs::write(data.join(".doctor.json.71.0.tmp"), "{").unwrap();
    fs::write(data.join("skills.json.lock"), "").unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(!data.exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn uninstall_takes_the_config_copies_seatwise_made_and_no_other() {
    let e = setup();
    fs::create_dir_all(e.home.join(".claude/projects")).unwrap();
    for _ in 0..3 {
        ok(&e.seat("start", &["init", "--force"]).output().unwrap());
    }
    let copy = |n: &str| e.home.join(format!("config.toml.bak{n}"));
    assert!(copy("").exists() && copy(".2").exists() && copy(".3").exists());
    // One the person made of a config that works, and one they changed.
    fs::copy(&e.config, copy(".2026")).unwrap();
    fs::write(copy(".2"), read(&copy(".2")) + "# my notes\n").unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(!copy("").exists() && !copy(".3").exists(), "{t}");
    assert!(copy(".2").exists() && copy(".2026").exists(), "{t}");
    assert!(
        t.contains("config.toml.bak.2, ~/config.toml.bak.2026, not known"),
        "{t}"
    );
}

#[test]
fn leftovers_stay_when_the_config_cant_take_the_seat() {
    let e = secret_env();
    old_secret(&e, "old");
    ok(&e.seat("", &["remove", "b", "--yes"]).output().unwrap());
    // Seats in a list with a comment in it, which would be lost.
    let c: toml::Table = read(&e.config).parse().unwrap();
    let seats: Vec<String> = c["seat"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let fields = s.as_table().unwrap().iter();
            let fields: Vec<String> = fields.map(|(k, v)| format!("{k} = {v}")).collect();
            format!(" {{ {} }},\n", fields.join(", "))
        })
        .collect();
    let inline = format!("seat = [\n # keep\n{}]\n", seats.concat());
    fs::write(&e.config, &inline).unwrap();
    ok(&e.seat("", &["list"]).output().unwrap());
    let args = [
        "add",
        "b",
        "--config-dir",
        "~/.new-b",
        "--leftovers",
        "drop",
    ];
    let (code, t) = run_text(&e, "", &args);
    assert_eq!(code, Some(1), "{t}");
    assert!(
        t.contains("comments in it") && !t.contains("deleted"),
        "{t}"
    );
    assert!(read(&e.home.join("data/vault/secrets.json")).contains("old"));
    assert_eq!(read(&e.config), inline);
}

#[test]
fn a_marketplace_of_the_persons_own_keeps_its_name() {
    let mine = r#"{"extraKnownMarketplaces":{"seatwise":{"source":{"source":"github","repo":"me/mine"}}},"enabledPlugins":{"seatwise@seatwise":true}}"#;
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    fs::write(&settings, mine).unwrap();
    let plugins = e.home.join(".seat-a/plugins/installed_plugins.json");
    fs::create_dir_all(plugins.parent().unwrap()).unwrap();
    let theirs = r#"{"plugins":{"seatwise@seatwise":[{"scope":"user"}]}}"#;
    fs::write(&plugins, theirs).unwrap();
    // Nothing of seatwise's is there, so there is nothing to say.
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(!t.contains("seat 'a': seatwise skills"), "{t}");
    for more in [&[][..], &["--replace-edited"]] {
        let args = [&["skills", "install", "a"], more].concat();
        let (code, t) = run_text(&e, "", &args);
        assert_eq!(code, Some(1), "{t}");
        assert!(t.contains("me/mine") && t.contains("another name"), "{t}");
    }
    assert_eq!(read(&settings), mine);

    // The name was taken later: named, and left alone.
    ok(&e.seat("", &["skills", "install", "b"]).output().unwrap());
    let settings = e.home.join(".seat-b/settings.json");
    fs::write(&settings, mine).unwrap();
    for args in [&["doctor"][..], &["doctor", "--fix"]] {
        let (_, t) = run_text(&e, "", args);
        let said = t.lines().find(|l| l.contains("seat 'b': seatwise skills"));
        let said = said.unwrap_or_else(|| panic!("{t}"));
        assert!(said.contains("me/mine") && !said.contains("[--fix]"), "{t}");
    }
    let (_, t) = run_text(&e, "", &["remove", "a", "--yes"]);
    assert!(t.contains("kept") && t.contains("me/mine"), "{t}");
    assert_eq!(read(&plugins), theirs);
    for seat in ["a", "b"] {
        let now = read(&e.home.join(format!(".seat-{seat}/settings.json")));
        assert!(
            now.contains("me/mine") && now.contains("seatwise@seatwise"),
            "{now}"
        );
    }
}

#[test]
fn a_plugin_turned_off_stays_off_until_the_skills_are_asked_for() {
    let e = setup();
    let settings = e.home.join(".seat-a/settings.json");
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let on = || -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(&read(&settings)).unwrap();
        v["enabledPlugins"]["seatwise@seatwise"].clone()
    };
    assert_eq!(on(), true);
    let mut v: serde_json::Value = serde_json::from_str(&read(&settings)).unwrap();
    v["enabledPlugins"]["seatwise@seatwise"] = false.into();
    fs::write(&settings, v.to_string()).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(!t.contains("seat 'a': seatwise skills"), "{t}");
    // Out of date besides: the files are renewed, the switch stays.
    let skill = e
        .home
        .join(".seat-a/seatwise-plugins/plugins/seatwise/skills/status/SKILL.md");
    fs::remove_file(&skill).unwrap();
    let (_, t) = run_text(&e, "", &["doctor", "--fix"]);
    assert!(
        t.contains("fixed: seat 'a': skills") && t.contains("turned off"),
        "{t}"
    );
    assert!(skill.exists());
    assert_eq!(on(), false);
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    assert_eq!(on(), true);
}

/// What the agent's own files say counts, not how its command ended.
#[cfg(unix)]
#[test]
fn removing_a_seat_looks_whether_its_plugin_and_tools_are_gone() {
    for (does_it, ends_well) in [(false, false), (false, true), (true, false), (true, true)] {
        let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
        ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
        ok(&e.seat("", &["team", "sync"]).output().unwrap());
        assert!(servers(&e, "a")["seatwise"].is_object());
        let claude = e.home.join("claude.sh");
        executable(&claude, agent(&e, does_it, ends_well));
        let o = e
            .seat("", &["remove", "a", "--yes"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        let (code, t) = (o.status.code(), text(&o));
        let plugins = read(&e.home.join(".seat-a/plugins/installed_plugins.json"));
        let left = [
            plugins.contains("seatwise@seatwise"),
            servers(&e, "a")["seatwise"].is_object(),
        ];
        let why = format!("does it {does_it}, ends well {ends_well}: {t}");
        assert_eq!(left, [!does_it; 2], "{why}");
        assert_eq!(code, Some(i32::from(!does_it)), "{why}");
        assert_eq!(t.contains("unwired 'seatwise'"), does_it, "{why}");
        if does_it {
            continue;
        }
        assert!(t.contains("the skillset of seat 'a' stays"), "{why}");
        assert!(t.contains("still wired"), "{why}");
        // The way the message names finishes it.
        ok(&e
            .seat("", &["add", "a", "--config-dir", "~/.seat-a"])
            .output()
            .unwrap());
        ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
        let plugins = read(&e.home.join(".seat-a/plugins/installed_plugins.json"));
        assert!(!plugins.contains("seatwise@seatwise"), "{plugins}");
        assert!(servers(&e, "a")["seatwise"].is_null());
    }
}

#[cfg(unix)]
#[test]
fn a_server_is_wired_when_it_is_there() {
    for (does_it, ends_well) in [(false, true), (true, false)] {
        let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
        let claude = e.home.join("claude.sh");
        executable(&claude, agent(&e, does_it, ends_well));
        let o = e
            .seat("", &["team", "sync"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(t.contains("wired 'seatwise' into seat 'a'"), does_it, "{t}");
        assert_eq!(t.contains("isn't in the seat"), !does_it, "{t}");
        // Nothing is on record that isn't there: the next one starts anew.
        ok(&e.seat("", &["team", "sync"]).output().unwrap());
        assert!(servers(&e, "a")["seatwise"].is_object());
    }
}

#[test]
fn a_desktop_login_record_that_stays_fails_the_removal() {
    let e = setup();
    let record = e.home.join("data/desktop-login/a.json");
    fs::create_dir_all(&record).unwrap();
    let (code, t) = run_text(&e, "", &["remove", "a", "--yes"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(
        t.contains("desktop login stays") && t.contains("a.json"),
        "{t}"
    );
}

#[test]
fn a_seat_called_all_can_be_taken_back_the_way_it_says() {
    let e = setup();
    let c = read(&e.config).replace("aliases = [\"alpha\"]", "");
    let c = c.replace("name = \"a\"", "name = \"all\"");
    fs::write(&e.config, c.replace("owner = \"a\"", "owner = \"all\"")).unwrap();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    let settings = e.home.join(".seat-a/settings.json");
    let hooked = read(&settings);
    fs::write(&settings, "{ oops").unwrap();
    let (code, t) = run_text(&e, "", &["remove", "all", "--yes"]);
    assert_eq!(code, Some(1), "{t}");
    // `seat add` refuses the name.
    assert!(!t.contains("seat add all") && t.contains("[[seat]]"), "{t}");
    fs::write(&settings, hooked).unwrap();
    let c = read(&e.config) + "\n[[seat]]\nname = \"all\"\nconfig_dir = '~/.seat-a'\n";
    fs::write(&e.config, c).unwrap();
    ok(&e.seat("", &["remove", "all", "--yes"]).output().unwrap());
    assert!(!read(&settings).contains("hook tool"));
}

#[test]
fn a_hook_with_a_word_too_many_isnt_in_place() {
    let e = setup();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    let file = e.home.join(".seat-a/settings.json");
    let written = read(&file);
    let more = written.replace(
        "hook tool a --contract 1",
        "hook tool a --contract 1 --more",
    );
    assert_ne!(written, more);
    fs::write(&file, more).unwrap();
    let (_, t) = run_text(&e, "", &["guard", "a"]);
    assert!(!t.contains("hooks in place"), "{t}");
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    assert_eq!(read(&file), written);
}

#[test]
fn a_program_with_a_version_in_its_name_knows_its_hooks() {
    let e = setup();
    let exe = e
        .home
        .join(format!("seat-0.23.1{}", std::env::consts::EXE_SUFFIX));
    copy_seat(&exe);
    let run = |args: &[&str]| text(&e.seat_at(&exe, "", args).output().unwrap());
    run(&["install-hooks"]);
    let file = e.home.join(".seat-a/settings.json");
    let written = read(&file);
    let t = run(&["guard", "a"]);
    assert!(t.contains("hooks in place"), "{t}");
    run(&["install-hooks"]);
    assert_eq!(read(&file), written);
}

#[cfg(unix)]
#[test]
fn doctor_says_in_json_whether_its_repairs_helped() {
    let e = setup();
    let account = r#"{"oauthAccount":{"organizationUuid":"org-b","organizationName":"Org"}}"#;
    fs::write(e.home.join(".seat-b/.claude.json"), account).unwrap();
    for seat in ["a", "b"] {
        ok(&e.seat("", &["skills", "install", seat]).output().unwrap());
    }
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    fs::remove_file(e.home.join(".seat-a/plugins/installed_plugins.json")).unwrap();
    let claude = e.home.join("claude.sh");
    executable(&claude, agent(&e, false, true));
    let doctor = |args: &[&str], program: &Path| {
        let o = e
            .seat("", args)
            .env("SEATWISE_CLAUDE", program)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        (o.status.code(), v["ok"].clone(), v["repaired"].clone())
    };
    let (yes, no) = (
        serde_json::Value::from(true),
        serde_json::Value::from(false),
    );
    let asked = doctor(&["doctor", "--json"], &claude);
    assert_eq!(asked, (Some(0), yes.clone(), serde_json::Value::Null));
    let fix = ["doctor", "--fix", "--json"];
    assert_eq!(doctor(&fix, &claude), (Some(1), yes.clone(), no));
    assert_eq!(doctor(&fix, &e.fake_claude), (Some(0), yes.clone(), yes));
}

#[test]
fn a_record_that_cant_be_read_isnt_taken_for_an_update() {
    let e = setup_with("");
    fs::create_dir_all(e.home.join("data")).unwrap();
    fs::write(e.home.join("data/sandbox"), "x").unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(
        !t.contains("was updated") && t.contains("isn't known"),
        "{t}"
    );
    let (_, t) = run_text(&e, "", &["doctor", "--upgrade"]);
    assert!(
        !t.contains("No records") && t.contains("isn't known"),
        "{t}"
    );
}

#[test]
fn a_plugin_record_of_another_form_is_unknown() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let list = e.home.join(".seat-a/plugins/installed_plugins.json");
    for odd in [
        "false",
        "\"\"",
        "3",
        "[false]",
        "[null]",
        "{}",
        "[{}]",
        "[{\"unrelated\":true}]",
    ] {
        let text = format!(r#"{{"plugins":{{"seatwise@seatwise":{odd}}}}}"#);
        fs::write(&list, &text).unwrap();
        let (_, t) = run_text(&e, "", &["doctor"]);
        assert!(
            t.contains("seat 'a': seatwise skills unknown"),
            "{odd}: {t}"
        );
    }
    // Somebody else's entry is theirs to read.
    let text = r#"{"plugins":{"other@x":false,"seatwise@seatwise":[{"scope":"user"}]}}"#;
    fs::write(&list, text).unwrap();
    let (_, t) = run_text(&e, "", &["doctor"]);
    assert!(!t.contains("seat 'a': seatwise skills"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_program_that_cant_be_run_isnt_one() {
    let e = setup();
    let file = e.home.join("proj-a/agent-file");
    fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
    // By its path, and by a name that only the current folder has.
    for program in [p(&file), "agent-file".into()] {
        let o = e
            .seat("proj-a", &["run", "--dry-run", "a"])
            .env("SEATWISE_CLAUDE", &program)
            .output()
            .unwrap();
        ok_not(&o);
        assert!(text(&o).contains("SEATWISE_CLAUDE names"), "{}", text(&o));
    }
}

#[cfg(unix)]
#[test]
fn whether_a_program_may_be_run_doesnt_hang_on_the_path() {
    use std::os::unix::fs::PermissionsExt;
    let e = setup();
    let file = e.home.join("agent-file");
    fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
    for (mode, runs) in [(0o611, false), (0o744, true)] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let o = e
            .seat("proj-a", &["run", "--dry-run", "a"])
            .env("SEATWISE_CLAUDE", &file)
            .env("PATH", e.home.join("elsewhere"))
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(!t.contains("isn't a program"), runs, "{mode:o}: {t}");
    }
}

#[test]
fn an_empty_account_isnt_pinned() {
    let e = setup();
    let account = r#"{"oauthAccount":{"emailAddress":"","organizationUuid":" "}}"#;
    fs::write(e.home.join(".seat-a/.claude.json"), account).unwrap();
    let before = read(&e.config);
    let (code, t) = run_text(&e, "", &["pin", "a"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("nothing pinned"), "{t}");
    assert_eq!(read(&e.config), before);
}

#[cfg(unix)]
#[test]
fn a_failed_sign_in_is_1_whatever_the_agent_says() {
    let e = setup();
    let claude = e.home.join("claude.sh");
    executable(&claude, "#!/bin/sh\nexit 4\n");
    let o = e
        .seat("", &["login", "a"])
        .env("SEATWISE_CLAUDE", &claude)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
}

#[cfg(unix)]
#[test]
fn stable_arguments_after_the_seat_reach_the_agent() {
    let e = setup();
    let claude = e.home.join("claude.sh");
    executable(&claude, "#!/bin/sh\necho \"GOT:$*\"\n");
    for (args, got) in [
        (&["run", "a", "--dry-run"][..], None),
        (&["run", "a", "--", "--dry-run"], None),
        (&["run", "a", "sub", "--dry-run"], Some("GOT:sub --dry-run")),
        (&["run", "a", "--", "--version"], Some("GOT:--version")),
    ] {
        let o = e
            .seat("proj-a", args)
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        let t = ok(&o);
        assert_eq!(
            t.lines().find(|l| l.starts_with("GOT")),
            got,
            "{args:?}: {t}"
        );
    }
}

/// 0.21.1's record of a sandbox doesn't say which seat it is, so what it wrote stays. That is said, also when the level
/// was turned off before.
#[test]
fn leaving_names_the_sandbox_settings_an_earlier_version_left() {
    for args in [&["remove", "a", "--yes"][..], &["uninstall", "--yes"]] {
        let e = from_0_21_1();
        let t = ok(&e.seat("", args).output().unwrap());
        assert!(
            t.contains(".seat-a/settings.json still has sandbox settings"),
            "{args:?}: {t}"
        );
        assert!(read(&e.home.join(".seat-a/settings.json")).contains("sandbox"));

        // Without such a record they are the person's, and nothing to say.
        let e = from_0_21_1();
        fs::remove_file(e.home.join("data/sandbox/a.json")).unwrap();
        let t = ok(&e.seat("", args).output().unwrap());
        assert!(!t.contains("sandbox settings"), "{args:?}: {t}");
    }
}

/// What lies under a name of seatwise's and doesn't read like its record is a person's.
#[test]
fn uninstall_leaves_a_persons_file_under_a_records_name() {
    for (name, mine) in [
        ("doctor.json", "my notes"),
        ("doctor.json", r#"{"patients": 3}"#),
        ("upgrade.json", "{}"),
        ("skills.json", r#"{"cooking": "good"}"#),
        ("config-copies.json", r#"["a", "b"]"#),
        ("logs/mine.txt", "mine"),
        ("history/trip/photo.txt", "mine"),
        ("snapshots/trip/photo.txt", "mine"),
        ("usage/report.json", r#"{"total": 1}"#),
        ("vault/letter.md", "mine"),
    ] {
        let e = setup_with("");
        let at = e.home.join("data").join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, mine).unwrap();
        let o = e.seat("", &["uninstall", "--yes"]).output().unwrap();
        let t = text(&o);
        assert!(at.exists(), "{name}: {t}");
        assert_eq!(read(&at), mine, "{name}");
        // A record of copies that can't be read stops it before anything is done.
        if name == "config-copies.json" {
            assert!(!o.status.success() && e.config.exists(), "{t}");
            continue;
        }
        let first = name.rsplit_once('/').map_or(name, |(dir, _)| dir);
        assert!(
            t.contains(first) && t.contains("isn't known"),
            "{name}: {t}"
        );
    }
}

/// Nor is what isn't JSON taken by its name alone.
#[test]
fn uninstall_leaves_a_persons_text_where_seatwise_logs() {
    let e = setup_with("");
    let names = [
        "logs/hooks.log",
        "logs/hooks.log.1",
        "logs/operations.log",
        "logs/seat-20261201-101112.000123.log",
        "check/start-71.txt",
        "sentinel/report.txt",
        "prompts/0123456789abcdef.md",
        "term/seat-1798760695000000000.command",
        "vault/.secrets.json.tmp",
        "desktop/update.json",
        "sessions/moved.json",
        "team/quickstart.json",
        ".doctor.json.71.0.tmp",
        ".DS_Store",
        "usage/.DS_Store",
    ];
    for name in names {
        let at = e.home.join("data").join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let mine = match name.ends_with(".json") {
            true => r#"{"mine": "My notes"}"#,
            false => "My notes from testing the project hooks.\nKeep this file.\n",
        };
        fs::write(&at, mine).unwrap();
    }
    let (_, t) = run_text(&e, "", &["uninstall", "--dry-run"]);
    let said = t.lines().find(|l| l.contains("isn't known")).expect(&t);
    for name in names {
        assert!(said.contains(name), "{name}: {t}");
    }
}

/// The names and forms 0.21.1 and before used are seatwise's too.
#[cfg(unix)]
#[test]
fn uninstall_takes_the_records_of_an_earlier_version() {
    let e = from_0_21_1();
    let put = |at: &str, text: &str| {
        let file = e.home.join("data").join(at);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    put("history/gone/001798760695-000-CLAUDE.md", "zero");
    put("usage/a.json", r#"{"at": 1, "usage": null}"#);
    put(
        "check/start-71.txt",
        "seat a · 3 ok · 1 warn\nwarn hooks: old",
    );
    put("check/start-72.txt", "seat     a\nproject  ~/proj-a\n");
    put("check/start-73.txt", "fail identity: another account");
    put("comments/abc.edited", "");
    put(
        "logs/hooks.log.1",
        "2026-12-01 10:11:12 block tool seat=a: no\nmore of it\n",
    );
    put(
        "logs/operations.log",
        "2026-12-01 10:11:12 seat=a\n  title: x\n",
    );
    put(
        "logs/seat-20261201-101112.000123.log",
        "2026-12-01 10:11:12 error: no\n",
    );
    put("locks/0123456789abcdef0123456789abcdef.lock", "");
    // Called after the digest of its content.
    put("prompts/2d711642b726b044.md", "x");
    put(
        "term/seat-1798760695000000000.command",
        "#!/bin/sh\nrm -f 'x'\n",
    );
    put("desktop/update.json", r#"["a"]"#);
    put("sessions/moved.json", r#"[{"id":"1","from":"b","to":"a"}]"#);
    put(".doctor.json.71.0.tmp", "{\"sta");
    put(".DS_Store", "\0\0\0\u{1}Bud1\0");
    put("team/tasks/SW-1.json", "{}");
    put(
        "sentinel/report.txt",
        "[allow-list] seat a: 46 rules\n    → take some out\n",
    );
    put("sentinel/last", "1798760695");
    put("vault/.secrets.json.tmp", "{\"TO");
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(!e.home.join("data").exists(), "{t}");
}

/// The data folder has what tells the config's copies: it goes after them.
#[cfg(unix)]
#[test]
fn a_failed_uninstall_still_knows_the_config_copies() {
    use std::os::unix::fs::PermissionsExt;
    let e = setup_with("");
    // Not the usual folder: a `claude` of somebody else's, started without one, counts as running on that.
    fs::create_dir_all(e.home.join(".claude-x/projects")).unwrap();
    let dir = e.home.join("cfg");
    fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.toml");
    fs::copy(&e.config, &config).unwrap();
    let run = |args: &[&str]| {
        let mut c = e.seat("", args);
        c.env("SEATWISE_CONFIG", &config).output().unwrap()
    };
    ok(&run(&["init", "--force"]));
    let copy = dir.join("config.toml.bak");
    assert!(copy.exists());
    ok(&run(&["uninstall", "--dry-run"]));
    // Nothing can be taken out of the config's folder.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let o = run(&["uninstall", "--yes"]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("records it needs are still there"), "{t}");
    assert!(config.exists() && e.home.join("data").exists(), "{t}");
    let t = ok(&run(&["uninstall", "--yes"]));
    assert!(!copy.exists() && !config.exists(), "{t}");
    assert!(!e.home.join("data").exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn uninstall_doesnt_take_a_config_it_cant_see_for_none() {
    use std::os::unix::fs::PermissionsExt;
    let e = setup_with("");
    let dir = e.home.join("cfg");
    fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.toml");
    fs::copy(&e.config, &config).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let o = e
        .seat("", &["uninstall", "--yes"])
        .env("SEATWISE_CONFIG", &config)
        .output()
        .unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(!t.contains("nothing to uninstall"), "{t}");
    assert!(config.exists());
}

/// A plugin marketplace of the person's in a folder called like seatwise's.
#[test]
fn a_marketplace_folder_isnt_seatwises_for_its_name() {
    let e = setup();
    let folder = e.home.join("plugins/seatwise-plugins");
    let theirs = folder.join(".claude-plugin/marketplace.json");
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(
        &theirs,
        r#"{"name":"seatwise","owner":{"name":"me"},"plugins":[]}"#,
    )
    .unwrap();
    let source = serde_json::json!({"source": {"source": "directory", "path": folder}});
    let settings = e.home.join(".seat-a/settings.json");
    let markets = e.home.join(".seat-b/plugins/known_marketplaces.json");
    fs::create_dir_all(markets.parent().unwrap()).unwrap();
    // In the settings of one seat, and only in Claude Code's own list of the other.
    fs::write(
        &settings,
        serde_json::json!({"extraKnownMarketplaces": {"seatwise": source}}).to_string(),
    )
    .unwrap();
    fs::write(
        &markets,
        serde_json::json!({"seatwise": source}).to_string(),
    )
    .unwrap();
    let before = [read(&settings), read(&markets)];
    for seat in ["a", "b"] {
        for more in [&[][..], &["--replace-edited"]] {
            let (code, t) = run_text(&e, "", &[&["skills", "install", seat], more].concat());
            assert_eq!(code, Some(1), "{t}");
            assert!(t.contains("plugin marketplace of its own"), "{t}");
        }
    }
    assert_eq!([read(&settings), read(&markets)], before);
    let (_, t) = run_text(&e, "", &["remove", "b", "--yes"]);
    assert!(t.contains("kept: the seat has a plugin marketplace"), "{t}");
    assert_eq!(read(&markets), before[1]);
}

/// Settings copied from another seat name that one's folder, which seatwise wrote.
#[test]
fn a_marketplace_copied_from_another_seat_is_seatwises() {
    for recorded in [true, false] {
        let e = setup();
        ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
        fs::copy(
            e.home.join(".seat-a/settings.json"),
            e.home.join(".seat-b/settings.json"),
        )
        .unwrap();
        // By the record when the folder is gone, and by what lies there without one.
        if recorded {
            fs::remove_dir_all(e.home.join(".seat-a/seatwise-plugins")).unwrap();
        } else {
            fs::remove_file(e.home.join("data/skills.json")).unwrap();
        }
        ok(&e.seat("", &["skills", "install", "b"]).output().unwrap());
        let now = read(&e.home.join(".seat-b/settings.json"));
        let now: serde_json::Value = serde_json::from_str(&now).unwrap();
        let at = &now["extraKnownMarketplaces"]["seatwise"]["source"]["path"];
        assert_eq!(
            at,
            &p(&e.home.join(".seat-b").join("seatwise-plugins")),
            "{recorded}"
        );
    }
}

/// What lies in the folder now says whose it is, before the record of what seatwise wrote there and before the place.
#[test]
fn a_persons_marketplace_where_seatwises_was_is_theirs() {
    let mine = r#"{"name":"seatwise","owner":{"name":"me"},"plugins":[{"name":"seatwise","source":"./plugins/seatwise"}]}"#;
    // Another seat's folder, named in settings that were copied from it.
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let settings = [".seat-a", ".seat-b"].map(|s| e.home.join(s).join("settings.json"));
    fs::copy(&settings[0], &settings[1]).unwrap();
    let folder = e.home.join(".seat-a").join("seatwise-plugins");
    let manifest = folder.join(".claude-plugin").join("marketplace.json");
    fs::write(&manifest, mine).unwrap();
    let before = read(&settings[1]);
    let (code, t) = run_text(&e, "", &["skills", "install", "b"]);
    assert_eq!(code, Some(1), "{t}");
    assert!(t.contains("plugin marketplace of its own"), "{t}");
    assert_eq!(read(&settings[1]), before);

    // In the seat's own folder: on record as seatwise's, never seatwise's, or not readable.
    for (recorded, registered) in [(true, true), (false, true), (false, false)] {
        let e = setup();
        let folder = e.home.join(".seat-a").join("seatwise-plugins");
        let manifest = folder.join(".claude-plugin").join("marketplace.json");
        let settings = e.home.join(".seat-a/settings.json");
        if recorded {
            ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
        } else if registered {
            let source = serde_json::json!({"source": {"source": "directory", "path": folder}});
            let s = serde_json::json!({
                "extraKnownMarketplaces": {"seatwise": source},
                "enabledPlugins": {"seatwise@seatwise": true},
            });
            fs::write(&settings, s.to_string()).unwrap();
        }
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        for text in [mine, "{ cut"] {
            fs::write(&manifest, text).unwrap();
            let (files, was) = (tree_of(&folder, &[]), fs::read(&settings).ok());
            for more in [&[][..], &["--replace-edited"]] {
                let (code, t) = run_text(&e, "", &[&["skills", "install", "a"], more].concat());
                assert_eq!(code, Some(1), "{t}");
                assert!(t.contains("marketplace"), "{t}");
            }
            assert!(tree_of(&folder, &[]) == files && fs::read(&settings).ok() == was);
        }
        let plugins = |e: &Env| -> [serde_json::Value; 2] {
            let s = fs::read_to_string(&settings).unwrap_or("{}".into());
            let s: serde_json::Value = serde_json::from_str(&s).unwrap();
            assert!(e.home.exists());
            ["extraKnownMarketplaces", "enabledPlugins"].map(|k| s[k].clone())
        };
        let (files, was) = (tree_of(&folder, &[]), plugins(&e));
        let (code, t) = run_text(&e, "", &["remove", "a", "--yes"]);
        assert_eq!(code, Some(0), "{t}");
        assert!(t.contains("kept: the seat's plugin marketplace"), "{t}");
        assert!(tree_of(&folder, &[]) == files, "{t}");
        assert_eq!(plugins(&e), was, "{t}");
    }
}

/// One edited in place is still seatwise's: left as it is, and replaced when asked.
#[test]
fn an_edited_marketplace_of_seatwises_can_be_replaced() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let manifest = e
        .home
        .join(".seat-a/seatwise-plugins/.claude-plugin/marketplace.json");
    let shipped = read(&manifest);
    let edited = shipped.replace("hybrid desktop", "my own words: hybrid desktop");
    assert_ne!(edited, shipped);
    fs::write(&manifest, &edited).unwrap();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    assert_eq!(read(&manifest), edited);
    let args = ["skills", "install", "a", "--replace-edited"];
    ok(&e.seat("", &args).output().unwrap());
    assert_eq!(read(&manifest), shipped);
}

/// The records are Claude Code's own (2.1.358): one entry per scope, and a project's has its folder.
#[test]
fn a_plugin_installed_for_one_project_isnt_installed_for_the_seat() {
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let list = e.home.join(".seat-a/plugins/installed_plugins.json");
    let installs = || {
        let v: serde_json::Value = serde_json::from_str(&read(&list)).unwrap();
        v["plugins"]["seatwise@seatwise"].clone()
    };
    for scope in ["project", "local"] {
        let one = serde_json::json!({
            "scope": scope, "projectPath": e.home.join("proj-a"), "installPath": "x", "version": "0.23.3",
        });
        let record = serde_json::json!({"version": 2, "plugins": {"seatwise@seatwise": [one]}});
        fs::write(&list, record.to_string()).unwrap();
        let (_, t) = run_text(&e, "", &["doctor"]);
        assert!(t.contains("plugin not registered"), "{t}");
        ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
        let now = installs();
        assert_eq!(now.as_array().unwrap().len(), 2, "{now}");
        assert_eq!(
            (&now[0]["scope"], &now[1]["scope"]),
            (&scope.into(), &"user".into())
        );
    }
    // What the project has doesn't hold up the seat's removal.
    ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    assert!(installs().is_null());
}

/// Only versions there were wrote a manifest without a record of it.
#[test]
fn a_manifest_of_a_version_there_never_was_isnt_seatwises() {
    for (version, ours) in [
        ("0.21.0", true),
        ("0.4.1", true),
        ("0.20.999", false),
        ("0.0.0", false),
        ("0.4.0", false),
        ("0.021.1", false),
    ] {
        let e = setup();
        let plugin = skills_from_0_21_1(&e);
        let text = read(&plugin).replace("0.21.1", version);
        fs::write(&plugin, &text).unwrap();
        run_text(&e, "", &["doctor", "--fix"]);
        assert_eq!(read(&plugin) != text, ours, "{version}: doctor --fix");
        fs::write(&plugin, &text).unwrap();
        let _ = fs::remove_file(e.home.join("data/skills.json"));
        run_text(&e, "", &["skills", "install", "a"]);
        assert_eq!(read(&plugin) != text, ours, "{version}: skills install");
        fs::write(&plugin, &text).unwrap();
        let _ = fs::remove_file(e.home.join("data/skills.json"));
        let (_, t) = run_text(&e, "", &["remove", "a", "--yes"]);
        assert_eq!(!plugin.exists(), ours, "{version}: remove: {t}");
        assert_eq!(!t.contains("plugin.json"), ours, "{version}: {t}");
    }
}

/// The stand-in, with a change to what it stored.
#[cfg(unix)]
fn agent_that_changes(e: &Env, only: &str, from: &str, to: &str) -> PathBuf {
    let program = e.home.join("claude.sh");
    let script = format!(
        "#!/bin/sh\nif [ \"$1 $2\" = 'mcp {only}' ]; then\n  f=\"$CLAUDE_CONFIG_DIR/.claude.json\"\n  \
         [ {only} = remove ] || '{fake}' \"$@\"\n  sed 's|{from}|{to}|' \"$f\" > \"$f.x\" && mv \"$f.x\" \"$f\"\n\
         else\n  '{fake}' \"$@\"\nfi\n",
        fake = p(&e.fake_claude)
    );
    executable(&program, script);
    program
}

#[cfg(unix)]
#[test]
fn a_server_stored_with_another_definition_isnt_called_wired() {
    let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
    let claude = agent_that_changes(&e, "add-json", "\"--seat\"", "\"--chair\"");
    let o = e
        .seat("", &["team", "sync"])
        .env("SEATWISE_CLAUDE", &claude)
        .output()
        .unwrap();
    let t = text(&o);
    assert!(
        servers(&e, "a")["seatwise"].to_string().contains("--chair"),
        "{t}"
    );
    assert!(!t.contains("wired 'seatwise' into"), "{t}");
    assert!(t.contains("not as seatwise defined it"), "{t}");
}

#[cfg(unix)]
#[test]
fn a_server_that_only_changed_isnt_called_gone() {
    // Still seatwise's with a field more, and somebody else's.
    for (to, gone) in [
        (r#""timeout":5,"args":["mcp""#, false),
        (r#""args":["theirs""#, true),
    ] {
        let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
        ok(&e.seat("", &["team", "sync"]).output().unwrap());
        let file = e.home.join(".seat-a/.claude.json");
        let compact: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        fs::write(&file, compact.to_string()).unwrap();
        let claude = agent_that_changes(&e, "remove", r#""args":\["mcp""#, to);
        let c = read(&e.config).replace("seats = [\"a\"]", "seats = []");
        fs::write(&e.config, c).unwrap();
        let o = e
            .seat("", &["team", "sync"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        let t = text(&o);
        let now = servers(&e, "a")["seatwise"].to_string();
        assert!(now.contains("timeout") || now.contains("theirs"), "{now}");
        assert_eq!(t.contains("unwired 'seatwise'"), gone, "{t}");
        assert_eq!(t.contains("still in the seat"), !gone, "{t}");
    }
}

#[test]
fn a_program_with_a_version_in_its_name_knows_its_servers() {
    let e = setup_with("[role.dev]\nseats = [\"a\"]\n");
    let exe = e
        .home
        .join(format!("seat-0.23.1{}", std::env::consts::EXE_SUFFIX));
    copy_seat(&exe);
    let sync = || ok(&e.seat_at(&exe, "", &["team", "sync"]).output().unwrap());
    sync();
    assert!(servers(&e, "a")["seatwise"].is_object());
    // Without its record it is known by what it is.
    fs::remove_dir_all(e.home.join("data/team/wired")).unwrap();
    let c = read(&e.config).replace("seats = [\"a\"]", "seats = []");
    fs::write(&e.config, c).unwrap();
    let t = sync();
    assert!(servers(&e, "a")["seatwise"].is_null(), "{t}");
}

#[cfg(unix)]
#[test]
fn skills_that_arent_registered_fail_the_command_that_asked_for_them() {
    for (does_it, ends_well, code) in [(false, false, 1), (false, true, 1), (true, false, 0)] {
        let e = setup();
        let claude = e.home.join("claude.sh");
        executable(&claude, agent(&e, does_it, ends_well));
        let o = e
            .seat("", &["skills", "install", "a"])
            .env("SEATWISE_CLAUDE", &claude)
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(o.status.code(), Some(code), "{t}");
        assert!(t.contains("skills installed in"), "{t}");
        assert_eq!(t.contains("registers when the next"), code == 1, "{t}");
    }
}

/// A file that others may run and its owner may not.
#[cfg(unix)]
#[test]
fn a_program_only_others_may_run_isnt_one() {
    use std::os::unix::fs::PermissionsExt;
    let e = setup();
    let file = e.home.join("agent-file");
    fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
    for (mode, runs) in [(0o601, false), (0o700, true)] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let o = e
            .seat("proj-a", &["run", "--dry-run", "a"])
            .env("SEATWISE_CLAUDE", &file)
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(!t.contains("isn't a program"), runs, "{mode:o}: {t}");
    }
}

/// Windows starts a file by its ending.
#[cfg(windows)]
#[test]
fn a_file_windows_cant_start_isnt_a_program() {
    let e = setup();
    let file = e.home.join("agent-file");
    fs::write(&file, "MZ").unwrap();
    let o = e
        .seat("proj-a", &["run", "--dry-run", "a"])
        .env("SEATWISE_CLAUDE", &file)
        .output()
        .unwrap();
    assert!(text(&o).contains("isn't a program"), "{}", text(&o));
}

#[test]
fn init_leaves_a_config_alone_where_it_finds_no_folders() {
    let e = setup();
    let before = read(&e.config);
    let (code, t) = run_text(&e, "", &["init"]);
    assert_eq!(code, Some(0), "{t}");
    assert!(t.contains("already exists"), "{t}");
    // Nothing to replace it with.
    let (code, t) = run_text(&e, "", &["init", "--force"]);
    assert_eq!(code, Some(1), "{t}");
    assert_eq!(read(&e.config), before);
}

#[cfg(unix)]
#[test]
fn a_backup_of_the_config_goes_through_no_link() {
    let e = setup();
    fs::create_dir_all(e.home.join(".claude/projects")).unwrap();
    let before = read(&e.config);
    let elsewhere = e.home.join("elsewhere.toml");
    std::os::unix::fs::symlink(&elsewhere, e.home.join("config.toml.bak")).unwrap();
    ok(&e.seat("", &["init", "--force"]).output().unwrap());
    assert!(!elsewhere.exists());
    let copy = e.home.join("config.toml.bak.2");
    assert_eq!(read(&copy), before);
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(&copy).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn the_way_back_for_a_seat_called_all_is_valid_toml() {
    let e = setup();
    let folder = e.home.join("it's a");
    fs::rename(e.home.join(".seat-a"), &folder).unwrap();
    let c = read(&e.config).replace("aliases = [\"alpha\"]", "");
    let c = c.replace("name = \"a\"", "name = \"all\"");
    let c = c.replace("owner = \"a\"", "owner = \"all\"");
    let mut doc: toml::Table = c.parse().unwrap();
    for s in doc["seat"].as_array_mut().unwrap() {
        if s["name"].as_str() == Some("all") {
            s["config_dir"] = p(&folder).into();
        }
    }
    fs::write(&e.config, doc.to_string()).unwrap();
    ok(&e.seat("", &["install-hooks"]).output().unwrap());
    fs::write(folder.join("settings.json"), "{ oops").unwrap();
    let (code, t) = run_text(&e, "", &["remove", "all", "--yes"]);
    assert_eq!(code, Some(1), "{t}");
    let (_, rest) = t
        .split_once("config_dir = ")
        .unwrap_or_else(|| panic!("{t}"));
    let (value, _) = rest.split_once(", written into").unwrap();
    let line: toml::Table = format!("config_dir = {value}").parse().unwrap();
    assert!(
        line["config_dir"].as_str().unwrap().ends_with("it's a"),
        "{t}"
    );
}

/// What `v1.0.0-rc.1` is published as, and what "the latest release" then is.
#[cfg(unix)]
#[test]
fn a_release_candidate_is_not_the_latest_release() {
    let e = setup_with("");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bin = e.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    // The release workflow's own step, with a `gh` that only writes down what it is asked.
    let workflow = read(&root.join(".github/workflows/release.yml"));
    let step = workflow.split("- name: GitHub release").nth(1).unwrap();
    let step: String = step
        .lines()
        .skip_while(|l| l.trim() != "run: |")
        .skip(1)
        .map(|l| format!("{}\n", l.trim()))
        .collect();
    let asked = e.home.join("gh.log");
    executable(
        &bin.join("gh"),
        format!("#!/bin/sh\necho \"$@\" > '{}'\n", asked.display()),
    );
    for (tag, early) in [
        ("v1.0.0", false),
        ("v1.0.0+build-7", false),
        ("v1.0.0-rc.1", true),
        ("v1.0.0-rc.1+build-7", true),
    ] {
        let out = Command::new("bash")
            .args(["-e", "-o", "pipefail", "-c", &step])
            .env("PATH", &path)
            .env("GITHUB_REF_NAME", tag)
            .env("GITHUB_REPOSITORY", "example/seatwise")
            .current_dir(&e.home)
            .output()
            .unwrap();
        ok(&out);
        let t = read(&asked);
        assert!(t.contains(&format!("release create {tag} ")), "{t}");
        assert_eq!(t.contains("--prerelease"), early, "{tag}: {t}");
        assert_eq!(t.contains("--latest=false"), early, "{tag}: {t}");
    }

    // The installer's latest release.
    let repo = e.home.join("checkout");
    fs::create_dir_all(repo.join("scripts")).unwrap();
    executable(
        &repo.join("scripts/install.sh"),
        read(&root.join("scripts/install.sh")),
    );
    fs::write(repo.join("Cargo.toml"), "version = \"9.9.9\"\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    for tag in ["v0.9.0", "v1.0.0-rc.1"] {
        git(&repo, &["tag", tag]);
    }
    executable(&bin.join("cargo"), "#!/bin/sh\nexit 0\n");
    executable(&bin.join("seat"), "#!/bin/sh\necho 'seat 0.9.0'\n");
    let install = |want: &str| {
        let out = Command::new("bash")
            .arg(repo.join("scripts/install.sh"))
            .arg(want)
            .env("PATH", &path)
            .env("REMOTE", p(&repo))
            .output()
            .unwrap();
        text(&out)
    };
    let t = install("latest");
    assert!(t.contains("the latest release, v0.9.0"), "{t}");
    // What the workflow publishes as the latest is the latest here.
    for tag in ["v0.9.1+build-7", "v1.0.0-rc.2+build-7"] {
        git(&repo, &["tag", tag]);
    }
    let t = install("latest");
    assert!(t.contains("the latest release, v0.9.1+build-7"), "{t}");
    // By name it can be had.
    let t = install("1.0.0-rc.1");
    assert!(t.contains("release v1.0.0-rc.1"), "{t}");
}

#[test]
fn the_guard_says_that_it_is_not_a_sandbox() {
    let e = setup_with("");
    for args in [
        &["guard"][..],
        &["guard", "strict"],
        &["guard", "a", "warn"],
    ] {
        let t = ok(&e.seat("", args).output().unwrap());
        assert!(t.contains("not a sandbox"), "{args:?}: {t}");
    }
    for args in [&["guard", "off"][..], &["guard", "a", "default"]] {
        let t = ok(&e.seat("", args).output().unwrap());
        let guarded = args[1] == "off"; // `a` still has its own level then
        assert_eq!(t.contains("not a sandbox"), guarded, "{args:?}: {t}");
    }
}

/// What is called like the shim and doesn't read as seatwise writes it is somebody's own.
#[test]
fn a_claude_of_yours_in_the_shims_folder_stays() {
    let name = if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    };
    let e = setup_with("");
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    let shim = e.home.join("data/bin").join(name);
    let shipped = read(&shim);
    for mine in [
        "#!/bin/sh\necho mine\n".to_string(),
        "#!/bin/sh\n# instead of the seatwise shim\nexec my-claude \"$@\"\n".into(),
        format!("{shipped}echo mine\n"),
        shipped.replace("run auto", "run work"),
        shipped.replace(env!("CARGO_BIN_EXE_seat"), "/opt/my-wrapper"),
        shipped.replacen("run auto", "x", 1).replace(
            " x",
            if cfg!(windows) {
                " \"C:\\seat.exe\" run auto"
            } else {
                " '/opt/seat' run auto"
            },
        ),
    ] {
        assert_ne!(mine, shipped);
        fs::write(&shim, &mine).unwrap();
        for args in [["shim", "install"], ["shim", "uninstall"]] {
            let (code, t) = run_text(&e, "", &args);
            assert!(code == Some(1) && t.contains(name), "{args:?}: {t}");
            assert_eq!(read(&shim), mine, "{args:?}");
        }
        let (_, t) = run_text(&e, "", &["doctor", "--fix"]);
        assert_eq!(read(&shim), mine, "{t}");
        assert!(
            t.contains("isn't known to be seatwise's shim") && !t.contains("reinstalled"),
            "{t}"
        );
    }
    let mine = read(&shim);
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert_eq!(read(&shim), mine, "{t}");
    assert!(t.contains(&format!("bin/{name}")), "{t}");
    assert!(!t.contains("shim goes"), "{t}");
}

/// One that an older `seat` at another place wrote is still seatwise's.
#[test]
fn a_shim_for_another_seat_binary_is_seatwises() {
    let e = setup_with("");
    ok(&e.seat("", &["shim", "install"]).output().unwrap());
    let shim = fs::read_dir(e.home.join("data/bin")).unwrap();
    let shim = shim.map(|f| f.unwrap().path()).next().unwrap();
    let shipped = read(&shim);
    let old = shipped.replace(env!("CARGO_BIN_EXE_seat"), "/old/place/seat");
    assert_ne!(old, shipped);
    fs::write(&shim, &old).unwrap();
    let (_, t) = run_text(&e, "", &["doctor", "--fix"]);
    assert!(t.contains("reinstalled"), "{t}");
    assert_eq!(read(&shim), shipped);
    fs::write(&shim, &old).unwrap();
    let t = ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(t.contains("shim goes") && !shim.exists(), "{t}");
}

#[cfg(unix)]
#[test]
fn a_link_in_the_shims_place_is_left_with_what_it_leads_to() {
    let e = setup_with("");
    let (real, link) = (e.home.join("my-claude"), e.home.join("data/bin/claude"));
    fs::write(&real, "mine").unwrap();
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    for args in [&["shim", "install"][..], &["shim", "uninstall"]] {
        assert_eq!(run_text(&e, "", args).0, Some(1));
    }
    ok(&e.seat("", &["uninstall", "--yes"]).output().unwrap());
    assert!(link.symlink_metadata().is_ok() && read(&real) == "mine");
}

/// A job under the sentinel's name is seatwise's when it runs `seat` and reads as seatwise writes it.
#[cfg(unix)]
#[test]
fn a_background_job_of_yours_under_the_sentinels_name_stays() {
    let e = setup_with("");
    let (path, last) = scheduler(&e);
    let log = e.home.join("calls");
    let run = |args: &[&str]| {
        let o = e.seat("", args).env("PATH", &path).output().unwrap();
        (o.status.code(), text(&o))
    };
    assert_eq!(run(&["sentinel", "install"]).0, Some(0));
    let (file, line) = if cfg!(target_os = "macos") {
        (last, "  <key>StartInterval</key>")
    } else {
        (
            last.with_file_name("seatwise-sentinel.service"),
            "ExecStart=",
        )
    };
    let ours = read(&file);
    let seat = env!("CARGO_BIN_EXE_seat");
    for mine in [
        ours.replace(seat, "/opt/mine/backup"),
        // One of yours that gets `seat` to run.
        ours.replace(
            seat,
            &if cfg!(target_os = "macos") {
                format!("/opt/mine/log</string><string>{seat}")
            } else {
                format!("/opt/mine/log\" \"{seat}")
            },
        ),
        ours.replace(line, &format!("# mine\n{line}")),
        "mine, and nothing else\n".into(),
        "bplist00\u{0}".into(),
    ] {
        assert_ne!(mine, ours);
        fs::write(&file, &mine).unwrap();
        fs::remove_file(&log).unwrap_or_default();
        for args in [
            &["sentinel", "install"][..],
            &["sentinel", "install", "--dry-run"],
            &["sentinel", "uninstall"],
            &["sentinel", "uninstall", "--dry-run"],
        ] {
            let (code, t) = run(args);
            assert!(
                code == Some(1) && t.contains("isn't seatwise's") && t.contains("sentinel"),
                "{args:?}: {t}"
            );
        }
        let (code, t) = run(&["uninstall", "--dry-run"]);
        assert!(
            code == Some(0) && t.contains("isn't seatwise's") && !t.contains("job stops"),
            "{t}"
        );
        assert_eq!(read(&file), mine);
        assert!(!log.exists(), "{}", read(&log));
    }
    let (code, t) = run(&["uninstall", "--yes"]);
    assert_eq!(code, Some(0), "{t}");
    assert!(file.exists() && e.home.join("job").exists() && !log.exists());
}

/// A link in the place of the job's file is somebody's, also one that leads nowhere: it isn't written through, and stays.
#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_sentinels_job_stays() {
    let e = setup_with("");
    let (path, file) = scheduler(&e);
    let mine = e.home.join("my-job");
    let run = |args: &[&str]| {
        let o = e.seat("", args).env("PATH", &path).output().unwrap();
        (o.status.code(), text(&o))
    };
    assert_eq!(run(&["sentinel", "install"]).0, Some(0));
    let ours = read(&file);
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&mine, &file).unwrap();
    // To nowhere, and to a file that reads as seatwise writes it.
    for there in [None, Some(&ours)] {
        if let Some(t) = there {
            fs::write(&mine, t).unwrap();
        }
        for args in [["sentinel", "install"], ["sentinel", "uninstall"]] {
            let (code, t) = run(&args);
            let name = p(Path::new(file.file_name().unwrap()));
            assert!(
                code == Some(1) && t.contains("isn't seatwise's") && t.contains(&name),
                "{args:?}: {t}"
            );
            assert!(file.is_symlink(), "{args:?}");
            assert_eq!(fs::read_to_string(&mine).ok().as_ref(), there, "{args:?}");
        }
    }
    fs::remove_file(&mine).unwrap();
    let (code, t) = run(&["uninstall", "--yes"]);
    assert!(
        code == Some(0) && t.contains("isn't seatwise's") && file.is_symlink(),
        "{t}"
    );
}

/// A skill's file or one of the home repo's that is a link to nowhere: nothing is made where it leads.
#[cfg(unix)]
#[test]
fn a_link_that_leads_nowhere_is_not_written_through() {
    use std::os::unix::fs::symlink;
    let e = setup();
    ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
    let (mine, skill) = (
        e.home.join("my-skill.md"),
        e.home
            .join(".seat-a/seatwise-plugins/plugins/seatwise/skills/status/SKILL.md"),
    );
    fs::remove_file(&skill).unwrap();
    symlink(&mine, &skill).unwrap();
    for args in [&["skills", "install", "a"][..], &["doctor", "--fix"]] {
        let (_, t) = run_text(&e, "", args);
        assert!(!mine.exists() && skill.is_symlink(), "{args:?}: {t}");
        assert!(t.contains("--replace-edited"), "{args:?}: {t}");
    }
    ok(&e
        .seat("", &["skills", "install", "a", "--replace-edited"])
        .output()
        .unwrap());
    assert!(!mine.exists() && !skill.is_symlink() && skill.is_file());
    fs::remove_file(&skill).unwrap();
    symlink(&mine, &skill).unwrap();
    let t = ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
    assert!(
        skill.is_symlink() && t.contains("status/SKILL.md"),
        "named: {t}"
    );

    let (mine, home) = (e.home.join("my-agents.md"), e.home.join("b-home"));
    fs::create_dir_all(&home).unwrap();
    symlink(&mine, home.join("CLAUDE.md")).unwrap();
    let (_, t) = run_text(&e, "", &["home", "init", "b"]);
    assert!(!mine.exists() && home.join("CLAUDE.md").is_symlink(), "{t}");
}

/// With everything at its usual place the job names no config: that alone doesn't make it this one's.
#[cfg(unix)]
#[test]
fn a_job_without_settings_isnt_the_usual_configs_by_that() {
    let e = setup_with("");
    let (path, last) = scheduler(&e);
    let usual = e.home.join(".config/seatwise/config.toml");
    fs::create_dir_all(usual.parent().unwrap()).unwrap();
    fs::copy(&e.config, &usual).unwrap();
    let run = |args: &[&str]| {
        let mut seat = e.seat("", args);
        for k in ["HOME", "CONFIG", "DATA"] {
            seat.env_remove(format!("SEATWISE_{k}"));
        }
        for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            seat.env_remove(k);
        }
        ok(&seat
            .env("HOME", &e.home)
            .env("PATH", &path)
            .output()
            .unwrap())
    };
    run(&["sentinel", "install"]);
    assert!(!read(&last).contains("SEATWISE_CONFIG"));
    let t = run(&["uninstall", "--dry-run"]);
    assert!(t.contains("background job stops"), "{t}");
    fs::write(&last, "somebody's own\n").unwrap();
    let t = run(&["uninstall", "--dry-run"]);
    assert!(
        t.contains("isn't seatwise's") && !t.contains("job stops"),
        "{t}"
    );
}

/// What 0.21.1 and before wrote, whose settings came in another order, is seatwise's.
#[cfg(unix)]
#[test]
fn a_background_job_from_an_older_version_still_goes() {
    let e = setup_with("");
    let (path, last) = scheduler(&e);
    let run = |args: &[&str]| ok(&e.seat("", args).env("PATH", &path).output().unwrap());
    run(&["sentinel", "install"]);
    let file = if cfg!(target_os = "macos") {
        last
    } else {
        last.with_file_name("seatwise-sentinel.service")
    };
    let text = read(&file);
    let (env, rest): (Vec<&str>, Vec<&str>) = text.lines().partition(|l| l.contains("SEATWISE_"));
    let first = text.lines().position(|l| l.contains("SEATWISE_")).unwrap();
    let mut lines = rest;
    for l in env.iter().filter(|l| !l.contains("KEYCHAIN")) {
        lines.insert(first, l);
    }
    let old = (lines.join("\n") + "\n").replace(env!("CARGO_BIN_EXE_seat"), "/gone/0.9/seat");
    assert_ne!(old, text);
    fs::write(&file, old).unwrap();
    let t = run(&["uninstall", "--yes"]);
    assert!(t.contains("job is gone") && !file.exists(), "{t}");
}

/// An installation can be on record by itself as well as in a list.
#[test]
fn a_plugin_left_for_a_project_is_named_however_it_is_on_record() {
    for listed in [true, false] {
        let e = setup();
        ok(&e.seat("", &["skills", "install", "a"]).output().unwrap());
        let plugins = e.home.join(".seat-a/plugins");
        // Not registered any more: nothing takes the project's out with the marketplace.
        fs::remove_file(plugins.join("known_marketplaces.json")).unwrap();
        let one = serde_json::json!({"scope": "project", "projectPath": e.home.join("proj-a"), "installPath": "x"});
        let one = if listed {
            serde_json::json!([one])
        } else {
            one
        };
        let record = serde_json::json!({"version": 2, "plugins": {"seatwise@seatwise": one}});
        fs::write(plugins.join("installed_plugins.json"), record.to_string()).unwrap();
        let t = ok(&e.seat("", &["remove", "a", "--yes"]).output().unwrap());
        assert!(
            t.contains("where it was installed for a project"),
            "listed {listed}: {t}"
        );
    }
}
