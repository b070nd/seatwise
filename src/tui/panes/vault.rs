use super::super::input::{Prompt, Then};
use super::super::model::{Action, Cmd, Control, Ctx, Drop, Field, Item, ItemId, Pane, Target};
use super::super::widgets::{bold, dim, dot, fact, hint, section};
use crate::intent::{Intent, Val};
use crate::vault::{Entry, Has, Kind};
use crate::view::{self, Health};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub struct Vault;

fn entry<'a>(c: &'a Ctx, id: &ItemId) -> Option<(&'a String, &'a Entry)> {
    match id {
        ItemId::Vault(n) => c.cfg.vault.get_key_value(n),
        _ => None,
    }
}

const FROM_SESSION: &str = "the vault is managed by a person, not from a session";

/// Grant to `to`, or take it back when it is granted to it by name.
fn toggle(name: &str, e: &Entry, to: &str, label: &str) -> (String, Cmd) {
    if e.grant.iter().any(|g| g == to) {
        (
            format!("− {label}"),
            Cmd::Do(Intent::Revoke {
                entry: name.into(),
                from: to.into(),
            }),
        )
    } else {
        (
            format!("+ {label}"),
            Cmd::Do(Intent::Grant {
                entry: name.into(),
                to: to.into(),
            }),
        )
    }
}

impl Pane for Vault {
    fn title(&self) -> &'static str {
        "Vault"
    }

    fn items(&self, c: &Ctx) -> Vec<Item> {
        c.cfg
            .vault
            .iter()
            .map(|(name, e)| {
                let seats: Vec<&str> = c
                    .cfg
                    .seats
                    .iter()
                    .filter(|s| crate::vault::granted(c.cfg, e, &s.name))
                    .map(|s| s.name.as_str())
                    .collect();
                let missing = seats
                    .iter()
                    .any(|s| c.snap.has(name, Some(s)) == Has::Missing);
                let health = if seats.is_empty() {
                    Health::Off
                } else if missing {
                    Health::Notice
                } else {
                    Health::Good
                };
                // KEY = value, as a table of variables shows it: a secret masked, a connector by its kind.
                let shown = match e.kind {
                    Kind::Secret => "••••••••".to_string(),
                    Kind::Placeholder => view::short_path(e.value.as_deref().unwrap_or("-"), 12),
                    Kind::Connector => "connector".to_string(),
                };
                let scoped = c
                    .cfg
                    .scopes
                    .iter()
                    .filter(|s| {
                        e.values.contains_key(&s.reference) || c.snap.scoped(name, &s.reference)
                    })
                    .count();
                Item {
                    id: ItemId::Vault(name.clone()),
                    line: Line::from(vec![
                        dot(health),
                        Span::styled(format!("{:<18}", view::short_path(name, 17)), bold()),
                        Span::styled(format!("{shown:<13}"), dim()),
                        Span::raw(format!("{} seat(s)", seats.len())),
                        Span::styled(
                            if scoped > 0 {
                                format!(" · {scoped} scope(s)")
                            } else {
                                String::new()
                            },
                            dim(),
                        ),
                    ]),
                }
            })
            .collect()
    }

    fn empty(&self, _c: &Ctx) -> Vec<Line<'static>> {
        vec![Line::from(
            "The vault is empty. n adds a placeholder, a secret or a connector.",
        )]
    }

    fn card(&self, c: &Ctx, id: &ItemId) -> Vec<Line<'static>> {
        let Some((name, e)) = entry(c, id) else {
            return Vec::new();
        };
        let mut out = vec![Line::from(Span::styled(name.clone(), bold()))];
        out.push(fact("kind", e.kind.as_str()));
        out.push(fact("note", e.note.clone().unwrap_or_else(|| "-".into())));
        out.push(fact(
            "granted",
            if e.grant.is_empty() {
                "nobody".into()
            } else {
                e.grant.join(", ")
            },
        ));
        match e.kind {
            Kind::Placeholder => out.push(fact(
                "shared",
                e.value.clone().unwrap_or_else(|| "-".into()),
            )),
            Kind::Secret => out.push(fact("shared", c.snap.has(name, None).as_str())),
            Kind::Connector => {
                if let Some(cmd) = &e.command {
                    out.push(fact("command", format!("{cmd} {}", e.args.join(" "))));
                }
                if let Some(u) = &e.url {
                    out.push(fact("url", u.clone()));
                }
                if !e.env.is_empty() {
                    out.push(fact(
                        "env",
                        e.env.keys().cloned().collect::<Vec<_>>().join(", "),
                    ));
                }
                if !e.headers.is_empty() {
                    out.push(fact(
                        "headers",
                        e.headers.keys().cloned().collect::<Vec<_>>().join(", "),
                    ));
                }
            }
        }
        if e.kind != Kind::Connector {
            out.push(fact(
                "export",
                if e.export {
                    "yes: in the sessions' environment"
                } else {
                    "no (e toggles)"
                },
            ));
        }
        out.push(Line::default());
        out.push(section("seats"));
        let mut any = false;
        for s in &c.cfg.seats {
            if !crate::vault::granted(c.cfg, e, &s.name) {
                continue;
            }
            any = true;
            let h = c.snap.has(name, Some(&s.name));
            let shown = match (e.kind, h) {
                (Kind::Placeholder, Has::Own) => format!(
                    "own: {}",
                    e.values.get(&s.name).cloned().unwrap_or_default()
                ),
                (_, h) => h.as_str().to_string(),
            };
            out.push(Line::from(vec![
                Span::raw(format!("  {:<12}", s.name)),
                Span::styled(
                    shown,
                    Style::new().fg(if matches!(h, Has::Missing | Has::Unreadable) {
                        Color::Yellow
                    } else {
                        Color::Reset
                    }),
                ),
            ]));
        }
        if !any {
            out.push(Line::from(
                "  none: drag it onto a seat or a role, or g grants it",
            ));
        }
        if e.kind != Kind::Connector {
            out.push(Line::default());
            out.push(section("values"));
            let revealed = c.revealed.filter(|(n, _)| n == name).map(|(_, v)| v);
            let shown = |label: &str, plain: Option<&String>| -> String {
                if let Some(v) = revealed.and_then(|v| v.iter().find(|(l, _)| l == label)) {
                    return v.1.clone();
                }
                match (e.kind, plain) {
                    (Kind::Placeholder, Some(v)) => v.clone(),
                    _ => "••••••••".into(),
                }
            };
            let mut rows: Vec<(String, Option<&String>)> = Vec::new();
            let shared = match e.kind {
                Kind::Placeholder => e.value.is_some(),
                _ => c.snap.has(name, None) == Has::Shared,
            };
            if shared {
                rows.push(("shared".into(), e.value.as_ref()));
            }
            for s in &c.cfg.seats {
                if e.values.contains_key(&s.name)
                    || (e.kind == Kind::Secret && c.snap.scoped(name, &s.name))
                {
                    rows.push((format!("seat '{}'", s.name), e.values.get(&s.name)));
                }
            }
            for sc in &c.cfg.scopes {
                if e.values.contains_key(&sc.reference) || c.snap.scoped(name, &sc.reference) {
                    rows.push((crate::vault::label(c.cfg, sc), e.values.get(&sc.reference)));
                }
            }
            if rows.is_empty() {
                out.push(Line::from(
                    "  none yet: s sets the shared one, p one for a scope",
                ));
            }
            for (label, plain) in &rows {
                out.push(Line::from(vec![
                    Span::raw(format!("  {label:<26}")),
                    Span::styled(shown(label, *plain), bold()),
                ]));
            }
            out.push(Line::default());
            out.push(hint(
                "  A scope is seat:project:environment (* for any); in a project the most specific value wins. \
                 v reveals secrets for a few seconds; seat vault pull writes a project's .env.local.",
            ));
        }
        out
    }

    fn actions(&self, c: &Ctx, id: Option<&ItemId>) -> Vec<Action> {
        if c.from_session {
            return "nsoxgepv"
                .chars()
                .map(|k| Action::refuse(k, FROM_SESSION))
                .collect();
        }
        let new = Action::new(
            'n',
            "new",
            Cmd::Ask(Prompt::new(
                "new entry: NAME and kind (placeholder, secret or connector)",
                String::new(),
                Then::VaultNew,
            )),
        );
        let Some((name, e)) = id.and_then(|id| entry(c, id)) else {
            return vec![new];
        };
        let name = name.clone();
        let grant = Action::new(
            'g',
            "grant…",
            Cmd::Ask(Prompt::new(
                format!("{name} granted to (seats, roles or *, comma-separated)"),
                e.grant.join(", "),
                Then::VaultGrant { name: name.clone() },
            )),
        );
        if e.kind == Kind::Connector {
            let why = "a connector has no value: it takes placeholders and secrets as ${NAME}";
            return vec![
                grant,
                new,
                Action::refuse('s', why),
                Action::refuse('o', why),
                Action::refuse('p', why),
                Action::refuse('v', why),
                Action::refuse('x', why),
                Action::refuse('e', why),
            ];
        }
        let scope = Action::new(
            'p',
            "for a scope…",
            Cmd::Ask(Prompt::new(
                format!("{name} for (seat:project:environment, * for any)"),
                String::new(),
                Then::VaultScope { name: name.clone() },
            )),
        );
        let reveal = Action::new('v', "reveal", Cmd::Reveal(name.clone()));
        let secret = e.kind == Kind::Secret;
        let remove = if secret {
            Cmd::Do(Intent::Secret {
                entry: name.clone(),
                seat: None,
                value: None,
            })
        } else {
            Cmd::Do(Intent::Vault {
                entry: name.clone(),
                key: "value".into(),
                seat: None,
                value: None,
            })
        };
        let mut set = Prompt::new(
            format!("shared value of {name}"),
            if secret {
                String::new()
            } else {
                e.value.clone().unwrap_or_default()
            },
            Then::VaultValue {
                name: name.clone(),
                seat: None,
            },
        );
        set.masked = secret;
        vec![
            Action::new('s', "set value", Cmd::Ask(set)),
            scope,
            reveal,
            grant,
            Action::new(
                'o',
                "a seat's own…",
                Cmd::Ask(Prompt::new(
                    format!("whose own value of {name} (seat)"),
                    String::new(),
                    Then::VaultSeat { name: name.clone() },
                )),
            ),
            Action::new('x', "remove value", remove),
            Action::new(
                'e',
                if e.export { "don't export" } else { "export" },
                Cmd::Do(Intent::Vault {
                    entry: name,
                    key: "export".into(),
                    seat: None,
                    value: (!e.export).then_some(Val::Bool(true)),
                }),
            ),
            new,
        ]
    }

    fn fields(&self, c: &Ctx, id: &ItemId) -> Vec<Field> {
        if c.from_session {
            return vec![Field::new(
                "vault",
                "",
                Control::Locked(FROM_SESSION.into()),
            )];
        }
        let Some((name, e)) = entry(c, id) else {
            return Vec::new();
        };
        let acts = self.actions(c, Some(id));
        let pick = |keys: &[char]| -> Vec<Action> {
            keys.iter()
                .filter_map(|k| acts.iter().find(|a| a.key == *k && !a.hidden).cloned())
                .collect()
        };
        let granted = if e.grant.is_empty() {
            "nobody".to_string()
        } else {
            e.grant.join(", ")
        };
        let mut out = vec![Field::new("kind", e.kind.as_str(), Control::Show)];
        if e.kind == Kind::Connector {
            out.push(Field::new(
                "granted",
                granted,
                Control::Buttons(pick(&['g'])),
            ));
            return out;
        }
        let value = match (&e.kind, &e.value) {
            // Whether the keychain holds it, as the card says; the value itself is never shown.
            (Kind::Secret, _) => c.snap.has(name, None).as_str().to_string(),
            (_, Some(v)) => v.clone(),
            (_, None) => "-".to_string(),
        };
        let export = pick(&['e']).into_iter().next();
        out.extend([
            Field::new("value", value, Control::Buttons(pick(&['s', 'x']))),
            Field::new(
                "own values",
                format!(
                    "{} seat(s)",
                    e.values.keys().filter(|k| !k.starts_with('#')).count()
                ),
                Control::Buttons(pick(&['o'])),
            ),
            Field::new(
                "scoped",
                format!(
                    "{} scope(s)",
                    c.cfg
                        .scopes
                        .iter()
                        .filter(|s| e.values.contains_key(&s.reference)
                            || c.snap.scoped(name, &s.reference))
                        .count()
                ),
                Control::Buttons(pick(&['p', 'v'])),
            ),
            Field::new("granted", granted, Control::Buttons(pick(&['g']))),
        ]);
        if let Some(a) = export {
            out.push(Field::new(
                "export",
                if e.export { "yes" } else { "no" },
                Control::Toggle {
                    on: e.export,
                    cmd: a.cmd,
                },
            ));
        }
        out
    }

    fn drops(&self, c: &Ctx, id: &ItemId) -> Vec<Drop> {
        let Some((name, e)) = entry(c, id) else {
            return Vec::new();
        };
        if c.from_session {
            return Vec::new();
        }
        let mut out = super::seat_drops(c, |s| Some(toggle(name, e, s, s)));
        out.extend(c.cfg.roles.keys().map(|r| {
            let (label, cmd) = toggle(name, e, r, &format!("role {r}"));
            Drop {
                target: Target::Role(r.clone()),
                label,
                cmd,
            }
        }));
        let (label, cmd) = toggle(name, e, "*", "everyone");
        out.push(Drop {
            target: Target::Everyone,
            label,
            cmd,
        });
        out
    }
}
