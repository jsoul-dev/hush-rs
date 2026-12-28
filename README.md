# mic-toggle

A fast, ultra-lightweight Windows microphone mute toggle written in Rust.
Press **Shift+Z** anywhere to instantly turn your microphone(s) ON or OFF.

## Highlights

- **Global `Shift+Z` hotkey** via native Win32 `RegisterHotKey` (`MOD_NOREPEAT` so holding the key never flickers, and works even when elevated/admin apps are focused).
- **Reliable Core Audio (WASAPI) control**:
  - **Mute All Microphones is enabled by default** so every active capture device stays muted/unmuted in sync (switchable to default capture device(s) only via the tray menu or `--default-mic`).
  - Subscribes to Windows `IMMNotificationClient` and `IAudioEndpointVolumeCallback` events (filtering self-echoes via `APP_EVENT_CONTEXT`) — automatically handles unplugging/replugging headsets, Bluetooth switches, default device changes, and external mute toggles.
- **Persistent `config.ini`**:
  - Automatically saves `Mute All Microphones` and `Sound Feedback` in `%APPDATA%\MicToggle\config.ini` whenever you toggle them in the tray menu, and loads any custom `hotkey` you edit in `config.ini`.
  - `Pause Hotkey` is intentionally transient so `Shift+Z` is always active after a restart.
  - Explicit CLI flags override saved settings for that single run without overwriting `config.ini` (even if you toggle another setting in the tray).
- **Strict single-instance lock**: uses a per-user, per-session, Medium-IL Windows Private Namespace (`TokenUser` SID + session ID + `WinMediumLabelSid`) so launching `mic-toggle.exe` more than once exits quietly, Low-IL processes cannot squat the lock, and other Windows users/RDP sessions remain isolated.
- **Zero-polling, tiny footprint**: single self-contained `.exe` (~180 KB), 0% idle CPU, zero background worker threads, no external runtime or assets.
- **Native system tray icon & soft audio chime**:
  - Green mic = **ON (Live)**, Red slashed mic = **MUTED**, Gray = **No device**.
  - Left-click to toggle immediately; right-click for **Pause Hotkey**, **Sound Feedback**, **Mute All Microphones**, **Start with Windows**, and **Quit**.
  - Subtle non-blocking rising/falling chime via in-memory `PlaySoundW` (preempts cleanly on rapid toggles).

## Build & Verify

```powershell
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

The standalone executable is created at `target\release\mic-toggle.exe`.

> **Install tip:** Copy `mic-toggle.exe` into a dedicated folder such as `%LOCALAPPDATA%\Programs\MicToggle\` rather than running it directly from `%USERPROFILE%\Downloads` (standard Windows DLL search-order hygiene for `winmm.dll`).

## Configuration (`%APPDATA%\MicToggle\config.ini`)

Created automatically on first run and updated whenever you toggle settings in the tray menu:

```ini
hotkey = shift+z
sound_enabled = true
mute_all_mics = true
```

Restart `mic-toggle.exe` after editing `config.ini` by hand.

## Usage

Run `mic-toggle.exe` (double-click or run from terminal) to start it silently in the system tray.

### Optional CLI flags (per-run overrides)

```text
--hotkey <KEYS>   Override global hotkey for this run (default: shift+z, e.g. ctrl+shift+z, alt+m, f9)
--sound           Enable mute/unmute audio chime for this run
--no-sound        Disable mute/unmute audio chime for this run
--all-mics        Control all active microphones for this run (default)
--default-mic     Control only default capture device(s) for this run
--config <PATH>   Use a custom config.ini file path
--status          Print current microphone mute status and exit
--toggle          Toggle microphone mute once and exit
--mute            Mute microphone and exit
--unmute          Unmute microphone and exit
-h, --help        Show help
```

> **Note about `Shift+Z`:** Because `Shift+Z` is captured globally so it doesn't type `Z` into chats or games when muting, use **Pause Hotkey** in the tray menu (or Caps Lock + `z`, or set `hotkey = ...` in `config.ini`) if you need to type uppercase `Z`.
