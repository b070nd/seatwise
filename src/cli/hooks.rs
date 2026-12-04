//! `seat hook`: what the agents call during a session.

use super::*;

/// Exit 2 blocks the prompt / tool call and shows the message; a warning is JSON on stdout.
/// Fails closed: an unreadable config blocks too (the hook is only installed when enforcement is on).
pub(crate) fn hook(h: HookCmd) -> ExitCode {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let (seat_name, prompt) = match h {
        HookCmd::Prompt { seat, .. } => (seat, true),
        HookCmd::Tool { seat, .. } => (seat, false),
        HookCmd::Log { seat } => {
            // Logging never blocks or changes a tool call: an unreadable input is skipped.
            if let Ok(input) = serde_json::from_str::<serde_json::Value>(&raw) {
                seatwise::oplog::record(&input, &seat);
            }
            return ExitCode::SUCCESS;
        }
        HookCmd::Comments { event } => {
            // Whatever goes wrong, the session may end: nothing here blocks except the one callback.
            let event = match event {
                CommentsEvent::Edit => seatwise::comments::Event::Edit,
                CommentsEvent::Stop => seatwise::comments::Event::Stop,
            };
            let answer = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|input| seatwise::comments::hook(event, &input));
            if let Some(answer) = answer {
                outln!("{answer}");
            }
            return ExitCode::SUCCESS;
        }
        HookCmd::Handoff { id, event } => {
            handoff_hook(&id, event, &raw);
            return ExitCode::SUCCESS;
        }
        HookCmd::Check { id } => {
            if let Some(answer) = seatwise::check::take_for_session(id) {
                outln!("{answer}");
            }
            return ExitCode::SUCCESS;
        }
    };
    let verdict = (|| -> Result<Verdict, String> {
        let cfg = Config::load().map_err(|e| format!("{e:#}"))?;
        let seat = cfg.seat(&seat_name).ok_or_else(|| {
            format!(
                "seat '{seat_name}' is not in {} (if it was removed on purpose, delete the `hook` commands naming it \
                 from this folder's settings)",
                paths::config_file().display()
            )
        })?;
        let input: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| format!("unreadable hook input: {e}"))?;
        Ok(if prompt {
            guard::hook_prompt(&cfg, seat, &input)
        } else {
            guard::hook_tool(&cfg, seat, &input)
        })
    })()
    .unwrap_or_else(|why| {
        // The guard itself couldn't check: say what is wrong and how a person gets a clean start.
        Verdict::Block(format!(
            "the guard couldn't check this: {why}. Close this session, run `seat doctor` in your own terminal, fix \
             what it reports and start the seat again."
        ))
    });
    match verdict {
        Verdict::Allow => ExitCode::SUCCESS,
        Verdict::Warn(msg) => {
            seatwise::runlog::hook_event(&format!(
                "warn {} seat={seat_name}: {msg}",
                if prompt { "prompt" } else { "tool" }
            ));
            let msg = format!("seatwise: {msg}");
            let out = if prompt {
                serde_json::json!({ "systemMessage": msg })
            } else {
                // Ask the user before the tool call goes ahead.
                serde_json::json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "permissionDecisionReason": msg,
                }})
            };
            outln!("{out}");
            ExitCode::SUCCESS
        }
        Verdict::Block(msg) => {
            seatwise::runlog::hook_event(&format!(
                "block {} seat={seat_name}: {msg}",
                if prompt { "prompt" } else { "tool" }
            ));
            errln!("seatwise: {msg}");
            ExitCode::from(2)
        }
    }
}

/// A handoff's hooks only keep its record: nothing here may hold up or stop the session.
pub(crate) fn handoff_hook(id: &str, event: HandoffEvent, raw: &str) {
    let event = match event {
        HandoffEvent::Start => seatwise::handoff::Event::Start,
        HandoffEvent::Stop => seatwise::handoff::Event::Stop,
        HandoffEvent::End => seatwise::handoff::Event::End,
    };
    let input = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
    match seatwise::handoff::hook(id, event, &input) {
        // Claude Code's input: the brief as added context (redacted when it was written, and again here).
        Ok(Some(out)) => outln!("{out}"),
        Ok(None) => {}
        Err(e) => seatwise::runlog::hook_event(&format!("handoff {id}: {e:#}")),
    }
}
