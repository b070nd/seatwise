use super::super::model::{Action, Cmd, Ctx, Item, ItemId, Pane};
use super::super::widgets::flag;
use crate::config::Agent;
use crate::intent::Intent;
use ratatui::text::Line;

pub struct Agents;

const AGENTS: [(Agent, &str); 2] = [
    (Agent::Claude, "Claude Code"),
    (Agent::Codex, "Codex (ChatGPT)"),
];

impl Pane for Agents {
    fn title(&self) -> &'static str {
        "Agents"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        AGENTS
            .iter()
            .map(|(a, label)| {
                let n = c.cfg.seats.iter().filter(|s| s.agent == *a).count();
                Item {
                    id: ItemId::Agent(*a),
                    line: Line::from(format!(
                        "{} {label:<16} {n} seat(s)",
                        flag(c.cfg.agents.on(*a))
                    )),
                }
            })
            .collect()
    }

    fn card(&self, _c: &Ctx, _id: &ItemId) -> Vec<Line<'static>> {
        vec![Line::from(
            "A turned-off agent's seats get no shell command and can't start.",
        )]
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let Some(ItemId::Agent(a)) = id else {
            return Vec::new();
        };
        let on = c.cfg.agents.on(*a);
        vec![Action::new(
            ' ',
            if on { "turn off" } else { "turn on" },
            Cmd::Do(Intent::AgentOn { agent: *a, on: !on }),
        )]
    }
}
