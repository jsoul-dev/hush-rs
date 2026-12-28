---
name: verify-mic-toggle
description: Drive and verify the real mic-toggle Windows executable end-to-end (CLI mute/status, config.ini defaults and persistence, system tray left-click and right-click modal menu, single-instance lock, and clean shutdown) and capture proof transcripts without mutating the user's microphone state or %APPDATA%\MicToggle\config.ini permanently.
---

# Verify `mic-toggle`

Scripted real-user verification harness for `mic-toggle` (native Windows Win32 tray + Core Audio WASAPI binary).

## Launch

Build the release binary first (must pass lints and tests):

```powershell
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

The built binary is `target\release\mic-toggle.exe`.

**Isolation note:** `mic-toggle` enforces a per-user, per-session, Medium-IL single-instance private namespace (`TokenUser` SID + session ID + `WinMediumLabelSid`) and controls the real Windows microphone. Only one tray instance can run per Windows user session. **Never kill an existing user-owned `mic-toggle` process without asking**; if `doctor` reports an unowned instance is already running, refuse to double-drive tray tests and report the conflict (CLI `--status` is read-only and always safe). All automated verification drives pass `--config $env:TEMP\mic-toggle-verify\test-config.ini` so `%APPDATA%\MicToggle\config.ini` is never touched.

Start a verification-owned tray instance (clears stale temp config and records PID in `$env:TEMP\mic-toggle-verify\instance.pid`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action launch -EvidenceDir "$env:TEMP\mic-toggle-verify\proof"
```

Ready condition: `MicToggleShiftZWindowClass` (`"Mic Toggle"`) exists as a live Win32 window owned by the launched PID.

## Doctor

Run this read-only check before driving any feature:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action doctor
```

Verifies:
- `target\release\mic-toggle.exe` exists and reports its byte size and timestamp.
- Active Windows capture microphone is readable via `mic-toggle.exe --status`.
- Reports whether any `mic-toggle` process is currently running (distinguishing verification-owned PID vs. external user instance).

## Drive

Read the maintained feature map in [features/README.md](./features/README.md) first, then run the helper actions against the real binary:

- **CLI mute/unmute/toggle/status, scope overrides, and flag validation** (isolated temp config; saves and restores original mic state):
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-cli -EvidenceDir "$env:TEMP\mic-toggle-verify\proof"
  ```
- **Config persistence, BOM/semicolon parsing, per-run CLI non-overwrite, and unsafe `--config` path rejection**:
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-config -EvidenceDir "$env:TEMP\mic-toggle-verify\proof"
  ```
- **Tray left-click, right-click modal menu, default `config.ini` creation, duplicate launch, and graceful close** (saves and restores original mic state):
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-tray -EvidenceDir "$env:TEMP\mic-toggle-verify\proof"
  ```

## Evidence

Proof transcripts are written to `<EvidenceDir>` (default: `$env:TEMP\mic-toggle-verify\proof`):

- `cli-proof.txt` — exact commands, stdout, exit codes, initial state, `--mute`/`--unmute`/`--toggle`/`--default-mic`/`--all-mics`, all conflicting-flag rejections, and verified restored state.
- `config-proof.txt` — default `config.ini` auto-creation (`mute_all_mics = true`, `sound_enabled = true`), UTF-8 BOM + semicolon hotkey (`ctrl+;`) loading, per-run CLI override preserving file bytes unchanged, and UNC/device/empty `--config` rejections.
- `tray-proof.txt` — launched PID, `HWND`, `CONFIG_CREATED`, duplicate-instance exit code, mic state before/after simulated tray left-click (`WM_LBUTTONUP`), process liveness during and after tray right-click modal menu (`WM_RBUTTONUP` + `WM_CANCELMODE`), graceful `WM_CLOSE` exit code, and verified restored mic state.

Proof standards:
- Drive the compiled `target\release\mic-toggle.exe`, never test-only stubs.
- Record initial state, every action + resulting state, and confirm original microphone state is restored via a final `--status` read.
- Never claim a skipped entry point (such as physical keyboard `Shift+Z` press, interactive `Quit` menu click, or `Start with Windows` HKCU Run toggling) as verified when not directly exercised.

## Cleanup

Tear down only the instance started by this verification run (reads `$env:TEMP\mic-toggle-verify\instance.pid` — never kills by process name), deletes scratch temp config files, and preserves `<EvidenceDir>`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action cleanup -EvidenceDir "$env:TEMP\mic-toggle-verify\proof"
```

After cleanup, verify the proof files in `<EvidenceDir>` still exist.

## Helpers

- [scripts/verify-mic-toggle.ps1](./scripts/verify-mic-toggle.ps1) — self-contained PowerShell harness implementing `-Action doctor | launch | drive-cli | drive-config | drive-tray | cleanup` with `-EvidenceDir <path>` and optional `-Binary <path>`.
