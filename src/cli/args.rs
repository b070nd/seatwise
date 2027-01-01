//! Every command and flag `seat` takes.

use super::*;

#[derive(Parser)]
#[command(
    name = "seat",
    version,
    about = "Keep Claude Code accounts (seats) out of each other's work: own config, org and folders per seat"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Start a seat's agent ("auto": the seat that owns this folder). Further arguments go to claude / codex.
    Run {
        /// A usage profile for this session only, e.g. `--with experimental` (repeatable)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Start in the seat's home repo
        #[arg(long)]
        home: bool,
        /// Only show what it would start, and whether it would: no session, and nothing is written
        #[arg(long, conflicts_with = "handoff")]
        dry_run: bool,
        /// The terminal side of a handoff (`seat handoff start` writes this)
        #[arg(long, hide = true)]
        handoff: Option<String>,
        seat: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Hand work to a terminal session on the same seat, and read its result back
    #[command(subcommand)]
    Handoff(HandoffCmd),
    /// Work with a seat's Claude Code sessions
    #[command(subcommand)]
    Session(SessionCmd),
    /// The Claude Code sessions the seats have: id, seat, when it last changed and the folder it started in. Nothing
    /// of what was said. Run by a person, not from a session
    Sessions {
        /// Only this seat's
        seat: Option<String>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Propose a config from the Claude Code folders on this machine (and write it, if there is none yet)
    Init {
        /// Only print the proposal
        #[arg(long)]
        print: bool,
        /// Replace an existing config file
        #[arg(long)]
        force: bool,
    },
    /// Add a seat
    Add {
        name: String,
        /// Its Claude Code config folder (default: ~/.claude-<name>); an existing one is adopted as is
        #[arg(long)]
        config_dir: Option<String>,
        /// Other names for it (each also gets a shell command)
        #[arg(long = "alias")]
        aliases: Vec<String>,
        /// Start with a copy of this seat's setup: settings, CLAUDE.md, skills, agents, commands, plugins (never its login)
        #[arg(long)]
        from: Option<String>,
        /// "claude" (default) or "codex" (OpenAI Codex CLI, for ChatGPT plans)
        #[arg(long, default_value = "claude")]
        agent: String,
        /// When an earlier seat of this name left secrets, mail, handoffs, or copies and records of its files: "keep"
        /// gives them to this one, "drop" deletes them (cannot be undone)
        #[arg(long, value_parser = ["keep", "drop"])]
        leftovers: Option<String>,
    },
    /// Remove a seat and everything in the config that names it (its folders, roles, rules, vault grants and
    /// commands), after showing what that is. Its config folder stays unless --purge
    Remove {
        seat: String,
        /// Also sign it out and delete its config folder and desktop app data (cannot be undone)
        #[arg(long)]
        purge: bool,
        /// Don't ask
        #[arg(long)]
        yes: bool,
        /// Only show what it would do
        #[arg(long)]
        dry_run: bool,
    },
    /// Take seatwise off this computer, after showing what that is: its entries come out of every seat's folder, the
    /// projects and the system, its secrets are deleted, its records and config go to the trash. Logins, chats and
    /// projects stay
    Uninstall {
        /// Don't ask
        #[arg(long)]
        yes: bool,
        /// Only show what it would do
        #[arg(long)]
        dry_run: bool,
    },
    /// Open a terminal window with the CLI for this project (or --dir) on its seat; for working next to the desktop app
    Term {
        /// The seat (default: the seat of the session this runs in, else the folder's owner)
        #[arg(long)]
        seat: Option<String>,
        /// Usage profile for that session only (default: terminal.profile in the config)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Start in the seat's home repo
        #[arg(long)]
        home: bool,
        /// The project folder (default: $CLAUDE_PROJECT_DIR, else this folder)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Only print the command
        #[arg(long)]
        print: bool,
        /// Passed on to the CLI, after `--`
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Start the Claude desktop app on a seat (macOS): its own data folder and the seat's environment. Without a
    /// seat, list the running desktop instances
    Desktop {
        /// The seat (or one of its aliases)
        seat: Option<String>,
        /// Move the seat's desktop data out of the app's default folder into one of its own (the app must be
        /// quit), so a Claude opened from the Dock can't land on it
        #[arg(long, requires = "seat", conflicts_with_all = ["quit", "restart"])]
        own_folder: bool,
        /// Quit the seat's desktop app, as Cmd-Q does, and wait until it has gone
        #[arg(long, requires = "seat", conflicts_with = "restart")]
        quit: bool,
        /// Quit the seat's desktop app if it runs, then start it on the seat (for a window opened from the Dock, or
        /// one with an older setup)
        #[arg(long, requires = "seat")]
        restart: bool,
        /// Update the app while several seats run it: quit every seat's window, let one update alone, start the
        /// others again. Only says what it would do, unless --yes
        #[arg(long, conflicts_with_all = ["seat", "own_folder", "quit", "restart"])]
        update: bool,
        /// With --update: do it
        #[arg(long, requires = "update")]
        yes: bool,
        /// With --update: go ahead although no update is downloaded yet (when downloads keep failing while several
        /// seats run, one seat alone can fetch it)
        #[arg(long, requires = "update")]
        anyway: bool,
        /// With --update: how many minutes to wait for the new version
        #[arg(
            long,
            requires = "update",
            default_value_t = 10,
            value_name = "MINUTES"
        )]
        timeout: u64,
    },
    /// Update Claude Code on this computer through whatever installed it (Homebrew, npm, Anthropic's installer). The
    /// desktop app (`seat desktop --update`), Claude Duet, seats and projects are only looked at. Only says what it
    /// would do, unless --yes
    Update {
        /// Do it
        #[arg(long)]
        yes: bool,
    },
    /// Set up the command line for this project next to the desktop app (seat, folder, skills, preset), then
    /// open a terminal on the same seat and project
    Hybrid {
        /// The seat (default: the seat of the session this runs in, else the folder's owner)
        #[arg(long)]
        seat: Option<String>,
        /// The project folder (default: $CLAUDE_PROJECT_DIR, else this folder)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Session-only settings for the terminal, e.g. `--with experimental` (default: terminal.profile)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Give the project this use-case preset (explore, build, review, quick, or your own)
        #[arg(long)]
        preset: Option<String>,
        /// Give an unassigned project folder to the seat
        #[arg(long)]
        link: bool,
        /// Only report; change nothing, open nothing
        #[arg(long)]
        check: bool,
        /// Set up, but don't open a terminal
        #[arg(long)]
        no_open: bool,
        /// Print the terminal's command instead of opening it
        #[arg(long)]
        print: bool,
        /// Print the plan as JSON (steps, and the open choices with their flags); changes nothing
        #[arg(long)]
        json: bool,
    },
    /// The seat's home repo: one repo with its skills, AGENTS.md and pointers to its other repos
    #[command(subcommand)]
    Home(HomeCmd),
    /// The seatwise skills (open a terminal for the project, seat status, work from the home repo)
    #[command(subcommand)]
    Skills(SkillsCmd),
    /// Sign a seat in (`claude auth login` in the seat's environment), then pin the account if nothing is pinned
    Login {
        seat: String,
        /// Then open the seat's desktop app, to sign in there with the same account (macOS)
        #[arg(long)]
        desktop: bool,
    },
    /// Record the org and email a seat is signed into, so a login to the wrong one is caught
    Pin { seat: String },
    /// A seat's plan and usage profile: without a name, show the profile that fits the plan; with one, apply it
    Profile {
        seat: String,
        name: Option<String>,
        /// Also look at this week's usage (asks the usage endpoint with the seat's login)
        #[arg(long)]
        usage: bool,
    },
    /// When Claude Code compacts the conversation, enforced per seat: sharp (150K tokens, the smartest), standard
    /// (400K) or lazy (the model's whole window), a token count such as 250k, or off. Without a value, show it
    Compact {
        /// A seat, or `all` for the global default (without it: every seat)
        seat: Option<String>,
        value: Option<String>,
    },
    /// How hard each seat is kept to its own folders and account: off (not checked), warn (asks first) or strict
    /// (blocks). Sets the level and puts the guard hooks in, or takes them out. Without a level, show it
    Guard {
        /// A seat; without it, every seat that has no level of its own
        #[arg(value_name = "SEAT|LEVEL")]
        target: Option<String>,
        /// The seat's level; `default` gives it the level for every seat again
        #[arg(value_parser = ["off", "warn", "strict", "default"])]
        level: Option<String>,
    },
    /// How far each seat's sessions may reach, kept in the agent's own sandbox: read (no writing outside temporary
    /// files), write (its folder and the temp folder only) or full (no sandbox); off leaves the agent's setting
    /// alone. A seat's roles can only make it stricter. Without a level, show it
    Sandbox {
        /// A seat (without it: every seat)
        seat: Option<String>,
        /// read, write, full or off
        level: Option<String>,
    },
    /// How much of each seat's 5-hour and weekly limits is used, and where that is heading (asks Anthropic with each
    /// seat's own login)
    Usage {
        seats: Vec<String>,
        /// Tokens and cost per day instead, read from each seat's local logs by ccusage, if you have it
        #[arg(long)]
        history: bool,
    },
    /// Bring setup over from another tool
    Import {
        #[command(subcommand)]
        what: ImportCmd,
    },
    /// Give a folder (default: this one) to a seat, or make it shared ("any") or closed ("none")
    Link {
        #[arg(required_unless_present = "from")]
        owner: Option<String>,
        path: Option<PathBuf>,
        /// Read many at once from a file: one `<owner> <path>` per line (`#` comments and blank lines are skipped;
        /// owner is a seat, "any" or "none"). Nothing is written unless every line is valid
        #[arg(long, conflicts_with_all = ["owner", "path"])]
        from: Option<PathBuf>,
    },
    /// Remove a folder's entry (default: this one)
    Unlink {
        path: Option<PathBuf>,
        /// Remove every entry whose folder no longer exists, after showing them. A folder on a drive that isn't
        /// mounted counts as missing.
        #[arg(long, conflicts_with = "path")]
        missing: bool,
        /// With --missing: don't ask
        #[arg(long, requires = "missing")]
        yes: bool,
    },
    /// Show which seat owns a folder (default: the current one), and which seat `seat run auto` starts there
    Owner {
        path: Option<PathBuf>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Every seat: account, identity check, enforcement, hooks, links, folders
    #[command(alias = "status")]
    List {
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// One seat in full: account, plan, identity, isolation, links, desktop app, and its projects
    Show {
        seat: String,
        #[arg(long)]
        json: bool,
    },
    /// Every project folder: its seat, preset, kept sessions and when it was last used
    Projects {
        #[arg(long)]
        json: bool,
    },
    /// Claude Code sessions running now, by seat
    Ps {
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Where things stand: open handoffs, team tasks and requests, running sessions, and what doctor, the sentinel
    /// and usage last found. From what seatwise itself keeps; reads no logins or transcripts, and asks no one
    Sumup {
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Check for anything that weakens the isolation between seats or stops one from working
    Doctor {
        /// Apply the fixes doctor knows (hooks, shim)
        #[arg(long)]
        fix: bool,
        /// Instead: the desktop instances running now, and the recent warnings and errors of the log they all share,
        /// each with the instances that were running when it was written (macOS)
        #[arg(long, conflicts_with = "fix")]
        desktop: bool,
        /// First what an update from seatwise 0.21.1 or before left to do here, and what works differently since; then the
        /// findings
        #[arg(long, conflicts_with_all = ["fix", "desktop", "json"])]
        upgrade: bool,
        /// Print the findings as JSON (schema in docs/json.md); the exit code is the same
        #[arg(long, conflicts_with = "desktop")]
        json: bool,
    },
    /// What builds up around the seats: caches, leftovers of removed seats, config and desktop data folders no seat
    /// uses. Reports only; --apply moves things to the trash and never deletes them
    Clean {
        /// Move the caches and seatwise's leftovers to the trash (asks first)
        #[arg(long)]
        apply: bool,
        /// With --apply: also the config and desktop data folders no seat uses (they may hold a login and history)
        #[arg(long, requires = "apply")]
        orphans: bool,
        /// With --apply: also a seat's sessions of projects that no longer exist
        #[arg(long, requires = "apply")]
        stale: bool,
        /// Don't ask
        #[arg(long, requires = "apply")]
        yes: bool,
        /// Instead, list Claude Code's login items in the macOS keychain and whose each is; names only, nothing is
        /// read from them or removed
        #[arg(long, conflicts_with = "apply")]
        keychain: bool,
        /// Instead, a project's piled-up allow list (.claude/settings.local.json): what pruning it would drop (the
        /// exact Bash commands and repeated rules); with --apply the file goes to the trash and comes back without them
        #[arg(long, value_name = "DIR", conflicts_with_all = ["keychain", "orphans", "stale"])]
        project: Option<PathBuf>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long, conflicts_with = "apply")]
        json: bool,
    },
    /// Look over a seat before working with it: folder, account, login, skills, hooks, settings and what doctor and
    /// the sentinel say. Changes nothing in the seat; exits 1 when a check fails. `[check]` runs the same on every start
    Check {
        /// The seat; default: this session's seat, else the folder's owner, else default_seat
        seat: Option<String>,
        /// Also ask Claude Code whether the stored login still lasts, and until when. That can renew the login, so let
        /// it finish
        #[arg(long)]
        login: bool,
        /// Print JSON (schema in docs/json.md); the exit code is the same
        #[arg(long)]
        json: bool,
    },
    /// What the guard blocked or warned about lately (hooks), and where the run logs are
    Log {
        /// How many of the latest hook events to show
        #[arg(short = 'n', long, default_value_t = 20)]
        lines: usize,
        /// Show the operation log (what sessions did, with `log_operations` on) instead
        #[arg(long)]
        operations: bool,
    },
    /// Install or refresh the guard hooks in each seat's settings.json, or remove them where enforcement is off
    /// (all seats if none are named)
    InstallHooks { seats: Vec<String> },
    /// Copy each seat's `share` items from the shared folder now (also done on every start)
    Share {
        seats: Vec<String>,
        /// First copy the skills tools left in ~/.claude/skills and ~/.agents/skills (no seat reads those) into
        /// the shared folder, and add them to the seats' `share` (all Claude Code seats if none are named)
        #[arg(long)]
        adopt: bool,
    },
    /// Print shell functions `claude-<seat>` (and `claude`, if enabled); e.g. `eval "$(seat shell-init zsh)"` in ~/.zshrc
    ShellInit { shell: shell::Shell },
    /// The shell commands: list them, add your own, switch the generated ones off or rename them
    Command {
        #[command(subcommand)]
        cmd: Option<CommandCmd>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// A `claude` command on PATH that picks the seat by folder, for IDEs and tools that start claude themselves
    #[command(subcommand)]
    Shim(ShimCmd),
    /// Print shell completions
    Completions { shell: clap_complete::Shell },
    /// Handle a link the way the current seat's `link` setting says (BROWSER points here)
    Url {
        url: String,
        /// Copy it, whatever the seat's setting
        #[arg(long)]
        copy: bool,
    },
    /// Claude Code's status line for a seat: reads its JSON on stdin, prints one line (no API calls)
    #[command(args_conflicts_with_subcommands = true)]
    Statusline {
        /// The seat (default: the session's)
        #[arg(long)]
        seat: Option<String>,
        /// A status-line command to run with the same input; its output is appended
        #[arg(long)]
        then: Option<String>,
        #[command(subcommand)]
        cmd: Option<StatuslineCmd>,
    },
    /// Hooks run by Claude Code (installed by install-hooks)
    #[command(subcommand)]
    Hook(HookCmd),
    /// Settings snapshots
    #[command(subcommand)]
    Sync(SyncCmd),
    /// Print the config file location
    ConfigPath,
    /// Turn on a seat, agent, preset, folder group, command of yours or the sentinel: `work`, `agent:codex`,
    /// `preset:review`, `group:legacy`, `command:cq`, `sentinel`
    Enable { target: String },
    /// Turn one off (its config stays)
    Disable { target: String },
    /// What a session in a folder (default: this one) would run with: its group, preset, settings layers, and
    /// which layer set each value
    Explain {
        path: Option<PathBuf>,
        #[arg(long)]
        seat: Option<String>,
        #[arg(long = "with")]
        with: Vec<String>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Use-case presets (usage profiles combined with settings) for folder groups
    #[command(subcommand)]
    Preset(PresetCmd),
    /// Every Claude Code setting and environment variable: find them, read what they do, check presets
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// Folder groups: folders that share a preset
    #[command(subcommand)]
    Group(GroupCmd),
    /// Look for settings that cost more than they need to (never changes anything)
    Sentinel(SentinelArgs),
    /// Full-screen settings: seats, agents, presets, folder groups and the sentinel
    #[command(visible_alias = "edit")]
    Tui,
    /// Teams of seats: roles, messages, the task board, pauses and requests (see [role.*] and [[rule]])
    Team {
        #[command(subcommand)]
        cmd: Option<TeamCmd>,
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// The vault: placeholders, secrets and connectors granted to seats and roles
    #[command(subcommand)]
    Vault(VaultCmd),
    /// The team tools for a seat's sessions, an MCP server on stdio (wired by `seat team sync`)
    #[command(hide = true)]
    Mcp {
        #[arg(long)]
        seat: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum TeamCmd {
    /// Set up a team: answer a few questions, pick a shape, or describe it and let a seat's agent draft it. Shown
    /// first; written only when you say yes
    Init {
        /// What the team should be, in your words ("a lead, two devs and a reviewer"): a seat's agent drafts it
        description: Vec<String>,
        /// Start from a shape without questions: functional, divisional, hub, pipeline, topologies, matrix or flat
        #[arg(long)]
        shape: Option<String>,
        /// The seat whose agent drafts from the description (default: the first enabled seat)
        #[arg(long)]
        seat: Option<String>,
        /// Write it without asking
        #[arg(long)]
        yes: bool,
    },
    /// Turn the team on, or a role, or resume a seat (no name: the whole team)
    On { name: Option<String> },
    /// Turn the team off, or a role, or pause a seat (no name: the whole team). Roles and rules stay as written
    Off { name: Option<String> },
    /// The org chart: roles and seats, on and off, and how work moves between them (a Markov chain learned from the
    /// board), with suggestions
    Chart {
        /// Apply suggestion N (the numbers the chart shows)
        #[arg(long)]
        apply: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Wire the team tools and granted connectors into the seats' agents (all seats, or the ones named)
    Sync { seats: Vec<String> },
    /// Send a message to a seat, a role, a #topic or * (as you, or as the seat whose session runs this)
    Send {
        to: String,
        #[arg(required = true)]
        body: Vec<String>,
        #[arg(long)]
        subject: Option<String>,
    },
    /// Put a task on the board for a seat, a role or a #topic
    Assign {
        to: String,
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        /// The folder to work in
        #[arg(long)]
        project: Option<String>,
        /// The next step of a chain (repeatable, in order)
        #[arg(long)]
        then: Vec<String>,
    },
    /// The task board (open and claimed tasks; --all for every task)
    Tasks {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Mark a task done
    Done { id: String, result: Vec<String> },
    /// Mark a task failed
    Fail { id: String, result: Vec<String> },
    /// Cancel a task
    Cancel { id: String },
    /// Put a task back on the board
    Reopen { id: String },
    /// Your messages (task results, request decisions), or a seat's unread ones (left unread)
    Inbox { seat: Option<String> },
    /// Pause a seat: nothing reaches it through roles or topics and it takes no tasks
    Pause {
        seat: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Resume a paused seat
    Resume { seat: String },
    /// The seats' requests (pending ones; --all for every one)
    Requests {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Approve a request: the config changes and the seat is wired again
    Approve { id: String },
    /// Deny a request
    Deny {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Set up a first two-seat team and run one task through it, to see it work: a lead, a team seat, a shared
    /// folder. Shown first. --teardown takes back what it added; --demo shows the board with throwaway seats
    Quickstart {
        /// The seat that leads
        #[arg(required_unless_present_any = ["demo", "teardown"])]
        lead: Option<String>,
        /// The seat that gets the task
        #[arg(required_unless_present_any = ["demo", "teardown"])]
        team: Option<String>,
        /// The shared folder to try it in (default: ~/team-demo)
        #[arg(long)]
        folder: Option<PathBuf>,
        /// Do it without asking
        #[arg(long)]
        yes: bool,
        /// Remove what quickstart added
        #[arg(long, conflicts_with_all = ["lead", "team", "folder", "demo", "yes"])]
        teardown: bool,
        /// Walk through messages and tasks with two throwaway seats in a temporary folder: no logins, no agent runs,
        /// your config is not touched
        #[arg(long, conflicts_with_all = ["lead", "team", "folder", "yes"])]
        demo: bool,
    },
    /// Run the seat's CLI on its waiting tasks, one after another, without anyone typing (further arguments go to
    /// the agent, e.g. -- --model sonnet)
    Work {
        seat: String,
        /// Claude Code's permission mode for the sessions (acceptEdits lets them change files). Not set: the seat's
        /// own settings decide, and with nobody to approve, edits are usually refused
        #[arg(long)]
        permission_mode: Option<String>,
        /// One task, then stop
        #[arg(long)]
        once: bool,
        /// Seconds between looks at the board when nothing waits
        #[arg(long, default_value_t = 20)]
        every: u64,
        /// Each task in a git worktree of its own, <repository>/.worktrees/<task> on branch seat/<task>; merging it
        /// is up to you
        #[arg(long)]
        worktree: bool,
        /// Once a task is done, seatwise commits what its session left in the worktree, without running hooks or
        /// filters; in doubt it leaves the work uncommitted and says why
        #[arg(long, requires = "worktree")]
        commit: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum VaultCmd {
    /// The entries, who has them, and whether each seat has its own value
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add an entry: a placeholder, a secret or a connector (--command with its arguments after --, or --url;
    /// env and headers go in the config)
    Add {
        name: String,
        #[arg(long, default_value = "secret")]
        kind: String,
        /// Seats or roles that get it (repeatable; "*" for every team seat)
        #[arg(long)]
        grant: Vec<String>,
        #[arg(long)]
        note: Option<String>,
        /// A connector's command (its arguments follow after --)
        #[arg(long)]
        command: Option<String>,
        /// A connector's URL
        #[arg(long)]
        url: Option<String>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Set a value: the shared one, or a seat's own with --seat. A secret is read from the terminal without echo
    /// (or from stdin), never from the command line
    Set {
        name: String,
        #[arg(long)]
        seat: Option<String>,
        /// Where the value applies: seat:project:environment, * for any (made on first use)
        #[arg(long)]
        scope: Option<String>,
        /// A placeholder's value (secrets are never taken from the command line)
        #[arg(long)]
        value: Option<String>,
    },
    /// Remove a value (the shared one, or a seat's own with --seat)
    Unset {
        name: String,
        #[arg(long)]
        seat: Option<String>,
        #[arg(long)]
        scope: Option<String>,
        /// Also delete a seat's or scope's secret set with seatwise 0.21.1 or before, which every config on this data
        /// folder has
        #[arg(long)]
        every_config: bool,
    },
    /// Show a value, a secret's too (the shared one, a seat's or a scope's); for the person at the keyboard
    Reveal {
        name: String,
        #[arg(long)]
        seat: Option<String>,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Bring in a .env file: every KEY=value becomes an entry (a secret unless --kind placeholder) with its value
    /// shared, or for --scope
    Import {
        file: std::path::PathBuf,
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value = "secret")]
        kind: String,
        /// Seats or roles a new entry is granted to (repeatable)
        #[arg(long)]
        grant: Vec<String>,
    },
    /// Write the project's .env.local with the values its sessions get: placeholders, and secrets with --all (the
    /// file must be ignored by git)
    Pull {
        dir: Option<std::path::PathBuf>,
        #[arg(long)]
        all: bool,
        /// Replace a .env.local that seatwise didn't write, or that was changed since
        #[arg(long)]
        force: bool,
    },
    /// Grant an entry to a seat or role
    Grant { name: String, to: String },
    /// Take an entry back from a seat or role
    Revoke { name: String, from: String },
    /// Start a connector with the seat's values (what the seats' agents run)
    #[command(hide = true)]
    Run {
        name: String,
        #[arg(long)]
        seat: String,
    },
    /// A URL connector's headers with the seat's values (Claude Code's headersHelper)
    #[command(hide = true)]
    Headers {
        name: String,
        #[arg(long)]
        seat: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum SettingsCmd {
    /// Settings and environment variables whose name or meaning contains every word
    Search {
        query: Vec<String>,
        /// Only experimental ones
        #[arg(long)]
        experimental: bool,
        /// Only environment variables
        #[arg(long)]
        env: bool,
        /// Include deprecated and removed ones
        #[arg(long)]
        all: bool,
    },
    /// What a setting or environment variable does, where Claude Code honors it, and how to set it in a preset
    Show { key: String },
    /// Check a preset's or profile's settings (or a settings JSON file) against the catalog
    Check {
        /// A preset or profile name
        name: Option<String>,
        /// A settings JSON file instead
        #[arg(long, conflicts_with = "name")]
        file: Option<PathBuf>,
        /// Where the settings are applied: session (default for presets), local (apply = "project"), user
        #[arg(long)]
        target: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum PresetCmd {
    /// Every preset: built-in and your own
    List,
    /// A preset's resolved settings
    Show { name: String },
    /// Build a new preset step by step (a wizard in a terminal); only valid choices are taken
    New {
        name: String,
        /// Start from a preset or a profile
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Ask step by step even when input isn't a terminal
        #[arg(long)]
        interactive: bool,
    },
    /// Change a preset step by step (a wizard)
    Edit { name: String },
    /// Set one setting or environment variable in a preset; refused when Claude Code wouldn't accept it there
    Set {
        name: String,
        key: String,
        value: String,
    },
    /// Remove a setting or environment variable from a preset
    Unset { name: String, key: String },
    /// The usage profiles a preset builds on, in order (none: clear them)
    Profiles { name: String, profiles: Vec<String> },
    /// The settings a preset can take now, with their values (what the wizard offers)
    Options {
        name: String,
        query: Vec<String>,
        #[arg(long)]
        experimental: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum GroupCmd {
    /// Every folder group
    List,
    /// Add a group for a folder (default: this one); asks for what isn't given, on a terminal
    Add {
        path: Option<PathBuf>,
        #[arg(long)]
        name: Option<String>,
        /// A preset name, or "none" (this folder opts out of a parent group's preset)
        #[arg(long)]
        preset: Option<String>,
        /// "session" (passed at start) or "project" (written to .claude/settings.local.json, so the desktop app
        /// and a plain `claude` get it too)
        #[arg(long)]
        apply: Option<String>,
        /// Claude Code setting sources to load here, e.g. "user,local" (ignores the project's settings.json)
        #[arg(long)]
        sources: Option<String>,
    },
    /// Change a group: its preset, how the preset arrives, or the setting sources
    Set {
        name: String,
        /// A preset name, or "none"
        #[arg(long)]
        preset: Option<String>,
        /// "session" (passed at start) or "project" (written to .claude/settings.local.json, so the desktop app
        /// and a plain `claude` get it too)
        #[arg(long, value_parser = ["session", "project"])]
        apply: Option<String>,
        /// Claude Code setting sources to load here, e.g. "user,local"; "all" loads every one again
        #[arg(long)]
        sources: Option<String>,
    },
    /// Remove a group
    Remove { name: String },
    /// The start-up check (`[check]`) in a group's folders: on, off, or inherit (the seat's and `[check]`'s).
    /// Without a state, show what applies here
    Check {
        #[arg(value_parser = ["on", "off", "inherit"])]
        state: Option<String>,
        /// The group (default: the group of this folder)
        #[arg(long)]
        group: Option<String>,
        /// How much a start says: quiet (only what is wrong), summary, full (every check and the settings)
        #[arg(long, value_parser = ["quiet", "summary", "full"])]
        output: Option<String>,
    },
}

#[derive(clap::Args)]
pub(crate) struct SentinelArgs {
    #[command(subcommand)]
    pub(crate) cmd: Option<SentinelCmd>,
    /// Only these seats (default: every enabled seat and its projects)
    pub(crate) seats: Vec<String>,
    /// Only this folder's project and seat
    #[arg(long)]
    pub(crate) here: bool,
    /// Also show a desktop notification
    #[arg(long)]
    pub(crate) notify: bool,
    /// Print nothing (for scheduled runs)
    #[arg(long)]
    pub(crate) quiet: bool,
}

#[derive(Subcommand)]
pub(crate) enum SentinelCmd {
    /// Run it on a schedule (sentinel.interval): launchd on macOS, a systemd user timer on Linux, Task Scheduler on Windows
    Install {
        /// Only show what would be written and run
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove the schedule
    Uninstall {
        #[arg(long)]
        dry_run: bool,
    },
    /// The rules it checks
    Rules,
    /// Silence a suggestion: `rule` everywhere, `rule@<folder>` for one project, `rule@<seat>` for one seat (each
    /// suggestion's line shows its own). Without one, list what is silenced
    Ignore {
        /// e.g. allow-list@~/code/old-shop
        entry: Option<String>,
    },
    /// Hear a silenced suggestion again
    Unignore {
        /// As `seat sentinel ignore` lists it
        entry: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum StatuslineCmd {
    /// Write it into a seat's settings.json; a status line that was there keeps running behind it
    Install { seat: String },
    /// Put the seat's previous status line back
    Uninstall { seat: String },
}

#[derive(Subcommand)]
pub(crate) enum HookCmd {
    /// UserPromptSubmit: prompts in another seat's folder or on the wrong org
    Prompt {
        seat: String,
        /// The hook contract the hook was installed for (doctor compares it; the hook itself runs either way)
        #[arg(long)]
        contract: Option<u32>,
    },
    /// PreToolUse: tool calls that touch another seat's folders
    Tool {
        seat: String,
        #[arg(long)]
        contract: Option<u32>,
    },
    /// PostToolUse: writes the call to the operation log (only passed to sessions when `log_operations` is on)
    Log { seat: String },
    /// SessionStart, Stop and SessionEnd of a handoff session (only passed to that session)
    Handoff { id: String, event: HandoffEvent },
    /// PostToolUse and Stop of a session whose preset has `comments = "callback"` (only passed to that session)
    Comments { event: CommentsEvent },
    /// SessionStart: shows what the start's `[check]` said, once (only passed to that session)
    Check { id: u32 },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum CommentsEvent {
    Edit,
    Stop,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum HandoffEvent {
    Start,
    Stop,
    End,
}

#[derive(Subcommand)]
pub(crate) enum SessionCmd {
    /// Copy a session's transcript to another seat, so it can be resumed there; the original stays. Refused across
    /// orgs, and where the other seat may not work in the session's folders. Run by a person, not from a session
    Move {
        /// The session id, or a unique start of it
        session: String,
        /// The seat that gets the copy
        #[arg(long)]
        to: String,
        /// The seat that has it (needed when more than one does)
        #[arg(long)]
        from: Option<String>,
        /// Move it even across orgs or into a seat that may not work in its folders
        #[arg(long)]
        force: bool,
    },
    /// Resume a session `seat session move` copied, in the seat it went to and the folder it started in, without
    /// Claude Code's question about going on with another account. Run by a person, not from a session
    Resume {
        /// The session id, or a unique start of it
        session: String,
        /// The seat it was moved to (needed when it went to more than one)
        #[arg(long)]
        seat: Option<String>,
        /// More for the agent, after `--`
        #[arg(last = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum HandoffCmd {
    /// Write a brief and open a terminal session that follows it
    Start {
        /// What to do, in one line
        #[arg(long)]
        goal: String,
        /// The brief (findings, plan, constraints, ...); `-` reads standard input
        #[arg(long)]
        brief_file: Option<PathBuf>,
        /// Work in a git worktree of its own (default: handoff.worktree in the config, "always")
        #[arg(long)]
        worktree: Option<seatwise::config::Worktree>,
        /// The seat (default: the seat of the session this runs in, else the folder's owner)
        #[arg(long)]
        seat: Option<String>,
        /// The project folder (default: $CLAUDE_PROJECT_DIR, else this folder)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Usage profile for that session only (default: terminal.profile in the config)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Only print the command
        #[arg(long)]
        print: bool,
    },
    /// The summary: report, commits, changes, commands, open questions
    Show { id: String },
    /// Where a handoff stands (without an id: all of them)
    Status {
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// All handoffs (inside a seat's session: that seat's)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Follow a handoff until its session ends
    Watch {
        id: String,
        /// Seconds between looks
        #[arg(long, default_value_t = 5)]
        interval: u64,
        /// Seconds to wait for a session that hasn't started (0: no limit)
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// Write a follow-up, and continue the session with it
    Reply {
        id: String,
        message: Option<String>,
        /// The follow-up from a file; `-` reads standard input
        #[arg(long, conflicts_with = "message")]
        brief_file: Option<PathBuf>,
        /// Usage profile for that session only (default: terminal.profile in the config)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Only print the command
        #[arg(long)]
        print: bool,
    },
    /// Done with a handoff
    Close {
        id: String,
        /// Also remove its git worktree (kept while it has uncommitted changes; the branch stays)
        #[arg(long)]
        remove_worktree: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum HomeCmd {
    /// Create (or adopt) the home repo, give it to the seat, and write its pointers
    Init { seat: String, path: Option<PathBuf> },
    /// Rewrite the "Other repos" pointers from the seat's folders (all seats with a home repo if none named)
    Sync { seats: Vec<String> },
}

#[derive(Subcommand)]
pub(crate) enum SkillsCmd {
    /// Install the skills for these seats (all if none named). One you edited stays as it is and is named
    Install {
        seats: Vec<String>,
        /// Also write over the skills you edited, and remove old seatwise skills and plugins with what is in them
        #[arg(long)]
        replace_edited: bool,
    },
    /// Print one skill as it would be installed
    Show { name: String },
}

#[derive(Subcommand)]
pub(crate) enum ImportCmd {
    /// Folder ownership from a list with one `<owner> <path>` per line (an older launcher's `projects` file)
    Projects { file: PathBuf },
}

#[derive(Subcommand)]
pub(crate) enum CommandCmd {
    /// Every command `seat shell-init` defines, and the ones switched off
    List {
        /// Print JSON (schema in docs/json.md)
        #[arg(long)]
        json: bool,
    },
    /// Add a command of your own (one with a generated command's name replaces it), e.g.
    /// `seat command add cq work --with quick -- --model sonnet`
    Add {
        name: String,
        /// The seat it starts, or "auto" (the seat that owns the folder)
        seat: String,
        /// A usage profile for its sessions (repeatable)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Start in the seat's home repo
        #[arg(long)]
        home: bool,
        /// Open the seat's desktop app instead (macOS)
        #[arg(long)]
        desktop: bool,
        /// What it is for, shown by `seat command list`
        #[arg(long)]
        description: Option<String>,
        /// Replace a command of yours with this name
        #[arg(long)]
        replace: bool,
        /// Passed to the agent, after `--`
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Remove a command of your own
    Remove { name: String },
    /// Change how the generated commands are made: prefix, codex-prefix, desktop-prefix (a text), or seats, aliases,
    /// desktop, claude (on or off; claude is a plain `claude` that picks the seat by folder)
    Set { option: String, value: String },
    /// Switch one seat's generated commands on or off
    Seat { seat: String, state: String },
}

#[derive(Subcommand)]
pub(crate) enum ShimCmd {
    /// Write the shim; then put its folder first on PATH
    Install,
    Uninstall,
}

#[derive(Subcommand)]
pub(crate) enum SyncCmd {
    /// Swap the tracked files back to their previous version (run again to undo)
    Restore { seat: String },
}
