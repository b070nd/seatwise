# seatwise next to other tools

[← docs](README.md) · [README](../README.md)

seatwise is about keeping several accounts apart: which account works in which folder, and what a session on it may
reach. The tools below solve neighbouring problems, and some of them work well next to it.

What is said here about the other tools comes from reading their code and docs on 2026-12-02, without running them.
They change quickly; a correction is welcome as an issue or pull request.

## At a glance

| Tool | The problem it solves | Pick it when |
|---|---|---|
| seatwise | Several accounts on one computer that must not leak into each other | work, personal or client content must stay with its own account |
| [claude-swap](https://github.com/realiti4/claude-swap) (`cswap`) | Getting the most out of several subscriptions by switching the stored login before a limit is hit | the accounts are interchangeable and you want automatic rotation |
| [claude-squad](https://github.com/smtg-ai/claude-squad) (`cs`) | Many agent sessions in parallel on one repository, each in a tmux session and git worktree | you want one screen to run, review and commit parallel work |
| [ccusage](https://github.com/ccusage/ccusage) | Tokens and cost, read from the agents' local logs | you want reports on what you used |
| [claude-code-account-switcher](https://github.com/Nemo-Illusionist/claude-code-account-switcher) (`claude-acc`) | Binding accounts to directories, so the right one is active after `cd` | you want the account to follow the folder, without a guard on what a session reaches |

If you only need to switch accounts by hand, none of these is required: a shell alias that sets `CLAUDE_CONFIG_DIR` is
enough.

## Features

✔ present · ◐ partly · – not there

| | seatwise | claude-swap | claude-squad | ccusage | claude-acc |
|---|---|---|---|---|---|
| A config folder per account | ✔ | ◐ a profile of links, for `cswap run` | – | n/a | ✔ |
| The account follows the folder | ✔ `run auto`, shim | ◐ `cswap run` only | – | n/a | ✔ on `cd` |
| Guard on reaching another account's folders | ✔ warn or strict | – | – | – | – |
| Wrong-account check | ✔ pinned org and email | ◐ email | – | – | ✔ `lock` |
| Switches accounts by itself near a limit | – on purpose | ✔ | – | – | – |
| Live 5-hour and weekly limits per account | ✔ | ✔ also a menu bar | – | ◐ estimated blocks | ✔ |
| Pace or burn rate | ✔ | ✔ | – | ✔ | – |
| Token and cost history | ◐ through ccusage | – | – | ✔ | – |
| Status line | ✔ seat, preset, limits | – | – | ✔ cost | ✔ account badge |
| Resume a conversation on another account | ◐ a gated copy | ◐ history shared by default | – | – | ✔ copy and resume hook |
| Parallel sessions in worktrees | ◐ a worktree per team task | ◐ parallel runs | ✔ | – | – |
| Teams of accounts with roles and a task board | ✔ experimental | – | – | – | – |
| Settings presets per folder | ✔ | – | – | – | – |
| Codex | ✔ | – | ✔ as a program | ✔ | – |
| Desktop app per account | ✔ macOS | – | – | – | ✔ macOS |
| JSON for scripts | ✔ | ✔ | – | ✔ | ✔ doctor |
| Install | cargo, binaries | uv, pipx | Homebrew, script | npx, Homebrew, Nix | binaries |

The guard is a protection against mistakes, not a sandbox: see the [security model](security.md).

## What seatwise leaves to others

- **No login swapping or rotation.** One global login that changes under running sessions can't be tied to a folder or
  an organization. Near a limit, seatwise only [says which other seat may work here](presets.md#a-seat-with-headroom).
- **No session multiplexer.** There is no tmux layer, diff view or auto-accept.
- **No usage analytics of its own.** Pricing and history are ccusage's job.

## Use together

### ccusage: history per seat

ccusage reads the folder `CLAUDE_CONFIG_DIR` points at, so each seat can be counted on its own. With ccusage installed:

```sh
seat usage --history          # tokens and cost, seat by seat
seat usage --history work     # one seat, per day
```

Or call it yourself, in your own terminal. It also takes a comma-separated list of folders, to count seats together:

```sh
CLAUDE_CONFIG_DIR=~/.claude-work ccusage claude daily
CLAUDE_CONFIG_DIR=~/.claude-work,~/.claude-personal ccusage claude daily
```

ccusage's official builds send a daily telemetry ping; `DO_NOT_TRACK=1` or `--offline` turns it off.
`seat usage --history` sets `DO_NOT_TRACK=1`.

Its status line can run behind seatwise's: if a seat's `settings.json` already has `ccusage statusline`,
[`seat statusline install`](commands.md#status-line) keeps it, and shows its output after the seat's.

### claude-squad: a seat per profile (untested)

**This has not been run; it follows from reading both projects' code.** A claude-squad profile is a program string, so
it can start a seat:

```json
{ "program": "seat run work" }
```

claude-squad puts its worktrees under `~/.claude-squad/worktrees`. seatwise gives a linked git worktree that lies
outside every configured folder to the owner of its main checkout, so the guard should treat a squad session like one
in the repository itself.

Leave claude-squad's AutoYes mode off for such a seat, or set the seat's enforcement to `strict`: AutoYes presses Enter
on prompts, which can answer the question a `warn` guard asks.

### claude-swap and claude-acc

Both manage which account is active, which is what seats do, so there is no recipe for running them over the same
accounts.
