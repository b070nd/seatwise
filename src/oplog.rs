//! The operation log: what a session did on this computer, one entry per tool call, in `<data dir>/logs/operations.log`.
//!
//! Tool calls are off by default (`log_operations`: global, per preset, or `[handoff]` for handoff sessions);
//! `seat session move` is always noted. When on, seatwise adds a `PostToolUse` hook to the
//! sessions it starts; Claude Code runs `seat hook log <seat>` after every tool call and this module turns the call
//! into an entry: a **title** (the call's own description, else a short one made from it), the **operation** (the
//! tool and what it touched) and the **commands** that were executed. Entries pass through the redactor first.

use serde_json::Value;

/// One tool call, as the log keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub title: String,
    pub operation: String,
    pub commands: Vec<String>,
}

/// Tools whose input is a shell command.
fn is_shell(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// What the call touched: a file, a search pattern or a URL.
fn target(input: &Value) -> Option<&str> {
    [
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
        "query",
    ]
    .iter()
    .find_map(|k| text(input, k))
}

/// The entry for a hook input (`tool_name`, `tool_input`), or None when it names no tool.
pub fn entry(hook: &Value) -> Option<Entry> {
    let tool = text(hook, "tool_name")?;
    let input = &hook["tool_input"];
    let commands: Vec<String> = if is_shell(tool) {
        text(input, "command")
            .into_iter()
            .flat_map(str::lines)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    } else {
        Vec::new()
    };
    let operation = match target(input) {
        Some(t) => format!("{tool} {t}"),
        None => tool.to_string(),
    };
    let title = text(input, "description")
        .map(String::from)
        .or_else(|| commands.first().map(|c| format!("{tool}: {c}")))
        .unwrap_or_else(|| operation.clone());
    Some(Entry {
        title,
        operation,
        commands,
    })
}

/// An entry for something a person did to a seat, outside any session.
pub fn note(when: &str, seat: &str, title: &str) -> String {
    format!("{when} seat={seat}\n  title: {title}\n")
}

/// The log text for an entry: a header line (when, seat, folder) and the indented details.
pub fn render(
    e: &Entry,
    when: &str,
    seat: &str,
    handoff: Option<&str>,
    cwd: Option<&str>,
) -> String {
    // One line each: a description can't pass for another entry.
    let one = |s: &str| s.replace(['\r', '\n'], " ");
    let mut out = format!("{when} seat={seat}");
    if let Some(h) = handoff {
        out += &format!(" handoff={h}");
    }
    if let Some(c) = cwd {
        out += &format!(" cwd={c}");
    }
    out += &format!(
        "\n  title: {}\n  operation: {}\n",
        one(&e.title),
        one(&e.operation)
    );
    if !e.commands.is_empty() {
        out += "  commands:\n";
        for c in &e.commands {
            out += &format!("    - {c}\n");
        }
    }
    out
}

/// Write the entry for a hook input to `operations.log` (best effort; nothing for input without a tool).
pub fn record(hook: &Value, seat: &str) {
    if let Some(e) = entry(hook) {
        let cwd = hook["cwd"].as_str();
        // Set by `seat run --handoff`, so the handoff's summary finds its calls.
        let handoff = std::env::var("SEATWISE_HANDOFF")
            .ok()
            .filter(|h| crate::handoff::valid_id(h));
        crate::runlog::operation(&render(
            &e,
            &crate::runlog::stamp(),
            seat,
            handoff.as_deref(),
            cwd,
        ));
    }
}

/// Add the logging hook to a session's settings, keeping any `PostToolUse` hooks already there.
pub fn add_to_session(session: &mut Value, exe: &std::path::Path, seat: &str) {
    let ours = session_hook(exe, seat)["PostToolUse"][0].clone();
    if let Some(list) = session["hooks"]["PostToolUse"].as_array_mut() {
        list.push(ours);
    } else {
        session["hooks"] = session_hook(exe, seat);
    }
}

/// The `PostToolUse` hook that makes Claude Code call `seat hook log`, for a session's `--settings`.
fn session_hook(exe: &std::path::Path, seat: &str) -> Value {
    serde_json::json!({ "PostToolUse": [{ "hooks": [{
        "type": "command",
        "command": format!("\"{}\" hook log {seat}", exe.display()),
    }]}]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_shell_call_is_titled_by_its_description_and_lists_every_command() {
        let e = entry(&json!({
            "tool_name": "Bash",
            "tool_input": { "command": "ls ~/Downloads\n\nrm -i old.zip", "description": "Clear old downloads" }
        }))
        .unwrap();
        assert_eq!(e.title, "Clear old downloads");
        assert_eq!(e.operation, "Bash");
        assert_eq!(e.commands, ["ls ~/Downloads", "rm -i old.zip"]);
    }

    #[test]
    fn without_a_description_the_title_is_made_from_the_call() {
        let sh =
            entry(&json!({ "tool_name": "Bash", "tool_input": { "command": "df -h" } })).unwrap();
        assert_eq!(sh.title, "Bash: df -h");
        let ed = entry(&json!({ "tool_name": "Edit", "tool_input": { "file_path": "/a/b.txt" } }))
            .unwrap();
        assert_eq!(
            (ed.title.as_str(), ed.operation.as_str()),
            ("Edit /a/b.txt", "Edit /a/b.txt")
        );
        assert!(ed.commands.is_empty());
    }

    #[test]
    fn the_session_hook_runs_the_log_command_after_every_tool() {
        let h = session_hook(std::path::Path::new("/my dir/seat"), "work");
        assert_eq!(
            h["PostToolUse"][0]["hooks"][0]["command"],
            "\"/my dir/seat\" hook log work"
        );
        assert!(
            h["PostToolUse"][0].get("matcher").is_none(),
            "no matcher: every tool"
        );
    }

    #[test]
    fn the_hook_joins_the_ones_a_session_already_has() {
        let mut s = json!({ "hooks": { "PostToolUse": [{ "hooks": [{ "type": "command", "command": "mine" }] }] } });
        add_to_session(&mut s, std::path::Path::new("/bin/seat"), "w");
        let list = s["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["hooks"][0]["command"], "mine");
        let mut empty = json!({ "model": "x" });
        add_to_session(&mut empty, std::path::Path::new("/bin/seat"), "w");
        assert_eq!(empty["model"], "x");
        assert_eq!(empty["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_hook_input_without_a_tool_is_no_entry() {
        assert_eq!(entry(&json!({ "prompt": "hi" })), None);
    }

    #[test]
    fn the_rendering_has_title_operation_and_commands() {
        let e = entry(&json!({
            "tool_name": "Bash",
            "tool_input": { "command": "mkdir x", "description": "Make a folder" }
        }))
        .unwrap();
        assert_eq!(
            render(&e, "2026-12-01 10:00:00", "work", None, Some("/tmp")),
            "2026-12-01 10:00:00 seat=work cwd=/tmp\n  title: Make a folder\n  operation: Bash\n  commands:\n    - mkdir x\n"
        );
    }
}
