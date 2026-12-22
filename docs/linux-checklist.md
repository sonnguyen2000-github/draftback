# Linux release checklist (Ubuntu/Debian)

Trạng thái cập nhật: 2026-12-22. Đánh dấu `[x]` chỉ khi đã chạy thật và quan sát kết quả; `[ ]` là chưa xác minh hoặc fail.

## A. Build, package, release
- [ ] `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo test --workspace` pass trên máy build.
- [ ] `cargo check` + unit tests cho các crate Linux pass trong VM Ubuntu arm64.
- [ ] `scripts/build-linux-release.sh` tạo `.deb` thành công; `dpkg-deb -I` có `Version 0.1.0-1`, arch đúng, `Depends` không vượt quá Ubuntu 22.04 (`libc6 >= 2.34`, `libgtk-4-1 >= 4.6.0`, `libadwaita-1-0 >= 1.0.1`).
- [ ] `.deb` chứa đủ 4 binary, udev rule `65-draftback-input.rules`, systemd user unit, desktop entry, icon 64/128/256, docs.
- [ ] GitHub Actions `linux-release.yml` build amd64 + arm64 pass; asset nằm đúng release `v0.1.0`, checksum khớp, không tag/release lẻ.

## B. Clean install & first launch (không dùng CLI)
- [ ] Xoá sạch VM: purge draftback, xoá data/config/autostart/systemd user symlink/runtime `/run/user/$UID/draftback`, xoá rule polkit test.
- [ ] Cài `.deb` mới bằng `sudo apt install ./draftback_0.1.0-1_<arch>.deb` sạch, không lỗi; package triggers chạy.
- [ ] Mở **Draftback từ Applications/icon** (không chạy CLI trước): UI tự khởi động + enable `draftback-daemon.service`; không hiện trang đòi `draftback setup`; không lỗi socket/os error.
- [ ] `systemctl --user is-enabled draftback-daemon` = enabled; `is-active` = active; `draftback status` = `accessibility: true`, `input_monitoring: true`, `store_ready: true`.
- [ ] GNOME accessibility được bật tự động (`gsettings get org.gnome.desktop.interface toolkit-accessibility` = true).

## C. Onboarding & vault
- [ ] Chưa onboarding: chỉ hiện màn Welcome, không có tab/switcher; Back disabled; **không** hiện dòng “Start tray at login” ở bước 1.
- [ ] Bước 2 báo “Encrypted Local Vault — ready” (hoặc cảnh báo rõ nếu không mở được).
- [ ] Bước 3 chỉ ở đây mới có “Start tray at login”.
- [ ] Finish Setup → UI 3 tab Drafts/Settings/About, không còn tab Welcome; `--tab` tôn trọng.
- [ ] `~/.local/share/draftback` mode `700`; `vault.key` mode `600`; `drafts.db` là SQLCipher (header không phải `SQLite format 3`).
- [ ] Restart `draftback-daemon` → `store_ready: true`, không có banner lỗi vault.

## D. Capture thật & live UI
- [ ] Mở Draftback tab Drafts; mở GNOME Text Editor gõ nội dung → draft **tự xuất hiện trong danh sách trong ~1–2 giây** không cần bấm Refresh; preview hiển thị đúng text; gõ tiếp → item/preview cập nhật; không trùng draft rác.
- [ ] Gõ trong terminal (fallback evdev/decoder) → draft xuất hiện với app/context phù hợp; không crash.
- [ ] Password field không được lưu (test bằng cửa sổ password/GTK PasswordEntry; không thấy nội dung trong history/DB/UI).
- [ ] App denylist không lưu (ít nhất unit test + kiểm tra cấu hình PrivacyConfig).
- [ ] Hotkey toàn cục `Ctrl+Shift+D` mở Draftback tab Drafts khi UI đóng.
- [ ] Pause → gõ không tạo draft mới; Resume → capture lại bình thường; trạng thái nút đổi đúng.
- [ ] Copy draft vào clipboard; Delete draft xoá khỏi list + DB; Clear all xoá hết; Prune chạy không lỗi.

## E. CLI & persistence
- [ ] `draftback history [N]` hiện draft mới (qua daemon IPC); `draftback search <từ>` tìm đúng; `draftback prune` OK.
- [ ] Restart daemon → `draftback history` và UI Drafts vẫn còn draft (SQLCipher persistent).
- [ ] Tắt daemon → `draftback history/search/prune` vẫn đọc được qua `vault.key` (fallback trực tiếp).
- [ ] `draftback setup --check` và `draftback setup --autostart-tray` pass (CLI vẫn hoạt động như tuỳ chọn).

## F. Tray, Settings, error UX
- [ ] Tray hiện diện/connected SNI; menu Open Drafts/Pause/Settings/About/Quit hoạt động.
- [ ] Settings: đổi Retention/limits/Theme/decoder, lưu khi Enter và mất focus; toast “Settings saved” là pill OSD, tự ẩn ~3s, không kèm Retry; giá trị còn sau restart app/daemon.
- [ ] Dừng daemon rồi mở app: trang lỗi thân thiện “Draftback couldn’t start / isn’t running” (không raw socket path), Retry **tự khởi động lại daemon** và vào app.
- [ ] Banner lỗi (nếu có) wrap gọn, chỉ lỗi mới có Retry.
- [ ] Theme sáng/tối hiển thị đọc được, không cắt chữ/cửa sổ vượt màn hình.

## G. Uninstall
- [ ] Cancel hộp thoại `pkexec`: hiện “Uninstall cancelled — nothing was removed”; package/data/daemon/autostart còn nguyên.
- [ ] Confirm + cấp quyền: package bị purge, binary/desktop/icon/udev/unit mất khỏi `/usr`; process daemon/UI/tray dừng; `~/.local/share/draftback` mất; `~/.config/autostart/draftback-tray.desktop` mất; systemd wants symlink mất; `/run/user/$UID/draftback` mất; `systemctl --user status draftback-daemon` báo không tìm thấy unit.
- [ ] Ứng dụng Draftback biến mất khỏi Applications/search sau purge.
- [ ] Sau uninstall, cài lại `.deb` + mở app vẫn chạy lại bình thường (không cần CLI).

## H. Regression / matrix
- [ ] Upgrade `dpkg -i`/`apt install` từ bản cũ sang bản mới giữ nguyên data/draft.
- [ ] Re-login/khởi động lại VM: daemon + tray autostart hoạt động (nếu đã bật), không cần CLI.
- [ ] RAM idle ghi nhận thực tế (`smaps_rollup`): daemon / tray / UI; so mục tiêu (<15 / <10 / <80 MiB PSS) và ghi backlog nếu vượt.
- [ ] Ubuntu 22.04 & 24.04 runtime, Debian 12/13 runtime.
- [ ] amd64 runtime (VM/máy x86_64) và arm64 runtime.
- [ ] X11 session + Wayland GNOME/KDE; tray trên Debian GNOME (cài `gnome-shell-extension-appindicator`).
- [ ] Keyring/Secret Service thật (collection `default` đã unlock) lưu key; trường hợp keyring lỗi dùng `vault.key` fallback.

## Kết quả lần chạy
- (chưa cập nhật — đang chạy đợt clean-install)
