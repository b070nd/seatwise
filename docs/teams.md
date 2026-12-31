# Teams

[← docs](README.md) · [README](../README.md)

> **Experimental.** Teams are new and the least tried part of seatwise. The commands, config keys and behavior on this
> page may change in any 0.x release. Reports of what works and what doesn't are very welcome.

A team lets seats work together while each stays its own account in its own folders. Seats fill **roles**; **rules**
say who may message, hand tasks to or manage whom. Nothing is allowed without a rule. With no roles in the config there
is no team, and nothing on this page changes anything.

## Two seats in five minutes

```sh
seat team quickstart work personal    # shows the plan, asks, then: shared folder, lead and team roles, one task
seat team quickstart --demo           # no logins: the same board with two throwaway seats, in a temporary folder
seat team tasks --all                 # the task and its result
cd ~/team-demo && seat run work       # then say: check your seatwise inbox
seat team quickstart --teardown       # takes back what quickstart added
```

`quickstart <lead> <team>` is for a first team: it refuses a config that already has roles. It shares `~/team-demo`
(`--folder` picks another one) with every seat, writes the two roles of the `chart` shape, wires the team tools, sends a
message, assigns a task and, when the second seat is signed in, runs it unattended with `--permission-mode acceptEdits`.
That run uses some of the seat's limits. `--yes` skips the question. Sessions that were already running see the team
tools after a restart, or `/mcp` and reconnect. `--teardown` removes the roles, rules and folder entry it added. What you
changed since stays, and so do a folder with files in it and the board's history.

## In short

```sh
seat team init                      # set one up: a few questions, a shape, or your own words
seat team chart                     # the org chart, and how work really flows
seat team assign dev "Fix the bug" --then review
seat team off review                # switch a role off; `seat team on review` brings it back
```

## Setting one up

`seat team init` asks three questions (the shape, the role names, the seats in each) and fills a template. The
templates are org structures that are well described, mapped onto roles and edges; the first role of a led shape gets
a seat of its own.

| Shape | Roles it starts with | Edges |
|---|---|---|
| **functional** | head, backend, frontend, qa | head → everyone: message, task, manage. Each discipline messages everyone and hands work around inside itself; across disciplines it goes through the head. All follow `#release`. |
| **divisional** | head, product-a, product-b | As functional, but each division owns its product end to end (Amazon's single-threaded owners). Divisions only message each other. |
| **hub** (was chart) | lead, team | lead → everyone: message, task, manage; the team reports back. The usual start for agents, and the wizard's default. |
| **pipeline** (was chain) | plan, build, review | Each step hands on to the next and back: message, task. |
| **topologies** | lead, stream, platform, enabling | Team Topologies. X-as-a-Service: stream → platform message and task, never back; the platform announces on `#platform-changes`, which stream follows. Facilitating: enabling ↔ stream message only. Team Topologies has no command line between teams, so only the lead manages. |
| **matrix** | lead, squad-a, squad-b | Squads take tasks from the product lead; chapters and guilds are the topics `#chapter` and `#guild`, conversations rather than a second boss. |
| **flat** (was cross) | frontend, backend, qa | Everyone messages and hands work to everyone; no one manages. Suits 2 to 4 seats. |

Holacracy and sociocracy circles are left out: what they add is a way of meeting and deciding, which edges can't
express.

**Building blocks.** A template is a start, not a cage. In the TUI's Team tab, drag a role onto another to add the
next edge from it: message, then task, then manage; once all three are allowed, the drop removes the edge. Drag a seat
onto a role to put it in or take it out.

`seat team init --shape topologies` takes the defaults without asking. `seat team init "a lead, two devs and a reviewer"`
has a seat's agent draft it from your words instead (`--seat` picks which; it runs once, without tools that change
anything). The agent may only propose seats, instructions, topics and rules: a draft that sets a sandbox, sources or
switches is refused. Either way you see the roles and rules as they would read in the config, and nothing is written
until you say yes (`--yes` for scripts). The TUI's Team tab offers the same shapes (`i`) when there is no team yet.

## On and off

`seat team off` turns the whole team off and `seat team on` back on. `seat team off <role>` turns one role off, and
`seat team off <seat>` pauses one seat (`on` resumes it). In the TUI's Team tab it is space on the selected row.

- An off role reaches nobody: no messages, tasks, rules or grants through it. Its seats lose what it gave them, and a
  seat with no role left loses the team tools. New tasks for it are refused.
- Its sandbox still holds. Turning a role off never loosens a seat.
- The roles and rules stay as written (`enabled = false` on the role, or `[team] enabled = false`), so on puts back
  exactly what was there.

## The org chart

`seat team chart` (and the TUI's Team tab) shows the team as it works: each role, on or off, with its seats, and how
work moves between them. Every task is a step of a Markov chain. It arrives at a role from you or from the step before
it, and leaves to the next step, or ends done, failed or cancelled. Counting those moves on the board gives:

- the chance of each handoff, and the likeliest way through (`start → plan 80% → build 100% → review 80% → done 75%`);
- for each role, the chance work that reaches it ends done or failed, how often a task visits it, and how long its
  tasks take;
- how many steps a task takes, and how much of the work ends done.

The roles are listed in the order work reaches them. Below them come suggestions:

- a role that fails a lot of its work;
- work that is often cancelled;
- tasks waiting with no seat to take them, or too few seats;
- work that goes back and forth between two roles;
- a role no work reached.

A suggestion that is one change can be applied: `seat team chart --apply <n>`, or `a` in the TUI. The odds wait for
enough finished tasks, and nothing is changed without you. `--json` prints it all (schema in
[docs/json.md](json.md)).

## The team tools

Every seat in a role gets the team tools: a small MCP server built into `seat` (`seat mcp`, MCP 2026-07-28 and the
earlier `initialize` handshake). They are wired into the seat with the agent's own `mcp add` command, so terminal,
desktop and Codex sessions all have them. `seat run`, `seat desktop` and `seat team sync` keep the wiring current, and
`seat doctor --fix` repairs it.

```toml
[role.lead]
seats = ["work"]
instructions = """
You plan and split the work. Hand each piece to dev, and reviews to review.
Releases go out from ${REGION}.
"""
write = ["specs"]

[role.dev]
seats = ["frontier", "personal"]
topics = ["builds"]
read = ["specs"]

[role.review]
seats = ["gpt"]

[source.specs]
path = "~/team/specs"
note = "product specs"

[[rule]]                # the lead may do anything with everyone
from = "lead"
to = "*"
allow = ["message", "task", "manage"]

[[rule]]                # developers report to the lead and hand finished work to review
from = "dev"
to = "lead"
allow = ["message"]

[[rule]]
from = "dev"
to = "review"
allow = ["message", "task"]
```

The tools a session gets:

| Tool | What it does |
|---|---|
| `team` | Who is in the team, their roles, who is live, paused or offline, their status, and what you may do. Sets your own status. |
| `inbox` | Your unread messages, the tasks waiting for you, the ones you claimed and haven't finished (or lost, and may claim again), your requests not yet decided. |
| `send` | A message to a seat, a role, a `#topic` or `*`. |
| `task` | The task board: `new` (with `then`: the next steps of a chain), `next`, `claim`, `done`, `fail`, `cancel`, `reopen`, `show`, `list`. |
| `source` | List, read and write the shared sources your roles name. Paths stay inside the source. |
| `request` | Ask for a role, a vault entry, a rule (`task:review`) or a looser sandbox (`write`). You approve or deny it. |
| `manage` | Pause or resume a seat (with a rule that allows `manage`). |

What this gives you:

- **Org charts and cross-functional teams.** Roles group seats however you work. One seat can fill several roles.
- **A chain of experts.** `task new` with `then = ["review", "lead"]` sends the task to dev. When it's done, it goes to
  review with dev's result attached, then to the lead. The rules are checked for every step up front.
- **Loosely coupled experts.** A message to `#builds` reaches whoever follows the topic. The sender doesn't need to know
  who that is.
- **Asynchronous work.** Mail and tasks wait on the board in seatwise's data folder until a seat looks. Every tool
  result ends with what is waiting ("2 unread, 1 task for you"). The role instructions tell a session to check its
  inbox when it starts and after each piece of work.
- **A shared heartbeat.** Each running session beats every 30 seconds, so `team`, `seat team` and the TUI show who is
  live, offline or paused, and what each one says it is doing.
- **Shared and designated sources.** Folders roles may read (`read`) or read and write (`write`), through the `source`
  tool, whatever the seats' folder guards say.
- **Seats on and off mid-run.** `seat team pause <seat>` (or `seat team off <seat>`, space in the TUI's Team tab, or a manager's `manage` tool) stops
  role, topic and `*` messages and tasks from reaching the seat, and it can't claim tasks. Its session is told to finish
  its step and stop. `seat team resume` brings it back. Config changes, such as roles, rules or grants, reach running
  sessions on their next tool call.
- **Sandboxed roles.** `sandbox = "read"` on a role keeps every seat in it from writing, whatever the seat allows (see
  [Sandboxes](commands.md#sandboxes)). A worker's prompt names its sandbox and tells it to ask rather than work around it.
- **Unattended workers.** `seat team work <seat>` claims the seat's waiting tasks one at a time. It runs the seat's
  CLI on each one, without anyone typing, in the task's folder. A session that ends without finishing its task fails
  it, so whoever handed it over hears back (for a killed worker or a restart, see the next point). Nobody is there to
  approve anything, so say what the sessions may do: `--permission-mode acceptEdits` for Claude Code, or `permissions.defaultMode` in the seat's preset; for Codex,
  `-- --sandbox workspace-write`. Without `acceptEdits`, `auto` or `bypassPermissions` (or such a default), `work`
  warns that edits will be refused. seatwise adds no permission on its own. Other agent flags go after `--`. With
  [`[headroom] hint = true`](presets.md#a-seat-with-headroom), a seat near its limit that claims a task is told who
  else it is addressed to and has room. The claim stands.
- **A claim ends with its processes.** A claim records what it rests on: for `seat team work`, the worker and the
  session it started; for a session's own claim, its team tool server and the agent that started that server. While
  any of them runs, the task stays claimed, however long it is quiet. Once all are gone, the task is recorded as failed
  and whoever handed it over hears back: the next `seat team work`, `seat team tasks` or look at the board by a seat
  records it, and `seat doctor` names it before then. The same seat may claim it again, as a resumed session does,
  until someone reopens, reassigns or cancels it. A process list that can't be read proves nothing. A claim with no
  record (made by 0.18.0 or earlier, or while the processes couldn't be listed) rests on the seat's tool servers
  instead: while one runs (its process, not how long ago it last beat), the task stays claimed, and that seat's next
  claim of it records its processes. Once none runs, it is recorded as failed like the others. If the beats or the
  process list can't be read, it stays claimed and `seat doctor` says so; `seat team reopen <id>` puts it back. A
  session that is open but has forgotten its task keeps it: its `inbox` lists what it has claimed and not finished,
  and every tool call ends with a count, so it can finish, fail or reopen the task, or claim again one that was
  recorded failed. That the agent itself starts the tool server hasn't been checked in a live session.
- **A worktree per task.** `seat team work <seat> --worktree` runs each task in a git worktree of its own,
  `<repository>/.worktrees/<task>` on the branch `seat/<task>`, made from the commit the task's repository is on. The
  session starts in the same subfolder as the task's folder and is asked to commit there (unless seatwise is to, below). `acceptEdits` alone doesn't
  let it run `git commit`: use `--commit`, or allow it in the seat's preset (`permissions.allow`); otherwise the work
  stays uncommitted in the worktree. When it ends, the branch is named
  in the worker's output, in the task's result and to the seat that handed the task over. A task whose folder is
  no git repository, or one whose git config has `includeIf` entries, fails instead of running in the folder itself. So does one
  whose git directory lies in a folder a strict seat may not start in.
  Content filters don't run for the checkout, so Git LFS files stay pointers until the session fetches them. A branch
  that is already there is picked up, and the worker says so.
  - **seatwise commits (opt-in).** With `--worktree --commit`, a session is told not to commit. Once its task is done
    and it ended without error, seatwise commits what it left on the task's branch, so the session needs no leave to
    run git. Works for Claude Code and Codex seats. The commit has your git identity (read before the session starts),
    is unsigned, and **no hook has run on it**: nothing the repository would check or rewrite at commit time happened,
    so run those checks before you merge. The task's result lists the committed files, new and deleted ones marked.
    Ignored files stay out; everything else that changed goes in, so read the list. Nothing is pushed or merged.
  - **When in doubt, nothing is committed.** The work stays in the worktree and the result says `not committed:` and
    why: the task failed or the session ended with an error; the folder is no longer the task's worktree, or another
    branch is checked out; the branch's history was rewritten or the branch points at another one; a log or object
    folder in the git directory is a link; a file is marked assume-unchanged or skip-worktree (other than what a sparse
    checkout leaves out); a merge, rebase,
    cherry-pick, revert or bisect is under way, or git's index is locked; a changed file has a content `filter`
    attribute (Git LFS: with filters off the wrong content would be committed); a nested repository or checked out
    submodule is there, or files were written into a submodule that isn't; git has no `user.name` and `user.email`; or a git step failed.
    seatwise looks once the session has ended. A process it left running in the background could still change the
    repository while the commit is made.
  - **Merging stays manual.** seatwise never merges or removes a worktree: `git merge seat/<task>`, then
    `git worktree remove .worktrees/<task>`. A later step of a chain starts from the repository's own commit, so merge
    first if it needs the earlier step's work.
  - The worktree belongs to whoever owns its repository. A strict seat gets none of a repository that holds another
    seat's folder (the checkout would copy it); a warned seat is told. Presets by folder go by the worktree's path.
  - `/.worktrees/` is added to the repository's `.git/info/exclude`, so no tracked file changes.
- **Early warning about folders.** `seat team assign` with `--project` warns when a seat that would get the task (or a
  later step) has strict enforcement and may not start in that folder. The task is still put on the board.

## Tasks in Kuayle

The tasks can live in [Kuayle](https://kuayle.com), a self-hosted issue tracker, instead of seatwise's own board.
Kuayle then holds the truth: a task is an issue of one Kuayle team, and people see, add and change them in Kuayle's
app while the seats work through their `task` tool as before.

```toml
[tasks]
store = "kuayle"
url = "https://kuayle.example.com"
workspace = "acme"            # the workspace's slug, as in the app's URLs
team = "SW"                   # the team's key: its issues are SW-1, SW-2, ...
token = "KUAYLE_TOKEN"        # a vault secret: seat vault add KUAYLE_TOKEN, then seat vault set KUAYLE_TOKEN

[vault.KUAYLE_TOKEN]
```

- **The token** is a Kuayle personal access token (Settings, API Tokens) with `teams:read`, `issues:read`,
  `issue:create`, `issue:update`, `comments:read`, `labels:read` and `label:manage`. It is a vault secret, sent only to `url`,
  which has to be `https://` unless the server is on this computer (`localhost`).
- **What maps to what.** Open is an unstarted issue, claimed a started one, done completed, cancelled cancelled, and
  failed cancelled with the label `failed`. The address is the label `to:<seat, role or #topic>`, the seat that has
  it `seat:<name>`, and a result is a comment. Your own labels on an issue stay.
- **An issue made in Kuayle** is a task under its identifier (`SW-9`), for `*` unless it has a `to:` label. A status
  or title changed there is the task's; an issue deleted there is gone from the board. Its worktree is on the branch
  `seat/t-SW-9`.
- **Another board** (`url`, `workspace` or `team` changed) starts with its own issues: what this computer kept of the
  board before isn't mixed in. An issue whose name is taken by one of those is listed with a short suffix, and still
  answers to its name.
- **A result Kuayle doesn't take** leaves the task claimed: finish it again. The comment isn't posted twice, and a
  chain's next step that didn't get there is put in then. When Kuayle was given the result and its answer never came,
  the result is on record here, and finishing without one uses it.
- **The line `(seatwise task t-...)`** at the end of an issue is how seatwise knows an issue it made when Kuayle's
  answer was lost. It isn't shown in the task.
- **What stays on this computer:** which processes a claim rests on (so a claim whose session is gone still turns
  failed), a chain's next steps and the folder to work in.
- **Kuayle out of reach is said**, never shown as an empty board: `seat team tasks` and the `task` tool fail with
  the reason, the tool footer and the TUI's Tasks tab name it.
- Tasks from before `[tasks]` was set stay on the board as they are; they are not put into Kuayle.

## Requests

When a session finds something missing, such as a role, a connector or a rule, it calls `request` and carries on with
what it can do. Requests appear in `seat tui` (Requests tab, `a` approves, `d` denies with an optional reason) and in
`seat team requests`, `seat team approve <id>` and `seat team deny <id>`.

- **Approving** changes the config (comments kept) and wires the seat again. The seat hears back in its inbox, and the
  change applies on its next tool call.
- **Only a person decides.** A session can't approve its own request, and neither can any other session.
- **A sandbox request** sets the seat's own level. A role's level can't be asked past: change the role instead.

## The vault

Placeholders, secrets and connectors, set up once and granted to seats or roles (`grant`). Each granted seat can have
its own value; without one it gets the shared value.

| Kind | Value lives in | Used as |
|---|---|---|
| `placeholder` | the config (`value`, and `values = { seat = ... }` per seat) | `${NAME}` in role instructions and connector settings |
| `secret` | the macOS keychain (elsewhere a file only you can read in seatwise's data folder) | `${NAME}` in connector settings |
| `connector` | the config: an MCP server's `command`, `args` and `env`, or its `url` and `headers` | wired into each granted seat as its own MCP server |

```toml
[vault.REGION]
kind = "placeholder"
value = "eu-west-1"
values = { frontier = "us-east-1" }
grant = ["*"]

[vault.GITHUB_TOKEN]          # the value: seat vault set GITHUB_TOKEN [--seat <seat>], or the TUI
grant = ["dev"]

[vault.github]
kind = "connector"
command = "github-mcp-server"
args = ["stdio"]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "${GITHUB_TOKEN}" }
grant = ["dev"]
```

- **Secrets stay out of everything an agent reads.** They are never in the config, a seat's files or a session's
  context.
  - A connector is wired as `seat vault run <connector> --seat <seat>`, which fills in the seat's values and starts the
    server with them.
  - A URL connector's headers come from `seat vault headers` in the same way (Claude Code's `headersHelper`).
  - `seat vault set` reads a secret without echo and refuses one given on the command line. One with several lines, such
    as a key, has to be piped in (`seat vault set NAME < file`). The macOS keychain takes about 2000 characters, 950
    with line breaks or accents; a longer one is refused.
- **`export = true`** (not for a name that decides the account, config or folder, such as `CLAUDE_CONFIG_DIR`,
  `ANTHROPIC_API_KEY` or `HOME`: the seat then doesn't start) also puts a placeholder or secret into the environment of the seat's `seat run` sessions, for
  tools such as `gh`. The agent can read it there.
- **Manage it** in `seat tui` (Vault tab: `n` new, `s` the shared value, `o` a seat's own, `p` a scope's, `v` reveal,
  `x` remove, `g` grant, `e` export, or drag an entry onto a seat or role to grant or revoke it) or with
  `seat vault list|add|set|unset|reveal|import|pull|grant|revoke`. The Vault tab lists entries as a table of names and
  values, a secret masked. `seat doctor` names granted entries a seat has no value for (values for some scopes only
  are not a gap).

### Scopes: a seat, a project and an environment

Like a variable's environments on Vercel, a value can apply to a **scope**: any of a seat, a project (a configured
folder) and an environment. You read and type a scope as `seat:project:environment`, with `*` for any part:
`work:billing:production`, `*:*:preview`, `frontier:*:*`. The config keeps it under a short reference that never
changes (`#k7m2`); the reference is made the first time you set a value for that scope, and checked to be unique.

```toml
environments = ["development", "preview", "production"]   # the default when unset

[[folder]]
path = "~/code/acme/billing"
owner = "work"
env = "production"              # what its sessions get values for (unset: development)

[[scope]]
ref = "#k7m2"
seat = "work"
project = "~/code/acme/billing"
env = "production"

[vault.REGION]
kind = "placeholder"
value = "eu-west-1"
values = { "#k7m2" = "eu-central-1" }
```

- **The most specific value wins.** In a project, a scope naming the project beats one naming the environment, which
  beats one naming the seat; then the seat's own value, then the shared one. Outside every project the environment is
  `development`. A connector gets the values of the folder its session runs in. A seat's desktop scratch workspace
  (see [limits](limits.md)) is outside every project, whatever folder entry is around it, unless an entry inside the
  workspace or at the seat's `scratch-workspaces` folder decides.
- **Set one** with `seat vault set NAME --scope work:billing:production` (a secret is read without echo), in
  `seat tui` (Vault tab, `p`), or bring in a whole `.env` with `seat vault import FILE [--scope ...] [--kind
  placeholder] [--grant ...]`: secrets unless you say placeholders; empty values are skipped and named.
- **A project's environment** is its folder's `env`, changed in `seat tui` (Projects tab) or the config.
- **`seat vault reveal NAME [--seat S | --scope ...]`** prints one value, a secret's too, and `v` in the TUI shows an
  entry's values for 15 seconds. Both are for the person at the keyboard and refused from an agent session; the
  keychain may ask first.
- **`seat vault pull [DIR]`** writes the project's `.env.local` with the values its sessions get: placeholders only.
  Outside every project, a seat's scratch workspace included, it refuses and writes nothing. It refreshes its own
  file only: one it didn't write, or that was changed since, stays unless you say `--force` (not from an agent
  session), and so do pulled secrets when `--all` is missing. A link is never written through.
  `--all` adds the secrets in plain text, so it is refused unless git ignores the file, and from an agent session. They
  are written to a file of a new name first, where git can't pick it up. If the pull is killed, the next one removes it.
- **A value on record that its store no longer has** stops what needs it, and says so: the shared value isn't used in its
  place. Set it again, or unset it to do without.
- **Several configs on one data folder** (`SEATWISE_CONFIG`) share mail, handoffs and
  the shared secrets. A seat's or scope's own secret belongs to the config it was set with: another one doesn't read,
  replace or delete it, and can have its own. After you move a config file, set such secrets again. Those set by 0.21.1
  and before have no config on record, so every config has them until it sets its own; `seat vault unset` says when one
  is used again. When the config that set a seat's own secret is gone, it could be this one, moved, so the secret isn't
  passed over: set it again, or say with `seat vault unset <name> --seat <seat>` that this config has none of its own.
  That deletes nothing. A secret from 0.21.1 and before goes only with `--every-config`. A project takes the `apply = "project"` preset of one config; another one's goes to the sessions
  `seat run` starts.

## Limits of teams

- **Nothing is pushed into a turn.** A session sees new mail and tasks on its next seatwise tool call, or when it checks
  its inbox. MCP 2026-07-28 has no general message push.
- **Pausing doesn't interrupt a turn.** It stops new work from reaching the seat and tells the session. To stop it now,
  quit the session.
- **The rules govern the team tools only.** They don't replace the folder guard, which still decides which folders
  each seat's own tools may touch.
- **A secret given to a connector is in that connector's process.** One with `export` is in the session's environment.
  Grant secrets only to seats that need them.
- **Codex URL connectors can't take secret headers.** seatwise doesn't set up the header helper newer Codex versions
  have, so such a connector isn't wired there and `seat doctor` names it. Use a command connector.
- **A Codex seat doesn't start with another seat's tools.** One whose `config.toml` holds an MCP server that runs `seat`
  for another seat, or with another config or data folder, is refused until you take the server out or turn it off
  (`enabled = false`). seatwise recognizes them by their command and arguments.
- **An MCP server of your own under a name seatwise wants stays**, `seatwise` included, and the seat then goes without
  that connector or the team tools; `seat doctor` names it. What you add to a server seatwise wired stays when it is
  updated. Where that isn't possible, the server stays as it is and is named: Claude Code takes a definition only as an
  argument, which would show your variables to other processes, and an address can't have a command's variables.
