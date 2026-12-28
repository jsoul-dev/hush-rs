# `mic-toggle` verification map

This directory is the maintained source for verifying the user-facing behavior of `mic-toggle`. Read this index before driving the app, then follow the matching feature recipe.

## Baseline preconditions

- Build the release binary (`cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`).
- Confirm at least one active Windows capture microphone is present.
- Run `verify-mic-toggle.ps1 -Action doctor` and verify no external user-owned `mic-toggle` process is holding the single-instance lock before running tray journeys.
- Never kill a `mic-toggle` process by name; tear down only the PID recorded in `$env:TEMP\mic-toggle-verify\instance.pid`.

## Driving conventions

- Start every recipe from `doctor`.
- Pass `--no-sound` when launching automated tray instances so verification runs silently.
- Capture initial microphone status before any mutation and restore the exact original state in `finally`.
- Do not delete proof transcripts under `$env:TEMP\mic-toggle-verify\proof` during cleanup.

## Proof and skip reporting

- CLI proof (`cli-proof.txt`) records initial status, every command + exit code + stdout, invalid flag rejection, and final restored status.
- Tray proof (`tray-proof.txt`) records launched PID, `HWND`, duplicate-launch exit code, mic state before/after left-click toggle, process liveness during and after right-click popup menu, graceful `WM_CLOSE` exit code, and restored mic status.
- Physical global hotkey presses (`Shift+Z`) are not synthesized by `PostMessage`; report them as manual/unexercised if not tested interactively.

## Features

- [CLI microphone control](./cli-control.md) covers `--status`, `--mute`, `--unmute`, `--toggle`, `--all-mics`, `--default-mic`, and invalid flag rejection.
- [System tray interaction](./tray-interaction.md) covers left-click mute toggle, right-click context menu stability, and default `config.ini` creation (`mute_all_mics = true`).
- [Single-instance lock and graceful shutdown](./single-instance-and-shutdown.md) covers Medium-IL private namespace + mutex deduplication and clean `WM_DESTROY` exit.
