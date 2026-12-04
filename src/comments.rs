//! The opt-in preset key `comments = "callback"`: the session is asked to write no code comments while it works, and a
//! `Stop` hook, given to that session only, calls it back once to add the ones that are needed.
//!
//! Following the instruction is up to the model, and only edits made with Claude Code's editing tools are seen, not
//! ones made through the shell. A callback that doesn't come costs little; one that repeats would keep a session from
//! ending, so whenever anything is unclear or can't be written, the session is left alone.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What the session is told, appended to its system prompt.
pub const PROMPT: &str = "Write no new code comments (documentation comments included) while you work, and leave \
the existing ones in place, correcting any that your change makes wrong. When you are done you will be asked once to \
add the comments the code needs.";

/// What the callback asks for.
const REASON: &str = "Before you finish: add the code comments that are needed for the changes you made, only where \
the code doesn't explain itself, in plain words, following the project's style. If none are needed, say so. Change \
nothing else.";

/// The tools whose calls count as editing files.
const EDIT_TOOLS: &str = "Edit|Write|NotebookEdit";

/// The two hooks, in a session's `--settings`.
pub fn add_to_session(session: &mut Value, exe: &Path) {
    let exe = crate::quote::program(&exe.display().to_string());
    let hook = |event: &str| json!({ "type": "command", "command": format!("{exe} hook comments {event}") });
    crate::preset::add_hook(
        session,
        "PostToolUse",
        json!({ "matcher": EDIT_TOOLS, "hooks": [hook("edit")] }),
    );
    crate::preset::add_hook(session, "Stop", json!({ "hooks": [hook("stop")] }));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// `PostToolUse` of an editing tool.
    Edit,
    /// `Stop`: the session is about to end its turn.
    Stop,
}

/// What one session did since its last callback, as two marker files.
struct Markers {
    /// It edited files.
    edited: PathBuf,
    /// It was called back and hasn't stopped since.
    called: PathBuf,
}

impl Markers {
    /// Only for ids that are safe as a file name.
    fn of(input: &Value) -> Option<Markers> {
        let id = input["session_id"].as_str()?;
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if id.is_empty() || id.len() > 128 || !id.chars().all(plain) {
            return None;
        }
        let dir = crate::paths::data_dir().join("comments");
        Some(Markers {
            edited: dir.join(format!("{id}.edited")),
            called: dir.join(format!("{id}.called")),
        })
    }
}

fn mark(file: &Path) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::File::create(file).map(drop)
}

/// One hook call. Returns what to answer: only a `Stop` that calls the session back answers anything.
pub fn hook(event: Event, input: &Value) -> Option<Value> {
    let m = Markers::of(input)?;
    match event {
        Event::Edit => {
            let _ = mark(&m.edited);
            None
        }
        Event::Stop => {
            // Unless Claude Code says this stop follows no callback of any `Stop` hook, nothing is blocked.
            if input["stop_hook_active"].as_bool() != Some(false) {
                // The end of our own callback: what it edited was the comments.
                if m.called.exists() && std::fs::remove_file(&m.called).is_ok() {
                    let _ = std::fs::remove_file(&m.edited);
                }
                return None;
            }
            // Left by a callback that was interrupted.
            let _ = std::fs::remove_file(&m.called);
            if !m.edited.exists() {
                return None;
            }
            // Both must be on record first: otherwise the same edits could call the session back again.
            mark(&m.called).ok()?;
            std::fs::remove_file(&m.edited).ok()?;
            Some(json!({ "decision": "block", "reason": REASON }))
        }
    }
}
