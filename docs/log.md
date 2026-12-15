# `draftback` — Verification & Bug Log

## Latest Verification

- **Build**: `cargo check --workspace` — passed (**0 warnings**).
- **Unit tests**: `cargo test --workspace` — passed (**21/21**):
  - `draftback-core`: **16/16** (`PrivacyConfig` rules, `DraftDebouncer` baseline-on-focus / debounce / context-switch / 64 KiB cap / empty text, `decode_vietnamese` Raw/Telex/VNI, `KeystrokeBuffer`, and `DraftStore` SQLCipher encryption / session upsert / FTS5 Vietnamese search / TTL+cap pruning).
  - `draftback-macos`: **5/5** (`is_secure_role`, `needs_manual_accessibility`, `is_text_input_role`, `is_hardware_key_event`, `map_keycode_to_input`).
- **Live macOS verification**:
  - `draftback status`: `accessibility: true, input_monitoring: true`.
  - `draftback history` & `draftback prune`: initialized OS Keychain key + SQLCipher `drafts.db` + FTS5 schema cleanly (`no drafts saved yet`, `pruned drafts: expired=0, over_quota=0`).
  - `draftback watch --debug --telex`: verified live `[ax]` capture in Apple Notes (`AXTextArea`) and Sublime Text Save dialog (`AXTextField`), and verified live `[fallback/telex]` capture in Sublime Text main editor (`kCGHIDEventTap`).

## Resolved Bugs & Findings

1. **Missing `NSRunningApplication::processIdentifier` in `objc2-app-kit` 0.3.2**
   - *Cause*: `processIdentifier` is gated behind the `libc` Cargo feature.
   - *Fix*: Enabled `"libc"` feature in [crates/platform-macos/Cargo.toml](file:///Volumes/T7/draftback/crates/platform-macos/Cargo.toml).

2. **`watch` stuck reporting Terminal/Orca instead of active app**
   - *Cause*: Without a macOS `CFRunLoop`/`NSRunLoop`, `NSWorkspace::sharedWorkspace().frontmostApplication()` caches the initial app, and `AXUIElementCreateSystemWide()` returns `-25204` (`kAXErrorCannotComplete`).
   - *Fix*: Added `frontmost_pid_from_window_list()` using `CGWindowListCopyWindowInfo` (on-screen layer `0`, `alpha > 0`) + `NSRunningApplication::runningApplicationWithProcessIdentifier` in [ax_ffi.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/ax_ffi.rs) and [workspace.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/workspace.rs).

3. **Sublime Text main editor invisible to Accessibility API**
   - *Cause*: Sublime Text renders its editor on a custom canvas and only exposes `AXWindow` (`settable=false`, `has_str=false`).
   - *Fix*: Implemented hybrid `CGEventTap` hardware keystroke fallback + offline `vi` Telex/VNI decoder in [event_tap.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/event_tap.rs) and [vietnamese.rs](file:///Volumes/T7/draftback/crates/core/src/vietnamese.rs).

4. **`CGEventTap` silent on `kCGSessionEventTap` with strict `user_data != 0` filter**
   - *Cause*: `kCGSessionEventTap` + rejecting `user_data != 0` dropped valid hardware events on some setups.
   - *Fix*: Preferred `kCGHIDEventTap` (with `kCGSessionEventTap` fallback), kept only `source_pid != 0` + `Command`/`Control` filtering, and added `debug tap:` / `debug key:` logs under `--debug` in [event_tap.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/event_tap.rs).

5. **Automated GUI testing via `orca computer`**
   - *Finding*: `orca computer` operates in the background (`AXReplaceSelection` and `CGEventPostToPid`), so target windows stay behind the foreground app and synthetic keystrokes bypass `kCGHIDEventTap`. Live HID fallback verification requires physical keystrokes.
