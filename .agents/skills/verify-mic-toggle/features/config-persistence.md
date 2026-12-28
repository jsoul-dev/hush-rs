# Config persistence

Config persistence automatically creates and reads `%APPDATA%\MicToggle\config.ini` (or a custom local file via `--config <PATH>`) so `Mute All Microphones` (default ON), `Sound Feedback` (default ON), and custom `hotkey` survive restarts, while keeping per-run CLI flags non-destructive.

## Sub-features

- `config-auto-create` atomically creates `config.ini` with clean defaults (`hotkey = shift+z`, `sound_enabled = true`, `mute_all_mics = true`) on first tray startup without writing per-run CLI overrides into the file.
- `config-ini-loading` loads `hotkey`, `sound_enabled`, and `mute_all_mics` from `config.ini`, tolerating UTF-8 BOMs, `[section]` headers, `#`/`;` comments, and semicolon hotkeys (`ctrl+;`), while falling back to defaults on invalid entries.
- `config-cli-isolation` applies explicit CLI flags (`--hotkey`, `--sound`/`--no-sound`, `--all-mics`/`--default-mic`) for the current invocation only without overwriting `config.ini`.
- `config-tray-patch` updates only the single toggled field (`sound_enabled` or `mute_all_mics`) via a unique sibling temp file and atomic rename when toggled in the tray menu; `Pause Hotkey` is transient and never persisted.
- `config-path-safety` rejects empty paths, control characters, UNC network paths (`\\server\share\...`), and Windows device namespace paths (`\\.\...`) passed to `--config`.

## How to get to it (user POV)

- Launch `mic-toggle.exe` once to generate `%APPDATA%\MicToggle\config.ini`.
- Toggle `Sound Feedback` or `Mute All Microphones` in the tray right-click menu to save immediately.
- Edit `%APPDATA%\MicToggle\config.ini` in Notepad (e.g. `hotkey = ctrl+shift+m`) and restart `mic-toggle.exe`.
- Pass `--config <local-path>` to use a separate config file.

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `target\release\mic-toggle.exe` is freshly built.
- `verify-mic-toggle.ps1 -Action doctor` reports an active microphone and no external `mic-toggle` process running.

- **Run config journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-config`. Command exits `0` and writes `$env:TEMP\mic-toggle-verify\proof\config-proof.txt`.
- **Confirm clean default creation under CLI override.** Inspect `DEFAULT_CREATE:` in `config-proof.txt`. Launching with `--no-sound --config <temp>` creates the file with `sound_enabled = true` and `mute_all_mics = true` (proving `--no-sound` did not overwrite defaults).
- **Confirm UTF-8 BOM + semicolon hotkey + CLI override preservation.** Inspect `BOM_CONFIG_LOAD:` in `config-proof.txt`. Pre-seeding a UTF-8 BOM file with `hotkey = ctrl+;` and `mute_all_mics = false` loads cleanly (`--status` exits `0`), and passing `--all-mics` leaves the file bytes unchanged (`FILE_UNCHANGED=True`).
- **Confirm unsafe `--config` rejections.** Inspect `REJECT_UNC:`, `REJECT_DEVICE:`, and `REJECT_EMPTY:` in `config-proof.txt`. All exit `1`.

## Gotchas

- Always pass `--config` pointing inside `$env:TEMP\mic-toggle-verify\` during automated verification so the user's real `%APPDATA%\MicToggle\config.ini` is never modified.
- `config.ini` reads are capped at 64 KiB and require a regular file; manual edits take effect after restarting `mic-toggle.exe`.
- Clicking tray menu checkboxes (`Sound Feedback` / `Mute All Microphones`) to verify live disk patching requires interactive menu selection (the single-field patch logic is also covered by unit tests in `src/config.rs` and `src/tray.rs`).
