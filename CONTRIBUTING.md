# Contributing to hush-rs

Thanks for your interest in contributing to `hush-rs`!

## Development Setup

`hush-rs` targets Windows 10/11 (`x86_64-pc-windows-msvc`) and requires **Rust 1.88+** with `rustfmt` and `clippy` installed:

```powershell
rustup component add rustfmt clippy
```

## Local Quality Checks

Run all checks before opening a pull request (CI enforces the exact same commands):

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

## Coding Guidelines

- **Zero extra bloat:** Avoid adding third-party crate dependencies unless strictly justified; `hush-rs` intentionally stays near ~200 KB using only the official `windows` crate and Rust `std`.
- **Keep `unsafe` minimal and auditable:** Every `unsafe` Win32/COM/GDI/WinMM call must preserve memory safety, handle cleanup via RAII, and keep `TrayController` / `MicController` business logic testable without live hardware.
- **No `RefCell` borrows across Win32/COM re-entry points:** Keep state transitions pure and release all `RefCell` borrows before modal loops (`TrackPopupMenu`, `MessageBoxW`), `DestroyWindow`, or COM calls.
- **Update docs & threat model:** If you add CLI flags, settings, or trust-boundary behavior, update [README.md](README.md), [CHANGELOG.md](CHANGELOG.md), and [THREAT-MODEL.md](THREAT-MODEL.md).

## Commit & PR Conventions

- Use [Conventional Commits](https://www.conventionalcommits.org/) (e.g. `feat(tray): ...`, `fix(audio): ...`, `docs: ...`).
- Keep pull requests focused on a single logical change with unit tests covering new behavior or bug fixes.
