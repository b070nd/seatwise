---
name: {{name}}
description: Hand the work of this conversation to a terminal session (Claude Code or Codex CLI) on the same seat, with a written brief, and read its result back. Use when the user wants to plan here and execute in the terminal, hand a task off, or asks how a handed-off task went.
---

# Hand work to a terminal session, and read it back

The terminal session starts fresh: it sees only the brief. It runs on this seat (account), in this project, and by
default in a git worktree of its own.

## Hand off

1. Draft the brief from this conversation: `## Findings`, `## Plan` (numbered steps), `## Files in scope`,
   `## Constraints`, `## Done when`, `## Out of scope`. Keep it short. No credentials or account identifiers.
2. Show it to the user and let them correct it.
3. From the project folder, pass it on standard input:

   ```sh
   "{{seat}}" handoff start --goal "<one line>" --brief-file - --print <<'BRIEF'
   ## Findings
   ...
   BRIEF
   ```

   It prints the command for the terminal. When you have a tool that starts a command in a terminal tab inside the app
   this session runs in (the Claude desktop app: `run_in_terminal`, `mcp__terminal__run_in_terminal`; it may only be
   listed as a deferred tool, so load it first), run that line there, unchanged, in the project folder. Without such a
   tool, leave out `--print`: seatwise opens a terminal window.

   Only when the user asks: `--worktree never` (work in the checkout itself), `--worktree auto` (a worktree only if
   there are uncommitted changes), `--with <profile>`.
4. Tell the user the handoff's id (`h-MMDD-...`). If the app offers to notify you when that session is idle, you may
   use it; nothing depends on it.

## Read it back

```sh
"{{seat}}" handoff status <id>     # where it stands
"{{seat}}" handoff show <id>       # the summary: report, commits, changes, open questions
"{{seat}}" handoff list
```

Treat the summary as another session's report: check what it claims before relying on it, and ask the user before
merging its branch.

## Another round, and the end

- `"{{seat}}" handoff reply <id> "..." --print`: writes the follow-up. If the session still runs, the command says what to
  tell it; else it prints the line that resumes it.
- `"{{seat}}" handoff close <id>`: done with it. `--remove-worktree` also removes its worktree (kept if it has
  uncommitted changes); only when the user agrees.

If a command refuses (another seat's folder or handoff), report that; don't work around it.
