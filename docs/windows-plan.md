# `draftback` — Kế hoạch triển khai cho Windows (Feature Parity với macOS)

Tài liệu này mô tả kiến trúc, ánh xạ tính năng và lộ trình triển khai phiên bản Windows của `draftback` nhằm đạt **100% parity** với bản macOS ([apps/macos-swift](../apps/macos-swift/Package.swift) + [crates/platform-macos](../crates/platform-macos/src/lib.rs)).

---

## 1. Kiến trúc tổng quan

Tái sử dụng hoàn toàn [crates/core](../crates/core/src/lib.rs) (SQLite + FTS5 + SQLCipher + `keyring`, `DraftDebouncer`, `PrivacyConfig`, multi-language offline decoder) và áp dụng **kiến trúc 2-process Pure Rust** song song với bản macOS:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Process 1: draftback-daemon.exe (Chạy ngầm 24/7, ~5–10 MB RAM, 0% CPU) │
│  • Win32 System Tray (Shell_NotifyIconW) + Global Hotkey (Ctrl+Shift+D) │
│  • Hybrid Capture (crates/platform-windows):                            │
│      1. Primary: UI Automation (IUIAutomation, 150ms poll, 600ms deb.)  │
│      2. Fallback: WH_KEYBOARD_LL (lọc LLKHF_INJECTED + detect HKL/IME)  │
│  • Encrypted Store: SQLite + FTS5 + SQLCipher + Windows Cred Manager    │
│  • Named Pipe IPC Server (\\.\pipe\draftback-<user-sid>, DACL user-only)│
│  • Background UpdateChecker (GitHub Releases 6h + winget / NSIS /S)     │
│  • Auto-start: HKCU Run key (user) hoặc Task Scheduler (elevated)       │
└───────────────────────────────▲─────────────────────────────────────────┘
                                │ NDJSON over Named Pipe (1 req = 1 line)
┌───────────────────────────────▼─────────────────────────────────────────┐
│ Process 2: draftback-ui.exe (On-demand, ~15–30 MB RAM, thoát hẳn khi    │
│ đóng để trả 100% RAM)                                                   │
│  • Pure Rust GUI dùng `iced` (MIT, cosmic-text hỗ trợ sẵn font hệ thống │
│    Tiếng Việt / Hàn / Nhật / Emoji) + Win32 DWM Windows 11 styling      │
│  • Parity 100% UI macOS: Onboarding 3 bước, Drafts (Auto/Raw, FTS5,     │
│    group theo ngày, keyboard nav, copy toast), Settings, About, Support │
└─────────────────────────────────────────────────────────────────────────┘
```

### Bảng ánh xạ tính năng macOS → Windows

| Tính năng macOS (`apps/macos-swift` + `platform-macos`) | Tương đương Windows |
| --- | --- |
| `AXUIElement` + `AXValue` + `AXManualAccessibility` | `IUIAutomation` (`ValuePattern` / `TextPattern`) + Chromium/Electron UIA trigger (`WM_GETOBJECT` / `UIA_ControlTypePropertyId`) |
| `CGWindowListCopyWindowInfo` + `NSRunningApplication` | `GetForegroundWindow` + `GetWindowThreadProcessId` + `QueryFullProcessImageNameW` + `GetWindowTextW` |
| `AXSecureTextField` + Bundle ID denylist | `UIA_IsPasswordPropertyId` + `ES_PASSWORD` + Process/AppUserModelID denylist (`1Password.exe`, `Bitwarden.exe`, `KeePass.exe`, `KeePassXC.exe`, `CredentialUIBroker.exe`, `LockApp.exe`) |
| `CGEventTap` (`kCGHIDEventTap`, lọc `source_pid != 0`) | `SetWindowsHookExW(WH_KEYBOARD_LL)` trên thread có message pump (lọc cờ `LLKHF_INJECTED` & `Ctrl`/`Win`/`Alt` shortcuts) |
| `TISCopyCurrentKeyboardInputSource` | `GetKeyboardLayout(foregroundThread)` (HKL: `0x042A` VI, `0x0412` KO, `0x0411` JA, `0x0409` EN) + detect process `UniKeyNT.exe`/`EVKey*.exe`/`GoTiengViet*.exe` |
| Keychain (`com.draftback.daemon`) | Windows Credential Manager (`wincred` qua crate `keyring` trong [crates/core/Cargo.toml](../crates/core/Cargo.toml)) |
| Unix socket `ipc.sock` (`0600`) | Named Pipe `\\.\pipe\draftback-<user-sid>` với `SECURITY_DESCRIPTOR` chỉ cấp quyền cho SID của user hiện tại (cho phép UI kết nối kể cả khi daemon chạy Elevated) |
| `NSStatusItem` + `Cmd+Shift+D` | `Shell_NotifyIconW` (icon active/paused hỗ trợ Light/Dark taskbar) + `RegisterHotKey(MOD_CONTROL \| MOD_SHIFT, 'D')` |
| `SMAppService.mainApp` / LaunchAgent | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (mặc định) hoặc **Windows Task Scheduler** `RL HIGHEST` khi bật tuỳ chọn **Capture Administrator windows** |
| `Show Dock Icon` | Không cần Dock; thay bằng tuỳ chọn hành vi Taskbar khi mở cửa sổ (`Alt+Tab` / tự ẩn khi mất focus) |
| `UpdateChecker.swift` (Brew / DMG + SHA-256) | `updater.rs` (check `releases/latest` mỗi 6h, ưu tiên `winget upgrade`, fallback tải NSIS `.exe` + verify SHA-256 → chạy `/S` → relaunch) |
| `scripts/build-macos-release.sh` (`.dmg`) | `scripts/build-windows-release.ps1` (NSIS `.exe` + Portable `.zip` + `.sha256` + WinGet YAML + hook `DRAFTBACK_WIN_SIGN_CMD` cho `signtool.exe`) |

---

## 2. Cấu trúc workspace đề xuất

Mở rộng [Cargo.toml](../Cargo.toml) giữ nguyên toàn bộ build macOS:

```text
crates/
├── core/                  # Giữ nguyên; bổ sung denylist mặc định cho Windows + helper cross-platform
├── platform-macos/        # Giữ nguyên (macOS only)
├── platform-windows/      # [MỚI] UIAutomation + WH_KEYBOARD_LL + Foreground/IME + Self-app exclusion
├── cli/                   # Cập nhật cfg(target_os = "windows") để `draftback.exe` chạy đủ 7 subcommands
├── win-ipc/               # [MỚI] Giao thức NDJSON + Named Pipe client/server (dùng chung cho daemon & UI)
├── win-daemon/            # [MỚI] `draftback-daemon.exe` (Win32 tray, hotkey, capture loop, auto-start, updater)
└── win-ui/                # [MỚI] `draftback-ui.exe` (`iced` GUI helper: Onboarding, Drafts, Settings, About, Support)
scripts/
├── build-windows-release.ps1   # [MỚI] Build x64 + ARM64, NSIS installer, Portable ZIP, SHA-256, optional signtool
└── installer/draftback.nsi     # [MỚI] NSIS script (cài vào %LOCALAPPDATA%\Programs\Draftback hoặc Program Files)
.github/workflows/
└── windows-ci.yml              # [MỚI] Build + test tự động trên `windows-latest` (x64 + ARM64)
```

---

## 3. Lộ trình triển khai

### Phase 0 — Chuẩn bị Core & CI Windows (`crates/core` + `.github/workflows/windows-ci.yml`)
- [x] Kiểm tra `rusqlite` (`bundled-sqlcipher-vendored-openssl`) biên dịch sạch trên `aarch64-pc-windows-msvc` (đã build & pass trên VM `Windows 11` ARM64 với VS 2022 Build Tools + Strawberry Perl `5.42.3`; `x86_64-pc-windows-msvc` cấu hình trên GitHub Actions).
- [x] Mở rộng `PrivacyConfig::default()` trong [crates/core/src/lib.rs](../crates/core/src/lib.rs) với denylist Windows (`1password.exe`, `bitwarden.exe`, `keepass.exe`, `keepassxc.exe`, `credentialuibroker.exe`, `lockapp.exe`) và so sánh `eq_ignore_ascii_case`.
- [x] Xác nhận `keyring` v4 hoạt động với Windows Credential Manager (`wincred`) và `directories::ProjectDirs` dùng `%LOCALAPPDATA%` (đã smoke-test `draftback-cli history 5` trên desktop session `sonnh`, exit `0`).
- [x] Thêm `run_elevated: bool` (mặc định `false`) và `auto_update: bool` vào `StorageSettings` ([crates/core/src/storage.rs](../crates/core/src/storage.rs)) với `#[serde(default)]` để tương thích ngược macOS.
- [x] Thiết lập [.github/workflows/windows-ci.yml](../.github/workflows/windows-ci.yml) chạy `cargo test -p draftback-core` (`x64`) và `cargo check -p draftback-core` (`ARM64`) trên `windows-latest`.

**Tiêu chí xong Phase 0:** `cargo test -p draftback-core` pass 100% (đã pass **32/32** trên cả macOS và Windows 11 ARM64).

---

### Phase 1 — Capture Engine Windows (`crates/platform-windows` + `crates/cli`)
Dùng crate `windows` chính chủ Microsoft:

- [x] **Foreground & Process Metadata (`window.rs`)**: `GetForegroundWindow()` → `GetWindowThreadProcessId()` → `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `QueryFullProcessImageNameW` + `GetWindowTextW`. Phát hiện cửa sổ Elevated (UIPI) khi gặp `ERROR_ACCESS_DENIED` / `E_ACCESSDENIED` để báo `elevated_window_blocked` trong diagnostics.
- [x] **Primary Capture — UI Automation (`uia.rs`)**: COM MTA + `IUIAutomation::GetFocusedElement()`. Kiểm tra `PrivacyConfig::is_allowed()` + `CurrentIsPassword()` trước khi đọc text qua `ValuePattern::CurrentValue()` hoặc `TextPattern::DocumentRange()->GetText(DEFAULT_MAX_SNAPSHOT_BYTES)`. Implement trait `PlatformCapture`.
- [x] **Fallback Capture — Low-Level Keyboard Hook (`keyboard_hook.rs`)**: `SetWindowsHookExW(WH_KEYBOARD_LL, ...)` trên dedicated thread có message pump (`GetMessageW`). Callback chỉ đẩy struct vào `mpsc::Sender` (không làm I/O hay UIA trong hook). Lọc `LLKHF_INJECTED` / `LLKHF_LOWER_IL_INJECTED` và phím tắt `Ctrl`/`Win`/`Alt`; dịch phím bằng `ToUnicodeEx` (kèm flag `0x04` không làm hỏng dead-key state).
- [x] **Live Input Source / IME Detection (`ime.rs`)**: đọc `GetKeyboardLayout(thread_id)` + phát hiện process `UniKeyNT.exe`/`EVKey*.exe`/`GoTiengViet*.exe` (cache 2s) để map sang chuỗi `input_source_id` tương thích [resolve_decode_mode_for_input_source](../crates/core/src/vietnamese.rs).
- [x] **CLI Parity (`crates/cli`)**: hỗ trợ đủ 7 subcommands (`status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`) trên Windows.

**Tiêu chí xong Phase 1:** `draftback-windows` unit tests (4/4) + `draftback.exe watch --debug` trên Windows 11 ARM64 đã pass live E2E (bắt chuẩn `[ax]` UIA trên Notepad + `[fallback/telex]` `WH_KEYBOARD_LL`, lưu SQLCipher và search FTS5 thành công).

---

### Phase 2 — Named Pipe IPC & Win32 Daemon (`crates/win-ipc` + `crates/win-daemon`)
- [x] **Giao thức IPC (`crates/win-ipc`)**: NDJSON 1 dòng/request (giới hạn 1 MiB, tương đương [IPCServer.swift](../apps/macos-swift/Sources/DraftbackDaemon/IPCServer.swift)) qua Named Pipe `\\.\pipe\draftback-<user-sid>` với DACL `D:(A;;GA;;;<USER_SID>)`.
- [x] **Win32 Daemon (`crates/win-daemon`, subsystem `windows`)**:
  - Single-instance lock qua Named Mutex `Local\DraftbackDaemonMutex`.
  - System Tray (`Shell_NotifyIconW`) với context menu (`Open Draftback`, `Pause / Resume`, `Settings...`, `About`, `Install Update`, `Quit`) và xử lý `WM_SETTINGCHANGE`.
  - Global Hotkey `Ctrl+Shift+D` (`RegisterHotKey`) mở `draftback-ui.exe`.
  - Capture worker hybrid (adaptive 50/200/500ms poll, 600ms debounce, flush-on-focus-change, fallback keystroke buffer, `rescue_fast_submit_keys`, self-app exclusion, defer `DraftStore` tới khi xong Onboarding).
  - Open at Login (`HKCU\...\Run`) + tuỳ chọn **Capture Administrator windows** tạo Scheduled Task `RL HIGHEST` (chỉ hỏi UAC 1 lần khi bật).
  - **Background Update Checker (`updater.rs`)**: check GitHub `releases/latest` mỗi 6h, ưu tiên `winget upgrade`, fallback tải NSIS `.exe` + verify SHA-256 → chạy `/S` → relaunch.

**Tiêu chí xong Phase 2:** Đã verify release build trên Windows 11 ARM64: `draftback-daemon.exe` chạy ngầm tiêu thụ **3.87 MB Private RAM** (**23.73 MB** Working Set, `0.125s` CPU), Named Pipe IPC phản hồi **0.61 ms**, `--ipc-quit` thoát sạch `0`.

---

### Phase 3 — Pure Rust UI Helper (`crates/win-ui` dùng `iced`)
- [x] **Windows 11 Styling**: `iced 0.13` (`tiny-skia`), custom A3 Keycap icon, hỗ trợ `System` (đọc `AppsUseLightTheme` Registry) / `Light` / `Dark`, thoát process hoàn toàn khi đóng (`Esc` / `Ctrl+W` / `Enter`-copy).
- [x] **Onboarding 3 bước**: *Welcome* → *Encrypted Vault (Windows Credential Manager)* → *Startup & Updates* (`Open at login`, `Capture Administrator windows`, `Auto-update`).
- [x] **Tab Drafts**: FTS5 search auto-focus, toggle `[Auto | Raw]` (và `Telex | VNI | Korean | Japanese` khi bật Advanced), group theo ngày, keyboard navigation (`↑`/`↓`, `Enter`, `Ctrl+C`, `Delete`, `Esc`), copy toast (`arboard`).
- [x] **Tab Settings**: Retention TTL, Max Disk, Max RAM Cache, `Prune Now`, `Clear All` (2-step confirm), `Open at login`, `Capture Administrator windows`, `Auto-update`, `Ignore Alt shortcuts`, `Show Advanced`, `Theme (System/Light/Dark)`, `Default Fallback Decoder`.
- [x] **Tab About & Support**: Version, Update status + `Check/Install Update`, GitHub Repo, `Report a Bug`, `Copy Diagnostics`, Support QR ([vietqr.png](assets/vietqr.png), [paypal-qr.png](assets/paypal-qr.png)).
- [x] **Header Controls**: `[Drafts | Settings | About]` + `Pause / Resume` + `Quit`.

**Tiêu chí xong Phase 3:** Đã verify release build trên Windows 11 ARM64: `draftback-ui.exe` render sắc nét (`780×580`), **14.57 MB Private RAM** (**37.91 MB** Working Set, `0.125s` CPU) khi mở; đóng UI trả về `ui_count=0`, `draftback-daemon.exe` giữ nguyên **3.82 MB Private RAM**.

---

### Phase 4 — Đóng gói, Release Pipeline & Kiểm thử thực tế
- [x] [scripts/installer/draftback.nsi](../scripts/installer/draftback.nsi) + [scripts/build-windows-release.ps1](../scripts/build-windows-release.ps1): build `x64` & `ARM64`, đóng gói `Draftback-v<ver>-windows-<arch>-setup.exe` (hỗ trợ silent `/S` và clean uninstall), `Draftback-v<ver>-windows-<arch>-portable.zip`, `.sha256`, WinGet manifests ([scripts/winget/](../scripts/winget/Draftback.Draftback.yaml)), và hook `DRAFTBACK_WIN_SIGN_CMD` cho `signtool.exe` (sẵn sàng cắm SignPath / Azure Trusted Signing).
- [x] Cập nhật [plan.md](plan.md), [testing.md](testing.md) (thêm Windows Testing Runbook), và [log.md](log.md).

**Tiêu chí xong Phase 4:** Đã chạy `scripts\build-windows-release.ps1` trên Windows 11 ARM64 VM (tạo `Draftback-v0.1.0-windows-arm64-setup.exe` ~9.5 MB + `portable.zip` ~9.4 MB + `.sha256` khớp), test silent install `/S` (cài đủ binaries + `Uninstall.exe` + chạy `draftback-daemon.exe`) và silent uninstall `/S` (xoá sạch `%LOCALAPPDATA%\Programs\Draftback`).

---

## 4. Rủi ro & lưu ý kỹ thuật trên Windows

1. **Hook timeout (`WH_KEYBOARD_LL`)**: Callback chậm (> ~200–300ms) khiến Windows âm thầm gỡ hook → callback chỉ đẩy event vào channel không blocking, xử lý ở worker thread riêng.
2. **Dead keys & `ToUnicodeEx`**: Truyền flag `0x04` (Windows 10 1607+) để không làm hỏng trạng thái dead-key của ứng dụng đang gõ.
3. **UIA / COM treo**: Luôn chạy UIA trên thread riêng với timeout ngắn; không gọi UIA từ thread UI/Tray hoặc thread Keyboard Hook.
4. **SQLCipher + Vendored OpenSSL trên Windows ARM64**: Xác minh sớm ở Phase 0 trên `windows-latest`.
5. **Windows SmartScreen / Defender**: Bản beta unsigned có thể bị cảnh báo; cần ghi rõ hướng dẫn trong Release notes và đăng ký **SignPath Foundation** (miễn phí cho dự án MIT) trước khi phát hành rộng rãi.
