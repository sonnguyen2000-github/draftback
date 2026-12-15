# draftback

Offline-first, open-source draft recovery tool for desktop.

## Workspace Layout

- `crates/core` (`draftback-core`): Cross-platform domain types, privacy configuration, and capture traits.
- `crates/platform-macos` (`draftback-macos`): macOS Accessibility / Input Monitoring capture adapter.
- `crates/cli` (`draftback-cli`): CLI entrypoint (`draftback`).

## Commands

```sh
cargo check --workspace
cargo test --workspace
cargo run -p draftback-cli
```
