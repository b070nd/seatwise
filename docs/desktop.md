# Desktop app, terminals and home repos

[← docs](README.md) · [README](../README.md)

In the desktop app, chat as usual; when a task needs the CLI (a long-running command, an experimental feature, your own
shell), ask for a terminal. `/seatwise:terminal` runs `seat term`, which opens one on the same seat and project:

```sh
seat skills install            # every seat: /seatwise:hybrid, /seatwise:terminal, /seatwise:handoff, ...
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
`seat-hybrid`, `seat-terminal`, `seat-handoff`, `seat-status` and `seat-home` skills.

`seat term` takes the seat from the session's config folder (or the org the desktop app exports, when exactly one seat
is pinned to it) and the project from `CLAUDE_PROJECT_DIR`. `terminal.profile` sets the profile it uses by default.

## Hand work to the terminal and read it back

A dialog is good at finding out what to do; a terminal session is good at doing it for a long while. `seat handoff`
passes the work across on the **same seat**, with a written brief, and brings the result back as a summary. It only
pulls: the dialog reads when it wants to, and nothing depends on sessions messaging each other.

In the desktop app, ask to "hand this to the terminal" (`/seatwise:handoff`): the skill drafts the brief, shows it to
you, and opens the session. From any shell:

```sh
seat handoff start --goal "Fix the retry backoff" --brief-file brief.md   # opens a terminal that follows it
seat handoff status                       # open, working, idle, stopped, done, closed
seat handoff watch h-1202-fix-the-retry-backoff    # calls and turns as they happen; gives up if none starts
seat handoff show h-1202-fix-the-retry-backoff     # the summary
seat handoff reply h-1202-fix-the-retry-backoff "Also cover the timeout case"
seat handoff close h-1202-fix-the-retry-backoff --remove-worktree
```

**The record** is a folder, `<data dir>/handoff/<id>/`, with `brief.md` (replies are `brief-2.md`, ...), `meta.json`,
`status.json`, `last.md` (the terminal session's last message) and `summary.md`. Ids look like `h-1202-fix-the-retry-backoff`.
A brief gets a goal and a report format (*What I did*, *Commits*, *Open questions*) if it has none; it is at most
64 KiB. Briefs, replies, the last message and the summary pass through the redactor; `meta.json` and `status.json`
also hold folder paths and the terminal session's id as they are.

**The session** is started by `seat run`, so the folder and organization checks are the ones of any start, and a
handoff never changes seat: from inside a session, only that session's seat. A Claude seat gets
`-n <id>`, a git worktree of its own (`-w <id>`, in a repository with a commit) and the brief appended to its
instructions. Only that session gets three more hooks:

- on start, the brief and its follow-ups are put back after a compaction (about 9500 characters; the rest it reads
  from the files);
- after each turn, the status is updated;
- at the end, the summary is written: the last message, commits since the start, diff stat and uncommitted files, the
  last logged calls (with `log_operations`), and the open questions. If the end is never recorded, `status` and
  `show` notice that the process is gone and build the summary then.

Git facts come from the handoff's own checkout only; if its worktree is gone, the summary says they are unavailable.
The git commands behind them run no program the repository names (filters, fsmonitor, external diffs, signature
checks). `reply` resumes the session; if none ever reported, or its transcript is gone, it starts one with the brief and the
follow-ups.

```toml
[handoff]
worktree = "always"        # auto (only when the checkout has uncommitted changes), always, never
log_operations = true      # off by default: keep that session's calls in operations.log, tagged handoff=<id>
summary_timeout = 10       # seconds the end hook may take (1 to 60)
keep_days = 30             # finished handoffs older than this are forgotten at the next start; 0 keeps them
```

**Codex seats** get the brief as the first prompt, and nothing more: no hooks, session name or worktree, so no status
updates or last message. `seat run` stays beside the session and, when it exits, records it as done (exit 0) or
stopped, with a summary built from what git can tell.

### Known limits

- **The session id of a running dialog** is only in an undocumented variable (`CLAUDE_CODE_SESSION_ID`), so nothing
  here relies on it.
- **Nothing accepts messages for you.** `seat run --handoff` doesn't set `crossSessionInbound` to `accept`.
- **The dialog's own conversation isn't carried over.** Resuming a desktop session in the CLI
  (`claude --resume <id> --fork-session`) has not been verified across the two, so there is no option for it. The
  brief is what the terminal side knows.
- **Messaging is not used.** Whether a desktop Code session can be addressed from a terminal session depends on the
  Claude Code version the app bundles, and is unverified. A handoff session in a mode that asks for permission, or one
  that never asks, may hold messages from the other side: type the line `reply` prints into the terminal then.
- **Session messaging is not bound to a seat.** Claude Code scopes it to the operating-system user; see the
  [security model](security.md#what-it-does-not-protect-against). A handoff doesn't change a session's
  `crossSessionInbound`.
- **The end hook may not run**, for one when the terminal window is closed. Then the summary is built on the next
  `status` or `show`, from the last turn that ended.
- **The start commit** is the one checked out in the session's folder when it first starts. If Claude Code bases the
  new worktree on another commit, the list of commits starts there.
- **A worktree costs a checkout** (and often a dependency install). `--worktree never` or `auto` avoids it; the
  session then shares your checkout.
- **Codex** has no handoff hooks, as above.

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
  says so, with the version that waits. `seat desktop --update` first looks whether the updater has a newer version
  downloaded (the bundle `ShipItState.plist` names in that cache, newer than the installed app); if none waits, or what the updater wrote can't be read, it says so and does nothing, unless
  `--anyway` (when the instances keep breaking each other's downloads, one alone can fetch it). Otherwise it shows the
  plan; with `--yes`, from your own terminal, it quits every seat's window, starts the first one alone, waits up to 10
  minutes (`--timeout`) for the version on disk to change (accept "Relaunch to update" if the app offers it), restarts
  that window on its seat and starts the others again. Quit windows that run without a seat first. If no new version
  arrives, or another version than the downloaded one (or a later one) does, everything is started again anyway, and it
  exits with 1; so it does when the first seat couldn't be put back on its seat. Before it quits the first window it notes which seats ran, until they
  run again. Killed on the way (Ctrl-C, a closed terminal, a restart), it leaves that note: `seat doctor` and
  `seat desktop --update` name the seats left closed, and `seat desktop --update --yes` starts those and stops there;
  run it once more to update. Seats of another config on the same data folder are named and left to that config, and
  so is what a note of 0.21.1 names, which doesn't say which app it was. While one update runs, a second one says so and does nothing.
- **The updater relaunches the app without a seat.** After it installs an update, the updater starts the app again
  with launchd's environment, so on no seat: a window whose Code sessions use `~/.claude`. `seat desktop --update`
  quits that window itself during its own run: only one without a seat, on the app's usual data folder or the updating
  seat's, started within 5 minutes after an install that changed the version (`ShipIt_stderr.log`). Any other window
  without a seat, such as one you opened from the Dock while it waited, is named and left to you. A relaunch from an
  update the app installed by itself you quit yourself (Cmd-Q): `seat doctor` names it as the updater's by the same
  5 minutes, and the TUI's Running tab shows the app's version, a waiting update and the windows without a seat on its
  `app` row (`x` quits them).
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

### One account for the app and the command line

The desktop app and the command line sign in separately: Anthropic documents no way to hand a login from one to the
other, and seatwise doesn't copy tokens between them (a renewed login replaces the old one, so a copy could sign the
other side out). What it does is take you through both, and tell you when they differ:

```sh
seat login work --desktop
```

signs the command line in, then opens the seat's desktop app and names the account to sign in with there. After that,
each prompt in a Code session of the app compares the two. If they differ, the session says so once, and `seat list`,
`seat show`, `seat check` and `seat doctor` show it. It is a warning: only a pinned org or email (`seat pin`) with
`enforcement = "strict"` blocks prompts.

In a session of the app a pin is held against the app's own account, whatever the command line is on. If the app doesn't
say its organization, or its email while one is pinned, that counts as not matching: the command line's email stands in
only when both report the same account id.

- The app tells its sessions which account it is on; seatwise keeps a digest of it, never the login or a name. Until
  the first prompt in the app's Code tab, and after its data folder moved or was replaced, the answer is "not known".
  It is as old as the last such prompt, and is shown with that age: a change in the app since then shows at the next
  one.
- Two seats with one `user_data_dir` have one login. `seat doctor` reports that, neither is opened, and their accounts
  aren't compared.
- It needs the guard's prompt hook, so with `enforcement = "off"` nothing new is noticed.
- Claude Code before 2.1.352 let desktop sessions write their account over the command line's record of its own. The
  two can then look the same when they aren't.
- Not yet seen in a live desktop session.
