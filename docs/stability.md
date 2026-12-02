# Stability

[← docs](README.md) · [README](../README.md)

## What 1.0 promises

From 1.0 on, these change only with a new major version:

- **Config.** The keys in [config.example.toml](../config.example.toml) and what they mean. The file carries its format
  (`version = 1`): seatwise migrates an older one when it reads it and refuses one from a newer seatwise.
- **Commands.** The commands, flags and arguments listed in [Commands](commands.md). The human-readable output is not frozen: tools
  should read `--json`.
- **JSON.** The documents in [docs/json.md](json.md) (`"schema": 1`): fields are only added.
- **Exit codes.** 0 done, 1 failed, 2 usage error, 3 refused (by the guard, or something only a person may do asked from a session), 4 no such seat, preset, group, session or handoff.
- **The hook contract** (contract 1): the `UserPromptSubmit` and `PreToolUse` hooks, the command
  `seat hook prompt|tool <seat> --contract 1`, exit 2 to block, JSON on stdout to warn or ask. A new contract can come
  with a minor release; `seat run` then puts the hooks back, and `seat doctor` names seats still on the old one.
- **Environment.** The variables seatwise reads (`SEATWISE_CONFIG`, `SEATWISE_DATA`, `SEATWISE_FORCE`,
  `SEATWISE_REVEAL`, `SEATWISE_CLAUDE`, `SEATWISE_CODEX`) and sets for a session (`SEATWISE_SEAT`, `SEATWISE_PRESET`,
  `SEATWISE_HANDOFF`).

Not covered: teams (roles, rules, the task board, the vault, `seat team`), which are experimental, the TUI, the sentinel's rules, the built-in presets and usage profiles, the settings catalog, and the
desktop app support, which follows whatever the Claude desktop app does and is best effort.
