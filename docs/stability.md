# Stability

[← docs](README.md) · [README](../README.md)

What is on this page stays the same through every 1.x release. It can gain things; taking something away or changing what
it means needs 2.0. Until 1.0 is out, everything can still change.

What isn't on this page can change in any minor release. The [changelog](../CHANGELOG.md) says when it does.

## Commands

| Command | Flags | What it does |
|---|---|---|
| `seat run <seat\|auto> [args]` | `--dry-run` | starts the agent on a seat; `auto` is the folder's seat |
| `seat init` | `--print`, `--force` | proposes a config from the accounts it finds |
| `seat add <name>` | `--config-dir`, `--alias`, `--from` | adds a seat |
| `seat remove <seat>` | `--purge`, `--dry-run`, `--yes` | takes a seat out |
| `seat login <seat>` | | signs a seat in |
| `seat pin <seat>` | | records the account a seat belongs to |
| `seat link <seat\|any\|none> [path]` | | says whose a folder is |
| `seat unlink [path]` | | forgets a folder |
| `seat owner [path]` | `--json` | says whose a folder is, and which seat `auto` starts there |
| `seat list` | `--json` | every seat and its state |
| `seat ps` | `--json` | the Claude Code sessions running now |
| `seat guard [seat] [off\|warn\|strict\|default]` | | shows or sets the guard |
| `seat doctor` | `--fix`, `--json` | finds what is wrong, and repairs it |
| `seat check [seat]` | `--json` | checks one seat for this folder |
| `seat enable <seat>` | | turns a seat on |
| `seat disable <seat>` | | turns a seat off |
| `seat shell-init <zsh\|bash\|fish\|powershell>` | | defines `claude-<seat>` and `claude-<alias>` |
| `seat config-path` | | prints where the config is |
| `seat uninstall` | `--dry-run`, `--yes` | takes seatwise off the computer |

The text they print is for people and can change. Scripts should read `--json` and the exit code.

**Whose an argument is.** What stands before the seat in `seat run` is seatwise's, and so is `--dry-run` right after the
seat, also with `--` between them. Everything else after the seat goes to the agent as it is, also in a later 1.x.

**What success means.** A command that changes something exits with 0 when what you asked for is done. If a part of it
couldn't be done, it exits with 1, says what did change, and how to go on. Answering no to its question, or `seat init`
where there is a config already, changes nothing and is a 0. Two things are extras: when they don't work out, that is
said and the exit code stays 0. They are the skills `seat add` puts in, and the pin after `seat login`.

**What `seat uninstall` and `seat remove` leave.** Your account folders with their logins, chats and settings, your
projects, and what lies in seatwise's data folder, or directly in one of its folders there, and isn't known to be its own.
It doesn't look deeper than that. `seat remove --purge` is the exception:
it deletes the seat's account folder and desktop app data, as its preview shows them, with everything in them, the
desktop app's scratch workspaces included. It never deletes an agent's default folder, and it refuses when something that
stays is inside: another seat's folder, a project in the config, seatwise's own files.

## Config

A config that works with 1.0 works with every 1.x, if it uses these keys only. A key seatwise doesn't know is an error that
names it, never passed over.

| Where | Keys |
|---|---|
| top of the file (`config.toml`) | `version`, `enforcement`, `default_seat` |
| `[[seat]]` | `name`, `aliases`, `agent`, `enabled`, `config_dir`, `org_uuid`, `org_name`, `email`, `enforcement`, `link` |
| `[[folder]]` | `path`, `owner` |

In a `[[seat]]`, `plan`, `profile` and `desktop` (with `user_data_dir`) are read in every 1.x too: `seat pin`,
`seat login` and `seat doctor --fix` can write them. What `profile` and `desktop` do can change with Claude Code.

An older 1.x may refuse a config that uses something newer.

## JSON

`seat owner`, `seat list`, `seat ps`, `seat doctor` and `seat check`, as described in [JSON output](json.md). Fields and
values can be added, so ignore those you don't know.

## Exit codes

0 done, 1 failed, 2 wrong usage, 3 refused, 4 no such seat. Once `seat run` has started the agent, the exit code is the
agent's own. To ask whether a start would be refused, use `seat run --dry-run`. It writes nothing, so it can't foresee a
start that fails while it writes.

## Variables

- You can set `SEATWISE_CONFIG` (the config file), `SEATWISE_DATA` (the data folder), `SEATWISE_FORCE` (one start past the
  guard, typed by a person) and `SEATWISE_REVEAL=1` (show account details in piped output).
- A session has `SEATWISE_SEAT`, the name of its seat.

## Updates within 1.x

- Your seats, their logins and your folders stay as they are.
- The guard's hooks from an earlier 1.x keep guarding after an update, as long as `seat` is where it was. The next start
  renews them. If you moved the program, run `seat doctor --fix`: until then the hooks can't run.

## What has been seen in real use

A version number says what stays the same, not how much something has been tried. The tests run on macOS, Linux and
Windows with stand-ins for the agents, and every week the latest Claude Code starts on a guarded seat without an account.
What a person, or the real program, has shown beyond that:

| Part | Seen | If it changes in Claude Code |
|---|---|---|
| A session runs in its seat's folder, signed in | before each release, on macOS (0.23.5: 2027-01-02) | a session can be on the wrong account |
| The guard refuses a file of another seat's folder, and an agent started past it | in the same sessions | mistakes aren't caught |
| Its other checks | partly; each that hasn't been says so in [Good to know](limits.md) | some mistakes aren't caught |
| A login that has ended, or is for another organization | in tests only | `seat list` can call it fine; `seat check --login` asks Claude Code |
| The plugin with the skills, and `seat uninstall` | the real Claude Code in a temporary folder, 2027-01-01; not on a setup in use. On a temporary setup with a real background job, on macOS, 2027-01-02: the job, the config and the data folder were gone, and the seat's settings and chats as before | the skills are missing, or an entry stays |
| The vault in the macOS keychain | by hand, 2026-12-31; not with a locked keychain | not affected |
| The desktop app on a seat | it opened with the hooks in place, 2026-12-31; not the hooks at work | the app may open on another account |
| Updating Claude Code with `seat update` | with stand-ins for the installers only | an update isn't made, or isn't noticed |
| Linux and Windows | in tests only, no signed-in session on record | as above |

## What is not promised

- **What the guard catches.** A fix can make it refuse more, in any release. It
  [is not a sandbox](security.md#what-it-does-not-protect-against).
- **Teams and the vault**, which are experimental: their commands and files can change. Something of yours lost or
  mixed up there is a bug all the same.
- **Codex seats.** They work the same way, but have been tried less.
- **What follows another program:** the desktop app, presets, usage profiles, compaction, sandboxes, usage numbers and the
  settings catalog change when Claude Code does.
- **Everything else**, such as handoffs, moving sessions, the sentinel, the full-screen app, and the files in the data
  folder.
