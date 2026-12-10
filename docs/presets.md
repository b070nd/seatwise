# Plans, presets and the sentinel

[← docs](README.md) · [README](../README.md)

How seatwise keeps sessions on a sensible model, effort and context size for each seat's plan, and the same settings
in the same folder every time.

## Plans and usage

`seat list` shows each seat's plan (Pro, Max 5x/20x, Team standard/premium, Enterprise) and `+extra` when usage beyond
the plan is billed. `seat pin` records the plan, and `seat doctor` reports when it changes.

A usage profile is a few settings merged into the seat's `settings.json` (never its hooks): main model, subagent model,
effort and extended thinking. `seat profile <seat>` suggests the one that fits the plan, one step lighter when this
week's limit is mostly used (`--usage`). Define your own as `[profile.<name>]` tables in the config.

`seat usage` asks the endpoint Claude Code's `/usage` uses, with the seat's own login (its `.credentials.json`, or on
macOS its keychain item, which may ask you to allow access). That endpoint is undocumented and may change. The token
is sent only there, never shown or stored, and never refreshed: an expired one means starting the seat once.

Each window also shows its **pace**: where it ends up at the reset if it keeps being used as it has been since it
began ("ahead of pace" when that is past the limit). It is worked out from the one reading, once a tenth of the window
has passed.

`seat usage --history` hands the past to [ccusage](https://github.com/ccusage/ccusage): it runs
`ccusage claude daily --json` once per Claude seat with that seat's `CLAUDE_CONFIG_DIR` (through
`npx --no-install` when only npx is there), with its telemetry off (`DO_NOT_TRACK=1`), and prints what it counted.
The costs are ccusage's estimates at API prices, not what a subscription charges. seatwise doesn't install it, count
tokens or keep any history of its own.

### A seat with headroom

When a seat is at 90% or more of its 5-hour or weekly limit, `seat usage` also names the other seats that could do
the same work here and still have room:

```text
work is at 93% of its 5h limit (resets 2026-12-02 14:10 UTC); with room and allowed here: personal (80% left). To use one: seat run personal
```

A seat is named only when it may work in the current folder (its own, a shared one, or one nobody owns if that seat's
enforcement is off) and isn't signed into another account than its pinned one. It is advice: seatwise never switches
seats.

By default `seat usage` reads only the logins of the seats you asked about: ask for all of them (`seat usage`) to
compare; name only one and, without the setting below, it names no other. To let it ask about the other seats
allowed here too, each with its own login, and to get the advice elsewhere, opt in:

```toml
[headroom]
hint = true      # default false: ask about other seats too; also on seat run and for team work
near = 90        # percent from which a seat counts as near its limit
```

With `hint = true`, `seat run` prints it before the session starts, and `seat team work` after claiming a task names
the other seats the task is addressed to. That asks about usage with each seat's own login, only when the seat at hand
is near, for the others. Readings (percentages and reset times, nothing else) are reused for 10 minutes from
`<data dir>/usage/`, for the account they were read for only. A lookup that failed is remembered for 2 minutes, so
that starts don't each wait for it again; `seat usage` always asks. A task claimed by an agent through the team tools only ever uses those remembered readings, so
an agent's call never makes seatwise read another seat's login.

`[sumup] usage = true` keeps the same readings without the hint, so [`seat sumup`](commands.md#catching-up) can show a
seat near its limit. It asks for nothing more; a later `seat usage` may then name a seat from a reading it still has.

### Compaction tiers

How much context a session carries before Claude Code compacts it is its `autoCompactWindow` setting. Less old
context keeps the model sharper; more means fewer compactions. seatwise names three tiers and enforces the one you
pick:

| Tier | Compacts at | For |
|---|---|---|
| `sharp` | 150K tokens | the smartest mode: the least old context in the way |
| `standard` | 400K tokens | the default tier |
| `lazy` | the model's whole window | as few compactions as possible |

```sh
seat compact work sharp       # this seat; also: a token count such as 250k, or off
seat compact all standard     # every seat that sets none of its own
seat compact                  # what each seat gets
seat run --with lazy work     # this one session only
```

An enforced tier is kept in the seat's `settings.json` (so desktop app sessions get it too, and a change made there
is put back on the next start) and passed with every session seatwise starts, where it beats project and local
settings. When a window is no longer enforced (`off`, or the key removed from the config), the value from before comes
back at once with `seat compact`, or at the seat's next start, unless it was changed since. A window written by
seatwise 0.18.0 or older isn't on record and stays: remove `autoCompactWindow` by hand. Claude Code caps the window at the model's own, so on a 200K model every tier above it compacts at 200K.
The tiers are profiles too: a preset can list one in its `profiles`.

## Presets and folder groups

Claude Code builds a session's settings from several layers: your `settings.json`, the project's `.claude/settings.json`
and `.claude/settings.local.json`, and command-line flags. It also writes to them itself (`/model`, "always allow"
answers), so the same project can run differently from one week to the next.

seatwise makes the part it controls the same every time. A **preset** is a use case: usage profiles combined with a
few settings (model, effort, thinking, permission mode). A **folder group** gives a preset to folders, and the longest
matching path wins, as with seats. A nested group with `preset = "none"` opts a project out; a disabled group falls back
to its parent.

| Preset | Profile | Permission mode | For |
|---|---|---|---|
| `explore` | light | plan | reading and planning |
| `build` | balanced | acceptEdits | day-to-day coding |
| `review` | heavy | plan | careful review |
| `quick` | light | (unchanged) | small fixes |
| `housekeeping` | light | acceptEdits | chores on this computer; other shell commands still ask |

Each group chooses how its preset arrives (`apply`, default `preset_apply`):
- `session`: passed as `--settings` when seatwise starts the session. Nothing on disk changes, and `--settings` outranks
  the project's files.
- `project`: written into `.claude/settings.local.json`, so the desktop app and a plain `claude` get it too. In a
  group folder that is a git project it is written as soon as the config changes (`seat group add`, `seat group set`,
  the TUI); in any other folder, at the first `seat run` there. Lists there (such as permission rules) get the
  preset's items added. seatwise keeps a record of what it changed. Once the preset no longer applies as `project` to
  the folder it was written for (group removed, disabled or set to `none` or `session`), the next config change or
  `seat run` there takes it back: what it added goes, what it replaced comes back, and a value you changed since
  stays. Presets written by seatwise 0.18.0 or older aren't on record and stay.

Which to pick: `project` if you open the folder in the desktop app or with a plain `claude`; `session` if every session
there starts with `seat run` and you want nothing written into the project. Change it later with
`seat group set <name> --apply session|project`.

`sources = ["user", "local"]` loads only those layers (Claude Code's `--setting-sources`), so a project's committed
`settings.json` can't change how your sessions run. `seat explain` prints the layers in order and, for every value,
the layer that set it. Each start gets a fingerprint of what seatwise added (`review@3f9a1c02`); `seat ps` shows it, so
two sessions with the same fingerprint run with the same settings from seatwise.

### The settings catalog

seatwise ships a catalog of every Claude Code setting and environment variable (from Claude Code's settings and
env-var docs): its type, allowed values, where Claude Code honors it, and whether it's experimental. It also includes
the combinations the docs warn about.

```sh
seat settings search --experimental    # what's new to try
seat settings search thinking          # every setting about thinking
seat settings show CLAUDE_CODE_EXPERIMENTAL_CODE_MODE
seat settings check my-preset --target local
```

`seat doctor` and `seat explain` check presets and profiles against it. That catches values Claude Code doesn't
accept (`effortLevel = "hihg"`), typos (`efortLevel`: did you mean `effortLevel`?), and settings Claude Code ignores
where the preset lands. Code Mode, for example, works from `--settings` (a `session` preset or `--with`) but not from
`.claude/settings.local.json` (an `apply = "project"` preset). seatwise exports variables Claude Code reads only from
the launch environment itself, so they work in session presets too. Keys the catalog doesn't know get a warning, never
an error, so a new Claude Code release doesn't break your config.

### Building your own presets

`seat preset new <name>` (optionally `--from build`, or from a profile) walks you through a preset in the terminal. You
can search the catalog, list experimental settings, pick values from lists, choose profiles, and see the merged result
before writing. It only offers settings Claude Code honors where the preset will be applied, and it refuses a choice
that adds a problem: a value Claude Code doesn't take, a typo, or a documented clash (`CLAUDE_CODE_EFFORT_LEVEL` next to
`effortLevel`, say). So whatever it writes is valid. `seat preset edit <name>` changes one the same way, comments in the
config included.

For scripts and skills, the same checks run one setting at a time:

```sh
seat preset options fast effort          # what the preset can take now, with values
seat preset set fast CLAUDE_CODE_EXPERIMENTAL_CODE_MODE 1
seat preset unset fast effortLevel
seat preset profiles fast balanced
```

The built-in `experimental` profile turns on Claude Code's newest experimental features for one session:
`seat run <seat> --with experimental`, or `seat hybrid --with experimental` next to the desktop app. Today that's
Code Mode: Claude writes a short script that batches tool calls, and each call still goes through your permission
rules and seatwise's hooks.

### Logging what a session does

`housekeeping` and every other preset can come with an operation log. Set `log_operations = true` in the config (or in one `[preset.<name>]`, which wins over the top-level value) and each tool call of a Claude Code session seatwise starts is written to `operations.log` in the data folder: a title, the operation (tool and target) and the commands it ran. `seat log --operations` shows the latest. It is off by default; see [security](security.md#what-it-protects) for what the log can hold.

### Comments only at the end

A preset can ask its sessions to keep code comments for last:

```toml
[preset.feature]
profiles = ["balanced"]
comments = "callback"
```

A Claude Code session that seatwise starts under such a preset gets an instruction appended to its system prompt (write
no code comments while working) and two hooks of its own, passed in `--settings`. When the session has edited files and
is about to end its turn, the `Stop` hook calls it back once to add the comments that are needed. It stays out of the way
otherwise: no callback without an edit since the last one, never two in a row, and if the hook can't read its input or
keep its notes, the session just ends. Unset (the default), nothing changes.

- Only edits made with the `Edit`, `Write` and `NotebookEdit` tools are seen. Files changed through the shell aren't.
- Following the instruction is up to the model. This is advice and one reminder, not a guarantee; subagents have their
  own system prompts and may not see the instruction.
- It applies to `claude -p` too, where the answer to the callback is then the last message printed. A
  [handoff](desktop.md) keeps the report from before the callback, with the answer under it.
- A prompt you append yourself (`--append-system-prompt`, or the brief of a [handoff](desktop.md)) is kept: both go
  in one flag, for a file as a combined copy under `prompts/` in seatwise's data folder.
- Claude Code seats only. Codex has no counterpart that seatwise can give to one session, so there it does nothing.

### Testing pass at the end

```toml
[preset.feature]
profiles = ["balanced"]
test_hardening = true
```

A Claude Code session that seatwise starts under such a preset is told, in its appended system prompt, to finish a task
that changed code with one more pass over edge cases and failure tests, and to say what it covered and what it left
untested. It is advice: seatwise adds no hook for it and doesn't check that it happened. It shares one flag with
`comments = "callback"` and with a prompt you append yourself. Claude Code seats only. Unset or `false` (the default),
nothing changes.

A `[preset.<name>]` with a built-in preset's name replaces it, so give it the profiles it should keep.

### Skill listing budget

Claude Code shows the model a listing of the Skills it may use by itself: each Skill's name and description. The
description is how the model decides that a Skill fits the task. The listing gets a share of the context window,
`skillListingBudgetFraction`, which defaults to `0.01` (1%). When the installed Skills don't fit, Claude Code shortens
descriptions or drops them, and only names remain. A Skill whose description is gone still works when you call it by
name (`/skill-name`), but the model is less likely to pick it on its own.

A larger share keeps more descriptions, at the cost of that much context on every turn. `0.02` or `0.03` are good
starting points if you have many Skills. Above `0.05`, seatwise warns: the listing then takes a real share of the room
for conversation and code. Valid values are numbers greater than 0 and at most 1. Anything else is refused by
`seat preset set`, flagged by `seat settings check` and `seat doctor`, and ignored by Claude Code.

```sh
seat settings show skillListingBudgetFraction        # range, default, what it costs
seat preset set research skillListingBudgetFraction 0.02
seat preset unset research skillListingBudgetFraction
seat run --with skill-balanced work                  # this session only: 0.02
seat explain ~/code/acme/billing                     # the value that applies, and which layer set it
seat sentinel --here                                 # do this project's Skills likely fit?
```

Three optional profiles set only this value, on top of anything else: `skill-light` (0.01, the default), `skill-balanced`
(0.02) and `skill-heavy` (0.03, for many Skills, at 3% of every turn). Use them with `--with`, or list them in a preset's
`profiles`. seatwise never applies one by itself, never raises the budget for you, and never writes the key into a
seat's `settings.json`.

It goes where every preset setting goes. With `apply = "session"` it is part of the `--settings` a session gets; with
`apply = "project"` it is written to the project's `.claude/settings.local.json`. `seat explain` shows the layer that set
it: `user`, `project`, `local`, `profile <name> (preset <name>, group <name>)`, `preset <name>, group <name>`, or
`--with <name> (profile, this session)`. When nothing sets it, it says that Claude Code's default applies. Two sessions
with the same `seat ps` fingerprint have the same Skill listing.

This is a preference for how context is spent. It is not a security or isolation control: those are the guard, the
sandbox and the seats themselves.

## Sentinel

`seat sentinel` checks every enabled seat and its projects against a fixed list of rules (`seat sentinel rules`):

| Rule | Finds |
|---|---|
| `plan-fit` | Opus as the main model, in a seat's settings or a group's preset, on Pro or Team standard |
| `instructions-size` | CLAUDE.md files over 40,000 characters, which are loaded into every session |
| `mcp-unused` | project MCP servers that none of the 20 newest sessions still on disk used |
| `allow-list` | permission allow lists that repeat rules or have piled up past 40 entries |
| `preset-drift` | project settings that differ from the group's preset |
| `unreadable` | a settings file, `.mcp.json` or the seat's plugin list that a check needs but can't parse; it is named, and the checks that read it are skipped rather than run on an empty file |
| `skill-listing-budget` | Skills whose names and descriptions likely don't fit the listing's share of the context (an estimate: a 200K window at about four characters a token, counting the seat's, its enabled plugins' and the project's Skills); a share above 0.05; a value that isn't a number greater than 0 and at most 1 |

Each finding names its rule, its scope (a seat or one project), the evidence and the change to make. The sentinel never
makes the change: that keeps your settings yours, and the results the same for the same files. Silence one with
`seat sentinel ignore <rule>@<folder or seat>` (the output names the first one's), or `seat sentinel ignore <rule>`
everywhere; a relative folder (`@.`) is read from where you type it. It lands in `sentinel.ignore`, `seat sentinel ignore`
lists it and `seat sentinel unignore` takes it back.
Silencing is a person's to do, not a session's.

A full run leaves out projects with no session or prompt on record, there or in a folder below, for
`sentinel.idle_days` (a project never used counts as idle) and says how many it left out; Codex seats have no project
checks, so none of theirs are counted. The record is each Claude Code seat's transcripts and its prompt history
(`history.jsonl`; only the folder and time of an entry are read). Claude Code deletes terminal transcripts after
`cleanupPeriodDays` (30 days unless set) but keeps the history, so `idle_days` can reach further back. A use that
left neither isn't seen: a `-p` run older than the transcripts, or a history that was cleared or not written. The default stays 90: the sentinel only advises, old projects would bury what matters, and the count keeps
nothing hidden; `0` checks every project. A seat's start in a project always checks it.

With `sentinel.enabled`, a seat's start checks that seat and project at most once per `sentinel.interval`. What it
finds replaces what the saved report said about them; the rest of the report stays, and the report is dated by its
oldest part. `seat
sentinel install` also runs it on that interval in the background (a launchd agent, a systemd user timer, or a Task
Scheduler task) and shows findings as notifications; `--dry-run` prints what it would write.
