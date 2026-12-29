<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/hush-rs-lockup-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/logo/hush-rs-lockup-horizontal-color.svg">
    <img alt="hush-rs" src="assets/logo/hush-rs-lockup-horizontal-color.svg" width="320">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/jsoul-dev/hush-rs/actions/workflows/ci.yml"><img src="https://github.com/jsoul-dev/hush-rs/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/jsoul-dev/hush-rs/releases"><img src="https://img.shields.io/github/v/release/jsoul-dev/hush-rs" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <a href="#installation"><img src="https://img.shields.io/badge/platform-Windows%2010%2F11-0078D6.svg" alt="Platform: Windows"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.88-orange.svg" alt="MSRV: 1.88"></a>
</p>

<p align="center">
  A fast, ultra-lightweight (~200 KB) native Windows microphone mute toggle written in Rust.<br/>
  Press <strong><code>Shift+Z</code></strong> anywhere to reliably mute or unmute your microphone(s) — zero polling, zero background worker threads, zero UAC prompts, and zero external runtimes.
</p>

---

## Features

- **Reliable global hotkey (`Shift+Z`)**: Uses native Win32 `RegisterHotKey` with `MOD_NOREPEAT` so holding the shortcut never flickers — and it works even when elevated (Administrator) apps or fullscreen games have focus.
- **Bulletproof Core Audio (WASAPI) control**:
  - **Mute All Microphones is enabled by default**, keeping every active capture device muted/unmuted in sync (switchable to default capture devices only via the tray menu or `--default-mic`).
  - Subscribes to `IMMNotificationClient` and `IAudioEndpointVolumeCallback` (filtering self-echoes via `APP_EVENT_CONTEXT`) to stay in sync across USB/Bluetooth hot-swaps, default device changes, and external mutes from Windows Settings or voice apps.
  - Automatically re-enumerates and retries once if a cached audio endpoint invalidates.
- **Native system tray & soft audio chime**:
  - Programmatic 32×32 anti-aliased tray icons (green = **ON**, red slashed = **MUTED**, gray slashed = **No device**) — no external `.ico` or `.wav` files needed.
  - Subtle non-blocking rising/falling sine chime via in-memory `PlaySoundW` that cleanly preempts on rapid toggles (toggleable in the tray menu).
  - Auto-recovers the tray icon if Windows Explorer restarts (`TaskbarCreated`).
- **Persistent `config.ini` & UAC-free autostart**:
  - Saves `Mute All Microphones` and `Sound Feedback` automatically to `%APPDATA%\hush-rs\config.ini`, and supports custom hotkeys by editing `config.ini`.
  - **Start with Windows** uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` — no Administrator rights and no UAC prompt on startup.
  - **Pause Hotkey** stays transient so your hotkey is always active again after a restart.
- **Hardened single-instance lock**: Enforces strictly one tray instance per Windows user session using a per-user, per-session, Medium-IL Windows Private Namespace (`TokenUser` SID + session ID + `WinMediumLabelSid`).
- **Tiny footprint**: Only depends on Microsoft's official `windows` crate; builds to a single ~200 KB standalone `.exe` with 0% idle CPU.

---

## Installation

### Option 1: Download Prebuilt Binary (Recommended)

1. Download `hush-rs.exe` (and verify against `SHA256SUMS.txt`) from the [Releases](https://github.com/jsoul-dev/hush-rs/releases) page.
2. Move `hush-rs.exe` into a dedicated per-user folder such as `%LOCALAPPDATA%\Programs\hush-rs\hush-rs.exe`.
3. Double-click `hush-rs.exe` to start it silently in the system tray.

> **Security note:** Avoid running `hush-rs.exe` directly from `%USERPROFILE%\Downloads`. Placing it in a private directory such as `%LOCALAPPDATA%\Programs\hush-rs\` prevents Windows DLL search-order planting for `winmm.dll`.

### Option 2: Build from Source

Requires Rust **1.88+** on Windows (`x86_64-pc-windows-msvc`):

```powershell
git clone https://github.com/jsoul-dev/hush-rs.git
cd hush-rs
cargo build --release
```

The standalone executable is written to `target\release\hush-rs.exe`.

---

## Usage

Run `hush-rs.exe` with no arguments to start it silently in the system tray.

### Tray Icon & Controls

| Indicator / Action | Behavior |
| :--- | :--- |
| **Green mic icon** | Microphone(s) **ON** (live) |
| **Red slashed mic icon** | Microphone(s) **MUTED** |
| **Gray slashed mic icon** | No active capture device found |
| **`Shift+Z`** or **Left-click** | Toggle microphone mute immediately |
| **Right-click** | Open menu: status header, `Toggle Mic`, `Pause Hotkey`, `Sound Feedback`, `Mute All Microphones`, `Start with Windows`, `Quit` |

> **Tip about `Shift+Z`:** Because `Shift+Z` is registered globally so toggling your mic doesn't type `Z` into chats or games, use **Pause Hotkey** from the tray menu, press **Caps Lock + `z`**, or customize `hotkey` in `config.ini` whenever you need uppercase `Z`.

---

## Configuration (`config.ini`)

On first tray launch, `hush-rs` automatically creates `%APPDATA%\hush-rs\config.ini`:

```ini
# hush-rs configuration
# Changes from the tray menu are saved here automatically.
# Restart hush-rs after editing this file manually.

hotkey = shift+z
sound_enabled = true
mute_all_mics = true
```

- Toggling **Sound Feedback** or **Mute All Microphones** in the tray menu atomically patches only that setting in `config.ini` (preserving manual edits and custom hotkeys).
- To change the global hotkey permanently, edit `hotkey = ...` (for example `ctrl+shift+z`, `alt+m`, `f9`, `pause`, or `ctrl+;`) and restart `hush-rs.exe`.
- Explicit CLI flags override `config.ini` **for that single run only** and never overwrite your saved config.
- `hush-rs` reflects Windows' real live microphone state at startup rather than forcing an old mute state over external changes.

---

## CLI Reference

One-shot CLI flags work even while the tray app is already running, and inherit `mute_all_mics` from `config.ini` unless overridden:

| Flag | Description |
| :--- | :--- |
| `--hotkey <KEYS>` | Override global hotkey for this run (default: `shift+z`) |
| `--sound` / `--no-sound` | Enable or disable mute/unmute audio chime for this run |
| `--all-mics` / `--default-mic` | Control all active microphones (default) or only default capture device(s) for this run |
| `--config <PATH>` | Use a custom local `config.ini` file path |
| `--status` | Print current microphone mute status (`Mic: ON` / `Mic: MUTED`) and exit |
| `--toggle` | Toggle microphone mute once and exit |
| `--mute` | Mute microphone(s) and exit |
| `--unmute` | Unmute microphone(s) and exit |
| `-h`, `--help` | Print usage help and exit |

Examples:

```powershell
# Check current mute status
hush-rs.exe --status

# Toggle mute once from a script or stream deck
hush-rs.exe --toggle

# Launch tray with a custom shortcut for this session
hush-rs.exe --hotkey ctrl+shift+m --no-sound
```

---

## Architecture & Security

`hush-rs` is split into 6 focused modules under `src/`:

- [`src/main.rs`](src/main.rs) — CLI entry point, COM STA guard, and per-user/per-session Medium-IL `InstanceLock`.
- [`src/audio.rs`](src/audio.rs) — `MicController` over an internal `CaptureBackend` seam (WASAPI production adapter + in-memory test adapter).
- [`src/tray.rs`](src/tray.rs) — Pure in-process `TrayController` state machine separated from a thin Win32 Tray Shell adapter (eliminating `RefCell` STA re-entrancy structurally).
- [`src/config.rs`](src/config.rs) — CLI parser, atomic `config.ini` patching, `CommandLineToArgvW` quoting, and `HKCU\...\Run` autostart persistence.
- [`src/hotkey.rs`](src/hotkey.rs) — Unified key table, modifier safety validation, and `RegisteredHotkey` RAII guard.
- [`src/icon.rs`](src/icon.rs) & [`src/sound.rs`](src/sound.rs) — Programmatic 32×32 ARGB GDI icons and heap-pinned `PlaySoundW` audio chimes.

See [THREAT-MODEL.md](THREAT-MODEL.md) for trust boundaries and enforced invariants, and [SECURITY.md](SECURITY.md) for reporting security issues.

---

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under the [MIT License](LICENSE).
