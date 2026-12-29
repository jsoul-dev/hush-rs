# Changelog

All notable changes to `hush-rs` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/jsoul-dev/hush-rs/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/jsoul-dev/hush-rs/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jsoul-dev/hush-rs/releases/tag/v0.1.0
