# Changelog

All notable changes to `hush-rs` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0] - 2026-12-30

### Added
- **Dual Windows release artifacts**: every release now ships both a per-user, UAC-free **Inno Setup installer** (`hush-rs-vX.Y.Z-windows-x64-setup.exe` with Cut H icon, Start Menu shortcut, and clean Windows Apps uninstaller) and a **Portable ZIP** (`hush-rs-vX.Y.Z-windows-x64-portable.zip`), accompanied by `SHA256SUMS.txt`.
- **SHA-256 verified built-in updater** (`Updates ▸ Check for Updates Now…` and `Check on Startup`, ON by default): queries GitHub Releases asynchronously over Windows native `WinHTTP` (strict HTTPS + GitHub host allowlist, fail-closed redirect policy), verifies downloaded installers/archives via Windows CNG (`BCrypt`) SHA-256 against `SHA256SUMS.txt`, and supports both Setup wizard launch and atomic NTFS portable binary swaps with rollback.
- **Automated `CHANGELOG.md` release notes** (`scripts/extract-changelog.ps1` + `.github/workflows/release.yml`): every GitHub Release automatically publishes its exact `CHANGELOG.md` section, SHA-256 checksums, and compare link, and validates that the release tag matches `Cargo.toml`.
- Added `--update-check` / `--no-update-check` per-run CLI overrides and `check_updates = true` in `config.ini`.

### Changed
- Updated `autostart::is_enabled()` to accept both unquoted canonical paths and Inno Setup's quoted executable Run entries on spaceless install paths.
- Refreshed `README.md`, `THREAT-MODEL.md` (Surface S5), and GitHub repository About metadata/topics.

## [0.2.1] - 2026-12-30

### Changed
- Reordered and decluttered the right-click tray menu: removed the redundant `Toggle Mic` item, grouped `Mode (Toggle/Push-to-Talk) ▸`, `Hotkey: …`, and `Pause Hotkey` above `Sound (50%/Off) ▸`, `Show On-Screen Status`, `Mute All Microphones`, and `Start with Windows`, and added the current `hush-rs vX.Y.Z` version footer above `Quit`.

## [0.2.0] - 2026-12-30

### Added
- **Push-to-Talk mode** (`Mode ▸ Push-to-Talk` or `--ptt`): shares the configured hotkey, starts muted on entry, unmutes while held (works alongside game modifiers like `Shift`/`Ctrl`), includes a 150 ms release tail, and runs a 300 ms UIPI watchdog so dropped `WM_KEYUP` events can never stick the mic open.
- **Unified single-key & mouse-button hotkeys + live Hotkey Capture dialog** (`Change Hotkey…`): bind modifier combos (`Shift+Z`, `Ctrl+X`, `Alt+X`, `Win+S`, `Shift+Mouse4`), bare single keys (`V`, `CapsLock`, `RAlt`, `Num0`–`Num9`, `F1`–`F24`), or mouse buttons (`Mouse3`/`Mouse4`/`Mouse5`) for both Toggle and Push-to-Talk, saving only after binding succeeds.
- **Custom `.wav` mute/unmute sound cues & volume control** (`Sound ▸ Volume ▸` `25%`/`50%`/`75%`/`100%`, `Set Mute Sound…`, `Set Unmute Sound…`, `Reset to Default Sounds`, `--volume`, `--mute-sound`, `--unmute-sound`): scales built-in chimes and strictly RIFF-validated local PCM/IEEE-float `.wav` files (≤ 2 MiB) in memory with automatic fallback to built-in chimes.
- **Top-left On-Screen Status Overlay (OSD)** (`Show On-Screen Status`, ON by default; `--osd` / `--no-osd`): anti-cheat-safe, click-through, non-focus-stealing topmost layered pill (`UpdateLayeredWindow`) inset near the top-left of the primary monitor with dynamic DPI-scaled width per state (`Mic ON` / `Mic MUTED`) and smooth fade-out.

### Changed
- Default `sound_volume` set to `50` and `osd_enabled` set to `true` (keeping `Toggle` mode, `Shift+Z`, built-in chimes ON, and `Mute All Microphones` ON as defaults).
- Hardened local file path validation to resolve relative paths first and strictly allowlist local drive prefixes (`Disk` / `VerbatimDisk`), blocking UNC, device namespace, `\\?\GLOBALROOT\...`, and pipe paths.
- Split tray architecture into `src/tray/{mod,controller,menu}.rs` and extracted `src/autostart.rs`.

## [0.1.2] - 2026-12-30

### Changed
- Enlarged the programmatic system tray microphone icon (~43% taller) and removed its dark circle backdrop so it sits cleanly on transparent dark and light Windows taskbars with per-subpixel premultiplied anti-aliasing.
- Slightly boosted `NoDevice` slate icon contrast for legibility on both dark and light taskbars.
- Integrated the **Cut H** symbol directly as the initial `H` in the horizontal README/brand lockups (`hush-rs-lockup-horizontal-*.svg`).
- Scoped GitHub Actions CI triggers with explicit `paths:` filters (plus `workflow_dispatch`) so docs- and SVG/PNG-only commits skip full Windows Rust builds.

## [0.1.1] - 2026-12-29

### Added
- New **Cut H** brand identity kit in `assets/logo/` (SVG masters, light/dark horizontal & stacked lockups, 16 px small cut, monochrome/PNG variants, web & Windows icons, and `BRAND-GUIDELINES.md`).
- Embedded `Cut H` multi-size Windows application icon (`16/32/48/256 px`) directly into `hush-rs.exe` via a zero-dependency `build.rs`.
- Auto-switching dark/light `<picture>` logo header in `README.md`.

### Changed
- Bumped GitHub Actions `actions/checkout` to `v7` across CI and release workflows.

## [0.1.0] - 2026-12-29

### Added
- Native Windows global hotkey (`Shift+Z` by default, customizable via `config.ini` or `--hotkey`) using Win32 `RegisterHotKey` (`MOD_NOREPEAT`).
- Windows Core Audio (WASAPI) microphone controller with `Mute All Microphones` enabled by default, automatic stale-endpoint recovery, and live `IMMNotificationClient` / `IAudioEndpointVolumeCallback` sync (with self-echo filtering).
- Native Win32 system tray UI with programmatic 32×32 anti-aliased icons (live, muted, no device), left-click quick toggle, right-click context menu, `TaskbarCreated` recovery, and clean `WM_DESTROY` teardown.
- Non-blocking synthesized rising/falling audio feedback chimes via in-memory `PlaySoundW`.
- Persistent `%APPDATA%\hush-rs\config.ini` with atomic single-field patching, UTF-8 BOM handling, and non-destructive per-run CLI overrides (`--hotkey`, `--sound`, `--no-sound`, `--all-mics`, `--default-mic`, `--config`).
- One-shot CLI modes (`--status`, `--toggle`, `--mute`, `--unmute`) that work alongside a running tray instance.
- UAC-free **Start with Windows** toggle via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` with exact canonical command matching and `CommandLineToArgvW` quoting.
- Per-user, per-session, Medium-IL private namespace single-instance lock (`HushRsNS`).
- Threat model ([THREAT-MODEL.md](THREAT-MODEL.md)), strict Clippy pedantic lint gate, unit test suite, and GitHub Actions CI & release workflows.

[Unreleased]: https://github.com/jsoul-dev/hush-rs/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/jsoul-dev/hush-rs/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/jsoul-dev/hush-rs/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/jsoul-dev/hush-rs/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/jsoul-dev/hush-rs/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/jsoul-dev/hush-rs/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jsoul-dev/hush-rs/releases/tag/v0.1.0
