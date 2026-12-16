# `draftback`

Offline-first, open-source desktop draft-recovery daemon in Rust (macOS first, structured for cross-platform expansion).

## Invariants

- **Privacy-first**: check `PrivacyConfig::is_allowed` (denylist bundle IDs + `AXSecureTextField`) before reading `AXValue` or buffering keystrokes.
- **Baseline-on-focus**: record the first snapshot on focus as an unchanged baseline (`dirty = false`) so viewing files without typing emits nothing; cap oversized snapshots around the edit (`DEFAULT_MAX_SNAPSHOT_BYTES`).
- **macOS CLI focus**: CLI processes have no AppKit RunLoop (`NSWorkspace::frontmostApplication` goes stale and `AXUIElementCreateSystemWide` returns `-25204`); resolve live frontmost PID via `CGWindowListCopyWindowInfo` (layer 0, `alpha > 0`) + `AXUIElementCreateApplication`.
- **macOS TCC signing**: sign local dev builds with a stable certificate when avoiding repeated Accessibility / Input Monitoring permission resets.
- **Language**: respond to the user in Vietnamese.

## Project docs

- Ideas, architecture, step-by-step plan (done/todo), and file index: see `docs/plan.md`.
- Test runs, verification results, and resolved bugs/gotchas: see `docs/log.md`.
- A–Z agent & manual testing runbook: see `docs/testing.md`.

## Doc maintenance

After any code change that alters architecture, step status, test coverage, or resolves a bug, update `docs/plan.md` and/or `docs/log.md` (and `AGENTS.md` only when an invariant or pointer changes) before reporting completion.

## Agent skills

### Issue tracker

Local markdown files under `.scratch/<feature-slug>/`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context (`CONTEXT.md` + `docs/adr/` at the repo root). See `docs/agents/domain.md`.
