# Desktop app, terminals and home repos

[← docs](README.md) · [README](../README.md)

In the desktop app, chat as usual; when a task needs the CLI (a long-running command, an experimental feature, your own
shell), ask for a terminal. `/seatwise:terminal` runs `seat term`, which opens one on the same seat and project:

```sh
seat skills install            # every seat: /seatwise:hybrid, /seatwise:terminal, /seatwise:status, /seatwise:home
seat hybrid --check            # what is set up for this project, changing nothing
seat hybrid --link --preset build --with experimental
seat term --with experimental  # just the terminal, from any shell
```

`seat hybrid` sets up the command-line side in one step, then opens the terminal. It makes sure the project folder
belongs to the session's seat (`--link` assigns an unassigned one), installs the seat's skills, gives the project a
use-case preset (`--preset`), and opens a terminal with session-only settings (`--with`). It refuses a folder that
belongs to another seat. The session-only settings are checked against the settings catalog first: a profile that
gives settings Claude Code would not take in a session is refused before anything changes.

In the desktop app, run `/seatwise:hybrid` or ask for "hybrid mode" or "the CLI for this project". The skill reads the
plan (`seat hybrid --json`: each step `ok`, `change` or `open`, and the open choices with the flag for each option)
and asks you only about the open choices: whether the folder should belong to the seat, a preset, and session-only
settings such as `--with experimental` (Code Mode), offering only profiles that are valid for a session.

On Claude seats the skills come as a plugin named `seatwise`, so they share one namespace and stay out of the way of
your own skills. It lives in a small marketplace in the seat's config folder (`seatwise-plugins/`), is enabled in the
seat's settings.json (`extraKnownMarketplaces` and `enabledPlugins`) and registered with `claude plugin install` in
that seat. Claude Code reads it in place: after an upgrade, `seat skills install` updates it for the next session, or
`/reload-plugins` in a running one. The loose `seat-*` skills of seatwise 0.3 and earlier are removed (folders you
changed are left alone), and `seat doctor` notices outdated skills. Codex has no plugins: its seats keep loose
`seat-hybrid`, `seat-terminal`, `seat-status` and `seat-home` skills.

`seat term` takes the seat from the session's config folder (or the org the desktop app exports, when exactly one seat
is pinned to it) and the project from `CLAUDE_PROJECT_DIR`. `terminal.profile` sets the profile it uses by default.

## The desktop app on a seat (macOS)

```sh
seat desktop work            # or claude-desktop-work after `seat shell-init`
seat desktop                 # which instances run, on which seat, since when
```

Every seat runs the same installed `/Applications/Claude.app` (no copies), with its own data folder
(`~/Library/Application Support/Claude-<seat>`: the desktop's own login and settings) and the seat's
`CLAUDE_CONFIG_DIR`, `SEATWISE_SEAT` and `BROWSER`, so its Code sessions get the seat's hooks, folders and links. A
seat that already uses the app's usual folder keeps it with `user_data_dir = "default"` in `[seat.desktop]`.

**Already signed in to the desktop app?** Its login lives in the app's usual folder, not in `Claude-<seat>`. When the
app runs there for one of your seats (started with that seat's `CLAUDE_CONFIG_DIR`, from the Dock for a seat in
`~/.claude`, or by an older setup), `seat init` writes `user_data_dir = "default"` for that seat, `seat doctor`
suggests it (`seat doctor --fix` adds it), and `seat desktop <seat>` won't start a second, signed-out instance next to
it. Only one seat can have the usual folder.

That keeps the login, but the usual folder is also where every Claude opened from the Dock, Finder, Spotlight or a
login item lands, without the seat. Such a window shows the seat's desktop login but reads Code sessions from
`~/.claude`, so the seat's sessions and environments look gone (they aren't: they are in the seat's config folder).
Move the seat out once:

```sh
seat desktop work --quit         # quits that window, as Cmd-Q does
seat desktop work --own-folder   # moves the usual folder to Claude-work, login and sessions included
seat desktop work
```

After that, a Dock launch opens a new, signed-out window that can't hide anything. `seat doctor` reminds you while a
seat still uses the usual folder, and `seat desktop <seat>` refuses to call a Dock-opened window on its folder
"already running".

- **App updates need turns.** All instances share one updater cache
  (`~/Library/Caches/com.anthropic.claudefordesktop.ShipIt`), so an update fails while several run, and `seat doctor`
  says so. `seat desktop --update` shows the plan; with `--yes`, from your own terminal, it quits every seat's window,
  starts the first one alone, waits up to 10 minutes (`--timeout`) for the version on disk to change (accept
  "Relaunch to update" if the app offers it), restarts that window on its seat and starts the others again. Quit
  windows that run without a seat first. If no new version arrives, everything is started again anyway.
- **One instance per seat.** If the seat's instance already runs, `seat desktop` says so instead of starting a second
  one on the same data folder.
- **Signing in while other instances run.** A Google sign-in answers through a `claude://` link, which macOS hands to
  the *oldest* running Claude; that one ignores it, and the new seat keeps waiting on its login page. Sign in with
  your email (you type the code into the app), or quit the other Claude windows until the new one is signed in.
  `seat desktop` reminds you when a seat starts for the first time while others run.
- **Starting from the Dock or Finder** gives no seat: the app uses `~/.claude` (no hooks) and its usual data folder.
  `seat doctor` reports such instances, and `~/.claude` coming back; on a seat's folder, see `--own-folder` above.
- **An instance keeps the environment it started with.** After changing a seat's link handling or config folder,
  `seat doctor` says which desktop to restart; `seat desktop <seat> --restart` (or `R` in `seat tui`) does it.
- Deleting a seat's data folder signs that desktop seat out.
- All instances write to one `~/Library/Logs/Claude/main.log`; `seat desktop` lists their start times to match lines.

A home repo is where a seat's sessions start. `seat home init <seat>` creates `~/<seat>-home` with `AGENTS.md`,
`CLAUDE.md` (`@AGENTS.md`), `skills/` and `docs/`, and writes an "Other repos" block listing the seat's own git repos:
`- name (description): path. Clone from <remote> if missing.` The block is regenerated by `seat home sync`; the rest of
the file is yours. Skills in `skills/` are copied into the seat on every start, so they work in all its projects.
`seat doctor` warns when a home repo mentions another seat's folder.
