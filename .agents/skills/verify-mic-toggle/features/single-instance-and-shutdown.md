# Single-instance lock and graceful shutdown

Single-instance protection ensures launching `mic-toggle.exe` twice never spawns duplicate tray icons or conflicting hotkeys, and closing the app removes the tray icon and unregisters hotkeys cleanly.

## Sub-features

- `single-instance-dedup` causes a second launch in the same Medium-IL desktop session to exit quietly with code `0` while the original instance stays alive.
- `graceful-shutdown` unregisters `Shift+Z`, deletes the tray icon (`NIM_DELETE`), and releases COM callbacks inside `WM_DESTROY` before exiting with code `0`.

## How to get to it (user POV)

- Launch `mic-toggle.exe` a second time while it is already running in the system tray.
- Right-click the tray icon and choose `Quit` (or send `WM_CLOSE` to the window).

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `verify-mic-toggle.ps1 -Action doctor` confirms no external `mic-toggle` instance is running.

- **Run tray journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-tray`.
- **Confirm duplicate launch exits quietly.** Inspect `DUPLICATE_LAUNCH:` in `tray-proof.txt`. `exited=True` and `exitCode=0`, while the original PID remains alive for subsequent steps.
- **Confirm graceful close.** Inspect `GRACEFUL_CLOSE:` in `tray-proof.txt`. `exited=True` and `exitCode=0`.
- **Confirm cleanup preserves proof.** Run `verify-mic-toggle.ps1 -Action cleanup` and verify `tray-proof.txt` still exists at `$env:TEMP\mic-toggle-verify\proof\tray-proof.txt`.

## Gotchas

- If a prior verification run aborted without `cleanup`, remove only the owned PID recorded in `$env:TEMP\mic-toggle-verify\instance.pid` via `-Action cleanup` before re-running.
- Never kill `mic-toggle` by process name in automated cleanup.
