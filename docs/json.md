# JSON output and the orchestrator contract

[← docs](README.md) · [README](../README.md)

Tools that start agent sessions themselves (orchestrators, IDEs, CI jobs, agent frameworks) can ask
seatwise which seat a folder belongs to before they start `claude` or `codex`, and read the state of every seat.

## Commands

| Command | Answers |
|---|---|
| `seat owner [path] --json` | Who owns a folder, and which seat `seat run auto` would start there |
| `seat sumup --json` | Where things stand: what waits, what runs, and what doctor, the sentinel and usage last found |
| `seat list --json` | Every seat: agent, config folder, sign-in and identity state, enforcement, hooks, folders |
| `seat ps --json` | The agent sessions running now, by seat |
| `seat sessions [seat] --json` | The Claude Code sessions of the seats: id, seat, folder, last change (for a person only) |
| `seat explain [path] --json` | What a session in a folder would run with: group, preset, settings layers, effective values |
| `seat doctor --json` | The findings of `seat doctor`; the exit code is the same as without `--json` |
| `seat check [seat] [--login] --json` | One seat's checks for the current folder; the exit code is the same as without `--json` |
| `seat clean --json` | What builds up around the seats, by size, and which flag would move each item |
| `seat clean --project <dir> --json` | What pruning a project's allow list would drop and keep |
| `seat clean --keychain --json` | Claude Code's login items in the macOS keychain, by name, and whose each is |
| `seat team --json` | The team: each member's roles, state (`live`, `paused`, `offline`), status, note, last beat, sessions, unread mail, waiting tasks and sandbox level; the number of pending requests |
| `seat team tasks --json` | The task board (`--all` includes finished tasks): id, from, to, title, body, project, then, parent, status, owner, held_by (the processes a claim rests on), lost (the seat that may claim it again after they were gone), result, times |
| `seat team chart --json` | The org chart as a Markov chain: `team_on`, and `flow` with `tasks`, `nodes` (name, role, on, arrived, open, seats, done, failed, cancelled, p_done, p_failed, visits, mean_secs; in the order work reaches them), `edges` (from, to, count, p), `path` (the likeliest way: [step, p] pairs), `steps`, `p_done`, `suggestions` (text, does). Odds are null until some work has ended |
| `seat team requests --json` | The seats' requests (`--all` includes decided ones): id, seat, kind, name, why, status, reason, times |
| `seat command list --json` | The shell commands: `commands`, each with name, seat (its main name, or `auto`), source (`claude`, `seat`, `alias`, `desktop`, `custom`), desktop, with, home, args, description and enabled (off ones are listed but not defined) |
| `seat handoff list --json`, `seat handoff status --json` | Every handoff (inside a seat's session: that seat's) |
| `seat handoff status <id> --json` | One handoff |
| `seat vault list --json` | The vault entries: name, kind, grant, export, and per granted seat whether it has its own value, the shared one or none (never a value) |

`seat show <seat> --json` and `seat projects --json` exist too. They are older and carry no `schema` field yet.

## Stability

- From 1.0 on, `owner`, `list`, `ps`, `doctor` and `check` stay within `"schema": 1` through every 1.x
  ([Stability](stability.md)). The other documents can move to a new schema number in a minor release.
- Every document is one JSON object on stdout with `"schema": 1`.
- Within a schema version, fields are only added. Renaming or removing a field, or changing what it means, raises the
  version. Ignore fields and values you don't know.
- Notes and warnings go to stderr, so stdout stays one document.
- Account identifiers (org UUIDs and names, emails, account ids) are never part of these documents. The usual
  redaction applies on top, for an agent or when output isn't a terminal.
- Paths are absolute.

## Documents

`seat owner --json`:

```json
{
  "schema": 1,
  "path": "/home/me/work/api",
  "kind": "seat",
  "owner": "work",
  "run_seat": "work",
  "run_agent": "claude",
  "enforcement": "strict"
}
```

- `kind` is `seat`, `any` (a shared start folder), `none` (closed to every seat) or `unassigned`.
- `owner` is the seat's name when `kind` is `seat`, else `null`.
- `run_seat` is the seat `seat run auto` picks here without asking. Its start can still be refused, by the seat's own
  guard or for its account: `seat run --dry-run auto` tells. It is `null` when seatwise would ask on a
  terminal or refuse: a shared folder, a disabled owner, or an unassigned folder without `default_seat` or under
  `strict`.

`seat sumup --json`: `{"schema": 1, ...}` with

- `seat`: the seat whose view this is, inside its session; `null` for a person, who sees everything.
- `handoffs`: those still open, each as in `seat handoff list --json`.
- `tasks`: `waiting`, `running` and `failed`, each a list of tasks as in `seat team tasks --json`.
- `requests`: the pending ones, as in `seat team requests --json`.
- `unreadable`: how many task or request files can't be read; what they hold is in neither list.
- `sessions`: `seat` and `count` per seat with a running session; `null` when the process list couldn't be read.
- `doctor`: `errors`, `warnings` and `at` (seconds since 1970) of the last look; `null` when there was none since the
  config, seatwise or a seat's account changed.
- `sentinel`: `findings` (suggestions in the saved report) and `at`; `null` when no report was saved.
- `usage`: seats near a limit by a remembered reading: `seat`, `window` (`five_hour`, `seven_day`, ...), `percent`
  and `resets_at` (or `null`).

`seat list --json`: `{"schema": 1, "seats": [...]}`. Each seat has:

- `name`, `aliases`, `agent` (`claude` or `codex`), `enabled`, `config_dir`.
- `signed_in`, `identity` (`ok`, `wrong`, `unpinned`, `signed_out`, `logged_out`, `unknown` when the file that records the account can't be read), `pinned`, `plan`.
- `desktop_account`: whether the desktop app is on the command line's account (`same`, `different`, `unknown`), `null`
  when the seat has no desktop app data.
- `desktop_account_seen`: when the app last said so, in seconds since 1970 (UTC), or `null` when that isn't known.
- `enforcement` (`off`, `warn`, `strict`), `guard_configured` (enforcement is on and the hooks are current; not that they were seen working in a session).
- `hooks` (`current`, `missing`, `outdated`, `unknown` when the settings file can't be read), `hook_contract` (the contract its installed hooks were written for, or
  `null`).
- `link`, `profile`, `folders`.

`seat ps --json`: `{"schema": 1, "sessions": [{"seat", "pid", "minutes", "preset", "cwd"}]}`. `seat` is the seat
name, or the config folder in parentheses when a session runs outside any seat. It is `(unknown)` when the
session's environment can't be read, and `(another user)` when that session is another user's.

`seat explain --json`: `seat`, `agent`, `project`, and for Claude Code seats `group`, `preset`, `preset_note`,
`apply`, `sources`, `fingerprint` (the same as `SEATWISE_PRESET` in a session seatwise started), `layers`
(`name`, `path`, `exists`), `effective` (`key`, `value`, `layer`), and `defaults` (`key`, `value`: settings with a
documented Claude Code default that nothing sets, such as `skillListingBudgetFraction`).

`seat doctor --json`: `ok` (no errors are left), `repaired` (with `--fix`: whether every repair that was tried helped,
which the exit code counts too; else `null`), `config`, `config_format` (the config format this seatwise reads),
`hook_contract` (the hook contract it installs), and `findings` (`level`: `error`, `warn` or `info`; `message`;
`fixable`, which is what `seat doctor --fix` would handle).

`seat check --json`: `seat`, `path` (the folder checked) and `checks`, each with `name` (`seat`, `folder`, `identity`,
`login`, `skills`, `version`, `hooks`, `settings`, `doctor`, `sentinel`), `status` (`ok`, `warn`, `fail`, `skipped`)
and `detail` (text for people; don't parse it).

`seat sessions --json`: `{"schema": 1, "sessions": [...]}`, the latest first, each with `id` (the Claude Code session
id), `seat`, `folder` (where it started, or null) and `changed_at` (seconds since 1970). Only a person gets it; a session
that asks is refused (exit 3).

`seat clean --json`: `seats` (`seat`, `dir`, `sizes`: bytes for `projects`, `todos`, `shell-snapshots`, `debug`,
`statsig`), `log_bytes`, and `items`, each with `kind` (`cache`, `update`, `state`, `config-folder`, `desktop-data`,
`sessions`), `path`, `bytes`, `moved_by` (`apply`, `orphans`, `stale`, or null: left alone) and `note` (text for
people). With `--keychain`: `logins`, each with `service`, `seat` and `folder` (both null when nothing matches). With
`--project`: `prune`, with `file`, `rules` (in the allow list now), `exact` and `repeated` (which go), `kept` (the
rules that stay) and `other` (the file's other settings, which stay).

`seat handoff list --json`: `{"schema": 1, "handoffs": [...]}`; `seat handoff status <id> --json`:
`{"schema": 1, "handoff": {...}}`. Each has `id`, `seat`, `agent`, `goal`, `state` (`open`, `working`, `idle`,
`stopped`, `done`, `closed`), `reason` (why the session ended, or null), `live` (its process is running), `turns`,
`created` and `last_turn_at` (seconds since 1970; the latter null before the first turn), `head` (the start of the
last message), `project`, `folder` (where the session works: the worktree, if it has one), `worktree`, `brief` and
`summary` (file paths; `summary` is null until written). No session ids.

## Exit codes

These are stable from 1.0. Once `seat run` has started the agent, the exit code is the agent's own, whatever it is; to ask
whether a start would be refused, use `seat run --dry-run`.

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | Failed (and `seat doctor`: an error was found; `seat check`: a check failed) |
| 2 | Usage error (unknown command or flag) |
| 3 | Refused by the isolation guard (wrong or closed folder, wrong org, a guarded seat without its hooks), by `session move`, `handoff` or a task's worktree for something that would cross seats, or because only a person may do it and a session asked |
| 4 | No such seat, or preset, group, session, handoff or other thing asked for by name |

The hooks Claude Code and Codex run (`seat hook prompt|tool`) exit 2 to block, as the hosts expect.

## Starting sessions from an orchestrator

- **Which seat.** Run `seat owner <folder> --json` and start on `run_seat`, or run `seat run auto` in the folder and
  let seatwise choose. If `run_seat` is `null`, ask the user or give the folder a seat (`seat link <seat> <folder>`).
- **Probes.** `claude --version` and `--help` (through the shim, or `seat run auto --version`) are answered in every
  folder, because they start no session. In one that is no seat's, Claude Code runs without a seat: none is chosen,
  prepared or given its secrets.
- **Worktrees.** A git worktree outside the project belongs to the seat that owns its main checkout.
- **Subagents and background sessions** that the agent starts itself inherit the session's seat. seatwise strips no
  variable from them, and their tool calls go through the same hooks.
- **Never** set `SEATWISE_FORCE`, `SEATWISE_SEAT` or `CLAUDE_CONFIG_DIR` yourself to choose a seat: the guard treats
  that as a bypass, and `SEATWISE_FORCE` only counts when a person types it in a terminal.
