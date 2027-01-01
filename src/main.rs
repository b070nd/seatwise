use anyhow::Result;
use clap::Parser;
use seatwise::{err, errln, link, out};
use std::path::PathBuf;
use std::process::ExitCode;

mod cli;
use cli::*;

fn main() -> ExitCode {
    // SAFETY: the first thing it does; no other thread runs yet.
    unsafe { seatwise::paths::settle_env() };
    // The command table and its generated completions recurse deep enough to overflow Windows' 1 MB main-thread
    // stack in debug builds; run on a thread with room.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(real_main)
        .map_or(ExitCode::from(1), |t| {
            t.join().unwrap_or(ExitCode::from(101))
        })
}

fn real_main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    // Test double: the integration tests copy this binary as `fake-claude` to see what `seat run` hands to Claude.
    if std::env::current_exe().is_ok_and(|p| {
        p.file_stem()
            .is_some_and(|s| s == "fake-claude" || s == "fake-codex")
    }) {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        // `claude auth status`: JSON, and exit code 1 without a login. With the account's address, as the real one.
        if argv.get(1..).is_some_and(|a| a == ["auth", "status"]) {
            let said = std::env::var("SEATWISE_FAKE_AUTH").unwrap_or_else(|_| {
                r#"{"authMethod":"claude.ai","email":"who@example.com","loginExpiresAt":"2999-01-02T03:04:05.000Z"}"#.into()
            });
            println!("{said}");
            return ExitCode::from(u8::from(said.contains("none")));
        }
        println!("CFG={}", var("CLAUDE_CONFIG_DIR"));
        println!("CODEX={}", var("CODEX_HOME"));
        println!("SEAT={}", var("SEATWISE_SEAT"));
        println!("BROWSER={}", var("BROWSER"));
        println!("PRESET={}", var("SEATWISE_PRESET"));
        println!("BASE={}", var("ANTHROPIC_BASE_URL"));
        println!("DISKWARN={}", var("CLAUDE_CODE_WARN_DISK_FREE_GIB"));
        println!(
            "ACCOUNTDIALOG={}",
            var("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG")
        );
        let ids = ["CLAUDE_CODE_ACCOUNT_UUID", "CLAUDE_CODE_USER_EMAIL"]
            .iter()
            .any(|k| std::env::var_os(k).is_some());
        println!("IDS={}", if ids { "set" } else { "none" });
        let key = std::env::var_os("ANTHROPIC_API_KEY").is_some();
        println!("KEY={}", if key { "set" } else { "none" });
        println!("HANDOFF={}", var("SEATWISE_HANDOFF"));
        let pwd = std::env::current_dir().unwrap_or_default();
        println!("PWD={}", pwd.display());
        println!("ARGS={}", argv[1..].join(" "));
        // An agent's answer, for tests that read one (`seat team init "<description>"`).
        if let Ok(a) = std::env::var("SEATWISE_FAKE_ANSWER") {
            println!("{a}");
        }
        // `claude mcp add-json --scope user <name> <json>` / `mcp remove` keep the servers in the state file, as
        // Claude Code does; `codex mcp add|remove` in config.toml.
        if argv
            .get(1..3)
            .is_some_and(|a| a == ["mcp", "add-json"] || a == ["mcp", "remove"])
        {
            let file = seatwise::state::file_in(
                &PathBuf::from(var("CLAUDE_CONFIG_DIR")),
                seatwise::config::Agent::Claude,
            );
            let mut state: serde_json::Value = std::fs::read(&file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            if !state["mcpServers"].is_object() {
                state["mcpServers"] = serde_json::json!({});
            }
            if argv[2] == "add-json" {
                let def: serde_json::Value = serde_json::from_str(&argv[6]).unwrap_or_default();
                state["mcpServers"][&argv[5]] = def;
            } else if let Some(m) = state["mcpServers"].as_object_mut() {
                m.remove(&argv[5]);
            }
            #[allow(clippy::disallowed_methods)] // the fake agent's own files
            let _ = std::fs::write(file, state.to_string());
        }
        // `claude plugin install|uninstall <id>` and `plugin marketplace add|remove` change Claude Code's own lists.
        if argv.get(1).is_some_and(|a| a == "plugin") && argv.len() > 3 {
            let dir = PathBuf::from(var("CLAUDE_CONFIG_DIR")).join("plugins");
            let market = argv[2] == "marketplace";
            let file = dir.join(if market {
                "known_marketplaces.json"
            } else {
                "installed_plugins.json"
            });
            let mut all: serde_json::Value = std::fs::read(&file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            let verb = &argv[if market { 3 } else { 2 }];
            let what = argv.last().map(String::as_str).unwrap_or_default();
            match (market, verb.as_str()) {
                (true, "add") => {
                    all["seatwise"] =
                        serde_json::json!({"source": {"source": "directory", "path": what}});
                }
                (true, _) => {
                    all.as_object_mut().map(|o| o.remove(what));
                    // Its plugins go along, whatever they were installed for.
                    let file = dir.join("installed_plugins.json");
                    let list = std::fs::read(&file)
                        .ok()
                        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
                    if let Some(mut list) = list {
                        if let Some(o) = list["plugins"].as_object_mut() {
                            o.retain(|id, _| !id.ends_with(&format!("@{what}")));
                        }
                        #[allow(clippy::disallowed_methods)] // the fake agent's own files
                        let _ = std::fs::write(&file, list.to_string());
                    }
                }
                (false, verb) => {
                    let mut installs = all["plugins"][&argv[3]].as_array().cloned();
                    let installs = installs.get_or_insert_default();
                    installs.retain(|i| i["scope"] != "user");
                    if verb == "install" {
                        installs.push(serde_json::json!({"scope": "user"}));
                    }
                    if !installs.is_empty() {
                        all["plugins"][&argv[3]] = installs.clone().into();
                    } else if let Some(o) = all["plugins"].as_object_mut() {
                        o.remove(&argv[3]);
                    }
                }
            }
            let _ = std::fs::create_dir_all(&dir);
            #[allow(clippy::disallowed_methods)] // the fake agent's own files
            let _ = std::fs::write(&file, all.to_string());
        }
        return ExitCode::SUCCESS;
    }
    // Everything printed goes through seatwise::output, which redacts identifiers when output may reach an agent
    // (see privacy.rs). Commands that hand the terminal to the agent, a screen or the shell print as they are.
    // A panic message goes through it too.
    std::panic::set_hook(Box::new(|info| errln!("seat: {info}")));
    // Claude Code opens links as `$BROWSER <url>`.
    if argv.len() == 2 && (argv[1].starts_with("https://") || argv[1].starts_with("http://")) {
        seatwise::output::passthrough();
        return finish(link::open(&argv[1]).map(|()| 0));
    }
    if matches!(
        argv.get(1).map(String::as_str),
        Some("login" | "tui" | "shell-init" | "completions" | "url")
    ) || (argv.get(1).is_some_and(|a| a == "statusline")
        && !argv.iter().any(|a| a == "install" || a == "uninstall"))
    {
        seatwise::output::passthrough();
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // Without redaction clap prints its own (colored) help and errors.
        Err(e) if !seatwise::output::redacting() => e.exit(),
        Err(e) => {
            let text = e.render().to_string();
            if e.use_stderr() {
                err!("{text}");
            } else {
                out!("{text}");
            }
            return ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2));
        }
    };
    match cli.cmd {
        Cmd::Hook(h) => hook(h),
        cmd => finish(run(cmd)),
    }
}

fn finish(result: Result<i32>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            seatwise::runlog::line(&format!("error: {e:#}"));
            let (lines, code) = seatwise::error::render(&e);
            for line in lines {
                errln!("{line}");
            }
            if let Some(log) = seatwise::runlog::path() {
                errln!("  log: {}", seatwise::paths::contract(&log));
            }
            ExitCode::from(code)
        }
    }
}
