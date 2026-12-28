# Threat model: mic-toggle
<!-- threat-model-format: 1 -->

## System
`mic-toggle` is a standalone, native Windows desktop utility written in Rust that toggles the active user's microphone mute state via a global hotkey (`Shift+Z` by default), system tray icon, or one-shot CLI flags. It runs unprivileged at Medium Integrity Level (Medium-IL) in the interactive desktop session with no network listeners, no elevated privileges, and no remote control plane. All files under `src/` ship inside `mic-toggle.exe`; unit tests (`#[cfg(test)]`), `.agents/`, `README.md`, `AGENTS.md`, and `WORKFLOW.md` do not ship.

## Principals
- P1 Low-IL sandboxed local process: any untrusted or sandboxed process running at Low Integrity Level (e.g., browser renderer or AppContainer) in the same Windows logon session. Controls: shared kernel object names in `\Sessions\<id>\BaseNamedObjects`, window messages (filtered by UIPI), and files in user-writable shared folders such as `%USERPROFILE%\Downloads` (assumed). Trusted for: nothing.
- P2 Untrusted launcher or shortcut invoker: a script, shortcut, or external application invoking `mic-toggle.exe` with CLI arguments (assumed). Controls: `argv` flags passed to `mic-toggle.exe`. Trusted for: selecting documented CLI modes and valid hotkey/option flags only.
- P3 Interactive desktop user (Medium-IL): the local Windows account owner running `mic-toggle.exe`. Controls: keyboard hotkeys, tray clicks/menu selections, Windows audio devices, and `HKCU` registry keys. Trusted for: operating and configuring the utility on their own desktop session.

## Assets
- A1 Microphone mute integrity and availability: the user relies on `Shift+Z` and the tray icon to reliably mute their microphone for privacy and to keep the app startable without silent denial of service.
- A2 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` command integrity: persisted autostart command line must execute only `mic-toggle.exe` with canonical validated flags.
- A3 Process memory safety: `unsafe` Win32/COM/GDI/WinMM FFI boundaries must not suffer use-after-free, data races, or out-of-bounds memory access.

## Wanted
- W1 Low-IL process prevents `mic-toggle.exe` from starting or interferes with its tray window or hotkey state across Windows Mandatory Integrity Control (assumed). Where: S1, S3. Why: silent DoS leaves the user's microphone unmutable when they expect mute protection.
- W2 Malformed CLI arguments or executable paths break quoting or inject unintended tokens into `HKCU\...\Run` (assumed). Where: S2. Why: persisted startup entries execute automatically on every Windows logon.
- W3 Memory corruption (use-after-free, data race, null dereference, uninitialized buffer, or dangling `HWND`/COM callback) in `unsafe` Win32/COM/GDI/WinMM code (assumed). Where: S3, S4. Why: process aborts silently in `windows_subsystem = "windows"` release builds and silently disables microphone muting.

## Not wanted
- N1 Same-user Medium-IL process muting/unmuting the microphone, killing `mic-toggle.exe`, or modifying `HKCU\...\Run` directly.
  Reason: trusted principal (same integrity level and security boundary as the interactive user). Source: Windows Medium-IL single-user security model (assumed).

## Validation
- V1 Every finding must name the principal (`P1`–`P3`), the concrete input or kernel/Win32 interaction, the crossed boundary or violated `unsafe` invariant, and exact file/line evidence.
- V2 Run `cargo clippy --all-targets -- -D warnings`, `cargo test`, and the live verification skill in `.agents/skills/verify-mic-toggle/SKILL.md` to confirm fixes without regressions.

## Surfaces
### S1 Process Startup & Single-Instance Lock
- paths: `src/main.rs`
- reached by: P1, P2, P3
- input: `std::env::args()`, Windows session/user token, private namespace state, COM initialization state.
- invariants:
  - I1 Single-instance lock uses a per-user, per-session private namespace bound to the current process `TokenUser` SID, session ID (`TokenSessionId`), and `WinMediumLabelSid` so Low-IL processes (`P1`) cannot squat it, other users/sessions cannot collide with it, and duplicate launches exit cleanly. Enforced: `src/main.rs` `InstanceLock::acquire`, `query_current_user_and_session`.
  - I2 Non-`ERROR_ALREADY_EXISTS` lock failures return `Err` and display an error dialog rather than exiting silently with success. Enforced: `src/main.rs` `InstanceLock::acquire`, `main`.
- sinks: `OpenProcessToken`, `GetTokenInformation`, `CreatePrivateNamespaceW`, `CoInitializeEx`, process exit status.

### S2 CLI Parsing, `config.ini` & Windows Run Autostart Persistence
- paths: `src/config.rs`, `src/hotkey.rs`
- reached by: P2, P3
- input: CLI `argv`, `%APPDATA%\MicToggle\config.ini` (or validated local `--config <PATH>`), `std::env::current_exe()`, existing `HKCU\...\Run` `MicToggleShiftZ` string value.
- invariants:
  - I3 CLI parser rejects unknown arguments, conflicting flags (`--sound`/`--no-sound`, `--all-mics`/`--default-mic`, multiple modes), tray-only flags in oneshot modes, malformed `+` hotkey strings, modifier-less ordinary typing keys, and unsafe `--config` paths (control chars, UNC, device namespace, directory paths), resolving relative paths to absolute paths. Enforced: `src/config.rs` `parse_args_with_loader`, `validate_custom_config_path`, `src/hotkey.rs` `Hotkey::parse`.
  - I4 `config.ini` reads verify regular-file metadata and cap reads at 64 KiB, strip UTF-8 BOM, fall back to defaults on invalid entries, create initial defaults atomically via `create_new`, and patch only toggled tray fields via a unique `create_new` sibling temp file + atomic `fs::rename` (never leaking per-run CLI overrides or falling back to non-atomic writes). Enforced: `src/config.rs` `load_config`, `ensure_config_exists`, `apply_config_patch`, `save_config`.
  - I5 Autostart quotes `current_exe()` (and optional validated absolute `--config` path) using `CommandLineToArgvW` escaping rules, checks exact (case-insensitive) command match on read so stale flags are rejected, and propagates errors to the UI. Enforced: `src/config.rs` `AppConfig::format_run_command`, `quote_windows_arg`, `autostart_matches_expected`, `WindowsRunKeyStore`.
- sinks: `std::fs::OpenOptions`, `std::fs::rename`, `RegCreateKeyExW`, `RegSetValueExW`, `RegDeleteValueW`.

### S3 System Tray, Hotkey & Window Message Loop
- paths: `src/tray.rs`, `src/icon.rs`, `src/sound.rs`
- reached by: P1, P3
- input: Win32 window messages (`WM_HOTKEY`, `WM_TRAY_ICON`, `WM_APP+*`, `TaskbarCreated`), audio device friendly names in tooltips/menus.
- invariants:
  - I6 `wnd_proc` never holds a `RefCell` borrow across `TrackPopupMenu`, `MessageBoxW`, `DestroyWindow`, or re-entrant Win32 calls; all borrows use `try_borrow_mut()` and modal menu re-entry is blocked by `MENU_OPEN`. Enforced: `src/tray.rs` `run_effects`, `show_context_menu`, `with_controller`, `with_resources`.
  - I7 Hotkey unregistration, tray icon deletion (`NIM_DELETE`), and COM callback unregistration run inside `WM_DESTROY` while `HWND` is still valid, and `GetMessageW` stops on error (`> 0`). Enforced: `src/tray.rs` `wnd_proc`, `teardown_resources`, `run`.
  - I8 Audio chimes play from heap-pinned, 2-byte-aligned `Box<[u16]>` WAV buffers via `PlaySoundW(SND_MEMORY | SND_ASYNC)` and stop synchronously in `Drop` before memory is freed. Enforced: `src/sound.rs` `SoundPlayer::play`, `SoundPlayer::drop`.
  - I9 Programmatic GDI icons verify non-null DIB pointers and valid mask handles, pass a zeroed 1bpp mask, and own `HICON` handles via RAII. Enforced: `src/icon.rs` `create_mic_icon`, `OwnedIcon`.
- sinks: `RegisterHotKey`, `Shell_NotifyIconW`, `TrackPopupMenu`, `CreateDIBSection`, `PlaySoundW`.

### S4 Core Audio (WASAPI / COM) Endpoint Control
- paths: `src/audio.rs`
- reached by: P3 (and OS `audiosrv` COM callbacks)
- input: Active Windows capture devices, endpoint friendly names, `IAudioEndpointVolumeCallback` / `IMMNotificationClient` notifications.
- invariants:
  - I10 COM notification callbacks check `APP_EVENT_CONTEXT` (ignoring null pointers and self-echo events) and unregister on `Drop` only when registration succeeded. Enforced: `src/audio.rs` `VolumeCallback_Impl::OnNotify`, `WasapiBackend::new`, `WasapiEndpoint::drop`, `WasapiBackend::drop`.
  - I11 A stale or failing capture endpoint triggers re-enumeration and retry once without hiding other functioning microphones in `AllActiveDevices` mode. Enforced: `src/audio.rs` `MicControllerImpl::status`, `set_muted`, `read_status_once`.
- sinks: `IMMDeviceEnumerator`, `IAudioEndpointVolume::SetMute`, `CoTaskMemFree`.

## Global invariants
- G1 Build enforces `unsafe_op_in_unsafe_fn`, `unused_must_use = deny`, and `clippy::pedantic` cleanly (`cargo clippy --all-targets -- -D warnings`). Enforced: `Cargo.toml` `[lints]`.
- G2 Release binary is intended to be installed in a user-private directory (e.g., `%LOCALAPPDATA%\Programs\MicToggle`) rather than shared `Downloads` to avoid DLL search-order planting of `winmm.dll` (assumed). Enforced: `README.md`.
