# seatwise

**Many Claude Code and Codex accounts on one computer, without leaks between them.**

[![ci](https://github.com/b070nd/seatwise/actions/workflows/ci.yml/badge.svg)](https://github.com/b070nd/seatwise/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/seatwise.svg)](https://crates.io/crates/seatwise)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

<!-- demo recording goes here -->

Do you have a work seat and a personal plan? Two clients? seatwise gives every account (a **seat**) its own login,
settings and folders, and starts the right seat in each project. Turn the guard on, and a session on one seat that
reaches into another seat's folders is stopped:

```text
# A work session asks to read a file in a personal project, with enforcement = "strict":
~/code/oss/notes.md belongs to seat 'personal'; the 'work' seat can't access it.
```

```text
$ seat list
SEAT          CONFIG              ACCOUNT                         PLAN          IDENTITY  ENFORCE  HOOKS  LINKS    PROFILE   FOLDERS
work (w)      ~/.claude-work      <email:work> (<org-name:work>)  Team premium  ok        warn     ok     firefox  balanced  3
personal (p)  ~/.claude-personal  <email:personal>                Max 5x        ok        warn     ok     copy     heavy     2
codex         ~/.codex            API key                         pay per use   -         off      -      system   -         1
```

<sub>Example output, shown as an agent or a pipe sees it: account details become placeholders.</sub>

> **Status:** early (0.x) and looking for testers. Works on macOS, Linux and Windows. Seats, folders, the guard and
> presets are the core; teams of seats are **experimental**. Not affiliated with Anthropic or OpenAI.

## Multi-account without leaks

Switching accounts is easy. One `CLAUDE_CONFIG_DIR` per account does it, and many tools wrap that. Switching alone
leaves three ways to leak:

- **A session wanders into the wrong folder.** A work session can read your personal projects (or another client's) as
  easily as its own. Nothing warns you, and the content goes to the wrong organization.
- **`/login` picks the wrong organization.** With one email in two orgs, it is easy to choose the wrong one. You notice
  later.
- **Links open in the wrong browser.** A login link from the work seat opens in your personal browser profile.

seatwise addresses all three. It guards against mistakes; it [is not a sandbox](docs/security.md), and it doesn't stop a
session that is trying to [get around it](docs/limits.md#limits-what-is-enforced-and-what-isnt). If you only need to
switch accounts, a shell alias is enough: `alias claude-work='CLAUDE_CONFIG_DIR=~/.claude-work claude'`. For how
seatwise relates to other tools, see [the comparison](docs/comparison.md).

## What you get

**Keep accounts apart**
- Each folder belongs to one seat, is shared, or is closed to all seats.
- A guard checks prompts and file or shell tool calls. It **warns** or **blocks** when a session reaches into another
  seat's folders.
- A seat signed into the wrong organization is caught at start, and in its prompts.
- **Sandboxes** per seat or role, kept in the agent's own sandbox settings. They limit what a session can write.
- Links (including `/login`) open in the browser or profile you choose per seat, or go to the clipboard.

**Start the right seat, every time**
- `claude-work`, `claude-personal`: one command per seat, there as soon as the seat is and gone when it is. Rename them,
  switch them off, or add your own (`cq` for a quick Sonnet session on work). `seat run auto` picks the seat from the
  folder you are in.
- A `claude` shim for IDEs, so VS Code or JetBrains use the right account per project.
- The Claude **desktop app** on any seat (macOS), with a terminal on the same seat and project next to it, and
  **handoffs**: a brief goes to a terminal session on the same seat, and its summary comes back.
- `seat session move` copies one conversation to another seat to resume it there, and refuses to carry it across
  organizations or folders unless you force it.
- Codex seats too: ChatGPT plan or API key.

**Same folder, same settings**
- **Presets** per folder: `explore`, `build`, `review`, `quick`, `housekeeping`, or your own. A preset sets the model, effort,
  thinking and permission mode.
- **Usage profiles** that fit each plan, and **compaction tiers** that decide how much context a session keeps.
- A **settings catalog** of every Claude Code setting, so presets only take values Claude Code accepts.
- A **sentinel** that finds settings costing more than they should. It only reports.

**See everything**
- `seat doctor` finds what is wrong and fixes most of it. `seat explain` shows why a session runs the way it does.
- `seat check` looks one seat over before you work with it; `[check]` can run it on every start.
- `seat clean` shows leftovers, folders no seat uses and what takes space; only `--apply` moves anything, to the trash.
  `seat clean --keychain` says whose each Claude Code login item is.
- `seat usage` shows how much of each plan's limits is used and, near a limit, which other seat may work here and has
  room. `seat statusline install` puts the seat and its limits under the prompt.
- `seat tui`: one full-screen app for all of it. Use the mouse or the keys: click, scroll, right-click for a menu, and
  drag a row onto a target.

**Seats as a team** *(experimental: new, and may change in any release)*
- Seats fill **roles** and work together through built-in MCP tools: messages, a task board with chains of steps,
  shared folders, and a heartbeat of every session.
- **Rules** decide who may do what. A seat that needs more **asks**, and you approve or deny.
- A **vault** for placeholders, secrets (in the keychain) and connectors, granted per seat or role.
- Set up a team **by describing it** (`seat team init "a lead, two devs and a reviewer"`) or with a few questions.
- Switch the team, a role or a seat **on and off** with one command.
- An **org chart** that learns how work really flows (a Markov chain over the task board) and suggests improvements.

On `warn` the guard asks and on `strict` it blocks (Codex can't ask, so there `warn` blocks too). Nothing changes without
you.

## Install

Pick one:

```sh
cargo install seatwise --locked                                    # from crates.io (Rust 1.95+)
cargo install --git https://github.com/b070nd/seatwise --locked    # the latest main
```

Or download a prebuilt binary for Linux, macOS or Windows (x86_64 and arm64) from the
[releases page](https://github.com/b070nd/seatwise/releases) and put `seat` on your `PATH`. Each release has
`checksums.txt` and build provenance (`gh attestation verify <archive> -R b070nd/seatwise`).

To update, run the same command again, or download the newer release. From a checkout, `./build.sh` builds and installs
the latest release (`./build.sh 0.18.1` a given one, `main` the unreleased main, `.` the checkout as it is). `seat
doctor --fix` then updates the seats' skills you didn't edit.

To remove seatwise, run `seat uninstall`. It shows what it will do and asks. Your logins, chats and projects stay.

## Get started in two minutes

**1. Find your accounts.** seatwise looks for the Claude Code config folders on this computer. It proposes one seat for
each, with its account and the project folders it has used.

```sh
seat init --print      # look at the proposal
seat init              # write it
```

**2. Add the shell commands.** This gives you `claude-<seat>` for every seat.

```sh
echo 'eval "$(seat shell-init zsh)"' >> ~/.zshrc      # or bash, fish
```

On PowerShell, add `seat shell-init powershell | Out-String | Invoke-Expression` to `$PROFILE`.

**3. Check the setup.**

```sh
seat doctor            # what to fix
seat doctor --fix      # fix what it can
```

**4. Choose how strict the guard is.** `seat init` sets it to `warn`: it asks before a session touches another seat's
files. To block instead, change that line in the config (`seat config-path` shows where it is); a config you wrote
yourself has the guard off until it says so:

```toml
enforcement = "strict"   # was "warn"
```

```sh
seat install-hooks
```

Now start sessions as you always did, on the seat you mean:

```sh
cd ~/code/acme/billing
claude-work            # or: seat run auto
```

## How it works

Three ideas cover almost everything:

- **A seat** is one account: its own config folder (`CLAUDE_CONFIG_DIR` or `CODEX_HOME`), login, organization and
  settings.
- **Folders belong to seats.** You give a folder to a seat (`seat link work ~/code/acme`). The longest matching path
  wins, so a subfolder can belong to someone else. A folder can also be shared (`any`) or closed (`none`).
- **The guard** decides how strict that is:

| Level | Starting a seat in another seat's folder | Its prompts and tool calls |
|---|---|---|
| `off` (default) | allowed: folders only pick the seat | not checked |
| `warn` | warns | asks you before touching another seat's files |
| `strict` | refused | blocked |

The guard is two small hooks that seatwise installs in each seat. They check prompts, file tool calls (nested folders
included) and shell commands for paths. They are a guard against mistakes, with
[known gaps](docs/limits.md#limits-what-is-enforced-and-what-isnt); on Codex seats, which can't ask, `warn` blocks instead (not yet seen in a live Codex session). A [sandbox](docs/commands.md#sandboxes) adds a limit on what a session can write.

## A quick tour

### Give folders to seats

```sh
seat link work ~/code/acme
seat link personal ~/code/oss
seat link any ~/code/sandbox            # either seat may start here
seat link none ~/Documents/contracts    # closed: never picked for a seat, guarded under warn and strict
seat owner ~/code/acme/billing          # which seat owns it?
```

### Start sessions

```sh
claude-work --resume                    # any Claude Code flags work
claude-work -p "summarize the open TODOs"
seat run --with experimental work       # this session only: Claude Code's newest features
seat shim install                       # IDEs get the right seat per project too
```

### Make the commands yours

```sh
seat command add cq work --with quick -- --model sonnet   # your own: cq
seat command set prefix c-                                # c-work instead of claude-work
seat command                                              # every command and what it runs
```

### Add and remove seats

```sh
seat add client --from work      # its own login; settings, skills and commands copied; claude-client is ready
seat disable client              # paused: no command, can't start, nothing lost
seat remove client               # shows what it touches, asks, keeps ~/.claude-client
seat remove client --purge       # also signs it out and deletes its folder
```

### See what's going on

```sh
seat sumup               # what waits for you and what runs, on one screen
seat ps                  # sessions running now, by seat
seat explain             # what a session here runs with, and why
seat usage               # how much of each plan's limits is used, and where that is heading
seat usage --history     # tokens and cost per seat from the logs still kept, if you have ccusage
seat log                 # what the guard stepped in on
```

### One screen for everything

```sh
seat tui
```

Seats and what runs on them, the team, tasks, requests, the vault, projects and more, one tab each; the general
settings and the presets are sections of the Settings tab. What can be changed is changed where it is shown: click a switch to flip it, a value to pick another from its list, a button
to do it (or `tab` to it and press enter). Right-click a row for its menu, or drag a row onto a target. For example,
drag a vault entry onto a seat to grant it, or a task onto a role to hand it over. Press `?` for every key. `w` writes
your changes and keeps the config's comments.

### Presets for your folders

```sh
seat group add ~/code/acme --preset review    # careful review: plan mode, a stronger model
seat preset new ops --from build              # your own, step by step; only valid choices
seat compact work sharp                       # compact early, keep the model sharp
```

More in [Plans, presets and the sentinel](docs/presets.md).

### The desktop app and a terminal, side by side (macOS)

```sh
seat desktop work          # the Claude desktop app on the work seat
seat desktop personal      # and on your own, at the same time
seat skills install        # then ask the app for "a terminal for this project", or to hand work to it
seat handoff status        # where the handed-over work stands; `show <id>` for the summary
```

More in [Desktop app, terminals and home repos](docs/desktop.md).

### Seats as a team (experimental)

```sh
seat team quickstart work personal                 # a first two-seat team and one task; --teardown takes it back
seat team init "a lead, two devs and a reviewer"   # or your own: a seat's agent drafts it; you approve
seat team chart                                    # who does what, and how work really flows
seat team off review                               # switch a role off; `on` brings it back
seat team assign dev "Fix the login bug" --then review
```

Each seat stays its own account in its own folders. The seats talk only through the team tools, and only as the rules
allow. A worker can give each task a git worktree of its own (`seat team work dev --worktree`, with `--commit` to have
seatwise commit the work); merging stays yours.
More in [Teams](docs/teams.md).

Teams are the newest part of seatwise and the least tried. Their commands, config and behavior may change in any 0.x
release, and they are outside what 1.0 will promise until they settle. Nothing about them runs unless you add a role.

### For scripts and orchestrators

Most read commands take `--json`, and exit codes say why something failed. 3 means the guard refused, so don't retry on
another seat.

```sh
seat owner "$CHECKOUT" --json      # which seat should a worker use here?
seat doctor --json                 # a scheduled health check
```

The schema and the orchestrator contract are in [JSON output](docs/json.md).

## Privacy

- Org IDs, org names, emails and account IDs are read only from your own files. When an agent runs seatwise, or its
  output is piped, they become placeholders such as `<org:work>`.
- Login tokens are never printed or stored. `seat usage` sends a seat's token only to Anthropic's usage endpoint, the
  same host Claude Code uses.
- Vault secrets live in the macOS keychain (or a file only you can read elsewhere), never in the config or a session.

What seatwise does and doesn't protect against: [Security model](docs/security.md).

## Platforms

| | macOS | Linux | Windows |
|---|---|---|---|
| Seats, folders, guard, org check, snapshots | yes | yes | yes |
| Links per seat (browser, profile, clipboard) | yes | yes (clipboard needs `wl-copy` or `xclip`) | yes |
| Desktop app on a seat | yes | n/a (no desktop app) | planned |

## FAQ

**Will it change my Claude Code settings?**
Only what you ask for: the guard hooks when you turn the guard on, and a profile, compaction tier, sandbox or project
preset when you choose one. Your other settings stay as they are. Turning a sandbox or an enforced compaction tier
off, or a project preset, takes back what seatwise wrote (a project preset on the next `seat run` there).

**Is the guard a sandbox?**
No. It catches mistakes and an agent wandering off. It has
[known gaps](docs/limits.md#limits-what-is-enforced-and-what-isnt), such as shell paths built at runtime. Setting
`sandbox = "read"` or `"write"` on the seat has the agent's own sandbox limit what commands can write; it doesn't stop
them reading.

**Does it work with Codex?**
Yes. A seat with `agent = "codex"` gets its own `CODEX_HOME`, folders, hooks and links. Usage profiles and `seat usage`
are Claude Code only.

**Can it switch accounts by itself when one runs out of quota?**
No, on purpose. That would move work across the line seatwise exists to keep. `seat usage` shows the numbers; which
seat to use stays your call. More in [Good to know](docs/limits.md).

**How do I get rid of a seat?**
`seat disable <seat>` pauses it. `seat remove <seat>` takes it out of the config with every mention of it (folders,
roles, rules, vault, commands) and keeps its folder, so `seat add` brings it back. `--purge` deletes the folder too.

**Where is the config?**
`seat config-path` prints it. Every option is in [config.example.toml](config.example.toml), with comments.

## Documentation

| | |
|---|---|
| [Commands](docs/commands.md) | every command, by task, with examples |
| [Recipes](docs/recipes.md) | everyday situations and their fixes |
| [Plans, presets and the sentinel](docs/presets.md) | models per plan, per-folder settings, compaction |
| [Desktop app, terminals and home repos](docs/desktop.md) | the desktop app on a seat, hybrid mode, home repos |
| [Teams](docs/teams.md) | roles, rules, tasks, the vault, setup by prompt, the org chart |
| [Security model](docs/security.md) | what is protected, and what isn't |
| [Comparison](docs/comparison.md) | seatwise next to claude-swap, claude-squad, ccusage and claude-acc, and using them together |
| [Good to know](docs/limits.md) | limits, privacy, and what is left out on purpose |
| [JSON output](docs/json.md) · [Stability](docs/stability.md) · [Architecture](docs/architecture.md) | for tools, promises and contributors |

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build, test and send a
change. Security issues: see [SECURITY.md](SECURITY.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## License

seatwise is released under the [MIT License](https://github.com/b070nd/seatwise/blob/main/LICENSE). Copyright (c) 2026 Botond Biro.
