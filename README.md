# mic-toggle

A fast, ultra-lightweight Windows microphone mute toggle written in Rust.
Press **Shift+Z** anywhere to instantly turn your microphone ON or OFF.

## Highlights

- **Global `Shift+Z` hotkey** via native Win32 `RegisterHotKey` (`MOD_NOREPEAT` so holding the key never flickers, and works even when elevated/admin apps are focused).
- **Reliable Core Audio (WASAPI) control**:
  - Controls both Default Console and Default Communications capture devices in sync (or every active microphone via the tray menu / `--all-mics`).
  - Subscribes to Windows `IMMNotificationClient` and `IAudioEndpointVolumeCallback` events — automatically handles unplugging/replugging headsets, Bluetooth switches, default device changes, and external mute toggles (e.g., Windows Settings or Discord).
- **Zero-polling, tiny footprint**: single self-contained `.exe` (~200 KB), 0% idle CPU, ~2 MB RAM, no external runtime or assets.
- **Native system tray icon**:
  - Green mic = **ON (Live)**, Red slashed mic = **MUTED**, Gray = **No device**.
  - Left-click to toggle immediately.
  - Right-click for **Pause Hotkey** (useful whenever you want to type capital `Z`), **Sound Feedback**, **Mute All Microphones**, **Start with Windows**, and **Quit**.
- **Soft non-blocking audio chime**: subtle rising tone for Mic ON, falling tone for Mic OFF (toggleable).

## Build

```powershell
cargo build --release
```

The standalone executable is created at `target\release\mic-toggle.exe`.

## Usage

Run `target\release\mic-toggle.exe` (double-click or run from terminal) to start it silently in the system tray.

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

> **Note about `Shift+Z`:** Because `Shift+Z` is registered as a global shortcut so it doesn't type `Z` into chats or games when muting, use **Pause Hotkey** in the tray menu (or Caps Lock + `z`, or `--hotkey <other>`) if you need to type uppercase `Z`.
