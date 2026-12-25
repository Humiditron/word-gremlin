# Word Gremlin v1.0.0 Release Notes

**Word Gremlin v1.0.0** is the first major release, introducing the **Four-Stage Spellchecking & Context-Aware Ranking Pipeline**, **Proofread Studio** inside the unified floating **Workbench Shell** (`Ctrl+Shift+P`), unified zero-emoji profile-themed UI chrome, turnkey release and CI asset automation, and a full-stack 18-pillar code audit across Rust, TypeScript, Python, and PowerShell.

For exhaustive technical changes, see [`CHANGELOG.md`](CHANGELOG.md#100---2026-12-25).

## New

- **Four-Stage Spellchecking & Opt-In Context Ranking:** Combines Double-Metaphone phonetic indexing (`phonetic.fst`), staggered ANSI QWERTY-weighted OSA edit distance, split-word recovery (`alot` → `a lot`), `entries.short_gloss` dictionary definitions, a Stage 2 Early-Exit Margin Gate, optional Stage 3 glossed ONNX context ranking (`proofread.smart_ranking.enabled`, `0 B` retained when off), and Stage 4 log-space score fusion (`AutoCorrect` / `Suggest` / `Retain`).
- **Proofread Studio & Unified Workbench Shell (`Ctrl+Shift+P`):** Consolidates Chat, Proofread Studio (`Edit` / `Diff` / `Preview`, Triage Deck with inline Custom Write-In, Pocket TTS Read Aloud, drag-and-drop, Save As, Apply & Save / Apply & Copy), Bench, and Settings into a single floating Workbench with format-agnostic prose-vs-code grading, cancellable paragraph-gated LLM Deep Pass, clipboard auto-escalation (`> 250 chars`), and `.wgb` atomic crash recovery.
- **Profile-Themed Chrome & Busy-State Feedback:** Standardized monochrome SVG controls, profile-bound `--gremlin-*` buttons/progress bars, inline Custom Write-In in the quick-fix bubble, and the `blocks-shuffle-3` animated SVG spinner.

## Improved

- **Full-Stack Quality, Concurrency & Lifecycle Hardening:** Completed strict-plus TypeScript/Vite 8, Rust Edition 2024 (`PartFileGuard` RAII downloads, `JoinSet` async task supervision, explicit Clippy ratchets), and Python 3.14 / PowerShell (`_app_common.py`, `_skin_common.py`, Pydantic v2 manifest boundaries) audits with zero lint or type-check errors.
- **Turnkey CI Asset & Release Automation:** `upload_ci_assets.ps1 -Pack -IfChanged` (with optional `-SyncDecisionModels`) now backs both `cut_release.ps1` and `.githooks/pre-push` as a single checksum-gated asset pipeline.

## Upgrade Notes

- **Static `assets-v1` Bundles:** CI releases now consume chunked archives (`lexical.zip`, `pocket_tts_bundle.zip`, `skins.zip`, optional `decision_models.zip`, and `assets.sha256`). See [CONTRIBUTING.md](CONTRIBUTING.md#from-scratch-asset-build--release-workflow) for the turnkey sync and release commands.
- **Smart Ranking Default:** Stage 3 ONNX context ranking is strictly opt-in (`proofread.smart_ranking.enabled: false` by default) and retains zero memory when disabled.

## Supported Artifacts

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` or `.github/workflows/release.yml` (`release/WordGremlin-v1.0.0-Portable.zip` + `.sha256` sidecar).

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
