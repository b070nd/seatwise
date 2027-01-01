# Security model

[← docs](README.md) · [README](../README.md)

seatwise keeps several agent accounts ("seats") from crossing into each other's work. It is a guard against
mistakes, such as a session on the wrong account or in the wrong folder, not a sandbox against a hostile process.

## What it protects

- **Folders.** With enforcement on (`warn` or `strict`), the `PreToolUse` hook checks file tool calls (Read, Edit,
  Write, Glob, Grep, LS, NotebookEdit) against the folders, nested ones included, and scans shell commands for absolute
  and home-relative paths, plain relative ones and `cd`. The other seats' setup folders, seatwise's config and data and
  every login file are closed too, and settings files take only a few harmless changes (relative paths, `cd`, closed
  files and settings files: not yet seen in a live session). On Claude Code, `warn` asks you first; `strict` blocks.
  It is not complete: see [Limits](limits.md#limits-what-is-enforced-and-what-isnt).
- **Checked at start.** A guarded seat starts only with its hooks in place. Missing or outdated hooks (another `seat`
  binary, seat name or hook contract) are put back before the session starts; a `strict` seat whose hooks can't be
  put back doesn't start. Changing enforcement through seatwise (the TUI, or a hand edit followed by
  `seat team sync`) installs, refreshes or removes the hooks right away. A hook that fails to run later is a [limit](limits.md#limits-what-is-enforced-and-what-isnt).
- **Guard variables.** `SEATWISE_FORCE=1` gets one start past the start checks (to run `/login` on a
  seat signed into the wrong org), and only when typed in a terminal: inside an agent session, in a hook, or without
  a terminal it is ignored, and the hooks of a forced session still check it. The tool hook treats a shell command
  that sets or clears `SEATWISE_FORCE`, `SEATWISE_SEAT`, `SEATWISE_CONFIG`, `SEATWISE_REVEAL`, `CLAUDE_CONFIG_DIR` or
  `CODEX_HOME` (`VAR=1 claude`, `env -u`, `export`, `unset`, `bash -c '...'`, PowerShell's `$env:`) like a reach
  into another seat's folder, and so does a plain command that removes the variables telling a session from you or
  starts an agent without its hooks (not yet seen in a live session). It reads the command as written, so other ways
  of writing it get past.
- **Environment.** Logins and identities from whatever started seatwise (`ANTHROPIC_API_KEY`, `*_TOKEN`,
  `CLAUDE_CODE_ACCOUNT_UUID`, `CLAUDE_CODE_USER_EMAIL`, `CLAUDE_CODE_ORGANIZATION_UUID`, ...) never reach the agent,
  nor the other agent's config folder. Started from inside an agent session (a desktop Code session, for one), none
  of that session's wiring (`CLAUDECODE`, `CLAUDE_CODE_*`, `ANTHROPIC_*`, `CODEX_*`) does either. Settings you export
  in your own shell, such as `ANTHROPIC_MODEL` or `CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG`, pass when you start from that
  shell. Which documented variable is a login comes from the settings catalog (`login = true`); one it does not know
  is judged by its name (`TOKEN`, `KEY`, `ACCOUNT`, ...).
- **Organizations.** A seat can be pinned to an org and email. A different login is reported at launch and, with
  enforcement on, in prompts.
- **Links.** A seat's links, including `/login`, can go to a chosen browser or profile, or to the clipboard.
- **Account identifiers.** Org UUIDs, org names, emails and account ids never leave the computer through seatwise:
  - Whenever an agent runs seatwise, or its output is piped, they are replaced by placeholders such as `<org:work>`.
  - Hook messages never contain them.
  - `SEATWISE_REVEAL=1` only works outside an agent.
- **Handoffs.** A handoff's briefs, last message and summary are kept in the data folder, passed through the same
  redaction; its state files also hold folder paths and the session's id. Its session starts through `seat run`, on
  the seat of the session that wrote it, and its summary runs git without the programs a repository can name.
  `seat handoff close --remove-worktree` also looks at the config only the worktree reads, and leaves to you a
  worktree whose config has `includeIf` entries or whose place is a link.
- **Task worktrees.** `seat team work --worktree` runs git outside any session, on a repository sessions can write
  to. Hooks (files or config), content filters (Git LFS too, so its files stay pointers until the session fetches
  them), fsmonitor and every transport are off for it. A repository whose own config has `includeIf` entries gets no
  worktree, nor does one that is reached through a link or names a work tree elsewhere, or whose config has a filter or
  hook name that isn't UTF-8. A strict seat gets none of a repository that holds another seat's folder, or whose git
  directory (a `.git` file can point anywhere) isn't in a folder it may start in, or links to or borrows objects from
  another seat's folder. Config changed while git is running isn't covered.
- **Moving a session.** `seat session move` is the one command that carries a conversation from seat to seat. A person
  runs it. It copies only the session's transcript and the folder beside it (plain files: no symlinks, and no hard
  links except on Windows, where they can't be told apart), and goes across orgs, or into a seat that may not work in the session's folders, only with `--force`.
  What a session worked in, and in which org, is taken from what its transcript records and from today's logins: files
  it read elsewhere, or an account it used before, don't show. `seat session resume` starts a moved session without
  Claude Code's question about going on with another account (`CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG`), and only one
  that `session move` recorded; every other start keeps the question.
- **Logs.** The run logs and `hooks.log` in the data folder hold folder paths and seat names, redacted like all
  output, and never identifiers, credentials or a session's arguments.
  - `operations.log` is the exception. Tool calls go there only with `log_operations = true`, global, per preset or for
    handoffs (all off by default); `seat session move` is recorded there always. With tool calls on, it keeps the
    commands a session ran as written, so it can hold whatever a command held. Known account identifiers, UUIDs and
    email addresses are replaced; other secrets typed into a command can't be recognized. Keep it private or leave it off.
- **Prompt history.** `seat init` and the sentinel (for `sentinel.idle_days`) read a Claude Code folder's
  `history.jsonl` and keep only each entry's folder and time, in memory; what was typed is neither kept nor shown.
- **Tokens.** seatwise never prints, stores or refreshes a login token. `seat usage` sends a seat's token only to
  Anthropic's usage endpoint, the host Claude Code itself sends it to, and refuses any other host. The headroom hint
  keeps percentages and reset times in the data folder for 10 minutes, and a call from an agent's team tools only reads
  those.

- **Cleaning up.** `seat clean` only reports. `--apply` renames into the trash, only inside your home folder, never
  `~/.claude` or `~/.codex`, and is refused from a session. `--project` rewrites one project's
  `.claude/settings.local.json` and refuses the home folder and anything in, or linked into, `~/.claude`, `~/.codex`
  or a seat's config folder. It reads sizes from file metadata. `--keychain` lists item
  attributes (`security dump-keychain` without `-d`), keeps only the names of Claude Code's login items, and never
  reads a secret or removes an item.
- **Teams.** With roles in the config, seats exchange only what the team tools carry: messages, tasks and the
  shared sources their roles name. Everything else stays denied.
  - Nothing is allowed without a `[[rule]]`. A source path can't leave its folder (no `..`, links followed and
    checked).
  - A session's tools serve its own seat only: `seat mcp --seat <seat>` and `seat vault run` refuse when the session's
    environment says another seat.
  - Approving a request, managing the vault and changing a seat's sandbox are refused from inside a session.
- **Sandboxes.** A seat's `sandbox` level (`read`, `write`, `full`), made stricter by its roles' levels, is written into
  the agent's own sandbox setting (Claude Code's `sandbox` settings, Codex's `sandbox_mode`) and passed again with every
  Claude Code session, after presets and profiles. A seat whose sandbox can't be written doesn't start. The boundary is
  the agent's: Claude Code's sandbox covers Bash and the commands it starts, and `read` also denies its file-writing
  tools. The levels limit writing, not reading.
- **Secrets.** Vault secrets live in the macOS keychain (elsewhere in a file only you can read). They are passed to
  `security` as hex on its standard input, never on a command line.
  - They are filled in only when a connector starts, in that connector's environment.
  - Unless an entry says `export = true`, they never reach the config, a seat's files or a session.

## MCP servers, plugins and their tokens

What seatwise copies or writes, read from its code:

- A seat's own MCP server registrations (in its `.claude.json`) are not copied to another seat; a server that a plugin
  brings goes where the plugin is copied. A seat's team tools and granted connectors are registered in that seat's own
  folder, with the agent's own command.
- `seat add --from` copies `settings.json`, `CLAUDE.md`, skills, agents, commands, output styles and plugins. It leaves
  out of the settings `apiKeyHelper`, `awsAuthRefresh`, `awsCredentialExport`, `forceLoginMethod`, `forceLoginOrgUUID`
  and the `env` entries that sign a session in (an agent's `*_KEY`, `*_TOKEN`, `*_SECRET` or account variables,
  `ANTHROPIC_CUSTOM_HEADERS`, AWS credentials), and `plugins/data`. It names what it left. A settings file that isn't a
  JSON object isn't copied. Into a folder that already holds something, only what is missing there is copied.
- `share` refuses the files of either agent that hold a login, history or guard hooks (Claude Code's `.credentials.json`
  and `settings.json`, Codex's `auth.json`, `config.toml` and `hooks.json`, and others), in any spelling, and a copy
  that a link in the seat's folder would lead to one of them, to another seat's folder or project, to a folder closed to
  every seat or to seatwise's own files.
- It does not look inside anything else: another secret in `env` (a `GITHUB_TOKEN`, say), in a hook command, a plugin's
  non-secret options or any copied file goes with the copy. So does whatever you put in the shared folder for `share`.

What the hosts say, in their documentation as read on 2026-12-05:

- Claude Code keeps its login per config folder: with `CLAUDE_CONFIG_DIR` set it uses a `.credentials.json` under that
  folder, and a macOS keychain entry keyed to it
  ([authentication](https://code.claude.com/docs/en/authentication)).
- claude.ai connectors come with a claude.ai login, so they follow the account a seat is signed into
  ([MCP](https://code.claude.com/docs/en/mcp)).
- Secret plugin options go to "the platform's secure credential store"
  ([plugins](https://code.claude.com/docs/en/plugins-reference)).

Not established, so don't rely on either answer: whether MCP sign-ins (OAuth) or secret plugin options are separate per
config folder or per `CODEX_HOME`. The pages read didn't say, and it hasn't been tried.

## What it does not protect against

seatwise is built against mistakes and against an agent wandering off: a session on the wrong account, in the wrong
folder, or reaching into another seat's folders. It is not built to stop a session that is trying to get around the
guard. It does not protect against:

- **A hostile program, or a session working against the guard.** The guard is not a sandbox. A sandbox
  (`seat sandbox`), the agent's own, limits what commands can write; it doesn't stop them reading.
- **Everything the hooks don't see or can't read**, such as runtime-built shell paths, what an MCP server
  reads on its own and, below `strict`, a hook that fails to run. The list is in [Limits](limits.md#limits-what-is-enforced-and-what-isnt).
- **The agent binary.** seatwise trusts the `claude` and `codex` it finds on `PATH` (or in `SEATWISE_CLAUDE` /
  `SEATWISE_CODEX`). It doesn't verify them.
- **The network.** Sessions can reach any host the agent can.
- **Other programs, and you.** Anything other than the agent sessions can open any folder.
- **Anyone who can edit** seatwise's config, a seat's settings files or the `seat` binary. The tool hook refuses the
  plain ways a session would change the config or settings files (not yet seen in a live session); a script or another
  program isn't stopped, and nothing closes the binary. Such edits can change or remove the hooks. A guarded seat
  puts them back on its next start, but a running session isn't watched.
- **Messages between sessions.** Claude Code's session messaging is scoped to the operating-system user, not to
  the seat, so a session of one seat can send a message into another seat's session. The guard doesn't see it.
  `"crossSessionInbound": "hold"` in a seat's settings.json holds such messages with a notice (`"refuse"` drops
  them); it applies to messages from any session, the seat's own included. `seat doctor` points at seats that don't
  set it, and changes nothing.
- **A compromised account or host.**
- **Changes in the hosts.** See [Host compatibility](#host-compatibility).

## Host compatibility

The parts seatwise relies on belong to the hosts: the hook events and their input, `CLAUDE_CONFIG_DIR` and
`CODEX_HOME`, the settings and hooks files, and the desktop app's data folders. They can change with any release.

- Each hook command carries the hook contract it was written for (`--contract 1`). `seat doctor` names a seat whose
  hooks were written for another contract, and `seat run` puts them back.
- The `host-compat` workflow runs every week, and on changes to the hook code, against the latest Claude Code and
  Codex releases. It starts both on a guarded seat (`tests/host.rs`), checks that the hooks are written and current,
  and validates the `settings.json` seatwise writes against Claude Code's published settings schema.
- That needs no account, so it can't show that a signed-in session fires the hooks. That is checked by hand before
  each release (CONTRIBUTING.md). [Stability](stability.md#what-has-been-seen-in-real-use) lists what has been seen.

## Defaults

- Enforcement is off until you choose a level.
- Links go to the system default.
- Nothing is scheduled.
- The `claude` override and the shim are opt-in.
- A per-repository file naming a seat is not supported on purpose: anyone can commit one, and it would let a cloned
  repository choose its own seat.
