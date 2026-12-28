# Single-instance lock and graceful shutdown

Single-instance protection ensures launching `mic-toggle.exe` twice in the same Windows user session never spawns duplicate tray icons or conflicting hotkeys, and closing the app tears down every Win32/COM resource cleanly before exiting.

## Sub-features

- `single-instance-dedup` uses a per-user, per-session, Medium-IL private namespace (`TokenUser` SID + `TokenSessionId` + `WinMediumLabelSid`) so a second tray launch exits quietly with code `0` while the original instance stays alive, Low-IL processes cannot squat the lock, and CLI one-shot flags bypass the lock.
- `single-instance-error-surface` displays an error dialog and exits `1` on unexpected OS lock failures (distinct from `ERROR_ALREADY_EXISTS`).
- `graceful-shutdown` unregisters the active global hotkey (if not paused), deletes the tray icon (`NIM_DELETE`), unregisters COM audio callbacks, stops async `SoundPlayer` cues, destroys `HICON`s, calls `CoUninitialize()`, and releases the private namespace before exiting with code `0`.

## How to get to it (user POV)

- Launch `mic-toggle.exe` a second time while it is already running in the system tray.
- Right-click the tray icon and choose `Quit`, or close the hidden `MicToggleShiftZWindowClass` window via `WM_CLOSE` (both converge on `DestroyWindow` -> `WM_DESTROY`).

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `verify-mic-toggle.ps1 -Action doctor` confirms no external `mic-toggle` instance is running.

- **Run tray journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-tray`.
- **Confirm duplicate launch exits quietly.** Inspect `DUPLICATE_LAUNCH:` in `tray-proof.txt`. `exited=True` and `exitCode=0`, while the original PID remains alive for subsequent steps.
- **Confirm graceful close.** Inspect `GRACEFUL_CLOSE:` in `tray-proof.txt`. `exited=True` and `exitCode=0`.
- **Confirm cleanup preserves proof.** Run `verify-mic-toggle.ps1 -Action cleanup` and verify `tray-proof.txt` still exists at `$env:TEMP\mic-toggle-verify\proof\tray-proof.txt`.

## Gotchas

- `drive-tray` exercises graceful shutdown via `WM_CLOSE` (not by clicking the `Quit` menu item interactively), though both invoke `DestroyWindow` -> `WM_DESTROY` -> `teardown_resources()`.
- If a prior verification run aborted without `cleanup`, remove only the owned PID recorded in `$env:TEMP\mic-toggle-verify\instance.pid` via `-Action cleanup` before re-running.
- Never kill `mic-toggle` by process name in automated cleanup.
