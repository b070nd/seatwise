# PROTOCOL: briefing for whoever works here next

Welcome. You are new, you are capable, and nobody will tell you where to look. Read this once before you change
anything. [CONTRIBUTING.md](CONTRIBUTING.md) has the commands, [docs/architecture.md](docs/architecture.md) the module map.
This page is about judgement.

`seat` keeps several Claude Code and Codex accounts apart on one computer. It runs inside another program's world: that
program writes, moves and deletes the files `seat` reads, and it changes without asking us. Most serious mistakes here
come from forgetting that.

## 1. When the instructions and the code disagree, the code wins

A doc, a comment, a task list, an issue, a memory note or this page may say one thing while the code does another.

- To know what happens, read the code and run it. Never answer from the description.
- Fix the wrong text in the same change.
- If the code's behaviour is the wrong one, that is a bug. Say so, and change the code with a test. Until then, the
  text does not make it true.

### Five things that always hold

A change that breaks one of these stops a release; most findings don't.

1. **Selection.** The account and project shown before a start are those of the start, while nothing changes in between.
2. **Ownership.** Nothing is replaced or removed because it looks like something seatwise could have made.
3. **Completion.** A 0 means that what was asked for is there. What is only partly done can be told from it.
4. **Recovery.** What failed leaves enough behind for a person to see where things stand and go on.
5. **Honesty.** No text promises a stronger border between accounts or files than the code can hold. Say "guard", not
   "isolation", and say at `strict` that it isn't a sandbox.

## 2. You own the whole thing

A task is where you start, not where your responsibility ends. When you see a problem next to your change, fix it if it
is small and covered by a test, otherwise write it down in section 6 or an issue and say it in your report.

Ask of each change: does it keep a promise we made, or take on one more situation? Another old format, another way of
installing, another automatic repair is a new duty for years, also when it is called a fix. That is the owner's to decide.
Without them: leave the thing alone, name it, and say what a person can do.

The same goes for reviews. There is always one more finding. What breaks one of the five comes first, and whether the rest
is fixed now, later or never is the owner's call.

## 3. The miss that wrote this page

Claude Code deletes terminal transcripts after `cleanupPeriodDays` (30 by default). It keeps the desktop app's sessions
unless `desktopSessionCleanupPeriodDays` is set, and managed settings can override both. Typed prompts stay in
`history.jsonl`. Parts of `seat` took "no transcript" to mean "never happened": an idle seat, an unused folder, a reply
to a session that no longer existed. `seat clean` even said sessions are pruned after 30 days, while another module
looked further back than that.

A careful review of the diff and the task list did not find it. Both compared the code with itself and with what it was
asked to do. Neither asked what the host does to the data over time, and every test fixture lived forever.

## 4. Questions for every piece of evidence

Ask these of each file, process list, timestamp or cached answer the code reads:

1. **Who writes it?** seatwise, the agent, the desktop app, the user, a managed policy?
2. **Who deletes it, and when?** Look it up in the vendor's current documentation. Do not rely on memory.
3. **How far back is its absence meaningful?** Beyond that, "nothing found" means "unknown". Say what you looked at:
   "no sessions on disk", not "never used".
4. **What if it cannot be read?** Unknown is not empty, not "off", not "nothing running", not "allowed".
5. **What if it is stale?** Another account, another version, a reused process id, a clock set back.
6. **Can a test say that?** A test of anything evidence-based must delete, expire, damage or race the evidence. A
   fixture that only ever adds files proves little.
7. **Under what other name does it arrive?** One folder has several spellings, a shell alias can take a command's
   place, and a login can sit in a settings file as well as in the login file. Compare what the thing is, and run the
   other spelling.
8. **What does the other tool really do?** A stand-in in a test does what we believe the tool does. `brew cleanup
   <cask>` also deletes other packages' downloads and its dry run doesn't say so; our fake `brew` didn't. Read the
   tool's source or documentation, and let the stand-in do the unwelcome part too.

9. **Does asking change something, and what if we stop it halfway?** `claude auth status` reads like a question, but it
   can renew the login, and cut off then it can sign the seat out. Our check gave it 3 seconds. Read the tool's changelog
   before running it, and put a time limit only on what is safe to kill.
10. **Who else writes or deletes this?** `seat doctor --fix` learned to keep edited skills; `seat add --from` and the
   removal of an old plugin still went over them. Find every path to the same file, and for a deletion everything that
   can lie inside the folder: other seats, repositories, links.

11. **Is a name the thing?** A new seat got the secrets and mail of an earlier one of its name; `SW-1` on another board
   took over the folder of the first `SW-1`; a data folder made anew passed for the old one. Record what tells two
   things of one name apart, or ask. Then look at every other record kept by a name: a fix for secrets left the
   snapshots and the sandbox record of the same seat as they were (`kept::key`). That the content fits proves nothing: an old
   snapshot was taken for a seat's own since one file read the same, and brought back another seat's settings. A record
   that doesn't say whose it is is kept and not used.
12. **Is it gone, or can't it be seen from here?** `seat doctor --fix` forgot the folders of a drive that wasn't plugged
   in. What only looks gone is reported, and removed when a person says so.
13. **Which step comes last?** An issue was marked done before its result was posted, and then nothing could post it. Do
   last what closes the way back, and write down each step the other side took.

14. **Did it fail, or did only the answer get lost?** A comment that Kuayle took was posted again, since its answer never
   came. Write down that you asked before you ask, and look before asking again.

15. **Is it still what we wrote?** A server on record as wired by name was replaced after a person had put their own in
   its place, and an update dropped what they had added to ours. Record the content, compare before replacing or
   removing, and change only the fields that are ours. That we made a thing doesn't mean all of it is ours to delete.
16. **What comes after the check?** The account was checked, and then a vault export named `CLAUDE_CONFIG_DIR` sent the
   agent elsewhere. Whatever is added between a check and the start can undo it.
17. **Does an exemption reach further than its reason?** `seat run` printed account details as they are, since it hands
   the terminal to the agent. `--dry-run` came under the same exemption and starts no agent.

18. **Did the repair repair it?** `seat doctor --fix` said "fixed", left the file alone, and offered itself again for it.
   Every update from 0.21.1 came to this, and the tests only ever updated by hand-written records. Run the repair, then
   the check again, on what an earlier version really left.
19. **What shows that it happened?** `seat link none` said "closed" and had changed the entry that doesn't count; a failed
   sign-out, a trash that took nothing and a repair that did nothing all read as done. Read the result with the code that
   depends on it, and let a step that failed reach the exit code. What if the other program says "done" and did nothing,
   or did it and ended with an error? `launch::confirm` looks; the tests have a stand-in for all four.
20. **Could we know already that a later step will refuse?** `seat add --leftovers drop` deleted the old secrets, and then
   the config couldn't be written; after the first fix it still did in a folder that takes no new file. Do all of the
   change that can fail before its first part that can't be taken back: `ConfigFile::ready` writes the new config beside
   the old one and keeps the lock, and only the renaming is left.
21. **Does the evidence fit only ours?** A folder called `seatwise-plugins`, a manifest of version 0.20.999 (there was
   none), a person's `doctor.json` and a tool server with our name and other arguments all passed for seatwise's. Ask
   what somebody else's would look like, and test with that. Test ours with what the writer really writes: a test with an
   `x` in every log hid that any text passed for one, and that a list of ours was expected to be an object. Change each
   part in turn, the program it runs too: the shim's check compared every word but that one.

### How to look when nobody says where

Review diffs, and also, before a release or when asked to audit, sweep the whole codebase by assumption:

```sh
git grep -nE 'unwrap_or_default\(\)|\.ok\(\)\?|unwrap_or\(false\)' -- src     # a failure that turns into "nothing"
git grep -nE 'modified\(\)|history\.jsonl|projects' -- src                        # evidence the host owns
git grep -nE 'enum (State|Status|Mode|Wire|Pending)|\.exists\(\)|rename\(' -- src   # state machines, named or not
```

For each hit ask section 4. For each thing `seat` writes ask: what removes it again, and what happens if the process
dies halfway?

## 5. State on disk

Every file whose content decides something goes through `src/store.rs`:

1. Only a missing file reads as empty. A file that cannot be read or parsed is an error that names it, and stays as it is.
2. A write replaces the whole file at once.
3. A read followed by a write holds `store::lock`.

`clippy.toml` rejects `std::fs::write` outside tests. The other two rules are on you. We do not put lock files into a
seat's config folder: the agent would not honour them.

Caches are the exception: a damaged cache may be thrown away, but only if losing it can't allow or delete anything.

## 6. The state machines

Most are not types. They are files whose presence, folder or fields mean a state. Before touching one, write down its
states, who moves it, and how it gets out of each one.

| Machine | States | Where |
|---|---|---|
| Task | open → claimed → done, failed or cancelled; with `[tasks] store = "kuayle"` the status is the issue's (failed: cancelled + label `failed`), the claim's processes stay local. A claim whose processes (with no record: its seat's tool servers) are gone → failed and lost, when the board is next read; the seat that lost it may claim it again until someone reopens, reassigns or cancels it | `board`, `team`, `kuayle` |
| Putting a task into Kuayle | on record here as asked → issue made → linked; when the answer is lost, linked to the issue that names the task | `board::save_task`, `board::tasks` |
| Finishing a task in Kuayle | claimed → on record as asked, with the result → result posted, on record here with its outcome and the next step due → issue moved → next step due → next step on the board; a failure leaves it at the last one, and finishing again goes on | `board::save_task`, `team::finish` |
| Task worktree | none → made → committed or left → removed | `worktree`, `commit` |
| Mail | new → read, by moving the file once the answer carrying it is written out | `board::mark_read`, `mcp` |
| Presence | beating, or silent past the limit | `board`, `mcp` |
| Pause | file present or absent; damaged counts as paused | `board` |
| Request | pending → approved or denied → settled into config | `team`, `intent` |
| Handoff | open → working ⇄ idle → done or closed; stopped when the process is gone. Codex: open → done or stopped, recorded by the `seat run` waiting on it | `handoff` |
| Guard | off, warn or strict, for every seat or one; `seat guard` sets it and then looks whether the hooks are in | `config`, `guard`, `cli::presets` |
| Hooks | missing, current (each under its event, exactly as seatwise writes it), stale, or unknown while the settings file can't be read. Ours are known by the program's file name; one of the same form by another program is left and named | `claude`, `settings` |
| Team and connector wiring | current, missing, stale, extra, taken (the seat's own under that name, `seatwise` included) headerless (seatwise can't give Codex the headers), held (out of date, but an update would lose or show what a person added) or yours (a plain address without a grant that a person added to: left, and off the record). Ours is what reads as recorded, or as only seatwise writes it; an update changes only our fields. Compared once more right before each change. A Codex start refuses while tools that work for another seat or setup are on in it, whoever put them there, or when its file can't be read | `wiring` |
| Sandbox level | current, differs, leftover or unknown; taken back, the values it replaced return unless changed since (Codex too: what was written is on record). A record by a seat's name alone (0.21.1 and before) isn't used: what it wrote stays, and `seat sandbox <seat> off` says so | `sandbox`, `settings::own`, `kept` |
| Pulled `.env.local` | none → being written (the name of the unfinished file on record) → as seatwise wrote it (digest on record, with or without secrets) → changed or foreign, which only `--force` replaces | `vault::pull` |
| Vault grant | placeholder → stored → granted → wired | `vault`, `wiring` |
| Stored secret | none → in the index → its config on record (seats' and scopes' only, each config under an account of its own; one without a config is from 0.21.1 or before and every config's) → stored → deleted, then out of the index. In the index and not stored is an error, never "none", and so is, for a config without one, a value of a config that is gone or not on record, until `seat vault unset` records which of them this config said aren't its own (`without.json`). One from 0.21.1 or before is deleted only with `--every-config` | `vault::store`, `vault::forget` |
| Vault scope | none → made by the first value set for it → dropped, with its values in the config, when its seat is removed or its project unlinked | `vault`, `edit` |
| Config settling | written → each seat brought in line by one list; a start (`seat run`, the desktop app) runs the same list and refuses a strict seat whose hooks can't be put back, or a seat without its sandbox | `intent::line_up` |
| Preset | resolved → applied to a session, or merged into the project, on record (at a config change in a git project, else at a start there) → taken back at the next config change or start there, by the config that applied it, or any once that is gone. While it is there, another config's stays out of the project and goes to its sessions | `preset`, `launch`, `intent::settle`, `settings::own_in` |
| Compact window | unset → enforced in the seat's settings, on record → taken back | `compact`, `settings::own` |
| Settings snapshot | none → taken, for the seat's name and folder → drifted → restored or accepted → gone with `--purge`, or when a seat is added there and a person says `--leftovers drop`; never of a login | `sync`, `kept` |
| Session move | listed → staged → recorded → in the other seat → resumed by `seat session resume`; the record says the folder, each config resumes its own, and no entry is pruned: a missing copy may be on a drive that isn't there (damaged: nothing moves or resumes; one without a folder, from 0.21.1 or before, is kept and not used) | `session`, `start` |
| Callback comments | edited → asked for → given | `comments` |
| Seat | enabled or disabled; linked or not; planned → checked again as the config is written → out of the config → its hooks out, or purged; its secrets deleted, if this config set them → the other seats settled. Mail and handoffs of its name stay until `seat add` asks about them | `edit`, `remove`, `intent::transact_then` |
| Update from 0.21.1 or before | nothing left from it, or something to do (named by `seat doctor`) → told once at a start (`upgrade.json`) → done, when what it left is gone. It goes by the records, not by a version on record | `upgrade` |
| Uninstall | shown → every seat's folder, the project presets and the sentinel's job cleaned (a failure stops here, with the config and the records in place, and running it again goes on) → secrets deleted → the config's copies to the trash → data folder, whose record tells them → config, last; what the trash refuses stops it there. The data folder stays while another config has records in it, or while something lies in it, or directly in a folder of seatwise's there, that isn't known by name and content (`records::strangers`) | `uninstall`, `records`, `remove::detach` |
| First setup | init → quickstart record → teardown | `init`, `quickstart` |
| Skill file | missing, as seatwise last wrote it (on record), or edited or of unknown origin, a link to nothing included; only the first two are written without being asked, `seat skills install --replace-edited` writes over the third | `skills` |
| Sentinel's job | none → files written → known to the system → stopped → seen to be gone → its files deleted. Not seen to be gone: its files stay, and it exits with 1. It is seatwise's when its definition is a plain file, runs `seat` and reads as seatwise writes it; any other, a link included, is never replaced, stopped or removed, and is named. It is this config's when it also names exactly this config and data folder; any other is left by `seat uninstall` and named | `sentinel::job`, `sentinel::carry_out` |
| Skills plugin | not there → files written → listed in the settings → registered with Claude Code for the user, not only for a project (if not: `seat skills install` fails, and the next session registers it) → out of both, seen to be gone. Turned off by the person: stays off until `seat skills install`. The marketplace's name taken by another, which is any that doesn't lead to a folder with seatwise's manifest, or to one seatwise wrote that is gone: nothing is written or removed, and it is named | `skills` |
| Copy of the config | none → on record with its digest (`config-copies.json`) → made by `seat init --force` → to the trash at the uninstall while it is unchanged. Without a record (0.23.1 and before) it stays and is named | `uninstall::note_copy` |
| Desktop instance | stopped, on a seat, without one (maybe on a seat's data), adopted | `desktop` |
| Desktop login | no app data → not known → same or different, kept by the prompt hook of the app's sessions and compared with the command line's account of now; not known again once the data folder changes or is made anew, or when two seats have one; the sessions told of a difference are on record; removed with its seat | `desktop::login` |
| Desktop update | staged → noted → all quit → one runs alone → updated → others restarted, note removed. Killed on the way: the note (app data folder and config) stays until `--update --yes` with that config has started what is closed; another config leaves it, also on the same app data. What nobody can start (its config gone, no such seat, a name from 0.21.1) is named, then dropped. What the updater wrote and can't be read is unknown, and nothing is quit | `desktop::update` |
| Shared copies | absent, current or out of date | `share` |
| Shim | absent, current, for a `seat` elsewhere, or not known to be seatwise's: a file that reads otherwise or runs something else, a link. That one is never written over or removed, and is named | `shim` |
| Start check and sentinel | result cached or stamped → fresh → due | `check`, `sentinel` |
| TUI | stacked input modes; a draft that differs from the file | `tui` |

### Known holes

Open as of 2027-01-02. Remove a line only with the fix and its test.

- A claim stays with a session that is open but forgot it. It is reminded on every call (inbox and footer), but that it
  then acts on it has not been seen in a live session; nothing else can tell a forgetful session from a busy one. A claim with no record of its processes stays while any tool
  server of its seat runs, even a different session's.
- `seat unlink` changes the config only: a secret of a project's scope that goes with it stays in the keychain (or the
  vault's file), and a scope of the same name would find it again.
- Only `seat add` asks about what an earlier seat of a name left. A seat put into the config by hand, by `seat init` or
  by `seat team quickstart` gets it unasked.
- That the desktop app tells its sessions its email and organization in every version isn't known. If one doesn't, a
  seat with that pinned is refused there (`strict`).
- Configs that share a data folder share mail, handoffs and the pause of a seat's name, and the secrets set by 0.21.1
  and earlier, which have no config on record.
- A config file that is on a drive that isn't there counts as gone: its project presets can be taken back by another
  config on the same data folder.
- Turning from the keychain to the vault's file and back can bring up an older value of a secret: both stores keep
  theirs.
- Copies of login files that 0.21.1 and earlier made (`track`) stay in the data folder until a person deletes them or
  runs `seat clean --apply`; `seat doctor --upgrade` names them.
- Snapshots, histories, sandbox and wiring records kept by a seat's name alone (0.21.1 and before) stay in the data
  folder, unused; `seat clean --apply` takes the snapshots and histories. After the update a sandbox level that was set then can be turned off, but
  the values from before it don't come back; a connector with a plain address and no headers that is no longer granted
  stays in the seat.
- An issue copied in Kuayle carries the line that names the task. If the answer to making the original was lost and the
  original is deleted before the board is next read, the copy is taken for it.
- That Codex passes a server only the variables in its definition is from its source, not seen. Claude Code's servers and
  the hooks get the session's environment: a session started without `seat` on a config elsewhere uses the usual one.
- Seats that differ in capitals only (`W`, `w`) share files kept by name on macOS and Windows. `seat add` refuses a new
  one; `seat doctor` names those there are.
- The vault's use of the macOS keychain has no automated test with a real keychain. A person ran set, reveal, replace,
  refuse and unset against one on 2026-12-31 (macOS 27.2.1), and they worked; a locked keychain wasn't tried.
- A secret pasted with several lines at `seat vault set`'s question ends at the first one; the terminal gets the rest.
- An issue whose answer was lost is found again by the task it names, a comment by its text. That Kuayle gives both back
  so that they can be recognized is from its documentation, not seen.
- Kuayle as the task store is tested against a fake server built from its OpenAPI document (v0.2.40), not a live
  instance; two seats claiming one issue at the same moment are kept apart by the local lock only, so seats on two
  computers can both claim it.
- `seat run --dry-run` shares the choice of the seat and the session's settings with the start, and looks at the rest. A
  step that fails only while it writes (shared files, the settings snapshot, wiring) isn't foreseen.
- A command an agent writes as one long text (a here-document with apostrophes and slashes in it) can be refused by the
  guard for a path that isn't one. Seen on 2027-01-01.
- A session's claim takes the parent of its team tool server for the agent. Not yet seen in a live Claude Code or
  Codex session, the desktop app included.
- `folders::git_link` checks that a `.git` is a plain file before reading it, but a `.git` swapped for a named pipe
  between that check and the read still holds the hook until Claude Code's hook timeout. Closing it needs a
  non-blocking open, which std doesn't offer without a platform flag.
- `seat tui` refuses the desktop update when its process descends from a desktop app instance (a panel inside the
  app, which the update quits). Not yet seen from a live panel of the app.
- `seat update --yes` is tested with stand-ins for Homebrew, npm and the native installer, not with real ones. Killed
  halfway, it leaves whatever the installer leaves, and npm's temporary cache.
- `seat list`, `seat doctor` and `seat team quickstart` take a stored login for a working one, and an unreadable one for
  none; only `seat check --login` asks Claude Code whether it has ended. That a real ended login is reported as
  `claude auth status` documents it has not been seen.
- The record of the skills seatwise wrote starts with 0.22.0. An outdated skill from before (not the plugin's manifest)
  counts as edited until `seat skills install --replace-edited` is run once.
- The `claude` shim runs `seat run auto`, so in a folder of a Codex seat it starts Codex, which an IDE that asked for
  Claude Code doesn't expect.
- `seat remove` killed right after the config is written leaves the seat's hooks (or with `--purge` its folder), and the
  seat can't be named any more: `seat add <name> --config-dir <folder>` takes it back, to remove it again.
- `seat uninstall` knows another config on the same data folder by the secrets and project presets it has on record
  there, or when it is the usual one. One without either isn't noticed, and its tasks and mail go to the trash too.
- `seat uninstall` has run against the real Claude Code in a temporary folder (2027-01-01), and on a temporary setup with
  the guard's hooks, the shim and a real background job (2027-01-02, macOS), not on a setup in use, nor with a real
  keychain.
- `seat uninstall` knows a person's file in the data folder and directly in seatwise's folders there, no deeper: one in
  `data/snapshots/<seat>/` or `data/team/tasks/` goes to the trash with them.
- Copies that 0.21.1 and before made of a seat's files are known as seatwise's while the seat is in the config or has a
  history. Others keep the data folder at `seat uninstall`; `seat clean --apply` before it takes them.
- A seat whose folder was moved by hand, with skills from 0.21.1 or before, names its old marketplace folder, and nothing
  there says any more whose it was: `seat skills install` refuses until that entry is out of the seat's settings.
- The guard's hooks and the shim of a seatwise that runs under another name than `seat`, `seatwise` or the one in use are
  taken for another program's: `seat doctor` names them, and a person deletes them.
- On Windows the sentinel's background job can't be given a config: it runs for the usual one, whichever set it up.
  `seat uninstall` takes it with the usual config, and with any other leaves it and names it.
- A background job that a person edited, or for a `seat` that ran under another name, counts as somebody else's: it is
  named, and a person deletes it.
- What `systemctl --user show` and `schtasks` say about the sentinel's job is from their documentation, not seen with a
  real job. How Windows gives the job's program in `schtasks /Query /XML` isn't documented for a path in quotes: if it
  is otherwise than expected, seatwise's own job is left and named. `launchctl print` was seen to tell a missing job and a missing
  login from one that is there (macOS 27.2).
- `seat team quickstart` looks for a Codex login in `auth.json` only; Codex can also keep it in the system's credential
  store, and such a seat is called not signed in.
- That the desktop app's account differs from the command line's is read from what the app sets for its sessions
  (`CLAUDE_CODE_ACCOUNT_UUID` and others). The names were seen in a live desktop session, the comparison only in tests.
- The desktop app gets the seat's guard hooks and shared files before it opens, as `seat run` does. A person saw the app
  open on a signed-out test seat with the hooks in place, and quit, on 2026-12-31; the hooks at work in a live desktop
  session haven't been seen.

- A hard link to a login file is known by its file on macOS and Linux only; on Windows, and when the login file it was
  linked to has been replaced since, it is snapshotted if it is in `track`.
- When the sentinel last checked is kept by a seat's name and the project, so configs on one data folder with a seat of
  one name share it: a check for one puts off the other's.
- A relative `SEATWISE_*` path that can't be resolved (the current folder is gone) stays relative without a word.
- `seat vault pull --all` killed between recording the unfinished file's name and making it leaves the name on record. A
  file somebody else then puts there under that very name (it is made for one pull) is deleted by the next one.
- An issue is recognized by its text, for tasks from before issues named them, with punctuation left out of the
  comparison.
- When Claude Code refuses an updated MCP server definition, the old one is put back; if that fails too, that is said and
  the seat is left without it until the next start or `seat team sync`.
- A server is compared once more right before it is changed, but between that and the write (or the agent's own command)
  a change by somebody else is still lost.
- The tools of another seat in a Codex seat are recognized by their command (`seat`) and arguments: one started
  through a wrapper script isn't.
- Any session can still open a seat's desktop app (`seat desktop <seat>`); only quitting and restarting are a person's.
- `sessions/moved.json` only grows, by a line per move.

### Next, not started

- A per-seat Remote Control default: one more key a feature owns in the seat's settings (`settings`).
- Folder trust for background sessions (Claude Code 2.1.341 asks; `projects["<path>"].hasTrustDialogAccepted` in
  the seat's `.claude.json` skips it): a narrow write through `state`. Claude Code rewrites that file itself, so the
  writer must re-read and merge right before its write and survive losing the race.

## 7. How to work here

- Write the failing test first, at the level a user sees it (`tests/cli.rs`). See it fail for the reason you expect.
- Before saying it works: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
  `cargo test --locked`.
- A guard behaviour counts as proven only after it has been seen in a live session. A person runs that check. Until
  then the docs say it has not been seen.
- Never work around the guard or override seatwise's variables from an agent session, and never run state-changing
  `seat` commands against a real setup. Tests use temporary folders and fakes.
- Never read a user's config, credentials or transcripts to debug, and never print account identifiers. The
  conversation leaves their computer.
- This repository is public. No identifiers, private notes or live configuration in files or history.
- What [docs/stability.md](docs/stability.md) lists is promised from 1.0 on, and `STABLE` and the `stable_` tests in
  `tests/cli.rs` hold it. Put something there only if you would keep it for years; take nothing out after 1.0.
- No attribution or co-author lines in commits or pull requests. Dates are UTC. Merge with `scripts/merge-pr.sh`.
- Commit, push and release only when asked.
- Report what you did not check as plainly as what you did.

## 8. When you learn something

If someone had to tell you where to look, the instructions failed. Fix the bug, then add the question that would have
found it to section 4, or the machine or hole to section 6. Keep this page short enough to be read.
