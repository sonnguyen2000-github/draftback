# `draftback` — Verification & Bug Log

## Latest Verification

- **Build**: `cargo check --workspace` — passed (**0 warnings**).
- **Unit tests**: `cargo test --workspace` — passed (**45/45**):
  - `draftback-core`: **29/29** (`PrivacyConfig` rules, `DraftDebouncer` baseline-on-focus / debounce / context-switch / dynamic-title merge / clear-on-submit flush / 64 KiB cap / empty text, `decode_vietnamese` & `decode_fallback` Auto/Raw/Telex/VNI/Korean2Set/JapaneseRomaji, `resolve_decode_mode_for_input_source` incl. `XKey`/`GoTiengViet`/`VNKey`, `KeystrokeBuffer` dynamic-title merge / `flush_if_app_changed`, `rescue_fast_submit_keys`, and `DraftStore` SQLCipher encryption / `input_source_id` migration & session split / FTS5 Vietnamese search / TTL+cap pruning / `StorageSettings` incl. `show_dock_icon`, `open_at_login`, `fallback_decoder` / `stats` + `clear_all`).
  - `draftback-macos`: **9/9** (`is_secure_role`, `needs_manual_accessibility`, `is_code_editor`, `is_terminal_app`, `is_terminal_element`, `prefers_keystroke_fallback`, `is_text_input_role`, `is_hardware_key_event`, `map_keycode_to_input`, `app_icon_png_bytes` < 32 KiB).
  - `draftback-app`: **7/7** (`encode_base64`, `parse_decode_mode`, `record_to_dto` Raw/Telex re-decoding, `BoundedIconCache` eviction, `tray_labels_reflect_active_and_paused_states`, `tray_template_icons_are_monochrome_and_distinct`, `validates_allowed_external_urls`).
- **Live macOS verification**:
  - `draftback status`: `accessibility: true, input_monitoring: true`.
  - `draftback history` & `draftback prune`: initialized OS Keychain key + SQLCipher `drafts.db` + FTS5 schema cleanly.
  - Automated E2E (`draftback watch` + `TextEdit` + `orca computer`): captured `"xin chào draftback e2e"` via `[ax]`, persisted to encrypted SQLCipher `drafts.db`, verified in `draftback history 5` and `draftback search "draftback"`.
  - `draftback watch --debug --telex`: verified live `[ax]` capture in Apple Notes (`AXTextArea`) and Sublime Text Save dialog (`AXTextField`), and verified live `[fallback/telex]` capture in Sublime Text main editor (`kCGHIDEventTap`).
  - `draftback-app` (Lazy WebView, debug build idle): `Footprint` **4,416 KB (~4.3 MiB)**, `RSS` **10,992 KB (~10.7 MiB)**, **0.0% CPU**, **0 child WebKit processes** while Quick Search window is closed (after opening WebView once, WebKit stays ~71.5 MB + 3 XPC helpers).
  - `Draftback` (`v0.1.2`, macOS `.macOS(.v26)` Liquid Glass `.toolbar` + `draftback-ffi`): self-installed from `Draftback-v0.1.2-macos-arm64.dmg` (`codesign --verify --deep --strict` OK, `hdiutil verify` VALID) and verified end-to-end via `orca computer`:
    - Default `780×580` window (`win.minSize = 720×540`) across Onboarding (native `.pickerStyle(.segmented)` in `.toolbar`), Drafts (`Reset` + `Grant Permission` banners), and Settings (`Uninstall` -> `Confirm Uninstall?`).
    - Complete `Uninstall`: confirmed `NO_PROCESS`, `APP_DELETED_OK` (`/Applications/Draftback.app`), `SUPPORT_DELETED_OK` (`~/Library/Application Support/draftback`), and `PREFS_DELETED_OK` (`~/Library/Preferences/com.draftback.app.plist`).
    - Reinstall from `Draftback-v0.1.2-macos-arm64.dmg`: confirmed Onboarding Step 1 (`Welcome to Draftback`) automatically reappears on first launch.
  - `Draftback` (`v0.1.1`): verified debug build (`swift build`), 3-step first-launch **Onboarding** ([onboarding_step1.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/onboarding_step1.png), [onboarding_step2.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/onboarding_step2.png), [onboarding_step3.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/onboarding_step3.png) — defers Keychain/TCC prompts until user confirmation), `orca computer` screenshots across all 3 main tabs ([full_test_drafts.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/full_test_drafts.png), [full_test_settings.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/full_test_settings.png), [full_test_about.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/full_test_about.png) — 0px header shift, `[Auto | Raw]` toggle, `XKey` (`com.codetay.inputmethod.XKey`) auto-detected to Telex Vietnamese, `window.platform.layer == 0`, `.miniaturizable` enabled), `System Events` right-side `status menu` + `NSApp.mainMenu` (`Apple, Draftback, Edit`, no `File`), **Open at login** (`SMAppService.mainApp` + LaunchAgent `~/Library/LaunchAgents/com.draftback.app.plist` verified via `plutil -lint` ON/OFF), red Close button & `Cmd+W` (closes window, keeps daemon alive), tray-icon click reopen, `Cmd+Q` (clean exit `0`), closed-window `footprint` **44 MB** (`CG Image`: **560 KB**, **0** child processes), and release installer via [scripts/build-macos-release.sh](file:///Volumes/T7/draftback/scripts/build-macos-release.sh) (`dmgbuild` + [generate-dmg-bg.swift](file:///Volumes/T7/draftback/scripts/generate-dmg-bg.swift) -> `Draftback-v0.1.1-macos-arm64.dmg`, `codesign --verify --deep --strict` OK, `otool -L` system dylibs only, `hdiutil verify` VALID, Finder window visually verified at [dmg_window_styled.png](file:///Users/sonnh/.gemini/antigravity-cli/brain/287d9ed0-04a2-4fd2-818a-02d09673d1c0/scratch/dmg_window_styled.png)).
  - Live `draftback-app` E2E (`TextEdit` via `osascript`, verified with `draftback search`):
    - AX Normal (`normal-ax-*`, > 600ms debounce): **PASS** (`#102 [ax] TextEdit`).
    - Fast Clear/Submit (`e2e-ax-fastclear-*`, 200ms < 600ms debounce then cleared to `""`): **PASS** (`#101 [ax] TextEdit`).
    - Immediate Window Switch (`e2e-ax-switch-*`, 200ms < 600ms debounce then closed & switched to `Finder`): **PASS** (`#101 [ax] TextEdit`).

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

6. **Sublime Text 1-letter fragmentation & VS Code full-file AX dumps**
   - *Cause*: Sublime Text untitled tabs mutate `window_title` on every keystroke, causing `KeystrokeBuffer` and `DraftStore` to split each character into a separate draft; VS Code (`AXManualAccessibility`) virtualizes/updates `AXValue` and window titles (`5 problems in this file`), dumping entire source files (< 64 KiB).
   - *Fix*: Updated `KeystrokeBuffer`, `DraftDebouncer`, and `DraftStore` to merge same-app sessions across dynamic `window_title` changes (concatenating fallback raw keys and re-decoding Telex), skipped whitespace-only flushes (bare Enter), and routed code editors (`is_code_editor` in `draftback-macos`) to keystroke fallback only.

7. **1.02 GiB RAM usage in `draftback-app`**
   - *Cause*: Background capture thread lacked `objc2::rc::autoreleasepool` (leaking ObjC objects 20×/s), `NSImage::TIFFRepresentation()` dumped full 1024×1024 `.icns` bitmaps and repeated them 60× per `search_drafts` IPC call (`Malloc Large (empty): 550.3M`, `owned unmapped: 234.9M`), and each 100ms tick polled `inspect_focus` + `capture_snapshot` twice.
   - *Fix*: Wrapped AppKit calls in `autoreleasepool`, switched `app_icon_png_bytes` to 32×32 `CGImageForProposedRect_context_hints` PNG (< 32 KiB), moved icons to a deduplicated `get_app_icon` IPC + JS `iconCache`, and unified polling into single-pass `MacOsCapture::poll_once` at 250ms.

8. **Stray symbols from `Option`/`Fn` shortcuts (e.g. `Option+K` -> `˚`) in fallback capture**
   - *Cause*: `is_hardware_key_event` only filtered `Command` and `Control`, letting `Option` (`1 << 19`) and `Fn` (`1 << 23`) shortcuts produce Unicode characters into `KeystrokeBuffer`.
   - *Fix*: Always filter `Command`, `Control`, and `Fn` while keeping `Shift`/`Caps Lock`, and added a configurable `ignore_option_shortcuts` setting (default `true`, live-togglable in the UI Limits panel) in [storage.rs](file:///Volumes/T7/draftback/crates/core/src/storage.rs), [event_tap.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/event_tap.rs), and [main.rs](file:///Volumes/T7/draftback/crates/app/src/main.rs).

9. **Terminal apps & embedded terminals capturing stdout/scrollback alongside typed commands**
   - *Cause*: macOS `Terminal.app`, `iTerm2`, `Termius`, and embedded `xterm.js` elements expose terminal screen + scrollback buffer through `AXTextArea` `AXValue`, so any command output triggered `DraftDebouncer` to store stdout.
   - *Fix*: Added `is_terminal_app` (including `Termius`, `Tabby`, `SecureCRT`), `is_terminal_element` (dynamic `"terminal"` / `"xterm"` check on `AXDescription`/`AXTitle`), and `prefers_keystroke_fallback` in [crates/platform-macos/src/lib.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/lib.rs) so terminals bypass `AXValue` and record only hardware keystrokes typed by the user.

10. **Fallback session merges gluing separate messages together & blank AX rows**
    - *Cause*: `DraftStore::save_draft` concatenated `prev_raw` + `next_raw` with no separator even after long pauses (>= 3s) or bare-Enter submissions, and `DraftDebouncer` allowed whitespace-only `AXValue` snapshots.
    - *Fix*: Added `merge_fallback_raw` in [storage.rs](file:///Volumes/T7/draftback/crates/core/src/storage.rs) to insert `\n` when the pause is `>= 3s` while keeping `< 3s` mid-word/sentence pauses contiguous, and filtered whitespace-only `AXValue` snapshots in [lib.rs](file:///Volumes/T7/draftback/crates/core/src/lib.rs).

11. **AX session upsert overwriting earlier queries in Siri/Raycast/search boxes**
    - *Cause*: Within the 5-minute merge window, `DraftStore::save_draft` overwrote the previous `ax` row even when the user cleared/submitted the box and typed an unrelated new query.
    - *Fix*: Added `is_same_ax_draft_edit` in [storage.rs](file:///Volumes/T7/draftback/crates/core/src/storage.rs) so `ax` only updates in place when sharing a common prefix with the active draft; unrelated new inputs insert a new row.

12. **Missed input on fast `type + Enter` submit or rapid window/app switching**
    - *Cause*: (1) `DraftDebouncer::observe` cleared `dirty = false` and `stored_text = ""` without flushing when an AX field emptied on Enter/submit, and `prev.last_observed.starts_with("")` masked `window_title` changes on submit; (2) window/app transitions from fallback to AX, `SelfApp` (`Cmd+Shift+D`), or another fallback app could drop queued `CGEventTap` keys or delay flushing until the 600ms debounce timer; (3) fixed 150ms polling could miss ultra-fast `< 150ms` `type + Enter` cycles in AX boxes.
    - *Fix*: Flushed dirty AX drafts on field clear (`DraftDebouncer::observe` + `is_dirty`) in [lib.rs](file:///Volumes/T7/draftback/crates/core/src/lib.rs); added `KeystrokeBuffer::flush_if_app_changed` and `rescue_fast_submit_keys` in [vietnamese.rs](file:///Volumes/T7/draftback/crates/core/src/vietnamese.rs); added `KeystrokeTapHandle::recv_batch_timeout` in [event_tap.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/event_tap.rs); and updated [crates/app/src/main.rs](file:///Volumes/T7/draftback/crates/app/src/main.rs) (`wait_for_next_poll` with 40ms active/immediate-Enter wakeup + `last_fallback_ctx` preservation + `SelfApp`/`Blocked`/`None` flushing) and [crates/cli/src/main.rs](file:///Volumes/T7/draftback/crates/cli/src/main.rs).

13. **UI layout overflow & broken scrolling on long drafts / long URL titles**
    - *Cause*: `html, body` and `.shell` lacked `overflow: hidden`, `.split` used `grid-template-columns: 268px 1fr` (allowing `minmax(auto, 1fr)` expansion), and `.preview-pane` / `.draft-list` / `.preview-text` lacked `min-height: 0; overflow: hidden;` and ellipsis clamping on `.preview-meta > span`, causing long drafts and unbreakable URLs to push `.topbar`/`.statusbar` out of view instead of scrolling internally.
    - *Fix*: Locked viewport overflow on `html, body, .shell`, switched `.split` to `268px minmax(0, 1fr)`, added `min-height: 0` + internal scroll/wrap (`overflow-y: auto; overflow-wrap: anywhere;`) on `.draft-list` / `.preview-text`, and clamped `.preview-meta > span` with `text-overflow: ellipsis` + hover `title` tooltip in [styles.css](file:///Volumes/T7/draftback/crates/app/ui/styles.css) and [app.js](file:///Volumes/T7/draftback/crates/app/ui/app.js).

14. **Uninstall hang on main thread, `cfprefsd` plist rewrite, & cramped window sizing (`v0.1.2`)**
    - *Cause*: Calling `/usr/bin/security` and `/usr/bin/tccutil` synchronously via `Process.waitUntilExit()` on the main thread inside `uninstallCompletely()` could block before `NSApp.terminate(nil)`, and deleting `~/Library/Preferences/com.draftback.app.plist` while the process was still alive allowed `cfprefsd` to flush it back on exit. Meanwhile, `720×540` with no `win.minSize` caused the Drafts split pane + permission banner to feel cramped.
    - *Fix*: Moved all external cleanup (`Application Support`, `LaunchAgents`, `defaults delete`, `Preferences/*.plist`, `security delete-generic-password`, `tccutil reset Accessibility/ListenEvent`, and `rm -rf Draftback.app`) into a single detached `/bin/sh` process running after `sleep 0.5` post-`NSApp.terminate(nil)` in [DraftbackBridge.swift](file:///Volumes/T7/draftback/apps/macos-swift/Sources/Draftback/DraftbackBridge.swift), updated default window size to `780×580` with `win.minSize = 720×540` in [AppDelegate.swift](file:///Volumes/T7/draftback/apps/macos-swift/Sources/Draftback/AppDelegate.swift) and [ContentView.swift](file:///Volumes/T7/draftback/apps/macos-swift/Sources/Draftback/ContentView.swift), replaced Onboarding's custom pill with native `.pickerStyle(.segmented)`, and added 1-click `Reset` buttons on Accessibility & Input Monitoring banners.
