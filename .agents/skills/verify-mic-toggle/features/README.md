# `mic-toggle` verification map

This directory is the maintained source for verifying the user-facing behavior of `mic-toggle`. Read this index before driving the app, then follow the matching feature recipe.

## Baseline preconditions

- Build the release binary (`cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`).
- Confirm at least one active Windows capture microphone is present.
- Run `verify-mic-toggle.ps1 -Action doctor` and verify no external user-owned `mic-toggle` process is holding the single-instance lock before running tray journeys.
- Never kill a `mic-toggle` process by name; tear down only the PID recorded in `$env:TEMP\mic-toggle-verify\instance.pid`.

## Driving conventions

- Start every recipe from `doctor`.
- Pass `--config $env:TEMP\mic-toggle-verify\test-config.ini` (handled automatically by `verify-mic-toggle.ps1`) so verification never reads or modifies `%APPDATA%\MicToggle\config.ini`.
- Pass `--no-sound` when launching automated tray instances so verification runs silently.
- Capture initial microphone status before any mutation and restore the exact original state in `finally`.
- Do not delete proof transcripts under `$env:TEMP\mic-toggle-verify\proof` during cleanup.

## Proof and skip reporting

- CLI proof (`cli-proof.txt`) records initial status, `--mute`/`--unmute`/`--toggle`/`--default-mic`/`--all-mics`, invalid/conflicting flag rejections, `--help`, and final restored status.
- Config proof (`config-proof.txt`) records isolated `config.ini` auto-creation, UTF-8 BOM + semicolon hotkey loading, per-run CLI override non-overwrite verification, and UNC/device/empty `--config` path rejection.
- Tray proof (`tray-proof.txt`) records launched PID, `HWND`, `CONFIG_CREATED`, duplicate-launch exit code, mic state before/after left-click toggle, process liveness during and after right-click popup menu, graceful `WM_CLOSE` exit code, and restored mic status.
- Physical global hotkey presses (`Shift+Z`), interactive menu checkbox clicks (`Pause Hotkey`, `Sound Feedback`, `Mute All Microphones`, `Start with Windows`, `Quit`), and Explorer `TaskbarCreated` restarts are not driven by `verify-mic-toggle.ps1`; report them as manual/unexercised if not tested interactively.

## Features

- [CLI microphone control](./cli-control.md) covers `--status`, `--mute`, `--unmute`, `--toggle`, `--all-mics`, `--default-mic`, `--config`, `--help`, and conflicting-flag rejections.
- [Config persistence](./config-persistence.md) covers default `config.ini` creation (`mute_all_mics = true`), INI loading (including UTF-8 BOM and semicolon hotkeys), per-run CLI override isolation, and unsafe `--config` path rejection.
- [System tray interaction](./tray-interaction.md) covers tray icon state, left-click mute toggle, right-click popup menu layout/stability, and default menu states.
- [Single-instance lock and graceful shutdown](./single-instance-and-shutdown.md) covers per-user/per-session Medium-IL private namespace deduplication and clean `WM_DESTROY` teardown.
