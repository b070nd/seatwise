use super::super::model::{Action, Cmd, Control, Ctx, Field, Item, ItemId, Pane};
use super::super::widgets::{flag, lines};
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

    fn actions(&self, _c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        let run = Action::new('r', "run sentinel now", Cmd::Sentinel);
        let Some(ItemId::Setting(i)) = id else {
            return vec![run];
        };
        // The setting's row is its field: space or enter changes it there.
        vec![Action::new(' ', "change", Cmd::Field(*i)), run]
    }

    /// Every setting, in the order of the rows.
    fn fields(&self, c: &Ctx, _id: &ItemId) -> Vec<Field> {
        let cfg = c.cfg;
        let toggle = |label: &str, on: bool, key: &str| {
            Field::new(
                label,
                if on { "on" } else { "off" },
                Control::Toggle {
                    on,
                    cmd: set(&["sentinel"], key, Val::Bool(!on)),
                },
            )
        };
        let mut intervals: Vec<String> = INTERVALS.iter().map(|s| s.to_string()).collect();
        if !intervals.contains(&cfg.sentinel.interval) {
            intervals.push(cfg.sentinel.interval.clone());
        }
        vec![
            toggle("sentinel on start", cfg.sentinel.enabled, "enabled"),
            Field::choice(
                "sentinel interval",
                cfg.sentinel.interval.clone(),
                intervals.into_iter().map(|v| {
                    let cmd = set(&["sentinel"], "interval", Val::Str(v.clone()));
                    (v, cmd)
                }),
            ),
            toggle("notifications", cfg.sentinel.notify, "notify"),
            Field::choice(
                "presets apply",
                cfg.preset_apply.as_str(),
                [Apply::Session, Apply::Project].map(|a| {
                    (
                        a.as_str().to_string(),
                        set(&[], "preset_apply", Val::Str(a.as_str().into())),
                    )
                }),
            ),
            Field::choice(
                "enforcement",
                cfg.enforcement.as_str(),
                ["off", "warn", "strict"]
                    .map(|v| (v.to_string(), set(&[], "enforcement", Val::Str(v.into())))),
            ),
        ]
    }
}
