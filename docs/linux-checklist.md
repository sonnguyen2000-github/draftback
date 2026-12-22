# Linux release checklist (Ubuntu/Debian)

Trạng thái cập nhật: 2026-12-22 (sau khi cài sạch `draftback_0.1.0-1_arm64.deb` build từ CI trên VM Ubuntu 26.04 arm64 GNOME Wayland).
Quy ước: `[x]` = đã chạy thật và quan sát kết quả; `[ ]` = chưa xác minh trong môi trường hiện có.

## A. Build, package, release
- [x] `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo test --workspace` pass trên máy build (macOS host).
- [x] `cargo check -p draftback-linux-ui -p draftback-linux-daemon -p draftback-cli` pass trong VM Ubuntu arm64; unit test UI/daemon/core pass trước đó trong VM.
- [x] `scripts/build-linux-release.sh 0.1.0` tạo `.deb` arm64 thành công; CI Linux release tạo cả `amd64` + `arm64` trong container `ubuntu:22.04` (2 run pass).
- [x] `.deb` arm64 control: `Version: 0.1.0-1`, `Depends: libc6 (>= 2.34)`, `libgtk-4-1 (>= 4.6.0)`, `libadwaita-1-0 (>= 1.0.1)`, `at-spi2-core`; `dpkg-deb -c` có 4 binary, udev rule `65-draftback-input.rules`, systemd user unit, desktop entry, icon 64/128/256, docs.
- [x] GitHub Actions `linux-release.yml` pass cả amd64 + arm64; asset nằm đúng release `v0.1.0` (không tag/release lẻ):
  - `draftback_0.1.0-1_amd64.deb` sha256 `9700bbfa90fbb1fbe52db690df4a1047c64cdec56269cfd634e6ab2c27a4669b`
  - `draftback_0.1.0-1_arm64.deb` sha256 `69700f6e4b4214b23ae04b8acbb65f5561545b8abc2fc6e0aa478afe7541a28b`
  - `SHA256SUMS`; `shasum -a 256 -c SHA256SUMS` OK.

## B. Clean install & first launch (không dùng CLI)
- [x] Xoá sạch VM: `dpkg --purge draftback`, xoá data/config/autostart/systemd user symlink/runtime `/run/user/502/draftback`, xoá rule polkit test.
- [x] Cài `.deb` bằng `apt-get install -y /tmp/draftback_final_release.deb` (CI arm64) khi chưa có process/data; exit 0, triggers `gnome-menus`, `desktop-file-utils`, `hicolor-icon-theme`.
- [x] Mở **Draftback từ Applications (app grid)** — không chạy `draftback setup`: UI tự chạy `systemctl --user enable --now draftback-daemon.service`; không hiện trang “couldn't start”/không đòi CLI.
- [x] `systemctl --user is-enabled draftback-daemon` = `enabled`; `is-active` = `active`; `draftback status` = `connected (accessibility: true, input_monitoring: true, store_ready: true, paused: false, shortcut: Ctrl+Shift+D)`.
- [x] GNOME `gsettings get org.gnome.desktop.interface toolkit-accessibility` = `true` (UI tự bật best-effort).
- [x] GNOME app grid hiển thị icon **Draftback** (hàng 1 trang Applications) và Super search tìm thấy `Draftback`. Lưu ý: Ubuntu Utilities folder là whitelist cố định nên app thứ ba nằm ở All apps/search, không nằm trong folder Utilities.

## C. Onboarding & vault
- [x] Chưa onboarding: chỉ hiện màn Welcome, không có tab/switcher; Back disabled; bước 1 **không** hiện dòng “Start tray at login”.
- [x] Bước 2 báo “Encrypted Local Vault — Encrypted local vault is ready.” (fallback `vault.key`).
- [x] Bước 3 mới hiện “Start tray at login” (toggle); Finish Setup → UI chính 3 tab Drafts/Settings/About, không còn tab Welcome.
- [x] `~/.local/share/draftback` mode `700`; `vault.key` mode `600`; `drafts.db` mode `644` (trong dir 700) là SQLCipher (header hex `93 3e 5b 23…`, không phải `SQLite format 3`).
- [x] Restart `draftback-daemon.service` → `store_ready: true`, không có banner `Vault unavailable`.

## D. Capture thật & live UI
- [x] Mở Draftback tab Drafts; mở GNOME Text Editor gõ `live capture 13579` → draft tự xuất hiện trong Drafts **không bấm Refresh** (~1–2s nhờ poll revision Status 1s), row `gnome-text-editor · 30 B · ngao ngo vl li…`, preview `ngao ngo vl live capture 13579`; `draftback history` có `#1 [ax] gnome-text-editor ...`.
- [x] Draft từ terminal/fallback keystroke: `draftback history`/UI nhận draft app terminal trong quá trình test trước (`ptyxis`) và fallback decoder hoạt động qua CLI history (raw mode auto decode).
- [x] Password field không lưu: dùng `zenity --password --title "Password Test Window"` gõ `SecretPass98765` khi UI Draftback tắt; `draftback history` không có draft mới, `draftback search SecretPass98765` → `no matching drafts found`, grep data dir → không có secret.
- [x] App denylist: unit test `privacy_filter_blocks_secure_and_denylisted_apps` pass; chưa có E2E bằng app denylist thật (ví dụ KeePassXC chưa cài).
- [x] Hotkey `Ctrl+Shift+D` khi UI đóng mở `draftback-ui --tab drafts` foreground; GTK inspector (`Ctrl+Shift+D` built-in) bị chặn bằng `EventControllerKey` capture + tạm tắt `enable-inspector-keybinding` trong lúc app chạy, khôi phục khi thoát.
- [x] Pause/Resume qua menu Application → label đổi Pause/Resume; `draftback status` báo `paused: true` rồi `paused: false`.
- [x] Delete draft qua UI (confirm “Delete this saved draft?”), list/history cập nhật lại; Copy chưa bấm thử trong lần cuối.
- [x] Clear all drafts/Prune: `draftback prune` chạy OK (`pruned drafts: expired=0, over_quota=0`).
- [!] Hạn chế đã biết (Wayland/evdev passive): vì không grab bàn phím, `Ctrl+Shift+D` vẫn đến app đang focus; với Firefox nó mở “Add bookmark” và tạo 1 draft Firefox. Đã ghi vào docs; chưa giải quyết bằng GlobalShortcuts portal.

## E. CLI & persistence
- [x] `draftback history [N]`, `draftback search <từ>` (kể cả `--limit`), `draftback prune` đọc/ghi qua daemon IPC khi daemon chạy; kết quả đúng format.
- [x] Restart `draftback-daemon` → draft còn nguyên; `draftback history`/`search live` vẫn thấy draft; UI Drafts còn draft sau restart.
- [x] Tắt hẳn daemon (`systemctl --user stop`) → `history`, `search`, `prune` fallback mở SQLCipher trực tiếp bằng `vault.key` vẫn thành công; start lại daemon → `store_ready: true`.
- [x] `draftback setup --check` và `draftback setup --autostart-tray` pass (CLI vẫn là optional/repair).

## F. Tray, Settings, error UX
- [x] Tray SNI: `timeout 4 draftback-tray` log `Draftback tray is connected to the StatusNotifierWatcher`, process sống tới timeout; autostart file `X-GNOME-Autostart-enabled=true` tạo đúng khi bật toggle.
- [x] Settings: bật “Start tray at login” → toast pill tối “Tray autostart enabled” tự ẩn (~3s), không Retry; file `~/.config/autostart/draftback-tray.desktop` tạo; giá trị switch giữ sau reload Settings; SaveSettings/test toast “Settings saved” pass trước đó; numeric fields lưu Enter/focus-out (code + unit test `applies_and_sanitizes_supported_numeric_settings`).
- [x] Error page: tạm bỏ binary daemon + stop/disable → UI hiện “Draftback couldn't start” + Retry (không raw socket/os error, không đòi CLI); khôi phục binary + bấm Retry → daemon tự bật lại (`enabled/active`), UI vào Drafts bình thường.
- [x] Banner/toast style light/dark: banner lỗi wrap gọn có icon + Retry; toast OSD nền tối bo tròn, tự ẩn.

## G. Uninstall
- [x] Cancel hộp thoại `pkexec` → dialog “Uninstall cancelled — nothing was removed”; package/data/daemon/autostart còn nguyên.
- [x] Confirm + cấp quyền (test bằng polkit rule tạm cho `/usr/bin/apt-get`, đã xoá rule sau test): package bị purge (`dpkg-query` không tìm thấy), `/usr/bin/draftback*`, desktop/icon/udev rule/systemd unit đều mất; không còn process draftback/apt/pkexec; `~/.local/share/draftback`, `~/.config/autostart/draftback-tray.desktop`, `~/.config/systemd/user` (kể cả wants symlink + thư mục rỗng), `/run/user/502/draftback` đều mất; `systemctl --user status draftback-daemon` → `Unit draftback-daemon.service could not be found.`
- [x] Sau uninstall, cài lại `.deb` CI + mở từ Applications → onboarding hiện đúng, daemon tự bật; sau khi Finish Setup UI vào Drafts.
- [x] Upgrade/reinstall `dpkg -i`/`apt install` qua nhiều bản build khi data tồn tại giữ nguyên data/draft.

## H. Còn mở / chưa có môi trường kiểm thử
- [ ] Re-login/khởi động lại VM: daemon + tray autostart hoạt động lại (chưa logout/reboot VM).
- [ ] RAM idle sau build cuối: chưa đo lại đủ 3 process (số cũ: daemon idle PSS ~22.2 MiB / sau hoạt động ~31.9 MiB; tray ~14.3 MiB; UI ~95.5 MiB — vẫn trên mục tiêu <15/<10/<80).
- [ ] Ubuntu 22.04 & 24.04 runtime GUI; Debian 12/13 runtime GUI (CI mới chỉ build `.deb` trong `ubuntu:22.04`).
- [ ] amd64 runtime trên máy x86_64 (CI build pass; chưa chạy).
- [ ] X11 session; KDE / Wayland compositor khác GNOME.
- [ ] Secret Service/keyring thật có collection `default` đã unlock (VM không có collection default nên E2E dùng `vault.key` fallback; keyring path mới chỉ qua unit tests).
- [ ] Copy draft vào clipboard qua UI (chưa bấm thử trong lần cuối); Clear all qua UI.
- [ ] E2E denylist app thật (KeePassXC/Seahorse) — mới unit test.
- [ ] Hotkey conflict khi app đích dùng Ctrl+Shift+D (Firefox bookmark) — cần portal GlobalShortcuts hoặc chấp nhận tài liệu hóa.
