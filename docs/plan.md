# `draftback` — Architecture, Plan & File Index

## Goal & Architecture

Local-first (drafts stay 100% on-device), open-source desktop draft-recovery daemon written in Rust (**macOS first**, structured for Windows/Linux expansion); the only outbound request is the GitHub Releases update check. Recovers unsaved or unsubmitted input within a configurable retention window (24h–48h, capped by RAM/disk budget).

- **Hybrid Capture**:
  1. **Primary (`AXValue` snapshots)**: Poll on 150ms (app) / 100ms (CLI), debounce 600ms, flush immediately on app/window focus change. Enable `AXManualAccessibility = true` once per PID for Chromium/Electron apps. Use **baseline-on-focus** so read-only viewing emits nothing, and cap oversized documents at 64 KiB around the edited region.
  2. **Fallback (`CGEventTap` + multi-language offline decoder)**: Listen-only `kCGHIDEventTap` (falling back to `kCGSessionEventTap`) captures physical keystrokes, filters out synthetic IME events (`source_pid != 0`) and `Command`/`Control`/`Fn` shortcuts, tracks live macOS keyboard `input_source_id` (`TISCopyCurrentKeyboardInputSource`, including `ABC`, `Telex`/`VNI`/`XKey`/`GoTiengViet`/`VNKey`, `Korean 2-Set`, `Japanese Romaji`), and decodes offline in `Auto` / `Raw` / `Telex` / `Vni` / `Korean2Set` / `JapaneseRomaji` modes.
- **Privacy & Security**:
  - Skip `AXSecureTextField` (role/subrole) and denylisted bundle IDs (`1Password`, `Bitwarden`, `Keychain Access`) before reading `AXValue` or buffering fallback keys.
  - Storage: SQLite + FTS5 + SQLCipher with platform key storage (`keyring`); on Linux, an existing `vault.key` is preferred and a mode-0600 local key file is created if Secret Service is unavailable. The Linux fallback is same-user readable and is not equivalent to Secret Service. Automatic TTL/disk-cap pruning.

## File Index

| Path | Responsibility |
| --- | --- |
| [Cargo.toml](file:///Volumes/T7/draftback/Cargo.toml) | Workspace manifest (`edition = "2024"`, `resolver = "3"`) |
| [AGENTS.md](file:///Volumes/T7/draftback/AGENTS.md) | Always-loaded invariants, doc pointers, and agent skill config |
| [docs/plan.md](file:///Volumes/T7/draftback/docs/plan.md) | Architecture, roadmap (done/todo), backlog, and file index |
| [docs/windows-plan.md](file:///Volumes/T7/draftback/docs/windows-plan.md) | Detailed Windows implementation plan (2-process Pure Rust, UIA + WH_KEYBOARD_LL, `iced` UI, NSIS/WinGet) |
| [docs/log.md](file:///Volumes/T7/draftback/docs/log.md) | Verification runs, test results, and resolved bugs/gotchas |
| [docs/testing.md](file:///Volumes/T7/draftback/docs/testing.md) | A–Z agent testing runbook and manual-only macOS checklist |
| [crates/core/src/lib.rs](file:///Volumes/T7/draftback/crates/core/src/lib.rs) | `AppContext`, `CaptureEvent`, `PrivacyConfig`, `PlatformCapture`, `DraftDebouncer` |
| [crates/core/src/storage.rs](file:///Volumes/T7/draftback/crates/core/src/storage.rs) | `DraftStore` (SQLite + FTS5 + SQLCipher), `keyring` key management, session upsert, `prune` |
| [crates/core/src/vietnamese.rs](file:///Volumes/T7/draftback/crates/core/src/vietnamese.rs) | `DecodeMode` (`Auto`/`Raw`/`Telex`/`Vni`/`Korean2Set`/`JapaneseRomaji`), `decode_fallback`, `decode_korean_2set`, `decode_japanese_romaji`, `KeyInput`, `KeystrokeBuffer` |
| [crates/platform-macos/src/lib.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/lib.rs) | `MacOsCapture`, `FocusDiagnostics`, `inspect_focus`, `AXManualAccessibility` |
| [crates/platform-macos/src/ax_ffi.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/ax_ffi.rs) | Safe RAII CoreFoundation/ApplicationServices FFI + `frontmost_pid_from_window_list` |
| [crates/platform-macos/src/workspace.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/workspace.rs) | `NSRunningApplication` / `NSWorkspace` app metadata lookup |
| [crates/platform-macos/src/event_tap.rs](file:///Volumes/T7/draftback/crates/platform-macos/src/event_tap.rs) | `CGEventTap` (`kCGHIDEventTap` -> `kCGSessionEventTap`) + hardware key filtering |
| [crates/cli/src/main.rs](file:///Volumes/T7/draftback/crates/cli/src/main.rs) | `draftback` CLI (`status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`, `--debug`, `--telex`/`--vni`/`--raw`) |
| [crates/app/Cargo.toml](file:///Volumes/T7/draftback/crates/app/Cargo.toml) | Tauri v2 desktop app manifest (`tauri` 2.13.1 + `global-shortcut` 2.4.1) |
| [crates/app/src/main.rs](file:///Volumes/T7/draftback/crates/app/src/main.rs) | Menu bar tray, `Cmd+Shift+D` hotkey, background capture daemon, IPC commands |
| [crates/app/ui/index.html](file:///Volumes/T7/draftback/crates/app/ui/index.html) | Spotlight-style quick-search UI + Telex/VNI/Raw toggle + keyboard navigation |
| [crates/ffi/src/lib.rs](file:///Volumes/T7/draftback/crates/ffi/src/lib.rs) | C-ABI static library (`draftback-ffi`) exposing core + macOS capture engine to native UIs |
| [apps/macos-swift/Package.swift](file:///Volumes/T7/draftback/apps/macos-swift/Package.swift) | 2-process native macOS app: `Draftback` AppKit daemon (`DraftbackDaemon`, linking `libdraftback_ffi.a`, 0 SwiftUI) + on-demand `Contents/Helpers/DraftbackUI.app` SwiftUI helper over `ipc.sock` |
| [apps/macos-swift/Sources/DraftbackDaemon/UpdateChecker.swift](file:///Volumes/T7/draftback/apps/macos-swift/Sources/DraftbackDaemon/UpdateChecker.swift) | Background GitHub Releases check via `releases/latest?cb=<ts>` redirect (launch + 6h, semver compare, cached result) + hybrid silent installer (`brew update-reset` our tap + `brew upgrade --cask draftback` + version verify, else SHA-256/codesign-verified DMG download → mount → swap → relaunch, progress stages + cleanup) + opt-in auto-install toggle (Settings + Onboarding) |
| [scripts/build-macos-release.sh](file:///Volumes/T7/draftback/scripts/build-macos-release.sh) | Builds signed `Draftback.app`, styled `Draftback-v<ver>-macos-<arch>.dmg` (`dmgbuild`), and `.sha256` |
| [crates/platform-windows/src/lib.rs](file:///Volumes/T7/draftback/crates/platform-windows/src/lib.rs) | `WindowsCapture` (`IUIAutomation` + `WH_KEYBOARD_LL` + `HKL`/IME detection) |
| [crates/platform-linux/src/lib.rs](file:///Volumes/T7/draftback/crates/platform-linux/src/lib.rs) | `LinuxCapture` (`AT-SPI` snapshots, privacy-gated evdev tap, X11 fallback metadata) |
| [crates/win-ipc/src/lib.rs](file:///Volumes/T7/draftback/crates/win-ipc/src/lib.rs) | NDJSON IPC protocol & per-user Named Pipe transport (`\\.\pipe\draftback-<USER_SID>`) |
| [crates/win-daemon/src/main.rs](file:///Volumes/T7/draftback/crates/win-daemon/src/main.rs) | `draftback-daemon.exe`: Win32 System Tray, `Ctrl+Shift+D`, capture loop, HKCU/Task Scheduler, updater |
| [crates/win-ui/src/main.rs](file:///Volumes/T7/draftback/crates/win-ui/src/main.rs) | `draftback-ui.exe`: On-demand Pure Rust (`iced` + `tiny-skia`) UI helper |
| [scripts/build-windows-release.ps1](file:///Volumes/T7/draftback/scripts/build-windows-release.ps1) | Builds Windows `setup.exe` (NSIS), `portable.zip`, `.sha256`, and optional `signtool` hook |

## Roadmap & Status

- [x] **Step 0 — Workspace scaffold** (`f32481f`): Rust workspace (`core`, `platform-macos`, `cli`), `.gitignore`, `README.md`.
- [x] **Step 1 — macOS Accessibility POC** (`6941b8f`, `276d5c9`, `2891148`): Real `AXIsProcessTrusted` + `CGPreflightListenEventAccess`, live frontmost app resolution, `AXSecureTextField` + denylist filtering, `AXManualAccessibility`, `DraftDebouncer` with baseline-on-focus + 64 KiB edit-window cap.
- [x] **Step 2 — Keystroke Fallback & Vietnamese Decoding** (`6941b8f`, `276d5c9`, `2891148`): `CGEventTap` (`kCGHIDEventTap`), synthetic IME event filtering, offline `vi` Telex/VNI decoder, hybrid CLI `watch` (`[ax]` + `[fallback/telex|vni|raw]`).
- [x] **Step 3 — Encrypted Storage & Retention (`draftback-core` + `draftback-cli`)**:
  - SQLite + FTS5 + SQLCipher (`bundled-sqlcipher-vendored-openssl`) encrypted local store (`DraftStore`).
  - OS Keychain key management via `keyring` (`com.draftback.daemon` / `db-encryption-key`).
  - Session upsert (merges AX snapshots in place; appends fallback lines within 5 min window), TTL (48h) & disk-cap (50 MiB) pruning.
  - CLI `watch` persistence + `history`, `search`, and `prune` subcommands.
- [x] **Step 4 — Desktop UI (`draftback-app`)**:
  - Tauri v2 menu bar / tray app (`ActivationPolicy::Accessory`) + **Lazy WebView** (creates `main` window on `Cmd+Shift+D` / tray click, destroys on close/`Esc`/copy; ~4.4 MiB idle footprint).
  - Background hybrid capture daemon (`AXValue` + `CGEventTap` + `DraftStore`) with self-app exclusion and Pause/Resume.
  - Native macOS / Raycast UI theme (`System` / `Dark` / `Light`), date-grouped draft list, `<kbd>` keycaps, thin SVG icons, Basic/Advanced toggle (`show_advanced`), dedicated Settings & About tabs (`Settings...` / `About draftback` tray menu items, GitHub Repo, pre-filled Report a Bug, Copy Diagnostics), FTS5 search, keyboard navigation, and clipboard copy toast.
  - Custom 100% vector Apple HIG 2D **A3 Keycap `[ a█ ]`** App Icon (`icon.png`, `icon.icns`, multi-res PNGs, `ui/app-icon.png`) applied to Dock via `NSApplication::setApplicationIconImage` (with `RunEvent::Reopen` support on Dock click), paired with matching `44×44` (`22pt @2x`) monochrome template Menu Bar icons (`tray-active.png` / `tray-paused.png` with bottom-right `||` pause badge via `icon_templated`) and Iconixto v3 UI icons.
  - Configurable `StorageSettings` (`ttl_hours`, `max_disk_mb`, `max_ram_cache_mb`, `ignore_option_shortcuts`, `show_advanced`, `show_dock_icon` toggling `ActivationPolicy::Regular`/`Accessory`, `theme` persisted in `settings.json`), calm Light/Dark themes, single topbar `Quit` button (`quit_app`), `BoundedIconCache`, SQLite `PRAGMA cache_size`, and instant-apply auto-save Settings (`Prune Now`, `Clear All`).

- [x] **Native macOS App (`apps/macos-swift` + `crates/ffi`)**:
  - **2-process architecture**: lightweight `Draftback` AppKit daemon (`Sources/DraftbackDaemon/`, linking `libdraftback_ffi.a`, 0 SwiftUI, **`15–17 MB`** idle footprint, **0.0% CPU**, **0 wakeups**) + on-demand `Contents/Helpers/DraftbackUI` SwiftUI helper (`Sources/DraftbackUI/`, communicating over `0600` Unix domain socket `ipc.sock`, exiting completely on `Cmd+W`/close).
  - macOS Tahoe (`.macOS(.v26)`) native Liquid Glass `.toolbar` (`[Drafts | Settings | About]`, prominent `Pause`/`Quit` pills), 3-step first-launch **Onboarding** (`Welcome` -> `Encrypted Vault / Keychain` -> `Permissions & Open at login + Auto-update`, deferring `draftback_engine_new()` until user confirmation), `[Auto | Raw]` Drafts toggle, right-side menu bar `NSStatusItem` whose click opens only the menu (`Open Draftback (Cmd+Shift+D)`, Pause/Resume, Settings, About, Quit; update CTA when available) where `Open Draftback` launches or focuses/activates the existing window in-place, `Cmd+W`/`Cmd+Q`/Minimize support, live macOS input-source auto-detect (`XKey`/`Telex`/`VNI`/`Korean`/`Japanese`/`Raw`), **Open at login** (`SMAppService.mainApp` + LaunchAgent plist fallback), and stable-identity code signing so Keychain ACL + TCC permissions survive updates.

- **Per-app capture policy for code editors/IDEs**: allow configuring IDEs (VS Code, Cursor, Sublime, JetBrains) as `ignore` or `delta-only` (since they have hot-exit/Git), while keeping full snapshots for Browser/Chat/Notes.
- **Dev code-signing helper**: release script auto-detects the stable Apple Development identity (`DRAFTBACK_SIGN_IDENTITY` override) so Keychain ACL + TCC permissions persist across rebuilds/updates.
- **Cross-platform expansion**: add `crates/platform-windows` (UIAutomation + `SetWindowsHookEx`) implementing `PlatformCapture` — see [docs/windows-plan.md](file:///Volumes/T7/draftback/docs/windows-plan.md) for the full Windows implementation plan.

## Linux (Ubuntu/Debian)

**Trạng thái: M0–M5 đã triển khai; M6 tài liệu và kiểm thử cơ bản trên VM đã hoàn tất một phần.** Trên Ubuntu 26.04 arm64 desktop GNOME Wayland đã xác minh build/package/setup/UI, Applications app-grid + Super search visibility, capture E2E qua AT-SPI, CLI history/search/prune qua daemon IPC, hotkey toàn cục `Ctrl+Shift+D`, và persistent SQLCipher vault qua Linux `vault.key` fallback. Key file mode `0600` trong data dir `0700`; draft đọc lại được sau restart daemon, không có Vault-unavailable warning. Secret Service/keyring thật chưa được xác minh (VM không có collection `default`); file fallback cùng-user đọc được nên không tương đương keyring. Còn mở: PasswordText/denylist, hotkey conflicts/compositor khác GNOME, xác nhận mật khẩu pkexec thật (VM dùng polkit rule tạm cho test), đo lại RAM sau đợt sửa mới và distro/architecture khác. Uninstall thật (cancel + success, không còn rỗng sót) đã được test trên VM. Số RAM cũ vượt mục tiêu. Xem [runbook](testing.md#linux-ubuntudebian-amd64--arm64) và [checklist](linux-checklist.md).

- [x] M0 — Nền và tách IPC
- [x] M1 — platform-linux capture
- [x] M2 — linux-daemon
- [x] M3 — CLI Linux và setup
- [x] M4 — tray và UI GTK4 (StatusNotifierItem + GTK4/libadwaita helper)
- [x] M5 — đóng gói `.deb` và CI
- [x] M6 — tài liệu và kiểm thử cơ bản trên Ubuntu arm64 desktop VM (một phần)
- [ ] M6 còn mở — privacy/password, Secret Service/keyring thật, hotkey conflicts/compositor khác GNOME, xác nhận pkexec thật, đo lại hiệu năng và các distro/architecture/session khác

Xem [kế hoạch triển khai Linux chi tiết](linux-plan.md) và [runbook kiểm thử](testing.md#linux-ubuntudebian-amd64--arm64). APT repository là milestone/phase 2 trong tương lai, sau khi bản `.deb` chạy ổn định; không thuộc phạm vi triển khai ban đầu.
