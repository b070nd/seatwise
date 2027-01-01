# Architecture

[← docs](README.md) · [README](../README.md)

seatwise is one binary, `seat`, over one config file. Nothing runs in the background unless you schedule the sentinel.
Claude Code and Codex call back into `seat` through their hooks, and `BROWSER` points at `seat` for seats whose links go
somewhere other than the system default.

```mermaid
flowchart LR
    cfg[("config.toml")] --> launch["seat run / claude-&lt;seat&gt;"]
    launch -->|"CLAUDE_CONFIG_DIR or CODEX_HOME,<br/>--settings, BROWSER"| agent["Claude Code / Codex"]
    agent -->|"UserPromptSubmit, PreToolUse"| hook["seat hook"]
    hook -->|"allow, ask or block"| agent
    agent -->|"links"| link["seat url"]
    cfg --> hook
```

## Modules

One module per concern, in `src/`. The command line is apart from them: `src/cli/` has the commands and flags (`args`) and
one file per command area.

| Module | What it owns |
|---|---|
| `config` | `config.toml`: seats, folders, presets, groups, sentinel options, and their validation |
| `edit` | Changing `config.toml` from commands and the TUI while keeping the user's comments and layout |
| `paths` | Where things live; every location can be moved with an environment variable |
| `store` | How seatwise keeps its own state on disk: only a missing file reads as empty, a write replaces the whole file, and a read-modify-write holds a lock. `clippy.toml` keeps writes on it |
| `kept` | Whose a record in the data folder is: a seat's name and folder in one key, records from before that left unused, and whether a config named in a record is this one, another or gone |
| `records` | What in the data folder is known to be seatwise's, by name and content: `seat uninstall` leaves the folder when something else is in it |
| `folders` | Which seat owns a path: the longest configured folder that contains it, a seat's desktop `scratch-workspaces` counting as one |
| `guard` | The hook decisions: folders a seat may touch, prompts in the wrong folder or org |
| `claude` | Claude Code's and Codex's own files: the signed-in account, hooks in `settings.json` / `hooks.json` |
| `state` | A seat's state file (`.claude.json`, Codex's `auth.json`), which the agent writes: where it is, and the account, tool servers and projects read from it under one rule. Only a missing file says nothing; one that can't be read, isn't a JSON object or holds a fact of the wrong shape is an error that names it. Nothing writes it yet; the module doc says what a writer must survive |
| `launch` | Starting an agent on the right seat with its environment, settings layers and preset; the one place an agent session is started |
| `start` | What one start is for (a person's session, one unattended prompt, a session resumed after a move) and the arguments and seat variables that follow from it, for `launch`, the desktop app, team tasks, blueprint drafts and `seat session resume` alike |
| `preset` | Use-case presets for folder groups, resolved the same way every time, and `seat explain` |
| `draft`, `wizard` | Building a preset one valid choice at a time (`seat preset new/edit/set`), and the step-by-step wizard over it |
| `catalog` | The settings catalog (`catalog/claude-code.toml`): every Claude Code setting and env var, where it's honored, and checks |
| `plan`, `usage` | The seat's plan, usage profiles sized to it, and the rate limits used |
| `settings` | A seat's own `settings.json` (`hooks.json` for Codex): the one deep merge, a locked edit that snapshots the result (`sync::accept`), and `own`, where a feature names the values it wants and the module records what it added and what those keys held before, so taking it back restores the user's values unless they changed since. A file that is not a JSON object is refused, not replaced. Compact, sandbox, plan, presets, hooks, statusline and skills write through it |
| `compact` | Compaction tiers: the `autoCompactWindow` enforced in a seat's `settings.json`, kept on record, and the earlier value put back when it is turned off |
| `sentinel` | Fixed checks for costly settings, the report, notifications and the OS scheduler entries |
| `oplog` | The opt-in operation log: one entry per tool call (title, operation, commands), written by the `hook log` PostToolUse hook that `launch` adds to a session |
| `comments`, `prompt` | The opt-in `comments = "callback"` preset key and its hooks; appending to a session's system prompt without losing what is already appended, and the text of the opt-in `test_hardening` key |
| `output` | Everything seatwise prints: when output may reach an agent or isn't a terminal, each line is redacted here before it is written |
| `error`, `suggest` | Errors a user can act on, with a `resolution:` line and an exit code; "unknown seat 'wrk' (maybe you meant 'work')" |
| `runlog` | What seatwise decided, kept in `<data dir>/logs`: a run log per invocation (the newest 50), `hooks.log` (blocks and warnings) and `operations.log`, redacted |
| `machine` | The `--json` documents of `owner`, `list`, `ps`, `explain` and `doctor`, and the `schema` number every `--json` document carries ([JSON output](json.md)) |
| `privacy` | Redaction of account identifiers whenever an agent may read seatwise's output |
| `init` | Finding existing config folders and proposing a config |
| `status`, `doctor`, `ps` | `seat list`, `seat doctor`, `seat ps` |
| `sumup` | `seat sumup`: one read-only view over handoffs, the board, running sessions and the last results of doctor, the sentinel and usage |
| `check` | `seat check` and the opt-in `[check]` report on start; slow results are cached per seat |
| `statusline` | Claude Code's status line for a seat, and the opt-in `statusLine` entry in its settings |
| `link` | Where a seat's links go |
| `shell`, `shim` | The shell commands (generated per seat and alias, and your own `[command.*]`) that `seat shell-init` defines and `seat command` lists, and the optional `claude` command that runs `seat run auto` |
| `quote` | One quoting helper per target syntax (POSIX shell, fish, PowerShell, `cmd`, systemd) for every place that writes a path into command text |
| `listing` | The Skill listing budget (`skillListingBudgetFraction`): the value that applies, the Skills a session lists, and whether they likely fit (read only; used by the sentinel, doctor and the TUI) |
| `clean` | `seat clean`: the report, moving to the trash, pruning a project's allow list (`--project`; never the home folder's or a seat's own), and the keychain audit (item names only) |
| `remove` | `seat remove`: what removing a seat touches, the config edit, and `--purge` (sign-out, then deleting its folders) |
| `uninstall` | `seat uninstall`: the plan, `remove::detach` for every seat, project presets, the sentinel's job, secrets, then the records and the config to the trash |
| `term`, `hybrid`, `skills`, `home` | The desktop app and terminal side by side, the installed skills, home repos |
| `desktop::login` | Whether the desktop app is on the command line's account: the prompt hook keeps a digest of the account the app tells its sessions, and `status` compares it with the seat's state file. A cache: nothing is allowed or refused by it |
| `desktop`, `desktop::update` | `seat desktop`: one desktop app instance per seat (start, quit, restart, finding windows without a seat), and in `desktop/update.rs` the app's updater: what it has downloaded and installed, and `--update`, which takes the seats' instances through one update in turns, with a note of what it quit |
| `upgrade` | `seat doctor --upgrade`: what 0.21.1 or before left in the data folder, told by records under a seat's name alone, and what that means for this setup |
| `update`, `duet` | `seat update`: what installed each `claude` on `PATH`, told by where it lies before anything is run, what speaks against updating it, and its own update. It only looks at seats and the desktop app. `duet` only finds the Claude Duet app and whether it is open |
| `share`, `sync` | Copying setup between seats, and settings snapshots |
| `team`, `board` | Teams: roles, rules, addresses and the operations on them; the board (mail, tasks, heartbeats, pauses, requests) as one file per item in the data folder |
| `blueprint` | Setting up a team in one go: templates (functional, divisional, hub, pipeline, Team Topologies, matrix, flat), the wizard, and a draft an agent writes from a description, parsed strictly and checked before it is staged as one intent |
| `git`, `worktree`, `commit` | git as seatwise runs it itself (hooks, content filters, fsmonitor and transports off), the worktree per task of `seat team work --worktree`, and seatwise's own commit of it with `--commit` |
| `session` | `seat sessions`, `seat session move` and `resume`: which sessions the seats have, one transcript copied from a seat to another, what keeps it where it is, and the record of what was moved |
| `handoff` | `seat handoff`: the record of work handed to a terminal session on the same seat, how that session is started and resumed, the hooks only it gets, and the summary built from its last message, git and the operation log |
| `headroom` | For a seat near its limit, which other seats may do the same work and have room. Advice only; keeps readings briefly in the data folder |
| `history` | `seat usage --history`: runs ccusage once per seat on that seat's logs and prints its numbers |
| `quickstart` | `seat team quickstart`: a first two-seat team and one task through it, a record of what was added, teardown, and a demo on a temporary config |
| `flow` | How work moves through the team, as a Markov chain learned from the board: handoff odds, the fundamental matrix (visits, steps, the chance of ending done or failed), and suggestions. Reads only |
| `sandbox` | Sandbox levels on seats and roles, kept in the agent's own sandbox setting and taken back exactly |
| `mcp` | `seat mcp`: the team tools, a stateless MCP server on stdio (2026-07-28 and the `initialize` handshake) |
| `vault`, `wiring` | Placeholders, secrets (keychain) and connectors granted to seats; wiring the team tools and connectors into each seat with the agent's own `mcp add` |
| `view` | The Seat view and the Project view: everything about a seat or a project folder in one value, for `seat show`, `seat projects` and the TUI |
| `intent` | Every change a person makes (grant, link, sandbox, pause, decide, ...) as one value: `edit` stages a config intent on the file, `now` does a board or keychain intent, `settle` brings the seats in line after a write (guard hooks, sandbox, team wiring), then the presets applied into projects. The TUI, `team::decide` and the CLI's vault grants and sandbox go through it; the CLI's other config changes go through `transact`, which opens, edits, saves and settles the same way. One list of steps keeps a seat in line (`line_up`: shared files, home skills, guard hooks, team wiring, compact window, sandbox), run for each seat after a config change (`settle_seat`) and before a start (`prepare_start`, used by `launch` and `desktop::open`). Only what a failure does differs: a change says it and goes on; a start also compares the settings snapshot, and doesn't start a strict seat whose hooks can't be put back or a seat without its sandbox |
| `tui` | `seat tui`. `snapshot`: the config and the world (board, processes) read on their own clocks. `panes`: one module per tab, each giving its items, card, fields (the values changed in place: a switch, a choice, a text, buttons), actions and drop targets as `Cmd`s. `input`: keys, mouse and paste through a stack of modes (prompt, confirm, menu, drag, editor, help). `hit`: the regions drawn in the last frame, so the pointer finds what is under it. `editor`: the preset draft. `mod`: the App, which runs the `Cmd`s and draws |

## Determinism

Given the same config, folder and seat, seatwise always produces the same settings. Folder ownership and folder groups
both use the longest matching path; presets merge in a fixed order and never touch hooks; the session settings carry a
fingerprint (`SEATWISE_PRESET=name@hash`) so `seat ps` shows which sessions run on which settings.

## Tests

`tests/cli.rs` runs the real binary against temporary folders with fake `claude` and `codex` binaries that print what
they were started with. Unit tests sit next to the code they test.
