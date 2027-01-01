# seatwise

**Stop opening the wrong Claude Code account in the wrong project.**

[![ci](https://github.com/b070nd/seatwise/actions/workflows/ci.yml/badge.svg)](https://github.com/b070nd/seatwise/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/seatwise.svg)](https://crates.io/crates/seatwise)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Do you have a work account and a personal plan? Two clients? seatwise gives every account (a **seat**) its own login,
settings and folders, and starts the right one in each project:

```text
$ cd ~/code/acme/billing && claude-personal
seat: /Users/you/code/acme/billing belongs to seat 'work', not 'personal'.
  resolution: Use: seat run work
```

It prevents common mix-ups of accounts and projects. It does not isolate files: don't rely on it to keep an agent away
from a project that it must never read. For that, use separate users on the computer, or separate computers.

It catches three mistakes that are easy to make with several accounts:

- **A session in the wrong folder.** A work session can read your personal projects, or another client's, as easily as
  its own.
- **A login to the wrong organization.** With one email in two organizations, `/login` can pick the wrong one.
- **A link in the wrong browser.** A login link from the work seat opens in your personal browser profile.

What it checks and what gets past it is in [Good to know](docs/limits.md#limits-what-is-enforced-and-what-isnt), and what
has been seen working in real use in [Stability](docs/stability.md#what-has-been-seen-in-real-use). If you only need to
switch accounts, a shell alias is enough: `alias claude-work='CLAUDE_CONFIG_DIR=~/.claude-work claude'`.

> **Status:** early (0.x) and looking for testers. Works on macOS, Linux and Windows, with Claude Code and Codex. Not
> affiliated with Anthropic or OpenAI.

## Install

You need Claude Code (or Codex) installed already.

```sh
cargo install seatwise --locked      # Rust 1.95+
```

Or download a prebuilt binary for Linux, macOS or Windows from the
[releases page](https://github.com/b070nd/seatwise/releases) and put `seat` on your `PATH`. Each release has
`checksums.txt` and build provenance (`gh attestation verify <archive> -R b070nd/seatwise`).

To update, do the same again, then run `seat doctor`. To remove it, run `seat uninstall`: it shows what it will do and
asks. Your logins, chats and projects stay; stored secrets of the vault are deleted for good, and of its own records it
shows which go to the trash and which stay. Coming from 0.21.1 or before, `seat doctor --upgrade` says what changed for you.

## Your first hour

**1. Make your seats.** Never used Claude Code on this computer? Skip to "Add what is missing".

Otherwise seatwise finds the Claude Code folders that are there, and proposes one seat for each with the projects it has
used:

```sh
seat init --print      # look at the proposal
seat init              # write it
seat list              # the seats and their names
```

A seat is named after its folder: `~/.claude-work` becomes `work`, and `~/.claude`, where Claude Code keeps the first
account, becomes `default`. If you have both, look at the proposal: it can leave `default` out as an old one, with a `#`
in front. The examples here use `work` and `personal`, so put your own names in.

**Add what is missing**, two commands for each account that `seat list` doesn't show. On a new computer that is both:

```sh
seat add work
seat login work
seat add personal
seat login personal
```

`seat list` then shows whether each seat is on the account you meant.

If a login asks about a usage profile, you can leave that for later.

**2. Get a command for each seat**: `claude-work`, `claude-personal` and so on.

```sh
echo 'eval "$(seat shell-init zsh)"' >> ~/.zshrc
```

That is for zsh, the shell of macOS; do it once. Then open a new terminal. In other shells, add this line yourself:

| Shell | Line | File |
|---|---|---|
| bash | `eval "$(seat shell-init bash)"` | `~/.bashrc` |
| fish | `seat shell-init fish \| source` | `~/.config/fish/config.fish` |
| PowerShell | `seat shell-init powershell \| Out-String \| Invoke-Expression` | `$PROFILE` |

You can also leave this for later: `seat run work` does the same as `claude-work`.

**3. Give your projects to seats.** A folder takes its subfolders with it, unless one of them has its own owner. Name
your own project folders here, or try it with two empty ones first:

```sh
mkdir -p ~/seat-demo/work ~/seat-demo/personal
seat link work ~/seat-demo/work
seat link personal ~/seat-demo/personal
```

(In PowerShell the first line is `mkdir ~/seat-demo/work, ~/seat-demo/personal`.)

**4. Choose how strict the guard is.** `seat init` sets it to `warn`; without `seat init` it is off.

```sh
seat guard                   # the level of each seat, and whether its hooks are in place
seat guard strict            # block instead of asking
```

**5. Look before you start.** This shows the seat, its guard, its settings and the command, and starts nothing:

```sh
cd ~/seat-demo/work
seat owner                        # whose folder this is
seat run --dry-run auto           # auto: the seat this folder belongs to
seat run --dry-run personal       # the wrong one: refused, as it should be
```

Then start it, with any Claude Code option you like:

```sh
seat run auto                # or, with the commands of step 2: claude-work
```

One seat can have a level of its own: `seat guard personal warn`, and `seat guard personal default` takes that back.

| Level | Starting a seat in another seat's folder | Its prompts and tool calls |
|---|---|---|
| `off` | allowed: folders only pick the seat; a wrong account is warned about | not checked |
| `warn` | warns | asks you before touching another seat's files |
| `strict` | refused | blocked |

`strict` is strict about mistakes. It isn't a wall: a script can still open another seat's file, for example.

On Codex seats, which can't ask, `warn` blocks instead (not yet seen in a live Codex session).

**Something not right?** `seat doctor` says what, and `seat doctor --fix` repairs most of it.

## Everyday commands

| | |
|---|---|
| `seat list` | every seat: account, plan, guard, folders |
| `seat owner` | which seat this folder belongs to |
| `seat ps` | the sessions running now, by seat |
| `seat usage` | how much of each plan's limits is used |
| `seat explain` | what a session here runs with, and why |
| `seat log` | what the guard stepped in on |
| `seat add <name> --from work` | a new seat with the settings of another and its own login |
| `seat disable <seat>` | pause a seat; nothing is lost |
| `seat remove <seat>` | take it out; its folder stays |
| `seat tui` | all of it in one full-screen app |

Every command is in [Commands](docs/commands.md), and everyday situations are in [Recipes](docs/recipes.md).

## When you want more

- **[Presets](docs/presets.md)**: the same model, effort and permissions every time you work in a folder.
- **[Sandboxes](docs/commands.md#sandboxes)**: limit what a seat's sessions can write, with the agent's own sandbox.
- **[The desktop app](docs/desktop.md)** (macOS): the Claude app on any seat, next to a terminal on the same seat.
- **[IDEs](docs/commands.md#start-sessions)**: `seat shim install` gives VS Code and JetBrains the right account per
  project.
- **[Scripts](docs/json.md)**: most read commands take `--json`. `seat run --dry-run` ends with 3 when the guard would
  refuse; once an agent runs, the exit code is its own.
- **[Teams](docs/teams.md)**: seats that work together on tasks. Experimental: it may change in any release, and nothing
  of it runs unless you set it up.

## Questions

**Will it change my Claude Code settings?**
Only for what you ask for: the guard's hooks while the guard is on, and a profile, compaction tier, sandbox or project
preset when you choose one. `seat add` also puts in a small plugin with seatwise's skills, so that a session can tell you
its account and usage. Turning those off takes back what seatwise wrote, except a profile, which stays; `seat remove` and
`seat uninstall` take the plugin out.

**Where do my login and account details go?**
Nowhere new. Login tokens are never printed or stored by seatwise; `seat usage` sends a seat's token only to Anthropic's
usage endpoint, the host Claude Code uses too. When an agent runs `seat`, or its output is piped, account details become
placeholders such as `<org:work>`.

**Can it switch accounts by itself when one runs out of quota?**
No, on purpose. That would move work across the line seatwise exists to keep. `seat usage` shows the numbers; which seat
to use stays your call.

**Where is the config?**
`seat config-path` prints it. Every option is in [config.example.toml](config.example.toml), with comments.

## Documentation

[Commands](docs/commands.md) · [Recipes](docs/recipes.md) · [Presets and plans](docs/presets.md) ·
[Desktop app](docs/desktop.md) · [Teams](docs/teams.md) · [Security model](docs/security.md) ·
[Good to know](docs/limits.md) · [Comparison with other tools](docs/comparison.md) · [JSON output](docs/json.md) ·
[Stability](docs/stability.md) · [Architecture](docs/architecture.md)

## Contributing

Bug reports and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md), and [SECURITY.md](SECURITY.md) for
security issues. Changes are listed in [CHANGELOG.md](CHANGELOG.md).

seatwise is released under the [MIT License](https://github.com/b070nd/seatwise/blob/main/LICENSE). Copyright (c) 2026
Botond Biro.
