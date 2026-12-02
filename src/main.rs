use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use seatwise::config::{Config, Owner, Seat};
use seatwise::edit::ConfigFile;
use seatwise::guard::Verdict;
use seatwise::plan::{self, Plan};
use seatwise::{
    claude, doctor, folders, guard, init, launch, link, paths, ps, share, shell, shim, status,
    sync, usage,
};
use seatwise::{err, errln, out, outln};
use std::io::IsTerminal;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "seat",
    version,
    about = "Keep Claude Code accounts (seats) out of each other's work: own config, org and folders per seat"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a seat's agent ("auto": the seat that owns this folder). Further arguments go to claude / codex.
    Run {
        /// A usage profile for this session only, e.g. `--with experimental` (repeatable)
        #[arg(long = "with")]
        with: Vec<String>,
        /// Start in the seat's home repo
        #[arg(long)]
        home: bool,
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
        /// With --update: how many minutes to wait for the new version
        #[arg(
            long,
            requires = "update",
            default_value_t = 10,
            value_name = "MINUTES"
        )]
        timeout: u64,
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
    Login { seat: String },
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
    /// How far each seat's sessions may reach, kept in the agent's own sandbox: read (writes nothing), write (its
    /// folder and the temp folder only) or full (no sandbox); off leaves the agent's setting alone. A seat's roles
    /// can only make it stricter. Without a level, show it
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
        /// Remove every entry whose folder no longer exists (names no paths, so it also works inside a guarded
        /// session). A folder on a drive that isn't mounted counts as missing.
        #[arg(long, conflicts_with = "path")]
        missing: bool,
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
    /// Every project folder: its seat, preset, sessions and when it was last used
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
    /// Check for anything that weakens the isolation between seats or stops one from working
    Doctor {
        /// Apply the fixes doctor knows (hooks, shim)
        #[arg(long)]
        fix: bool,
        /// Instead: the desktop instances running now, and the recent warnings and errors of the log they all share,
        /// each with the instances that were running when it was written (macOS)
        #[arg(long, conflicts_with = "fix")]
        desktop: bool,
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
        /// Print JSON (schema in docs/json.md)
        #[arg(long, conflicts_with = "apply")]
        json: bool,
    },
    /// Look over a seat before working with it: folder, account, login, skills, hooks, settings and what doctor and
    /// the sentinel say. Changes nothing in the seat; exits 1 when a check fails. `[check]` runs the same on every start
    Check {
        /// The seat; default: this session's seat, else the folder's owner, else default_seat
        seat: Option<String>,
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
enum TeamCmd {
    /// Set up a team: answer a few questions, pick a shape, or describe it and let a seat's agent draft it. Shown
    /// first; written only when you say yes
    Init {
        /// What the team should be, in your words ("a lead, two devs and a reviewer"): a seat's agent drafts it
        description: Vec<String>,
        /// Start from a shape without questions: chart (a lead and a team), cross (peers), chain (steps in order)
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
enum VaultCmd {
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
        /// A placeholder's value (secrets are never taken from the command line)
        #[arg(long)]
        value: Option<String>,
    },
    /// Remove a value (the shared one, or a seat's own with --seat)
    Unset {
        name: String,
        #[arg(long)]
        seat: Option<String>,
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
enum SettingsCmd {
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
enum PresetCmd {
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
enum GroupCmd {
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
        /// "session" (passed at start) or "project" (written to .claude/settings.local.json)
        #[arg(long)]
        apply: Option<String>,
        /// Claude Code setting sources to load here, e.g. "user,local" (ignores the project's settings.json)
        #[arg(long)]
        sources: Option<String>,
    },
    /// Remove a group
    Remove { name: String },
}

#[derive(clap::Args)]
struct SentinelArgs {
    #[command(subcommand)]
    cmd: Option<SentinelCmd>,
    /// Only these seats (default: every enabled seat and its projects)
    seats: Vec<String>,
    /// Only this folder's project and seat
    #[arg(long)]
    here: bool,
    /// Also show a desktop notification
    #[arg(long)]
    notify: bool,
    /// Print nothing (for scheduled runs)
    #[arg(long)]
    quiet: bool,
}

#[derive(Subcommand)]
enum SentinelCmd {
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
}

#[derive(Subcommand)]
enum StatuslineCmd {
    /// Write it into a seat's settings.json; a status line that was there keeps running behind it
    Install { seat: String },
    /// Put the seat's previous status line back
    Uninstall { seat: String },
}

#[derive(Subcommand)]
enum HookCmd {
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
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum HandoffEvent {
    Start,
    Stop,
    End,
}

#[derive(Subcommand)]
enum SessionCmd {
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
}

#[derive(Subcommand)]
enum HandoffCmd {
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
        worktree: Option<WorktreeArg>,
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

#[derive(Clone, Copy, clap::ValueEnum)]
enum WorktreeArg {
    Auto,
    Always,
    Never,
}

#[derive(Subcommand)]
enum HomeCmd {
    /// Create (or adopt) the home repo, give it to the seat, and write its pointers
    Init { seat: String, path: Option<PathBuf> },
    /// Rewrite the "Other repos" pointers from the seat's folders (all seats with a home repo if none named)
    Sync { seats: Vec<String> },
}

#[derive(Subcommand)]
enum SkillsCmd {
    /// Install the skills for these seats (all if none named)
    Install { seats: Vec<String> },
    /// Print one skill as it would be installed
    Show { name: String },
}

#[derive(Subcommand)]
enum ImportCmd {
    /// Folder ownership from a list with one `<owner> <path>` per line (an older launcher's `projects` file)
    Projects { file: PathBuf },
}

#[derive(Subcommand)]
enum CommandCmd {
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
enum ShimCmd {
    /// Write the shim; then put its folder first on PATH
    Install,
    Uninstall,
}

#[derive(Subcommand)]
enum SyncCmd {
    /// Swap the tracked files back to their previous version (run again to undo)
    Restore { seat: String },
}

/// A draft of a preset to change: yours, or a built-in one (changing it writes your own copy).
fn draft_of(cfg: &Config, name: &str) -> Result<seatwise::draft::Draft> {
    seatwise::draft::Draft::from_preset(cfg, name, name)
}

/// Run the wizard on a draft in a terminal (or when asked), else write the draft as it is.
fn preset_session(cfg: &Config, d: seatwise::draft::Draft, interactive: bool) -> Result<i32> {
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let d = if terminal || interactive {
        let stdin = std::io::stdin();
        match seatwise::wizard::run(
            cfg,
            d,
            &mut stdin.lock(),
            &mut seatwise::output::Stdout::default(),
        )? {
            Some(d) => d,
            None => {
                outln!("nothing written");
                return Ok(1);
            }
        }
    } else {
        d
    };
    write_config(|file| d.save(cfg, file))?;
    outln!(
        "preset '{}' written; `seat group add <folder> --preset {}` gives it to folders",
        d.name,
        d.name
    );
    Ok(0)
}

/// `seat compact [seat|all] [value]`.
fn compact_cmd(seat: Option<String>, value: Option<String>) -> Result<i32> {
    use seatwise::compact;
    let cfg = Config::load()?;
    let shown = |cfg: &Config, s: &Seat| -> String {
        match compact::of(cfg, s) {
            Some(t) => {
                let from = if s.compact.is_some() {
                    "seat"
                } else {
                    "global"
                };
                format!("{} ({from})", compact::label(t))
            }
            None if s.agent != seatwise::config::Agent::Claude => "- (Codex)".into(),
            None => "not enforced".into(),
        }
    };
    match (seat, value) {
        (seat, None) => {
            let seats: Vec<&Seat> = match seat.as_deref() {
                None | Some("all") => cfg.seats.iter().collect(),
                Some(s) => vec![cfg.seat_named(s)?],
            };
            if let Some(g) = &cfg.compact {
                outln!(
                    "global   {}",
                    compact::label(compact::parse(&g.as_text())?.unwrap_or(0))
                );
            }
            for s in seats {
                outln!("{:<8} {}", s.name, shown(&cfg, s));
            }
            let tiers: Vec<String> = compact::TIERS
                .iter()
                .map(|(n, t, _)| format!("{n} {}", compact::tokens(*t)))
                .collect();
            outln!("tiers    {} (or a token count, or off)", tiers.join(", "));
            Ok(0)
        }
        (seat, Some(value)) => {
            compact::parse(&value)?; // refuse before writing
            let cfg = write_config(|file| {
                let off = value.eq_ignore_ascii_case("off");
                match seat.as_deref() {
                    None | Some("all") => {
                        file.set(&[], "compact", (!off).then(|| value.as_str().into()))?;
                    }
                    Some(s) => {
                        let name = cfg.seat_named(s)?.name.clone();
                        file.set_seat(&name, "compact", &value)?;
                    }
                }
                file.config()
            })?;
            let seats: Vec<&Seat> = match seat.as_deref() {
                None | Some("all") => cfg.seats.iter().collect(),
                Some(s) => vec![cfg.seat(s).expect("checked")],
            };
            for s in seats {
                let changed = compact::enforce(&cfg, s)?;
                let note = if changed.is_some() {
                    ", written to its settings.json"
                } else {
                    ""
                };
                outln!("seat '{}': compaction {}{note}", s.name, shown(&cfg, s));
            }
            Ok(0)
        }
    }
}

/// `seat sandbox [seat] [level]`.
fn sandbox_cmd(seat: Option<String>, level: Option<String>) -> Result<i32> {
    use seatwise::sandbox;
    let cfg = Config::load()?;
    let Some(level) = level else {
        let seats: Vec<&Seat> = match seat.as_deref() {
            None | Some("all") => cfg.seats.iter().collect(),
            Some(s) => vec![cfg.seat_named(s)?],
        };
        for s in seats {
            let pending = match sandbox::state(&cfg, s) {
                sandbox::State::Current => "",
                _ => " (not in its settings yet: its next start, or `seat doctor --fix`)",
            };
            outln!("{:<8} {}{pending}", s.name, sandbox::label(&cfg, s));
        }
        let levels: Vec<String> = sandbox::LEVELS
            .iter()
            .map(|l| format!("{} ({})", l.as_str(), l.what()))
            .collect();
        outln!("levels   {}, or off", levels.join(", "));
        return Ok(0);
    };
    if seatwise::privacy::agent() || std::env::var_os("SEATWISE_SEAT").is_some() {
        bail!(
            seatwise::error::UserError::new(
                "a seat's sandbox is set by a person, not from a session"
            )
            .resolution(
                "Run it in your own terminal; a session asks with the seatwise `request` tool"
            )
            .code(seatwise::error::Code::Refused)
        );
    }
    let Some(name) = seat.filter(|s| s != "all") else {
        bail!(seatwise::error::UserError::new(
            "name the seat: `seat sandbox <seat> <level>`"
        ));
    };
    let off = level.eq_ignore_ascii_case("off");
    let parsed = if off {
        None
    } else {
        Some(sandbox::parse(&level)?)
    };
    let name = cfg.seat_named(&name)?.name.clone();
    let exe = std::env::current_exe()?;
    let done = seatwise::intent::commit(
        &seatwise::intent::Intent::Sandbox {
            seat: name.clone(),
            level: parsed,
        },
        &seatwise::intent::Ctx {
            exe: &exe,
            config: &seatwise::paths::config_file(),
        },
    )?;
    let cfg = Config::load()?;
    let s = cfg.seat(&name).expect("checked");
    let mine = format!("seat '{name}': ");
    let note = if done
        .iter()
        .skip(1)
        .any(|n| n.starts_with(&mine) && n.contains("sandbox"))
    {
        ", written to its settings"
    } else {
        ""
    };
    outln!("seat '{name}': sandbox {}{note}", sandbox::label(&cfg, s));
    if let (Some(want), Some(e)) = (parsed, sandbox::of(&cfg, s))
        && e.level < want
    {
        outln!("  {} keeps it stricter than {}", e.from, want.as_str());
    }
    Ok(0)
}

fn main() -> ExitCode {
    // The command table and its generated completions recurse deep enough to overflow Windows' 1 MB main-thread
    // stack in debug builds; run on a thread with room.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(real_main)
        .map_or(ExitCode::from(1), |t| {
            t.join().unwrap_or(ExitCode::from(101))
        })
}

fn real_main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    // Test double: the integration tests copy this binary as `fake-claude` to see what `seat run` hands to Claude.
    if std::env::current_exe().is_ok_and(|p| {
        p.file_stem()
            .is_some_and(|s| s == "fake-claude" || s == "fake-codex")
    }) {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        println!("CFG={}", var("CLAUDE_CONFIG_DIR"));
        println!("CODEX={}", var("CODEX_HOME"));
        println!("SEAT={}", var("SEATWISE_SEAT"));
        println!("BROWSER={}", var("BROWSER"));
        println!("PRESET={}", var("SEATWISE_PRESET"));
        println!("BASE={}", var("ANTHROPIC_BASE_URL"));
        println!("DISKWARN={}", var("CLAUDE_CODE_WARN_DISK_FREE_GIB"));
        let ids = ["CLAUDE_CODE_ACCOUNT_UUID", "CLAUDE_CODE_USER_EMAIL"]
            .iter()
            .any(|k| std::env::var_os(k).is_some());
        println!("IDS={}", if ids { "set" } else { "none" });
        let key = std::env::var_os("ANTHROPIC_API_KEY").is_some();
        println!("KEY={}", if key { "set" } else { "none" });
        println!("HANDOFF={}", var("SEATWISE_HANDOFF"));
        let pwd = std::env::current_dir().unwrap_or_default();
        println!("PWD={}", pwd.display());
        println!("ARGS={}", argv[1..].join(" "));
        // An agent's answer, for tests that read one (`seat team init "<description>"`).
        if let Ok(a) = std::env::var("SEATWISE_FAKE_ANSWER") {
            println!("{a}");
        }
        // `claude mcp add-json --scope user <name> <json>` / `mcp remove` keep the servers in the state file, as
        // Claude Code does; `codex mcp add|remove` in config.toml.
        if argv
            .get(1..3)
            .is_some_and(|a| a == ["mcp", "add-json"] || a == ["mcp", "remove"])
        {
            let file = PathBuf::from(var("CLAUDE_CONFIG_DIR")).join(".claude.json");
            let mut state: serde_json::Value = std::fs::read(&file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            if !state["mcpServers"].is_object() {
                state["mcpServers"] = serde_json::json!({});
            }
            if argv[2] == "add-json" {
                let def: serde_json::Value = serde_json::from_str(&argv[6]).unwrap_or_default();
                state["mcpServers"][&argv[5]] = def;
            } else if let Some(m) = state["mcpServers"].as_object_mut() {
                m.remove(&argv[5]);
            }
            let _ = std::fs::write(file, state.to_string());
        }
        // `claude plugin install <id>` records the plugin the way Claude Code does.
        if argv.get(1..3).is_some_and(|a| a == ["plugin", "uninstall"]) {
            let file =
                PathBuf::from(var("CLAUDE_CONFIG_DIR")).join("plugins/installed_plugins.json");
            let _ = std::fs::write(file, "{\"plugins\": {}}");
        }
        if argv.get(1..3).is_some_and(|a| a == ["plugin", "install"]) {
            let dir = PathBuf::from(var("CLAUDE_CONFIG_DIR")).join("plugins");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(
                dir.join("installed_plugins.json"),
                format!(
                    "{{\"plugins\": {{\"{}\": [{{\"scope\": \"user\"}}]}}}}",
                    argv[3]
                ),
            );
        }
        return ExitCode::SUCCESS;
    }
    // Everything printed goes through seatwise::output, which redacts identifiers when output may reach an agent
    // (see privacy.rs). Commands that hand the terminal to the agent, a screen or the shell print as they are.
    // A panic message goes through it too.
    std::panic::set_hook(Box::new(|info| errln!("seat: {info}")));
    // Claude Code opens links as `$BROWSER <url>`.
    if argv.len() == 2 && (argv[1].starts_with("https://") || argv[1].starts_with("http://")) {
        seatwise::output::passthrough();
        return finish(link::open(&argv[1]).map(|()| 0));
    }
    if matches!(
        argv.get(1).map(String::as_str),
        Some("run" | "login" | "tui" | "shell-init" | "completions" | "url")
    ) || (argv.get(1).is_some_and(|a| a == "statusline")
        && !argv.iter().any(|a| a == "install" || a == "uninstall"))
    {
        seatwise::output::passthrough();
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // Without redaction clap prints its own (colored) help and errors.
        Err(e) if !seatwise::output::redacting() => e.exit(),
        Err(e) => {
            let text = e.render().to_string();
            if e.use_stderr() {
                err!("{text}");
            } else {
                out!("{text}");
            }
            return ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2));
        }
    };
    match cli.cmd {
        Cmd::Hook(h) => hook(h),
        cmd => finish(run(cmd)),
    }
}

fn finish(result: Result<i32>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            seatwise::runlog::line(&format!("error: {e:#}"));
            let (lines, code) = seatwise::error::render(&e);
            for line in lines {
                errln!("{line}");
            }
            if let Some(log) = seatwise::runlog::path() {
                errln!("  log: {}", seatwise::paths::contract(&log));
            }
            ExitCode::from(code)
        }
    }
}

/// Exit 2 blocks the prompt / tool call and shows the message; a warning is JSON on stdout.
/// Fails closed: an unreadable config blocks too (the hook is only installed when enforcement is on).
fn hook(h: HookCmd) -> ExitCode {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let (seat_name, prompt) = match h {
        HookCmd::Prompt { seat, .. } => (seat, true),
        HookCmd::Tool { seat, .. } => (seat, false),
        HookCmd::Log { seat } => {
            // Logging never blocks or changes a tool call: an unreadable input is skipped.
            if let Ok(input) = serde_json::from_str::<serde_json::Value>(&raw) {
                seatwise::oplog::record(&input, &seat);
            }
            return ExitCode::SUCCESS;
        }
        HookCmd::Handoff { id, event } => {
            handoff_hook(&id, event, &raw);
            return ExitCode::SUCCESS;
        }
    };
    let verdict = (|| -> Result<Verdict, String> {
        let cfg = Config::load().map_err(|e| format!("{e:#}"))?;
        let seat = cfg.seat(&seat_name).ok_or_else(|| {
            format!(
                "seat '{seat_name}' is not in {}",
                paths::config_file().display()
            )
        })?;
        let input: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| format!("unreadable hook input: {e}"))?;
        Ok(if prompt {
            guard::hook_prompt(&cfg, seat, &input)
        } else {
            guard::hook_tool(&cfg, seat, &input)
        })
    })()
    .unwrap_or_else(Verdict::Block);
    match verdict {
        Verdict::Allow => ExitCode::SUCCESS,
        Verdict::Warn(msg) => {
            seatwise::runlog::hook_event(&format!(
                "warn {} seat={seat_name}: {msg}",
                if prompt { "prompt" } else { "tool" }
            ));
            let msg = format!("seatwise: {msg}");
            let out = if prompt {
                serde_json::json!({ "systemMessage": msg })
            } else {
                // Ask the user before the tool call goes ahead.
                serde_json::json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "ask",
                    "permissionDecisionReason": msg,
                }})
            };
            outln!("{out}");
            ExitCode::SUCCESS
        }
        Verdict::Block(msg) => {
            seatwise::runlog::hook_event(&format!(
                "block {} seat={seat_name}: {msg}",
                if prompt { "prompt" } else { "tool" }
            ));
            errln!("seatwise: {msg}");
            ExitCode::from(2)
        }
    }
}

/// A handoff's hooks only keep its record: nothing here may hold up or stop the session.
fn handoff_hook(id: &str, event: HandoffEvent, raw: &str) {
    let event = match event {
        HandoffEvent::Start => seatwise::handoff::Event::Start,
        HandoffEvent::Stop => seatwise::handoff::Event::Stop,
        HandoffEvent::End => seatwise::handoff::Event::End,
    };
    let input = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
    match seatwise::handoff::hook(id, event, &input) {
        // Claude Code's input: the brief as added context (redacted when it was written, and again here).
        Ok(Some(out)) => outln!("{out}"),
        Ok(None) => {}
        Err(e) => seatwise::runlog::hook_event(&format!("handoff {id}: {e:#}")),
    }
}

/// The text of `--brief-file`; `-` is standard input.
fn read_brief(file: &std::path::Path) -> Result<String> {
    if file.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading the brief from standard input")?;
        return Ok(text);
    }
    std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))
}

/// Print the line that starts a handoff session, or open a terminal with it.
fn open_handoff(cfg: &Config, dir: &std::path::Path, words: &[String], print: bool) -> Result<()> {
    let line = seatwise::term::shell_line(dir, words);
    if print {
        outln!("{line}");
    } else {
        seatwise::term::open(cfg, dir, &line)?;
        outln!("opened a terminal in {}", paths::contract(dir));
    }
    Ok(())
}

fn list_sessions(cfg: &Config, seat: Option<&str>, json: bool) -> Result<()> {
    let (sessions, skipped) = seatwise::session::list(cfg, seat)?;
    for why in skipped {
        errln!("warning: not listed: {why}");
    }
    if json {
        let all: Vec<_> = sessions
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "seat": s.seat,
                    "folder": s.folder.as_ref().map(|f| f.display().to_string()),
                    "changed_at": s.changed,
                })
            })
            .collect();
        outln!(
            "{}",
            serde_json::json!({ "schema": seatwise::machine::SCHEMA, "sessions": all })
        );
        return Ok(());
    }
    if sessions.is_empty() {
        outln!("no sessions");
    }
    for s in sessions {
        let folder = match &s.folder {
            // One line each, whatever a transcript names.
            Some(f) => paths::contract(f).replace(char::is_control, "?"),
            None => "(folder unknown)".to_string(),
        };
        outln!(
            "{}  {:<12} {:>8}  {folder}",
            s.id,
            s.seat,
            seatwise::board::ago(s.changed)
        );
    }
    Ok(())
}

/// Say what `seat session move` did, and how to go on.
fn session_moved(m: &seatwise::session::Moved) {
    for why in &m.overridden {
        errln!("warning: moved anyway: {why}");
    }
    let line = format!(
        "copied session {} from seat '{}' to '{}' ({} files); the original stays",
        m.id, m.from, m.to, m.files
    );
    outln!("{line}");
    // Whatever `log_operations` says: a conversation that changed seats should be found again later.
    use seatwise::{oplog, runlog};
    runlog::operation(&oplog::note(&runlog::stamp(), &m.to, &line));
    let resume = format!("seat run {} -- --resume {}", m.to, m.id);
    match &m.cwd {
        Some(dir) => outln!("resume it in {}: {resume}", paths::contract(dir)),
        None => outln!("resume it in its folder: {resume}"),
    }
    outln!(
        "the first turn there sends the whole conversation again, with no cache to read it from; earlier thinking may \
         not carry over to another account"
    );
}

fn run_handoff(cmd: HandoffCmd, exe: &std::path::Path) -> Result<()> {
    use seatwise::handoff;
    let cfg = Config::load()?;
    // `[terminal] profile` is made of Claude Code settings.
    let profiles = |with: Vec<String>, agent: seatwise::config::Agent| {
        if with.is_empty() && agent == seatwise::config::Agent::Claude {
            cfg.terminal.profile.iter().cloned().collect()
        } else if with.is_empty() {
            Vec::new()
        } else {
            with
        }
    };
    let json = |value: serde_json::Value| -> Result<()> {
        outln!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    };
    let listed = |as_json: bool| -> Result<()> {
        let all = handoff::visible(&cfg)
            .into_iter()
            .map(handoff::refresh)
            .collect::<Result<Vec<_>>>()?;
        if as_json {
            let all: Vec<_> = all.iter().map(handoff::to_json).collect();
            return json(serde_json::json!({
                "schema": seatwise::machine::SCHEMA, "handoffs": all
            }));
        }
        if all.is_empty() {
            outln!("no handoffs");
        }
        for h in &all {
            outln!("{}", handoff::line(h));
        }
        Ok(())
    };
    let current = |id: &str| handoff::refresh(handoff::open_for(&cfg, id)?);
    match cmd {
        HandoffCmd::Start {
            goal,
            brief_file,
            worktree,
            seat,
            dir,
            with,
            print,
        } => {
            let brief = brief_file.as_deref().map(read_brief).transpose()?;
            let dir = match dir {
                Some(d) => d,
                None => std::env::var_os("CLAUDE_PROJECT_DIR")
                    .map(PathBuf::from)
                    .map_or_else(std::env::current_dir, Ok)?,
            };
            let (h, note) = handoff::start(
                &cfg,
                &handoff::Start {
                    seat: seat.as_deref(),
                    goal: &goal,
                    brief: brief.as_deref(),
                    worktree: worktree.map(|w| match w {
                        WorktreeArg::Auto => seatwise::config::Worktree::Auto,
                        WorktreeArg::Always => seatwise::config::Worktree::Always,
                        WorktreeArg::Never => seatwise::config::Worktree::Never,
                    }),
                    dir: &dir,
                },
            )?;
            // Notes go to standard error: with --print, standard output is the command and the id.
            errln!(
                "handoff {} on seat {} (brief: {})",
                h.meta.id,
                h.meta.seat,
                paths::contract(&handoff::brief_file(&h.meta.id))
            );
            if let Some(note) = note {
                errln!("{note}");
            }
            let words = seatwise::term::handoff_words(
                exe,
                &h.meta.seat,
                &profiles(with, h.meta.agent),
                &h.meta.id,
                &handoff::agent_args(&h),
            );
            open_handoff(&cfg, &h.meta.project, &words, print)
        }
        HandoffCmd::Show { id } => {
            out!("{}", handoff::show(&current(&id)?));
            Ok(())
        }
        HandoffCmd::Status { id: None, json } => listed(json),
        HandoffCmd::List { json } => listed(json),
        HandoffCmd::Status {
            id: Some(id),
            json: as_json,
        } => {
            let h = current(&id)?;
            if as_json {
                json(serde_json::json!({
                    "schema": seatwise::machine::SCHEMA, "handoff": handoff::to_json(&h)
                }))
            } else {
                out!("{}", handoff::status_text(&h));
                Ok(())
            }
        }
        HandoffCmd::Watch { id, interval } => {
            let mut seen = None;
            let mut calls: Vec<String> = Vec::new();
            loop {
                let h = current(&id)?;
                let titles = handoff::titles(&id);
                for t in titles.iter().filter(|t| !calls.contains(t)) {
                    outln!("  {t}");
                }
                calls = titles;
                let now = (h.status.state, h.status.turns);
                if seen != Some(now) {
                    seen = Some(now);
                    outln!(
                        "{}  {}  turns {}  {}",
                        h.meta.id,
                        h.status.state.label(),
                        h.status.turns,
                        h.status.head
                    );
                }
                if h.status.state.ended() {
                    outln!("summary: `seat handoff show {id}`");
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_secs(interval.max(1)));
            }
        }
        HandoffCmd::Reply {
            id,
            message,
            brief_file,
            with,
            print,
        } => {
            let h = current(&id)?;
            let text = match (message, brief_file) {
                (Some(m), _) => m,
                (None, Some(f)) => read_brief(&f)?,
                (None, None) => bail!("say what to add: a message, or --brief-file"),
            };
            let file = handoff::reply(&h, &text)?;
            if handoff::live(&h) {
                outln!(
                    "the session still runs: send it (SendMessage to \"{id}\", or type it there):\n\
                     Read {} and continue the handoff.",
                    file.display()
                );
                return Ok(());
            }
            let words = seatwise::term::handoff_words(
                exe,
                &h.meta.seat,
                &profiles(with, h.meta.agent),
                &id,
                &handoff::resume_args(&h, &file),
            );
            open_handoff(&cfg, &handoff::work_dir(&h), &words, print)
        }
        HandoffCmd::Close {
            id,
            remove_worktree,
        } => {
            for l in handoff::close(current(&id)?, remove_worktree)? {
                outln!("{l}");
            }
            Ok(())
        }
    }
}

fn pick_seats<'a>(cfg: &'a Config, names: &[String]) -> Result<Vec<&'a Seat>> {
    if names.is_empty() {
        return Ok(cfg.seats.iter().collect());
    }
    names.iter().map(|s| cfg.seat_named(s)).collect()
}

/// The seat for a folder: its owner, else the session's seat, else default_seat.
fn seat_here<'a>(cfg: &'a Config, dir: &std::path::Path) -> Option<&'a Seat> {
    match folders::owner_of(cfg, dir) {
        Some(Owner::Seat(s)) => cfg.seat(s),
        _ => link::current_seat(cfg)
            .or_else(|| cfg.default_seat.as_deref().and_then(|d| cfg.seat(d))),
    }
}

/// `seat enable/disable <target>`.
fn toggle(target: &str, on: bool) -> Result<String> {
    let cfg = Config::load()?;
    let (kind, name) = match target.split_once(':') {
        Some((k, n)) => (Some(k), n),
        None => (None, target),
    };
    let mut kinds = Vec::new();
    if kind.is_none_or(|k| k == "seat") && cfg.seat(name).is_some() {
        kinds.push("seat");
    }
    if kind.is_none_or(|k| k == "agent") && (name == "claude" || name == "codex") {
        kinds.push("agent");
    }
    if kind.is_none_or(|k| k == "preset") && seatwise::preset::get(&cfg, name).is_some() {
        kinds.push("preset");
    }
    if kind.is_none_or(|k| k == "group") && cfg.groups.iter().any(|g| g.name == name) {
        kinds.push("group");
    }
    if kind.is_none() && name == "sentinel" {
        kinds.push("sentinel");
    }
    if kind.is_none_or(|k| k == "command") && cfg.commands.contains_key(name) {
        kinds.push("command");
    }
    let kind = match kinds.as_slice() {
        [k] => *k,
        [] => bail!(
            "nothing named '{target}': use a seat, agent:claude|codex, preset:<name>, group:<name>, command:<name> or sentinel"
        ),
        many => bail!(
            "'{name}' is a {}; say which, e.g. {}:{name}",
            many.join(" and a "),
            many[0]
        ),
    };
    write_config(|file| {
        let default_on = |on: bool| (!on).then(|| toml_edit::Value::from(false));
        match kind {
            "seat" => file.set_seat_enabled(&cfg.seat(name).expect("checked").name, on)?,
            "agent" => file.set(&["agents"], name, default_on(on))?,
            "preset" => file.set_preset_enabled(&cfg, name, on)?,
            "group" => file.set_group(name, "enabled", default_on(on))?,
            "command" => file.set(&["command", name], "enabled", default_on(on))?,
            _ => file.set(&["sentinel"], "enabled", Some(on.into()))?,
        }
        Ok(())
    })?;
    let state = if on { "enabled" } else { "disabled" };
    Ok(if kind == "sentinel" {
        format!("sentinel {state}")
    } else {
        format!("{kind} '{name}' {state}")
    })
}

/// The commands that start a seat, as a new shell gets them.
fn command_names(cfg: &Config, seat: &str) -> Vec<String> {
    shell::commands(cfg)
        .into_iter()
        .filter(|c| c.enabled && c.seat == seat)
        .map(|c| c.name)
        .collect()
}

/// How this shell picks up a change to the commands (new shells read `seat shell-init` themselves).
fn reload_hint() -> String {
    let sh = std::env::var("SHELL").unwrap_or_default();
    let line = if sh.ends_with("fish") {
        "seat shell-init fish | source"
    } else if sh.ends_with("bash") {
        "eval \"$(seat shell-init bash)\""
    } else if cfg!(windows) && sh.is_empty() {
        "seat shell-init powershell | Out-String | Invoke-Expression"
    } else {
        "eval \"$(seat shell-init zsh)\""
    };
    format!("new shells have them; in this one: {line}")
}

fn on_off(value: &str) -> Result<bool> {
    match value {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        v => bail!(seatwise::error::UserError::new(format!(
            "'{v}' is not on or off"
        ))),
    }
}

fn command_cmd(cmd: CommandCmd, json_flag: bool) -> Result<i32> {
    let cfg = Config::load()?;
    match cmd {
        CommandCmd::List { json } => {
            let all = shell::commands(&cfg);
            if json || json_flag {
                outln!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"schema": 1, "commands": all})
                    )?
                );
                return Ok(0);
            }
            if all.is_empty() {
                outln!(
                    "no commands: `seat add <name>` adds a seat, `seat command add` one of your own"
                );
                return Ok(0);
            }
            let mut rows = vec![["COMMAND", "ON", "FROM", "RUNS"].map(String::from).to_vec()];
            for c in &all {
                let from = match c.source {
                    shell::Source::Claude => "shell.override_claude",
                    shell::Source::Seat => "seat",
                    shell::Source::Alias => "alias",
                    shell::Source::Desktop => "desktop",
                    shell::Source::Custom => "yours",
                };
                let mut runs = format!("seat {}", c.argv().join(" "));
                if let Some(d) = &c.description {
                    runs += &format!("  ({d})");
                }
                rows.push(vec![
                    c.name.clone(),
                    if c.enabled { "on" } else { "off" }.into(),
                    from.into(),
                    runs,
                ]);
            }
            out!("{}", seatwise::status::table(&rows));
            outln!(
                "seat command add <name> <seat> adds one; [shell] and [command.*] in the config: docs/commands.md"
            );
            Ok(0)
        }
        CommandCmd::Add {
            name,
            seat,
            with,
            home,
            desktop,
            description,
            replace,
            args,
        } => {
            if cfg.commands.contains_key(&name) && !replace {
                bail!(
                    seatwise::error::UserError::new(format!("you already have a command '{name}'"))
                        .resolution("Pass --replace to change it")
                );
            }
            let seat = match seat.as_str() {
                "auto" => seat,
                s => cfg.seat_named(s)?.name.clone(),
            };
            let replaces = shell::commands(&cfg)
                .into_iter()
                .find(|c| c.name == name && c.source != shell::Source::Custom);
            let cfg = write_config(|file| {
                file.set_command(
                    &name,
                    &seatwise::config::CommandDef {
                        seat,
                        with,
                        home,
                        args,
                        desktop,
                        description,
                        enabled: true,
                    },
                )?;
                file.config()
            })?;
            let c = shell::commands(&cfg)
                .into_iter()
                .find(|c| c.name == name)
                .expect("just added");
            outln!("{name}: seat {}", c.argv().join(" "));
            if let Some(r) = replaces {
                outln!(
                    "it replaces the generated {name}, which ran: seat {}",
                    r.argv().join(" ")
                );
            }
            if !c.enabled {
                outln!("it is off while its seat is off, or (for --desktop) on anything but macOS");
            }
            outln!("{}", reload_hint());
            Ok(0)
        }
        CommandCmd::Remove { name } => {
            write_config(|file| {
                if !file.remove_command(&name) {
                    let generated = shell::commands(&cfg).into_iter().any(|c| c.name == name);
                    bail!(seatwise::error::UserError::new(if generated {
                    format!("'{name}' is a generated command, not one of yours")
                } else {
                    format!("no command '{name}' of yours")
                })
                .resolution(if generated {
                    "Switch it off with `seat command seat <seat> off`, or `seat command set aliases off`"
                } else {
                    "seat command list shows them"
                }));
                }
                Ok(())
            })?;
            outln!("command '{name}' removed ({})", reload_hint());
            Ok(0)
        }
        CommandCmd::Set { option, value } => {
            let (key, v): (&str, toml_edit::Value) = match option.as_str() {
                "prefix" | "codex-prefix" | "desktop-prefix" => {
                    (&option, value.as_str().into())
                }
                "seats" | "aliases" | "desktop" => (&option, on_off(&value)?.into()),
                "claude" | "override-claude" => ("override_claude", on_off(&value)?.into()),
                o => bail!(
                    seatwise::error::UserError::new(format!("no command option '{o}'")).resolution(
                        "Use prefix, codex-prefix, desktop-prefix, seats, aliases, desktop or claude"
                    )
                ),
            };
            let key = key.replace('-', "_");
            let default = toml::Value::try_from(seatwise::config::ShellOptions::default())?;
            let is_default = default
                .get(&key)
                .is_some_and(|d| d.to_string() == v.to_string().trim());
            write_config(|file| file.set(&["shell"], &key, (!is_default).then_some(v)))?;
            outln!("shell.{key} = {value} ({})", reload_hint());
            Ok(0)
        }
        CommandCmd::Seat { seat, state } => {
            let on = on_off(&state)?;
            let name = cfg.seat_named(&seat)?.name.clone();
            write_config(|file| {
                file.set_seat_value(&name, "commands", (!on).then(|| false.into()))
            })?;
            outln!(
                "seat '{name}': its commands are {} ({})",
                if on { "on" } else { "off" },
                reload_hint()
            );
            Ok(0)
        }
    }
}

fn ask(question: &str) -> Result<String> {
    err!("{question} ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn here_or(path: Option<PathBuf>) -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    Ok(folders::normalize(
        &path.unwrap_or_else(|| cwd.clone()),
        &cwd,
    ))
}

/// Pin `seat` to the account it is signed into. Returns a description of what was pinned.
fn pin(seat: &Seat) -> Result<String> {
    let account = claude::read_account(seat).with_context(|| {
        format!(
            "seat '{}' is not signed in (`seat login {}`)",
            seat.name, seat.name
        )
    })?;
    let plan = Plan::of(&account);
    write_config(|file| {
        file.pin(
            &seat.name,
            account.org_uuid.as_deref(),
            account.org_name.as_deref(),
            account.email.as_deref(),
            plan.as_ref().map(Plan::key).as_deref(),
        )?;
        Ok(())
    })?;
    Ok(format!(
        "seat '{}' pinned to {} in {}",
        seat.name,
        [
            account.email,
            account.org_name.or(account.org_uuid),
            plan.map(|p| p.label()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", "),
        paths::config_file().display()
    ))
}

/// After a login: suggest the usage profile that fits the seat's plan, and apply it if the user agrees.
fn offer_profile(cfg: &Config, seat: &Seat) -> Result<()> {
    if seat.agent != seatwise::config::Agent::Claude {
        return Ok(());
    }
    let Some(plan) = claude::read_account(seat).as_ref().and_then(Plan::of) else {
        return Ok(());
    };
    let s = plan::suggest(&plan, None);
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !terminal {
        outln!(
            "suggested usage profile: {} ({}); apply with `seat profile {} {}`",
            s.profile,
            s.why,
            seat.name,
            s.profile
        );
        return Ok(());
    }
    out!(
        "Apply the '{}' usage profile to seat '{}' ({})? [y/N] ",
        s.profile,
        seat.name,
        s.why
    );
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if answer.trim().eq_ignore_ascii_case("y") {
        plan::apply(cfg, seat, &s.profile)?;
        write_config(|file| file.set_seat(&seat.name, "profile", &s.profile))?;
        outln!("profile '{}' applied", s.profile);
    }
    Ok(())
}

fn schedule_out(
    s: &seatwise::sentinel::Schedule,
    dry_run: bool,
    install: bool,
    every: &str,
) -> Result<i32> {
    if dry_run {
        for (path, text) in &s.files {
            if text.is_empty() {
                outln!("remove {}", path.display());
            } else {
                outln!("write {}:\n{text}", path.display());
            }
        }
        for c in &s.commands {
            outln!("run: {}", c.join(" "));
        }
        return Ok(0);
    }
    seatwise::sentinel::carry_out(s, install)?;
    if install {
        outln!("sentinel scheduled every {every}; findings show as notifications");
    } else {
        outln!("sentinel schedule removed");
    }
    Ok(0)
}

fn run(cmd: Cmd) -> Result<i32> {
    let exe = std::env::current_exe()?;
    match cmd {
        Cmd::Run {
            with,
            home,
            handoff,
            seat,
            args,
        } => launch::run(
            &Config::load()?,
            &seat,
            &launch::RunOptions {
                with,
                home,
                handoff,
            },
            &args,
        ),
        Cmd::Handoff(cmd) => {
            run_handoff(cmd, &exe)?;
            Ok(0)
        }
        Cmd::Session(SessionCmd::Move {
            session,
            to,
            from,
            force,
        }) => {
            by_a_person("moving a session to another seat")?;
            let cfg = Config::load()?;
            let moved = seatwise::session::move_to(&cfg, &session, from.as_deref(), &to, force)?;
            session_moved(&moved);
            Ok(0)
        }
        Cmd::Sessions { seat, json } => {
            by_a_person("listing the sessions of the seats")?;
            list_sessions(&Config::load()?, seat.as_deref(), json)?;
            Ok(0)
        }
        Cmd::Desktop {
            seat,
            own_folder,
            quit,
            restart,
            update,
            yes,
            timeout,
        } => {
            let cfg = Config::load()?;
            if update {
                // From a session inside the app, quitting it would end this command with every window closed.
                if yes {
                    by_a_person("quitting and restarting the desktop apps")?;
                }
                seatwise::desktop::update(
                    &cfg,
                    &mut seatwise::desktop::Local {
                        cfg: &cfg,
                        exe: &exe,
                    },
                    yes,
                    std::time::Duration::from_secs(timeout.saturating_mul(60)),
                    &mut |line| outln!("{line}"),
                )?;
                return Ok(0);
            }
            let lines = match seat {
                None => seatwise::desktop::status(&cfg, &exe),
                Some(s) => {
                    let seat = cfg.seat_named(&s)?;
                    if own_folder {
                        seatwise::desktop::own_folder(&cfg, seat)?
                    } else if quit {
                        seatwise::desktop::quit(&cfg, seat)?
                    } else if restart {
                        seatwise::desktop::restart(&cfg, seat, &exe)?
                    } else {
                        seatwise::desktop::open(&cfg, seat, &exe)?
                    }
                }
            };
            for l in lines {
                outln!("{l}");
            }
            Ok(0)
        }
        Cmd::Term {
            seat,
            with,
            home,
            dir,
            print,
            args,
        } => {
            let cfg = Config::load()?;
            let seat = match seat {
                Some(s) => cfg.seat_named(&s)?.name.clone(),
                None => {
                    link::current_seat(&cfg).map_or_else(|| "auto".to_string(), |s| s.name.clone())
                }
            };
            let dir = match dir {
                Some(d) => d,
                None => std::env::var_os("CLAUDE_PROJECT_DIR")
                    .map(PathBuf::from)
                    .map_or_else(std::env::current_dir, Ok)?,
            };
            let dir = folders::normalize(&dir, &std::env::current_dir()?);
            let with = if with.is_empty() {
                cfg.terminal.profile.iter().cloned().collect()
            } else {
                with
            };
            let words = seatwise::term::run_words(&exe, &seat, &with, home, &args);
            let line = seatwise::term::shell_line(&dir, &words);
            if print {
                outln!("{line}");
                return Ok(0);
            }
            seatwise::term::open(&cfg, &dir, &line)?;
            let with_note = if with.is_empty() {
                String::new()
            } else {
                format!(" with {}", with.join(", "))
            };
            outln!(
                "opened a terminal: seat {seat}{with_note}, in {}",
                dir.display()
            );
            Ok(0)
        }
        Cmd::Home(HomeCmd::Init { seat, path }) => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?.clone();
            let dir = match path {
                Some(p) => here_or(Some(p))?,
                None => seat
                    .home()
                    .unwrap_or_else(|| seatwise::home::default_path(&seat)),
            };
            if let Some(Owner::Seat(other)) = folders::owner_of(&cfg, &dir)
                && other != seat.name
            {
                bail!("{} belongs to seat '{other}'", dir.display());
            }
            let made = seatwise::home::scaffold(&seat, &dir)?;
            let cfg = write_config(|file| {
                file.set_seat(&seat.name, "home", &paths::contract(&dir))?;
                file.link(&dir, &seat.name);
                file.config()
            })?;
            let seat = cfg.seat(&seat.name).expect("still there");
            let agents = seatwise::home::sync(&cfg, seat)?;
            if made.is_empty() {
                outln!(
                    "home repo of seat '{}': {} (adopted)",
                    seat.name,
                    dir.display()
                );
            } else {
                outln!(
                    "home repo of seat '{}': {} (created {})",
                    seat.name,
                    dir.display(),
                    made.join(", ")
                );
            }
            outln!("pointers written to {}", agents.display());
            outln!("start there: seat run --home {}", seat.name);
            Ok(0)
        }
        Cmd::Home(HomeCmd::Sync { seats }) => {
            let cfg = Config::load()?;
            let chosen: Vec<&Seat> = if seats.is_empty() {
                cfg.seats.iter().filter(|s| s.home.is_some()).collect()
            } else {
                pick_seats(&cfg, &seats)?
            };
            for seat in chosen {
                let f = seatwise::home::sync(&cfg, seat)?;
                outln!(
                    "seat '{}': {} repo(s) listed in {}",
                    seat.name,
                    seatwise::home::repos(&cfg, seat).len(),
                    f.display()
                );
            }
            Ok(0)
        }
        Cmd::Skills(SkillsCmd::Install { seats }) => {
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                let done = seatwise::skills::install(&cfg, seat, &exe)?;
                outln!(
                    "seat '{}': skills installed in {}{}",
                    seat.name,
                    paths::contract(&done.dir),
                    seatwise::hybrid::install_note(&done)
                );
                if seat.agent == seatwise::config::Agent::Claude {
                    outln!(
                        "  {} (/reload-plugins in a running session)",
                        seatwise::skills::SKILLS
                            .iter()
                            .map(|(n, _)| seatwise::skills::invocation(seat.agent, n))
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
            }
            Ok(0)
        }
        Cmd::Skills(SkillsCmd::Show { name }) => {
            let name = name
                .trim_start_matches('/')
                .trim_start_matches("seatwise:")
                .trim_start_matches("seat-");
            let (n, text) = seatwise::skills::SKILLS
                .iter()
                .find(|(n, _)| *n == name)
                .with_context(|| {
                    format!("unknown skill '{name}' (hybrid, terminal, status, home, handoff)")
                })?;
            out!(
                "{}",
                seatwise::skills::render(seatwise::config::Agent::Claude, n, text, &exe)
            );
            Ok(0)
        }
        Cmd::Init { print, force } => {
            let found = init::discover();
            if found.is_empty() {
                bail!(
                    "no Claude Code config folders found in your home folder; `seat add <name>` starts one"
                );
            }
            let proposal = init::propose(&found);
            let target = paths::config_file();
            if print || (target.exists() && !force) {
                out!("{proposal}");
                if !print {
                    errln!(
                        "seat: {} already exists; this is the proposal (--force replaces it)",
                        target.display()
                    );
                }
                return Ok(0);
            }
            let cfg = Config::parse(&proposal)?;
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&target, proposal)?;
            outln!("wrote {}", target.display());
            out!("{}", status::list(&cfg, &exe));
            outln!(
                "next: review it, choose enforcement (\"warn\" recommended), then `seat doctor`"
            );
            Ok(0)
        }
        Cmd::Add {
            name,
            config_dir,
            aliases,
            from,
            agent,
        } => {
            let agent = match agent.as_str() {
                "claude" => seatwise::config::Agent::Claude,
                "codex" => seatwise::config::Agent::Codex,
                a => bail!("unknown agent '{a}' (claude or codex)"),
            };
            let dir = config_dir.unwrap_or_else(|| format!("~/{}-{name}", agent.default_dir()));
            let (cfg, source) = write_config(|file| {
                file.add_seat(&name, &dir, &aliases)?;
                if agent != seatwise::config::Agent::Claude {
                    file.set_seat(&name, "agent", agent.as_str())?;
                }
                let cfg = file.config()?;
                let source = match &from {
                    Some(f) => Some(cfg.seat_named(f)?.clone()),
                    None => None,
                };
                Ok((cfg, source))
            })?;
            let seat = cfg.seat(&name).expect("just added");
            let existed = seat.config_dir().is_dir();
            std::fs::create_dir_all(seat.config_dir())?;
            outln!(
                "seat '{name}' added ({} {})",
                if existed { "adopted" } else { "created" },
                seat.config_dir().display()
            );
            if let Some(src) = source {
                let copied = share::copy_setup(&src, seat)?;
                outln!("copied from '{}': {}", src.name, copied.join(", "));
            }
            if claude::install_hooks(&cfg, seat, &exe)? {
                outln!(
                    "hooks installed (enforcement: {})",
                    cfg.enforcement_of(seat).as_str()
                );
            }
            match seatwise::skills::install(&cfg, seat, &exe) {
                Ok(done) => outln!(
                    "skills installed in {}{}",
                    paths::contract(&done.dir),
                    seatwise::hybrid::install_note(&done)
                ),
                Err(e) => {
                    outln!("skills not installed ({e:#}): `seat skills install {name}` tries again")
                }
            }
            let names = command_names(&cfg, &seat.name);
            if !names.is_empty() {
                outln!("commands: {} ({})", names.join(", "), reload_hint());
            }
            if claude::read_account(seat).is_none() {
                outln!("next: `seat login {name}`, then `seat link {name}` in its project folders");
            }
            Ok(0)
        }
        Cmd::Remove {
            seat,
            purge,
            yes,
            dry_run,
        } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?.clone();
            let plan = seatwise::remove::plan(&cfg, &seat);
            for line in plan.lines(purge) {
                outln!("{line}");
            }
            if dry_run {
                return Ok(0);
            }
            by_a_person("removing a seat")?;
            if purge {
                seatwise::remove::check_purge(&plan)?;
            }
            let busy = seatwise::remove::in_use(&cfg, &seat);
            if !busy.is_empty() {
                bail!(
                    seatwise::error::UserError::new(format!(
                        "seat '{}' is in use: {}",
                        seat.name,
                        busy.join(", ")
                    ))
                    .resolution("Quit them, then remove it")
                );
            }
            if !yes {
                if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
                    bail!(
                        seatwise::error::UserError::new("nothing removed")
                            .resolution("Pass --yes to remove it")
                    );
                }
                let q = if purge && !plan.default_location {
                    "Remove it and delete its folder? [y/N]"
                } else {
                    "Remove it? [y/N]"
                };
                if !matches!(ask(q)?.as_str(), "y" | "Y" | "yes") {
                    outln!("nothing removed");
                    return Ok(0);
                }
            }
            write_config(|file| plan.apply(file))?;
            outln!("seat '{}' removed", seat.name);
            if purge {
                for note in seatwise::remove::purge(&plan, &seat)? {
                    outln!("{note}");
                }
            }
            if !plan.commands.is_empty() {
                outln!("its commands are gone from new shells ({})", reload_hint());
            }
            Ok(0)
        }
        Cmd::Clean {
            apply,
            orphans,
            stale,
            yes,
            keychain,
            json,
        } => {
            let cfg = Config::load()?;
            if keychain {
                let logins = seatwise::clean::keychain(&cfg)?;
                if json {
                    outln!(
                        "{}",
                        serde_json::to_string_pretty(
                            &serde_json::json!({"schema": seatwise::machine::SCHEMA, "logins": logins})
                        )?
                    );
                } else if logins.is_empty() {
                    outln!("no Claude Code login items in the keychain");
                } else {
                    for login in logins {
                        outln!("{}", login.line());
                    }
                }
                return Ok(0);
            }
            let report = seatwise::clean::report(&cfg);
            if json {
                outln!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(0);
            }
            if !apply {
                for line in report.lines() {
                    outln!("{line}");
                }
                return Ok(0);
            }
            by_a_person("cleaning up")?;
            let chosen = report.chosen(orphans, stale);
            if chosen.is_empty() {
                outln!("nothing to move");
                return Ok(0);
            }
            outln!("To the trash:");
            for item in &chosen {
                outln!("{}", item.line());
            }
            if !yes && !confirmed("Move these to the trash?", "Pass --yes to move them")? {
                outln!("nothing done");
                return Ok(0);
            }
            // What was in use may have changed while the question waited.
            let now = seatwise::clean::report(&cfg);
            let still = now.chosen(orphans, stale);
            let chosen: Vec<_> = chosen
                .into_iter()
                .filter(|i| still.iter().any(|s| s.path == i.path))
                .collect();
            let mut failed = 0;
            for item in &chosen {
                if let Err(e) = seatwise::clean::trash(&item.path) {
                    errln!("{}: {e:#}", seatwise::paths::contract(&item.path));
                    failed += 1;
                }
            }
            outln!(
                "moved {} to the trash; empty it to free the space",
                chosen.len() - failed
            );
            Ok(i32::from(failed > 0))
        }
        Cmd::Login { seat } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            let code = launch::login(seat)?;
            if code == 0
                && seat.org_uuid.is_none()
                && seat.email.is_none()
                && let Ok(msg) = pin(seat)
            {
                outln!("{msg}");
            }
            if code == 0 && seat.profile.is_none() {
                offer_profile(&cfg, seat)?;
            }
            Ok(code)
        }
        Cmd::Pin { seat } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            outln!("{}", pin(seat)?);
            Ok(0)
        }
        Cmd::Profile {
            seat: seat_name,
            name: Some(name),
            ..
        } if seatwise::compact::tier(&name).is_some()
            && !Config::load()?.profiles.contains_key(&name) =>
        {
            // A compaction tier is enforced on the seat, next to its usage profile, not instead of it.
            compact_cmd(Some(seat_name), Some(name))
        }
        Cmd::Compact { seat, value } => compact_cmd(seat, value),
        Cmd::Sandbox { seat, level } => sandbox_cmd(seat, level),
        Cmd::Profile { seat, name, usage } => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            match name {
                Some(name) => {
                    plan::apply(&cfg, seat, &name)?;
                    write_config(|file| file.set_seat(&seat.name, "profile", &name))?;
                    outln!(
                        "seat '{}': profile '{name}' applied to {}",
                        seat.name,
                        seat.config_dir().join("settings.json").display()
                    );
                }
                None => {
                    let account = claude::read_account(seat)
                        .with_context(|| format!("seat '{}' is not signed in", seat.name))?;
                    let plan = Plan::of(&account).with_context(|| {
                        format!("seat '{}': the account file names no plan", seat.name)
                    })?;
                    let live = if usage {
                        Some(usage::fetch(seat)?)
                    } else {
                        None
                    };
                    outln!("seat '{}': {} plan", seat.name, plan.label());
                    if seat.agent != seatwise::config::Agent::Claude {
                        outln!(
                            "  usage profiles are Claude Code settings; Codex has its own in config.toml"
                        );
                        return Ok(0);
                    }
                    let s = plan::suggest(&plan, live.as_ref());
                    if account.extra_usage {
                        outln!("  extra usage is on: use beyond the plan is billed");
                    }
                    if let Some(u) = &live {
                        for line in usage::render(u, usage::now()) {
                            outln!("  {line}");
                        }
                    }
                    outln!(
                        "  current profile: {}",
                        seat.profile.as_deref().unwrap_or("none")
                    );
                    outln!("  suggested: {} ({})", s.profile, s.why);
                    outln!("profiles:");
                    for (n, d) in plan::all(&cfg) {
                        outln!("  {n:<9} {d}");
                    }
                    outln!("apply: seat profile {} {}", seat.name, s.profile);
                }
            }
            Ok(0)
        }
        Cmd::Usage { seats, history } => {
            let cfg = Config::load()?;
            if history {
                return seatwise::history::show(&pick_seats(&cfg, &seats)?);
            }
            let mut failed = false;
            let mut read = std::collections::BTreeMap::new();
            for seat in pick_seats(&cfg, &seats)? {
                match usage::fetch(seat) {
                    Ok(u) if u.windows.is_empty() => outln!("{}: no limits reported", seat.name),
                    Ok(u) => {
                        outln!("{}", seat.name);
                        for line in usage::render(&u, usage::now()) {
                            outln!("  {line}");
                        }
                        if cfg.headroom.hint {
                            seatwise::headroom::remember(seat, &u);
                        }
                        read.insert(seat.name.clone(), u);
                    }
                    Err(e) => {
                        failed = true;
                        outln!("{}: {e:#}", seat.name);
                    }
                }
            }
            // Who else could do work in this folder, for each seat near its limit. Another seat's login is only read
            // with `[headroom] hint = true`; without it, only what this call or a recent one already read is used.
            let cwd = std::env::current_dir()?;
            let near: Vec<_> = pick_seats(&cfg, &seats)?
                .into_iter()
                .filter(|s| read.contains_key(&s.name))
                .collect();
            for seat in near {
                let hint = seatwise::headroom::for_folder(&cfg, seat, &cwd, &mut |s| {
                    if !read.contains_key(&s.name) {
                        let u = if cfg.headroom.hint {
                            usage::fetch(s).ok()?
                        } else {
                            seatwise::headroom::reading(s, seatwise::headroom::Source::Remembered)?
                        };
                        read.insert(s.name.clone(), u);
                    }
                    read.get(&s.name).cloned()
                });
                if let Some(hint) = hint {
                    outln!("{hint}");
                }
            }
            Ok(i32::from(failed))
        }
        Cmd::Import {
            what: ImportCmd::Projects { file },
        } => run(Cmd::Link {
            owner: None,
            path: None,
            from: Some(file),
        }),
        Cmd::Link {
            from: Some(file), ..
        } => {
            let cfg = Config::load()?;
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let mut entries = Vec::new();
            let mut errors = Vec::new();
            for (n, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((owner, path)) = line.split_once(char::is_whitespace) else {
                    errors.push(format!("line {}: expected `<owner> <path>`", n + 1));
                    continue;
                };
                let owner = match owner {
                    seatwise::config::ANY | seatwise::config::NONE => owner.to_string(),
                    s => match cfg.seat(s) {
                        Some(seat) => seat.name.clone(),
                        None => {
                            errors.push(format!("line {}: unknown seat '{s}'", n + 1));
                            continue;
                        }
                    },
                };
                let path = seatwise::paths::expand(path.trim());
                if !path.is_absolute() {
                    errors.push(format!(
                        "line {}: {} is not an absolute path (or ~/...)",
                        n + 1,
                        path.display()
                    ));
                    continue;
                }
                entries.push((owner, path));
            }
            if !errors.is_empty() {
                bail!("nothing written:\n  {}", errors.join("\n  "));
            }
            write_config(|file| {
                for (owner, path) in &entries {
                    file.link(path, owner);
                }
                Ok(())
            })?;
            for (owner, path) in &entries {
                outln!("{}: {owner}", path.display());
            }
            Ok(0)
        }
        Cmd::Link { owner, path, .. } => {
            let cfg = Config::load()?;
            let owner = owner.expect("required without --from");
            let owner = match owner.as_str() {
                seatwise::config::ANY | seatwise::config::NONE => owner,
                s => cfg
                    .seat_named(s)
                    .map_err(|e| {
                        seatwise::error::UserError::not_found(format!(
                            "{e}; or use \"any\" / \"none\""
                        ))
                    })?
                    .name
                    .clone(),
            };
            let path = here_or(path)?;
            write_config(|file| {
                file.link(&path, &owner);
                Ok(())
            })?;
            outln!("{}: {owner}", path.display());
            Ok(0)
        }
        Cmd::Unlink { missing: true, .. } => {
            let removed = write_config(|file| Ok(file.unlink_missing()))?;
            if removed.is_empty() {
                outln!("every folder entry exists");
            }
            for p in removed {
                outln!("{p}: entry removed (folder doesn't exist)");
            }
            Ok(0)
        }
        Cmd::Unlink { path, .. } => {
            let path = here_or(path)?;
            write_config(|file| {
                if !file.unlink(&path) {
                    bail!(
                        "{} has no entry of its own (see `seat owner`)",
                        path.display()
                    );
                }
                Ok(())
            })?;
            outln!("{}: entry removed", path.display());
            Ok(0)
        }
        Cmd::Owner { path, json } => {
            let cfg = Config::load()?;
            let p = here_or(path)?;
            if json {
                outln!("{}", seatwise::machine::owner(&cfg, &p));
                return Ok(0);
            }
            let owner = match folders::owner_of(&cfg, &p) {
                Some(Owner::Seat(s)) => s.to_string(),
                Some(Owner::Any) => "any (shared start folder)".into(),
                Some(Owner::Nobody) => "none (closed to every seat)".into(),
                None => "unassigned".into(),
            };
            outln!("{}: {owner}", p.display());
            Ok(0)
        }
        Cmd::List { json } => {
            let cfg = Config::load()?;
            if json {
                outln!("{}", seatwise::machine::seats(&cfg, &exe));
            } else {
                out!("{}", status::list(&cfg, &exe));
            }
            Ok(0)
        }
        Cmd::Show { seat, json } => {
            let cfg = Config::load()?;
            let s = cfg.seat_named(&seat)?;
            let v = seatwise::view::seat(&cfg, s, &exe, &seatwise::desktop::running(&cfg));
            if json {
                outln!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                out!("{}", seatwise::view::seat_text(&v));
            }
            Ok(0)
        }
        Cmd::Projects { json } => {
            let cfg = Config::load()?;
            let p = seatwise::view::projects(&cfg);
            if json {
                outln!("{}", serde_json::to_string_pretty(&p)?);
            } else if p.is_empty() {
                outln!("no project folders yet: `seat link <seat> <folder>`");
            } else {
                out!("{}", seatwise::view::projects_text(&p, true));
            }
            Ok(0)
        }
        Cmd::Ps { json } => {
            // Works before there is a config too: sessions then show their config folder.
            let cfg = if paths::config_file().exists() {
                Config::load()?
            } else {
                Config::default()
            };
            if json {
                outln!("{}", seatwise::machine::sessions(&cfg)?);
            } else {
                out!("{}", ps::list(&cfg)?);
            }
            Ok(0)
        }
        Cmd::Doctor { desktop: true, .. } => {
            let cfg = Config::load()?;
            for line in seatwise::desktop::log_report(&cfg) {
                outln!("{line}");
            }
            Ok(0)
        }
        Cmd::Check { seat, json } => {
            let cfg = Config::load()?;
            let cwd = std::env::current_dir()?;
            let seat = match &seat {
                Some(name) => cfg.seat_named(name)?,
                None => link::current_seat(&cfg)
                    .or_else(|| seat_here(&cfg, &cwd))
                    .context("no seat for this folder; name one: `seat check <seat>`")?,
            };
            let lines = seatwise::check::now_for(&cfg, seat, &cwd, &exe);
            if json {
                outln!("{}", seatwise::check::json_doc(seat, &cwd, &lines));
            } else {
                outln!("seat {}", seat.name);
                for l in &lines {
                    outln!("{}", seatwise::check::line(l));
                }
            }
            Ok(i32::from(
                lines
                    .iter()
                    .any(|l| l.status == seatwise::check::Status::Fail),
            ))
        }
        Cmd::Doctor { fix, json, .. } => {
            let cfg = Config::load()?;
            let mut findings = doctor::check(&cfg, &exe);
            if fix {
                for done in doctor::fix(&cfg, &exe, &findings)? {
                    // Keep stdout one JSON document.
                    if json {
                        errln!("fixed: {done}");
                    } else {
                        outln!("fixed: {done}");
                    }
                }
                findings = doctor::check(&cfg, &exe);
            }
            if json {
                outln!("{}", seatwise::machine::doctor(&findings));
            } else {
                out!("{}", doctor::report(&findings));
            }
            Ok(i32::from(
                findings.iter().any(|f| f.level == doctor::Level::Error),
            ))
        }
        Cmd::Log {
            lines,
            operations: true,
        } => {
            let entries = seatwise::runlog::operations_tail(lines);
            if entries.is_empty() {
                outln!(
                    "no operations recorded yet (tool calls are recorded with `log_operations`)"
                );
            }
            for l in entries {
                outln!("{l}");
            }
            Ok(0)
        }
        Cmd::Log { lines, .. } => {
            let events = seatwise::runlog::tail(lines);
            if events.is_empty() {
                outln!("no hook blocks or warnings recorded yet");
            }
            for l in events {
                outln!("{l}");
            }
            outln!(
                "run logs: {} (the newest {} are kept)",
                seatwise::paths::contract(&seatwise::runlog::dir()),
                seatwise::runlog::MAX_RUN_LOGS
            );
            Ok(0)
        }
        Cmd::InstallHooks { seats } => {
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                let file = seat.config_dir().join("settings.json");
                if claude::install_hooks(&cfg, seat, &exe)? {
                    outln!(
                        "seat '{}': hooks installed in {} (enforcement: {})",
                        seat.name,
                        file.display(),
                        cfg.enforcement_of(seat).as_str()
                    );
                } else {
                    outln!(
                        "seat '{}': enforcement is off, no seatwise hooks in {}",
                        seat.name,
                        file.display()
                    );
                }
            }
            Ok(0)
        }
        Cmd::Share { seats, adopt: true } => {
            let cfg = Config::load()?;
            let items = share::adopt(&cfg)?;
            if items.is_empty() {
                outln!("no skills in ~/.claude/skills or ~/.agents/skills");
                return Ok(0);
            }
            write_config(|file| {
                let named = pick_seats(&cfg, &seats)?;
                for seat in named.iter().filter(|s| {
                    s.agent == seatwise::config::Agent::Claude
                        && (!seats.is_empty() || cfg.is_enabled(s))
                }) {
                    let mut list = seat.share.clone();
                    for i in &items {
                        if !list.contains(i) {
                            list.push(i.clone());
                        }
                    }
                    let array: toml_edit::Array = list.iter().map(String::as_str).collect();
                    file.set_seat_value(&seat.name, "share", Some(array.into()))?;
                    outln!("seat '{}': shares {}", seat.name, items.join(", "));
                }
                Ok(())
            })?;
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                for n in share::apply(&cfg, seat)? {
                    outln!("{n}");
                }
            }
            Ok(0)
        }
        Cmd::Share { seats, .. } => {
            let cfg = Config::load()?;
            for seat in pick_seats(&cfg, &seats)? {
                let notes = share::apply(&cfg, seat)?;
                if notes.is_empty() {
                    outln!("seat '{}': shared items up to date", seat.name);
                }
                for n in notes {
                    outln!("{n}");
                }
            }
            Ok(0)
        }
        Cmd::Command { cmd, json } => command_cmd(cmd.unwrap_or(CommandCmd::List { json }), json),
        Cmd::ShellInit { shell } => {
            out!("{}", shell::init(shell, &Config::load()?, &exe));
            Ok(0)
        }
        Cmd::Shim(ShimCmd::Install) => {
            let f = shim::install(&exe)?;
            outln!("wrote {}", f.display());
            if !shim::first_on_path() {
                outln!(
                    "put {} first on PATH, e.g. export PATH=\"{}:$PATH\"",
                    shim::dir().display(),
                    shim::dir().display()
                );
            }
            Ok(0)
        }
        Cmd::Shim(ShimCmd::Uninstall) => {
            outln!(
                "{}",
                if shim::uninstall()? {
                    "shim removed"
                } else {
                    "no shim installed"
                }
            );
            Ok(0)
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "seat", &mut std::io::stdout());
            Ok(0)
        }
        Cmd::Sync(SyncCmd::Restore { seat }) => {
            let cfg = Config::load()?;
            let seat = cfg.seat_named(&seat)?;
            for note in sync::restore(seat, &cfg.track)? {
                outln!("{note}");
            }
            Ok(0)
        }
        Cmd::ConfigPath => {
            outln!("{}", paths::config_file().display());
            Ok(0)
        }
        Cmd::Hybrid {
            seat,
            dir,
            with,
            preset,
            link,
            check,
            no_open,
            print,
            json,
        } => {
            let opts = seatwise::hybrid::Options {
                seat,
                dir,
                with,
                preset,
                link,
                check,
                no_open,
                print,
            };
            if json {
                let cfg = Config::load()?;
                let plan = seatwise::hybrid::plan(&cfg, &exe, &opts)?;
                outln!("{}", serde_json::to_string_pretty(&plan)?);
                return Ok(0);
            }
            for line in seatwise::hybrid::run(&exe, &opts)? {
                outln!("{line}");
            }
            Ok(0)
        }
        Cmd::Enable { target } => {
            outln!("{}", toggle(&target, true)?);
            Ok(0)
        }
        Cmd::Disable { target } => {
            outln!("{}", toggle(&target, false)?);
            Ok(0)
        }
        Cmd::Explain {
            path,
            seat,
            with,
            json,
        } => {
            let cfg = Config::load()?;
            let dir = here_or(path)?;
            let seat = match seat {
                Some(s) => cfg.seat_named(&s)?,
                None => seat_here(&cfg, &dir)
                    .with_context(|| format!("no seat for {}; pass --seat", dir.display()))?,
            };
            if json {
                outln!("{}", seatwise::machine::explain(&cfg, seat, &dir, &with));
            } else {
                out!("{}", seatwise::preset::explain(&cfg, seat, &dir, &with));
            }
            Ok(0)
        }
        Cmd::Preset(PresetCmd::List) => {
            let cfg = Config::load()?;
            let mut rows = vec![
                ["PRESET", "ON", "PROFILES", "USED BY", "WHAT IT IS FOR"]
                    .map(String::from)
                    .to_vec(),
            ];
            for p in seatwise::preset::all(&cfg) {
                let used: Vec<&str> = cfg
                    .groups
                    .iter()
                    .filter(|g| g.preset == p.name)
                    .map(|g| g.name.as_str())
                    .collect();
                rows.push(vec![
                    if p.builtin {
                        p.name.clone()
                    } else {
                        format!("{} (yours)", p.name)
                    },
                    if p.enabled { "yes" } else { "no" }.into(),
                    p.profiles.join("+"),
                    if used.is_empty() {
                        "-".into()
                    } else {
                        used.join(", ")
                    },
                    p.description.clone(),
                ]);
            }
            out!("{}", status::table(&rows));
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Search {
            query,
            experimental,
            env,
            all,
        }) => {
            use seatwise::catalog::{Filter, Kind};
            let hits = seatwise::catalog::search(
                &query.join(" "),
                Filter {
                    experimental,
                    kind: env.then_some(Kind::Env),
                    deprecated: all,
                },
            );
            if hits.is_empty() {
                outln!("nothing matches; `seat settings search` lists everything");
                return Ok(1);
            }
            let mut rows = vec![
                ["KEY", "VALUE", "", "WHAT IT DOES"]
                    .map(String::from)
                    .to_vec(),
            ];
            for e in &hits {
                let mark = match e.stability.as_str() {
                    "experimental" => "exp",
                    "deprecated" => "old",
                    _ => "",
                };
                let mut value = e.type_label();
                if value.chars().count() > 28 {
                    value = value.chars().take(27).collect::<String>() + "…";
                }
                rows.push(vec![e.name.clone(), value, mark.into(), e.meaning.clone()]);
            }
            out!("{}", seatwise::status::table(&rows));
            outln!(
                "\n{} of them. `seat settings show <key>` for details. Catalog checked {}.",
                hits.len(),
                seatwise::catalog::CHECKED
            );
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Show { key }) => {
            let Some(e) = seatwise::catalog::lookup(&key) else {
                let mut near = seatwise::catalog::near(&key);
                near.extend(seatwise::catalog::search(&key, Default::default()));
                near.dedup_by(|a, b| a.name == b.name);
                errln!("seat: {key} is not in the settings catalog");
                for e in near.iter().take(5) {
                    errln!("  did you mean {}?", e.name);
                }
                return Ok(1);
            };
            out!("{}", seatwise::catalog::describe(e));
            Ok(0)
        }
        Cmd::Settings(SettingsCmd::Check { name, file, target }) => {
            use seatwise::catalog::{Level, Target};
            let cfg = Config::load()?;
            let target = match target.as_deref() {
                None | Some("session") => Target::Session,
                Some("local") | Some("project") => Target::Local,
                Some("user") => Target::User,
                Some(other) => anyhow::bail!("unknown target '{other}': session, local or user"),
            };
            let (what, settings) = match (name, file) {
                (_, Some(f)) => (
                    f.display().to_string(),
                    serde_json::from_str(&std::fs::read_to_string(&f)?)
                        .with_context(|| format!("{} is not JSON", f.display()))?,
                ),
                (Some(n), None) => match seatwise::preset::get(&cfg, &n) {
                    Some(p) => (
                        format!("preset '{n}'"),
                        seatwise::preset::settings(&cfg, &p),
                    ),
                    None => (
                        format!("profile '{n}'"),
                        seatwise::plan::settings_of(&cfg, &n)
                            .with_context(|| format!("no preset or profile named '{n}'"))?,
                    ),
                },
                (None, None) => anyhow::bail!("name a preset or profile, or pass --file"),
            };
            let problems = seatwise::catalog::check(&settings, target);
            if problems.is_empty() {
                outln!("{what}: no problems for {}", target.label());
                return Ok(0);
            }
            outln!("{what}, applied in {}:", target.label());
            out!("{}", seatwise::catalog::report(&problems));
            Ok(if problems.iter().any(|p| p.level == Level::Error) {
                1
            } else {
                0
            })
        }
        Cmd::Preset(PresetCmd::New {
            name,
            from,
            description,
            interactive,
        }) => {
            let cfg = Config::load()?;
            if cfg.presets.contains_key(&name) {
                anyhow::bail!("preset '{name}' exists; `seat preset edit {name}` changes it");
            }
            let mut d = match from.as_deref() {
                None => seatwise::draft::Draft::new(&name),
                Some(f) if seatwise::preset::get(&cfg, f).is_some() => {
                    seatwise::draft::Draft::from_preset(&cfg, f, &name)?
                }
                Some(f) => seatwise::draft::Draft::from_profile(&cfg, f, &name)?,
            };
            if let Some(text) = description {
                d.description = text;
            }
            preset_session(&cfg, d, interactive)
        }
        Cmd::Preset(PresetCmd::Edit { name }) => {
            let cfg = Config::load()?;
            let d = seatwise::draft::Draft::from_preset(&cfg, &name, &name)?;
            preset_session(&cfg, d, true)
        }
        Cmd::Preset(PresetCmd::Set { name, key, value }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            let notes = d.set(&cfg, &key, &value)?;
            write_config(|file| d.save(&cfg, file))?;
            outln!("preset '{name}': {key} = {value}");
            for n in notes {
                outln!("{}: {}", if n.cost { "warning" } else { "note" }, n.message);
            }
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Unset { name, key }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            if !d.unset(&key) {
                outln!("preset '{name}' doesn't set {key}");
                return Ok(1);
            }
            write_config(|file| d.save(&cfg, file))?;
            outln!("preset '{name}': {key} removed");
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Profiles { name, profiles }) => {
            let cfg = Config::load()?;
            let mut d = draft_of(&cfg, &name)?;
            d.set_profiles(&cfg, &profiles)?;
            write_config(|file| d.save(&cfg, file))?;
            outln!(
                "preset '{name}': profiles {}",
                if profiles.is_empty() {
                    "-".into()
                } else {
                    profiles.join(" + ")
                }
            );
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Options {
            name,
            query,
            experimental,
        }) => {
            let cfg = Config::load()?;
            let d = draft_of(&cfg, &name).unwrap_or_else(|_| seatwise::draft::Draft::new(&name));
            let options = d.options(&cfg, &query.join(" "), experimental);
            outln!(
                "preset '{name}' is applied in {}; these settings can go in it:",
                d.target.label()
            );
            for o in &options {
                let now = o
                    .current
                    .as_ref()
                    .map(|v| format!("  [now {v}]"))
                    .unwrap_or_default();
                let exp = if o.entry.experimental() {
                    "  (experimental)"
                } else {
                    ""
                };
                let values = if o.values.is_empty() {
                    o.entry.type_label()
                } else {
                    o.values.join(" | ")
                };
                outln!(
                    "{}{exp}{now}\n    {}\n    values: {values}",
                    o.entry.name,
                    o.entry.meaning
                );
                if !o.entry.suggest.is_empty() {
                    outln!("    try: {}", o.entry.suggest.join(" | "));
                }
                if let Some(h) = o.entry.high_text() {
                    outln!("    warns {h}");
                }
                if let Some(b) = &o.blocked {
                    outln!("    not now: {b}");
                }
            }
            outln!(
                "{} setting(s). `seat preset set {name} <key> <value>` sets one.",
                options.len()
            );
            Ok(0)
        }
        Cmd::Preset(PresetCmd::Show { name }) => {
            let cfg = Config::load()?;
            let p = seatwise::preset::get(&cfg, &name).ok_or_else(|| {
                seatwise::error::UserError::not_found(seatwise::preset::unknown(&cfg, &name))
            })?;
            outln!("{}: {}", p.name, p.description);
            outln!(
                "{}",
                serde_json::to_string_pretty(&seatwise::preset::settings(&cfg, &p))?
            );
            Ok(0)
        }
        Cmd::Group(GroupCmd::List) => {
            let cfg = Config::load()?;
            let mut rows = vec![
                ["GROUP", "ON", "PRESET", "APPLY", "SOURCES", "PATHS"]
                    .map(String::from)
                    .to_vec(),
            ];
            for g in &cfg.groups {
                rows.push(vec![
                    g.name.clone(),
                    if g.enabled { "yes" } else { "no" }.into(),
                    g.preset.clone(),
                    g.apply.unwrap_or(cfg.preset_apply).as_str().into(),
                    g.sources.as_ref().map_or("all".into(), |s| s.join(",")),
                    g.paths.join(", "),
                ]);
            }
            if cfg.groups.is_empty() {
                outln!("no folder groups: `seat group add` makes one");
            } else {
                out!("{}", status::table(&rows));
            }
            Ok(0)
        }
        Cmd::Group(GroupCmd::Add {
            path,
            name,
            preset,
            apply,
            sources,
        }) => {
            let cfg = Config::load()?;
            let dir = here_or(path)?;
            let terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
            let name = name.unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "group".into())
            });
            let preset = match preset {
                Some(p) => p,
                None if terminal => {
                    let all = seatwise::preset::all(&cfg);
                    errln!("Preset for {}:", dir.display());
                    for (i, p) in all.iter().enumerate() {
                        errln!("  {}) {:<9} {}", i + 1, p.name, p.description);
                    }
                    errln!("  0) none      no preset here");
                    let a = ask(">")?;
                    match a.parse::<usize>() {
                        Ok(0) => "none".into(),
                        Ok(i) => all
                            .get(i - 1)
                            .map(|p| p.name.clone())
                            .context("no such preset")?,
                        Err(_) => a,
                    }
                }
                None => bail!("--preset is needed (see `seat preset list`)"),
            };
            let apply = match apply.as_deref() {
                Some("session") => Some(seatwise::config::Apply::Session),
                Some("project") => Some(seatwise::config::Apply::Project),
                Some(other) => bail!("--apply must be session or project, not {other}"),
                None if terminal && preset != "none" => {
                    let a = ask(&format!(
                        "Apply it per session (passed at start, nothing written) or into the project's .claude/settings.local.json? [session/project, default {}]",
                        cfg.preset_apply.as_str()
                    ))?;
                    match a.as_str() {
                        "project" => Some(seatwise::config::Apply::Project),
                        "session" => Some(seatwise::config::Apply::Session),
                        _ => None,
                    }
                }
                None => None,
            };
            let group = seatwise::config::Group {
                name: name.clone(),
                paths: vec![paths::contract(&dir)],
                preset,
                apply,
                sources: sources.map(|s| s.split(',').map(|x| x.trim().to_string()).collect()),
                enabled: true,
            };
            write_config(|file| file.add_group(&group))?;
            outln!(
                "group '{name}': {} → preset {}",
                paths::contract(&dir),
                group.preset
            );
            outln!("check it: seat explain {}", paths::contract(&dir));
            Ok(0)
        }
        Cmd::Group(GroupCmd::Remove { name }) => {
            write_config(|file| {
                if !file.remove_group(&name) {
                    bail!("no group '{name}'");
                }
                Ok(())
            })?;
            outln!("group '{name}' removed");
            Ok(0)
        }
        Cmd::Sentinel(args) => {
            let cfg = Config::load()?;
            match args.cmd {
                Some(SentinelCmd::Rules) => {
                    for (rule, what) in seatwise::sentinel::RULES {
                        outln!("{rule:<18} {what}");
                    }
                    return Ok(0);
                }
                Some(SentinelCmd::Install { dry_run }) => {
                    let s = seatwise::sentinel::schedule(&cfg, &exe)?;
                    return schedule_out(&s, dry_run, true, &cfg.sentinel.interval);
                }
                Some(SentinelCmd::Uninstall { dry_run }) => {
                    let s = seatwise::sentinel::unschedule();
                    return schedule_out(&s, dry_run, false, &cfg.sentinel.interval);
                }
                None => {}
            }
            let findings = if args.here {
                let dir = here_or(None)?;
                let seat = seat_here(&cfg, &dir)
                    .with_context(|| format!("no seat for {}", dir.display()))?;
                seatwise::sentinel::check_here(&cfg, seat, &dir)
            } else {
                let only = if args.seats.is_empty() {
                    vec![]
                } else {
                    pick_seats(&cfg, &args.seats)?
                };
                seatwise::sentinel::run(&cfg, &only)
            };
            if args.notify {
                seatwise::sentinel::notify(&findings);
            }
            if !args.quiet {
                if findings.is_empty() {
                    outln!("no suggestions");
                }
                for f in &findings {
                    outln!("{}", f.line());
                }
            }
            Ok(0)
        }
        Cmd::Tui => seatwise::tui::run(&exe).map(|()| 0),
        Cmd::Mcp { seat } => seatwise::mcp::serve(&seat),
        Cmd::Team { cmd, json } => team_cmd(cmd, json, &exe),
        Cmd::Vault(v) => vault_cmd(v, &exe),
        Cmd::Url { url, copy } => {
            if copy {
                let cfg = Config::load().ok();
                let seat = cfg.as_ref().and_then(link::current_seat);
                link::copy(&url, seat.map(|s| s.name.as_str())).map(|()| 0)
            } else {
                link::open(&url).map(|()| 0)
            }
        }
        Cmd::Statusline {
            seat,
            then,
            cmd: None,
        } => {
            let mut raw = Vec::new();
            // A person trying it in a terminal has nothing to pipe in.
            if !std::io::stdin().is_terminal() {
                let _ = std::io::stdin().read_to_end(&mut raw);
            }
            outln!(
                "{}",
                seatwise::statusline::render(seat.as_deref(), then.as_deref(), &raw)
            );
            Ok(0)
        }
        Cmd::Statusline { cmd: Some(c), .. } => {
            let cfg = Config::load()?;
            match c {
                StatuslineCmd::Install { seat } => {
                    let seat = cfg.seat_named(&seat)?;
                    let kept = seatwise::statusline::install(&cfg, seat, &exe)?;
                    outln!(
                        "seat '{}': status line set in {}{}",
                        seat.name,
                        seat.hooks_file().display(),
                        if kept.is_some() {
                            "; the previous command runs behind it"
                        } else {
                            ""
                        }
                    );
                }
                StatuslineCmd::Uninstall { seat } => {
                    let seat = cfg.seat_named(&seat)?;
                    if seatwise::statusline::uninstall(&cfg, seat)? {
                        outln!("seat '{}': previous status line put back", seat.name);
                    } else {
                        outln!(
                            "seat '{}': its status line is not seatwise's, left alone",
                            seat.name
                        );
                    }
                }
            }
            Ok(0)
        }
        Cmd::Hook(_) => unreachable!("handled in main"),
    }
}

/// Refuse what only a person may do from inside an agent session.
fn by_a_person(what: &str) -> Result<()> {
    if seatwise::privacy::agent() || std::env::var_os("SEATWISE_SEAT").is_some() {
        bail!(
            seatwise::error::UserError::new(format!(
                "{what} is done by a person, not from a session"
            ))
            .resolution("Run it in your own terminal")
            .code(seatwise::error::Code::Refused)
        );
    }
    Ok(())
}

/// Change the config file and bring the seats in line with it (see `intent::transact`); what that changed on the
/// seats is said.
fn write_config<T>(change: impl FnOnce(&mut ConfigFile) -> Result<T>) -> Result<T> {
    let exe = std::env::current_exe()?;
    let (value, notes) = seatwise::intent::transact(
        &seatwise::intent::Ctx {
            exe: &exe,
            config: &seatwise::paths::config_file(),
        },
        change,
    )?;
    for line in notes {
        outln!("{line}");
    }
    Ok(value)
}

fn commit_intent(i: &seatwise::intent::Intent, exe: &std::path::Path) -> Result<()> {
    for line in seatwise::intent::commit(
        i,
        &seatwise::intent::Ctx {
            exe,
            config: &seatwise::paths::config_file(),
        },
    )? {
        outln!("{line}");
    }
    Ok(())
}

fn team_init(
    cfg: &Config,
    description: &str,
    shape: Option<String>,
    seat: Option<String>,
    yes: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    use seatwise::blueprint::{self, Shape};
    by_a_person("setting up a team")?;
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let b = if !description.trim().is_empty() {
        let seat = match seat {
            Some(s) => cfg.seat_named(&s)?.clone(),
            None => cfg
                .seats
                .iter()
                .find(|s| s.enabled)
                .cloned()
                .ok_or_else(|| seatwise::error::UserError::new("no enabled seat to draft with"))?,
        };
        err!("seat '{}' drafts the team...", seat.name);
        blueprint::draft(cfg, &seat, description, exe)?
    } else if let Some(shape) = shape {
        let shape = Shape::parse(&shape)?;
        let seats: Vec<&str> = cfg
            .seats
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.name.as_str())
            .collect();
        let names = shape.roles();
        let roles: Vec<(String, Vec<String>)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let picked = blueprint::default_seats(shape, &seats, i, names.len());
                (
                    n.to_string(),
                    picked.iter().map(|s| s.to_string()).collect(),
                )
            })
            .collect();
        blueprint::template(shape, &roles)
    } else if terminal {
        blueprint::wizard(cfg, &mut std::io::stdin().lock(), &mut std::io::stdout())?
    } else {
        bail!(
            seatwise::error::UserError::new("describe the team, or pick a shape")
                .resolution("seat team init \"a lead and two devs\", or seat team init --shape chart|cross|chain")
        );
    };
    b.check(cfg)?;
    outln!("\n{}", b.toml().trim_end());
    if !yes {
        if !terminal {
            bail!(
                seatwise::error::UserError::new("not written").resolution("Pass --yes to write it")
            );
        }
        print!("\nWrite it to the config? [y/N] ");
        std::io::Write::flush(&mut std::io::stdout())?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim(), "y" | "Y" | "yes") {
            outln!("not written");
            return Ok(0);
        }
    }
    commit_intent(&seatwise::intent::Intent::Blueprint(Box::new(b)), exe)?;
    outln!("seat team chart shows it; seat team off <role> switches a part off");
    Ok(0)
}

fn team_quickstart(
    cfg: &Config,
    lead: &str,
    team: &str,
    folder: Option<PathBuf>,
    yes: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    by_a_person("setting up a team")?;
    let folder = match folder {
        Some(p) => here_or(Some(p))?,
        None => seatwise::paths::home().join("team-demo"),
    };
    let plan = seatwise::quickstart::plan(cfg, lead, team, folder)?;
    outln!("{}", plan.describe());
    if !yes && !confirmed("Do it?", "Pass --yes to go ahead")? {
        outln!("nothing done");
        return Ok(0);
    }
    seatwise::quickstart::run(&plan, exe)
}

/// A yes from the person at the terminal. Without a terminal there is nobody to ask: refuse, saying how to go on.
fn confirmed(question: &str, otherwise: &str) -> Result<bool> {
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!(seatwise::error::UserError::new("nothing done").resolution(otherwise));
    }
    print!("\n{question} [y/N] ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

fn team_switch(cfg: &Config, name: Option<String>, on: bool, exe: &std::path::Path) -> Result<i32> {
    use seatwise::intent::Intent;
    match name {
        Some(n) if cfg.seat(&n).is_some() => {
            let caller = seatwise::team::Caller::here(cfg)?;
            outln!(
                "{}",
                seatwise::team::set_paused(cfg, &caller, &n, !on, None)?
            );
        }
        Some(role) => {
            by_a_person("switching a role")?;
            commit_intent(&Intent::RoleOn { role, on }, exe)?;
        }
        None => {
            by_a_person("switching the team")?;
            commit_intent(&Intent::TeamOn { on }, exe)?;
        }
    }
    Ok(0)
}

fn team_chart(
    cfg: &Config,
    apply: Option<usize>,
    json: bool,
    exe: &std::path::Path,
) -> Result<i32> {
    use seatwise::flow;
    let paused: Vec<String> = cfg
        .seats
        .iter()
        .filter(|s| seatwise::board::paused(&s.name).is_some())
        .map(|s| s.name.clone())
        .collect();
    let f = flow::of(cfg, &seatwise::board::tasks(), &paused);
    if let Some(n) = apply {
        by_a_person("applying a suggestion")?;
        let s = f
            .suggestions
            .get(n.wrapping_sub(1))
            .ok_or_else(|| seatwise::error::UserError::not_found(format!("no suggestion {n}")))?;
        let Some(i) = &s.intent else {
            bail!(seatwise::error::UserError::new(format!(
                "suggestion {n} isn't one change; do it by hand: {}",
                s.text
            )));
        };
        commit_intent(i, exe)?;
        return Ok(0);
    }
    if json {
        outln!(
            "{}",
            serde_json::json!({ "schema": 1, "team_on": cfg.team.enabled, "flow": f })
        );
        return Ok(0);
    }
    if cfg.roles.is_empty() {
        outln!("No team yet: seat team init sets one up.");
        return Ok(0);
    }
    for line in chart_lines(cfg, &f, &paused) {
        outln!("{line}");
    }
    Ok(0)
}

/// The org chart as text, roles in the order work reaches them.
fn chart_lines(cfg: &Config, f: &seatwise::flow::Flow, paused: &[String]) -> Vec<String> {
    let pct = |p: f64| format!("{:.0}%", p * 100.0);
    let mut out = Vec::new();
    let mut head = format!(
        "team {} · {} task(s)",
        if cfg.team.enabled { "on" } else { "off" },
        f.tasks
    );
    if let Some(p) = f.p_done {
        head += &format!(" · {} end done", pct(p));
    }
    if let Some(s) = f.steps {
        head += &format!(" · {s:.1} steps each");
    }
    out.push(head);
    if !f.path.is_empty() {
        let path: Vec<String> = f
            .path
            .iter()
            .map(|(s, p)| format!("{s} ({})", pct(*p)))
            .collect();
        out.push(format!("likeliest way: start → {}", path.join(" → ")));
    }
    out.push(String::new());
    for n in &f.nodes {
        let dot = if n.on { "●" } else { "○" };
        let mut line = format!(
            "{dot} {:<12} {:<4} {} seat(s)  {} in  {} open",
            n.name,
            if n.on { "on" } else { "off" },
            n.seats,
            n.arrived,
            n.open
        );
        if let Some(p) = n.p_done {
            line += &format!("  {} done", pct(p));
        }
        if let Some(sec) = n.mean_secs {
            line += &format!("  ~{}", seatwise::board::span(sec));
        }
        let next: Vec<String> = f
            .out_of(&n.name)
            .iter()
            .take(3)
            .map(|e| format!("{} {}", e.to, pct(e.p)))
            .collect();
        if !next.is_empty() {
            line += &format!("  → {}", next.join(", "));
        }
        out.push(line);
        if let Some(r) = cfg.roles.get(&n.name) {
            for s in &r.seats {
                let state = if paused.contains(s) { " (paused)" } else { "" };
                out.push(format!("    · {s}{state}"));
            }
        }
    }
    if !f.suggestions.is_empty() {
        out.push(String::new());
        out.push("suggestions".into());
        for (i, s) in f.suggestions.iter().enumerate() {
            let apply = if s.intent.is_some() {
                format!("  (seat team chart --apply {})", i + 1)
            } else {
                String::new()
            };
            out.push(format!("  {}. {}{apply}", i + 1, s.text));
        }
    }
    out
}

fn team_cmd(cmd: Option<TeamCmd>, json: bool, exe: &std::path::Path) -> Result<i32> {
    use seatwise::board;
    use seatwise::team::{self, Caller, NewTask};
    let cfg = Config::load()?;
    let caller = || Caller::here(&cfg);
    let joined = |v: &[String]| v.join(" ");
    match cmd {
        None => {
            let roster = team::roster(&cfg);
            if json {
                outln!(
                    "{}",
                    serde_json::json!({ "schema": 1, "members": roster,
                        "pending_requests": board::requests().iter()
                            .filter(|r| r.status == board::Decision::Pending).count() })
                );
                return Ok(0);
            }
            if cfg.roles.is_empty() {
                outln!(
                    "No team yet: seat team init sets one up (or add [role.<name>] sections: docs/teams.md)."
                );
                return Ok(0);
            }
            if !team::on(&cfg) {
                outln!("The team is off: seat team on turns it back on.");
                return Ok(0);
            }
            for m in roster {
                outln!(
                    "{:<12} {:<20} {:<8} {}{}",
                    m.seat,
                    m.roles.join(","),
                    m.state,
                    m.status.clone().unwrap_or_default(),
                    if m.unread + m.open_tasks > 0 {
                        format!("  ({} unread, {} task(s))", m.unread, m.open_tasks)
                    } else {
                        String::new()
                    }
                );
            }
            let pending = board::requests()
                .iter()
                .filter(|r| r.status == board::Decision::Pending)
                .count();
            if pending > 0 {
                outln!("{pending} request(s) wait for you: seat team requests");
            }
            Ok(0)
        }
        Some(TeamCmd::Init {
            description,
            shape,
            seat,
            yes,
        }) => team_init(&cfg, &joined(&description), shape, seat, yes, exe),
        Some(TeamCmd::On { name }) => team_switch(&cfg, name, true, exe),
        Some(TeamCmd::Off { name }) => team_switch(&cfg, name, false, exe),
        Some(TeamCmd::Chart { apply, json }) => team_chart(&cfg, apply, json, exe),
        Some(TeamCmd::Sync { seats }) => {
            let mut failed = false;
            for seat in pick_seats(&cfg, &seats)? {
                let done = seatwise::intent::settle_seat(&cfg, seat, exe);
                failed |= !done.failed.is_empty();
                done.failed.iter().for_each(|f| errln!("{f}"));
                if done.notes.is_empty() && done.failed.is_empty() {
                    outln!("seat '{}': up to date", seat.name);
                }
                done.notes.iter().for_each(|n| outln!("{n}"));
            }
            Ok(i32::from(failed))
        }
        Some(TeamCmd::Send { to, body, subject }) => {
            let reach = team::send(&cfg, &caller()?, &to, subject, &joined(&body))?;
            outln!("sent to {}", reach.join(", "));
            Ok(0)
        }
        Some(TeamCmd::Assign {
            to,
            title,
            body,
            project,
            then,
        }) => {
            let project = project.map(|p| {
                let p = paths::expand(&p);
                std::env::current_dir()
                    .map(|d| d.join(&p))
                    .unwrap_or(p)
                    .display()
                    .to_string()
            });
            let t = team::task_new(
                &cfg,
                &caller()?,
                NewTask {
                    to,
                    title,
                    body,
                    project,
                    then,
                },
            )?;
            outln!("task {} is on the board for {}", t.id, t.to);
            for line in team::blocked_in(&cfg, &t) {
                errln!("warning: {line}");
            }
            Ok(0)
        }
        Some(TeamCmd::Tasks { all, json }) => {
            let tasks: Vec<_> = board::tasks()
                .into_iter()
                .filter(|t| all || !t.status.finished())
                .collect();
            if json {
                outln!("{}", serde_json::json!({ "schema": 1, "tasks": tasks }));
                return Ok(0);
            }
            if tasks.is_empty() {
                outln!("no tasks");
            }
            for t in tasks {
                outln!(
                    "{:<16} {:<9} {:<10} {}{}",
                    t.id,
                    t.status.as_str(),
                    t.owner.clone().unwrap_or_else(|| t.to.clone()),
                    t.title,
                    t.result
                        .as_ref()
                        .map(|r| format!("  → {}", r.lines().next().unwrap_or_default()))
                        .unwrap_or_default()
                );
            }
            Ok(0)
        }
        Some(TeamCmd::Done { id, result }) | Some(TeamCmd::Fail { id, result })
            if result.is_empty() =>
        {
            bail!(
                seatwise::error::UserError::new(format!("say what came of task {id}"))
                    .resolution(format!("seat team done {id} <result>"))
            )
        }
        Some(TeamCmd::Done { id, result }) => {
            outln!(
                "{}",
                team::task_finish(&cfg, &caller()?, &id, &joined(&result), true)?
            );
            Ok(0)
        }
        Some(TeamCmd::Fail { id, result }) => {
            outln!(
                "{}",
                team::task_finish(&cfg, &caller()?, &id, &joined(&result), false)?
            );
            Ok(0)
        }
        Some(TeamCmd::Cancel { id }) => {
            outln!("{}", team::task_set_open(&cfg, &caller()?, &id, false)?);
            Ok(0)
        }
        Some(TeamCmd::Reopen { id }) => {
            outln!("{}", team::task_set_open(&cfg, &caller()?, &id, true)?);
            Ok(0)
        }
        Some(TeamCmd::Inbox { seat }) => {
            let (who, msgs) = match seat {
                Some(s) => {
                    let s = cfg.seat_named(&s)?.name.clone();
                    let m = board::unread(&s);
                    (s, m)
                }
                None => match caller()? {
                    Caller::Seat(s) => {
                        let m = board::take(&s)?;
                        (s, m)
                    }
                    Caller::Owner => ("you".to_string(), board::take("you")?),
                },
            };
            if msgs.is_empty() {
                outln!("no unread messages for {who}");
            }
            for m in msgs {
                outln!(
                    "{} {} from {}: {}",
                    m.id,
                    board::ago(m.at),
                    m.from,
                    m.body.trim()
                );
            }
            Ok(0)
        }
        Some(TeamCmd::Pause { seat, reason }) => {
            outln!(
                "{}",
                team::set_paused(&cfg, &caller()?, &seat, true, reason)?
            );
            Ok(0)
        }
        Some(TeamCmd::Resume { seat }) => {
            outln!(
                "{}",
                team::set_paused(&cfg, &caller()?, &seat, false, None)?
            );
            Ok(0)
        }
        Some(TeamCmd::Requests { all, json }) => {
            let reqs: Vec<_> = board::requests()
                .into_iter()
                .filter(|r| all || r.status == board::Decision::Pending)
                .collect();
            if json {
                outln!("{}", serde_json::json!({ "schema": 1, "requests": reqs }));
                return Ok(0);
            }
            if reqs.is_empty() {
                outln!("no requests wait");
            }
            for r in reqs {
                outln!(
                    "{:<16} {:<9} {:<10} {} {}{}",
                    r.id,
                    r.status.as_str(),
                    r.seat,
                    r.kind.as_str(),
                    r.name,
                    r.why.map(|w| format!(": {w}")).unwrap_or_default()
                );
            }
            Ok(0)
        }
        Some(TeamCmd::Approve { id }) => {
            outln!(
                "{}",
                team::decide(&id, true, None, exe, &seatwise::paths::config_file())?
            );
            Ok(0)
        }
        Some(TeamCmd::Deny { id, reason }) => {
            outln!(
                "{}",
                team::decide(&id, false, reason, exe, &seatwise::paths::config_file())?
            );
            Ok(0)
        }
        Some(TeamCmd::Quickstart {
            lead,
            team,
            folder,
            yes,
            teardown,
            demo,
        }) => {
            if demo {
                seatwise::quickstart::demo(exe)
            } else if teardown {
                by_a_person("taking a team down")?;
                seatwise::quickstart::teardown(exe)
            } else {
                let (Some(lead), Some(team)) = (lead, team) else {
                    bail!(seatwise::error::UserError::new("name two seats"));
                };
                team_quickstart(&cfg, &lead, &team, folder, yes, exe)
            }
        }
        Some(TeamCmd::Work {
            seat,
            permission_mode,
            once,
            every,
            worktree,
            commit,
            args,
        }) => team::work(
            &seat,
            &team::WorkOptions {
                worktree,
                commit,
                once,
                every,
                permission_mode,
                agent_args: args,
            },
            exe,
        ),
    }
}

/// A secret from the terminal without echo, or a line from stdin.
fn read_secret(prompt: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut s = String::new();
        std::io::stdin().read_line(&mut s)?;
        return Ok(s.trim_end_matches(['\r', '\n']).to_string());
    }
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
    use ratatui::crossterm::terminal;
    err!("{prompt}");
    terminal::enable_raw_mode()?;
    let mut s = String::new();
    let result = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Esc => break Err(anyhow::anyhow!("not set")),
                KeyCode::Char('c')
                    if k.modifiers
                        .contains(ratatui::crossterm::event::KeyModifiers::CONTROL) =>
                {
                    break Err(anyhow::anyhow!("not set"));
                }
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Char(c) => s.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    let _ = terminal::disable_raw_mode();
    errln!();
    result.map(|()| s)
}

fn vault_cmd(cmd: VaultCmd, exe: &std::path::Path) -> Result<i32> {
    use seatwise::team::strings;
    use seatwise::vault::{self, Kind};
    let cfg = Config::load()?;
    let entry = |name: &str| {
        cfg.vault.get(name).ok_or_else(|| {
            let names: Vec<&str> = cfg.vault.keys().map(String::as_str).collect();
            anyhow::Error::from(seatwise::error::UserError::not_found(
                seatwise::suggest::unknown("vault entry", name, &names),
            ))
        })
    };
    let from_session = seatwise::privacy::agent() || std::env::var_os("SEATWISE_SEAT").is_some();
    let owner_only = || -> Result<()> {
        if from_session {
            bail!(
                seatwise::error::UserError::new(
                    "the vault is managed by a person, not from a session"
                )
                .resolution("Run it in your own terminal, or use seat tui")
                .code(seatwise::error::Code::Refused)
            );
        }
        Ok(())
    };
    let config = seatwise::paths::config_file();
    let commit = |i: &seatwise::intent::Intent| {
        seatwise::intent::commit(
            i,
            &seatwise::intent::Ctx {
                exe,
                config: &config,
            },
        )
    };
    match cmd {
        VaultCmd::List { json } => {
            if json {
                let entries: Vec<_> = cfg
                    .vault
                    .iter()
                    .map(|(n, e)| {
                        let seats: Vec<_> = cfg
                            .seats
                            .iter()
                            .filter(|s| vault::granted(&cfg, e, &s.name))
                            .map(|s| {
                                serde_json::json!({ "seat": s.name,
                                "value": vault::has(e, n, Some(&s.name)).as_str() })
                            })
                            .collect();
                        serde_json::json!({ "name": n, "kind": e.kind.as_str(), "grant": e.grant,
                            "export": e.export, "seats": seats })
                    })
                    .collect();
                outln!("{}", serde_json::json!({ "schema": 1, "entries": entries }));
                return Ok(0);
            }
            if cfg.vault.is_empty() {
                outln!(
                    "The vault is empty: seat vault add <NAME> --kind secret|placeholder|connector"
                );
            }
            for (n, e) in &cfg.vault {
                let seats: Vec<String> = cfg
                    .seats
                    .iter()
                    .filter(|s| vault::granted(&cfg, e, &s.name))
                    .map(|s| {
                        let has = vault::has(e, n, Some(&s.name));
                        if has == vault::Has::NotNeeded {
                            s.name.clone()
                        } else {
                            format!("{} ({})", s.name, has.as_str())
                        }
                    })
                    .collect();
                outln!(
                    "{:<20} {:<12} {}",
                    n,
                    e.kind.as_str(),
                    if seats.is_empty() {
                        "granted to nobody".to_string()
                    } else {
                        seats.join(", ")
                    }
                );
            }
            Ok(0)
        }
        VaultCmd::Add {
            name,
            kind,
            grant,
            note,
            command,
            url,
            args,
        } => {
            owner_only()?;
            let kind = Kind::parse(&kind).ok_or_else(|| {
                seatwise::error::UserError::new("kind is placeholder, secret or connector")
            })?;
            if cfg.vault.contains_key(&name) {
                bail!(seatwise::error::UserError::new(format!(
                    "'{name}' is in the vault already"
                )));
            }
            write_config(|file| {
                file.set(&["vault", &name], "kind", Some(kind.as_str().into()))?;
                if !grant.is_empty() {
                    file.set(&["vault", &name], "grant", Some(strings(&grant)))?;
                }
                if let Some(n) = note {
                    file.set(&["vault", &name], "note", Some(n.into()))?;
                }
                if let Some(c) = command {
                    file.set(&["vault", &name], "command", Some(c.into()))?;
                }
                if let Some(u) = url {
                    file.set(&["vault", &name], "url", Some(u.into()))?;
                }
                if !args.is_empty() {
                    file.set(&["vault", &name], "args", Some(strings(&args)))?;
                }
                Ok(())
            })?;
            outln!("added {} '{name}'", kind.as_str());
            Ok(0)
        }
        VaultCmd::Set { name, seat, value } => {
            owner_only()?;
            let e = entry(&name)?;
            let seat = seat
                .map(|s| cfg.seat_named(&s).map(|x| x.name.clone()))
                .transpose()?;
            match e.kind {
                Kind::Connector => bail!(seatwise::error::UserError::new(format!(
                    "'{name}' is a connector: it takes its values from placeholders and secrets"
                ))),
                Kind::Placeholder => {
                    let v = match value {
                        Some(v) => v,
                        None => read_secret(&format!("value of {name}: "))?,
                    };
                    write_config(|file| {
                        match &seat {
                            Some(s) => file.set(&["vault", &name, "values"], s, Some(v.into()))?,
                            None => file.set(&["vault", &name], "value", Some(v.into()))?,
                        }
                        Ok(())
                    })?;
                }
                Kind::Secret => {
                    if value.is_some() {
                        bail!(
                            seatwise::error::UserError::new(
                                "a secret is never taken from the command line (it would stay in your history)"
                            )
                            .resolution(format!("seat vault set {name} (it asks), or pipe it in"))
                        );
                    }
                    let v = read_secret(&format!(
                        "{}value of {name} (not shown): ",
                        seat.as_ref()
                            .map(|s| format!("seat '{s}' "))
                            .unwrap_or_default()
                    ))?;
                    if v.is_empty() {
                        bail!(seatwise::error::UserError::new("nothing typed; not set"));
                    }
                    vault::store(&name, seat.as_deref(), &v)?;
                }
            }
            outln!(
                "{name}: {} value set",
                seat.map(|s| format!("seat '{s}'"))
                    .unwrap_or_else(|| "shared".into())
            );
            Ok(0)
        }
        VaultCmd::Unset { name, seat } => {
            owner_only()?;
            let e = entry(&name)?;
            let seat = seat
                .map(|s| cfg.seat_named(&s).map(|x| x.name.clone()))
                .transpose()?;
            let gone = match e.kind {
                Kind::Secret => vault::forget(&name, seat.as_deref())?,
                Kind::Placeholder => {
                    write_config(|file| {
                        match &seat {
                            Some(s) => file.set(&["vault", &name, "values"], s, None)?,
                            None => file.set(&["vault", &name], "value", None)?,
                        }
                        Ok(())
                    })?;
                    true
                }
                Kind::Connector => false,
            };
            outln!(
                "{name}: {}",
                if gone {
                    "value removed"
                } else {
                    "had no such value"
                }
            );
            Ok(0)
        }
        VaultCmd::Grant { name, to } => {
            owner_only()?;
            let i = seatwise::intent::Intent::Grant { entry: name, to };
            for line in commit(&i)? {
                outln!("{line}");
            }
            Ok(0)
        }
        VaultCmd::Revoke { name, from } => {
            owner_only()?;
            let i = seatwise::intent::Intent::Revoke { entry: name, from };
            for line in commit(&i)? {
                outln!("{line}");
            }
            Ok(0)
        }
        VaultCmd::Run { name, seat } => vault::run(&cfg, &name, &seat),
        VaultCmd::Headers { name, seat } => {
            seatwise::output::passthrough();
            outln!("{}", vault::headers(&cfg, &name, &seat)?);
            Ok(0)
        }
    }
}
