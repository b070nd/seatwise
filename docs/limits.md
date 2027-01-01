# Good to know

[← docs](README.md) · [README](../README.md)

The small print: what to expect, what is checked and what isn't, and what seatwise leaves out on purpose.

## Everyday notes

- <a id="changes-are-yours"></a>**Changes are yours, sessions read** (not yet seen in a live session). Inside a
  session, `seat` refuses (exit 3) every command that changes seats, folders or the guard: `link`, `unlink`,
  `import`, `enable`, `disable`, setting a `guard` level, `install-hooks`, `doctor --fix`, `init`, `add`, `remove`,
  `uninstall`, `login`, `pin`, `home init`, `hybrid --link` and `--preset`, `share`, `skills install`, `desktop --own-folder` and
  `--update --yes`, `update --yes`, setting a `profile`, `compact` or `sandbox`, changing presets, folder groups,
  shell commands or the vault, `shim`, `statusline install` and `uninstall`, `sync restore`, `sentinel install`, `uninstall`, `ignore`
  and `unignore`, `clean --apply` (pruning an allow list included), `session move` and `resume`, setting up, switching or taking
  down a team and deciding its requests, and `tui`. No setting hands them back. Commands that only read run, such as
  `seat list`, `owner` and `doctor`; `seat sessions` is the exception and is refused too. This holds with
  enforcement off too.
- **Exit codes** say why a command failed: 1 failure, 2 usage error, 3 refused by the isolation guard (wrong or closed
  folder, wrong org), 4 no such seat, preset or group. An error may add a `resolution:` line with what to do.
- **Logs.** Every `seat run` and every failing command writes a run log in `<data dir>/logs` (the newest 50 are kept;
  a failure ends with `log: <path>`). Hook blocks and warnings go to `hooks.log`; `seat log` shows the latest. With `log_operations`, every tool call of a Claude Code session seatwise starts goes to `operations.log` (`seat log --operations`); only calls that ran are logged, not refused ones, and Codex seats and sessions started without seatwise aren't covered. Lines
  hold folder paths and seat names, redacted like all output, and never a session's arguments.
- **Starting another seat from inside a session** is refused under `strict` when the current folder belongs to the
  current seat: `claude-<other>` checks the folder the same way. Start it from that seat's folder or a shared start
  folder.
- **The first start of each seat** asks Claude Code's one-time questions (trusting the folder, the theme) again: every
  seat has its own config folder.
- **Sleep.** A session seatwise starts holds off idle sleep until it exits (macOS, `caffeinate -i`, the same hold
  `caffeinate` gives any command); the display may still sleep, and closing a laptop's lid still puts it to sleep.
  `keep_awake = false` in the config turns it off. A plain `claude` started without seatwise doesn't get it.
- **Terminals that were already open** keep their old functions and aliases. Run `eval "$(seat shell-init zsh)"` again
  there, or open a new one.
- **The desktop app's sessions** may point `XDG_CONFIG_HOME` into their scratch workspace; seatwise ignores such
  folders and keeps using `~/.config/seatwise`.
- **A desktop session started without a folder** works in a scratch workspace the app makes in `scratch-workspaces`
  directly in the seat's own app data (`~/Library/Application Support/Claude-<seat>/scratch-workspaces/…`), a new one
  each time. Everything inside that folder counts as the seat's, as if it were a folder entry: the guard lets that seat
  work there and keeps the other seats out; nothing to link. A folder entry inside it, or at it, decides instead, the
  innermost one winning as usual; an entry around it (a closed `~/Library`, say) does not. Only when exactly one Claude
  Code seat uses that app data folder: two seats sharing it get nothing implicitly, and a folder entry decides. Only
  what is inside `<app data>/scratch-workspaces` counts: not that folder itself, not a look-alike such as
  `scratch-workspaces-demo`, not a `scratch-workspaces` deeper down. A linked git worktree inside it counts as any other:
  see below. For the vault such a workspace is outside every project: the default
  environment, no project's values, and `seat vault pull` refuses there. Not yet seen in a live session.

## Limits (what is enforced and what isn't)

- Enforcement is off unless you turn it on. Without it, folders only decide which seat `seat run auto` picks.
- The guard catches mistakes. It doesn't stop a session that is trying to get around it.
- File tools (Read, Edit, Write, Glob, Grep, LS, NotebookEdit) are checked against the folders, nested ones included,
  and symlinks are followed; on macOS and Linux before a `..` that comes after them (not yet seen in a live session).
- Folders are told apart by their paths. On macOS a folder's `/System/Volumes/Data/…` spelling counts as the folder
  (not yet seen in a live session); its `/.vol/<device>/<inode>` spelling and a hard link to a file in it aren't
  recognised. macOS and Windows ignore case here, so on a case-sensitive volume two folders whose names differ only in
  case count as one. On Linux case counts, on a mount that ignores it too.
- A linked git worktree (`git worktree add`) also answers to its repository: a seat doesn't start in it or touch it when
  the repository's git directory is another seat's or closed to every seat, whatever folder the worktree is in, a
  scratch workspace included. Shared repositories and ones assigned to nobody stay as the folder says. A `.git` file
  that can't be read or names no git directory, a `.git` that is a pipe, a socket or a device (not read), and a
  folder that can't be searched for one, are refused (`strict`) or asked about (`warn`). Not yet seen in a live session.
  A worktree is judged by the repository path its `.git` file names, even if that repository has since moved. Only the
  nearest `.git` counts, and only a linked worktree's: a submodule or another repository inside a worktree, a `.git`
  file that points straight at another repository, and what git reads on its own, aren't followed.
- Shell commands (Bash, PowerShell) are scanned for absolute and home-relative paths. Relative paths written plainly,
  such as `../other`, and `cd` are followed too (not yet seen in a live session). Paths built at runtime, wildcards,
  and what a script or another program opens are not caught.
- MCP tool calls are checked only for values that are a path as a whole (absolute, home-relative or `file://`) and
  for plain `path` and `file_path` keys, not for what the server reads on its own (not yet seen in a live session).
- Not checked: other tools, files attached to a prompt with `@`, and commands a skill runs while it loads. A
  `tool_matcher` of your own replaces the built-in one, MCP tools included.
- Closed to a guarded session besides folders, to read and to change (`strict` refuses, `warn` asks; not yet seen in a
  live session): the other seats' setup folders, seatwise's config and data (bar the briefs and summaries of its seat's
  own handoffs) and every seat's login files, its own included. It is checked on the same paths as folders, with the
  same gaps; a search or a command on a folder that holds one of the single files (a login file, the config) isn't
  refused for that.
- Settings files (the seat's own and any project's `.claude/settings.json` and `settings.local.json`, Codex's
  `config.toml` and `hooks.json`) a guarded session may read. With Claude's file tools it may change `model`,
  `effortLevel`, `theme`, `language` and `outputStyle` and add `permissions.deny` or `ask` rules; any other change,
  a plain shell command that writes one and any change to Codex's is refused (`strict`) or asked (`warn`; not yet seen
  in a live session). Writes by a script, another program or an MCP server aren't caught.
- seatwise tells a session from you by environment variables the agent sets. A guarded seat's tool hook recognises
  plain commands that remove them (not yet seen in a live session); other ways aren't recognised, including where
  seatwise says only a person may do something.
- The guard's variables (`SEATWISE_FORCE` and others) are only recognised when a command sets or clears them in a
  plain form. A command that builds them at runtime, or hands them to a script, an interpreter or a shell's input,
  isn't read.
- Claude Code settings, a repository's included, can turn hooks off, and an agent can be started without them. The
  hook refuses the plain command-line forms of that (not yet seen in a live session), not what a script does or what a
  settings file passed on the command line holds.
- Under `warn`, a hook that can't start, crashes or runs out of time doesn't stop the call: Claude Code lets it
  through. Under `strict` the hooks ask Claude Code to block then (`onFailure`, Claude Code 2.1.295 and later; not yet
  seen in a live session). Starting clean again is yours to do, from your own terminal.
- Codex seats: its hooks can't ask, so where `warn` would ask, the call is blocked. A Codex hook that fails to run
  doesn't stop the call. The guard hasn't been seen working in a live Codex session.
- A [sandbox](commands.md#sandboxes) limits what commands can write. It doesn't stop them reading other seats' files.
- Claude Duet isn't covered. It is an app of its own that runs no hooks: it reads the folders added in its Settings >
  This Mac, whichever seat they belong to, and with computer use on it can change files through the apps you allow.
  `seat doctor` says so when it is installed and a seat is guarded. Which account it is signed in to, seatwise doesn't
  look at.
- The hooks guard agent sessions. They don't stop you, or other programs, from opening the folders.
- For seats whose `link` is not `"system"`, `BROWSER` is set to the `seat` binary; keep it installed at a path without spaces.

## What seatwise leaves out, on purpose

- **Switching accounts automatically when one runs out of quota:** it moves work across the line seatwise exists to
  keep. `seat usage` shows the numbers; which seat to use stays your call. Moving one session is something you do
  yourself, with `seat session move`.
- **A per-repo file naming the seat** (`.claude-profile` and the like): anyone can commit one into a repository, so under
  enforcement it would let a cloned repo choose its own seat. Folder ownership lives in your config only.
- **Changing `CLAUDE_CONFIG_DIR` on `cd`:** it leaks into every program started from that shell. Use `claude-<seat>`,
  `shell.override_claude`, or the shim.
- **Linking (symlinking) shared items:** copies work the same on every OS and can't be edited from one seat to change another.

## Privacy: identifiers stay on this computer

Org UUIDs, org names, emails, account ids and login tokens are read only from your own machine's files.
- When seatwise runs under an agent (Claude Code, Codex, or a session seatwise started) or its output isn't a
  terminal, every identifier is replaced by a placeholder naming its seat (`<org:work>`, `<email:work>`), and any
  other UUID or email address by `<uuid>` / `<email>`. Hook messages, which reach the model, never contain them.
- `SEATWISE_REVEAL=1` shows them when you pipe output in your own shell. It has no effect under an agent.
- Tokens are never printed. `seat usage` sends a seat's token only to Anthropic's usage endpoint, the same host
  Claude Code sends it to; seatwise refuses any other host.
- The skills tell agents not to read seatwise's config or any seat's account files.
