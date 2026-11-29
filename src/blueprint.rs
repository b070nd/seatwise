//! Setting up a team in one go: a blueprint of roles and rules, from a template the wizard fills in, or drafted by an
//! agent from a description. Nothing is written until the person says yes; the change is staged as one intent.

use crate::config::Config;
use crate::error::UserError;
use crate::team::{Action, Role, Rule};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};

/// New roles and the rules between them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Blueprint {
    #[serde(rename = "role", default)]
    pub roles: BTreeMap<String, Role>,
    #[serde(rename = "rule", default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
}

/// The shapes a team commonly takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A lead who assigns and manages, and a team that reports back.
    Chart,
    /// Peers who message and hand work to each other.
    Cross,
    /// Steps in order, each handing on to the next.
    Chain,
}

impl Shape {
    pub const ALL: [Shape; 3] = [Shape::Chart, Shape::Cross, Shape::Chain];

    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Chart => "chart",
            Shape::Cross => "cross",
            Shape::Chain => "chain",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|x| x.as_str() == s)
            .ok_or_else(|| UserError::new(format!("no shape '{s}': chart, cross or chain")).into())
    }

    pub fn about(self) -> &'static str {
        match self {
            Shape::Chart => {
                "org chart: a lead who assigns and manages, and a team that reports back"
            }
            Shape::Cross => "cross-functional: peers who message and hand work to each other",
            Shape::Chain => "chain of experts: each step hands its work on to the next",
        }
    }

    /// The role names it starts with.
    pub fn roles(self) -> &'static [&'static str] {
        match self {
            Shape::Chart => &["lead", "team"],
            Shape::Cross => &["frontend", "backend", "qa"],
            Shape::Chain => &["plan", "build", "review"],
        }
    }
}

fn rule(from: &str, to: &str, allow: &[Action]) -> Rule {
    Rule {
        from: from.into(),
        to: to.into(),
        allow: allow.to_vec(),
    }
}

/// A shape filled with roles (in order) and their seats.
pub fn template(shape: Shape, roles: &[(String, Vec<String>)]) -> Blueprint {
    use Action::{Manage, Message, Task};
    let mut b = Blueprint::default();
    let names: Vec<&str> = roles.iter().map(|(n, _)| n.as_str()).collect();
    for (i, (name, seats)) in roles.iter().enumerate() {
        let instructions = match shape {
            Shape::Chart if i == 0 => format!(
                "You lead the team ({}). Split the work into tasks, hand them out with the `task` tool, and check what \
                 comes back.",
                names[1..].join(", ")
            ),
            Shape::Chart => format!(
                "You are on the team. Take tasks from the board, and report to {} with the `message` tool when you are \
                 stuck or done.",
                names[0]
            ),
            Shape::Cross => format!(
                "You are the {name} part of a cross-functional team ({}). Hand work that belongs to another part to it \
                 with the `task` tool.",
                names.join(", ")
            ),
            Shape::Chain => match names.get(i + 1) {
                Some(next) => format!(
                    "You are step {} of {} ({}). Finish your step, then hand the result on to {next} with the `task` \
                     tool.",
                    i + 1,
                    names.len(),
                    names.join(" → ")
                ),
                None => format!(
                    "You are the last step ({}). Check the work; send it back to the step that should fix it, or finish \
                     the task.",
                    names.join(" → ")
                ),
            },
        };
        b.roles.insert(
            name.clone(),
            Role {
                seats: seats.clone(),
                instructions: Some(instructions),
                ..Role::default()
            },
        );
    }
    match shape {
        Shape::Chart => {
            b.rules.push(rule(names[0], "*", &[Message, Task, Manage]));
            for team in &names[1..] {
                b.rules.push(rule(team, names[0], &[Message]));
                b.rules.push(rule(team, team, &[Message]));
            }
        }
        Shape::Cross => b.rules.push(rule("*", "*", &[Message, Task])),
        Shape::Chain => {
            for w in names.windows(2) {
                b.rules.push(rule(w[0], w[1], &[Message, Task]));
                b.rules.push(rule(w[1], w[0], &[Message, Task]));
            }
        }
    }
    b
}

impl Blueprint {
    /// Refuse anything the config wouldn't take, and roles that exist already.
    pub fn check(&self, cfg: &Config) -> Result<()> {
        if self.roles.is_empty() {
            bail!(UserError::new("the blueprint has no roles"));
        }
        for (name, r) in &self.roles {
            if cfg.roles.contains_key(name) {
                bail!(
                    UserError::new(format!("role '{name}' exists already"))
                        .resolution("Pick other names, or change the existing role in the config")
                );
            }
            if r.seats.is_empty() {
                bail!(UserError::new(format!("role '{name}' has no seats")));
            }
        }
        let mut next = cfg.clone();
        next.roles.extend(self.roles.clone());
        next.rules.extend(self.rules.clone());
        crate::team::validate(&next).map_err(|e| UserError::new(format!("{e:#}")).into())
    }

    /// As it would read in the config.
    pub fn toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }
}

/// What an agent may put in a draft: seats, instructions, topics and rules, nothing else (no sandbox, sources or
/// switches).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    roles: BTreeMap<String, DraftRole>,
    #[serde(default)]
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftRole {
    seats: Vec<String>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
}

/// The last JSON object in an agent's answer, as a blueprint.
pub fn from_answer(text: &str) -> Result<Blueprint> {
    let end = text
        .rfind('}')
        .context("the agent's answer holds no JSON object")?;
    let mut depth = 0usize;
    let mut start = None;
    for (i, c) in text[..=end].char_indices().rev() {
        match c {
            '}' => depth += 1,
            '{' => {
                depth -= 1;
                if depth == 0 {
                    start = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let start = start.context("the agent's answer holds no whole JSON object")?;
    let d: Draft = serde_json::from_str(&text[start..=end])
        .context("the agent's draft isn't the asked-for JSON")?;
    Ok(Blueprint {
        roles: d
            .roles
            .into_iter()
            .map(|(n, r)| {
                (
                    n,
                    Role {
                        seats: r.seats,
                        instructions: r.instructions.filter(|i| !i.trim().is_empty()),
                        topics: r.topics,
                        ..Role::default()
                    },
                )
            })
            .collect(),
        rules: d.rules,
    })
}

/// What the agent is asked: the description, the seats to use, and the format of the answer.
pub fn prompt(cfg: &Config, description: &str) -> String {
    let seats: Vec<String> = cfg
        .seats
        .iter()
        .filter(|s| s.enabled)
        .map(|s| format!("{} ({})", s.name, s.agent.as_str()))
        .collect();
    let taken: Vec<&str> = cfg.roles.keys().map(String::as_str).collect();
    format!(
        "Design a team of agent seats for seatwise. Answer with one JSON object and nothing after it.\n\n\
         The team: {description}\n\n\
         Seats you may use: {}.{}\n\n\
         Common shapes: an org chart (a lead who assigns and manages, a team that reports back), a cross-functional \
         team (peers handing work to each other), a chain of experts (each step hands on to the next).\n\n\
         Format: {{\"roles\": {{\"<role>\": {{\"seats\": [\"<seat>\"], \"instructions\": \"<what a seat in the role is \
         told>\", \"topics\": []}}}}, \"rules\": [{{\"from\": \"<role, seat or *>\", \"to\": \"<role, seat, #topic or \
         *>\", \"allow\": [\"message\", \"task\", \"manage\"]}}]}}\n\
         Role names use letters, digits, - and _. Nothing is allowed without a rule: give each role the rules it needs \
         and no more. `manage` (pause seats, cancel their tasks) only for a lead.",
        seats.join(", "),
        if taken.is_empty() {
            String::new()
        } else {
            format!(
                " Roles that exist already (don't reuse the names): {}.",
                taken.join(", ")
            )
        }
    )
}

/// Have the seat's agent draft a team from the description: its CLI runs once, without tools that change anything,
/// in a folder of the seat, and its answer is parsed and checked (`from_answer`, then `Blueprint::check`).
pub fn draft(
    cfg: &Config,
    seat: &crate::config::Seat,
    description: &str,
    exe: &std::path::Path,
) -> Result<Blueprint> {
    let dir = seat
        .home()
        .or_else(|| cfg.folders_of(&seat.name).into_iter().find(|p| p.is_dir()))
        .ok_or_else(|| {
            UserError::new(format!("seat '{}' has no folder to run in", seat.name))
                .resolution(format!("Give it one: seat link <folder> {}", seat.name))
        })?;
    let ask = prompt(cfg, description);
    let mut args: Vec<String> = vec!["run".into(), seat.name.clone(), "--".into()];
    match seat.agent {
        crate::config::Agent::Claude => args.extend([
            "-p".into(),
            ask,
            "--disallowedTools".into(),
            "Bash".into(),
            "Edit".into(),
            "Write".into(),
            "NotebookEdit".into(),
        ]),
        crate::config::Agent::Codex => {
            args.extend(["exec".into(), "--sandbox".into(), "read-only".into(), ask])
        }
    }
    let out = std::process::Command::new(exe)
        .args(&args)
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .with_context(|| format!("starting seat '{}'", seat.name))?;
    if !out.status.success() {
        bail!(
            UserError::new(format!(
                "seat '{}' couldn't draft the team (exit {})",
                seat.name,
                out.status.code().unwrap_or(-1)
            ))
            .resolution("Try a shape instead: seat team init --shape chart|cross|chain")
        );
    }
    from_answer(&String::from_utf8_lossy(&out.stdout))
}

/// Ask the questions on `input`/`out` and fill a template. An empty answer takes the default shown.
pub fn wizard(cfg: &Config, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<Blueprint> {
    let mut ask = |q: &str, default: &str| -> Result<String> {
        write!(out, "{q} [{default}]: ")?;
        out.flush()?;
        let mut line = String::new();
        input.read_line(&mut line)?;
        let line = line.trim();
        Ok(if line.is_empty() { default } else { line }.to_string())
    };
    let seats: Vec<&str> = cfg
        .seats
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.as_str())
        .collect();
    if seats.is_empty() {
        bail!(
            UserError::new("no enabled seats to put in a team")
                .resolution("Add one: seat add <name>")
        );
    }
    let mut menu = String::from("Shape:");
    for (i, s) in Shape::ALL.iter().enumerate() {
        menu += &format!("\n  {}) {}", i + 1, s.about());
    }
    let shape = ask(&format!("{menu}\nWhich"), "1")?;
    let shape = match shape.as_str() {
        "1" => Shape::Chart,
        "2" => Shape::Cross,
        "3" => Shape::Chain,
        s => Shape::parse(s)?,
    };
    let names = ask("Roles, in order", &shape.roles().join(", "))?;
    let names: Vec<String> = names
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    let mut roles = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let default = default_seats(shape, &seats, i, names.len()).join(", ");
        let picked = ask(
            &format!("Seats for '{name}' (of {})", seats.join(", ")),
            &default,
        )?;
        roles.push((
            name.clone(),
            picked
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        ));
    }
    Ok(template(shape, &roles))
}

/// The seats a role starts with: in an org chart the lead gets the first seat and the rest are dealt to the other
/// roles; otherwise all are dealt round in order. A role left with none shares one.
pub fn default_seats<'a>(
    shape: Shape,
    seats: &[&'a str],
    role: usize,
    roles: usize,
) -> Vec<&'a str> {
    if seats.is_empty() || roles == 0 {
        return Vec::new();
    }
    let (pool, slot, slots) = match shape {
        Shape::Chart if role == 0 => return vec![seats[0]],
        Shape::Chart if seats.len() > 1 => (&seats[1..], role - 1, roles - 1),
        _ => (seats, role, roles),
    };
    let mine: Vec<&str> = pool
        .iter()
        .enumerate()
        .filter(|(i, _)| i % slots == slot)
        .map(|(_, s)| *s)
        .collect();
    if mine.is_empty() {
        vec![pool[slot % pool.len()]]
    } else {
        mine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::parse(
            "[[seat]]\nname = \"a\"\nconfig_dir = \"/tmp/b-a\"\n[[seat]]\nname = \"b\"\nconfig_dir = \"/tmp/b-b\"\n\
             [[seat]]\nname = \"c\"\nconfig_dir = \"/tmp/b-c\"\n",
        )
        .unwrap()
    }

    #[test]
    fn the_wizard_takes_defaults_and_answers() {
        let c = cfg();
        let mut out = Vec::new();
        let b = wizard(&c, &mut "\n\n\n\n".as_bytes(), &mut out).unwrap();
        assert_eq!(b.roles["lead"].seats, ["a"]);
        assert_eq!(b.roles["team"].seats, ["b", "c"]);
        assert!(
            b.rules
                .iter()
                .any(|r| r.from == "lead" && r.allow.contains(&Action::Manage))
        );
        b.check(&c).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("org chart") && text.contains("Seats for 'team'"),
            "{text}"
        );
        // A chain, named and seated by hand.
        let b = wizard(
            &c,
            &mut "3\nspec, code\nc\na, b\n".as_bytes(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(b.roles.keys().collect::<Vec<_>>(), ["code", "spec"]);
        assert_eq!(b.roles["spec"].seats, ["c"]);
        assert!(
            b.roles["spec"]
                .instructions
                .as_deref()
                .unwrap()
                .contains("hand the result on to code")
        );
        assert!(
            b.rules
                .iter()
                .any(|r| r.from == "spec" && r.to == "code" && r.allow.contains(&Action::Task))
        );
        b.check(&c).unwrap();
    }

    #[test]
    fn a_draft_is_checked_and_holds_only_what_an_agent_may_set() {
        let c = cfg();
        let answer = "Here it is:\n```json\n{\"roles\": {\"lead\": {\"seats\": [\"a\"], \"instructions\": \"Lead.\"}, \
             \"dev\": {\"seats\": [\"b\", \"c\"]}}, \"rules\": [{\"from\": \"lead\", \"to\": \"dev\", \"allow\": [\"task\"]}]}\n```";
        let b = from_answer(answer).unwrap();
        assert_eq!(b.roles["dev"].seats, ["b", "c"]);
        assert!(b.roles["dev"].enabled);
        b.check(&c).unwrap();
        // A sandbox, a source or a switch isn't the agent's to set.
        assert!(
            from_answer("{\"roles\": {\"x\": {\"seats\": [\"a\"], \"sandbox\": \"full\"}}}")
                .is_err()
        );
        assert!(from_answer("no json").is_err());
        // Unknown seats, taken names and empty roles are refused.
        let bad = from_answer("{\"roles\": {\"x\": {\"seats\": [\"nobody\"]}}}").unwrap();
        assert!(bad.check(&c).is_err());
        let mut taken = c.clone();
        taken.roles.insert(
            "lead".into(),
            Role {
                seats: vec!["a".into()],
                ..Role::default()
            },
        );
        assert!(
            b.check(&taken)
                .unwrap_err()
                .to_string()
                .contains("exists already")
        );
        assert!(prompt(&taken, "two devs").contains("don't reuse the names): lead"));
    }

    #[test]
    fn seats_are_dealt_to_roles() {
        let s = ["a", "b", "c", "d"];
        assert_eq!(default_seats(Shape::Chart, &s, 0, 2), ["a"]);
        assert_eq!(default_seats(Shape::Chart, &s, 1, 2), ["b", "c", "d"]);
        assert_eq!(default_seats(Shape::Chain, &s, 1, 3), ["b"]);
        assert_eq!(default_seats(Shape::Chain, &s, 0, 3), ["a", "d"]);
        assert_eq!(
            default_seats(Shape::Cross, &["a"], 2, 3),
            ["a"],
            "too few seats: they share"
        );
    }
}
