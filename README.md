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
  A fast, ultra-lightweight (~360 KB) native Windows microphone mute toggle &amp; Push-to-Talk utility written in Rust.<br/>
  Press <strong><code>Shift+Z</code></strong> (or any custom key / mouse side button) anywhere to reliably mute or unmute your microphone(s) — with custom WAV cues, an anti-cheat-safe top-left OSD, verified updates, zero UAC prompts, and zero external runtimes.
</p>

---

## Features

- **Flexible global hotkey (`Shift+Z` default) + live Hotkey Capture**:
  - Change your hotkey anytime from the tray menu (**Hotkey: …**) by pressing any key, modifier combo (`Shift+Z`, `Ctrl+X`, `Alt+X`, `Win+S`), single bare key (`V`, `CapsLock`, `RAlt`, `F9`), or mouse side button (`Mouse4`, `Mouse5`, `Mouse3`) — saved automatically to `config.ini` only after binding succeeds.
  - Uses native Win32 `RegisterHotKey` (`MOD_NOREPEAT`) for standard keyboard combos in Toggle mode (zero hooks in the default setup), and automatically switches to an ultra-lightweight pass-through low-level hook (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`) when Push-to-Talk, bare single keys, or mouse buttons are used.
- **Toggle & Push-to-Talk modes**:
  - **Toggle** is enabled by default; switch to **Push-to-Talk** anytime from **Mode ▸ Push-to-Talk** using the exact same hotkey.
  - Push-to-Talk automatically mutes when enabled, unmutes while holding the hotkey (even while holding `Shift`/`Ctrl` to sprint or crouch in games), includes a smooth 150 ms release tail, and runs a 300 ms UIPI watchdog so dropped key-ups across UAC/Admin/Lock Screen can never stick your mic open.
- **Bulletproof Core Audio (WASAPI) control**:
  - **Mute All Microphones is enabled by default**, keeping every active capture device muted/unmuted in sync (switchable to default capture devices only via the tray menu or `--default-mic`).
  - Subscribes to `IMMNotificationClient` and `IAudioEndpointVolumeCallback` (filtering self-echoes via `APP_EVENT_CONTEXT`) to stay in sync across USB/Bluetooth hot-swaps, default device changes, and external mutes from Windows Settings or voice apps.
  - Automatically re-enumerates and retries once if a cached audio endpoint invalidates.
- **Native system tray, custom sound cues & volume control**:
  - Programmatic 32×32 transparent anti-aliased tray icons (green = **ON**, red slashed = **MUTED**, gray slashed = **No device**) — no external `.ico` or `.wav` files required.
  - Built-in subtle rising/falling sine chimes via in-memory `PlaySoundW` (`50%` default volume), plus optional **custom `.wav` files** for Mute and Unmute cues (**Sound ▸ Set Mute Sound… / Set Unmute Sound…**) and **volume control** (`25%`, `50%`, `75%`, `100%`, or any `0–100` in `config.ini`). Missing/invalid custom files automatically fall back to the built-in chimes.
  - Auto-recovers the tray icon if Windows Explorer restarts (`TaskbarCreated`).
- **On-Screen Status Overlay (OSD)**:
  - **ON by default** (toggleable via **Show On-Screen Status** in the tray menu) — displays a compact, auto-sized, click-through, non-focus-stealing translucent pill inset from the top-left of your primary monitor (`Mic ON` / `Mic MUTED`).
  - Anti-cheat-safe native Win32 topmost layered window (zero DLL injection) that renders over desktop apps, borderless-windowed games, and modern DX12/Windows 11 fullscreen games.
- **SHA-256 verified built-in updater**:
  - Checks GitHub Releases asynchronously once on startup (**Updates ▸ Check on Startup**, ON by default) or on demand (**Updates ▸ Check for Updates Now…**) over Windows native WinHTTP (`https://` strict GitHub host allowlist).
  - Downloads `SHA256SUMS.txt` + the matching installer or portable ZIP, verifies the SHA-256 digest via Windows CNG (`BCrypt`) before applying anything, and seamlessly updates either Setup or Portable installs.
- **Persistent `config.ini` & UAC-free autostart**:
  - Saves tray changes atomically to `%APPDATA%\hush-rs\config.ini` without clobbering unrelated fields or leaking per-run CLI overrides.
  - **Start with Windows** uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` — no Administrator rights and no UAC prompt on startup.
  - **Pause Hotkey** stays transient so your hotkey is always active again after a restart.
- **Hardened single-instance lock**: Enforces strictly one tray instance per Windows user session using a per-user, per-session, Medium-IL Windows Private Namespace (`TokenUser` SID + session ID + `WinMediumLabelSid`).
- **Tiny footprint**: Only depends on Microsoft's official `windows` crate; builds to a single ~360 KB standalone `.exe` with 0% idle CPU.

---

## Installation

Grab the latest release from the [Releases](https://github.com/jsoul-dev/hush-rs/releases) page (see [CHANGELOG.md](CHANGELOG.md) for full release history):

### Option 1: Windows Setup Installer (Recommended)

1. Download `hush-rs-vX.Y.Z-windows-x64-setup.exe` (and verify against `SHA256SUMS.txt`).
2. Run the installer — it installs per-user into `%LOCALAPPDATA%\Programs\hush-rs\` with **no UAC prompt**, adds a Start Menu shortcut, and registers a clean uninstaller under Windows **Settings → Apps**.

### Option 2: Portable ZIP

1. Download `hush-rs-vX.Y.Z-windows-x64-portable.zip` (and verify against `SHA256SUMS.txt`).
2. Extract to a private per-user folder such as `%LOCALAPPDATA%\Programs\hush-rs\`.
3. Double-click `hush-rs.exe` to run silently in the system tray.

> **Security note:** Avoid running `hush-rs.exe` directly from `%USERPROFILE%\Downloads`. Placing it in a private directory such as `%LOCALAPPDATA%\Programs\hush-rs\` prevents Windows DLL search-order planting for `winmm.dll`.

### Option 3: Build from Source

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
| **`Shift+Z`** (or custom hotkey) / **Left-click** | Toggle mic (or hold to talk in Push-to-Talk mode) |
| **Right-click** | Open menu: status header, `Mode (Toggle/Push-to-Talk) ▸`, `Hotkey: …`, `Pause Hotkey`, `Sound (50%) ▸` (toggle, `Volume ▸`, custom Mute/Unmute `.wav`, reset), `Show On-Screen Status`, `Mute All Microphones`, `Start with Windows`, `Updates ▸` (`Check for Updates Now…`, `Check on Startup`), version label, `Quit` |

> **Tip about `Shift+Z`:** Because `Shift+Z` is registered globally so toggling your mic doesn't type `Z` into chats or games, use **Pause Hotkey**, press **Caps Lock + `z`**, or click **Hotkey: …** in the tray menu to bind any key or mouse side button you prefer.

---

## Configuration (`config.ini`)

On first tray launch, `hush-rs` automatically creates `%APPDATA%\hush-rs\config.ini`:

```ini
# hush-rs configuration
# Changes from the tray menu are saved here automatically.
# Restart hush-rs after editing this file manually.

hotkey = shift+z
mode = toggle
sound_enabled = true
sound_volume = 50
mute_sound =
unmute_sound =
mute_all_mics = true
osd_enabled = true
check_updates = true
```

- Every tray menu change atomically patches only that setting in `config.ini` (preserving manual edits).
- You can bind modifier combos (`shift+z`, `ctrl+shift+m`, `ctrl+;`), single keys (`v`, `capslock`, `ralt`, `f9`, `pause`), or mouse buttons (`mouse4`, `mouse5`, `mouse3`) via **Change Hotkey…** or `config.ini`.
- Explicit CLI flags override `config.ini` **for that single run only** and never overwrite your saved config.
- In default **Toggle** mode, `hush-rs` reflects Windows' real live microphone state at startup rather than forcing an old mute state over external changes. In **Push-to-Talk** mode, `hush-rs` starts muted until you hold the hotkey.

---

## CLI Reference

One-shot CLI flags work even while the tray app is already running, and inherit `mute_all_mics` from `config.ini` unless overridden:

| Flag | Description |
| :--- | :--- |
| `--hotkey <KEYS>` | Override global hotkey for this run (default: `shift+z`, e.g. `v`, `ralt`, `mouse4`, `ctrl+shift+m`) |
| `--ptt` / `--toggle-mode` | Use Push-to-Talk or Toggle mode (default) for this run |
| `--sound` / `--no-sound` | Enable or disable mute/unmute audio cue for this run |
| `--volume <0-100>` | Override sound cue volume for this run (default: `50`) |
| `--mute-sound <PATH>` | Override mute `.wav` sound cue for this run |
| `--unmute-sound <PATH>` | Override unmute `.wav` sound cue for this run |
| `--osd` / `--no-osd` | Enable (default) or disable the top-left on-screen status overlay for this run |
| `--update-check` / `--no-update-check` | Enable (default) or disable the startup update check for this run |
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

# Launch tray in Push-to-Talk mode on Mouse4 with OSD enabled for this session
hush-rs.exe --ptt --hotkey mouse4 --osd
```

---

## Architecture & Security

`hush-rs` is split into focused modules under `src/`:

- [`src/main.rs`](src/main.rs) — CLI entry point, COM STA guard, and per-user/per-session Medium-IL `InstanceLock`.
- [`src/audio.rs`](src/audio.rs) — `MicController` over an internal `CaptureBackend` seam (WASAPI production adapter + in-memory test adapter).
- [`src/tray/`](src/tray/) — Compiler-enforced split between pure in-process `TrayController` state machine (`controller.rs`), popup menu builder (`menu.rs`), and thin Win32 shell adapter (`mod.rs`).
- [`src/config.rs`](src/config.rs) & [`src/autostart.rs`](src/autostart.rs) — CLI parser, atomic `config.ini` patching, strict local-drive path allowlist, `CommandLineToArgvW` quoting, and `HKCU\...\Run` autostart persistence.
- [`src/hotkey.rs`](src/hotkey.rs) & [`src/hotkey_dialog.rs`](src/hotkey_dialog.rs) — Unified key table, shared `ModifierTracker`, `HotkeyBinding` RAII guard (`RegisterHotKey` + pass-through `WH_KEYBOARD_LL`/`WH_MOUSE_LL`), and native live key-capture dialog.
- [`src/osd.rs`](src/osd.rs) — Anti-cheat-safe click-through topmost layered OSD pill (`UpdateLayeredWindow`, DPI-aware dynamic width, smooth fade-out).
- [`src/icon.rs`](src/icon.rs) & [`src/sound.rs`](src/sound.rs) — Shared supersampled ARGB vector mic rendering, strict RIFF `.wav` parser & file picker, and heap-pinned `PlaySoundW` audio cues with volume scaling.
- [`src/updater/`](src/updater/) — Zero-dependency WinHTTP HTTPS update checker (`http.rs`), Windows CNG (`BCrypt`) SHA-256 & JSON verification (`verify.rs`), and atomic Setup/Portable update handoff (`mod.rs`).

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
