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

## Linux (Ubuntu/Debian, amd64 & arm64)

Linux desktop behavior must be verified on a real graphical session; successful cross-compilation and unit tests do not establish that capture, permissions, tray integration, or setup works end to end.

### Kết quả đã xác minh (VM Ubuntu 26.04 arm64, 2026-12-22)

Môi trường là desktop GNOME Wayland, Rust 1.100.1, release build local; **không** phải Ubuntu 22.04/Debian, amd64, hay baseline GTK/libadwaita tối thiểu.

- `scripts/build-linux-release.sh 0.1.0` pass (exit 0), tạo `draftback_0.1.0-1_arm64.deb` khoảng 13 MB và `SHA256SUMS`. SHA-256 `d4f99486c5f35eb481194e7f71009d5453236e07259ce62eb3cfb840a2aa9000` là của artifact ở checkpoint đóng gói trước follow-up vault; hash artifact local mới chưa được ghi ở đây. `dpkg-deb -I/-c` xác nhận bốn binary, service, udev `65-draftback-input.rules`, desktop entry, icon, docs và `Depends`/`Recommends`.
- `apt install` và `apt install --reinstall` pass; `dpkg -i` nâng/hạ cấp over release version cũng pass; `apt remove` xóa binary và udev rule. Thông báo `_apt Permission denied` khi cài là do home có mode `0700` khiến apt sandbox không đọc được đường dẫn; cài đặt vẫn thành công, không phải lỗi package. Udev trên `/dev/input/event1` xác minh có `ID_INPUT_KEYBOARD=1`, `TAGS=:seat:power-switch:uaccess:`, ACL `user:sonnh:rw-`, người dùng đọc được.
- `draftback setup --autostart-tray` báo pass các check evdev (đọc được 1 keyboard node), session D-Bus, runtime dir, GNOME accessibility, Secret Service presence, AT-SPI, systemd enable/start và tray autostart. Unit active/running, autostart desktop entry được tạo.
- Entry `/usr/share/applications/draftback.desktop` và icon đã được xác nhận trên package. Desktop entry dùng `Exec=/usr/bin/draftback-ui`, `TryExec=/usr/bin/draftback-ui`, `StartupWMClass=com.draftback.Draftback`, `Keywords=draftback;draft;recovery;recover;notes;clipboard;`; icon cài ở hicolor 64/128/256. `postinst` refresh desktop database và icon cache (có guard). Trên GNOME Ubuntu 26.04, Draftback hiện trong Applications (All apps) và tìm kiếm Super → “Draftback”. Folder Utilities của Ubuntu là danh sách app cố định từ gsettings `org.gnome.desktop.app-folders.folder:.../Utilities/apps`, nên app bên thứ ba nằm ở Applications root/search, không phải Utilities.
- Capture E2E qua AT-SPI pass trong GNOME Text Editor; lần xác minh vault mới nhất gõ ` tent vault test 98765`, CLI history/search và UI Drafts đều đọc được nội dung. Restart `draftback-daemon.service` không làm mất draft; `draftback prune` thành công.
- Hotkey toàn cục `Ctrl+Shift+D` đã xác minh trên GNOME Wayland: daemon chạy dưới systemd user environment chỉ có DBus/XDG runtime, không có `DISPLAY`/`WAYLAND_DISPLAY`, vẫn spawn `/usr/bin/draftback-ui --tab drafts`; UI mở đúng Drafts trên mặc định `wayland-0` (ba tab Drafts/Settings/About).
- Daemon khởi tạo store ngay khi start, không chờ onboarding. Linux ưu tiên `<data_dir>/vault.key` nếu đã có; nếu chưa có thì thử Secret Service/keyring, rồi khi keyring lỗi dùng file fallback `vault.key` (64 hex, atomic, mode `0600`) trong data dir mode `0700`. DB `drafts.db` vẫn là SQLCipher. VM không có collection Secret Service `default`, nên fallback file được dùng; status báo `store_ready: true` không có store warning và UI không hiện “Vault unavailable”. RAM-only fallback vẫn còn cho trường hợp xấu hơn khi không mở được key file/store.
- Vault E2E trên Ubuntu 26.04 arm64 GNOME: sau setup, `~/.local/share/draftback` mode `0700`, `vault.key` mode `0600`, `drafts.db` mode `0644` bên trong dir `0700`. Header DB `93 3e 5b 23 …`, khác `SQLite format 3`, xác nhận không phải SQLite plaintext. `draftback status` báo `connected (accessibility: true, input_monitoring: true, store_ready: true, ...)` không có store warning. Onboarding bước 2 hiển thị “Encrypted Local Vault — Encrypted local vault is ready.”
- Capture/persistence E2E: gõ ` tent vault test 98765` trong GNOME Text Editor; `draftback history` hiện `#1 ... text=" tent vault test 98765"`, `draftback search vault` tìm thấy draft, UI Drafts hiện `gnome-control-center · 22 B · tent vault…` cùng preview. Restart `draftback-daemon.service`, draft vẫn còn. `draftback prune`, `draftback setup --autostart-tray` và hotkey `Ctrl+Shift+D` cũng pass.
- Linux CLI `history`, `search` và `prune` dùng IPC (`ListDrafts`/`PruneNow`) khi daemon chạy; đã chạy được cả khi RAM-only store ở lần test trước, và hiện đọc persistent fallback vault. Khi daemon tắt, CLI fallback mở store trực tiếp. Hỗ trợ `history [N]`, `search <query> [--limit N]` và `--telex`/`--vni`/`--raw`.
- Sau onboarding, `draftback status` kết nối và báo `accessibility: true, input_monitoring: true, store_ready: true, paused: false, shortcut: Ctrl+Shift+D`, không có store warning khi key-file fallback thành công. `onboarding.json` có `completed:true, step:2`; data dir mode `0700`.
- UI: trước onboarding chỉ thấy màn Welcome, không có switcher/tab; Continue ×2 → Finish Setup vào main UI chỉ có Drafts/Settings/About. Với key-file fallback, onboarding báo vault ready và UI không hiện “Vault unavailable”. Banner lỗi/Retry, toast OSD và Danger Zone confirm đã kiểm tra; Cancel giữ nguyên app/data. Uninstall thật (với polkit rule tạm) pass: package, data dir, autostart, systemd wants symlink, runtime dir, process đều mất; chỉ còn thư mục `~/.config/systemd/user` rỗng. Khi daemon tắt UI hiện trang “Draftback daemon isn’t running” thân thiện + Retry. `settings.json`/`onboarding.json` mode `0664` trong data dir `0700` được chấp nhận.
- RAM PSS đo trên build trước đợt code/UI cập nhật gần nhất: daemon idle ~22.2 MiB (trước đó thấy ~31.9 MiB sau hoạt động), tray ~14.3 MiB, UI ~95.5 MiB; đều vượt mục tiêu `<15/<10/<80 MiB`. **Sau build mới chưa đo lại**; cần profile/đo lại, nhất là daemon.
- Khi daemon dừng, `draftback setup --check`/`draftback status` đưa ra chẩn đoán quyền evdev, DBus, AT-SPI và next steps. Sau khi listener đăng ký, AT-SPI truy vấn focus hiện tại; snapshot chờ tối đa khoảng 500 ms. Evdev vẫn không capture toàn cục nếu chưa xác định được context an toàn.

Các kết quả này chỉ xác nhận build/package và runtime cơ bản trong VM nói trên; không chạy GitHub Actions/release workflow trong đợt xác minh này. SQLCipher persistence qua file fallback đã xác minh, nhưng Secret Service/keyring thật với collection `default` đã unlock chưa test. Key-file fallback (mode `0600`) nằm cạnh DB trong data dir `0700`, do đó user hiện tại có thể đọc cả hai; không tương đương bảo vệ từ keyring. Hotkey đã mở UI trên GNOME Wayland nhưng chưa kiểm tra xung đột với IME/shortcut DE hoặc compositor Wayland khác. Còn chưa xác minh PasswordText/denylist, tray SNI trong phiên mới nhất, `watch`/evdev event→draft, xác nhận mật khẩu pkexec thật (VM dùng polkit rule tạm), RAM sau build mới, GTK baseline Ubuntu 22.04, Debian, amd64 và X11/KDE.

### 1. Prepare test environments

Use disposable VMs or machines for each supported combination where practical:

- Ubuntu 22.04 and 24.04; Debian 12 and 13 when available.
- amd64 and arm64.
- GNOME and KDE, with both X11 and Wayland sessions. Record any compositor/session-specific differences.
- For build tests, install the development dependencies:

  ```sh
  sudo apt update
  sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
    libssl-dev libudev-dev
  ```

Linux CI can also be started using `.github/workflows/linux-ci.yml`; it uses Ubuntu 22.04 userspace in a container on Ubuntu 24.04 runners. GitHub CI/release has not yet been run for this verification. Build the distributable release in the `ubuntu:22.04` container: a local package built on Ubuntu 26.04 requests `libc6 >= 2.38/2.39` and is only suitable for testing on that VM, not older supported distributions.

### 2. Build and automated checks

From the repository root, use Rust 1.92 or newer:

```sh
cargo test -p draftback-core -p draftback-desktop-ipc \
  -p draftback-platform-linux -p draftback-linux-daemon \
  -p draftback-cli -p draftback-linux-tray -p draftback-linux-ui

cargo check -p draftback-desktop-ipc -p draftback-platform-linux \
  -p draftback-linux-daemon -p draftback-cli \
  -p draftback-linux-tray -p draftback-linux-ui

./scripts/build-linux-release.sh 0.1.0
dpkg-deb -I dist/*.deb
dpkg-deb -c dist/*.deb
```

Confirm package metadata includes runtime dependencies (`libgtk-4-1`, `libadwaita-1-0`, `at-spi2-core`) and recommends Secret Service/keyring and the GNOME AppIndicator extension. The release script may build native or cross-architecture packages; record the actual host, target architecture, and command result.

### 3. Install, setup, upgrade, and remove `.deb`

Test a clean install and then a version upgrade on each available distro/architecture:

```sh
sudo apt install ./draftback_0.1.0-1_amd64.deb
draftback setup
draftback setup --check
systemctl --user status draftback-daemon
```

- Check installed files (`dpkg -L draftback`), package dependencies and recommends, and verify that package installation does **not** silently enable/start the capture service; `draftback setup` should guide the user through enabling it.
- Confirm setup checks/enables GNOME AT-SPI where available, checks Secret Service, enables the `draftback-daemon` systemd user service, and offers optional tray autostart.
- Inspect the installed udev rule and input-device ACLs:

  ```sh
  dpkg -L draftback | rg 'udev|systemd'
  getfacl /dev/input/event*
  ```

  The rule must be `65-draftback-input.rules`, after `60-input-id.rules`; a rule with the earlier `60-` prefix runs before `ID_INPUT_KEYBOARD` is set. After installing/reloading the rule, log out and back in or trigger udev as appropriate. Verify `udevadm info /dev/input/eventN` has `uaccess` in `TAGS`, then use `getfacl /dev/input/eventN` and confirm the logged-in user can read it. Do not add the user to the `input` group.
- If tray autostart is selected, verify `~/.config/autostart/draftback-tray.desktop`; otherwise ensure no opt-in autostart entry was created.
- Install a newer package over the old version and check the daemon, settings, and existing encrypted drafts remain usable. Before or after package removal, explicitly stop and disable the user service; removing package files does not terminate a daemon process that is already running:

  ```sh
  systemctl --user stop draftback-daemon.service
  systemctl --user disable draftback-daemon.service
  sudo apt remove draftback
  sudo apt purge draftback
  ```

  `apt remove` removes package binaries and the udev rule but leaves `~/.local/share/draftback` and `~/.config/autostart/draftback-tray.desktop`; `apt purge` does not delete these user-owned paths either. If complete cleanup is intended, first confirm the user wants to delete all saved drafts, then remove them manually:

  ```sh
  rm -f ~/.config/autostart/draftback-tray.desktop
  rm -rf ~/.local/share/draftback  # Permanently deletes saved drafts and settings
  ```

**Still to verify:** upgrade to a newer version and purge behavior on the supported distro/architecture matrix; record results in `docs/log.md`.

### 4. CLI, daemon, privacy, and GUI manual checklist

- [ ] Run all seven CLI commands (`status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`) and `setup`/`setup --check`; confirm diagnostics are useful when the daemon or a permission is missing.
- [ ] Start `draftback-daemon` from the graphical user session and verify `systemctl --user status draftback-daemon`; check IPC at `$XDG_RUNTIME_DIR/draftback/ipc.sock`.
- [x] Ubuntu 26.04 arm64 GNOME: AT-SPI capture and SQLCipher persistence using Linux `vault.key` fallback; `draftback history`/`search vault` and UI Drafts showed the draft before and after restarting `draftback-daemon.service`.
- [ ] Repeat capture in GNOME Text Editor and a terminal on supported X11/Wayland sessions. Confirm AT-SPI capture and fallback behavior; do not enable global evdev capture unless AT-SPI has identified a non-secure, non-denylisted focused context.
- [ ] Type into a password field and a denylisted password-manager application; confirm neither value is saved.
- [x] Ubuntu 26.04 arm64 GNOME: onboarding is a standalone screen with no tab switcher until completion; Continue ×2 → Finish Setup reveals Drafts/Settings/About. `--tab settings` opens Settings and `--tab onboarding` after completion returns to Drafts.
- [ ] Verify Settings/About/Drafts UI: toast OSD auto-hides after 3s without Retry; error banner wraps, owns the Retry button, and disappears when healthy; Drafts search/copy/delete and settings persistence work.
- [x] On GNOME Wayland, press global `Ctrl+Shift+D`; the systemd user daemon spawned `/usr/bin/draftback-ui --tab drafts` without `DISPLAY`/`WAYLAND_DISPLAY`, and the UI opened on `wayland-0`.
- [ ] Check the hotkey with the daemon paused/resumed, possible IME/desktop-environment shortcut conflicts, and a Wayland compositor other than GNOME.
- [ ] Test the tray StatusNotifierItem in this session. Ubuntu GNOME normally needs its AppIndicator extension enabled; on Debian GNOME install/enable `gnome-shell-extension-appindicator` if no SNI host is available.
- [x] Ubuntu 26.04 arm64 VM: with Secret Service API failing, Linux key-file fallback creates/reads `vault.key` (64 hex, mode `0600`) and encrypted `drafts.db`; status has no store warning, draft persists across daemon restart, and onboarding reports “Encrypted local vault is ready.” RAM-only fallback remains available only if this store path also fails.
- [x] Ubuntu 26.04 arm64 VM: daemon IPC history/search/prune reads the persistent fallback vault; previous RAM-only IPC behavior also passed. With daemon stopped, CLI falls back to opening the store directly. `history [N]`, `search <query> [--limit N]`, and `--telex`/`--vni`/`--raw` are supported.
- [ ] With a pre-existing DB but missing `vault.key`/keychain key, verify startup errors instead of replacing the key or deleting the DB.
- [x] Ubuntu 26.04 arm64 GNOME: installed `draftback.desktop` appears in Applications (All apps) and Super search. It is expected not to appear in the fixed Utilities app folder; verify this behavior on other GNOME setups if needed.
- [ ] Test Danger Zone **Uninstall Draftback** on a machine without a test polkit rule: Cancel pkexec phải giữ mọi thứ; nhập mật khẩu đúng phải purge package, dọn data/autostart/systemd symlink/runtime dir/process. (VM test đã pass cả cancel + success bằng polkit rule tạm; xoá rule sau test.)
- [x] Ubuntu 26.04 arm64: confirm DB header is not plaintext SQLite (`93 3e 5b 23 …`) and key-file/data-dir permissions are `0600`/`0700`.
- [ ] Inspect available logs/diagnostics and confirm typed draft contents or vault key are not logged. Confirm Secret Service/keyring-backed storage separately; the VM used the local key-file fallback.

### 5. Idle resources

After launch and 30 seconds idle, record both `VmRSS` from `/proc/<pid>/status` and PSS from `/proc/<pid>/smaps_rollup` for each process where possible; also inspect idle CPU:

```sh
for name in draftback-daemon draftback-tray draftback-ui; do
  pid=$(pgrep -n -x "$name") || continue
  printf '%s pid=%s ' "$name" "$pid"
  awk '/VmRSS:/ { print $0 }' "/proc/$pid/status"
  awk '/Pss:/ { print $0 }' "/proc/$pid/smaps_rollup"
  ps -p "$pid" -o %cpu=
done
```

Initial targets: daemon `<15 MiB`, tray `<10 MiB`, UI `<80 MiB` while open; idle CPU should be approximately `0%`. The current Ubuntu 26.04 software-rendered VM exceeded all three PSS targets: daemon ~22.2 MiB after ~2 seconds idle and ~31.9 MiB after longer activity, tray ~14.3 MiB, UI ~95.5 MiB. Put optimization in the backlog, then profile the daemon and repeat measurements on real hardware/without software rendering before drawing conclusions. Record distro, architecture, renderer, build type, UI state, and whether each value is RSS or PSS.

### 6. Troubleshooting

- **AT-SPI disabled on GNOME:** inspect `gsettings get org.gnome.desktop.interface toolkit-accessibility`; enable with `gsettings set org.gnome.desktop.interface toolkit-accessibility true`, then retry the session/test.
- **Secret Service unavailable or no session D-Bus:** run from a logged-in graphical user session. SSH/headless sessions may lack DBus, a keyring prompt, or an unlocked Secret Service; verify the service/session before diagnosing capture.
- **No tray icon:** verify that the desktop has an SNI/AppIndicator host. On Debian GNOME, install/enable `gnome-shell-extension-appindicator`; on Ubuntu GNOME ensure the AppIndicator extension is enabled.
- **No evdev access:** inspect `ID_INPUT_KEYBOARD`, `udevadm info /dev/input/eventN`, and `getfacl /dev/input/eventN`; make sure `65-draftback-input.rules` runs after `60-input-id.rules`, has been reloaded, and the user logged in again. Some virtual-machine keyboards do not expose `ID_INPUT_KEYBOARD`, so record device details and do not work around this by adding the user to `input`.
- **`watch` or daemon fails headlessly:** run it within the graphical user session so `XDG_RUNTIME_DIR`, session DBus, and AT-SPI are available.
- **Build fails in legacy `crates/app` with `gdk-3`/WebKit dependencies:** this is the legacy Tauri prototype, not the Linux GTK4 UI. Build the Linux package set above instead.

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

### 4. Linux clean-install checklist (Ubuntu/Debian)

Xem checklist đầy đủ có trạng thái tại [linux-checklist.md](linux-checklist.md). Tóm tắt các mục đã pass trên VM Ubuntu 26.04 arm64 GNOME Wayland (bản `0.1.0-1` từ CI):
- Cài sạch `apt-get install ./draftback_0.1.0-1_arm64.deb`; mở từ **Applications** không cần CLI: UI tự `systemctl --user enable --now draftback-daemon`, đặt GNOME accessibility, hiện onboarding đúng (bước 1 không có tray row, bước 2 vault ready, bước 3 mới có Start tray at login), xong vào 3 tab Drafts/Settings/About.
- Live Drafts: gõ trong Text Editor → draft hiện trong ~1s không bấm Refresh; preview đúng; `draftback history/search/prune` qua IPC; restart daemon giữ draft; daemon tắt fallback DB bằng `vault.key`.
- Hotkey Ctrl+Shift+D mở UI khi UI đóng; không còn mở GTK Inspector; Pause/Resume đổi status.
- Password dialog (`zenity --password`) không bị capture/lưu/search; tray `connected to StatusNotifierWatcher`; Settings toast OSD + autostart file; error page “Draftback couldn’t start” + Retry tự bật daemon; uninstall cancel giữ nguyên, success purge sạch package/data/autostart/systemd/runtime/process, cài lại chạy ngay.
- Còn mở: xem mục H trong [linux-checklist.md](linux-checklist.md) (ma trận distro/arch, reboot/relogin, RAM cuối, Secret Service default thật, denylist E2E, hotkey conflict với app đích, Copy/Clear-all UI).
