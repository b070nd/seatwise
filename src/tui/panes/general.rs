use super::super::model::{Action, Cmd, Ctx, Item, ItemId, Pane};
use super::super::widgets::{cycle, flag, lines};
use crate::config::Apply;
use crate::intent::{Intent, Val};
use ratatui::text::Line;

pub struct General;

const INTERVALS: [&str; 5] = ["1h", "6h", "12h", "24h", "7d"];

fn set(table: &[&str], key: &str, value: Val) -> Cmd {
    Cmd::Do(Intent::Set {
        table: table.iter().map(|s| s.to_string()).collect(),
        key: key.into(),
        value: Some(value),
    })
}

impl Pane for General {
    fn title(&self) -> &'static str {
        "General"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        let cfg = c.cfg;
        [
            format!("{} sentinel checks on start", flag(cfg.sentinel.enabled)),
            format!("  sentinel interval: {}", cfg.sentinel.interval),
            format!(
                "{} sentinel desktop notifications",
                flag(cfg.sentinel.notify)
            ),
            format!("  presets apply by default: {}", cfg.preset_apply.as_str()),
            format!("  enforcement (global): {}", cfg.enforcement.as_str()),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, text)| Item {
            id: ItemId::Setting(i),
            line: Line::from(text),
        })
        .collect()
    }

    fn card(&self, c: &Ctx, _id: &ItemId) -> Vec<Line<'static>> {
        lines(
            &c.snap
                .report
                .clone()
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| "No sentinel findings recorded. Press r to run it.".into()),
        )
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let cfg = c.cfg;
        let run = Action::new('r', "run sentinel now", Cmd::Sentinel);
        let Some(ItemId::Setting(i)) = id else {
            return vec![run];
        };
        let change = match i {
            0 => set(&["sentinel"], "enabled", Val::Bool(!cfg.sentinel.enabled)),
            1 => set(
                &["sentinel"],
                "interval",
                Val::Str(cycle(&INTERVALS, &cfg.sentinel.interval).into()),
            ),
            2 => set(&["sentinel"], "notify", Val::Bool(!cfg.sentinel.notify)),
            3 => set(
                &[],
                "preset_apply",
                Val::Str(
                    if cfg.preset_apply == Apply::Session {
                        "project"
                    } else {
                        "session"
                    }
                    .into(),
                ),
            ),
            _ => set(
                &[],
                "enforcement",
                Val::Str(cycle(&["off", "warn", "strict"], cfg.enforcement.as_str()).into()),
            ),
        };
        vec![Action::new(' ', "change", change), run]
    }
}
