# CLI microphone control

CLI control lets a user or script inspect and change Windows microphone mute state directly from a terminal without keeping a tray process running.

## Sub-features

- `cli-status` prints `Mic: ON (<device>)` or `Mic: MUTED (<device>)` and exits `0`.
- `cli-mute` and `cli-unmute` explicitly force mute state and verify the resulting state.
- `cli-toggle` flips the current mute state once and prints the new state.
- `cli-validation` rejects conflicting mode flags (`--status --toggle`) and tray-only flags in oneshot modes with a non-zero exit code.

## How to get to it (user POV)

- Run `target\release\mic-toggle.exe --status` (or `--toggle`, `--mute`, `--unmute`, optionally with `--all-mics`) in PowerShell or Windows Terminal.

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `target\release\mic-toggle.exe` is freshly built.
- `verify-mic-toggle.ps1 -Action doctor` reports exit code `0` and an active microphone.

- **Run CLI journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-cli`. Command exits `0` and writes `$env:TEMP\mic-toggle-verify\proof\cli-proof.txt`.
- **Confirm mute & unmute transitions.** Inspect `cli-proof.txt`. `MUTE:` reports `[0] Mic: MUTED (...)`, `UNMUTE:` reports `[0] Mic: ON (...)`, and `TOGGLE:` reports `[0] Mic: MUTED (...)`.
- **Confirm invalid flag rejection.** Inspect `CONFLICT_REJECT:` in `cli-proof.txt`. Exit code is non-zero (`1`).
- **Confirm state restoration.** Compare `INITIAL:` and `RESTORED:` in `cli-proof.txt`. Both match exactly.

## Gotchas

- `mic-toggle.exe` uses `windows_subsystem = "windows"` in release mode and attaches to the parent console via `AttachConsole`. Pipe through `Out-String` or capture stdout in scripts so PowerShell waits for exit before reading output.
- If no microphone is enabled in Windows Sound Settings, `--status` exits `1` with `No active microphone found`; do not weaken assertions to pass without a capture device.
