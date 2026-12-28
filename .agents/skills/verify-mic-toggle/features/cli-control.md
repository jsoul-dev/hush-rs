# CLI microphone control

CLI control lets a user or script inspect and change Windows microphone mute state directly from a terminal without keeping a tray process running, and works even while the tray app is already active.

## Sub-features

- `cli-status` prints `Mic: ON (<device>)` / `Mic: MUTED (<device>)` (omitting `(<device>)` if a friendly name is unavailable) and exits `0`.
- `cli-mute` and `cli-unmute` explicitly force mute state across the active scope and print the verified resulting state.
- `cli-toggle` flips the current mute state once (any live mic in scope -> all muted; all muted -> all live) and prints the new state.
- `cli-scope-and-config` defaults to all active microphones (`--all-mics`), loads `mute_all_mics` from `%APPDATA%\MicToggle\config.ini` (or `--config <PATH>`), and allows per-run overrides via `--all-mics` or `--default-mic`.
- `cli-validation` exits `1` with `error:` + usage text on conflicting modes (`--status --toggle`), conflicting scope/sound flags (`--all-mics --default-mic`, `--sound --no-sound`), tray-only flags combined with oneshot modes (`--sound`, `--no-sound`, `--hotkey`), invalid hotkeys, or empty/unsafe `--config` paths.

## How to get to it (user POV)

- Run `target\release\mic-toggle.exe --status` (or `--toggle`, `--mute`, `--unmute`, `--help`) in PowerShell or Windows Terminal.
- Override scope per run with `--default-mic` (default capture devices only) or `--all-mics` (all active capture devices, default).
- Point to an alternate local config file with `--config <PATH>`.

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `target\release\mic-toggle.exe` is freshly built.
- `verify-mic-toggle.ps1 -Action doctor` reports exit code `0` and an active microphone.

- **Run CLI journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-cli`. Command exits `0` and writes `$env:TEMP\mic-toggle-verify\proof\cli-proof.txt` using an isolated `--config` file.
- **Confirm mute, unmute, toggle, and scope flags.** Inspect `cli-proof.txt`. `MUTE:` reports `[0] Mic: MUTED`, `UNMUTE:` reports `[0] Mic: ON`, `TOGGLE:` reports `[0] Mic: MUTED`, and both `DEFAULT_MIC_STATUS:` and `ALL_MICS_STATUS:` exit `0`.
- **Confirm flag conflict rejections & help.** Inspect `CONFLICT_*:` lines in `cli-proof.txt` (`--status --toggle`, `--all-mics --default-mic`, `--sound --no-sound`, `--status --no-sound`, `--toggle --hotkey shift+z`). Every conflict exits `1`, while `HELP:` exits `0` and mentions `--default-mic`, `--sound`, and `--config`.
- **Confirm state restoration.** Compare `INITIAL:` and `RESTORED:` in `cli-proof.txt`. Both match exactly.

## Gotchas

- `mic-toggle.exe` uses `windows_subsystem = "windows"` in release mode and attaches to the parent console via `AttachConsole`. Pipe through `Out-String` or capture stdout in scripts so PowerShell waits for exit before reading output.
- Oneshot CLI commands bypass the single-instance lock, so they can be run while the tray app is active.
- If no microphone is enabled in Windows Sound Settings, `--status` exits `1` with `No active microphone found`; do not weaken assertions to pass without a capture device.
