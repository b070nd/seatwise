# Commands

[← docs](README.md) · [README](../README.md)

Every `seat` command, grouped by what you want to do, each with a few real examples.

The examples below follow one setup: a developer with a client seat `acme` (alias `work`, on the client's Team plan)
and a `personal` seat (their own Pro plan). Client repos live under `~/code/acme`, their own under `~/code/oss`.

How every command reads its arguments:

- A `<seat>` can be its name or any of its aliases (`acme` or `work`).
- A `[path]` left out means the current folder.
- Commands that take `[seats]...` act on every seat when none is named.
- `seat <command> --help` prints the flags of any command.
- Errors start with `seat:`, and most add a `resolution:` line with the command that fixes them. Exit codes: 0 done;
  1 failed (or `doctor` found an error); 2 bad usage; 3 refused (by the guard, or something only a person may do asked from a session); 4 no such seat, preset, group, session or handoff.

## Command index

| Area | Commands |
|---|---|
| [Set up seats](#set-up-seats) | `init`, `add`, `login`, `pin`, `config-path`, `enable`, `disable`, `remove`, `clean` |
| [Give folders to seats](#give-folders-to-seats) | `link`, `unlink`, `owner`, `import projects` |
| [Start sessions](#start-sessions) | `run`, `session`, `sessions`, `shell-init`, `command`, `shim`, `completions` |
| [Turn on the guard](#turn-on-the-guard) | `guard`, `install-hooks`, `sandbox`, `log`, `doctor` |
| [See what's going on](#see-whats-going-on) | `sumup`, `list`, `show`, `projects`, `ps`, `explain`, `check`, `usage`, `statusline` |
| [Plans, usage and compaction](#plans-usage-and-compaction) | `profile`, `compact`, `run --with` |
| [Share skills and agents](#share-skills-and-agents) | `share`, `skills`, `home` |
| [Use-case presets](#use-case-presets) | `preset`, `group`, `settings` |
| [Desktop app and terminals](#desktop-app-and-terminals) | `desktop`, `term`, `hybrid`, `handoff`, `url` |
| [Keep settings in check](#keep-settings-in-check) | `sentinel`, `sync restore`, `tui` |
| [Teams](teams.md) | `team` (`quickstart`, `init`, `on`, `off`, `chart`, `work`, whose `--worktree --commit` has seatwise commit a task's work), `vault` (`set --scope`, `reveal`, `import`, `pull`) |
| [For tools and scripts](#for-tools-and-scripts) | `--json`, `hook` |

## Set up seats

| Command | What it does |
|---|---|
| `seat init [--print] [--force]` | Finds the Claude Code config folders on this machine (a folder with `projects/` or a Claude Code or Codex state file; other tools' folders and `*-backup` are skipped) and proposes a config: one seat per folder, each one's account, and folders taken from each seat's transcripts and prompt history. Writes it when there's no config yet. `--print` only shows it; `--force` replaces an existing config, which is kept beside it as `config.toml.bak` (then `.bak.2`, ...) until `seat uninstall` |
| `seat add <name> [--config-dir d] [--alias a]... [--from seat] [--agent claude\|codex] [--leftovers keep\|drop]` | Adds a seat. When an earlier seat of that name left secrets, team mail or handoffs, it says so and stops: `--leftovers keep` gives them to the new seat, `drop` deletes them, once the config is known to take the new seat; when deleting fails no seat is added. It stops in the same way when seatwise has copies and records of the files in a folder that isn't there now, and refuses while the folder above it is missing too: that can be a drive that isn't connected. Secrets another config on the same data folder set for its own seat of that name stay with that config. Its config folder defaults to `~/.claude-<name>`, and an existing folder is adopted as is. It can't be inside another seat's, or around it. A relative `--config-dir` is taken from the current folder and written in full. `--from` copies another seat's settings, `CLAUDE.md`, skills, agents, commands, output styles and plugins; its login and plugin data stay behind, and what an adopted folder already has stays as it is and is named ([what that covers](security.md#mcp-servers-plugins-and-their-tokens)). It also installs the seatwise skills and the guard hooks, and prints the seat's shell commands (`claude-<name>`, one per alias) |
| `seat login <seat> [--desktop]` | Runs `claude auth login` in the seat's environment, then pins the account if none is pinned yet (it says so when that fails), and offers the usage profile that fits the plan. `--desktop` then opens the seat's desktop app, which has a login of its own, to sign in there with the same account ([both on one account](desktop.md#one-account-for-the-app-and-the-command-line); macOS) |
| `seat pin <seat>` | Records the org and email the seat is signed into, so a later login to the wrong one is caught. It replaces the whole earlier pin. A login that names neither, such as an API key, can't be pinned |
| `seat config-path` | Prints where the config file is |
| `seat enable <target>` / `seat disable <target>` | Turns a seat (`acme`), agent (`agent:codex`), preset (`preset:review`), folder group (`group:legacy`), one of your commands (`command:cq`) or the `sentinel` on or off. The config stays |
| `seat remove <seat> [--purge] [--yes] [--dry-run]` | Takes a seat out of the config with everything that names it: its folder entries, its places in roles, rules and vault grants, its own vault values (secrets are deleted where they are stored, if they were set with this config; the others are named and stay, and it exits with 1 when one can't be deleted), the commands that start it, and `default_seat`. It shows all that first and asks. Its config folder stays (so `seat add` takes it back), without seatwise's guard hooks, status line, tools, skills and enforced settings in it (a skill you edited stays), unless `--purge`: then the agent signs out first, so the login leaves the keychain too, and the folder and the seat's desktop app data are deleted, with everything in them (an agent's default folder, `~/.claude`, stays). If signing out fails, they are deleted all the same, it says what to delete in the keychain, and exits with 1. `--purge` is refused, also with `--dry-run`, when the folder is a link or really lies outside your home folder, or when something that stays is inside it (another seat's folder, a home repo, a folder in the config, the seat's own included, a link such a folder is reached through, an agent's default folder, seatwise's own files). If something can't be taken out of the seat's folder, or another seat can't be brought in line afterwards, the seat is still out of the config, and it says what is left and how to finish, and exits with 1. Refused while a session or its desktop app runs, when the config or its secrets changed while it asked, when the process list can't be read or a session's environment can't (it may be on this seat), and from inside a session |
| `seat uninstall [--yes] [--dry-run]` | Takes seatwise off this computer, after showing what that is. Its hooks, status line, tools, skills and enforced settings come out of every seat's folder, its presets out of your projects, its background job out of the system (one that isn't known to be seatwise's and this config's stays and is named); what they replaced comes back. Its stored secrets are deleted (cannot be undone); its data folder and config go to the trash (on Windows, or outside your home folder, they are left for you to delete). A copy of the config goes too if `seat init --force` made it and it is unchanged; any other, and those from 0.23.1 and before, stay and are named. The data folder stays as it is when something in it, or directly in one of seatwise's folders there, isn't known to be seatwise's by its name and content, or when it is or holds one of your folders. Logins, chats, settings, desktop data, projects, home repos, pulled `.env.local` files and your `shared` folder stay. Refused while a session or desktop app runs on a seat, or when a seat's folder isn't there. If a step fails, the config and the records stay, so you can run it again. It ends with how to start each account without seatwise, the lines to delete from your shell's start-up files, and how to delete the program |
| `seat clean [--apply [--orphans] [--stale] [--yes]] [--json]` | What builds up around the seats; only reports without `--apply`. See [Cleaning up](#cleaning-up) |
| `seat clean --project <dir> [--apply [--yes]] [--json]` | A project's piled-up allow list (`.claude/settings.local.json`): what pruning would drop, the exact Bash commands and repeated rules. `--apply` moves the file to the trash and writes it back without them; rules with a wildcard and other settings stay. A list with a rule that isn't text is left alone |
| `seat clean --keychain [--json]` | macOS: Claude Code's login items in the keychain, and the seat or folder each belongs to. Only names are read; nothing is removed |

A first setup on a machine that already has two Claude config folders:

```sh
seat init --print             # read the proposal first
seat init                     # write it
seat doctor                   # anything still to fix
```

A new seat for a new client, starting from the setup of an existing seat but with its own login:

```sh
seat add globex --alias gx --from acme
seat login globex             # browser sign-in; pins the org and email afterwards
```

The sign-in page opens wherever that seat's `link` setting points, so you can sign in from the client's browser
profile.

Adopting a config folder that's already there, such as a second Codex home:

```sh
seat add gpt --agent codex --config-dir ~/.codex-gpt
```

Taking a seat out of use while a contract is paused, without losing its config:

```sh
seat disable globex           # its folders stay assigned, but it can't start
seat enable globex
```

Ending it for good, once the contract is over:

```sh
seat remove globex --dry-run  # what it touches: folders, roles, rules, vault, commands
seat remove globex            # asks, then takes it out of the config; ~/.claude-globex stays, hooks taken out
```

Or, instead of the last one, with its folder:

```sh
seat remove globex --purge    # also signs it out and deletes ~/.claude-globex (cannot be undone)
```

The commands of a seat follow it on their own: a new shell reads `seat shell-init` again, so `claude-globex` is there
after `seat add` and gone after `seat disable` or `seat remove`. An open shell catches up when you run the `eval`
line again: it also takes away what it defined before.

### Cleaning up

```sh
seat clean                      # what is there, and what each flag would move
seat clean --apply              # caches and leftovers of removed seats, to the trash
seat clean --apply --orphans    # also folders no seat uses
seat clean --apply --stale      # also sessions of projects that are gone
seat clean --project ~/old      # what pruning a project's allow list would drop; --apply does it
```

| Moved by | What |
|---|---|
| `--apply` | Claude Code's cache (`claude-cli-nodejs`), what a desktop update left behind (not while the app or its updater runs), and seatwise's own files for seats that are gone |
| `--orphans` | `~/.claude-*` and `~/.codex-*` config folders, and the desktop app's `Claude-*` data folders, that no seat uses. They may hold a login and history: read the list first. A login in the keychain stays there |
| `--stale` | A seat's session folders for projects (under your home folder) that no longer exist. A project you renamed or moved counts as gone |

- It moves to the trash (`~/.Trash` on macOS, the XDG trash on Linux) and never deletes; empty the trash to free the
  space. What can't be moved stays and is named. Windows only reports.
- `~/.claude`, `~/.codex` and the default desktop app data are never moved, nor is anything a link of theirs or of a
  seat leads to, `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, other tools' folders, links, a `~/.claude-*` folder that
  doesn't look like a config folder, or anything a link leads outside your home folder. A seat's sessions stay when
  its `projects` folder is shared or a link. With a relative `config_dir` in the config, `--orphans` moves nothing.
- seatwise can't tell whether a session someone started by hand uses an unused folder: close such sessions first.
- A configured seat's data is only reported by size. Claude Code deletes old terminal sessions itself
  (`cleanupPeriodDays`, 30 days by default) and keeps the desktop app's at any age unless
  `desktopSessionCleanupPeriodDays` is set. Both go in a seat's settings or a preset; managed settings can override
  them.
- `--apply` asks first (`--yes` doesn't) and is refused from inside a session.
- `--project <dir>` is for the allow list a project collects one "always allow" at a time, which the sentinel's
  `allow-list` rule flags. It drops the exact Bash commands and repeated rules from `.claude/settings.local.json`,
  keeps rules with a `*` (`Bash(cargo test:*)`, `Bash(git * main)`) and every other setting, and puts the file as it was in the trash first.
  The home folder, `~/.claude`, `~/.codex` and a seat's config folder are not projects and are refused.
  The rewritten file has its keys in alphabetical order. Claude Code asks again for the commands it dropped.

## Give folders to seats

Changing folders, as every change to seats and the guard, is yours to do in your own terminal: a session only reads
([which commands](limits.md#changes-are-yours)).

| Command | What it does |
|---|---|
| `seat link <seat\|any\|none> [path]` | Gives a folder to a seat. `any` makes it a shared start folder (you pick the seat there); `none` closes it: `seat run auto` never starts there, and `warn`/`strict` guard it against every seat |
| `seat link --from <file>` | Many at once: one `<owner> <path>` per line, `#` comments allowed. Nothing is written unless every line is valid |
| `seat unlink [path]` | Removes a folder's entry |
| `seat unlink --missing [--yes]` | Shows every entry whose folder is gone and removes them once you confirm (`--yes`: without asking), including folders on a drive that isn't mounted, with the vault values set for it in the config (secrets stay where they are stored). A folder that can't be looked at stays. `seat doctor` only says which are gone |
| `seat owner [path] [--json]` | Which seat owns a folder, and which seat `seat run auto` picks there; when that one's guard refuses the start, it says so |
| `seat import projects <file>` | The same as `link --from`, for an older launcher's `projects` file |

The longest matching path wins, so a subfolder can belong to a different seat than its parent:

```sh
seat link acme ~/code/acme
seat link personal ~/code/oss
seat link personal ~/code/acme/forks/my-patch   # a fork you maintain yourself
seat link any ~/code/sandbox                    # throwaway experiments, either seat
seat link none ~/Documents/contracts            # closed to every seat
```

```console
$ seat owner ~/code/acme/billing
/Users/you/code/acme/billing: acme
$ seat owner ~/code/scratch
/Users/you/code/scratch: unassigned
```

Moving many folders over in one go:

```sh
cat > folders.txt <<'EOF'
# client work
acme     ~/code/acme
acme     ~/work/acme-infra
personal ~/code/oss
any      ~/code/sandbox
EOF
seat link --from folders.txt
```

Cleaning up after deleting old checkouts:

```sh
seat unlink --missing
```

## Start sessions

| Command | What it does |
|---|---|
| `seat run <seat\|auto> [args]...` | Starts Claude Code (or Codex) on a seat, in the current folder. Everything after the seat goes to the agent unchanged, except `--dry-run` right after it. `auto` picks the seat that owns the folder. `--version` and `--help` with `auto`, in a folder that is no seat's, are answered by Claude Code itself, without a seat |
| `seat run --with <profile> <seat>` | Adds a usage profile for this one session (repeatable), passed as `--settings` |
| `seat run --dry-run <seat\|auto> [args]...` | Shows what would start, and starts nothing: the seat and why, what the guard says, whether the hooks, sandbox and preset are in place, and the command line. Nothing is written, except seatwise's own run log when it ends with an error. It ends with the exit code the start would (3 when refused), as far as that can be told without writing. `auto` asks you for the seat where a start would. Also right after the seat: `claude-acme --dry-run` |
| `seat run --home <seat>` | Starts in the seat's home repo |
| `keep_awake = false` (config) | Every session seatwise starts keeps the Mac from idle sleep while it runs (`caffeinate -i`), as the desktop app does for its own sessions, so a long turn in a terminal isn't cut off. On by default; this turns it off |
| `claude-<seat>` / `claude-<alias>` | The same as `seat run <seat>`, defined by `seat shell-init`. Codex seats get `codex-<seat>`, and on macOS the desktop app gets `claude-desktop-<seat>` |
| `seat shell-init <zsh\|bash\|fish\|powershell>` | Prints those shell functions. With `shell.override_claude = true` it also defines a plain `claude` that picks the seat by folder. Running it again in the same shell first takes away the functions it defined before |
| `seat command [list] [--json]` | Every command `shell-init` defines, where it comes from (seat, alias, desktop, yours) and what it runs, the ones switched off too |
| `seat command add <name> <seat\|auto> [--with p]... [--home] [--desktop] [--description d] [--replace] [-- args...]` | A command of your own: a seat (or `auto`) with session profiles, the home repo and agent arguments of your choice, or the seat's desktop app. One with a generated command's name replaces it |
| `seat command remove <name>` | Removes one of yours (`seat disable command:<name>` only switches it off) |
| `seat command set <option> <value>` | How the generated ones are made: `prefix`, `codex-prefix`, `desktop-prefix` (a text), or `seats`, `aliases`, `desktop`, `claude` (on or off) |
| `seat command seat <seat> on\|off` | One seat's generated commands |
| `seat shim install` / `seat shim uninstall` | A `claude` command on PATH that picks the seat by folder, for IDEs and tools that start `claude` themselves. A `claude` in its folder that isn't known to be seatwise's stays, and both exit with 1 |
| `seat completions <shell>` | Shell completions (bash, elvish, fish, powershell, zsh) |

Put the shell functions in your shell's startup file once:

```sh
echo 'eval "$(seat shell-init zsh)"' >> ~/.zshrc
seat completions zsh > ~/.zfunc/_seat     # optional: tab completion
```

Then start sessions the way you'd start `claude`, with any of its flags:

```sh
cd ~/code/acme/billing
claude-acme                               # interactive session on the client seat
claude-work --resume                      # same seat, by its alias
claude-acme -p "summarize the open TODOs" # one-shot: prints the answer and exits
seat run auto                             # whichever seat owns this folder
seat run --with experimental acme         # this session only: Claude Code's experimental features
```

`--with` goes before the seat name. What comes after the name goes to Claude Code, except `--dry-run` right after it.

Starting on the wrong seat is caught before the agent starts. Under `strict` it is refused:

```console
$ cd ~/code/acme/billing && claude-personal
seat: /Users/you/code/acme/billing belongs to seat 'acme', not 'personal'.
  resolution: Use: seat run acme
```

Under `warn` the same message is printed as `seat: warning: ...` and the session starts anyway.

### Your own commands

The generated names are a start. Make the commands yours:

```sh
seat command add cq work --with quick -- --model sonnet   # cq: a quick session on work, on Sonnet
seat command add review auto --with review -- --permission-mode plan
seat command add claude-work work --home                  # replaces the generated claude-work
seat command add dw work --desktop                        # the desktop app on work (macOS)
seat command set prefix c-                                # c-work instead of claude-work
seat command set aliases off                              # no command per alias
seat command seat personal off                            # none for this seat
seat command                                              # see the result
```

Each lands in the config, where you can edit it too:

```toml
[shell]
prefix = "c-"        # also codex_prefix, desktop_prefix
aliases = false      # also seats, desktop, override_claude

[command.cq]
seat = "work"        # a seat, an alias or "auto"
with = ["quick"]     # usage profiles, as seat run --with
args = ["--model", "sonnet"]   # go to the agent before whatever you type
description = "a quick one"
# home = true        # start in the seat's home repo
# desktop = true     # open the desktop app instead (takes no with, home or args)
# enabled = false
```

Whatever you type after a command goes to the agent: `cq -p "summarize"`. A name may use letters, digits, `-`, `_` and
`.`; names a shell needs (`cd`, `exec`, ...) and `seat` itself are refused.

IDEs such as VS Code and JetBrains start `claude` themselves, so the shell functions never run. Install the shim, and
those IDEs get the right seat per project too:

```sh
seat shim install         # then put the folder it prints first on PATH
seat doctor               # confirms the shim is the `claude` found first
```

### List the seats' sessions

`seat sessions [seat] [--json]` lists the Claude Code sessions of every Claude Code seat, or of one, the latest first:
the id, the seat, when the transcript last changed and the folder the session started in. Of what was said, nothing is
shown. A transcript that `session move` wouldn't copy (a link, a hard-linked file, a `projects` folder that is a link)
isn't listed, and a warning says so. Like `session move`, run it in your own terminal: from inside a session it is
refused.

### Move a session to another seat

`seat session move <session> --to <seat> [--from <seat>] [--force]` copies one Claude Code session's transcript, and the
folder of its subagents and tool results, into the other seat's config folder, so `claude --resume` finds it there. It
is a copy: the original stays, nothing at the destination is written over, and no login or setting is touched. The id
(a UUID, the name of the `.jsonl` file under `<config folder>/projects/*/`) may be shortened as long as it names one
session; while a seat's sessions can't be read, that can't be told, and it takes the whole id or `--from`. The command to resume it, `seat session resume <session>`, and the folder it starts in are printed. The copy is
recorded in `operations.log` (`seat log --operations`) whether or not `log_operations` is on, with ids redacted like
everything there, and in `sessions/moved.json` in the data folder, which `session resume` reads.

It is refused (exit 3) when:

- the two seats aren't shown to be in the same org (the pinned one and the signed-in one of each, which must be known);
- the target seat may not work in a folder the session worked in (as the guard sees it; a `strict` seat only where it
  may start), or the transcript names no folder, or has a line that can't be read.

`--force` goes past those and says what it went past. Symlinks on either side are refused, forced or not, and so are
hard-linked files (on Windows those can't be told apart). Run it in your own terminal: from inside a session it is refused.

### Resume a moved session

`seat session resume <session> [--seat <seat>] [-- <claude arguments>]` starts the seat a session was moved to, in the
folder the session started in, with `--resume <session>`, through everything `seat run` does. Claude Code (2.1.339 and
later) asks before a conversation goes on with another account; you chose that account when you moved it, so this one
start sets `CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG=1`. Every other start keeps the question: `seat run <seat> -- --resume
<session>` is unchanged.

Only a session `session move` copied is resumed this way: any other is refused with the `seat run` line that resumes it
where it is. One whose copy Claude Code has since deleted (`cleanupPeriodDays`) is refused too; it stays in the record,
since a copy on a drive that isn't there looks the same. So is one that 0.21.1 or before moved, since that didn't record which folder
it went to; it stays in the record. Configs on one data folder each resume only their own. A record that can't be read is named and left as it is, and `session move`
then copies nothing until it is fixed or removed. Run it in your own terminal: from inside a session it is refused.

## Turn on the guard

The guard is off until you choose a level, for every seat or for one (`seat init` proposes `warn`). It catches mistakes, at
`strict` too. It [is not a sandbox](security.md#what-it-does-not-protect-against), and
[some ways to a file get past it](limits.md#limits-what-is-enforced-and-what-isnt).

```sh
seat guard                  # each seat's level, and whether its hooks are in place
seat guard warn             # every seat that has no level of its own
seat guard acme strict      # this seat
seat guard acme default     # the level for every seat again
```

In the config that is:

```toml
enforcement = "warn"        # every seat

[[seat]]
name = "acme"
enforcement = "strict"      # this seat only
```

| Level | Starting in another seat's folder | Its prompts and tool calls |
|---|---|---|
| `off` | allowed; folders only pick the seat | not checked, no hooks installed (a start on the wrong account is still warned about) |
| `warn` | warns | prompting warns; touching another seat's files asks you first |
| `strict` | refused | blocked |

A seat signed into the wrong org always gets a warning, and under `strict` it is refused.

| Command | What it does |
|---|---|
| `seat guard [seat] [off\|warn\|strict\|default]` | Shows or sets the level, and puts the hooks in or takes them out. It looks at the hooks again afterwards: if a seat's couldn't be put in, it names the file and exits with 1. Setting it is for a person, not a session; showing it is for anyone |
| `seat install-hooks [seats]...` | Installs or refreshes the guard hooks in each seat's `settings.json`, or removes them where enforcement is off. Every config change made through seatwise (the TUI, `seat team sync`, any command that writes the config) does the same for each seat; a seat whose settings file can't be read is said and left alone. `seat run` also puts missing hooks back on a guarded seat, and a `strict` seat that can't get them doesn't start |
| `seat log [-n N] [--operations]` | What the hooks blocked or warned about lately (20 events by default), and where the run logs are. `--operations` shows the end of the operation log instead (see `log_operations`) |
| `seat doctor [--fix]` | Everything that weakens the guard or stops a seat from working; `--fix` installs or removes hooks and the shim |
| `seat doctor --upgrade` | After an update from 0.21.1 or before: what is left to do here and what works differently, then the findings |

```console
$ seat install-hooks
seat 'acme': hooks installed in /Users/you/.claude-acme/settings.json (enforcement: strict)
seat 'personal': hooks installed in /Users/you/.claude-personal/settings.json (enforcement: warn)
```

On a `strict` seat, the hooks refuse the following when written plainly
([what gets past](limits.md#limits-what-is-enforced-and-what-isnt)):

- reading, editing or searching another seat's folders, through Claude's own tools or a shell command;
- reading or changing another seat's setup folder, seatwise's config and data, or any seat's login file (not yet seen
  in a live session);
- changing a settings file beyond [the harmless keys](limits.md#limits-what-is-enforced-and-what-isnt), or writing one
  from a shell command (not yet seen in a live session);
- removing the variables that tell a session from you, or starting an agent without its hooks (not yet seen
  in a live session);
- running a shell command that sets or clears the guard's variables, such as `SEATWISE_FORCE=1 claude -p hi` or
  `env -u CLAUDE_CONFIG_DIR ...`;
- taking any prompt while the seat is signed into the wrong org.

```sh
seat log -n 5             # the last five things the guard stepped in on
```

In your own terminal, outside any agent session, `SEATWISE_FORCE=1 seat run personal` starts a seat in a folder it
doesn't own, for the rare times you mean to. Inside an agent session, a hook, or a script without a terminal, the
variable is ignored. The hooks still check every prompt and tool call of a forced session.

Doctor checks for:

- missing or stale hooks;
- wrong or unpinned accounts, and two seats on one account;
- `CLAUDE.md` leaking in from a parent folder;
- stray API keys;
- a seat's folder that holds other seats' folders;
- an unguarded `~/.codex`;
- a shell alias that beats a command `seat shell-init` defines (read from the usual startup files in your home folder,
  not from files they source or from `ZDOTDIR`);
- seats with enforcement off next to guarded ones.

```console
$ seat doctor
error  seat 'acme': its hooks are from a seatwise before hook contracts (this one speaks 1) [--fix]
$ seat doctor --fix
```

With two or more Claude seats, doctor also points at seats that don't set `crossSessionInbound`
([messages between sessions](security.md#what-it-does-not-protect-against)): a note, or a warning for a seat with
enforcement on. It reads each seat's settings.json only (managed or session settings can still change the value), and
has no `--fix` for it.

After an update from seatwise 0.21.1 or before, `seat doctor --upgrade` first says what is left to do (old copies of
settings and logins, settings that need a new spelling) and what works differently for your setup, then the usual
findings. It goes by the config and by what the earlier version left in the data folder: done with, it is no longer
named.

`seat doctor --fix` tries every finding marked `[--fix]`, then looks again: `fixed:` is what is gone, `not fixed:` what is
still there, and why. One that fails doesn't stop the others, and it then exits with 1. A seatwise skill you edited stays as it is and is named;
`seat skills install --replace-edited` writes over it. The folder of the plugin seatwise 0.4 shipped its skills as (`b070nd`) stays
too; the same command removes it. An outdated skill from seatwise 0.21 or earlier is left as well: that version kept
no record of what it wrote, so nothing shows whether you edited it. The plugin's manifest from then is known without one:
it only differs in the version number. When all that is outdated is left alone, the finding names that command and has no
`[--fix]`. Doctor exits 1 while any error is left, so it also works as
a check in a script.

## Sandboxes

The folder guard catches mistakes. A sandbox limits what a seat's session can write, using
the agent's own sandbox setting. It doesn't stop the session reading other seats' files.

| Level | Claude Code | Codex |
|---|---|---|
| `read` | sandbox on; commands can write temporary files, not in your home folder or the seat's folders; Edit, Write and NotebookEdit denied | `read-only` |
| `write` | sandbox on; commands write in the session's folder and the temp folder only | `workspace-write` |
| `full` | sandbox off | `danger-full-access` |

```toml
[[seat]]
name = "frontier"
sandbox = "write"

[role.review]               # a role only makes it stricter
seats = ["frontier"]
sandbox = "read"
```

```console
$ seat sandbox                       # each seat's level and what set it
$ seat sandbox frontier write        # or read, full, off
```

- **The strictest level wins.** A seat runs at the strictest of its own level and its roles' levels. A role never
  loosens a seat.
- **Kept in the agent's settings.** For Claude Code that is the `sandbox` block of the seat's `settings.json`. In the
  sandbox, Bash commands run without a permission prompt and can't be retried outside it. For Codex it is
  `sandbox_mode` in its `config.toml`. The desktop app and tools that start the agent get it too.
- **Passed again at every start.** `seat run` passes the level with every Claude Code session, after presets and
  `--with` profiles. Sandbox settings seatwise doesn't pass, such as a project's list of commands excluded from the
  sandbox, still apply.
- **Nothing you set yourself is lost.** Unset, the agent's own sandbox setting is left alone. Set `off`, or remove the
  level, and seatwise takes back exactly what it wrote. Your own settings, such as allowed network hosts, stay, and so
  does a value you changed since.
- **Settings are checked.** A seat whose sandbox settings can't be written doesn't start. `seat doctor` reports a seat
  whose settings don't match, and `--fix` puts them back. This is about the settings only: seatwise doesn't tell Claude
  Code to refuse to run where its sandbox can't start. Native Windows has none: there only the permission rules hold.
- **Only a person changes it.** `seat sandbox <seat> <level>` is refused from inside a session. A team seat that needs
  more can ask with the `request` tool (see [Requests](teams.md#requests)).
- **The sandbox is the agent's.** Claude Code's sandbox covers Bash and the commands it starts. Its file tools follow
  permission rules instead, which is why `read` also denies them. MCP servers and hooks run outside it.

## See what's going on

| Command | What it does |
|---|---|
| `seat sumup [--json]` | Where things stand, on one screen. See [Catching up](#catching-up) |
| `seat list [--json]` | Every seat: config folder, account, plan, identity check, enforcement, hooks, link mode, profile, folders |
| `seat show <seat> [--json]` | One seat in full: account, plan, identity, guard, links, desktop app, and its projects |
| `seat projects [--json]` | Every project folder: its seat, preset, sessions and when it was last used. Sessions are counted from the transcripts still on disk, so those Claude Code has deleted (`cleanupPeriodDays`) are not in the count |
| `seat ps [--json]` | The agent sessions running now, by seat, with each one's settings fingerprint. A session whose environment can't be read is listed as `(unknown)` |
| `seat explain [path] [--seat s] [--with p] [--json]` | What a session in a folder would run with: group, preset, each settings layer, and which layer set each value |
| `seat check [seat] [--login] [--json]` | Looks one seat over for the folder you are in; exits 1 when a check fails. `--login` also asks Claude Code whether the login still lasts, whatever `[check]` lists; not from inside a session. See [Checks before a session](#checks-before-a-session) |
| `seat usage [seats]...` | How much of each seat's 5-hour and weekly limits is used, and where that is heading (see [Plans and usage](presets.md#plans-and-usage)). For a seat near its limit, the [other seats with room](presets.md#a-seat-with-headroom) here |
| `seat usage --history [seats]...` | Tokens and cost per seat (one seat: per day), read by [ccusage](https://github.com/ccusage/ccusage) from the logs that seat still keeps: totals don't reach past what Claude Code has deleted. seatwise doesn't install it |
| `seat statusline [--seat s] [--then cmd]` | Claude Code's status line: seat, preset or profile, 5-hour, weekly and context use, from what Claude Code passes in (no API calls). See [Status line](#status-line) |
| `seat statusline install <seat>` / `uninstall <seat>` | Sets it in the seat's `settings.json`, or puts the previous status line back |

```console
$ seat list
SEAT         CONFIG              ACCOUNT  PLAN           IDENTITY  ENFORCE  HOOKS  LINKS    PROFILE   FOLDERS
acme (work)  ~/.claude-acme      ...      Team standard  ok        strict   ok     firefox  balanced  2
personal     ~/.claude-personal  ...      Pro            ok        warn     ok     system   light     2
```

In the `IDENTITY` column:

- `ok`: the seat is signed into its pinned org and email.
- `WRONG`: it is signed into a different one.
- `not pinned`: `seat pin` hasn't run yet.

Once a seat has desktop app data, a `DESKTOP` column says whether the app is on the command line's account: `same`,
`DIFFERENT` or `not known` ([how it knows](desktop.md#one-account-for-the-app-and-the-command-line)).

`HOOKS` shows `MISSING` or `stale` when the guard can't do its job, and `UNKNOWN` when the seat's settings file
can't be read (`seat doctor` names it).

Before you start a long task, check which sessions are already running and on which seat:

```sh
seat ps
```

When a session runs with a model or permission mode you didn't expect, ask where it came from:

```sh
seat explain ~/code/acme/billing
```

It prints every settings layer in order (yours, the project's, the preset's, seatwise's) and, for each value, the layer
that set it.

Before a long refactor, check how much of this week's limit is left:

```sh
seat usage acme
```

### Catching up

```console
$ seat sumup
tasks      1 waiting, 0 running, 1 failed (`seat team tasks --all`)
             t-6b10366b338193  failed   backend  plan the release
             t-6b10366b341194  open     frontend  fix the build
requests   1 waits for you (`seat team requests`)
             r-6b10366b34b195  backend  role dev
sessions   3 running: acme 2, personal 1 (`seat ps`)
doctor     0 error(s), 2 warning(s) 3h ago (`seat doctor`)
sentinel   3 suggestion(s) in the report from 5h ago (`seat sentinel`)
usage      acme is at 95% of its 5h limit (`seat usage acme`)
```

Handoffs that are still open, team tasks that wait, run or failed, pending requests and running sessions, then what
`seat doctor`, the sentinel and the usage readings last found. Each heading lists three entries at most and names the
command with the rest. A task or request file that can't be read is counted under `board`, so a damaged board never
looks like a quiet one.

It only reads what seatwise keeps itself: no logins, no transcripts, no network. So the doctor line holds the counts of
the last `seat doctor` (or start-up check) until the config, seatwise or a seat's account changes, the sentinel line comes from the saved
report, and usage is shown only for a seat near its limit by a reading that is still remembered. Readings are
remembered for 10 minutes and only for the account they were read for, and only if you opt in; without that there is
no usage line. Either setting does:

```toml
[sumup]
usage = true     # default false: remember what `seat usage` reads, for this line
```

`[headroom] hint = true` remembers readings too, and also asks about other seats
(see [A seat with headroom](presets.md#a-seat-with-headroom)).

Inside a seat's session it shows only what concerns that seat: its handoffs, the tasks it sent, took or is meant for,
its own requests, sessions, findings and usage. An agent session that is no configured seat's is refused.

### Checks before a session

```console
$ seat check acme
seat acme
ok    seat      acme (claude, enforcement strict)
ok    folder    ~/code/acme/billing is its own
ok    identity  matches the pin
ok    login     a login is stored (`seat check acme --login` asks Claude Code whether it still lasts)
skip  skills    seatwise skills not installed
ok    version   seatwise 0.20.0, claude 2.1.334
ok    hooks     installed
ok    settings  preset build, fingerprint a1b2c3d4
warn  doctor    0 error(s), 1 warning(s) (`seat doctor`)
ok    sentinel  no suggestions
```

The seat is the one you name, else the session's seat, else the folder's owner, else `default_seat`. It changes
nothing in the seat (it only refreshes its own cache of slow results); a warning or failure names the command to look
at or fix it. `version` also warns when the session would use a setting your Claude Code is too old for.

`login` only looks whether a login is stored, here and at a start; one that has ended is still stored. With `--login`,
`seat check` asks Claude Code itself, whichever checks are configured (`claude auth status`) whether it still lasts and when it ends at the latest
(Claude Code 2.1.318 or later says so). It fails for one that has ended, and warns when Claude Code signs in another way
(an API key, for example) or gives no usable answer. Let it finish: Claude Code can renew the login while it answers, and
stopping it then can sign the seat out. For the same reason a session can't ask: run it in your own terminal. A login can be refused before that date, for one when it was revoked; only a
session finds that out.

To have every `seat run` do the same, turn it on (it is off by default):

```toml
[check]
enabled = true
output = "summary"     # quiet: only what is wrong; summary: one line more; full: every check
interval = "1h"        # how long slow results (version, doctor, sentinel) are reused
# checks = ["seat", "folder", "identity", "login", "skills", "version", "hooks", "settings", "doctor", "sentinel"]

[[seat]]
name = "personal"
check = { output = "quiet" }   # a seat can override enabled, checks and output

[[group]]
name = "shop"
paths = ["~/code/shop"]
preset = "build"
check = { enabled = true }     # so can a folder group, for its folders only; it wins over the seat
```

For one project, give its folder group the check instead:

```sh
seat group check on                   # the group of this folder; --group <name> for another
seat group check on --output full     # every check, and what `seat explain` would print
seat group check off                  # off here even when [check] is on
seat group check inherit              # back to what the seat and [check] say
seat group check                      # what the group sets
```

Claude Code clears the screen as it starts, so a Claude Code session also shows the check as a message at its top,
through a SessionStart hook passed to that session only; a resumed or compacted session doesn't repeat it. Codex
sessions keep the lines printed before the agent starts.

It never fails a start: refusing stays the guard's job. Cheap checks run every time, `login` among them, so a
sign-out shows at the next start. Slow ones (`version`, `doctor`, `sentinel`) are reused for
`interval` (5 minutes at most when they weren't ok, and until the config or seatwise changes); stale ones run, the
longest unchecked first, while a 50 ms budget lasts, so a start adds at most one check that overruns it and leaves
the others for later. An agent that doesn't print its version within 3 s is given up on. `full` also prints what
`seat explain` would. The cache holds statuses and messages, in seatwise's data folder. Nothing runs from
`seat shell-init`.

### Status line

```sh
seat statusline install acme
```

The line under the prompt then reads like this:

```text
acme · build@a1b2 · 5h 42% · 7d 61% · ctx 18%
```

- `build@a1b2` is the session's preset and settings fingerprint, as in `seat ps`. A session without a preset shows the
  seat's usage profile.
- The percentages come from the JSON Claude Code gives a status line. What an older version, or a plan without limits,
  doesn't send is left out.
- A status line you already had keeps running: it becomes `--then '<command>'`, gets the same input, and its output
  follows seatwise's. `seat statusline uninstall acme` puts it back as it was.
- Nothing is installed unless you run `install`. On Windows without Git Bash, keep `seat` in a path without spaces.

## Plans, usage and compaction

| Command | What it does |
|---|---|
| `seat profile <seat> [name] [--usage]` | Shows the seat's plan and the usage profile that fits it (`light`, `balanced`, `heavy`, or your own); with a name, applies it to the seat's `settings.json`. `--usage` also weighs this week's usage |
| `seat compact [seat\|all] [sharp\|standard\|lazy\|<tokens>\|off]` | When Claude Code compacts the conversation, enforced per seat. Without a value, shows it; `off` takes seatwise's value back |

```sh
seat profile personal                 # Pro: suggests light
seat profile acme heavy               # the client is on Team premium: use it
seat profile acme --usage             # one step lighter when this week is mostly used
seat compact acme sharp               # compact at 150K tokens, the sharpest
seat compact all standard             # every seat that sets none of its own
seat compact personal 250k
seat run --with lazy acme             # one long session that compacts as late as it can
```

More in [Plans and usage](presets.md#plans-and-usage) and [Compaction tiers](presets.md#compaction-tiers).

## Share skills and agents

| Command | What it does |
|---|---|
| `seat share [seats]...` | Copies each seat's `share` items (skills, agents, commands) from the shared folder now. Also done on every start |
| `seat share --adopt [seats]...` | First moves the skills that tools leave in `~/.claude/skills` and `~/.agents/skills`, which no seat reads, into the shared folder, and adds them to the seats' `share` |
| `seat skills install [seats]... [--replace-edited]` | Leaves the skills you edited and names them, unless `--replace-edited`. Installs the seatwise skills as the `seatwise` plugin: `/seatwise:hybrid`, `/seatwise:terminal`, `/seatwise:handoff`, `/seatwise:status`, `/seatwise:home`. A plugin you turned off in the seat's settings is turned on again by this command only. Refused when the seat has a plugin marketplace of its own called `seatwise`. Exits with 1 when Claude Code didn't register the plugin; then it registers when the next session starts |
| `seat skills show <name>` | Prints one of those skills as it would be installed |
| `seat home init <seat> [path]` | Creates or adopts the seat's home repo (its skills, `AGENTS.md`, and pointers to its other repos) and gives it to the seat. It ends with what to do next: how to start there, and how to give the folder a preset |
| `seat home sync [seats]...` | Rewrites the home repo's "Other repos" pointers from the seat's folders |

A code-review skill you wrote once, used by both seats:

```toml
[[seat]]
name = "acme"
share = ["skills/code-review", "agents"]
```

```sh
seat share                    # copy it in now instead of on the next start
```

A skill installer dropped files into `~/.claude/skills`, where no seat looks:

```sh
seat share --adopt
```

A home repo, so one session on the client seat knows about all of the client's repos:

```sh
seat home init acme ~/code/acme/home
seat run --home acme
```

## Use-case presets

| Command | What it does |
|---|---|
| `seat preset list` / `seat preset show <name>` | Every preset (the built-in `explore`, `build`, `review`, `quick` and `housekeeping`, and your own), and one preset's resolved settings |
| `seat preset new <name> [--from p] [--description d]` | Builds a preset step by step; only valid choices are taken |
| `seat preset edit <name>` | Changes one the same way, keeping comments in the config |
| `seat preset set <name> <key> <value>` / `seat preset unset <name> <key>` | Changes one setting or environment variable; refused when Claude Code wouldn't take it there |
| `seat preset profiles <name> [profiles]...` | The usage profiles a preset builds on, in order; none clears them |
| `seat preset options <name> [words]... [--experimental]` | What the preset can take now, with values |
| `seat group add [path] [--name n] [--preset p\|none] [--apply session\|project] [--sources user,local]` | Gives a folder a preset. On a terminal it asks for what isn't given, the apply choice as 1) session or 2) project; an answer it doesn't know is asked again, and Enter takes the default |
| `seat group set <name> [--preset p\|none] [--apply session\|project] [--sources s\|all]` | Changes a group in place. `group add` with a name that is taken says to use this |
| `seat group list` / `seat group remove <name>` | Folder groups |
| `seat group check [on\|off\|inherit] [--group n] [--output quiet\|summary\|full]` | The start-up check in a group's folders; without a state, what the group sets |
| `seat settings search [words]... [--experimental] [--env] [--all]` | Every Claude Code setting and environment variable, from the settings catalog |
| `seat settings show <key>` | What a setting does, where Claude Code honors it, and how to set it in a preset |
| `seat settings check [name] [--file f] [--target session\|local\|user]` | Checks a preset, profile or settings JSON file against the catalog |

In client repos where you mostly review pull requests, start sessions in plan mode with the heavy profile:

```sh
seat group add ~/code/acme --name acme-review --preset review
seat explain ~/code/acme/billing      # confirm: preset review, permission mode plan
```

For one legacy repo inside it whose committed `.claude/settings.json` you don't trust:

```sh
seat group add ~/code/acme/legacy --name legacy --preset none --sources user,local
```

Your own preset for infrastructure work, built one setting at a time from a script:

```sh
seat preset new ops --from build --description "Infra: asks before every edit"
seat preset set ops permissions.defaultMode default
seat preset options ops effort        # which effort values it can take
seat settings check ops
```

Finding a setting you half remember:

```sh
seat settings search thinking
seat settings show CLAUDE_CODE_EXPERIMENTAL_CODE_MODE
```

More in [Presets and folder groups](presets.md#presets-and-folder-groups).

## Desktop app and terminals

| Command | What it does |
|---|---|
| `seat desktop [seat]` | Starts the Claude desktop app on a seat (macOS), with its own data folder, unless it already runs. Without a seat, lists the running instances |
| `seat desktop <seat> --quit` / `--restart` | Quits the seat's desktop window as Cmd-Q does (it saves its state and stops its Code sessions) and waits until it has gone; `--restart` then starts it on the seat. For a window opened from the Dock on the seat's folder, or one with an older setup |
| `seat desktop <seat> --own-folder` | Moves a seat's desktop data out of the app's usual folder into `Claude-<seat>` (the app must be quit), so a Claude opened from the Dock can't land on it |
| `seat desktop --update [--yes] [--anyway] [--timeout min]` | Updates the app while several seats run it: quits their windows, lets one update alone, starts the others again, and quits the window the updater then relaunches without a seat (other windows without a seat are left alone). Does nothing when no update is downloaded, unless `--anyway`. Without `--yes` it only says what it would do (see [desktop](desktop.md#the-desktop-app-on-a-seat-macos)) |
| `seat update [--yes]` | Updates every Claude Code CLI on `PATH` through what installed it: Homebrew, npm or Anthropic's installer. What the installer leaves is its own to clean up, by your settings for it (Homebrew's `HOMEBREW_NO_INSTALL_CLEANUP`); only npm is given a download cache of its own, which is removed afterwards (killed halfway, a `seatwise-npm-…` folder can stay in the temporary folder). Left alone, with the reason: any other kind of install (WinGet, apt, dnf, apk, npm on Windows), which isn't started either; a cask pinned in Homebrew; an npm that would skip Claude Code's install script (npm 12 without `allow-scripts`, or `ignore-scripts`) or its optional package (`omit=optional`), or whose global folder is another; and Anthropic's installer when your seats' settings ask for different release channels, since they share the program. A cask stays on its channel; npm gets `@latest`. The desktop app is only named: `seat desktop --update` updates it. Seats and projects aren't changed: it names seats with outdated hooks, which their next start puts back, and outdated skills. Claude Duet updates itself (Claude Duet > Check for Updates). Without `--yes` it only says what it would do |
| `seat doctor --desktop` | The desktop instances running, and recent warnings and errors from their shared log, each with the instances that were running then |
| `seat term [--seat s] [--dir d] [--with p] [--home] [--print] [-- args]` | Opens a terminal window running the seat's CLI in a project. Inside a session it takes that session's seat and project. In the desktop app, the `terminal` and `hybrid` skills open it in the app's own Terminal panel instead (with `--print`) |
| `seat hybrid [--seat s] [--dir d] [--link] [--preset p] [--with p] [--check] [--no-open] [--print] [--json]` | Sets up the CLI side of a project next to the desktop app (folder, skills, preset), then opens a terminal on the same seat |
| `seat url [--copy] <url>` | Opens a link the way the current seat's `link` setting says. Inside sessions, `BROWSER` points here |

The client's desktop app and your own, side by side, each with its own login:

```sh
seat desktop acme
seat desktop personal
seat desktop                  # which instances are running now
```

When you're chatting in the desktop app and need the CLI for a long test run on the same project:

```sh
seat hybrid --check                   # what's set up already, changing nothing
seat hybrid --link --preset build     # give it to the seat, add a preset, open the terminal
seat term --print                     # just print the command, for your own terminal app
```

Inside the desktop app, `/seatwise:terminal` or `/seatwise:hybrid` does the same. More in
[Desktop app, terminal and home repos](desktop.md).

### Handoffs

Hand work from a dialog (the desktop app, or any session) to a terminal session on the **same seat**, and read the
result back.

| Command | What it does |
|---|---|
| `seat handoff start --goal <line> [--brief-file f] [--worktree auto\|always\|never] [--seat s] [--dir d] [--with p] [--print]` | Writes a brief (`-` reads standard input) and opens a terminal session that follows it. Notes go to standard error; `--print` prints the command instead |
| `seat handoff status [id] [--json]` | Where one stands: state, last message, commits, latest calls. Without an id, all of them |
| `seat handoff list [--json]` | All handoffs; inside a seat's session, that seat's |
| `seat handoff show <id>` | The summary: report, commits, changes, commands run, open questions, how to continue |
| `seat handoff watch <id> [--interval s] [--wait s]` | Prints new calls and turns until the session ends. Fails if none has started after `--wait` seconds (120; 0: no limit) |
| `seat handoff reply <id> [message] [--brief-file f] [--with p] [--print]` | Writes a follow-up. A session that ended is resumed with it (once Claude Code has deleted its transcript, a new one starts with the brief and the follow-ups); for one that still runs, prints the line to send it |
| `seat handoff close <id> [--remove-worktree]` | Done with it. `--remove-worktree` removes its git worktree, unless it has uncommitted changes; the branch stays |

```sh
seat handoff start --goal "Fix the retry backoff" --brief-file brief.md
seat handoff status
seat handoff show h-1202-fix-the-retry-backoff
```

How it works, and what isn't covered: [Handoffs](desktop.md#hand-work-to-the-terminal-and-read-it-back).

## Keep settings in check

| Command | What it does |
|---|---|
| `seat sentinel [seats]... [--here] [--notify] [--quiet]` | Looks for settings that cost more than they need to. It reports and never changes anything |
| `seat sentinel rules` | The rules it checks |
| `seat sentinel ignore [<rule>[@<folder or seat>]]` / `seat sentinel unignore <entry>` | Silences a suggestion (in `sentinel.ignore`) or brings it back; without an entry, lists what is silenced. A relative folder (`allow-list@.`) is read from where you type it and stored in full. Silencing is refused from inside a session. Projects unused for `sentinel.idle_days` (90) are left out of full runs |
| `seat sentinel install [--dry-run]` / `seat sentinel uninstall` | Runs it every `sentinel.interval` in the background (launchd, a systemd user timer, or Task Scheduler), one job per computer user. `uninstall` stops it whichever config set it up, and exits with 1 while the system still has it. A job under that name that isn't as seatwise writes it, or whose file is a link, stays, and both exit with 1 |
| `seat sync restore <seat>` | Swaps the files listed in `track` back to their previous snapshot; run it again to undo |
| `seat tui` (or `seat edit`) | Full-screen settings, in a terminal only: seats, agents, folder groups, and a Settings tab with the general settings (the sentinel, how presets apply, enforcement) and the presets, each section under a heading row; and the team's tasks, requests and vault. `w` writes, keeping comments; quitting with unsaved changes asks first. What the selected row has that can be changed is at the top of its card, changed in place: a switch flips, a choice lists its values with the current one marked, a text asks with the value as it is, a button does it; `tab` walks them, enter changes the one in focus, esc goes back to the list, and each one's key works from anywhere in the tab. The bar's buttons are what can be done to the row, `.` (or a right-click) opens them as a menu, `m` (or dragging the row) moves it onto a target, `?` lists every key. The mouse clicks tabs, rows, values and buttons, scrolls, and resizes the list by its edge. The Seats tab also shows what runs on each seat: it starts (`d`), quits (`x`) and restarts (`R`) a seat's desktop app and opens a terminal on it (`t`); quitting and restarting a running app ask first. Its `app` row says what the app's updater has downloaded (seatwise doesn't ask for the latest version); `U` takes the seats through the update as `seat desktop --update --yes` does, after a yes, in the background with a throbber and its progress in the card, and quitting waits for it. It is refused from a panel inside the desktop app, which the update would quit, and when that can't be told; `c` copies the command for macOS Terminal. The mouse belongs to the screen, so hold Option (macOS) or Shift while dragging to select text |

```sh
seat sentinel --here                  # just this project and its seat
seat sentinel install --dry-run       # see the schedule before installing it
```

Sessions ran `/model` and answered "always allow" one too many times, and the seat's `settings.json` drifted. With
`track = ["settings.json", "CLAUDE.md"]` in the config, every start snapshots those files and reports a change:

```sh
seat sync restore acme                # back to the last snapshot
seat sync restore acme                # changed your mind: swap again
```

The copies are kept in seatwise's data folder, readable only by you, for the seat's name and folder together: a new seat
of an old name starts without any. Copies seatwise 0.21.1 and before made are kept by the name alone, so they aren't
used: `seat sync restore` says where they are. Files that hold a login are never copied, even when `track` names them or
a link that leads to one.

## For tools and scripts

`owner`, `sumup`, `list`, `ps`, `explain`, `check`, `sessions`, `clean`, `doctor`, `handoff list`, `handoff status`, `team`, `team tasks`, `team requests`, `team chart` and `vault list` take `--json` for orchestrators and scripts that start agent sessions
themselves. The schema, the exit codes and how an orchestrator should start sessions are in [docs/json.md](json.md).

```sh
# which seat should a worker start in this checkout?
seat owner ~/code/acme/billing --json

# a scheduled check that the setup is still sound
seat doctor --json > doctor.json || echo "seatwise found problems"
```

What scripts can rely on from 1.0 on is in [Stability](stability.md). These variables change where seatwise looks:

| Variable | What it sets |
|---|---|
| `SEATWISE_CONFIG` | the config file |
| `SEATWISE_DATA` | the data folder: snapshots, logs and records |
| `SEATWISE_CLAUDE`, `SEATWISE_CODEX` | the program to start for Claude Code and Codex, instead of the one on `PATH` |

`seat hook prompt` and `seat hook tool` are the guard hooks themselves. `install-hooks` writes them into each seat's
`settings.json` and Claude Code runs them, so you never call them by hand. The other `seat hook` commands are given to
one session at a time, in its `--settings`: the [operation log](presets.md#logging-what-a-session-does), a
[handoff](desktop.md) and [comments only at the end](presets.md#comments-only-at-the-end).

## Codex (ChatGPT) seats

A seat with `agent = "codex"` runs the Codex CLI with its own `CODEX_HOME` (its `auth.json` and `config.toml`).
Folders and link handling work the same; hooks go to `hooks.json`, and Codex asks you to approve them once
in `/hooks`. Enforcement doesn't work the same: its hooks can't ask, so where `warn` would ask, the call is blocked (not yet seen in a live Codex session). The tool hook scans every path in Codex's tool input, including `apply_patch` file headers. `seat list`
shows the ChatGPT plan, or "API key" for a seat signed in with an OpenAI API key (seatwise only checks that a key is
there; it never reads or keeps it). An API-key login has no account to pin, so the org and email checks don't apply to
it. Usage profiles and `seat usage` are Claude Code only. The exact Codex hook input is not yet checked against a real
Codex install, so treat the guard on Codex as best effort for now.
