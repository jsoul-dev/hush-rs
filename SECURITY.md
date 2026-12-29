# Security Policy

## Supported Versions

Only the latest released version of `hush-rs` is supported with security updates.

| Version | Supported |
| :--- | :--- |
| `0.1.x` | Yes |

## Security Model

`hush-rs` is a local, unprivileged (Medium Integrity Level) Windows desktop utility with no network listeners and no elevated privileges. Its trust boundaries, principals, assets, and enforced invariants are documented in [THREAT-MODEL.md](THREAT-MODEL.md).

In particular, we treat the following as in-scope security issues:
- Cross-integrity-level interference (e.g. a Low-IL sandboxed process blocking startup or manipulating `hush-rs`).
- Argument quoting, UNC/device path handling, or persistence flaws affecting `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` or `config.ini`.
- Memory-safety bugs (use-after-free, data races, buffer overflows, invalid pointer/handle dereferences) in `unsafe` Win32/COM/GDI/WinMM FFI code.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through [GitHub Security Advisories](https://github.com/jsoul-dev/hush-rs/security/advisories/new) with:
- A clear description of the issue and the crossed trust boundary or violated `unsafe` invariant.
- Minimal reproduction steps and affected version/commit.
- Any suggested fix if known.

We will acknowledge reports promptly and coordinate a fix before public disclosure.
