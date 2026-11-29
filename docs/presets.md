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
settings. Claude Code caps the window at the model's own, so on a 200K model every tier above it compacts at 200K.
The tiers are profiles too: a preset can list one in its `profiles`.

`seat usage` asks the endpoint Claude Code's `/usage` uses, with the seat's own login (its `.credentials.json`, or on
macOS its keychain item, which may ask you to allow access). That endpoint is undocumented and may change. The token
is sent only there, never shown or stored, and never refreshed: an expired one means starting the seat once.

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

Each group chooses how its preset arrives (`apply`, default `preset_apply`):
- `session`: passed as `--settings` when seatwise starts the session. Nothing on disk changes, and `--settings` outranks
  the project's files.
- `project`: written into `.claude/settings.local.json` on start, so a plain `claude` gets it too.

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

## Sentinel

`seat sentinel` checks every enabled seat and its projects against a fixed list of rules (`seat sentinel rules`):

| Rule | Finds |
|---|---|
| `plan-fit` | Opus as the main model, in a seat's settings or a group's preset, on Pro or Team standard |
| `instructions-size` | CLAUDE.md files over 40,000 characters, which are loaded into every session |
| `mcp-unused` | project MCP servers that none of the last 20 sessions used |
| `allow-list` | permission allow lists that repeat rules or have piled up past 40 entries |
| `preset-drift` | project settings that differ from the group's preset |

Each finding names its rule, its scope (a seat or one project), the evidence and the change to make. The sentinel never
makes the change: that keeps your settings yours, and the results the same for the same files. Silence a rule with
`sentinel.ignore` (`"rule"`, or `"rule@<folder>"` for one project).

With `sentinel.enabled`, a seat's start checks that seat and project at most once per `sentinel.interval`. `seat
sentinel install` also runs it on that interval in the background (a launchd agent, a systemd user timer, or a Task
Scheduler task) and shows findings as notifications; `--dry-run` prints what it would write.
