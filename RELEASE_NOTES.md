# Word Gremlin v0.1.2 Release Notes

**Word Gremlin v0.1.2** polishes desktop usability with reliable window focus restoration after accepting fixes, persistent correction-bubble placement, stall-free mouse hook startup, standardized chat Markdown rendering (`markdown-it-ts`), and full third-party attribution.

## New

- **Interactive Credits & Thank-You Modal (`Settings` header):** Clicking the version pill in Settings now opens a themed Thank-You & Credits popup showing the build date, maintainers, and attributions for Kyutai Labs, `pianobar`, Kaikki.org & English Wiktionary, Google & Google DeepMind developers, Agnes AI, Harper, `llama.cpp`, Tauri, and GIMP 3.
- **Third-Party License Notices (`THIRD_PARTY_NOTICES.md`):** Added a full dependency and asset attribution document (now bundled and verified in every portable release alongside `LICENSE`).
- **Versioned Portable Zip Output:** `python scripts/app_scripts/package_release.py --zip` now automatically outputs `release/WordGremlin-v<version>-Portable.zip`.

## Improved

- **Chat Markdown Rendering (`markdown-it-ts`):** Replaced the custom regex Markdown renderer with `markdown-it-ts`, adding full CommonMark support (including `>` blockquotes, tables, and nested lists) with `http://`/`https://`-only link validation and `--gremlin-*` theme styling.
- **Documentation & Dictionary Attribution:** Updated `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`, and `docs/FOR_DUMMIES.md` to accurately credit Kaikki.org / English Wiktionary (`CC BY-SA 4.0`) and `v0.1.2` behavior.

## Fixed

- **Window Focus & Auto-Paste After Accept:** Clicking **Accept** now unconditionally yields overlay click-through and restores foreground focus to your original window (fixing both manual `Ctrl+V` when auto-paste is disabled and automated `Ctrl+V` when auto-paste is enabled).
- **Correction Popup Position Persistence:** Dragging the diff/correction bubble now remembers its position across Accept, Dismiss, and auto-hide instead of snapping back to the mascot.
- **Startup Mouse Input Stall:** Decoupled the Windows `WH_MOUSE_LL` hook thread from Tauri hit-testing so WebView2 startup no longer briefly locks the cursor.

## Upgrade & Packaging Notes

- **Supported Platforms:** Windows (`x86_64` primary desktop bundle with `word-gremlin.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`), with Linux/macOS CI & release-asset matching.
- **Portable Bundle:** Run `python scripts/app_scripts/package_release.py --zip` to build and verify `release/WordGremlin-v0.1.2-Portable.zip`.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
