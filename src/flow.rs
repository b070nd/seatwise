//! How work moves through the team, as a Markov chain learned from the board.
//!
//! Every task is a step: it arrives at a role (from you, or from the step before it in a chain) and leaves to the next
//! step, or ends done, failed or cancelled. Counting those moves gives the chance of each handoff. With the ends as
//! absorbing states, the fundamental matrix N = (I − Q)⁻¹ gives how often a task visits each role, how many steps it
//! takes, and where it is likely to end. From that come the suggestions; nothing here changes anything.

use crate::board::{Status, Task};
use crate::config::Config;
use crate::intent::Intent;
use serde::Serialize;
use std::collections::BTreeMap;

/// Where work comes from: you, or a seat outside any chain.
pub const START: &str = "start";
pub const ENDS: [&str; 3] = ["done", "failed", "cancelled"];
/// Settled tasks a role needs before its odds are trusted for a suggestion.
pub const MIN_SETTLED: usize = 5;
/// Tasks the team needs before a role that got none of them is called idle.
pub const IDLE_AFTER: usize = 20;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub count: usize,
    /// The chance that work leaving `from` goes to `to`.
    pub p: f64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Node {
    pub name: String,
    /// A role in the config (on or off).
    pub role: bool,
    pub on: bool,
    /// Tasks that came to it.
    pub arrived: usize,
    /// Its tasks waiting or being worked on.
    pub open: usize,
    /// Seats that take its work now (on, not paused).
    pub seats: usize,
    pub done: usize,
    pub failed: usize,
    pub cancelled: usize,
    /// From here, the chance the work ends done, and failed. None: nothing has left it yet.
    pub p_done: Option<f64>,
    pub p_failed: Option<f64>,
    /// How often a started task comes here, on average.
    pub visits: Option<f64>,
    /// How long its finished tasks took, on average.
    pub mean_secs: Option<u64>,
}

impl Node {
    fn settled(&self) -> usize {
        self.done + self.failed + self.cancelled
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub text: String,
    /// What applying it does, when it is one change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
    #[serde(skip)]
    pub intent: Option<Intent>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Flow {
    pub tasks: usize,
    /// The roles (and other addresses work went to), in the order work reaches them.
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// The likeliest way through: each step's most likely next one, from the start to an end.
    pub path: Vec<(String, f64)>,
    /// Steps a started task takes before it ends, on average. None: no task has ended, or work only loops.
    pub steps: Option<f64>,
    /// The chance a started task ends done.
    pub p_done: Option<f64>,
    pub suggestions: Vec<Suggestion>,
}

impl Flow {
    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// The handoffs out of `name`, likeliest first.
    pub fn out_of(&self, name: &str) -> Vec<&Edge> {
        let mut v: Vec<&Edge> = self.edges.iter().filter(|e| e.from == name).collect();
        v.sort_by(|a, b| b.count.cmp(&a.count).then(a.to.cmp(&b.to)));
        v
    }
}

/// The address a task went to, as a node: a role, the first role of a seat named directly, or the address itself.
fn node_of(cfg: &Config, to: &str) -> String {
    if cfg.roles.contains_key(to) {
        return to.into();
    }
    match cfg.seat(to) {
        Some(s) => crate::team::roles_held(cfg, &s.name)
            .first()
            .map_or_else(|| s.name.clone(), |r| r.to_string()),
        None => to.into(),
    }
}

/// The chain the board's tasks make. `paused` names the seats that take no work now.
pub fn of(cfg: &Config, tasks: &[Task], paused: &[String]) -> Flow {
    let by_id: BTreeMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let has_child: std::collections::BTreeSet<&str> =
        tasks.iter().filter_map(|t| t.parent.as_deref()).collect();
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut secs: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for t in tasks {
        let here = node_of(cfg, &t.to);
        let from = t
            .parent
            .as_deref()
            .and_then(|p| by_id.get(p))
            .map_or_else(|| START.to_string(), |p| node_of(cfg, &p.to));
        *counts.entry((from, here.clone())).or_default() += 1;
        let n = nodes.entry(here.clone()).or_insert_with(|| Node {
            name: here.clone(),
            ..Node::default()
        });
        n.arrived += 1;
        match t.status {
            Status::Open | Status::Claimed => n.open += 1,
            Status::Done => n.done += 1,
            Status::Failed => n.failed += 1,
            Status::Cancelled => n.cancelled += 1,
        }
        let end = match t.status {
            Status::Done if has_child.contains(t.id.as_str()) => None,
            Status::Done => Some(ENDS[0]),
            Status::Failed => Some(ENDS[1]),
            Status::Cancelled => Some(ENDS[2]),
            _ => None,
        };
        if let Some(end) = end {
            *counts.entry((here.clone(), end.into())).or_default() += 1;
        }
        if matches!(t.status, Status::Done | Status::Failed) {
            secs.entry(here)
                .or_default()
                .push(t.updated.saturating_sub(t.at));
        }
    }
    // Every role is on the chart, even one no work reached.
    for name in cfg.roles.keys() {
        nodes.entry(name.clone()).or_insert_with(|| Node {
            name: name.clone(),
            ..Node::default()
        });
    }
    for n in nodes.values_mut() {
        n.role = cfg.roles.contains_key(&n.name);
        n.on = !n.role || crate::team::role_on(cfg, &n.name);
        n.seats = match cfg.roles.get(&n.name) {
            Some(r) if n.on => r
                .seats
                .iter()
                .filter_map(|s| cfg.seat(s))
                .filter(|s| s.enabled && !paused.contains(&s.name))
                .count(),
            Some(_) => 0,
            None => usize::from(cfg.seat(&n.name).is_some()),
        };
        n.mean_secs = secs
            .get(&n.name)
            .filter(|v| !v.is_empty())
            .map(|v| v.iter().sum::<u64>() / v.len() as u64);
    }
    let mut totals: BTreeMap<&str, usize> = BTreeMap::new();
    for ((from, _), c) in &counts {
        *totals.entry(from.as_str()).or_default() += c;
    }
    let edges: Vec<Edge> = counts
        .iter()
        .map(|((from, to), &count)| Edge {
            from: from.clone(),
            to: to.clone(),
            count,
            p: count as f64 / totals[from.as_str()] as f64,
        })
        .collect();

    // Transient states: the start, then every node. Q among them, R into the ends.
    let states: Vec<String> = std::iter::once(START.to_string())
        .chain(nodes.keys().cloned())
        .collect();
    let at = |name: &str| states.iter().position(|s| s == name);
    let n = states.len();
    let mut q = vec![vec![0.0; n]; n];
    let mut r = vec![[0.0; 3]; n];
    for e in &edges {
        let i = at(&e.from).expect("a known state");
        match ENDS.iter().position(|x| *x == e.to) {
            Some(k) => r[i][k] = e.p,
            None => q[i][at(&e.to).expect("a known state")] = e.p,
        }
    }
    let mut flow = Flow {
        tasks: tasks.len(),
        edges,
        ..Flow::default()
    };
    // Until some work has ended, there are no odds of how it ends.
    let ended = flow.edges.iter().any(|e| ENDS.contains(&e.to.as_str()));
    if let Some(fundamental) = inverse(
        &(0..n)
            .map(|i| (0..n).map(|j| f64::from(i == j) - q[i][j]).collect())
            .collect::<Vec<Vec<f64>>>(),
    ) {
        let absorbed =
            |i: usize, k: usize| (0..n).map(|j| fundamental[i][j] * r[j][k]).sum::<f64>();
        if ended && totals.contains_key(START) {
            flow.steps = Some((1..n).map(|j| fundamental[0][j]).sum());
            flow.p_done = Some(absorbed(0, 0));
        }
        for (name, node) in nodes.iter_mut() {
            let i = at(name).expect("a known state");
            if ended && totals.contains_key(name.as_str()) {
                node.p_done = Some(absorbed(i, 0));
                node.p_failed = Some(absorbed(i, 1));
            }
            if totals.contains_key(START) {
                node.visits = Some(fundamental[0][i]);
            }
        }
    }
    flow.path = likeliest(&flow, START);
    // In the order work reaches them: along the likeliest path, then by visits, then by name.
    let mut order: Vec<Node> = nodes.into_values().collect();
    let rank = |n: &Node| {
        flow.path
            .iter()
            .position(|(s, _)| *s == n.name)
            .unwrap_or(usize::MAX)
    };
    order.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then(b.visits.unwrap_or(0.0).total_cmp(&a.visits.unwrap_or(0.0)))
            .then(a.name.cmp(&b.name))
    });
    flow.nodes = order;
    flow.suggestions = suggest(&flow);
    flow
}

/// From `from`, each step's likeliest next one, until an end or a step seen already.
fn likeliest(flow: &Flow, from: &str) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let mut here = from.to_string();
    let mut seen = vec![here.clone()];
    while let Some(e) = flow.out_of(&here).first() {
        out.push((e.to.clone(), e.p));
        if ENDS.contains(&e.to.as_str()) || seen.contains(&e.to) {
            break;
        }
        seen.push(e.to.clone());
        here = e.to.clone();
    }
    out
}

/// Gauss–Jordan with partial pivoting. None: singular (work that only loops never ends).
fn inverse(m: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = m.len();
    let mut a: Vec<Vec<f64>> = m
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let mut r = row.clone();
            r.extend((0..n).map(|j| f64::from(i == j)));
            r
        })
        .collect();
    for c in 0..n {
        let p = (c..n).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
        if a[p][c].abs() < 1e-9 {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for v in a[c].iter_mut() {
            *v /= d;
        }
        for r in 0..n {
            if r != c {
                let f = a[r][c];
                if f != 0.0 {
                    for k in 0..2 * n {
                        a[r][k] -= f * a[c][k];
                    }
                }
            }
        }
    }
    Some(a.into_iter().map(|r| r[n..].to_vec()).collect())
}

fn pct(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

/// What the chain says could be better. Odds are only trusted with enough settled tasks.
fn suggest(flow: &Flow) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let say = |text: String| Suggestion {
        text,
        does: None,
        intent: None,
    };
    for n in &flow.nodes {
        let settled = n.settled();
        if settled >= MIN_SETTLED {
            let failed = n.failed as f64 / settled as f64;
            if failed >= 0.3 {
                out.push(say(format!(
                    "'{}' fails {} of its {settled} finished tasks: put a review step before it, or sharpen its \
                     instructions",
                    n.name,
                    pct(failed)
                )));
            }
            let cancelled = n.cancelled as f64 / settled as f64;
            if cancelled >= 0.3 {
                out.push(say(format!(
                    "{} of the work sent to '{}' is cancelled: check what goes there",
                    pct(cancelled),
                    n.name
                )));
            }
        }
        if n.open > 0 && n.seats == 0 && n.role {
            let intent = (!n.on).then(|| Intent::RoleOn {
                role: n.name.clone(),
                on: true,
            });
            out.push(Suggestion {
                text: format!(
                    "'{}' has {} task(s) waiting and no seat to take them: {}",
                    n.name,
                    n.open,
                    if n.on {
                        "resume or add a seat"
                    } else {
                        "turn it on"
                    }
                ),
                does: intent.as_ref().map(Intent::describe),
                intent,
            });
        } else if n.open >= 3 && n.open >= 2 * n.seats.max(1) {
            out.push(say(format!(
                "'{}' has {} tasks waiting for {} seat(s): add a seat to it",
                n.name, n.open, n.seats
            )));
        }
        if n.role && n.on && n.arrived == 0 && flow.tasks >= IDLE_AFTER {
            let intent = Intent::RoleOn {
                role: n.name.clone(),
                on: false,
            };
            out.push(Suggestion {
                text: format!(
                    "'{}' got none of the team's {} tasks: turn it off until it is needed",
                    n.name, flow.tasks
                ),
                does: Some(intent.describe()),
                intent: Some(intent),
            });
        }
    }
    for e in &flow.edges {
        if e.from < e.to
            && let Some(back) = flow.edges.iter().find(|b| b.from == e.to && b.to == e.from)
            && e.count >= 3
            && back.count >= 3
        {
            out.push(say(format!(
                "work goes back and forth between '{}' and '{}' ({} and {} times): settle which of them decides",
                e.from, e.to, e.count, back.count
            )));
        }
    }
    if flow.steps.is_none()
        && flow
            .edges
            .iter()
            .any(|e| ENDS.contains(&e.to.as_str()) || e.from != START)
    {
        out.push(say(
            "no work has ended yet, or it only loops: finished tasks make the odds".into(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::parse(
            "[[seat]]\nname = \"p\"\nconfig_dir = \"/tmp/f-p\"\n[[seat]]\nname = \"b\"\nconfig_dir = \"/tmp/f-b\"\n\
             [[seat]]\nname = \"r\"\nconfig_dir = \"/tmp/f-r\"\n\
             [role.plan]\nseats = [\"p\"]\n[role.build]\nseats = [\"b\"]\n[role.review]\nseats = [\"r\"]\n\
             [role.docs]\nseats = [\"r\"]\nenabled = false\n",
        )
        .unwrap()
    }

    fn task(id: &str, to: &str, parent: Option<&str>, status: Status) -> Task {
        Task {
            id: id.into(),
            from: "you".into(),
            to: to.into(),
            title: id.into(),
            body: String::new(),
            project: None,
            then: Vec::new(),
            parent: parent.map(Into::into),
            status,
            owner: None,
            held_by: Vec::new(),
            lost: None,
            result: None,
            remote: None,
            board: None,
            step_due: false,
            asked: false,
            told: None,
            at: 100,
            updated: 160,
        }
    }

    #[test]
    fn handoffs_make_a_chain_and_its_odds() {
        use Status::*;
        let c = cfg();
        // Four chains plan → build → review; one review sends it back to build, which then fails.
        let mut t = Vec::new();
        for i in 0..4 {
            let (p, b, r) = (format!("p{i}"), format!("b{i}"), format!("r{i}"));
            t.push(task(&p, "plan", None, Done));
            t.push(task(&b, "build", Some(&p), Done));
            t.push(task(&r, "review", Some(&b), Done));
        }
        t.push(task("b9", "b", Some("r3"), Failed)); // to the seat: its role
        t.push(task("x", "review", None, Open));
        let f = of(&c, &t, &[]);
        assert_eq!(f.tasks, 14);
        let p = |a: &str, b: &str| {
            f.edges
                .iter()
                .find(|e| e.from == a && e.to == b)
                .map(|e| e.p)
        };
        assert_eq!(p(START, "plan"), Some(0.8));
        assert_eq!(p(START, "review"), Some(0.2));
        assert_eq!(p("plan", "build"), Some(1.0));
        assert_eq!(p("build", "review"), Some(0.8));
        assert_eq!(p("build", "failed"), Some(0.2));
        assert_eq!(p("review", "done"), Some(0.75));
        assert_eq!(p("review", "build"), Some(0.25));
        let names: Vec<&str> = f.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            names,
            ["plan", "build", "review", "docs"],
            "in the order work reaches them"
        );
        assert_eq!(
            f.path.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(),
            ["plan", "build", "review", "done"]
        );
        // From build: review (0.8) then done (0.75) or back to build (0.25).
        // p_done(build) = 0.8 · (0.75 + 0.25 · p_done(build)) ⇒ 0.6 / 0.8 = 0.75.
        let build = f.node("build").unwrap();
        assert!((build.p_done.unwrap() - 0.75).abs() < 1e-9, "{build:?}");
        assert!((build.p_failed.unwrap() - 0.25).abs() < 1e-9);
        assert!(f.p_done.unwrap() > 0.0 && f.steps.unwrap() > 2.0, "{f:?}");
        assert_eq!(build.mean_secs, Some(60));
        let review = f.node("review").unwrap();
        assert_eq!((review.open, review.seats), (1, 1));
        let docs = f.node("docs").unwrap();
        assert!(docs.role && !docs.on && docs.arrived == 0);
        assert!(
            f.suggestions.is_empty(),
            "too few tasks for any: {:?}",
            f.suggestions
        );
    }

    #[test]
    fn the_odds_turn_into_suggestions() {
        use Status::*;
        let mut c = cfg();
        let mut t = Vec::new();
        for i in 0..6 {
            t.push(task(
                &format!("f{i}"),
                "build",
                None,
                if i < 3 { Failed } else { Done },
            ));
        }
        for i in 0..3 {
            t.push(task(&format!("w{i}"), "docs", None, Open));
        }
        for i in 0..4 {
            let a = format!("a{i}");
            t.push(task(&a, "plan", None, Done));
            t.push(task(&format!("c{i}"), "review", Some(&a), Done));
            t.push(task(&format!("d{i}"), "plan", Some(&format!("c{i}")), Done));
        }
        for i in 0..3 {
            t.push(task(&format!("o{i}"), "build", None, Open));
        }
        let f = of(&c, &t, &["b".into()]);
        let all: Vec<&str> = f.suggestions.iter().map(|s| s.text.as_str()).collect();
        let has = |x: &str| all.iter().any(|s| s.contains(x));
        assert!(has("'build' fails 50%"), "{all:?}");
        assert!(
            has("'docs' has 3 task(s) waiting and no seat to take them: turn it on"),
            "{all:?}"
        );
        assert!(
            has("'build' has 3 task(s) waiting and no seat to take them: resume or add a seat"),
            "{all:?}"
        );
        assert!(has("back and forth between 'plan' and 'review'"), "{all:?}");
        let on = f
            .suggestions
            .iter()
            .find(|s| s.text.contains("'docs'"))
            .unwrap();
        assert_eq!(
            on.intent,
            Some(Intent::RoleOn {
                role: "docs".into(),
                on: true
            })
        );
        // A role no work reached, in a busy team.
        c.roles.insert(
            "ops".into(),
            crate::team::Role {
                seats: vec!["p".into()],
                ..crate::team::Role::default()
            },
        );
        let f = of(&c, &t, &[]);
        let idle = f
            .suggestions
            .iter()
            .find(|s| s.text.contains("'ops' got none"))
            .unwrap();
        assert_eq!(idle.does.as_deref(), Some("turn role 'ops' off"));
    }

    #[test]
    fn work_that_only_loops_has_no_odds_of_ending() {
        let f = of(
            &cfg(),
            &[
                task("a", "plan", None, Status::Done),
                task("b", "build", Some("a"), Status::Done),
                task("c", "plan", Some("b"), Status::Open),
            ],
            &[],
        );
        // plan → build → plan, each certain: nothing ever ends.
        assert!(f.steps.is_none() && f.node("build").unwrap().p_done.is_none());
        assert_eq!(f.node("plan").unwrap().open, 1);
        assert!(f.suggestions.iter().any(|s| s.text.contains("only loops")));
        let inv = inverse(&[vec![1.0, -1.0], vec![-1.0, 1.0]]);
        assert!(inv.is_none(), "a closed loop is singular");
    }
}
