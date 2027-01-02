# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### After updating

- `seat sentinel install` and `uninstall` exit with 1 when the background job's file is a link. It stays, and is named.

### Fixed

- `seat shim`, `seat uninstall` and `seat doctor --fix` took a `claude` in the shim's folder for seatwise's when only the
  program in it was yours. It has to run `seat`, and nothing else.
- `seat sentinel install` wrote through a link in the place of its background job, also one that leads nowhere, and
  `uninstall` deleted the link.
- A background job of yours that starts `seat` itself counted as the sentinel's.
- `seat skills install`, `seat doctor --fix` and `seat home init` made a file where a link to nothing led. The link stays;
  `seat skills install --replace-edited` puts a file in its place.
- `seat statusline uninstall`, `seat remove` and `seat uninstall` deleted a status line of yours that runs `seat` among
  other commands.

## [0.23.5] - 2027-01-02

A file or job that only has the name of seatwise's is left alone.

### After updating

- `seat shim install` and `uninstall`, and `seat sentinel install` and `uninstall`, exit with 1 when a file or job of
  somebody else's has the name of seatwise's. It stays, and is named.

### Fixed

- `seat uninstall`, `seat shim` and `seat doctor --fix` deleted or replaced a program of yours called `claude` in the
  shim's folder. They now change a shim only when it reads as seatwise writes it.
- `seat uninstall` and `seat sentinel` took any background job under the sentinel's name for seatwise's. It has to run
  `seat` and read as seatwise writes it.
- On Windows a list of tasks that came only in part counted as proof that the background job was gone.
- On Windows `SEATWISE_NO_KEYCHAIN` made the usual config's background job look like another's, so it stayed.
- `seat remove` and `seat uninstall` didn't name a plugin left for a project when Claude Code has it on record by itself
  and not in a list.

## [0.23.4] - 2027-01-01

What can't be shown to be seatwise's stays, and a background job counts as stopped once the system says so.

### After updating

- `seat uninstall` leaves the sentinel's background job when it isn't known to be this config's, and names it.
  `seat sentinel uninstall` stops it.

### Fixed

- `seat uninstall` and `seat sentinel uninstall` said the background job was gone when stopping it had failed, and deleted
  the file the system needs to stop it. They now ask the system, and exit with 1 and keep the file while the job is there.
- `seat uninstall` stopped the background job of another config whose path starts like this one's (`config.toml.old`).
- `seat uninstall` took text of yours in its data folder under the name of one of its logs, reports or unfinished files. Their
  content has to read like seatwise's too. Its own record of an interrupted desktop update counted as somebody else's.
- A plugin marketplace of your own in a folder that seatwise wrote to before, or where it would put its own
  (`seatwise-plugins` in the seat's folder), was taken for seatwise's.
- `seat skills install` exited with 0 when the plugin was installed for one project only, or when Claude Code's entry for it
  says nothing seatwise knows. `seat remove` couldn't finish while a project had the plugin.
- `seat run --dry-run` called a program one that can be run when it couldn't find out.
- The copy of the config that `seat init --force` makes could be readable by others on a drive without hard links.
- `./build.sh` passed over a release with build metadata (`1.0.0+build-7`) as the latest.

### Changed

- The README's first hour shows the commands for both example accounts.
- The [stability page](docs/stability.md) says how deep `seat uninstall` looks for files of yours in its data folder.

## [0.23.3] - 2027-01-01

seatwise takes less for its own, and checks more of what it did.

### After updating

- `seat skills install` exits with 1 when Claude Code didn't register the plugin. It was 0.
- `seat uninstall` can leave a data folder it took before, and names what in it isn't known to be seatwise's.

### Fixed

- `seat add --leftovers drop` still deleted an earlier seat's secrets and then failed when the config's folder takes no
  new file. The new config is now written beside the old one first.
- `seat uninstall` took a file or folder of yours in its data folder that is called like one of seatwise's (`doctor.json`,
  `history`), and one put directly into a folder of seatwise's. What is there now has to read like seatwise's too.
- `seat uninstall` that failed at the config had already moved the records it needs to know its copies of the config. They
  go after the copies now, and the message says what is left.
- `seat uninstall` said there was nothing to uninstall when it couldn't look at the config.
- A plugin marketplace of your own called `seatwise`, in a folder called `seatwise-plugins`, was replaced.
- A plugin manifest with the number of a version there never was (`0.20.999`) was written over or removed.
- A tool server that Claude Code or Codex stored with another definition counted as wired, and one that was only changed
  counted as removed.
- An entry in Claude Code's plugin list that says nothing (`[null]`, `{}`) counted as an installed plugin.
- A program called, say, `seat-0.23.1` didn't know the tool servers it had wired once their record was gone.
- A file that others may run and you may not was taken for the agent, and on Windows any file was; `claude.exe` was looked
  for as `claude.exe.exe`.
- `seat init` failed where there is a config and no Claude Code folder is found. It changes nothing there and exits with 0.
- `seat init --force` wrote its copy of the config through a link that leads nowhere.
- The way back after a failed `seat remove` of a seat called `all` wasn't valid when its folder has an apostrophe in its
  name.
- `seat remove` and `seat uninstall` name the sandbox settings that stay in a seat because seatwise 0.21.1 or before wrote
  them, also when the level was turned off before.
- A version such as `1.0.0-rc.1` would have been published as the latest release, and `./build.sh` would have installed it
  as that.

### Changed

- The README, `seat guard` and the package's description say what the guard is for: it catches mistakes, also at `strict`,
  and doesn't isolate files. `seat show` and `seat doctor` say "guard" where they said "isolation".
- The [stability page](docs/stability.md#what-has-been-seen-in-real-use) says what has been seen in real use, and what
  only in tests.
- The README's first hour works on a computer with no account and no project folder, and starts the first session with
  `seat run auto`.
- The [stability page](docs/stability.md) says that `--purge` takes the desktop app's scratch workspaces along, and what
  `seat run --dry-run` can't foresee.

## [0.23.2] - 2027-01-01

Nothing of yours goes before seatwise knows the rest will work, and a change by another program counts once it can be seen.

### After updating

- `seat uninstall` leaves the copies of the config that `seat init --force` made with 0.23.1 or before, and names them.
- `seat login` exits with 1 when the sign-in failed, not with the agent's own code.

### Fixed

- `seat add --leftovers drop` could delete an earlier seat's secrets and then refuse to add the new one, because of
  comments in an inline list (since 0.23.1) or a read-only config.
- `seat uninstall` took a file of yours in its data folder for its own by the name alone (`.draft.tmp`, a file called
  `logs`), and your own copy of the config (`config.toml.bak.2026`).
- `seat skills install` and `seat doctor --fix` replaced a plugin marketplace of your own called `seatwise`. It stays now,
  and they say so. A plugin you turned off stays off until you run `seat skills install`.
- `seat remove` said it was done when Claude Code had only said that it took out the plugin or a tool server, and when the
  record of the desktop login stayed. seatwise now looks, here and when it wires a server; a change that was made counts
  also when the command ended with an error.
- The plugin of seatwise 0.4.0 also goes with the seat when nothing else there names seatwise.
- A guard hook with a word too many counted as in place, though it can't run.
- A program called, say, `seat-0.23.1` didn't know its own hooks and added them again and again.
- `seat run auto --version` and `--help` without a seat passed on the seat of the session they were run from.
- `seat run --dry-run` took a file that can't be run, or a name found only in the current folder, for the agent.
- A login with an empty email and organization could be pinned.
- `seat doctor` said "seatwise was updated" when it only couldn't read a record.
- A plugin manifest with the number of a version that was never released was written over, and an entry of an unknown form
  in Claude Code's plugin list counted as installed.
- After a failed `seat remove` of a seat called `all`, the way back it named was one `seat add` refuses.

### Changed

- `seat doctor --fix --json` says in `repaired` whether the repairs helped.
- `seat owner` says when the seat `auto` picks is refused there by its own guard, and that a closed folder is closed to
  `auto`.
- The README's first hour has the steps for a computer without any account folder, and sets the guard before the first
  start.
- The [stability page](docs/stability.md) says which extras don't change the exit code, and what `--purge` deletes.

## [0.23.1] - 2027-01-01

What seatwise reports is now what happened, and it takes more care with what isn't its own.

### After updating

- `seat remove` and `seat doctor --fix` exit with 1 when part of their work couldn't be done. It was 0 in some cases.
- If you have a seat or an alias called `all`, `seat guard all`, `seat compact all` and `seat sandbox all` do nothing
  until it has another name, since they can't tell which you mean.
- Guard hooks that were edited by hand count as out of date now: the next start puts them back as seatwise writes them.

### Fixed

- `seat uninstall` could move your own files to the trash: what you had put into seatwise's data folder, or a whole
  project when that folder was set to it. The data folder now stays whenever something in it isn't known to be seatwise's.
- `seat uninstall` said it was done when the trash had not taken everything. It now stops, keeps the config and can be run
  again; what there is no trash for is said before it starts. A folder, or a file that is no config, named like a copy of
  the config stays.
- `seat link`, `seat add` and other commands that change the config dropped every entry written inline
  (`folder = [{ ... }]`). They are kept now.
- A folder that is in the config twice: `seat link` changed the first entry while the last one counts, so a folder you
  closed could stay open. All of them are changed, and `seat doctor` names such folders.
- A seat could be called `all`, and `seat guard all off` then turned the guard off for every seat.
- `seat run auto --version` and `--help` in a closed folder, or one of no seat, set up some seat and gave it its secrets.
  They now run without a seat.
- `seat pin` said "pinned" for a login that names no account, and mixed the old organization with a new email.
- The guard's hooks counted as in place when the two were swapped, or changed so that Claude Code doesn't wait for them.
- Another program's hook that looks like seatwise's was deleted with them. It stays, and `seat doctor` names it.
- `seat run --dry-run` said it would start when `SEATWISE_CLAUDE` or `SEATWISE_CODEX` names a program that isn't there.
- `seat remove` exited with 0 although the guard's hooks were still in the seat's folder, and with `--purge` although
  signing out had failed.
- `seat doctor --fix` said "fixed" for what it had left alone or couldn't do, and stopped at the first repair that failed.
- The plugin of seatwise 0.4.0 is found when Claude Code only still lists it, and goes with the seat.
- `seat doctor --upgrade` said there was nothing from before without looking at the config. It now reads the config in
  any case, and names each folder setting that is given as a relative path.
- A plugin manifest in which you had only changed the version was written over.

### Changed

- `seat owner` says which seat `auto` starts in a folder that is no seat's, as its description promised.
- The README starts with the names `seat init` really gives, has the line for each shell, and shows the guard refusing.
- The [stability page](docs/stability.md) says whose an argument of `seat run` is, what exit code 0 means, and what
  `seat uninstall` leaves.

## [0.23.0] - 2027-01-01

Easier to start with and to leave: the guard is set with a command, a start can be looked at first, and seatwise can take
itself off a computer.

### After updating

There is nothing you have to do. Two things can matter to a script:

- `--dry-run` right after the seat (`seat run work --dry-run`, `claude-work --dry-run`) is seatwise's now and starts
  nothing. It went to the agent before, and later in the arguments it still does.
- `seat enable` and `seat disable` exit with 4 for a name that doesn't exist, as documented. It was 1.

After an update to 0.22.0 from an earlier version, `seat doctor` may still say "plugin manifest" is outdated:
`seat doctor --fix` updates it now.

### Added

- `seat uninstall` takes seatwise off a computer, after showing what that is and asking. What it put into your seats'
  folders, your projects and the system comes out, its stored secrets are deleted, and its records and config go to the
  trash. Your logins, chats and projects stay. `--dry-run` only shows it. Seen working with the real Claude Code on a test
  setup, not yet on one in use with stored secrets or the background job.
- `seat guard [seat] [off|warn|strict|default]` shows or sets how strict the guard is, without editing the config, and
  says when a seat's hooks couldn't be put in.
- `seat run --dry-run <seat|auto>` shows what would start and whether it would, and starts and changes nothing.
  `claude-<seat> --dry-run` does the same.

### Changed

- The README is shorter and leads through a first hour. What it no longer says is in `docs/`.
- `docs/stability.md` is a short list now: 19 commands, the config keys for seats and folders, five JSON documents, the
  exit codes and five variables stay the same from 1.0 on. It promised every command and option before.

### Fixed

- `seat doctor --fix` updates the skills plugin's manifest from 0.21.1 and before, and `seat remove` and `seat uninstall`
  take it out. They took it for a file you had edited.
- `seat doctor` no longer offers `--fix` for skills it would leave alone as edited, nor calls them fixed. It names the
  command that replaces them.
- What `seat run` itself prints shows placeholders instead of account details to an agent or a pipe, as the other commands
  do.
- `seat remove` also takes the skills, the enforced compaction window and the sandbox level out of the seat's folder,
  and puts back the values they replaced. They stayed there before.
- `seat sentinel uninstall` stops the background job before it deletes the job's file, by which the
  system finds it. It deleted the file first.

## [0.22.0] - 2027-01-01

Keeps what belongs to one seat, project or config from reaching another, and asks before it replaces or removes what may
be yours.

### After updating

Run `seat doctor --upgrade`: it names what it finds of this in your setup.

- **A config that shares a login, a Codex `config.toml` or `hooks.json` is refused,** and every command with it, until
  you take that entry out of `share`.
- Snapshots, histories and sandbox records of 0.21.1 and before say only a seat's name, which another seat can have had.
  They stay where they are and aren't used. The first start takes new snapshots. Turning off a sandbox level that was set
  before leaves the seat's settings as they are, and says so.
- Copies of login files that an earlier version made, because they were in `track`, stay in the data folder until you
  delete them or `seat clean --apply` moves them to the trash (not on Windows: delete them there).
- On macOS, set a secret again if it has a line break, a tab or an accented letter, or is longer than about 2000
  characters. Earlier versions could store or show it wrong.
- A session moved before the update isn't resumed by `seat session resume`; the refusal has the command that resumes it.
- A relative `config_dir` is taken from your home folder. Write the full path if you used it from elsewhere.
- Scripts: `seat unlink --missing` needs `--yes`, `seat skills install` needs `--replace-edited` to write over skills you
  edited, and `seat list --json` says `guard_configured` instead of `isolated` (the guard is on and its hooks are
  current, which doesn't say they were seen working).
- With Kuayle, `[tasks] url` has to be `https://` unless the server is on this computer, and the token also needs
  `comments:read`.

### Added

- `seat doctor --upgrade` says in one report what an update from 0.21.1 or before left to do, and what works differently
  since, for your setup. `seat doctor` points at it while there is something to do, and the first start once.
- `seat update` updates Claude Code through Homebrew, npm or Anthropic's installer, whichever put it there. Without
  `--yes` it only says what it would do. It changes no seat, project or desktop app, and leaves alone, with the reason,
  an install it doesn't recognize or can't update safely. Tested with stand-ins for the installers, not yet seen with
  real ones.
- `seat login <seat> --desktop` (macOS) signs the command line in, then opens the seat's desktop app to sign in there with
  the same account. The two keep separate logins. When their accounts differ, a Code session in the app says so once,
  and `seat list`, `seat show`, `seat check` and `seat doctor` show it. Not yet seen in a live desktop session.
- `seat check --login` also asks Claude Code whether the stored login still lasts, and when it ends at the latest.
- `seat clean` lists the snapshots and histories of 0.21.1 and before, and says when a login is among them.
- `seat doctor` says that the guard doesn't cover Claude Duet, when it is installed and a seat is guarded.

### Changed

Accounts and folders:

- `seat run auto` never starts in a folder closed with `seat link none`. Below `strict` it took `default_seat` or asked.
- A seat doesn't start while a vault entry exported to it has the name of a variable that decides its account, config or
  folder (`CLAUDE_CONFIG_DIR`, `HOME`, `ANTHROPIC_API_KEY` and others). `seat doctor` names it.
- With `strict`, a prompt in the desktop app is refused when the app is on another account than the seat's pinned email,
  or doesn't say which one it is on. Only the command line's account was compared.
- `seat add` refuses a config folder inside another seat's or around it, and a name that differs from another seat's in
  capitals only. `seat doctor` names such seats.
- `seat desktop` doesn't open a seat whose desktop data folder another seat uses too: the two would share one login.
  `--quit` and `--restart` are for a person, and refused from an agent session.
- A Codex seat refuses to start with the tool servers of another seat or seatwise setup in it.

Removing and replacing:

- `seat remove` deletes the seat's own secrets and says which. One it can't tell the owner of stays and is named.
- `seat add` stops when an earlier seat of that name left secrets, team mail, handoffs or copies of its files, until you
  say `--leftovers keep` or `--leftovers drop`. A new seat used to get them without a word.
- `seat doctor --fix` no longer removes entries of folders that aren't there, since a drive that isn't plugged in looks
  the same. `seat unlink --missing` does, and asks first.
- Skills you edited are left as they are and named, by `seat skills install`, `seat doctor --fix`, `seat hybrid` and
  `seat add`. Skills of an earlier version count as edited once they are outdated, because it kept no record of what it
  wrote.
- `scripts/install.sh` (and `build.sh`) no longer replaces the seats' skills, and warns when the `seat` on your `PATH`
  isn't the one it just installed.
- `seat vault pull` replaces only a `.env.local` it wrote itself, unless you say `--force`, and never writes through a
  link.

Secrets:

- A secret of a seat or a scope belongs to the config it was set with. Those set with 0.21.1 or before stay common to all
  configs on the data folder, and `seat vault unset` deletes them only with `--every-config`.
- A secret on record but missing from the keychain (or the vault's file) is an error. The shared value was used instead.
- Login files are no longer snapshotted when they are in `track`, also through a link.

### Fixed

Logins, files and secrets that could reach the wrong seat:

- A guarded seat could read the files of a seat whose config folder is inside its own.
- A seat got the snapshots, and a Codex seat the earlier sandbox mode, of another seat of its name.
- `share` and a home repo's skills could write over a Codex seat's login, or through a link into another seat's folder
  or project. A project of another seat inside the shared folder was copied along.
- `seat init` could give projects of one seat to another, when three or more lie next to each other.
- Data folders set with `SEATWISE_DATA` shared their keychain items. A new one has its own.
- Codex started the team tools and connectors without the config and data folder in use, so they worked with another
  setup when those aren't the usual ones. (From Codex's source; not yet seen in a live session.)

Things of yours that were deleted or written over:

- `seat remove --purge` could delete another seat's folder, a home repo or a project inside the seat's folder, or a
  folder reached through a link. It goes by where folders really are, and refuses.
- `seat add --from` wrote over files of the folder it adopted. It copies only what is missing and names what it left.
- An MCP server you put in place of one of seatwise's could be replaced or removed, and what you added to one of
  seatwise's (variables, tool lists, for Codex that it is off) was dropped. Both stay. What can't be kept safely is left
  as it is and named.
- A config took back or replaced the project preset that another config had applied.
- `seat doctor --fix`, `seat hybrid` and `seat add` deleted the folder of the plugin seatwise 0.4 shipped, with anything
  you had added. Only `seat skills install` does now.
- `seat clean --project --apply` dropped permission rules that aren't text, and a rule added while it ran.
- `seat session move` dropped the moved sessions of another config from the record, and a late failure left files that
  blocked the next try.

Secrets:

- `seat vault set` cut off a secret of more than about 2000 characters in the macOS keychain (950 with line breaks or
  accents), and its error showed the rest in hex. It is refused now, before anything is stored.
- The keychain gave back a secret with a tab, a line break or an accented letter as hex.
- `seat vault set` took only the first line of a piped secret.
- `seat vault pull --all`, killed halfway, could leave the secrets in a file that git doesn't ignore, and a `GIT_DIR` in
  the environment made it ask another repository.
- A value revealed in `seat tui` could stay on the screen after its 15 seconds.

Tasks and team:

- With Kuayle, an issue was marked done before its result was posted, so a failure in between lost the result. Finishing
  the task again goes on from where it stopped, also when only Kuayle's answer was lost.
- With Kuayle, a task could be taken for another issue with the same title and text, or, after a change of server,
  workspace or team, with the same number. Going back to the local board kept showing Kuayle's tasks, and a very long
  issue list was cut off without a word.
- `seat team work --worktree` failed every issue made in Kuayle, and took a repository folder it couldn't read for an
  empty one.
- Team mail counted as read when the session never saw it.
- A handoff whose `status.json` was missing counted as not started, so finished work could be started again.
- A connector whose address needs headers was wired into Codex without them. It isn't wired, and `seat doctor` says so.

Security:

- A flaw in a library `seat` uses for desktop notifications on Linux could stop a D-Bus service from answering
  (RUSTSEC-2026-0752, in `zbus`). `zbus` is now 6.12.0.

Wrong or missing messages:

- `seat check` said "signed in" for a login that had ended. It only looks whether one is stored, and says just that.
- `seat login` says when the account couldn't be pinned.
- `seat desktop --update` reported success when the downloaded version wasn't installed, and "nothing to update" when it
  couldn't read what had been downloaded. It could also start the seats of another config's unfinished update.
- `seat sync restore` could put the history of `my-notes.md` into `notes.md`, and called one it couldn't read none.
- `seat add` said the seat wasn't added when only another seat couldn't be brought in line, and `seat remove` left the
  seat's hooks or folder behind then. `seat remove` also refused because of a session of another config.
- The start of a session id was taken for the only match when a seat's sessions couldn't be read.
- A relative `SEATWISE_CONFIG`, `SEATWISE_DATA` or `SEATWISE_HOME` meant another place in every folder. It is now the one
  of the folder `seat` was started in.
- The sandbox level `read` was described as "writes nothing"; commands can write temporary files. On Windows itself
  Claude Code has no sandbox, and `seat sandbox` says so.

## [0.21.1] - 2026-12-31

### Fixed

- In `seat tui`, pressing Enter twice on a team request approved it: Enter runs a row's first action (approve, which
  asks first), and Enter also answered the question. A question now takes only its own key or `y`, as it says, so
  Enter can't approve a request or quit without saving.
- In a narrow `seat tui` the tab in use could be missing from the tab row, the ones that didn't fit being cut off. The
  row now scrolls to keep it, with `‹` and `›` where tabs are hidden.
- A guarded seat refused every desktop app session started without a folder: the app runs those in a new scratch
  workspace in `scratch-workspaces` directly in the seat's own app data, which no folder entry covers. That folder now
  counts as the seat's, like a folder entry: closed to the other seats, and a folder entry inside it or at it still
  decides. Only when exactly one Claude Code seat uses that app data. For the vault such a workspace is outside every
  project, so a folder entry around it doesn't give it that project's values or environment, and `seat vault pull`
  refuses there (not yet seen in a live session).
- A guarded seat could work in a linked git worktree of another seat's repository, or of a closed one, when the
  worktree sat in its own folder, a shared one or its scratch workspace. A worktree now also answers to its
  repository's git directory (bare repositories included; not yet seen in a live session): another seat's or a closed
  one is refused (`strict`) or asked about (`warn`), and so is a `.git` file that can't be read or names no git
  directory, an empty one included. A `.git` that is a pipe, socket or device is no longer read, so it can't hold
  up the hook.
- On Linux, another program on the same computer could cut off or crash `seat`'s connection for desktop notifications
  (RUSTSEC-2026-0724, RUSTSEC-2026-0740, both in the `zbus` library). `zbus` is now 6.11.1.

## [0.21.0] - 2026-12-10

### Added

- The vault scopes values like a variable's environments on Vercel: a scope is any of a seat, a project and an
  environment, typed as `seat:project:environment` (`*` for any) and kept under a short reference made on first use
  (`#k7m2`). In a project the most specific value wins. A folder's `env` says which environment its sessions get
  (default `development`; the environments are `development`, `preview` and `production` unless `environments`
  names others), changed in `seat tui` on the Projects tab. `seat vault set|unset --scope`, and `p` in the TUI.
- `seat vault reveal` prints a value, a secret's too, and `v` in the TUI shows an entry's values for 15 seconds; both
  only for the person at the keyboard.
- `seat vault import FILE` brings in a `.env` (secrets unless `--kind placeholder`); `seat vault pull` writes a
  project's `.env.local` with its placeholders, and with `--all` its secrets too, only when git ignores the file.
- `seat tui`: the Vault tab lists entries as names and values, a secret masked, with how many scopes hold one; the
  card lists every value by who holds it.
- Seven team templates, from well-described org structures: functional, divisional, hub (was chart), pipeline (was
  chain), Team Topologies, matrix and flat (was cross). The old names still work; in the wizard, hub stays the default
  and the shapes are numbered anew.
- In the TUI's Team tab, a role dragged onto another adds the next edge from it (message, then task, then manage, then
  none), so a team is built from blocks after any template.
- The team's tasks can live in Kuayle (`[tasks] store = "kuayle"`, its url, workspace, team and a vault secret
  holding a token). Kuayle holds the truth: a task is an issue, its address and seat are labels, a result is a
  comment, and an issue people make there is a task under its identifier. Kuayle out of reach is an error, never an
  empty board.
- `seat group set <name>` changes a folder group's preset, apply mode or setting sources in place. Before, the only way
  was to remove the group and add it again; `seat group add` with a name that is taken now says to use `set`.
- `seat edit` opens the full-screen settings, as `seat tui` does.
- `seat session resume <session>` starts the seat a session was moved to, in its folder, without Claude Code's prompt
  about continuing on another account (`CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG=1` for that start only). `seat session
  move` prints it.

### Fixed

- Setting a seat's own placeholder value failed when the config wrote `values` inline (`values = { b = "us" }`), as
  the docs show it: "'vault.NAME.values' in the config is not a table". It is set in the inline table now.
- Host settings such as `CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG` were dropped from a session's environment because their
  names hold a word like ACCOUNT. What passes is now decided by Claude Code's documented variables in the catalog;
  logins and identity still don't pass.
- A seat's `.claude.json` that can't be read, isn't a JSON object or holds `mcpServers` or `projects` of the wrong
  shape is named as an error and left as it is. Before, seatwise showed every tool server as missing,
  `seat clean` saw no projects, and the seat could read as signed out. A damaged `installed_plugins.json` is named
  too.
- `seat sentinel` and the TUI's skills line name a settings file, `.mcp.json` or plugin list that can't be parsed
  (new rule `unreadable`) and skip the checks that read it. Before, a damaged file read as empty: no allow-list, no
  servers, no plugin skills.
- Taking a sandbox level back restores the values it replaced in `settings.json`, unless they were changed since.
- More files that decide something are read strictly: one that can't be read or parsed is named and left as it is,
  instead of reading as empty. A seat's `settings.json` leaves its hooks `unknown` (`UNKNOWN` in `seat status`,
  `hooks unknown` in the TUI, `"hooks": "unknown"` in JSON), not missing, and `seat doctor --fix` doesn't try to
  add hooks to it; a Codex seat's `config.toml` leaves its sandbox unknown, not "not set yet"; the record of what
  team wiring seatwise added leaves the wiring unknown; a team request that can't be read is named, not "no
  request"; a message that can't be read is named in `seat team inbox`, the inbox tool and `seat doctor`, not
  hidden; a project's `.claude/settings.json` or `settings.local.json` that can't be read makes `seat explain`
  fail naming it; a vault index that can't be read is named by `seat doctor` rather than counted as "no value".
- `seat doctor` says once when a seat's `settings.json` can't be read (hooks unknown, nothing to fix by `--fix`), where
  before it gave two lines, one of them "hooks missing", and skipped a file it couldn't read. It also names a home
  repo's `AGENTS.md` or `CLAUDE.md` and a shell start-up file it can't read, instead of finding nothing in them.
- `seat team work` says when whether a permission mode (Claude Code) or a sandbox mode (Codex) is set is unknown,
  because the seat's settings can't be read, instead of saying nothing or "no sandbox mode".
- `seat home sync` reads the home repo's `AGENTS.md` strictly and locks it from seatwise's data folder, so a file
  that isn't UTF-8 is named and kept as it is instead of being replaced.

### Changed

- A preset applied into a project (`apply = "project"`) is written as soon as the config changes, when the group's
  folder is a git project, so the desktop app gets it without a `seat run` first. Taken back the same way. Other
  folders still get it at the first `seat run` there.
- `seat group add` asks how the preset arrives as a plain choice: 1) only sessions `seat run` starts, or 2) every
  session, the desktop app too.
- `seat home init` ends with what to do next: how to start there, and how to give the folder a preset.
- `seat tui`: the General and Presets tabs are one Settings tab, the last one (`0`). Each is a section under a
  heading row whose card says what it holds; the rows change what they did before.
- A seat's `settings.json` that is not a JSON object is refused, not replaced. Every feature that writes it (hooks,
  compact window, sandbox, plan, presets, statusline, skills) merges the same way, deep at every level.
- `ANTHROPIC_PROFILE` no longer passes from your shell into a seat's session.
- `seat session move` records a move before it makes the copy visible, and undoes the copy when that fails.
- Opening the desktop app on a seat brings the seat in line by the same steps as `seat run`: guard hooks, shared
  files and home skills too, and a strict seat whose hooks can't be put back is not opened. A config change now also
  copies the shared files and home skills and sets the compact window. Guard hooks in desktop sessions have not been
  seen working live yet.
- `DISABLE_BUG_COMMAND` is flagged as the old name of `DISABLE_FEEDBACK_COMMAND`. The catalog is now also checked
  the other way round: a key the docs no longer list fails the tests.

## [0.20.0] - 2026-12-09
`seat tui` updates the seats' desktop apps with `U`: it asks first and shows a throbber until the update is done.
`c` copies the update command. serde moves off a yanked version.

### Added

- `seat tui`: `U` on the desktop app's row updates the seats' desktop apps, as `seat desktop --update --yes` does. It
  asks first, then runs in the background: a throbber turns in the status line with the time and the latest step,
  the card lists every step, and quitting waits until it is done. It is refused from a panel inside the desktop app,
  which the update would quit, and when that can't be told. `c` copies the command, which couldn't be selected
  because the screen takes the mouse; the help says how to select text anyway.

### Fixed

- serde 1.0.230: the 1.0.229 in the lock was yanked from crates.io.
- `seat tui`: the desktop app's row said "up to date" when the updater only had nothing downloaded; seatwise doesn't
  ask for the latest version. It says "no update downloaded" now, and the card says what it reads.

## [0.19.0] - 2026-12-09
`seat tui` has one Seats tab for a seat and what runs on it, and changes values where they are shown, from a list of
the values or with a button. `./build.sh` installs the latest release. Changing a seat's enforcement settles its guard
hooks at once.

### Changed

- `seat tui`: the Seats and Running tabs are one tab. A seat's row says whether its desktop app and CLI sessions run,
  and its card has both, with every action of the two tabs and their keys.
- `seat tui`: what an item has that can be changed is at the top of its card and changed there. A switch flips with a
  click; a choice (enforcement, sandbox, a folder's seat, a group's preset, apply and sources, a task's addressee, the
  sentinel interval and the other general settings) opens a list of its values with the current one marked, instead
  of stepping to the next one; buttons start, stop and open what runs. `tab` walks the fields, enter changes the one
  in focus, esc goes back to the list. A field's key does the same from anywhere in the tab. The bar's actions are
  buttons with their key, and the write button counts the changes that wait.
- `./build.sh` without an argument builds and installs the latest release; given a version, `main` or `.` it installs
  that (as `scripts/install.sh` does). What it did before is `./build.sh dev`; `./build.sh tag` is unchanged.

### Fixed

- `seat tui`: the Presets list ran a name of 10 or more characters ("housekeeping") into its profile.
- Changing a seat's enforcement in `seat tui` (or by hand, then `seat team sync`) left its guard hooks as they
  were: a seat turned `strict` had no hooks until its next `seat run`, `seat install-hooks` or `seat doctor --fix`.
  Settling after a config change now installs, refreshes or removes them too. A seat whose settings file can't be
  read is named in a note and left as it is; `seat run` still refuses to start it when it is `strict`.
- `seat tui` crashed when it had no terminal. It now says it needs one.
- `seat group add` took any answer to its apply question other than `session` or `project` (say,
  `session/project`) as the default, without saying so. It now asks again, and refuses when the input ends there.

## [0.18.1] - 2026-12-08
A process list or an account file that can't be read now counts as unknown instead of empty or signed out, a task's
claim ends when what claimed it is gone, and serde_json is updated for a security advisory.

### Security

- serde_json 1.0.157: RUSTSEC-2026-0649, a stack overflow when parsing deeply nested JSON. seatwise parses JSON that
  other programs write (settings files, the input of its hooks). RUSTSEC-2026-0650 (`RawValue`) is fixed by the same
  version; seatwise doesn't use `RawValue`.

### Fixed

- `seat clean` read a config it couldn't read as an empty one, so `--orphans` could offer to move folders the config
  names. Now it says the config couldn't be read and leaves everything alone.
- `seat team resume` said "wasn't paused" when the pause file could not be removed (the seat stayed paused). Only a
  missing file means it wasn't paused now; anything else is an error that names the file.
- A session that lost track of a task it claimed (after a compaction or a resume) is reminded: `inbox` lists its
  unfinished claims, and a task recorded failed when what claimed it was gone, which it may claim again; every tool
  call ends with a count of both.
- `seat add --from` copied a login kept in the other seat's `settings.json` (an API key or token in `env`,
  `apiKeyHelper`, a forced organization) and what its plugins had saved in `plugins/data`. They stay behind now, and
  the command names them. A settings file that isn't a JSON object isn't copied.
- macOS: a path written through `/System/Volumes/Data` reaches the same folder, but no folder's owner matched it, so
  the guard let a seat into another seat's folder that way.
- `seat doctor` warns about a shell alias that beats a command `seat shell-init` defines: an interactive shell ran the
  alias, and nothing said so.
- A task no longer stays claimed after whatever claimed it is gone (a killed `seat team work` worker and its session, a
  session that closed or crashed, a restarted computer): it is recorded as failed, the sender hears, and the same seat
  may claim it again, as a resumed session does. A claim with no record of its processes (made by 0.18.0 or
  earlier, or while they couldn't be listed) ends the same way once no tool server of its seat runs; beats that can't
  be read, or a process list that can't, leave it claimed and `seat doctor` says so.
- A `seat desktop --update` that is killed on the way no longer forgets what it quit: `seat doctor` and the next
  `--update` name the seats left closed, and `--update --yes` starts them. Two updates can't run at once.
- A usage lookup that failed isn't repeated by the next start or claimed task for 2 minutes. `seat usage` still asks.
- Remembered usage readings and doctor's counts are dropped when a seat's account changes.
- The `login` start check runs at every start instead of being reused for the interval, so a sign-out shows at once.
- A running session whose environment can't be read is listed as `(unknown)` instead of being counted on the default
  config folder, and `seat remove` is refused while there is one. Another user's session is listed as such and
  doesn't stand in the way.
- The start check of the sentinel runs once per interval for each seat and project, not once for all of them, and is
  stamped after it ran. A start, or `seat sentinel <seats>`, replaces what the report says about what it checked and
  keeps the rest.
- A process list that can't be read is no longer taken for an empty one. `seat remove` (with or without `--purge`)
  refuses instead of deleting under a session or app it couldn't see; `seat desktop` doesn't start, quit or restart
  an app on a guess; a handoff isn't marked stopped, and `seat handoff close` refuses; `seat clean` leaves desktop
  data and update downloads alone. `seat desktop`, `seat show`, `seat doctor` and the dashboard say it is unknown.
- A file that records a seat's account and can't be read is no longer taken for a sign-out, which passed the pin. A
  pinned seat doesn't start under `strict` and its prompt hook refuses; `seat check` fails and names the file;
  `seat list`, `seat doctor` and the dashboard say the account is unknown. With the file gone, signing in works as
  before.
- An error about a config that doesn't parse says the line and column and no longer quotes the line or the value, so
  a pinned org name or email there stays out of agent sessions and logs.
- `seat init --force` keeps the config it replaces as `config.toml.bak` (then `.bak.2`, ...).
- Mail is marked read only after the answer carrying it has been written out (`inbox` and `seat team inbox`), so a
  session that went away doesn't lose it.
- Turning an enforced compaction window off puts the value from before back into the seat's `settings.json`, unless it
  was changed since. A window written by 0.18.0 or older isn't on record and stays.
- A Codex handoff is recorded as done, or stopped with the exit code, when its session exits, with its summary
  written then: `seat run --handoff` stays beside Codex instead of becoming it.
- `seat handoff watch` on a handoff whose session never starts fails after `--wait` seconds (120) instead of
  watching for ever.
- A handoff whose process id has since gone to another agent process reads as stopped: the process's start time is
  recorded with the id. (A handoff started by 0.18.0 or older has no start time and is judged as before.)
- A preset applied to a project is taken back out of its `.claude/settings.local.json` on the next `seat run` there
  once it no longer applies as `project`, and a value it replaced comes back, unless it was changed since. What 0.18.0
  or older wrote isn't on record and stays.
- Writing a preset into a project adds to the lists there instead of replacing them, so rules approved in that file
  survive the next start.

## [0.18.0] - 2026-12-04
seatwise stops taking damaged or deleted files to mean "nothing there": its records are reported when they can't be
read and are replaced whole, and what it says about idle seats and old sessions allows for Claude Code deleting
transcripts. Nothing new about the guard has been seen in a live session yet.

### Changed
- seatwise's own records follow one rule: only a missing file reads as empty; a damaged or unreadable one is reported
  (`seat doctor` names it) and left as it is. Files are replaced whole, never written in place, and records two
  commands can change at once are locked.
- Messages that count or miss sessions say they mean what is still on disk: `seat sessions`, `seat clean`,
  `seat usage --history`, the `mcp-unused` rule and a handoff whose worktree is gone. `seat clean` also says the
  desktop app keeps its sessions unless told otherwise.

### Fixed
- `seat remove` now takes seatwise's guard hooks, status line and team tools out of the folder it leaves behind.
  Before, the hooks stayed and blocked that folder from then on, because their seat was gone.
- `seat desktop <seat> --restart` no longer quits the app and then refuses to open it (a disabled seat, a missing app
  bundle, a damaged sandbox record): it checks first.
- The sentinel no longer leaves out a project only because Claude Code has deleted its transcripts
  (`cleanupPeriodDays`, 30 days by default): it also reads each seat's prompt history, so `sentinel.idle_days` (90)
  reaches as far as it says.
- `seat init` also proposes the folders only a seat's prompt history still names, so a seat isn't left out of a
  folder it works in because its transcripts there are gone.
- `seat handoff reply` no longer asks to resume a session whose transcript Claude Code has deleted: it starts a new one
  with the brief and the follow-ups, and says so.

## [0.17.0] - 2026-12-04
The guard closes the plain ways around it, sessions only read seatwise's setup, and a review's fixes to desktop
updates, cleanup and the sentinel. Nothing new about the guard has been seen in a live session yet.

### Added
- Guarded sessions can't read or change other seats' setup folders, seatwise's config and data, or any seat's login
  file.
- Guarded sessions may change only harmless keys in settings files (model, effort, theme, language, output style, new
  deny or ask rules).
- MCP tool calls are checked for paths; seatwise's own team tools are left to the team's rules.

### Changed
- Every command that changes seats, folders or the guard is refused inside a session, with enforcement off too: run it
  in your own terminal.
- On `strict` Claude Code seats the hooks ask Claude Code to block when they fail to run (2.1.295 and later), and a
  hook that can't check blocks and says how to start clean.
- Codex seats block where `warn` would ask: Codex can't ask.
- `scripts/build.sh` is now `scripts/install.sh`; it asks origin for the latest release, and `--help` and `.` work
  without the remote.
- `seat clean --project` keeps every Bash rule containing `*`, file globs included; the sentinel no longer counts these
  as exact commands.
- `seat sentinel` quotes the entries it prints when a shell needs it.

### Fixed
- Shell checks follow relative paths, `cd` and linked folders, and more plain command forms that weaken the guard are
  refused.
- `seat desktop --update` quits only the updater's own relaunch: a window without a seat, on the app's default or the
  updating seat's data folder, started within 5 minutes after an install that changed the version. Other windows are
  named and left open. It also cleans up when a seat's app fails to start again.
- A downloaded version older than the installed app no longer counts as a waiting update, and `seat doctor` gives the
  right advice for a relaunched window.
- `seat clean --project` refuses the home folder and anything in, or linked into, `~/.claude`, `~/.codex` or a seat's
  config folder.
- Allow-list pruning no longer removes wildcard rules such as `Bash(ls*)` or `Bash(git * main)`.
- `seat sentinel ignore` and `unignore` resolve a relative folder from where it is typed, not against home.
- Sessions started in a subfolder count as use of a project, and Codex projects are no longer counted as left out as
  idle.
- An unknown config setting says a newer `seat` may have written it, and what to do.
- A run of spaces in the TUI's waiting-update message.
- Docs drop guard claims that didn't hold, and label what hasn't been seen live.

## [0.16.5] - 2026-12-04
The start-up check stays on screen in Claude Code sessions.

### Fixed
- The start-up check is visible in Claude Code sessions: Claude Code cleared the screen as it started, so the lines
  printed before it were gone. The session now shows them as a message at its top, once, through a SessionStart hook
  passed to that session only (`seat hook check`).

## [0.16.4] - 2026-12-04
The start-up check for one project: a folder group can turn it on for its folders only.

### Added
- Folder groups can carry the start-up check: `check = { enabled = true }` on a `[[group]]` turns it on (or off) for
  that group's folders only, over the seat's and `[check]`'s setting. `seat group check on|off|inherit [--group <name>]
  [--output quiet|summary|full]` sets it without editing the config, and `seat group list` shows it.

## [0.16.3] - 2026-12-04
Housekeeping: silence sentinel suggestions by command, leave idle projects out of its runs, and prune a project's
piled-up allow list.

### Added
- `seat sentinel ignore <rule>[@<folder or seat>]` and `seat sentinel unignore` silence a suggestion and bring it back
  without editing the config; without an entry it lists what is silenced. Each run names the entry for its first
  suggestion. Silencing is refused from inside a session.
- `sentinel.idle_days` (90): full sentinel runs leave out projects no seat has had a session in for that long, and say
  how many; `0` checks every project as before. A start in a project still checks it.
- `seat clean --project <dir>`: prunes a project's piled-up allow list, dropping exact Bash commands and repeated
  rules and keeping prefix rules and other settings; the file as it was goes to the trash first.

## [0.16.2] - 2026-12-04
The desktop app's updates: `seat desktop --update` no longer waits when nothing is downloaded, and cleans up the window
the updater relaunches without a seat; doctor and the TUI show both. Plus `scripts/build.sh`.

### Added
- `seat desktop --update` looks first whether the app's updater has a newer version downloaded, and does nothing when
  none waits (`--anyway` goes ahead regardless). After the update it quits the window the updater relaunches without a
  seat.
- `seat doctor` names a window without a seat that started right after an install as the updater's relaunch, and notes
  a downloaded update that waits; its `~/.claude` warning names the updater as one of the causes.
- The TUI's Running tab has an `app` row: the desktop app's version, a waiting update, when the last one was installed,
  and the windows running without a seat (`x` quits them).
- `scripts/build.sh`: builds and installs the latest release, a given one, origin's main or the checkout, then
  refreshes the seats' skills.
- `[sumup] usage = true`: what `seat usage` reads is remembered for 10 minutes, so `seat sumup` can show a seat near its
  limit without the headroom hint. Off unless set, and it makes seatwise ask for nothing more.

### Changed
- The docs claim less about the guard and the sandboxes, and list what gets past them
  ([Limits](docs/limits.md#limits-what-is-enforced-and-what-isnt)). Several earlier statements were stronger than what
  seatwise does. Nothing in how `seat` behaves changed.

## [0.16.1] - 2026-12-02

### Fixed
- The locked `pin-project-lite` is 0.2.19: 0.2.18 was yanked for missing compile-time checks, so `cargo install --locked`
  warned about it. How `seat` runs is unchanged.

## [0.16.0] - 2026-12-02
New ways to hand work on and catch up with it: `seat handoff`, `seat sumup`, session moves and listings, and task
worktrees that seatwise can commit. New checks and hints stay off until you turn them on. One change can break scripts:
what only a person may do now exits 3 when a session asks.

### Added
- A preset key `test_hardening = true`: its Claude Code sessions are told, in their appended system prompt, to finish
  with a pass over edge cases and failure tests. Advice only, and off unless set.
- `seat sumup [--json]`: one screen to catch up on: open handoffs, team tasks waiting, running or failed, pending
  requests, running sessions, and what doctor, the sentinel and usage (with `[headroom] hint = true`) last found.
  Reads only seatwise's own data; inside a seat's session it shows only what concerns that seat.
- `seat sessions [seat] [--json]`: the Claude Code sessions of the seats (id, seat, folder, last change), nothing of
  what was said. For a person; refused from inside a session.
- `seat team work --worktree --commit`: once a task is done, seatwise commits what its session left on the task's
  branch, without running hooks or filters, and lists the files in the task's result. When in doubt it leaves the work
  uncommitted and says why. Off unless asked for.
- A preset key `comments = "callback"`: its Claude Code sessions are asked to write no code comments while working and
  are called back once at the end, after edits, to add the needed ones. Unset by default. Edits made through the shell
  aren't seen, and following the instruction is up to the model.
- `seat session move <session> --to <seat>`: copies a Claude Code session's transcript (with its subagents' files) to
  another seat to resume it there. Refused across orgs and into a seat that may not work in the session's folders
  unless a person passes `--force`; never run from inside a session, and no login is copied. Every copy is recorded
  in the operations log.
- `seat team work --worktree`: each task runs in a git worktree of its own (`<repository>/.worktrees/<task>`, branch
  `seat/<task>`), and the branch is reported when it ends. Merging and removing it stay manual.
- `seat handoff`: hand work from a dialog to a terminal session on the same seat and read it back. `start` writes
  a brief and opens the session (its own git worktree by default); hooks given to that session only keep its status
  and write a summary from its last message, commits, changes and logged calls; `status`, `list`, `show`, `watch`,
  `reply` and `close` read and continue it. New skill `/seatwise:handoff` (run `seat skills install`) and
  `[handoff]` config; logging those sessions' calls is opt-in. Codex seats get the brief as their first prompt only.
- `seat clean`: reports caches, leftovers of removed seats, config and desktop data folders no seat uses, sessions of
  projects that are gone, and what each seat takes up. `--apply` (with `--orphans`, `--stale`) moves them to the trash
  and never deletes; `--keychain` lists whose each Claude Code login item in the macOS keychain is, by name only.
- A hint when a seat is at 90% or more of its 5-hour or weekly limit, naming other seats that may work in the folder
  (or that a team task is addressed to) and have room. `seat usage` shows it from the seats you asked about;
  `[headroom] hint = true` (off by default) lets it ask with other seats' logins too, and adds the hint to
  `seat run`, `seat team work` and the team tools' `task next`. It never switches seats.
- `seat usage` and the TUI show each window's pace: where it ends up at the reset at the rate used so far.
- `seat usage --history [seat]`: tokens and cost per seat, read from the seat's logs by ccusage if you have it.
- `seat team quickstart <lead> <team>`: a first two-seat team in a shared folder with one task run through it, shown
  before anything is written; `--teardown` takes back what it added, and `--demo` walks the board with two throwaway
  seats, without logins or changes.
- `seat team work --permission-mode <mode>` for Claude Code seats.
- `seat team assign --project` warns when the folder guard would keep a seat that gets the task from starting there.
- `seat check [seat] [--json]`: looks a seat over for the current folder (folder, account, login, skills, versions,
  hooks, settings, doctor, sentinel). With `[check] enabled = true` (off by default; per-seat override) `seat run`
  prints the same without ever stopping a start; once its time budget is used up it begins no further slow check. The hybrid skill runs it first.
- `seat statusline`: a status line for Claude Code showing the seat, its preset or profile, and the 5-hour, weekly and
  context use Claude Code passes in. `seat statusline install <seat>` sets it up for a seat and keeps a status line that
  was there running behind it (`--then`); `uninstall` puts it back.
- `seat desktop --update`: app updates fail while several desktop instances share the updater cache. This quits every
  seat's window, lets one update alone and starts the others again; without `--yes` it only shows the plan.
  `seat doctor` notes when several seats' windows run at once.
- `seat doctor` points at Claude seats that don't set `crossSessionInbound`, since Claude Code's session messaging
  crosses seats: a note, or a warning with the suggested value `hold` for seats with enforcement on. Nothing is
  changed.
- The settings catalog knows the keys Claude Code added up to v2.1.334 (`attributionProject`,
  `attributionProjectPolicy`, `disableDirectMcpSkills`, the `policyHelper.*` and `strictPluginOnlyCustomization.*`
  entries, five new environment variables and the `VERTEX_REGION_*` ones). A test fails when a documented key is
  missing; `scripts/refresh-catalog-keys.sh` refreshes the list it checks.
- A built-in `housekeeping` preset for chores on this computer: light profile, file edits accepted without asking
  (Claude Code's `acceptEdits` also lets simple filesystem commands such as `mkdir` and `mv` through), other commands
  still ask.
- `log_operations` (config, or per `[preset.<name>]`; off by default): sessions seatwise starts write every tool call
  to `operations.log` as a title, the operation and the commands it ran. `seat log --operations` shows the end of it.

### Changed
- The offer to apply a usage profile after setup takes `yes` as well as `y`.
- Where `seat` or a folder sits under a path with quotes, `$`, backticks or `%`, guard and session hooks, the status
  line, `headersHelper`, installed skills, the `claude` shim, PowerShell integration, the scheduler's unit and printed
  commands now quote it so it is read as it is. Plain paths are written as before, and commands written by earlier
  versions are still recognised.
- What only a person may do (removing a seat, cleaning up, sandboxes, the vault, approving requests, setting the team
  up or off, restarting desktop apps) now exits 3 (refused) instead of 1 when a session asks, and so
  do team commands from a session that is no configured seat's. Scripts that checked for 1 need updating.
- Every command that changes the config now brings the seats in line afterwards (sandbox and team wiring), not only the
  ones that did before. If a seat can't be brought in line, the command fails and says the config is written.

### Documentation
- The crate description matches the README's opening.
- New [comparison page](docs/comparison.md): seatwise next to claude-swap, claude-squad, ccusage and
  claude-code-account-switcher, with recipes for using ccusage and (untested) claude-squad together with it. The
  README opens with keeping accounts from leaking into each other.

### Fixed
- A sentinel run recorded in the future (the clock was wrong) no longer keeps the sentinel from running, and an
  interval too large to count is refused instead of overflowing.
- `seat team` no longer hands out a task that was closed while it was being claimed. When a chain's next step has
  nowhere to go, the chain stops there and says so, and the task's creator is still told it is done.
- `seat log` shows a log with a bad byte in it, and says so when a log can't be read, instead of showing nothing.
- `seat team work` warns when nobody could approve the session's edits (no permission mode or one that still asks,
  such as `plan` or `default`, a read sandbox, or a Codex seat without a sandbox mode), and a task that fails then
  says so.
- `seat doctor` no longer reports seatwise skills as outdated for a Codex seat that never had them, only because
  other tools use the shared `~/.agents/skills`.
- `seat init` no longer proposes a seat for a folder that only holds a `settings.json`, or for other tools' folders
  (`~/.claude-swap`, `~/.claude-switch`, `~/.claude-acc`, `~/.claude-squad`, also with `-`, `.` or `_` and more
  after the name, and `*-backup`).

## [0.15.1] - 2026-11-29

### Fixed
- `seat hybrid` no longer says "experimental" twice when the `experimental` profile is chosen. A profile with another
  name that turns on experimental features is now noted as "(turns on experimental features)".

### Changed
- Teams are marked experimental in the README and docs, and are outside what 1.0 will promise until they settle.
- The README's license footer and the LICENSE file name the copyright holder.

## [0.15.0] - 2026-11-29

### Added
- The Skill listing budget, `skillListingBudgetFraction`: the share of the context Claude Code gives to Skill names and
  descriptions. The settings catalog knows its range (greater than 0, at most 1), its default (0.01) and its cost.
  `seat settings check`, `seat preset set` and the TUI editor refuse invalid values and warn above 0.05; the TUI asks
  before taking such a value. `seat settings show` and `seat preset options` explain the tradeoff.
- Profiles `skill-light` (0.01), `skill-balanced` (0.02) and `skill-heavy` (0.03), which set only that value. They are
  opt-in, for `--with` or a preset's `profiles`.
- A sentinel rule, `skill-listing-budget`. It reports Skills that likely don't fit the listing (an estimate from the
  installed Skills' descriptions), a share above 0.05, and invalid values, each with the command that changes it. It
  never changes anything.
- `seat doctor` reports a seat `settings.json` that isn't valid JSON, or that sets an invalid Skill listing budget. An
  invalid value in a preset or profile now comes with `seat settings check <name>` and a valid example.
- `seat explain` shows the settings Claude Code defaults when nothing sets them (`defaults` in `--json`). It also says
  which profile, preset and folder group a value came from.

### Changed
- `seat settings search` takes plurals: `skills` finds "Skill listing".
- The seat card in `seat tui` shows the seat's Skill listing budget, or that Claude Code's default applies.

## [0.14.0] - 2026-11-29

### Added
- `seat remove <seat>`: takes a seat out of the config with everything that names it (its folder entries, its places
  in roles, rules and vault grants, its own vault values, the commands that start it, `default_seat`), after showing
  all that and asking. Its config folder stays unless `--purge`, which signs the agent out first (so the login leaves
  the keychain too) and deletes the folder and the seat's desktop app data. `--dry-run` only shows; `--yes` doesn't
  ask. Refused while the seat has a session or desktop app running, and from inside a session.
- Commands of your own: `seat command add <name> <seat|auto>` with session profiles, the home repo, agent arguments
  or the desktop app (`[command.<name>]` in the config). One with a generated command's name replaces it.
  `seat command` lists every command and what it runs (`--json`), `seat command remove` removes one, and
  `seat enable|disable command:<name>` switches it.
- `seat command set prefix|codex-prefix|desktop-prefix|seats|aliases|desktop|claude <value>` and
  `seat command seat <seat> on|off` (`commands = false` on a seat) shape the generated commands.

### Changed
- `seat add` installs the seatwise skills right away and prints the seat's shell commands.
- `seat shell-init`, run again in the same shell, first takes away the functions it defined before, so a removed or
  renamed command doesn't linger in open shells.

## [0.13.1] - 2026-11-29

### Changed
- A new README: a short front page in plain English (what it is, a two-minute start, a tour, an FAQ), with the details
  moved to `docs/`, one page per topic.

## [0.13.0] - 2026-11-29

### Added
- `seat team init` sets up a team: a wizard (shape, role names, seats), a shape without questions (`--shape
  chart|cross|chain`), or a description a seat's agent drafts (`seat team init "a lead and two devs"`). The draft may
  only hold seats, instructions, topics and rules. It is shown first and written only on yes (`--yes`). The TUI's
  Team tab offers the shapes when there is no team.
- `seat team on|off [role|seat]`: the whole team, one role (`enabled = false`) or one seat (pause). An off role reaches
  nobody and takes no new tasks; its sandbox still holds.
- `seat team chart` and the TUI's Team tab show the org chart, learned from the board as a Markov chain. You get each
  handoff's odds, the likeliest way through, each role's chance of ending done or failed, visits, steps and times. It
  also makes suggestions: failing or idle roles, waiting work, back-and-forth. A suggestion that is one change applies
  with `--apply <n>` or `a`; `--json` prints it all.

### Changed
- The TUI's Team tab is the org chart: the team, its roles in the order work reaches them, their seats, and the
  suggestions. Space switches the selected part on or off.
- A config value set back to its default no longer leaves an empty table behind.

## [0.12.0] - 2026-11-28

### Added
- The TUI takes the mouse: click tabs, rows, the actions in the bar and the buttons of a question; scroll with the
  wheel; right-click a row for its menu; drag a row onto a target (a vault entry onto a seat or role grants or revokes
  it, a project onto a seat gives it the folder, a seat onto a role or a sandbox level, a task onto a seat or role hands
  it over, a request onto approve or deny); drag the list's edge to resize it. `m` drags with the keyboard, `.` opens
  the menu, `?` lists every key, and the bar shows only what the selected row can do.
- A Tasks tab: cancel, reopen and hand over tasks. Tabs show how many tasks and requests wait.
- Pasting into a prompt.

### Changed
- Quitting the TUI with unsaved changes, approving a request, and quitting or restarting a running desktop app ask
  first, in a popup.
- The selection follows its item when the list changes order, and the board and the running processes refresh on
  their own every 2 seconds.
- Every change in the TUI, and `seat vault grant|revoke`, `seat sandbox` and approving a request, go through one module
  (`intent`), so they validate and settle the same way: after the config is written, every seat's sandbox and team
  wiring are brought in line, and a seat that can't be fails the command (an approval stays pending). A grant, revoke
  or role change that is in effect already says so and succeeds.

## [0.11.0] - 2026-11-28

### Added
- Sandboxes. `sandbox = "read" | "write" | "full"` on a seat or a role is kept in the agent's own sandbox setting:
  Claude Code's `sandbox` settings (with `read` also denying its file-writing tools), Codex's `sandbox_mode`. A role
  only tightens: the strictest level among a seat and its roles wins. `seat run` passes it with every Claude Code
  session after presets and profiles. A seat whose sandbox can't be written doesn't start. Removing the level takes back
  exactly what seatwise wrote. `seat sandbox [seat] [level|off]` shows or sets it (not from a session), `seat doctor`
  reports and fixes a mismatch, the TUI and the `team` tool show it, a team seat can ask for a looser level with the
  `request` tool, and `seat team work` names it in the worker's prompt.

## [0.10.0] - 2026-11-28

### Added
- Teams of seats. Seats fill roles (`[role.<name>]`: seats, instructions, topics, readable and writable sources), and
  rules (`[[rule]]` from, to, allow) decide who may message, hand tasks to or manage whom. Nothing is allowed without
  a rule; no roles means no team.
- `seat mcp`, the team tools for every seat in a role: `team`, `inbox`, `send`, `task`, `source`, `request` and
  `manage`, as an MCP server on stdio (protocol 2026-07-28, and the earlier `initialize` handshake).
  - Tasks can be chains of steps: each step gets the previous result.
  - Messages go to a seat, a role, a `#topic` or everyone.
  - Every session beats, so the team sees who is live.
  - Config changes reach running sessions on their next call.
  - The tools are wired into each seat with the agent's own `mcp add` command, kept current by `seat run`,
    `seat desktop`, `seat team sync` and `seat doctor --fix`.
- `seat team`: who is in the team and how they are doing, `sync`, `send`, `assign`, `tasks`, `done`, `fail`,
  `cancel`, `reopen`, `inbox`, `pause`, `resume`, `requests`, `approve`, `deny`, and `work` (run a seat's CLI on its
  waiting tasks, unattended).
- Requests: a session asks for a missing role, vault entry or rule; you approve (the config changes) or deny it in
  `seat tui` or with `seat team approve|deny`. Sessions can't decide requests.
- The vault (`[vault.<name>]`): placeholders, secrets and connectors, granted to seats or roles, each seat with its own
  value if you like.
  - Secret values live in the macOS keychain (elsewhere a private file), never in the config or a seat's files.
  - Connectors get the values when they start (`seat vault run`); `export = true` puts an entry into the sessions'
    environment.
  - Managed with `seat vault list|add|set|unset|grant|revoke`.
- `seat tui` has Team, Requests and Vault tabs: pause and resume seats, approve and deny requests, add entries, set
  shared and per-seat values (secrets typed as dots), grant and export.
- `seat doctor` reports team wiring that is missing or outdated, and granted vault entries a seat has no value for.

## [0.9.2] - 2026-11-28

### Added
- Sessions seatwise starts keep the Mac awake while they run (`caffeinate -i`, idle sleep only), as the desktop app
  does for its own sessions, so a terminal session isn't cut off by sleep in the middle of a turn. On by default;
  `keep_awake = false` in the config turns it off.

### Fixed
- The terminal and hybrid skills open the terminal in the desktop app's Terminal panel, beside the conversation,
  instead of a new window: they name the app's terminal tool, which a session may list only as a deferred tool.

## [0.9.1] - 2026-11-26

### Changed
- The `terminal` and `hybrid` skills open the CLI in the desktop app's own Terminal panel, beside the conversation,
  when the session has a tool for it, instead of a separate terminal window. Elsewhere they open a window as before.

## [0.9.0] - 2026-11-26

### Added
- `seat tui` has a Running tab: per seat, its desktop window (on, off, or needing a restart) and its CLI sessions.
  `d` starts the seat's desktop app, `x` quits it, `R` restarts it on the seat (both ask first, since quitting stops
  its Code sessions, as Cmd-Q does), and `t` opens a terminal on the seat in its most recent project. `t` on the
  Projects tab opens one in that project.
- `seat desktop <seat> --quit` quits the seat's desktop window the way Cmd-Q does (the app runs its own quit, saving
  its state) and waits until it has gone; `--restart` then starts it on the seat. A Claude opened from the Dock on the
  seat's data folder counts as the seat's window, so `--restart` is the fix for it.

### Changed
- The hints for a Dock-opened or outdated desktop window name `seat desktop <seat> --quit` / `--restart` instead of
  quitting it by hand.

## [0.8.4] - 2026-11-25

### Removed
- `window` under `[seat.desktop]`, added in 0.8.3. It reset the window to one size on every start, so a size you
  resized to later was lost. The desktop app keeps a resized window's size itself; a window it restores maximized was
  saved while it covered a whole screen. A config that still sets `window` is refused; remove the line.

## [0.8.3] - 2026-11-25

### Added
- `window = "<width>x<height>"` under `[seat.desktop]`: every `seat desktop` start opens the seat's window at that
  size, never maximized or full screen. The app saves a window as maximized whenever it fills a screen's usable area
  and maximizes it on every start after that, so a resized window could keep coming back full screen.
- `seat desktop <seat> --own-folder` moves a seat's desktop data out of the app's usual folder into `Claude-<seat>`,
  login and sessions included (the app must be quit). While a seat uses the usual folder, every Claude opened from the
  Dock, Finder, Spotlight or a login item lands on its data without the seat, and its sessions look gone; `seat doctor`
  now warns about such a seat, and the Dock-window message points here.

## [0.8.2] - 2026-11-25

### Fixed
- A desktop window opened from the Dock, Finder, Spotlight or a login item on a seat's data folder (as with
  `user_data_dir = "default"`) shows the seat's login but reads Code sessions from `~/.claude`, so the seat's sessions
  and environments look gone. `seat desktop <seat>` used to call that "already running" and stop. It now names the
  seat, says nothing is lost and where the sessions are, and exits 1 with how to restart it; `seat doctor` and
  `seat desktop` say the same.

## [0.8.1] - 2026-11-25

### Changed
- The README has a full usage reference: every command and its flags, grouped by task, with examples, and a set of
  real-life walkthroughs. It replaces the short command table.

## [0.8.0] - 2026-11-24

### Added
- `--json` on `seat owner`, `list`, `ps`, `explain` and `doctor`, for orchestrators that need to ask which seat a
  folder belongs to before they start an agent. `seat owner --json` also says which seat `seat run auto` would start
  there. Every document carries `"schema": 1`; fields are only added within a version. The schema, the exit codes
  and the contract for probes, worktrees and subagents are in docs/json.md.
- A config format version: `version = 1` in config.toml (unset means 1). A config from a newer seatwise is refused
  with the version it needs, instead of being guessed at; older formats will be migrated on load.
- A weekly `host-compat` workflow runs seatwise against the latest Claude Code and Codex releases: both start on a
  guarded seat, and the `settings.json` seatwise writes is validated against Claude Code's published settings schema.
- The README says what 1.0 promises (config keys and format, commands, JSON, exit codes, the hook contract, the
  environment variables) and what seatwise protects and doesn't (it isn't a sandbox, it trusts the agent binary, it
  doesn't control the network).

### Changed
- `seat init` proposes `enforcement = "warn"` and writes `version = 1`. A config without `enforcement` still means
  `off`.
- `seat list` ends with the seats that aren't isolated (enforcement off), and `seat doctor` warns about each of them.
  A config where every seat is off is a warning now, not just information.
- Guarded seats fail closed: `seat run` puts missing or outdated hooks back before the session starts, and a `strict`
  seat whose hooks can't be written doesn't start (exit 3).
- `SEATWISE_FORCE=1` is honoured only when typed in a terminal, never inside an agent session or a hook, and it now
  only gets a start past the start checks: the hooks of that session still check it. The tool hook treats a shell
  command that sets or clears `SEATWISE_FORCE`, `SEATWISE_SEAT`, `SEATWISE_CONFIG`, `SEATWISE_REVEAL`,
  `CLAUDE_CONFIG_DIR` or `CODEX_HOME` like a reach into another seat's folder (`warn` asks, `strict` blocks).
- The environment handed to the agent drops every login and identity variable of the Claude, Anthropic, OpenAI and
  Codex families (`*_TOKEN`, `*_KEY`, `CLAUDE_CODE_ACCOUNT_UUID`, `CLAUDE_CODE_USER_EMAIL`, ...), and, when started
  from inside an agent session, all of that session's own variables.
- Hook commands carry a hook contract version (`--contract 1`), and `seat doctor` names a seat whose hooks were
  written for another one. Hooks from earlier versions show as outdated until the next start or `seat install-hooks`
  (Codex asks once to approve the changed hooks).
- `seat doctor` no longer suggests deleting a keychain login no seat uses: such a login may still be live (plain
  `claude`, another config). It now says how to make it a seat, or, for a folder that is gone, where to remove it.

## [0.7.0] - 2026-11-24

### Added
- Exit codes that say why: 1 failure, 2 usage error, 3 refused by the isolation guard (wrong or closed folder, wrong
  org), 4 no such seat, preset or group. Errors can carry a `resolution:` line with what to do about them (for example
  `Use: seat run work` when a folder belongs to another seat). Hooks still exit 2 to block, as Claude Code expects.
- Logs of what seatwise decided, in `<data dir>/logs`. Every failing command, and every `seat run`, writes a run log
  (the newest 50 are kept) and a failing command ends with `log: <path>`. Hook blocks and warnings go to `hooks.log`
  (rotated at 256 KB); `seat log` shows the latest. Lines are redacted and never hold identifiers, credentials or a
  session's arguments.

## [0.6.0] - 2026-11-24

### Changed
- Everything seatwise prints now goes through one output module, which redacts account identifiers in the process
  itself (for an agent, or when output isn't a terminal). That replaces re-running the whole command with its pipes
  filtered, so a new command can no longer leak by being left off a list; panic messages and clap's usage errors are
  redacted too. Commands that hand the terminal over (`run`, `login`, `tui`, `shell-init`, `completions`, `url`) print
  as they are. A closed pipe (`seat list | head`) no longer panics.

### Changed
- A seat, preset or group name that doesn't exist now says what it probably meant: `unknown seat 'wrk' (maybe you
  meant 'work'; known: work, frontier, personal)`. One lookup does it for every command, and the edit-distance
  helper is shared with the settings catalog's typo hints.

## [0.5.0] - 2026-11-24

### Added
- `seat share --adopt [seat]` copies the skills tools leave in `~/.claude/skills` and `~/.agents/skills` (no seat reads
  those folders) into the shared folder and adds them to the seats' `share` (every Claude Code seat if none is named).
  `seat doctor` points at it.
- `seat import projects <file>` reads an older launcher's `projects` file (`<owner> <path>` per line); the same as
  `seat link --from`, and nothing is written unless every line is valid.
- `seat doctor --desktop` lists the running desktop instances and the latest warnings and errors of the log they all
  share, each with the instances that were running when it was written (a line naming a pid goes to that instance).
- `seat doctor` notes a seat's folder that holds other seats' folders (a tool treating it as one project runs all of it
  on the outer seat; use one project per folder), and a `~/.codex` no Codex seat uses (Codex sessions that tools start
  there run without the guard), with the command that adds the seat.

## [0.4.5] - 2026-11-24

### Fixed
- The fresh-login-shell check behind `seat doctor`'s shim finding reads the shell's `PATH` instead of asking
  `command -v claude`, which answers with the `claude` function `seat shell-init` defines.

## [0.4.4] - 2026-11-24

### Fixed
- A linked git worktree outside every configured folder (Claude Code's `.claude/worktrees`, an agent tool's own
  worktree folder) belongs to the seat that owns its main checkout: `seat run auto`, `seat owner` and both hooks
  place it there, so threads in worktrees no longer need their own folder entry.
- `claude --version`, `-v`, `--help` and `-h` through the shim run in folders no seat owns (tools probe the CLI from
  their own folders): on `default_seat`, else the first enabled Claude Code seat, without the folder check. Real
  sessions there are still refused.
- Under an agent, redaction leaves the paths seatwise prints itself (config file, data folder, seat and project
  folders) intact; a UUID inside them no longer turns into `<uuid>`.
- `seat doctor` warns about `~/.claude` only when it holds settings, sessions or instructions. A folder with
  just what the desktop app or a tool left (`bridge-spawn`, `ssh`, a skill) is an info line naming its contents.
- `seat doctor` tells a shim missing from this process's PATH apart from one missing everywhere: when a fresh login shell
  finds it first, it says to restart this terminal or the desktop app instead of warning.

## [0.4.3] - 2026-11-23

### Added
- Compaction tiers: `seat compact <seat> sharp|standard|lazy` (150K tokens, the smartest; 400K; the model's whole
  window), a token count such as `250k`, or `off`; `seat compact all <tier>` sets the default for every seat. The
  tier is Claude Code's `autoCompactWindow`, enforced: kept in the seat's settings.json (so desktop app sessions get it
  too) and passed with every session seatwise starts, where it beats project and local settings. The tiers are also
  profiles (`seat run --with lazy`, a preset's `profiles`), and `seat show` and `seat tui` show a seat's tier.

## [0.4.2] - 2026-11-23

### Changed
- seatwise declares the oldest Rust it builds with: 1.95 (`rust-version`), and CI tests it there. Dependencies updated.

## [0.4.1] - 2026-11-23

### Changed
- The skills' namespace is now `seatwise`: `/seatwise:hybrid`, `/seatwise:terminal`, `/seatwise:status` and
  `/seatwise:home` (0.4.0 called the plugin `b070nd`). `seat skills install` uninstalls, disables and deletes the old
  plugin; `seat doctor` points it out.

## [0.4.0] - 2026-11-23

### Changed
- The seatwise skills are now the `b070nd` plugin on Claude seats: `/b070nd:hybrid`, `/b070nd:terminal`,
  `/b070nd:status` and `/b070nd:home`. `seat skills install` writes it into a marketplace in the seat's config folder,
  enables it in the seat's settings.json, registers it with `claude plugin install`, and removes the old loose `seat-*`
  skills. `seat doctor` (with `--fix`), `seat hybrid` and the seat card in `seat show` and `seat tui` report whether
  a seat's skills are current. Codex seats keep loose `seat-*` skills.
- `seat hybrid` works out a plan first and then carries it out. `seat hybrid --json` prints it: each step `ok`,
  `change` or `open`, and the open choices with the flag for every option, so `/b070nd:hybrid` asks only about those.
  Session-only settings (`--with`) are checked against the settings catalog, and only profiles valid for a session
  are offered; experimental ones are marked.

### Added
- The settings catalog: every Claude Code setting and environment variable (243 settings, 401 variables, from Claude
  Code's docs) with its type, allowed values, where Claude Code honors it, and whether it is experimental, plus the
  combinations the docs warn about. `seat settings search`, `seat settings show` and `seat settings check` use it.
  `seat doctor` and `seat explain` check presets and profiles against it: bad values, typos with suggestions, and
  settings Claude Code ignores where a preset is applied.
- `seat preset new` and `seat preset edit`: build or change a preset step by step in the terminal. Only settings
  Claude Code honors where the preset is applied are offered, and choices that add a problem (bad values, typos,
  documented clashes) are refused, so what it writes is valid. `seat preset set`, `unset`, `profiles` and `options`
  do the same one setting at a time, for scripts and skills.
- `seat show <seat>` and `seat projects` (both with `--json`): a seat in full, with its projects, and every project
  folder with its seat, preset, session count and last use.
- A built-in `experimental` profile that turns on Claude Code's experimental Code Mode for a session
  (`--with experimental`).

### Changed
- `seat tui` is redesigned: a list on the left and a card on the right, colored by health. Each seat card shows
  account, plan, identity, isolation, links, profile, desktop app, usage limits as bars (`u` loads them) and the
  seat's projects. A new Projects tab shows each folder's seat, preset, sessions, last use, and what a session there
  runs with. On the Presets tab, `e` opens an editor that searches the settings catalog and only takes valid choices.
- The seat views (`seat show`, `seat tui`) say "hooks outdated" rather than "hooks missing" when a seat's hooks point at another `seat` binary.
- Session presets and profiles export environment variables Claude Code reads only from the launch environment, so
  they take effect instead of being ignored in `--settings`.

## [0.3.0] - 2026-11-23

### Added
- A seat whose desktop app already runs in the app's default data folder (signed in there before seatwise, or started
  with the seat's `CLAUDE_CONFIG_DIR` by hand) is recognised: `seat init` writes `user_data_dir = "default"` for it,
  `seat doctor` suggests it and `seat doctor --fix` adds it, `seat desktop` lists the instance under that seat, and
  `seat desktop <seat>` no longer starts a second, signed-out instance next to it.

### Changed
- `.gitignore` also keeps local config copies, config backups and `.env.local` out of the repository.

## [0.2.0] - 2026-11-22

### Fixed
- seatwise ignores `XDG_CONFIG_HOME` / `XDG_DATA_HOME` when they point into a temporary folder or a session's scratch
  workspace (the desktop app's sessions set them), instead of reading and writing a throwaway config there whose path
  also contains account identifiers. `seat doctor` says when it ignored one.
- A session started from inside another agent session (`seat run`, `seat term` from a desktop Code session) no longer
  inherits that session's `ANTHROPIC_BASE_URL`, `CLAUDECODE`, `CLAUDE_CODE_ENTRYPOINT` or `CLAUDE_CODE_SSE_PORT`. A base
  URL set in your own shell is kept. `CLAUDE_CODE_OAUTH_TOKEN` is cleared like the other stray credentials.
- `seat list` and `seat doctor` no longer report a seat as signed in (`IDENTITY ok`) when only its account is
  recorded: a Claude Code seat needs its login too (`.credentials.json`, or the macOS keychain item for its config
  folder). Such a seat shows `signed out (login gone)` / `SIGNED OUT`, and doctor reports it as an error.
- `eval "$(seat shell-init zsh)"` works when aliases with the same names already exist (`alias claude=...` from an
  older setup). zsh used to stop with a parse error and define nothing; the functions are now written as
  `function NAME { ... }`.

### Added
- `seat unlink --missing` removes folder entries whose folder no longer exists; it names no paths, so it works inside
  a guarded session. `seat doctor --fix` does the same.
- `seat link --from <file>` assigns many folders at once from `<owner> <path>` lines, and writes nothing unless every
  line is valid.
- `seat desktop <seat>` (macOS) starts the installed Claude desktop app on a seat: its own data folder
  (`--user-data-dir`, default `~/Library/Application Support/Claude-<seat>`, or `user_data_dir = "default"`) and the
  seat's `CLAUDE_CONFIG_DIR`, `SEATWISE_SEAT` and `BROWSER`. It never starts a second instance on the same data
  folder, and warns before a first sign-in while other instances run (macOS hands the Google sign-in answer to the
  oldest instance). `seat desktop` alone lists the running instances. Optional `[seat.desktop]` sets `app` and
  `user_data_dir`; `seat shell-init` defines `claude-desktop-<seat>` (`shell.desktop_prefix`).
- `seat doctor` reports desktop instances started without a seat (Dock or Finder), running with an outdated
  setup (restart them), or sharing a data folder.
- `seat doctor` warns when Claude Code's default `~/.claude` exists but no seat uses it (something started Claude
  Code without a seat), and when the keychain still holds a login for a config folder no seat uses, with the command
  that removes it.

### Changed
- `seat init` no longer proposes an agent's default folder (`~/.claude`, `~/.codex`) as a seat when seats with
  folders of their own exist: it is written commented out, as usually left over, and its folders are left out.
  Folders guessed from sessions in several subfolders are marked "Check it".
- seatwise is licensed under MIT only (it was MIT OR Apache-2.0), copyright b070nd. Releases up to 0.1.0 stay
  available under both licenses.
- The README covers every way to install: from crates.io (`cargo install seatwise`), from GitHub, or a prebuilt
  release binary.

## [0.1.0] - 2026-11-22

First release.

### Added
- Seats: one config folder, login and organization per Claude Code or Codex account (`agent = "codex"` gives a seat
  its own `CODEX_HOME`). `seat init` proposes a config from the config folders already on the machine, pins each
  seat's account and suggests folders from session history; temp, app-data and per-session scratch folders are left out.
- Folder ownership: each folder belongs to a seat, is a shared start folder (`any`) or is closed (`none`); the longest
  matching folder wins. `seat run auto`, `claude-<seat>` and an optional `claude` shim start the right seat.
- Isolation between seats, off by default: `warn` or `strict` hooks check prompts and file and shell tool calls, and a
  wrong-org login is caught at launch and in prompts.
- Per-seat link handling: the default browser, any browser command or profile, or the clipboard, including `/login`.
- Plans and usage: `seat profile` sizes `light`, `balanced` or `heavy` settings to the seat's plan; `seat usage` shows the
  5-hour and weekly limits used.
- Use-case presets (`explore`, `build`, `review`, `quick`, or your own) for folder groups, applied per session or written
  into the project, with a fingerprint in `SEATWISE_PRESET`. `seat explain` shows every settings layer and what it set.
- The sentinel: fixed checks for settings that cost more than they need to, on start or on a schedule (launchd,
  systemd user timer or Task Scheduler), with desktop notifications. It only reports.
- `seat tui`: turn seats, agents, presets, folder groups and the sentinel on and off in one screen.
- Desktop app and terminal side by side: `seat term` and `seat hybrid` (folder, skills, preset and a terminal on the same
  seat, in one step), and the seatwise skills for the desktop app.
- A home repo per seat, with a generated list of pointers to that seat's repos only.
- `seat doctor [--fix]`, `seat list`, `seat ps`, settings snapshots (`seat sync`), `seat add --from` (copies setup,
  never a login), shell integration for bash, zsh, fish and PowerShell.
- Codex logins by ChatGPT account or by API key (shown as "API key"; the key is never read or kept).
- Privacy: org UUIDs, org names, emails and account ids are replaced by placeholders such as `<org:work>` whenever an
  agent runs seatwise or its output is piped; hook messages never contain them, and a seat's token is only ever sent to
  Anthropic's usage endpoint.

[Unreleased]: https://github.com/b070nd/seatwise/compare/v0.23.5...HEAD
[0.23.5]: https://github.com/b070nd/seatwise/compare/v0.23.4...v0.23.5
[0.23.4]: https://github.com/b070nd/seatwise/compare/v0.23.3...v0.23.4
[0.23.3]: https://github.com/b070nd/seatwise/compare/v0.23.2...v0.23.3
[0.23.2]: https://github.com/b070nd/seatwise/compare/v0.23.1...v0.23.2
[0.23.1]: https://github.com/b070nd/seatwise/compare/v0.23.0...v0.23.1
[0.23.0]: https://github.com/b070nd/seatwise/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/b070nd/seatwise/compare/v0.21.1...v0.22.0
[0.21.1]: https://github.com/b070nd/seatwise/compare/v0.21.0...v0.21.1
[0.21.0]: https://github.com/b070nd/seatwise/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/b070nd/seatwise/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/b070nd/seatwise/compare/v0.18.1...v0.19.0
[0.18.1]: https://github.com/b070nd/seatwise/compare/v0.18.0...v0.18.1
[0.18.0]: https://github.com/b070nd/seatwise/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/b070nd/seatwise/compare/v0.16.5...v0.17.0
[0.16.5]: https://github.com/b070nd/seatwise/compare/v0.16.4...v0.16.5
[0.16.4]: https://github.com/b070nd/seatwise/compare/v0.16.3...v0.16.4
[0.16.3]: https://github.com/b070nd/seatwise/compare/v0.16.2...v0.16.3
[0.16.2]: https://github.com/b070nd/seatwise/compare/v0.16.1...v0.16.2
[0.16.1]: https://github.com/b070nd/seatwise/compare/v0.16.0...v0.16.1
[0.16.0]: https://github.com/b070nd/seatwise/compare/v0.15.1...v0.16.0
[0.15.1]: https://github.com/b070nd/seatwise/compare/v0.15.0...v0.15.1
[0.15.0]: https://github.com/b070nd/seatwise/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/b070nd/seatwise/compare/v0.13.1...v0.14.0
[0.13.1]: https://github.com/b070nd/seatwise/compare/v0.13.0...v0.13.1
[0.13.0]: https://github.com/b070nd/seatwise/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/b070nd/seatwise/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/b070nd/seatwise/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/b070nd/seatwise/compare/v0.9.2...v0.10.0
[0.9.2]: https://github.com/b070nd/seatwise/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/b070nd/seatwise/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/b070nd/seatwise/compare/v0.8.4...v0.9.0
[0.8.4]: https://github.com/b070nd/seatwise/compare/v0.8.3...v0.8.4
[0.8.3]: https://github.com/b070nd/seatwise/compare/v0.8.2...v0.8.3
[0.8.2]: https://github.com/b070nd/seatwise/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/b070nd/seatwise/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/b070nd/seatwise/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/b070nd/seatwise/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/b070nd/seatwise/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/b070nd/seatwise/compare/v0.4.5...v0.5.0
[0.4.5]: https://github.com/b070nd/seatwise/compare/v0.4.4...v0.4.5
[0.4.4]: https://github.com/b070nd/seatwise/compare/v0.4.3...v0.4.4
[0.4.3]: https://github.com/b070nd/seatwise/compare/v0.4.2...v0.4.3
[0.4.2]: https://github.com/b070nd/seatwise/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/b070nd/seatwise/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/b070nd/seatwise/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/b070nd/seatwise/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/b070nd/seatwise/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/b070nd/seatwise/releases/tag/v0.1.0
