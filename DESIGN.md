# Word Gremlin — Design System (`DESIGN.md`)

Canonical UI tokens, typography, component contracts, and accessibility floors for all Word Gremlin surfaces (Mascot/Bubble, Chat Drawer, Settings Drawer, Proofread Review, Model Bench, and standalone tool windows).

## 1. Surface Mode

- **Mode:** **Operate** (dense desktop productivity & real-time assistant HUD).
- Prioritize precision, scannability, predictable keyboard navigation, and visual restraint over decorative chrome.

## 2. Locked Token Set

### Color Architecture (WCAG 2.2 AA Verified)

- **Canvas & Surface Ramp:** Near-black tinted subtly toward the active skin's anchor hue (`--gremlin-bg`). Never use pure `#000000` or `#FFFFFF` on surfaces. Derive sunken and elevated surfaces with `--gremlin-surface-sunk` (`color-mix(in srgb, var(--gremlin-bg) 82%, #07080d)`) and `--gremlin-surface-raised` (`color-mix(in srgb, var(--gremlin-bg) 90%, var(--gremlin-fg) 10%)`).
- **Primary Accent (`--gremlin-accent`):** Reserved for focus rings, active highlights, and headings (<10% of viewport). Must maintain **≥ 4.5:1** contrast against `--gremlin-bg`.
- **Structural Border / Active Fill (`--gremlin-border`):** Used for 1px structural borders and filled primary/active controls (`color: var(--gremlin-bg)`). Must maintain **≥ 4.5:1** contrast against `--gremlin-bg`.
- **Semantic Status Colors (1-to-1 invariant across all skins):**
  - `--gremlin-ok`: `#4ade80` (Success / Accepted — always emerald green, never overridden by skin hue)
  - `--gremlin-warn`: `#f5b841` (Warning / Caution — always amber)
  - `--gremlin-danger`: `#f06a6a` (Error / Pending Issue / Destructive — always coral red)
- **Dark Mode:** `color-scheme: dark` locked on `:root`. Native `<select>` options explicitly set `background` and `color` for Windows WebView2 dark mode compatibility.

### Staged Skin Palettes (`work/staged/*/theme.css`)

| Skin | `--gremlin-bg` | `--gremlin-fg` | `--gremlin-accent` | `--gremlin-border` | `--gremlin-ok` | `--gremlin-danger` |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| Default | `#161822` | `#f1f4f9` | `#f4c430` | `#3ea86c` | `#4ade80` | `#f06a6a` |
| `cybernetic` | `#141c20` | `#edf4f7` | `#4cc3f7` | `#3698c7` | `#4ade80` | `#f06a6a` |
| `gremlin` | `#1b1420` | `#f3eef6` | `#d67bfa` | `#b560d9` | `#4ade80` | `#f06a6a` |
| `kitty` | `#141f1b` | `#edf6f3` | `#42e0a8` | `#289e76` | `#4ade80` | `#f06a6a` |
| `sourCherry` | `#201416` | `#f7eff0` | `#ff7a7a` | `#e0555c` | `#4ade80` | `#f87171` |

### Typography Scale (4 Locked Steps)

- **UI / Prose Font (`--wg-font-sans`):** `"Segoe UI Variable", "Segoe UI", system-ui, -apple-system, sans-serif`
- **Code / Diff / Telemetry Font (`--wg-font-mono`):** `ui-monospace, "Cascadia Code", "Fira Code", Consolas, monospace`
- **Sizes:**
  - `--wg-text-xs: 11px` (micro-metadata, badges, keyboard hints)
  - `--wg-text-sm: 12px` (dense controls, table cells, secondary captions)
  - `--wg-text-base: 13px` (default body copy, chat messages, forms, proofread prose)
  - `--wg-text-lg: 15px` (panel titles, modal headings)
- Enable `font-variant-numeric: tabular-nums` on all timers, counters, latency readouts, and line-number gutters.

### Spacing & Elevation

- **8px Base Grid** (`4px` half-step strictly for tight internal gaps such as icon-to-label spacing).
- **Surface Ladder:** Whitespace → subtle tonal fill → `1px` border → elevated card. Floating desktop overlays use a crisp `1px–2px` border without stacking heavy multi-layer drop shadows inside child cards. Never nest cards inside cards.

## 3. Component & Interaction Contracts

- **Dialog Button Order:** Cancel / Secondary on the left; Primary CTA on the right (consistent across Proofread Review, Settings Drawer, and Bubble). Max **1** filled primary button per view or section.
- **Control Semantics:** `<button type="button">` for all actions and collapsible headers; `<a>` for navigation; toggles use `aria-pressed` or native checkbox/switch and apply immediately where no Save button exists.
- **Accessibility Floors (WCAG 2.2 AA):**
  - Visible `:focus-visible` ring (`2px solid var(--gremlin-accent)`, `2px` offset) on every interactive control; never `outline: none` without a `:focus-visible` replacement.
  - Minimum `24×24 CSS px` hit targets on all buttons, chips, pills, and close controls.
  - Every icon-only button requires an `aria-label`.
  - Async telemetry uses `role="status" aria-live="polite"`; error banners use `role="alert"`.
- **Layout & Motion:**
  - Use `100%` / `100dvh` (never `100vw` / `100vh`) and `overflow-x: clip` (never `overflow-x: hidden`).
  - Set `overscroll-behavior: contain` on all scrollable drawers, lists, and modals.
  - Animate `transform` and `opacity` only (<300ms); respect `prefers-reduced-motion`; gate decorative hover styles in `@media (hover: hover) and (pointer: fine)`.
- **Five Operational States:** Every panel and data view handles **Loading**, **Empty** (What happened → Why → Next CTA), **Sparse**, **Dense/Long UGC** (`min-width: 0` + truncation/wrapping), and **Error** (plain language + recovery path).
