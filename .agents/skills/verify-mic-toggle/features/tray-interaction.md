# System tray interaction

System tray interaction lets a user see live microphone state at a glance, toggle mute with a left-click, and open the context menu with a right-click without crashing or freezing.

## Sub-features

- `tray-left-click` toggles microphone mute immediately when left-clicking the tray icon.
- `tray-right-click-menu` opens the native popup menu on right-click and remains alive while open and after dismissal.
- `tray-hotkey-toggle` toggles mute globally via `Shift+Z` (manual interactive path).

## How to get to it (user POV)

- Double-click `mic-toggle.exe` to start it in the Windows notification area.
- Left-click the tray icon to toggle mic mute.
- Right-click the tray icon to open the menu (`Toggle Mic`, `Pause Hotkey`, `Sound Feedback`, `Mute All Microphones`, `Start with Windows`, `Quit`).
- Press `Shift+Z` anywhere in Windows.

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `verify-mic-toggle.ps1 -Action doctor` shows an active microphone and no external user-owned `mic-toggle` instance running.

- **Run tray journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-tray`. Command exits `0` and writes `$env:TEMP\mic-toggle-verify\proof\tray-proof.txt`.
- **Confirm left-click toggle.** Inspect `INITIAL_MIC:` and `AFTER_LEFT_CLICK:` in `tray-proof.txt`. The state flipped (`ON` <-> `MUTED`).
- **Confirm right-click menu stability.** Inspect `RIGHT_CLICK_MENU:` in `tray-proof.txt`. Both `aliveDuring=True` and `aliveAfter=True` are recorded.
- **Confirm restoration & cleanup.** Run `verify-mic-toggle.ps1 -Action cleanup` and verify `RESTORED_MIC:` matches `INITIAL_MIC:` and `tray-proof.txt` still exists.

## Gotchas

- `TrackPopupMenu` runs a nested Win32 modal message loop; any `RefCell` borrow held across it causes an immediate silent abort in release builds. Always verify `aliveDuring=True` and `aliveAfter=True`.
- `drive-tray` drives tray icon messages via `PostMessageW`; it does not press physical `Shift+Z` keys. Report physical hotkey press separately if tested manually.
