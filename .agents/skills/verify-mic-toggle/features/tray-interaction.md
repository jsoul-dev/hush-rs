# System tray interaction

System tray interaction lets a user see live microphone state at a glance (green = ON, red slashed = MUTED, gray slashed = No device), toggle mute with a left-click or global hotkey, and open the native context menu with a right-click without crashing or freezing.

## Sub-features

- `tray-left-click` toggles microphone mute immediately when left-clicking the tray icon and updates the icon/tooltip (playing a soft rising/falling chime when `Sound Feedback` is enabled).
- `tray-right-click-menu` opens the native popup menu on right-click (`Mic: ON/MUTED — <device>` grayed header, `Toggle Mic (<hotkey>)`, `Pause Hotkey`, `Sound Feedback`, `Mute All Microphones`, `Start with Windows`, `Quit`) and remains alive while open and after dismissal.
- `tray-defaults-and-persistence` starts with `Mute All Microphones` and `Sound Feedback` checked by default, auto-creates `config.ini` if absent, persists menu toggles to `config.ini`, keeps `Pause Hotkey` transient across restarts, and updates `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\MicToggleShiftZ` for `Start with Windows`.
- `tray-hotkey-toggle` toggles mute globally via the active hotkey (`Shift+Z` by default, or configured via `config.ini` / `--hotkey`) — manual interactive path.
- `tray-taskbar-recovery` re-adds the tray icon automatically if Windows Explorer restarts (`TaskbarCreated`).

## How to get to it (user POV)

- Double-click `mic-toggle.exe` to start it in the Windows notification area.
- Left-click the tray icon to toggle mic mute.
- Right-click the tray icon to inspect status and toggle `Pause Hotkey`, `Sound Feedback`, `Mute All Microphones`, `Start with Windows`, or choose `Quit`.
- Press `Shift+Z` (or your configured hotkey) anywhere in Windows.

## Driving it with verify-mic-toggle.ps1

Preconditions:

- `verify-mic-toggle.ps1 -Action doctor` shows an active microphone and no external user-owned `mic-toggle` instance running.

- **Run tray journey.** Run `powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\verify-mic-toggle\scripts\verify-mic-toggle.ps1 -Action drive-tray`. Command exits `0` and writes `$env:TEMP\mic-toggle-verify\proof\tray-proof.txt` using an isolated `--config` file and `--no-sound`.
- **Confirm default `config.ini` creation.** Inspect `CONFIG_CREATED:` in `tray-proof.txt`. Reports `exists=True` with `mute_all_mics = true` and `sound_enabled = true`.
- **Confirm left-click toggle.** Inspect `INITIAL_MIC:` and `AFTER_LEFT_CLICK:` in `tray-proof.txt`. The state flipped (`ON` <-> `MUTED`).
- **Confirm right-click menu stability.** Inspect `RIGHT_CLICK_MENU:` in `tray-proof.txt`. Both `aliveDuring=True` and `aliveAfter=True` are recorded.
- **Confirm restoration & cleanup.** Run `verify-mic-toggle.ps1 -Action cleanup` and verify `RESTORED_MIC:` matches `INITIAL_MIC:` and `tray-proof.txt` still exists.

## Gotchas

- `TrackPopupMenu` runs a nested Win32 modal message loop; any `RefCell` borrow held across it causes an immediate silent abort in release builds. Always verify `aliveDuring=True` and `aliveAfter=True`.
- `drive-tray` drives tray icon messages via `PostMessageW`; it does not press physical `Shift+Z` keys or click individual menu checkboxes. Report those paths as manual/unexercised unless tested interactively.
- Interactively toggling `Start with Windows` writes or deletes the real `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\MicToggleShiftZ` value (including `--config <path>` if launched with `--config`); restore it if tested manually.
