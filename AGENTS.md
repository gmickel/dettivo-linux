# Dettivo for Linux — agent operating instructions

Dettivo for Linux is the native Omarchy/Hyprland port of Gordon Mickel's speech workstation: a Rust daemon, Qt 6 Quick surfaces, and ggml engine processes.

Use the Flow skill for development work in this repository.

## Workflow and staffing

- **Models:** The active session implements. Reviews run on `gpt-6.2-sol` at `medium` reasoning effort from another model family through `codex exec` first, or `cursor-agent` when Codex has no usage left. If neither can reach `gpt-6.2-sol`, stop and say so rather than substituting another model.
- **PR review bots:** Cursor Bugbot or GitHub Copilot, whichever completes a review. Bugbot reviews every push on its own; request Copilot only when Bugbot has not reviewed the current head. A PR merges once one of them has reviewed the head it merges and no review thread is open: fix or answer each finding first. Never trigger or count the Codex bot or any other review bot; `gpt-6.2-sol` reviews run locally through the CLIs.
- **Specs:** Active specs live under `.flow/specs/open/`, parked specs under `.flow/specs/parked/`, and finished specs under `.flow/specs/`.

## Repository rules

- **Public GPL-3.0-or-later repository and private archive boundary.** `gmickel/dettivo-linux` starts at the first public commit `e995766` (2026-09-24), and every change lands here. Pre-public history lives in the private archive `gmickel/dettivo-linux-dev` (`~/work/dettivo-linux-dev`, old worktrees under `~/work/dettivo-linux-dev-wt`). Read the archive for context when needed, but never commit to it, push to it, or bring its commits or branches here: every commit there carries the MIT licence, and one merge, cherry-pick, or push would make that history public. Commit SHAs and PR numbers cited in `.flow/` evidence and `docs/reports/` from before 2026-09-24 refer to the archive.
- **Release gate vs. PR checks.** `just build test lint` is the release gate; CI runs it in a digest-pinned Arch container, and every job is reproducible locally with the recipes on its `run:` line. A tag ships only with the gate green on the released commit (`docs/RELEASING.md`). A pull request merges on the checks for what it changed (`cargo test -p <crate>`, the affected Qt or QML test, fmt and clippy on touched crates) and the review-bot rule above, without waiting for the full gate locally or in CI (pending CI is no blocker). Fix any CI failure the change caused before the next release.
- **ADRs are the documentation.** Decisions live under `docs/adr/`; add or update a record whenever a decision lands or changes. Every document—ADR or user-facing—leads with what it does for the reader, never a list of caveats.
- **Design is the bar.** Every surface resolves from Omarchy theme tokens and must look right on every theme. The baselines under `docs/design/` are references, and a person judges the running product.
- **Visual checks are optional tools, never gates.** `just qa-visual` and its companions run by hand on the desktop (ADR 0066). Never add them, or any render diff against baselines, to a GitHub workflow or the release gate.
- **Files stay small.** Rust and C++ under 500 lines, QML under 300; split rather than allowlist hand-written code. Crate dependency edges are declared and linted (`just lint-edges`, `just lint-file-length`).
- **Configuration is files.** Everything is configurable through `config.toml`; the GUI is a convenience, never the only path.
- **Planning documents never enter this repository.** The masterplan and research live in the vault; `STRATEGY.md`, the ADRs, design baselines, user docs, and `.flow/specs/` are the in-repo record.
- **Commits** follow Conventional Commits. Stage only named files.
