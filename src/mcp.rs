//! `seat mcp --seat <seat>`: the team tools, an MCP server on stdio that each team seat's sessions start.
//!
//! It speaks MCP 2026-07-28 (no handshake: every request carries its version in `_meta`, `server/discover` describes
//! the server, results carry `resultType`) and the earlier `initialize` handshake (2025-03-26 to 2025-11-25), which
//! most Claude Code and Codex releases still use. It is tools-only and keeps no state of its own: every call reads the
//! config and the board as they are now, so a change to roles, rules, grants or a pause applies on the next call.
//! While it runs it beats for its session, which is the team's heartbeat.

use crate::board::{self, Beat, Status};
use crate::config::Config;
use crate::team::{self, Action, Ask, Caller, NewTask};
use crate::vault;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, Write};

pub const MODERN: &str = "2026-07-28";
/// What this server speaks, newest first.
pub const VERSIONS: [&str; 4] = [MODERN, "2025-11-25", "2025-06-18", "2025-03-26"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const BEAT_EVERY: u64 = 30;

fn server_info() -> Value {
    json!({ "name": "seatwise", "version": env!("CARGO_PKG_VERSION") })
}

pub fn serve(seat_arg: &str) -> Result<i32> {
    let cfg = Config::load()?;
    let seat = cfg.seat_named(seat_arg)?.name.clone();
    if let Some(env) = team::explicit_seat(&cfg)
        && env.name != seat
    {
        bail!(crate::error::UserError::new(format!(
            "this session runs on seat '{}'; it can't serve seat '{seat}'",
            env.name
        )));
    }
    let pid = std::process::id();
    let beat_seat = seat.clone();
    let _ = board::beat(&Beat {
        seat: seat.clone(),
        pid,
        at: board::now(),
        status: None,
        note: None,
    });
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(BEAT_EVERY));
            let mut b = board::my_beat(&beat_seat, pid).unwrap_or(Beat {
                seat: beat_seat.clone(),
                pid,
                at: 0,
                status: None,
                note: None,
            });
            b.at = board::now();
            let _ = board::beat(&b);
        }
    });
    crate::runlog::line(&format!("mcp serving seat={seat}"));
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some((reply, mail)) = handle(&seat, &line) {
            let sent = writeln!(out, "{reply}").and_then(|()| out.flush());
            // Mail is read only once the answer carrying it has left.
            if sent.is_ok()
                && !mail.is_empty()
                && let Err(e) = board::mark_read(&seat, &mail)
            {
                crate::runlog::line(&format!("mail stays unread: {e:#}"));
            }
        }
    }
    board::end_beat(&seat, pid);
    Ok(0)
}

fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message });
    if let Some(d) = data {
        e["data"] = d;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
}

/// One JSON-RPC message in, at most one out (notifications get no answer), with the mail that answer carries.
pub fn handle(seat: &str, line: &str) -> Option<(Value, Vec<board::Message>)> {
    let mut mail = Vec::new();
    answer(seat, line, &mut mail).map(|reply| (reply, mail))
}

fn answer(seat: &str, line: &str, mail: &mut Vec<board::Message>) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error(Value::Null, -32700, "Parse error", None)),
    };
    let id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(Value::as_str)?;
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let version = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str);
    if let Some(v) = version
        && !VERSIONS.contains(&v)
    {
        return Some(error(
            id,
            -32022,
            "Unsupported protocol version",
            Some(json!({ "supported": VERSIONS, "requested": v })),
        ));
    }
    let modern = version.is_some();
    let mut result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let chosen = if VERSIONS[1..].contains(&asked) {
                asked
            } else {
                VERSIONS[1]
            };
            json!({
                "protocolVersion": chosen,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": instructions(seat),
            })
        }
        "server/discover" => json!({
            "supportedVersions": VERSIONS,
            "capabilities": { "tools": {} },
            "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
            "instructions": instructions(seat),
            "ttlMs": 60_000,
            // The instructions are this seat's.
            "cacheScope": "private",
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut r = json!({ "tools": tools() });
            if modern {
                r["ttlMs"] = json!(300_000);
                r["cacheScope"] = json!("public");
            }
            r
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (text, failed) = match call(seat, name, &args, mail) {
                Ok(t) => (t, false),
                Err(e) => {
                    // What the answer doesn't carry hasn't been read.
                    mail.clear();
                    let (lines, _) = crate::error::render(&e);
                    let text = lines
                        .iter()
                        .map(|l| l.trim().trim_start_matches("seat: ").to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    (text, true)
                }
            };
            let text = format!("{text}{}", footer(seat, mail.len()));
            json!({
                "content": [{ "type": "text", "text": for_agent(&text) }],
                "isError": failed,
            })
        }
        _ => return Some(error(id, -32601, "Method not found", None)),
    };
    if modern {
        result["resultType"] = json!("complete");
    }
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Tool results reach an agent: the usual redaction applies to their text (never to the JSON around it).
fn for_agent(text: &str) -> String {
    if crate::output::redacting() {
        crate::output::scrub(text)
    } else {
        text.to_string()
    }
}

fn instructions(seat: &str) -> String {
    match Config::load() {
        Ok(cfg) => for_agent(&team::instructions(&cfg, seat)),
        Err(e) => format!("seatwise can't read its config: {e:#}"),
    }
}

fn tools() -> Value {
    let s = |d: &str| json!({ "type": "string", "description": d });
    json!([
        {
            "name": "team",
            "title": "Team",
            "description": "Who is in the team: each seat's roles, whether it is live, paused or offline, its status, and what you may do. Pass status (and a note) to tell the others what you are doing.",
            "inputSchema": { "type": "object", "properties": {
                "status": s("Your status in a few words, e.g. reviewing, blocked, idle"),
                "note": s("A longer note shown with your status"),
            }},
            "annotations": { "readOnlyHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "inbox",
            "title": "Inbox",
            "description": "Your unread messages (marked read unless peek is true), the tasks waiting for you, and your requests not yet decided.",
            "inputSchema": { "type": "object", "properties": {
                "peek": { "type": "boolean", "description": "Leave the messages unread" },
            }},
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "send",
            "title": "Send a message",
            "description": "Message a seat, a role, a #topic or * (every team seat). The rules decide who you may reach.",
            "inputSchema": { "type": "object", "properties": {
                "to": s("A seat, a role, #topic or *"),
                "body": s("The message"),
                "subject": s("A short subject"),
            }, "required": ["to", "body"] },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "task",
            "title": "Tasks",
            "description": "The team's task board. new: hand a task to a seat, role or #topic (then: the next steps of a chain, each gets the task with the previous result when it is done). next: claim your oldest waiting task. claim, done, fail: work one by id. cancel, reopen: your own tasks, or as a manager. show: one task. list: mine (default), open or all.",
            "inputSchema": { "type": "object", "properties": {
                "action": { "type": "string", "enum": ["new", "next", "claim", "done", "fail", "cancel", "reopen", "show", "list"] },
                "id": s("The task, for claim, done, fail, cancel, reopen and show"),
                "to": s("For new: a seat, a role, #topic or *"),
                "title": s("For new"),
                "body": s("For new: what to do, with everything the other seat needs"),
                "project": s("For new: the folder to work in"),
                "then": { "type": "array", "items": { "type": "string" }, "description": "For new: the next steps of a chain (seats, roles or #topics)" },
                "result": s("For done and fail: what came of it"),
                "filter": { "type": "string", "enum": ["mine", "open", "all"] },
            }, "required": ["action"] },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "source",
            "title": "Shared sources",
            "description": "The shared data sources your roles may use. list: the sources, or a folder in one. read: a file. write: a file (if your role may write the source).",
            "inputSchema": { "type": "object", "properties": {
                "action": { "type": "string", "enum": ["list", "read", "write"] },
                "source": s("The source's name"),
                "path": s("A path inside the source"),
                "content": s("For write: the whole new content"),
            }, "required": ["action"] },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "request",
            "title": "Ask for access",
            "description": "Ask for something you found missing: kind role (name: the role), grant (name: a vault placeholder, secret or connector) rule (name: action:target, e.g. task:reviewer) or sandbox (name: the level you need, write or full). A person approves or denies it; you hear back in your inbox.",
            "inputSchema": { "type": "object", "properties": {
                "kind": { "type": "string", "enum": ["role", "grant", "rule", "sandbox"] },
                "name": s("What you ask for"),
                "why": s("Why you need it"),
            }, "required": ["kind", "name"] },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "manage",
            "title": "Pause or resume a seat",
            "description": "Pause a seat (nothing reaches it through roles or topics and it takes no tasks) or resume it. Needs a rule that allows manage.",
            "inputSchema": { "type": "object", "properties": {
                "action": { "type": "string", "enum": ["pause", "resume"] },
                "seat": s("The seat"),
                "reason": s("Why"),
            }, "required": ["action", "seat"] },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
    ])
}

fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn need<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    arg(args, key).ok_or_else(|| crate::error::UserError::new(format!("'{key}' is missing")).into())
}

/// A tool call; the text is what the agent reads, and `mail` gets the messages in it that are now to be marked read.
pub fn call(
    seat: &str,
    name: &str,
    args: &Value,
    mail: &mut Vec<board::Message>,
) -> Result<String> {
    let cfg = Config::load()?;
    let me = Caller::Seat(seat.to_string());
    match name {
        "team" => {
            if arg(args, "status").is_some() || arg(args, "note").is_some() {
                let pid = std::process::id();
                let mut b = board::my_beat(seat, pid).unwrap_or(Beat {
                    seat: seat.into(),
                    pid,
                    at: 0,
                    status: None,
                    note: None,
                });
                b.at = board::now();
                b.status = arg(args, "status").map(str::to_string).or(b.status);
                b.note = arg(args, "note").map(str::to_string).or(b.note);
                board::beat(&b)?;
            }
            Ok(team_text(&cfg, seat))
        }
        "inbox" => {
            let peek = args.get("peek").and_then(Value::as_bool).unwrap_or(false);
            let msgs = board::unread(seat);
            if !peek {
                mail.clone_from(&msgs);
            }
            let damaged = board::damaged_mail(seat);
            let mut out = String::new();
            if msgs.is_empty() && damaged.is_empty() {
                out += "No unread messages.\n";
            }
            for why in &damaged {
                out += &format!("A message can't be read: {why}\n");
            }
            for m in &msgs {
                out += &format!(
                    "[{}] from {} to {} {}{}\n{}\n\n",
                    m.id,
                    m.from,
                    m.to,
                    board::ago(m.at),
                    m.subject
                        .as_ref()
                        .map(|s| format!(": {s}"))
                        .unwrap_or_default(),
                    m.body.trim()
                );
            }
            // The mail is here, whatever becomes of the tasks.
            let tasks = match board::tasks(&cfg) {
                Ok(t) => t,
                Err(e) => {
                    out += &format!("The tasks can't be read, so none are listed: {e:#}\n");
                    return Ok(out);
                }
            };
            let waiting: Vec<_> = tasks
                .iter()
                .filter(|t| t.status == Status::Open && team::for_seat(&cfg, t, seat))
                .collect();
            if !waiting.is_empty() {
                out += "Tasks for you:\n";
                for t in waiting {
                    out += &task_line(t);
                }
            }
            let (held, lost) = holding(&tasks, seat);
            if !held.is_empty() {
                out += "Claimed by you and not finished (finish each with task action \"done\" or \"fail\", or give it back with \"reopen\"):\n";
                for t in held {
                    out += &task_line(t);
                }
            }
            if !lost.is_empty() {
                out += "Recorded as failed because what claimed it was gone (claim it again with task action \"claim\" to go on):\n";
                for t in lost {
                    out += &task_line(t);
                }
            }
            for r in team::requests_of(seat) {
                out += &format!(
                    "Your request {} ({} {}) waits for a decision.\n",
                    r.id,
                    r.kind.as_str(),
                    r.name
                );
            }
            Ok(out.trim_end().to_string())
        }
        "send" => {
            let reach = team::send(
                &cfg,
                &me,
                need(args, "to")?,
                arg(args, "subject").map(str::to_string),
                need(args, "body")?,
            )?;
            Ok(format!("Sent to {}.", reach.join(", ")))
        }
        "task" => task_call(&cfg, seat, &me, args),
        "source" => source_call(&cfg, seat, args),
        "request" => {
            let kind = Ask::parse(need(args, "kind")?).ok_or_else(|| {
                crate::error::UserError::new("kind is role, grant, rule or sandbox")
            })?;
            let r = team::request(
                &cfg,
                seat,
                kind,
                need(args, "name")?,
                arg(args, "why").map(str::to_string),
            )?;
            Ok(format!(
                "Request {} filed ({} {}). A person approves or denies it; you will find the answer in your inbox. \
                 Carry on with what you can do meanwhile.",
                r.id,
                r.kind.as_str(),
                r.name
            ))
        }
        "manage" => {
            let pause = match need(args, "action")? {
                "pause" => true,
                "resume" => false,
                other => bail!(crate::error::UserError::new(format!(
                    "action is pause or resume, not '{other}'"
                ))),
            };
            team::set_paused(
                &cfg,
                &me,
                need(args, "seat")?,
                pause,
                arg(args, "reason").map(str::to_string),
            )
        }
        other => bail!(crate::error::UserError::not_found(format!(
            "no tool '{other}'"
        ))),
    }
}

fn task_line(t: &board::Task) -> String {
    format!(
        "  {} [{}] {} (for {}, from {}{}{})\n",
        t.id,
        t.status.as_str(),
        t.title,
        t.to,
        t.from,
        t.owner
            .as_ref()
            .map(|o| format!(", claimed by {o}"))
            .unwrap_or_default(),
        t.project
            .as_ref()
            .map(|p| format!(", in {p}"))
            .unwrap_or_default()
    )
}

fn task_full(t: &board::Task) -> String {
    let mut s = task_line(t).trim().to_string();
    if !t.then.is_empty() {
        s += &format!("\nthen: {}", t.then.join(" -> "));
    }
    if let Some(p) = &t.parent {
        s += &format!("\nprevious step: {p}");
    }
    s += &format!("\n\n{}", t.body.trim());
    if let Some(r) = &t.result {
        s += &format!("\n\nresult: {r}");
    }
    s
}

fn task_call(cfg: &Config, seat: &str, me: &Caller, args: &Value) -> Result<String> {
    match need(args, "action")? {
        "new" => {
            let then = args
                .get("then")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let t = team::task_new(
                cfg,
                me,
                NewTask {
                    to: need(args, "to")?.into(),
                    title: need(args, "title")?.into(),
                    body: arg(args, "body").unwrap_or_default().into(),
                    project: arg(args, "project").map(str::to_string),
                    then,
                },
            )?;
            Ok(format!("Task {} is on the board for {}.", t.id, t.to))
        }
        "next" => match team::claim_next(cfg, seat)? {
            Some(t) => {
                let hint = crate::headroom::for_task(
                    cfg,
                    seat,
                    &t,
                    crate::headroom::Source::Remembered,
                )
                .map(|h| {
                    format!(
                        "\n\n{h}. This one is yours now; tell your lead if you can't finish it."
                    )
                })
                .unwrap_or_default();
                Ok(format!("Claimed:\n{}{hint}", task_full(&t)))
            }
            None => Ok("No task waits for you.".into()),
        },
        "claim" => {
            let t = team::task_claim(cfg, seat, need(args, "id")?)?;
            Ok(format!("Claimed:\n{}", task_full(&t)))
        }
        a @ ("done" | "fail") => team::task_finish(
            cfg,
            me,
            need(args, "id")?,
            arg(args, "result").unwrap_or_default(),
            a == "done",
        ),
        a @ ("cancel" | "reopen") => team::task_set_open(cfg, me, need(args, "id")?, a == "reopen"),
        "show" => {
            team::settle_abandoned(cfg)?;
            let id = need(args, "id")?;
            board::read_task(cfg, id)?
                .map(|t| task_full(&t))
                .ok_or_else(|| crate::error::UserError::not_found(format!("no task '{id}'")).into())
        }
        "list" => {
            team::settle_abandoned(cfg)?;
            let filter = arg(args, "filter").unwrap_or("mine");
            let tasks: Vec<_> = board::tasks(cfg)?
                .into_iter()
                .filter(|t| match filter {
                    "all" => true,
                    "open" => t.status == Status::Open,
                    _ => {
                        team::for_seat(cfg, t, seat)
                            || (t.from == seat && !t.status.finished())
                            || t.lost.as_deref() == Some(seat)
                    }
                })
                .collect();
            if tasks.is_empty() {
                return Ok("No tasks.".into());
            }
            Ok(tasks
                .iter()
                .map(task_line)
                .collect::<String>()
                .trim_end()
                .into())
        }
        other => bail!(crate::error::UserError::new(format!(
            "action '{other}' is new, next, claim, done, fail, cancel, reopen, show or list"
        ))),
    }
}

/// A path inside a source: relative, without `..`, and still inside once links are followed.
fn inside(root: &std::path::Path, rel: &str) -> Result<std::path::PathBuf> {
    let rel = std::path::Path::new(rel.trim_start_matches("./"));
    if rel.components().any(|c| {
        !matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        bail!(crate::error::UserError::new(
            "the path must be relative to the source, without '..'"
        ));
    }
    Ok(root.join(rel))
}

fn confined(root: &std::path::Path, path: &std::path::Path) -> Result<()> {
    let root = dunce::canonicalize(root)?;
    let real = dunce::canonicalize(path)?;
    if !real.starts_with(&root) {
        bail!(crate::error::UserError::new(
            "that path leads out of the source"
        ));
    }
    Ok(())
}

const READ_LIMIT: u64 = 256 * 1024;
const WRITE_LIMIT: usize = 1024 * 1024;

fn source_call(cfg: &Config, seat: &str, args: &Value) -> Result<String> {
    let (read, write) = team::sources_of(cfg, seat);
    let action = need(args, "action")?;
    let Some(name) = arg(args, "source") else {
        if read.is_empty() {
            return Ok("Your roles have no sources.".into());
        }
        return Ok(read
            .iter()
            .map(|n| {
                let s = &cfg.sources[*n];
                format!(
                    "{n} ({}){}",
                    if write.contains(n) {
                        "read, write"
                    } else {
                        "read"
                    },
                    s.note
                        .as_ref()
                        .map(|x| format!(": {x}"))
                        .unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n"));
    };
    if !read.contains(&name) {
        bail!(
            crate::error::UserError::new(format!("your roles may not read source '{name}'"))
                .resolution("Ask for a role that may: the `request` tool with kind \"role\"")
        );
    }
    let root = cfg.sources[name].path();
    if !root.is_dir() {
        bail!(crate::error::UserError::not_found(format!(
            "source '{name}' ({}) doesn't exist",
            root.display()
        )));
    }
    let rel = arg(args, "path").unwrap_or(".");
    let path = inside(&root, rel)?;
    match action {
        "list" | "read" if path.is_dir() => {
            confined(&root, &path)?;
            let mut names: Vec<String> = std::fs::read_dir(&path)?
                .flatten()
                .map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if e.path().is_dir() {
                        format!("{n}/")
                    } else {
                        n
                    }
                })
                .collect();
            names.sort();
            names.truncate(500);
            Ok(if names.is_empty() {
                "(empty)".into()
            } else {
                names.join("\n")
            })
        }
        "list" | "read" => {
            confined(&root, &path)?;
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(&path)?
                .take(READ_LIMIT)
                .read_to_end(&mut buf)?;
            let mut text = String::from_utf8_lossy(&buf).into_owned();
            if std::fs::metadata(&path)?.len() > READ_LIMIT {
                text += "\n… (cut at 256 KB)";
            }
            Ok(text)
        }
        "write" => {
            if !write.contains(&name) {
                bail!(
                    crate::error::UserError::new(format!(
                        "your roles may only read source '{name}'"
                    ))
                    .resolution("Ask for a role that may write it: the `request` tool")
                );
            }
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if content.len() > WRITE_LIMIT {
                bail!(crate::error::UserError::new("that is more than 1 MB"));
            }
            if path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                bail!(crate::error::UserError::new(
                    "that path is a link; write the file it points to"
                ));
            }
            let parent = path.parent().unwrap_or(&root);
            std::fs::create_dir_all(parent)?;
            confined(&root, parent)?;
            let tmp = parent.join(format!(".seatwise-{}.tmp", std::process::id()));
            // The person's shared files, not seatwise's state: no link may be followed out of the source.
            #[allow(clippy::disallowed_methods)]
            std::fs::write(&tmp, content)?;
            std::fs::rename(&tmp, &path)?;
            crate::runlog::line(&format!("source write {name}:{rel} seat={seat}"));
            Ok(format!("Wrote {rel} in {name} ({} bytes).", content.len()))
        }
        other => bail!(crate::error::UserError::new(format!(
            "action '{other}' is list, read or write"
        ))),
    }
}

/// The seat's tasks that a session may have lost track of: claimed by it and not finished, and recorded failed because
/// what claimed them was gone, which it may claim again.
fn holding<'a>(
    tasks: &'a [board::Task],
    seat: &str,
) -> (Vec<&'a board::Task>, Vec<&'a board::Task>) {
    let held = tasks
        .iter()
        .filter(|t| t.status == Status::Claimed && t.owner.as_deref() == Some(seat))
        .collect();
    let lost = tasks
        .iter()
        .filter(|t| t.status == Status::Failed && t.lost.as_deref() == Some(seat))
        .collect();
    (held, lost)
}

/// What the agent learns on every call: mail waiting, tasks for it, a pause.
fn footer(seat: &str, delivering: usize) -> String {
    let Ok(cfg) = Config::load() else {
        return String::new();
    };
    let mut bits = Vec::new();
    if let Some(p) = board::paused(seat) {
        bits.push(format!(
            "you are paused by {}{}: finish the step you are on, then stop",
            p.by,
            p.reason.map(|r| format!(" ({r})")).unwrap_or_default()
        ));
    }
    let n = board::unread_count(seat).saturating_sub(delivering);
    if n > 0 {
        bits.push(format!("{n} unread message(s)"));
    }
    // The tasks can't be read (Kuayle out of reach): said, not taken for none.
    let all = match board::tasks(&cfg) {
        Ok(all) => all,
        Err(e) => {
            bits.push(format!("the tasks can't be read: {e:#}"));
            Vec::new()
        }
    };
    let t = all
        .iter()
        .filter(|t| t.status == Status::Open && team::for_seat(&cfg, t, seat))
        .count();
    if t > 0 {
        bits.push(format!("{t} task(s) waiting for you"));
    }
    let (held, lost) = holding(&all, seat);
    if !held.is_empty() {
        bits.push(format!(
            "{} task(s) claimed by you, not finished",
            held.len()
        ));
    }
    if !lost.is_empty() {
        bits.push(format!("{} task(s) you may claim again", lost.len()));
    }
    if bits.is_empty() {
        String::new()
    } else {
        format!("\n\n— {} (inbox)", bits.join("; "))
    }
}

fn team_text(cfg: &Config, seat: &str) -> String {
    let mut out = String::from("Team:\n");
    for m in team::roster(cfg) {
        let state = match m.state {
            "paused" => board::paused(&m.seat)
                .map(|p| format!("paused by {} {}", p.by, board::ago(p.at)))
                .unwrap_or_else(|| "paused".into()),
            "live" => format!("live ({} session(s))", m.sessions),
            _ => m
                .seen
                .map(|s| format!("offline, last seen {}", board::ago(s)))
                .unwrap_or_else(|| "offline".into()),
        };
        out += &format!(
            "  {:<12} {:<20} {state}{}{}\n",
            m.seat,
            m.roles.join(","),
            m.status
                .as_ref()
                .map(|s| format!(" — {s}"))
                .unwrap_or_default(),
            m.note
                .as_ref()
                .map(|s| format!(": {s}"))
                .unwrap_or_default()
        );
    }
    out += &format!(
        "\nYou are '{seat}', roles: {}.\n",
        team::roles_of(cfg, seat).join(", ")
    );
    for action in Action::ALL {
        let targets: Vec<&str> = cfg
            .rules
            .iter()
            .filter(|r| r.allow.contains(&action) && team::names_seat(cfg, &r.from, seat))
            .map(|r| r.to.as_str())
            .collect();
        out += &format!(
            "  {:<8} {}\n",
            action.as_str(),
            if targets.is_empty() {
                "nobody".to_string()
            } else {
                targets.join(", ")
            }
        );
    }
    if let Some(e) = cfg.seat(seat).and_then(|s| crate::sandbox::of(cfg, s)) {
        out += &format!(
            "  sandbox  {} ({}), set by {}\n",
            e.level.as_str(),
            e.level.what(),
            e.from
        );
    }
    let (read, write) = team::sources_of(cfg, seat);
    if !read.is_empty() {
        let list: Vec<String> = read
            .iter()
            .map(|n| {
                if write.contains(n) {
                    format!("{n} (write)")
                } else {
                    n.to_string()
                }
            })
            .collect();
        out += &format!("Sources: {}\n", list.join(", "));
    }
    let entries = vault::of_seat(cfg, seat);
    if !entries.is_empty() {
        let list: Vec<String> = entries
            .iter()
            .map(|(n, e)| match e.kind {
                vault::Kind::Placeholder => {
                    format!(
                        "${{{n}}} = {}",
                        vault::placeholders_in(cfg, seat, &format!("${{{n}}}"))
                    )
                }
                vault::Kind::Secret => format!(
                    "{n} (secret, {}{})",
                    vault::has(e, n, Some(seat)).as_str(),
                    if e.export {
                        ", in your environment"
                    } else {
                        ""
                    }
                ),
                vault::Kind::Connector => format!("{n} (connector: its tools are mcp__{n}__*)"),
            })
            .collect();
        out += &format!("Vault: {}\n", list.join("; "));
    }
    let tasks = match board::tasks(cfg) {
        Ok(t) => t,
        Err(e) => {
            out += &format!("Tasks: can't be read ({e:#})\n");
            Vec::new()
        }
    };
    let mine = tasks
        .iter()
        .filter(|t| team::for_seat(cfg, t, seat))
        .count();
    let open = tasks.iter().filter(|t| t.status == Status::Open).count();
    out += &format!("Board: {open} open task(s), {mine} for you.");
    out
}
