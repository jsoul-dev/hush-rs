# mic-toggle

A fast, ultra-lightweight Windows microphone mute toggle written in Rust.
Press **Shift+Z** anywhere to instantly turn your microphone ON or OFF.

## Highlights

- **Global `Shift+Z` hotkey** via native Win32 `RegisterHotKey` (`MOD_NOREPEAT` so holding the key never flickers, and works even when elevated/admin apps are focused).
- **Reliable Core Audio (WASAPI) control**:
  - Controls both Default Console and Default Communications capture devices in sync (or every active microphone via the tray menu / `--all-mics`).
  - Subscribes to Windows `IMMNotificationClient` and `IAudioEndpointVolumeCallback` events (filtering self-echoes via `APP_EVENT_CONTEXT`) — automatically handles unplugging/replugging headsets, Bluetooth switches, default device changes, and external mute toggles.
- **Zero-polling, tiny footprint**: single self-contained `.exe` (~190 KB), 0% idle CPU, zero background worker threads, no external runtime or assets.
- **Native system tray icon**:
  - Green mic = **ON (Live)**, Red slashed mic = **MUTED**, Gray = **No device**.
  - Left-click to toggle immediately.
  - Right-click for **Pause Hotkey** (useful whenever you want to type capital `Z`), **Sound Feedback**, **Mute All Microphones**, **Start with Windows**, and **Quit**.
  - Toggling **Sound Feedback** or **Mute All Microphones** automatically updates the Windows Startup entry if **Start with Windows** is enabled.
- **Soft non-blocking audio chime**: subtle rising tone for Mic ON, falling tone for Mic OFF via in-memory `PlaySoundW` (preempts cleanly on rapid toggles).
- **Hardened single-instance lock**: uses a Medium-IL Windows Private Namespace so duplicate launches exit quietly and sandboxed Low-IL processes cannot squat the lock.

## Build & Verify

```powershell
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

The standalone executable is created at `target\release\mic-toggle.exe`.

> **Install tip:** Copy `mic-toggle.exe` into a dedicated folder such as `%LOCALAPPDATA%\Programs\MicToggle\` rather than running it directly from `%USERPROFILE%\Downloads` (standard Windows DLL search-order hygiene for `winmm.dll`).

## Usage

Run `mic-toggle.exe` (double-click or run from terminal) to start it silently in the system tray.

### Optional CLI flags

```text
--hotkey <KEYS>   Custom global hotkey (default: shift+z, e.g. ctrl+shift+z, alt+m, f9)
--no-sound        Disable mute/unmute audio feedback chime
--all-mics        Control all active microphones instead of default device(s)
--status          Print current microphone mute status and exit
--toggle          Toggle microphone mute once and exit
--mute            Mute microphone and exit
--unmute          Unmute microphone and exit
-h, --help        Show help
```

> **Note about `Shift+Z`:** Because `Shift+Z` is captured globally so it doesn't type `Z` into chats or games when muting, use **Pause Hotkey** in the tray menu (or Caps Lock + `z`, or `--hotkey <other>`) if you need to type uppercase `Z`.
