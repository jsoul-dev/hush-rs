# Threat model: hush-rs
<!-- threat-model-format: 1 -->

## System
`hush-rs` is a standalone, native Windows desktop utility written in Rust that toggles or Push-to-Talk controls the active user's microphone mute state via a global hotkey (`Shift+Z` by default), system tray icon, or one-shot CLI flags. It runs unprivileged at Medium Integrity Level (Medium-IL) in the interactive desktop session with no network listeners, no elevated privileges, and no remote control plane. Its sole outbound network capability is an HTTPS-only GitHub Releases update check/download via Windows WinHTTP restricted to official GitHub hosts and verified by Windows CNG SHA-256 before execution. All files under `src/` ship inside `hush-rs.exe`; unit tests (`#[cfg(test)]`), documentation, installer scripts, and CI files do not ship.

## Principals
- P1 Low-IL sandboxed local process: any untrusted or sandboxed process running at Low Integrity Level (e.g., browser renderer or AppContainer) in the same Windows logon session. Controls: shared kernel object names in `\Sessions\<id>\BaseNamedObjects`, window messages (filtered by UIPI), and files in user-writable shared folders such as `%USERPROFILE%\Downloads`. Trusted for: nothing.
- P2 Untrusted launcher or shortcut invoker: a script, shortcut, or external application invoking `hush-rs.exe` with CLI arguments. Controls: `argv` flags passed to `hush-rs.exe`. Trusted for: selecting documented CLI modes and valid hotkey/option flags only.
- P3 Interactive desktop user (Medium-IL): the local Windows account owner running `hush-rs.exe`. Controls: keyboard hotkeys, tray clicks/menu selections, Windows audio devices, `%APPDATA%\hush-rs\config.ini`, and `HKCU` registry keys. Trusted for: operating and configuring the utility on their own desktop session.

## Assets
- A1 Microphone mute integrity and availability: the user relies on `Shift+Z` and the tray icon to reliably mute their microphone for privacy and to keep the app startable without silent denial of service.
- A2 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` command integrity: persisted autostart command line must execute only `hush-rs.exe` with canonical validated flags.
- A3 Process memory safety: `unsafe` Win32/COM/GDI/WinMM FFI boundaries must not suffer use-after-free, data races, or out-of-bounds memory access.

## Wanted
- W1 Low-IL process or another Windows user/session prevents `hush-rs.exe` from starting or interferes with its tray window or hotkey state across Windows Mandatory Integrity Control. Where: S1, S3. Why: silent DoS leaves the user's microphone unmutable when they expect mute protection.
- W2 Malformed CLI arguments or executable paths break quoting, trigger outbound UNC/SMB authentication, or inject unintended tokens into `HKCU\...\Run` or `config.ini`. Where: S2. Why: persisted startup entries execute automatically on every Windows logon.
- W3 Memory corruption (use-after-free, data race, null dereference, uninitialized buffer, or dangling `HWND`/COM callback) in `unsafe` Win32/COM/GDI/WinMM code. Where: S3, S4. Why: process aborts silently in `windows_subsystem = "windows"` release builds and silently disables microphone muting.

## Not wanted
- N1 Same-user Medium-IL process muting/unmuting the microphone, killing `hush-rs.exe`, or modifying `HKCU\...\Run` or `config.ini` directly.
  Reason: trusted principal (same integrity level and security boundary as the interactive user). Source: Windows Medium-IL single-user security model.

## Validation
- V1 Every finding must name the principal (`P1`–`P3`), the concrete input or kernel/Win32 interaction, the crossed boundary or violated `unsafe` invariant, and exact file/line evidence.
- V2 Run `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and live verification against the built `hush-rs.exe` release binary to confirm fixes without regressions.

## Surfaces
### S1 Process Startup & Single-Instance Lock
- paths: `src/main.rs`
- reached by: P1, P2, P3
- input: `std::env::args()`, Windows session/user token, private namespace state, COM initialization state.
- invariants:
  - I1 Single-instance lock uses a per-user, per-session private namespace (`HushRsNS` / `HushRs_Boundary_S<session_id>`) bound to the current process `TokenUser` SID, session ID (`TokenSessionId`), and `WinMediumLabelSid` so Low-IL processes (`P1`) cannot squat it, other users/sessions cannot collide with it, and duplicate launches exit cleanly. Enforced: `src/main.rs` `InstanceLock::acquire`, `query_current_user_and_session`.
  - I2 Non-`ERROR_ALREADY_EXISTS` lock failures return `Err` and display an error dialog rather than exiting silently with success. Enforced: `src/main.rs` `InstanceLock::acquire`, `main`.
- sinks: `OpenProcessToken`, `GetTokenInformation`, `CreatePrivateNamespaceW`, `CoInitializeEx`, process exit status.

### S2 CLI Parsing, `config.ini` & Windows Run Autostart Persistence
- paths: `src/config.rs`, `src/autostart.rs`, `src/hotkey.rs`
- reached by: P2, P3
- input: CLI `argv`, `%APPDATA%\hush-rs\config.ini` (or validated local `--config <PATH>`), `std::env::current_exe()`, existing `HKCU\...\Run` `HushRs` string value.
- invariants:
  - I3 CLI parser rejects unknown arguments, conflicting flags (`--sound`/`--no-sound`, `--ptt`/`--toggle-mode`, `--osd`/`--no-osd`, `--all-mics`/`--default-mic`, multiple modes), tray-only flags in oneshot modes, malformed `+` hotkey strings, bare `Esc`/primary mouse buttons, out-of-range `--volume`, and non-local-drive file paths (`--config`, `--mute-sound`, `--unmute-sound`, `config.ini` sound paths): relative paths are resolved via `std::path::absolute` first, then strictly allowlisted to `Prefix::Disk` / `Prefix::VerbatimDisk` (rejecting UNC, UNC-CWD relative, device namespace, `\\?\GLOBALROOT\...`, and pipe paths). Enforced: `src/config.rs` `parse_args_with_loader`, `validate_local_file_path`, `src/hotkey.rs` `Hotkey::parse`, `Hotkey::from_parts`.
  - I4 `config.ini` reads verify regular-file metadata and cap reads at 64 KiB, strip UTF-8 BOM, fall back to defaults on invalid entries, create initial defaults atomically via `create_new`, and patch only toggled tray fields (including atomic `ResetSounds` and post-bind `Hotkey` persistence) via a unique `create_new` sibling temp file + atomic `fs::rename`. Enforced: `src/config.rs` `load_config`, `ensure_config_exists`, `apply_config_patch`, `save_config`.
  - I5 Autostart quotes `current_exe()` (and optional validated absolute `--config` path) using `CommandLineToArgvW` escaping rules, checks exact (case-insensitive) command match on read so stale flags are rejected, and propagates errors to the UI. Enforced: `src/config.rs` `AppConfig::format_run_command`, `quote_windows_arg`, `src/autostart.rs` `matches_expected`, `WindowsRunKeyStore`.
- sinks: `std::fs::OpenOptions`, `std::fs::rename`, `RegCreateKeyExW`, `RegSetValueExW`, `RegDeleteValueW`.

### S3 System Tray, Hotkey, OSD & Window Message Loop
- paths: `src/tray/`, `src/hotkey.rs`, `src/hotkey_dialog.rs`, `src/osd.rs`, `src/icon.rs`, `src/sound.rs`
- reached by: P1, P3
- input: Win32 window messages (`WM_HOTKEY`, `WM_TRAY_ICON`, `WM_APP+*`, `TaskbarCreated`), low-level keyboard/mouse hooks (`WH_KEYBOARD_LL`/`WH_MOUSE_LL`, only installed for Push-to-Talk, bare single keys, mouse buttons, or while the hotkey capture dialog is open), user-selected `.wav` files, audio device friendly names in tooltips/menus.
- invariants:
  - I6 `wnd_proc` never holds a `RefCell` borrow across `TrackPopupMenu`, `MessageBoxW`, `show_hotkey_dialog`, `GetOpenFileNameW`, `DestroyWindow`, or re-entrant Win32 calls; all borrows use `try_borrow_mut()`, `WM_TRAY_ICON` is gated on `DIALOG_OPEN || MENU_OPEN`, `DialogGuard` brackets every modal dialog, and `show_hotkey_dialog` re-posts `WM_QUIT` cleanly. Low-level hook callbacks do O(1) checks with direct `ModifierTracker` state and immediately `PostMessageW` + `CallNextHookEx`, backed by a 300 ms PTT key-release watchdog against UIPI-dropped `WM_KEYUP`. Enforced: `src/tray/mod.rs` `run_effects`, `DialogGuard`, `wnd_proc`, `src/hotkey.rs` `keyboard_ll_proc`, `mouse_ll_proc`, `src/hotkey_dialog.rs` `show_hotkey_dialog`.
  - I7 Hotkey/hook unregistration, OSD destruction, PTT re-mute on exit, tray icon deletion (`NIM_DELETE`), and COM callback unregistration run inside `WM_DESTROY` while `HWND` is still valid, and `GetMessageW` stops on error (`> 0`). Enforced: `src/tray/mod.rs` `wnd_proc`, `teardown_resources`, `run`.
  - I8 Audio cues (built-in and custom `.wav` capped at 2 MiB regular local files) undergo strict RIFF container & chunk-bounds parsing (`parse_wav` checks `riff_size` and every chunk end against `bytes.len()`, slicing strictly to `&bytes[..riff_end]`) before playing from heap-pinned, 2-byte-aligned `Box<[u16]>` buffers via `PlaySoundW(SND_MEMORY | SND_ASYNC)` and stopping synchronously in `SoundPlayer::reload` and `Drop`. Enforced: `src/sound.rs` `parse_wav`, `SoundPlayer::play`, `SoundPlayer::reload`, `SoundPlayer::drop`, `read_bounded_wav_file`.
  - I9 Programmatic GDI icons and OSD layered bitmaps verify non-null DIB pointers and valid handles, flush GDI batches (`GdiFlush`) before reading DIB pixels, store OSD opacity as a plain `isize` in `GWLP_USERDATA` (no raw `Box` lifetime hazards), maintain premultiplied alpha invariants, use `WS_EX_NOACTIVATE | WS_EX_TRANSPARENT` (no DLL injection), and own Win32 handles via RAII. Enforced: `src/icon.rs` `create_mic_icon`, `OwnedIcon`, `src/osd.rs` `OsdOverlay`, `composite_gdi_text`.
- sinks: `RegisterHotKey`, `SetWindowsHookExW`, `Shell_NotifyIconW`, `TrackPopupMenu`, `GetOpenFileNameW`, `CreateDIBSection`, `UpdateLayeredWindow`, `PlaySoundW`.

### S4 Core Audio (WASAPI / COM) Endpoint Control
- paths: `src/audio.rs`
- reached by: P3 (and OS `audiosrv` COM callbacks)
- input: Active Windows capture devices, endpoint friendly names, `IAudioEndpointVolumeCallback` / `IMMNotificationClient` notifications.
- invariants:
  - I10 COM notification callbacks check `APP_EVENT_CONTEXT` (ignoring null pointers and self-echo events) and unregister on `Drop` only when registration succeeded. Enforced: `src/audio.rs` `VolumeCallback_Impl::OnNotify`, `WasapiBackend::new`, `WasapiEndpoint::drop`, `WasapiBackend::drop`.
  - I11 A stale or failing capture endpoint triggers re-enumeration and retry once without hiding other functioning microphones in `AllActiveDevices` mode. Enforced: `src/audio.rs` `MicControllerImpl::status`, `set_muted`, `read_status_once`.
- sinks: `IMMDeviceEnumerator`, `IAudioEndpointVolume::SetMute`, `CoTaskMemFree`.

### S5 Update Checker & Verified Self-Updater (Outbound HTTPS)
- paths: `src/updater/`, `src/tray/mod.rs`
- reached by: P3 (on startup when `check_updates = true` or via `Updates ▸ Check for Updates Now…`), remote GitHub Releases responses (`api.github.com`, `github.com`, `*.githubusercontent.com`).
- input: GitHub Releases JSON (`tag_name`, `assets`), `SHA256SUMS.txt`, downloaded setup `.exe` or portable `.zip`.
- invariants:
  - I12 Every HTTP request enforces `https://` (`WINHTTP_FLAG_SECURE`), fails closed if `WinHttpSetOption(WINHTTP_OPTION_REDIRECT_POLICY_NEVER)` or `WinHttpSetTimeouts` fails, and validates every redirect hop against a strict GitHub host allowlist (`api.github.com`, `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`) with hard size caps (256 KiB JSON, 64 KiB sums, 32 MiB asset) and strict URL character validation. Enforced: `src/updater/http.rs` `parse_allowed_https_url`, `https_get_bytes`, `winhttp_single_get`.
  - I13 No downloaded installer or portable archive is executed or copied until `SHA256SUMS.txt` is fetched over HTTPS and the payload's Windows CNG (`BCrypt`) SHA-256 digest matches the expected 64-hex hash; staging uses a unique `create_dir` + `create_new` directory in `%TEMP%`, ZIP extraction resolves `tar.exe` via Win32 `GetSystemDirectoryW` (never `SystemRoot` env var) with `CREATE_NO_WINDOW`, validates extracted `hush-rs.exe` via `symlink_metadata` + bounded PE `MZ` header check, stages onto the target volume before renaming, and rolls back if replacement or relaunch fails. Enforced: `src/updater/mod.rs` `download_and_apply_update`, `apply_portable_update`, `src/updater/verify.rs` `sha256_hex`.
- sinks: `WinHttpOpen`, `WinHttpSendRequest`, `BCryptHashData`, `GetSystemDirectoryW`, `std::process::Command`, `fs::rename`, `fs::copy`.

## Global invariants
- G1 Build enforces `unsafe_op_in_unsafe_fn`, `unused_must_use = deny`, and `clippy::pedantic` cleanly (`cargo clippy --all-targets -- -D warnings`). Enforced: `Cargo.toml` `[lints]`.
- G2 Release binary is intended to be installed in a user-private directory (e.g., `%LOCALAPPDATA%\Programs\hush-rs`) rather than shared `Downloads` to avoid DLL search-order planting of `winmm.dll`. Enforced: `README.md`.
