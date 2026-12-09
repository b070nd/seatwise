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

/// The shapes a team commonly takes: org structures that are well described, mapped onto roles and the message, task
/// and manage edges between them. Each is a starting point; the graph can be changed freely afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One lead per discipline under a head; work across disciplines goes through the head.
    Functional,
    /// One lead per product or area, each owning it end to end (Amazon's single-threaded owners).
    Divisional,
    /// A lead who assigns and manages, and a team that reports back (hub and spoke).
    Chart,
    /// Steps in order, each handing on to the next; review can send work back.
    Chain,
    /// Team Topologies: stream-aligned teams use a platform as a service, an enabling team advises.
    Topologies,
    /// Squads take tasks from a product lead; chapters and guilds are topics, not a second boss.
    Matrix,
    /// Peers who message and hand work to each other.
    Cross,
}

impl Shape {
    pub const ALL: [Shape; 7] = [
        Shape::Functional,
        Shape::Divisional,
        Shape::Chart,
        Shape::Chain,
        Shape::Topologies,
        Shape::Matrix,
        Shape::Cross,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Functional => "functional",
            Shape::Divisional => "divisional",
            Shape::Chart => "hub",
            Shape::Chain => "pipeline",
            Shape::Topologies => "topologies",
            Shape::Matrix => "matrix",
            Shape::Cross => "flat",
        }
    }

    /// The name, or the one it had before (chart, chain, cross).
    pub fn parse(s: &str) -> Result<Self> {
        let s = match s {
            "chart" => "hub",
            "chain" => "pipeline",
            "cross" => "flat",
            s => s,
        };
        Self::ALL
            .into_iter()
            .find(|x| x.as_str() == s)
            .ok_or_else(|| {
                let all: Vec<&str> = Self::ALL.iter().map(|x| x.as_str()).collect();
                UserError::new(format!("no shape '{s}': {}", all.join(", "))).into()
            })
    }

    pub fn about(self) -> &'static str {
        match self {
            Shape::Functional => {
                "functional: a head, and one lead per discipline who hand work across through the head"
            }
            Shape::Divisional => {
                "divisional: a head, and one owner per product or area who runs it end to end"
            }
            Shape::Chart => {
                "hub and spoke: a lead who assigns and manages, and a team that reports back"
            }
            Shape::Chain => {
                "pipeline: each step hands its work on to the next, and review can send it back"
            }
            Shape::Topologies => {
                "team topologies: a stream-aligned team uses a platform as a service, an enabling team advises"
            }
            Shape::Matrix => {
                "matrix: squads take tasks from a product lead; chapters and guilds are topics"
            }
            Shape::Cross => "flat: peers who message and hand work to each other",
        }
    }

    /// The role names it starts with.
    pub fn roles(self) -> &'static [&'static str] {
        match self {
            Shape::Functional => &["head", "backend", "frontend", "qa"],
            Shape::Divisional => &["head", "product-a", "product-b"],
            Shape::Chart => &["lead", "team"],
            Shape::Chain => &["plan", "build", "review"],
            Shape::Topologies => &["lead", "stream", "platform", "enabling"],
            Shape::Matrix => &["lead", "squad-a", "squad-b"],
            Shape::Cross => &["frontend", "backend", "qa"],
        }
    }

    /// Whether the first role leads the others (and gets a seat of its own).
    pub fn led(self) -> bool {
        matches!(
            self,
            Shape::Functional
                | Shape::Divisional
                | Shape::Chart
                | Shape::Topologies
                | Shape::Matrix
        )
    }
}

fn rule(from: &str, to: &str, allow: &[Action]) -> Rule {
    Rule {
        from: from.into(),
        to: to.into(),
        allow: allow.to_vec(),
    }
}

/// What a role is told it is, by its place in the shape.
fn instructions(shape: Shape, names: &[&str], i: usize) -> String {
    let name = names[i];
    let others = |skip: usize| {
        names
            .iter()
            .skip(skip)
            .copied()
            .collect::<Vec<_>>()
            .join(", ")
    };
    match shape {
        Shape::Chart if i == 0 => format!(
            "You lead the team ({}). Split the work into tasks, hand them out with the `task` tool, and check what \
             comes back.",
            others(1)
        ),
        Shape::Chart => format!(
            "You are on the team. Take tasks from the board, and report to {} with the `message` tool when you are \
             stuck or done.",
            names[0]
        ),
        Shape::Functional if i == 0 => format!(
            "You head the disciplines ({}). Split work by discipline, hand each part to its lead with the `task` \
             tool, and join the parts up. Announce releases on #release.",
            others(1)
        ),
        Shape::Functional => format!(
            "You lead the {name} discipline. Do the {name} part of what {} hands you; work that belongs to another \
             discipline goes back to {} rather than straight across.",
            names[0], names[0]
        ),
        Shape::Divisional if i == 0 => format!(
            "You head the divisions ({}). Give each a goal, not steps, and stay out of the way; settle what two \
             divisions both need.",
            others(1)
        ),
        Shape::Divisional => format!(
            "You own {name} end to end: plan, build, test and ship it. Tell other divisions what you change that \
             touches them; ask {} when two divisions need the same thing.",
            names[0]
        ),
        Shape::Topologies if i == 0 => format!(
            "You lead the teams ({}). Hand work to the stream-aligned team; pause or redirect when needed.",
            others(1)
        ),
        Shape::Topologies => match i {
            1 => format!(
                "You are the stream-aligned team: you deliver the work end to end.{}{}",
                names.get(2).map(|p| format!(" Ask {p} for what the platform provides with the `task` tool, and follow #{p}-changes.")).unwrap_or_default(),
                names.get(3).map(|e| format!(" {e} can advise you; ask it.")).unwrap_or_default()
            ),
            2 => format!(
                "You are the platform: you provide a service the stream-aligned team uses with little talk. Take \
                 its tasks, and announce every change it should know about on #{name}-changes."
            ),
            3 => format!(
                "You are the enabling team: you help {} learn and unblock itself. Advise with the `message` tool; \
                 don't take its work over.",
                names[1]
            ),
            _ => "You are a further stream-aligned team: you deliver your part of the work end to end.".to_string(),
        },
        Shape::Matrix if i == 0 => format!(
            "You are the product lead: you decide what the squads ({}) build and hand them tasks. How it is built is \
             theirs, and their chapters'.",
            others(1)
        ),
        Shape::Matrix => format!(
            "You are squad {name}: take your tasks from {}. Share how you do things on #chapter (your discipline) \
             and #guild (anyone interested); those are conversations, not orders.",
            names[0]
        ),
        Shape::Cross => format!(
            "You are the {name} part of a team of peers ({}). Hand work that belongs to another part to it with \
             the `task` tool.",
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
    }
}

/// A shape filled with roles (in order) and their seats.
pub fn template(shape: Shape, roles: &[(String, Vec<String>)]) -> Blueprint {
    use Action::{Manage, Message, Task};
    let mut b = Blueprint::default();
    let names: Vec<&str> = roles.iter().map(|(n, _)| n.as_str()).collect();
    for (i, (name, seats)) in roles.iter().enumerate() {
        let instructions = instructions(shape, &names, i);
        let topics = match shape {
            Shape::Functional => vec!["release".to_string()],
            Shape::Topologies if i == 1 && names.len() > 2 => vec![format!("{}-changes", names[2])],
            Shape::Matrix if i > 0 => vec!["chapter".to_string(), "guild".to_string()],
            _ => Vec::new(),
        };
        b.roles.insert(
            name.clone(),
            Role {
                seats: seats.clone(),
                instructions: Some(instructions),
                topics,
                ..Role::default()
            },
        );
    }
    let lead = names[0];
    let rest = &names[1..];
    match shape {
        Shape::Chart => {
            b.rules.push(rule(lead, "*", &[Message, Task, Manage]));
            for team in rest {
                b.rules.push(rule(team, lead, &[Message]));
                b.rules.push(rule(team, team, &[Message]));
            }
        }
        Shape::Functional | Shape::Divisional | Shape::Matrix => {
            b.rules.push(rule(lead, "*", &[Message, Task, Manage]));
            for part in rest {
                // Parts talk to each other, and hand work around inside themselves; across parts it goes through
                // the lead (functional, divisional) or stays a conversation (matrix).
                b.rules.push(rule(part, "*", &[Message]));
                b.rules.push(rule(part, part, &[Message, Task]));
            }
            match shape {
                Shape::Functional => b.rules.push(rule("*", "#release", &[Message])),
                Shape::Matrix if !rest.is_empty() => {
                    b.rules.push(rule("*", "#chapter", &[Message]));
                    b.rules.push(rule("*", "#guild", &[Message]));
                }
                _ => {}
            }
        }
        Shape::Topologies => {
            // The lead manages; Team Topologies itself has no command line between teams.
            b.rules.push(rule(lead, "*", &[Message, Task, Manage]));
            for team in rest {
                b.rules.push(rule(team, lead, &[Message]));
            }
            if let (Some(stream), Some(platform)) = (names.get(1), names.get(2)) {
                // X-as-a-Service: the stream-aligned team asks, the platform announces its changes.
                b.rules.push(rule(stream, platform, &[Message, Task]));
                b.rules
                    .push(rule(platform, &format!("#{platform}-changes"), &[Message]));
            }
            if let (Some(stream), Some(enabling)) = (names.get(1), names.get(3)) {
                // Facilitating: advice both ways, no tasks.
                b.rules.push(rule(enabling, stream, &[Message]));
                b.rules.push(rule(stream, enabling, &[Message]));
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
    // Hub and spoke is the usual start for a team of agents.
    let hub = Shape::ALL
        .iter()
        .position(|s| *s == Shape::Chart)
        .unwrap_or(0)
        + 1;
    let shape = ask(&format!("{menu}\nWhich"), &hub.to_string())?;
    let shape = match shape.parse::<usize>() {
        Ok(n) if (1..=Shape::ALL.len()).contains(&n) => Shape::ALL[n - 1],
        _ => Shape::parse(&shape)?,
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
        s if s.led() && role == 0 => return vec![seats[0]],
        s if s.led() && seats.len() > 1 && roles > 1 => (&seats[1..], role - 1, roles - 1),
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
            text.contains("hub and spoke")
                && text.contains("topologies")
                && text.contains("Seats for 'team'"),
            "{text}"
        );
        // A chain, named and seated by hand.
        let b = wizard(
            &c,
            &mut "pipeline\nspec, code\nc\na, b\n".as_bytes(),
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
