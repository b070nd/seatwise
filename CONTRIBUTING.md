# Contributing to seatwise

Thanks for your interest in seatwise. This document explains how to build and test the project, how the code is laid
out, and what we expect from contributions.

## Build and test

seatwise is one Rust crate at the repository root. The binary is `seat`.

```sh
cargo build
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`./build.sh` builds the latest release and installs it as your `seat`; `./build.sh 0.18.1` a given release, `main`
origin's main, `.` the checkout (`--help` lists how; `scripts/install.sh` does the work). `./build.sh dev` only builds
`./seat` from the working tree (release profile). `./build.sh tag` builds the tag on HEAD into `dist/` and refuses a
working tree with changes or a tag that doesn't match `Cargo.toml`.

CI runs the same checks on Linux, macOS and Windows, plus `cargo audit` and `cargo package`.
A pull request that changes `Cargo.toml`, `Cargo.lock` or the release workflows also runs `release-preflight`: it
builds and packs the release binaries for all six release targets with the release's own workflow
(`.github/workflows/build-release.yml`), checks each archive with `scripts/check-release-archive.sh`, starts the ones
the runner can execute, and publishes nothing. It can be started by hand from the Actions tab too.
Windows x64 builds in CI and releases use one pinned NASM (`.github/actions/setup-nasm`: the version and the
installer's SHA-256 are in that file), checked before it runs, and may not fall back to prebuilt assembly. The preflight
also runs `cargo install` on Windows x64 without any NASM, as a user would.

Tests never touch your real setup. Every location seatwise uses can be moved with an environment variable
(`SEATWISE_CONFIG`, `SEATWISE_DATA`, `SEATWISE_HOME`, see `src/paths.rs`), and the integration tests in `tests/cli.rs`
run the `seat` binary against temporary folders with fake `claude` and `codex` binaries. Tests only talk to localhost.

## Repository layout

- `src/` has one module per concern; [docs/architecture.md](docs/architecture.md) maps them.
- `src/main.rs` starts the program, `src/cli/` holds the commands by area; `src/lib.rs` lists the modules.
- `skills/` holds the skills `seat skills install` puts into a seat. They are embedded in the binary.
- `tests/cli.rs` has the end-to-end tests.
- `config.example.toml` documents every option. Update it with the code.
- `catalog/claude-code.toml` is the settings catalog, taken from Claude Code's settings and env-var docs. When Claude
  Code adds or changes a setting, update the entry (type, values, `scopes`, `stability`) and `CHECKED` in
  `src/catalog.rs`. Add a `[[rule]]` for a documented combination. `scripts/refresh-catalog-keys.sh` rewrites
  `catalog/claude-code-keys.txt`, the vendored list of documented keys; `cargo test` fails for each one the catalog
  lacks.
- `docs/` has the user guide (one page per topic, indexed in `docs/README.md`), the architecture and the security
  model. The README is the front page: keep it short, and put details in `docs/`.

## Conventions

- Read [PROTOCOL.md](PROTOCOL.md) first: how to judge evidence and state in this codebase, and what has gone wrong
  before.
- Keep pull requests small and focused. One change per pull request is easier to review than several.
- Add tests for every behavior change, at the level a user sees it when you can (`tests/cli.rs`).
- Keep seatwise generic. A feature has to make sense for any set of seats and folders, not one particular setup.
  Defaults change nothing until the user opts in: enforcement is off, link handling is the system default.
- Account identifiers stay on the user's computer. Never print org UUIDs, org names, emails or account ids where an
  agent can read them (hook messages, skill output), never send a token anywhere but the agent vendor's own endpoint,
  and never log or store tokens. New output goes through the redaction in `src/privacy.rs`.
- Write comments in plain, concise English. Explain why the code does something when that is not obvious. Do not
  restate what the code says.
- Do not add a new dependency without discussing it first in an issue.
- Never commit secrets, org UUIDs, emails or private folder names. Use placeholders such as `example.com` and
  `~/code/app` in fixtures and examples.
- Add a line under `## [Unreleased]` in CHANGELOG.md for anything a user would notice.

## Merging (maintainers)

`main` only moves forward: nobody can force-push to it or delete it. Changes arrive through pull requests that pass
`test`, `audit` and `package`. A maintainer merges a green pull request with

```sh
scripts/merge-pr.sh <number>
```

which fast-forwards `main` to the pull request's head commit, so the commits keep the author and committer they were
tested with. The merge button would add the maintainer's own identity to every merged commit, so don't use it. If
`main` moved on in the meantime, rebase the branch onto it and wait for the checks again.

## Releasing

0. Check by hand that a signed-in session still fires the hooks, on the latest Claude Code: on a `strict` seat, ask the
   session to read a file in another seat's folder (blocked, and listed by `seat log`) and to run
   `SEATWISE_FORCE=1 claude -p hi` (blocked). Look at the latest `host-compat` run too.
1. Move the Unreleased entries in CHANGELOG.md under a new `## [x.y.z] - YYYY-MM-DD` heading and set `version` in
   `Cargo.toml` to the same number.
2. Merge that, then tag the commit `vx.y.z` and push the tag. The release workflow checks that the tag, `Cargo.toml` and
   the changelog agree, builds binaries for Linux, macOS and Windows (x86_64 and arm64) with the same workflow as the preflight, checks
   each archive, and publishes them with checksums, build provenance and the changelog section as notes.
   A tag like `vx.y.z-rc.1` becomes a prerelease, and never the latest release.
3. Publish the same commit to crates.io: with the tag checked out and a clean working tree, run
   `cargo publish --locked`. A published version can't be replaced, only yanked, so check the release first.

An urgent security fix goes out alone, without what is under Unreleased: as a branch from the last release's tag, which
gets into `main` by a pull request afterwards.

A release waits when one of the five rules in [PROTOCOL.md](PROTOCOL.md) is broken. For example: an ordinary command
deletes or replaces what is somebody else's, a `strict` start uses another account than the one that was checked, an
update changes which account a project belongs to, or a command that deletes says it is done and isn't. It also waits when
the README's first hour doesn't work with the released binary. Other findings don't hold it up. Before 1.0, and whenever one of these parts changed, also
look at the following with the released binary, and bring "What has been seen in real use" in
[docs/stability.md](docs/stability.md) up to date:

- the README's first hour on a computer or user without Claude Code accounts;
- an update of a setup that is in use, and that each project still belongs to the same seat;
- a start in the wrong project, in the right one, and with a login for another organization;
- `seat remove` and `seat uninstall`: the accounts, projects and files of your own are still there;
- one of them stopped halfway and run again.
