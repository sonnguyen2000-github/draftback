# `draftback` — A–Z Testing & Verification Runbook

This runbook defines the end-to-end verification procedure for agents and developers after any change to `draftback-core`, `draftback-macos`, `draftback-cli`, or `draftback-app`.

---

## A. Pre-Flight & Build Gate

Run from `/Volumes/T7/draftback`:

```bash
cargo check --workspace
cargo test --workspace
cargo build --workspace
```

**Pass criteria**:
- `cargo check --workspace` exits `0` with **0 warnings**.
- `cargo test --workspace` passes **100%** of unit tests across `draftback-core`, `draftback-macos`, and `draftback-app`.
- `cargo build --workspace` produces `target/debug/draftback` and `target/debug/draftback-app`.

---

## B. Automated Unit Test Matrix

Verify each crate's core invariants remain covered:

- `draftback-core`:
  - `PrivacyConfig`: blocks `AXSecureTextField` and denylisted bundle IDs (`1Password`, `Bitwarden`, `Keychain Access`).
  - `DraftDebouncer`: baseline-on-focus (`dirty = false`), 64 KiB edit-window cap, whitespace-only ignore, immediate flush on context change, immediate flush on field clear/submit (`debouncer_flushes_dirty_draft_when_field_clears_on_submit`), and window-title-change + clear (`debouncer_flushes_dirty_draft_when_window_title_changes_and_field_clears`).
  - `vietnamese`: `Raw` / `Telex` / `Vni` decoding, `KeystrokeBuffer` dynamic `window_title` merge, `flush_if_app_changed`, and `rescue_fast_submit_keys`.
  - `DraftStore`: SQLCipher encryption + wrong-key rejection, OS Keychain key handling, session upsert + AX unrelated-input preservation, FTS5 Vietnamese search, TTL & disk-cap pruning, `StorageSettings` sanitization, `stats`, and `clear_all`.
- `draftback-macos`:
  - Role/subrole security checks (`is_secure_role`, `is_text_input_role`), `needs_manual_accessibility`, `is_code_editor`, `is_terminal_app`, `is_terminal_element`, `prefers_keystroke_fallback`.
  - `event_tap`: `is_hardware_key_event`, `map_keycode_to_input`.
  - `app_icon_png_bytes`: 32×32 PNG (< 32 KiB).
- `draftback-app`:
  - `encode_base64`, `parse_decode_mode`, `record_to_dto`, `BoundedIconCache` eviction, tray status labels & icon dot colors (green active / yellow paused), `is_allowed_external_url`.

---

## C. CLI & Encrypted Store Smoke Test

```bash
./target/debug/draftback status
./target/debug/draftback history 5
./target/debug/draftback prune
```

**Pass criteria**:
- `status` prints `accessibility: true, input_monitoring: true`.
- `history 5` reads from encrypted SQLCipher `drafts.db` without errors.
- `prune` exits `0` with `pruned drafts: expired=..., over_quota=...`.

---

## D. Desktop App Launch & Idle Resource Audit

Restart `draftback-app` with the freshly built binary and verify Lazy WebView + idle footprint:

```bash
pkill -f "target/debug/draftback-app" || true
sleep 1
# Launch target/debug/draftback-app in background (daemon), wait 3-4s to settle
PID=$(pgrep -n -f "target/debug/draftback-app")
ps -o pid,rss,%cpu,comm -p "$PID"
footprint "$PID" | head -n 25
pgrep -P "$PID" -fl || echo "no child processes (0 WebKit helpers)"
```

**Pass criteria**:
- `draftback-app` stays alive without crashing.
- **0 child WebKit processes** while the Quick Search window is closed (Lazy WebView).
- Idle CPU settles to low single-digit `%` (~`0.1%–2%` depending on active window polling) and `Footprint` stays compact (~`4–20 MiB` in debug, lower in release).

---

## E. Live Automated E2E Capture (AX Normal, Fast Clear/Submit, Window Switch)

While `draftback-app` is running, test live `AXValue` capture via `TextEdit` using distinct prefixes (so `is_same_ax_draft_edit` does not merge separate test cases into one row):

> **Important**: After opening/activating a new empty `TextEdit` document, wait `~0.5s` so `draftback-app` records `""` as the **baseline-on-focus** before setting test text.

```bash
TS=$(date +%s)
osascript -e 'tell application "TextEdit" to make new document' -e 'tell application "TextEdit" to activate'
sleep 0.6

# 1. AX Normal (> 600ms debounce)
osascript -e "tell application \"TextEdit\" to set text of front document to \"normal-ax-$TS\""
sleep 1.0
./target/debug/draftback search "normal-ax-$TS"

# 2. Fast Clear/Submit (< 600ms debounce, simulates fast type + Enter clearing the box)
osascript -e "tell application \"TextEdit\" to set text of front document to \"fastclear-$TS\""
sleep 0.2
osascript -e 'tell application "TextEdit" to set text of front document to ""'
sleep 0.4
./target/debug/draftback search "fastclear-$TS"

# 3. Immediate Window Switch (< 600ms debounce, closes doc & switches to Finder)
osascript -e "tell application \"TextEdit\" to set text of front document to \"win-switch-$TS\""
sleep 0.2
osascript -e 'tell application "TextEdit" to close front document saving no' -e 'tell application "Finder" to activate'
sleep 0.4
./target/debug/draftback search "win-switch-$TS"
```

**Pass criteria**:
- All 3 searches (`normal-ax-$TS`, `fastclear-$TS`, `win-switch-$TS`) return a matching `[ax]` `TextEdit` record.
- No unsaved `TextEdit` scratch window is left open.

---

## F. Desktop UI & Settings Verification (Optional GUI Inspection)

When UI files (`crates/app/ui/*`) or Tauri commands change, open the window (`Cmd+Shift+D` or tray icon) and verify:
1. **Topbar & Tabs**: `[Drafts | Settings | About]` share uniform `50px` header height and `30px` control height with no vertical shift when switching tabs.
2. **Drafts Tab**: Date-grouped list (`Today` / `Yesterday`), FTS5 search, Basic vs Advanced (`show_advanced`) detail visibility, `Telex` / `VNI` / `Raw` live re-decoding, `Copy` toast + `Esc` close.
3. **Settings Tab**: `Theme` (`System` / `Dark` / `Light`) applies immediately, `Save & Apply` persists and shows feedback, `Prune Now` executes and updates stats, `Clear All` uses inline two-click confirmation (`Confirm Clear All?`).
4. **About Tab**: Displays `draftback v0.1.0`, `sonnh (@sonnguyen2000-github)`, `© 2026 · MIT License`, `GitHub Repo`, `Copy Diagnostics`, and pre-filled `Report a Bug`.
5. Closing the window destroys the WebView (0 `com.apple.WebKit` helpers remain).

---

## G. Manual-Only Checklist (Cannot Be Agent-Automated on macOS)

The following behaviors **must** be verified manually by a human because macOS blocks or distinguishes synthetic input from physical hardware events:

1. **Physical HID `CGEventTap` Fallback (`kCGHIDEventTap`)**:
   - *Why manual*: Synthetic keystrokes (`orca computer` / `CGEventPost`) have `source_pid != 0` or bypass `kCGHIDEventTap` and are intentionally filtered as non-hardware events.
   - *Test*: Type physically in **Sublime Text**, **VS Code**, **Terminal / iTerm2 / Termius**, and **Orca**. Confirm typed text is captured via `[fallback]` without capturing terminal stdout/scrollback or full source files.
2. **Real Vietnamese IME + Fast Enter + `Cmd+Tab`**:
   - *Why manual*: Requires physical hardware typing through EVKey / OpenKey / macOS Telex or VNI.
   - *Test*: Type a Vietnamese phrase rapidly and press `Enter` immediately (no pause), or `Cmd+Tab` immediately to another window; confirm the phrase appears in `draftback` (`Cmd+Shift+D`).
3. **Global Shortcut & Menu Bar Tray**:
   - *Why manual*: `Cmd+Shift+D` is a system-wide Carbon/Cocoa hotkey and the macOS menu bar extra (`NSStatusItem`) is outside normal window automation.
   - *Test*: Verify green dot (Active) / yellow dot (Paused), dynamic `Pause Capture (Active)` / `Resume Capture (Paused)` label, and `Open Quick Search` / `Settings...` / `About draftback` / `Quit`.
4. **Privacy & Password Managers**:
   - *Why manual*: Requires real credential apps (`1Password`, `Bitwarden`, `Keychain Access`) or a real `AXSecureTextField` password input.
   - *Test*: Type in a password field and in a denylisted app; confirm **nothing** is recorded in `draftback`.
5. **First-Time TCC Permission Prompts**:
   - *Why manual*: macOS Accessibility and Input Monitoring dialogs require physical user approval in System Settings.
6. **Visual Polish Check**:
   - *Why manual*: Verify Native macOS / Raycast theme contrast and legibility across macOS `Light` and `Dark` appearances.

---

## H. Post-Test Documentation Update

After running this runbook, update [docs/log.md](file:///Volumes/T7/draftback/docs/log.md) with the latest `cargo test` count, idle footprint measurement, E2E pass/fail results, and any newly resolved bugs.

---

## Windows Testing Runbook (x64 & ARM64)

### 1. Automated Unit & Release Build Checks

```powershell
cargo test -p draftback-core -p draftback-windows -p draftback-win-ipc -p draftback-win-daemon -p draftback-win-ui
powershell -ExecutionPolicy Bypass -File scripts\build-windows-release.ps1
```

### 2. CLI & Hybrid Capture E2E

```powershell
draftback.exe status
draftback.exe watch --debug
# Type in Notepad (UIA [ax]), Explorer/VS Code (WH_KEYBOARD_LL [fallback/telex]), and a password field (must be skipped)
draftback.exe history 10
draftback.exe search "<keyword>"
```

### 3. Daemon + UI Helper + Installer Checklist

- [ ] **Idle footprint**: `draftback-daemon.exe --skip-onboarding` stays under ~10 MB Private RAM and ~0% CPU.
- [ ] **Named Pipe IPC**: `draftback-daemon.exe --ipc-probe` returns `ok: true` for `status`, `get_stats`, `set_paused`, `list_drafts` in < 5 ms.
- [ ] **UI Helper (`draftback-ui.exe`)**:
  - Launches cleanly via `Ctrl+Shift+D` or System Tray menu (`Open Draftback`).
  - Onboarding 3-step flow completes and initializes encrypted `drafts.db` via Windows Credential Manager (`wincred`).
  - Drafts tab: FTS5 search, `[Auto | Raw]` toggle, `Enter` copies & closes process (`0` remaining `draftback-ui.exe` processes).
  - Settings tab: `Open at login` (`HKCU\...\Run`), `Capture Administrator windows` (Scheduled Task `DraftbackDaemon` with `RL HIGHEST`), `Theme` (`System`/`Dark`/`Light`), `Prune Now`, `Clear All`.
- [ ] **Silent Installer & Uninstaller**:
  - `Draftback-v<ver>-windows-<arch>-setup.exe /S` installs to `%LOCALAPPDATA%\Programs\Draftback` and starts `draftback-daemon.exe`.
  - `%LOCALAPPDATA%\Programs\Draftback\Uninstall.exe /S` stops daemon/UI, removes `Run` key + `DraftbackDaemon` task, and deletes `%LOCALAPPDATA%\Programs\Draftback`.
