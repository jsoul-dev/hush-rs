# hush-rs — Logo Guidelines

## 1. The Logo
- **Idea:** **Cut H** — a bold geometric `H` whose crossbar snaps open on an exact 45° negative-space mute cut, expressing instant binary silence without microphone clip-art.
- **Versions:**
  - **Horizontal lockup (primary):** `hush-rs-lockup-horizontal-color.svg` (light bg) · `hush-rs-lockup-horizontal-dark.svg` (dark bg)
  - **Stacked lockup:** `hush-rs-lockup-stacked-color.svg` · `hush-rs-lockup-stacked-dark.svg`
  - **Symbol-only:** `hush-rs-symbol-color.svg` · `hush-rs-symbol-dark.svg` · `hush-rs-symbol-small.svg` (16–24 px cut)
  - **App / favicon tile:** `hush-rs-app-icon.svg` · `icons/hush-rs.ico` (16, 32, 48, 256 px)
  - **Wordmark-only:** `hush-rs-wordmark-black.svg` · `hush-rs-wordmark-white.svg`
  - **Monochrome variants:** `variants/` (pure black, pure white, single-colour crimson `#D93829`, PNG exports)
- **Zero font dependencies:** Every wordmark is constructed as outlined vector paths (no `<text>` elements).

## 2. Clear Space
Keep a minimum clear zone of **`1 × s`** around all four sides of the logo, where **`s`** is the width of one vertical stem of the `Cut H` symbol (`46` units on the `256 × 256` symbol canvas). Clear space always scales proportionally with the mark.

## 3. Minimum Size
| Version | Screen | Print |
| :--- | :--- | :--- |
| Horizontal lockup | `120 px` wide | `28 mm` wide |
| Stacked lockup | `72 px` wide | `18 mm` wide |
| Symbol (standard) | `24 px` square | `6 mm` square |
| Symbol (small cut / `.ico`) | `16 px` square (`hush-rs-symbol-small.svg` / `hush-rs.ico`) | — |

## 4. Colour Palette
| Role | Name | HEX | RGB | CMYK | Pantone (approx.) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Primary accent (light UI) | Signal Crimson | `#D93829` | `217, 56, 41` | `0, 74, 81, 15` | `485 C` |
| Primary accent (dark UI) | Signal Crimson Bright | `#F04D3E` | `240, 77, 62` | `0, 68, 74, 6` | `1788 C` |
| Primary neutral / tile | Obsidian Charcoal | `#111318` | `17, 19, 24` | `29, 21, 0, 91` | `Black 6 C` |
| Reversed neutral | Studio White | `#F5F6F8` | `245, 246, 248` | `1, 1, 0, 3` | — |

- **Approved pairings:**
  - Light backgrounds (`#FFFFFF` / `#F5F6F8`): `*-color.svg` or `*-black.svg`
  - Dark backgrounds (`#0D1117` / `#111318`): `*-dark.svg` (optically thinned for halation) or `*-white.svg`
  - Signal Crimson backgrounds (`#D93829`): `*-white.svg` only
  - Single-colour print / monochrome UI: `*-black.svg`, `*-white.svg`, or `*-mono-d93829.svg`

## 5. Typography
- **Logo wordmark:** Custom geometric grotesk lowercase paths (never recreate by typing `hush-rs` in a stock font).
- **UI & documentation pairing:** Inter / Segoe UI (`600` headings, `400` body) paired with JetBrains Mono / Cascadia Code for CLI flags and `config.ini` snippets.

## 6. Don'ts
- Don't stretch, squash, shear, or rotate the mark.
- Don't close, shrink, or alter the 45° negative-space cut angle.
- Don't add drop shadows, outer glows, strokes, or gradients to the flat master.
- Don't recolour outside the four approved palette values.
- Don't place the light-mode lockup on dark backgrounds (use the `-dark` or `-white` variant).

## 7. Master Files & Contact
- **Masters & exports:** `assets/logo/` in [`jsoul-dev/hush-rs`](https://github.com/jsoul-dev/hush-rs)
- **License:** MIT (same as the repository)
