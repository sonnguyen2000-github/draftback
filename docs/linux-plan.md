# Kế hoạch hỗ trợ Linux (Ubuntu/Debian)

> **Trạng thái: M0–M5 đã triển khai; M6 tài liệu và xác minh VM cơ bản đã hoàn tất một phần.** `.deb`, setup/service, tray và các tab UI đã được kiểm tra trên Ubuntu 26.04 arm64 desktop GNOME Wayland. Kiểm thử capture/privacy end-to-end, Secret Service lưu DB thành công, hiệu năng mục tiêu và ma trận distro/architecture vẫn còn mở.

## Mục tiêu và quyết định

- Đạt parity chức năng với macOS/Windows: daemon bắt nền; CLI gồm `status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`; lệnh `setup`; privacy/config/TTL; tray; UI onboarding/settings/about/history; hotkey; tự chạy nền.
- Không tự viết auto-update; người dùng nâng cấp bằng `dpkg`/`apt`.
- Hỗ trợ Ubuntu 22.04/24.04 và Debian 12/13, amd64 và arm64, X11 và Wayland trên GNOME/KDE.
- GUI Linux viết mới hoàn toàn bằng GTK4 + libadwaita thuần Rust; không tái dùng iced/Tauri.
- Tách daemon, tray, UI thành ba process để giảm RAM khi không mở giao diện; tối ưu RAM và hiệu năng.
- Bản phát hành đầu tiên là `.deb`. APT repository là giai đoạn 2 trong tương lai, sau khi `.deb` chạy ổn định.

## Bối cảnh repo hiện tại

Linux được triển khai bằng các crate riêng bên cạnh workspace hiện có: `draftback-desktop-ipc`, `draftback-platform-linux`, `draftback-linux-daemon`, `draftback-cli` (nhánh Linux trong `crates/cli/src/linux.rs`), `draftback-linux-tray`, `draftback-linux-ui` và `draftback-linux-package`. `core` dùng SQLCipher + FTS5, decoder Telex/VNI, debouncer 600 ms, baseline-on-focus và giới hạn snapshot 64 KiB. Trên Linux, `ProjectDirs::from("com", "draftback", "draftback")` thực tế trả data dir `~/.local/share/draftback`.

M0–M5 đã có backend Linux, CI/release workflow, `.deb` metadata và systemd user service. Ubuntu 26.04 arm64 desktop VM đã xác minh một phần runtime và `.deb`; kết quả này chưa thay thế kiểm thử capture/privacy end-to-end hoặc ma trận distro/architecture.

Các lưu ý đã biết trong `docs/log.md` cần được giữ khi triển khai: flush khi field rỗng; `flush_if_app_changed`; `rescue_fast_submit_keys`; upsert chỉ khi có prefix chung; app terminal/canvas không lộ AX có thể cần keystroke fallback; lọc synthetic events; và xử lý DB cũ khi keyring/DB key mismatch.

## 1. Kiến trúc tổng thể

### Luồng dữ liệu

```text
/dev/input/event* (evdev, passive; một thread + poll/epoll)
  -> platform-linux::EvdevTap
  -> lọc repeat/modifier/synthetic, map keycode -> KeyInput
  -> KeystrokeBuffer (core)
  -> hotkey Ctrl+Shift+D -> spawn draftback-ui

AT-SPI2 (atspi 0.30 + zbus, runtime tokio)
  -> focus, app/text/role; PasswordText -> secure
  -> x11rb fallback đọc _NET_ACTIVE_WINDOW / _NET_WM_NAME nếu AT-SPI thiếu
  -> LinuxCapture (PlatformCapture) -> AppContext -> DraftDebouncer (core)
  -> DraftStore (SQLCipher + FTS5; key từ Secret Service qua keyring)

$XDG_RUNTIME_DIR/draftback/ipc.sock (Unix socket, mode 0600; NDJSON)
  <-> draftback CLI, draftback-tray, draftback-ui
```

Ba process độc lập:

1. **Daemon** chạy headless, không link GTK.
2. **Tray** dùng StatusNotifierItem thuần D-Bus (`ksni` 0.3), mục tiêu vài MB.
3. **UI** GTK4 + libadwaita, chỉ spawn khi người dùng mở giao diện.

Tự khởi động dựa trên systemd user service cho daemon và XDG autostart opt-in cho tray, được cấu hình qua `draftback setup`. udev rule cấp quyền truy cập thiết bị input qua `TAG+="uaccess"`.

### Cấu trúc crate và file dự kiến

Các thành phần đã triển khai:

```text
crates/
  desktop-ipc/
  platform-linux/
  linux-daemon/
  linux-tray/
  linux-ui/
  linux-package/
packaging/linux/
  debian/
  draftback-daemon.service
  65-draftback-input.rules
scripts/
  build-linux-release.sh
.github/workflows/
  linux-ci.yml
  linux-release.yml
```

| Thành phần | Phạm vi dự kiến |
| --- | --- |
| `crates/desktop-ipc` | Tách giao thức Rust thuần từ `win-ipc/src/protocol.rs`: `IpcRequest`, `IpcResponse`, `DaemonStatusDto`, `DraftItemDto`, `StorageStatsDto`, `OnboardingStateDto`, `UpdateInfoDto`, `MAX_IPC_MESSAGE_BYTES`, `encode_ndjson_line`. Thêm `src/unix.rs`: `UnixIpcServer` dùng `std::os::unix::net::UnixListener`, socket mode 0600, đọc từng dòng; `UnixIpcClient::request`; `default_socket_path()`. Test roundtrip và giới hạn 1 MiB. |
| `crates/win-ipc` | Re-export protocol từ `desktop-ipc` để không phá `win-daemon`/`win-ui` đang dùng `draftback_win_ipc`; giữ `pipe.rs` với cfg Windows. |
| `crates/platform-linux` | `LinuxCapture` triển khai `PlatformCapture`, `CaptureStep`, `poll_once`, `start_keystroke_tap`, `current_input_source_id` (M1 trả `None`), `FocusDiagnostics`; `evdev.rs`, `atspi.rs`, `x11_title.rs`. |
| `crates/linux-daemon` (`draftback-daemon`) | `main.rs` hỗ trợ `--ipc-probe`/`--ipc-quit`, `SingleInstanceGuard` qua flock tại `$XDG_RUNTIME_DIR/draftback/lock`, Tokio runtime, engine và `UnixIpcServer`. `engine.rs` dựa trên `win-daemon/src/engine.rs`, thay `WindowsCapture` bằng `LinuxCapture`; bỏ `UpdateChecker`/trả `ok_empty`; `SetOpenAtLogin` gọi `startup::set_autostart`; `SetElevatedMode` trả `ok_empty`. Nếu mở encrypted store thất bại, dùng in-memory store trong process, giữ `store_error` để cảnh báo và không ghi DB/key ra file; nếu DB đã tồn tại nhưng keychain thiếu key thì trả lỗi, không tạo key mới/xóa DB. Capture worker adaptive 50/200/500 ms; Status và worker dùng chung `Arc<LinuxCapture>`. `startup.rs` quản lý `~/.config/autostart/draftback-tray.desktop` và kiểm tra `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`. |
| `crates/linux-tray` (`draftback-tray`) | `ksni` 0.3. Menu Open Drafts (spawn `draftback-ui --tab drafts`), Pause/Resume (IPC), Settings, About, Quit (IPC); dùng icon từ `crates/app/ui/app-icon.png`. |
| `crates/linux-ui` (`draftback-ui`) | `gtk4::Application` + libadwaita; GTK4-rs và libadwaita-rs thuần, không relm4/iced/Tauri. Onboarding 3 bước, Settings, About, History/Drafts; `backend.rs` bọc `UnixIpcClient` và clipboard. |
| `crates/linux-package` | Crate metadata `[package.metadata.deb]` cho cargo-deb; scripts gói đặt trong `packaging/linux/debian/` (hoặc `debian/`). |

### Sai khác thực tế khi triển khai

- Tên package thực tế là `draftback-desktop-ipc`, `draftback-platform-linux`, `draftback-linux-daemon`, `draftback-cli`, `draftback-linux-tray`, `draftback-linux-ui` và `draftback-linux-package`. CLI Linux được tách trong `crates/cli/src/linux.rs`; thư mục crate vẫn là `crates/cli`.
- GTK baseline vẫn là GTK 4.6/libadwaita 1.1. Vì `AdwSwitchRow` yêu cầu libadwaita mới hơn baseline, Settings dùng `AdwActionRow` ghép với `GtkSwitch` thay thế.
- `linux-tray` và `linux-ui` có library crate chứa helper thuần để test; binary import helper qua crate library (`draftback_linux_tray` / `draftback_linux_ui`). Tray cần Linux target dependencies `serde` và `serde_json`.
- `ProjectDirs::from("com", "draftback", "draftback")` trên Linux cho data dir thực tế `~/.local/share/draftback`; không thêm `com.draftback.draftback` vào đường dẫn.
- Linux CI chạy trong container `ubuntu:22.04` trên runner Ubuntu 24.04/24.04-arm để giữ baseline glibc/GTK, không chạy trực tiếp trên runner Ubuntu 22.04 đã deprecated.
- Rule udev phải là `65-draftback-input.rules`, không phải prefix `60-`: cần chạy sau `60-input-id.rules` để `ID_INPUT_KEYBOARD` đã có trước khi thêm `TAG+="uaccess"`. Đã xác minh ACL trên `/dev/input/event1` ở VM Ubuntu 26.04 arm64.
- UI hiển thị nhãn `Storage and capture`; callback switch/dropdown/onboarding/drafts kiểm tra guard `updating_controls` trước khi borrow để tránh panic `RefCell already borrowed`; đồng thời bỏ `mut` thừa.
- `default_settings_path()` trước đây chưa bảo đảm quyền thư mục dữ liệu. Đã thêm helper Unix đặt mode `0700` dùng chung cho `default_db_path()` và `default_settings_path()`; sau khi cài lại package cuối và chạy setup, đã xác minh `stat` trả `700 sonnh:sonnh ~/.local/share/draftback`.
- Khi keyring/Secret Service không cho mở encrypted DB, `DraftStore::open_in_memory_default()` tạo store trong RAM với key ngẫu nhiên chỉ tồn tại trong process. Daemon báo `store_ready=true` kèm `store_error`/cảnh báo RAM-only; không tạo file DB hay ghi key. Nếu file DB đã có nhưng keychain thiếu key thì lỗi được giữ nguyên, không tạo key mới làm mất khả năng mở DB. List/Search/Stats/Clear/Prune qua daemon chạy trên store này; dữ liệu RAM mất khi daemon thoát. `draftback history` CLI vẫn mở DB trực tiếp nên báo lỗi keyring trong tình huống đó; UI Drafts dùng IPC và vẫn hoạt động.
- Worker capture và IPC `Status` dùng chung `Arc<LinuxCapture>`. AT-SPI sau khi đăng ký listener truy vấn focus hiện tại; lỗi connect/register được log. Linux capture API có snapshot chờ bounded khoảng 500 ms, được dùng bởi `draftback snapshot`.
- Evdev vẫn fail-closed: không bật capture toàn cục khi AT-SPI không xác định được focus; fallback chỉ cho phép khi AT-SPI hoạt động và context hiện tại không secure/denylist.
- UI sau onboarding chỉ hiển thị Drafts/Settings/About; onboarding là màn hình riêng trước đó. Toast OSD tự ẩn sau 3 giây, banner lỗi có wrap và Retry riêng; Danger Zone có Uninstall confirm. UI dùng `AdwHeaderBar`/menu Pause-Quit, wake IPC worker qua `MainContext::invoke`, debounce search 180 ms, giữ selection/không rebuild list nếu dữ liệu không đổi, và lưu numeric settings khi Enter/mất focus nếu giá trị đổi. Unit test UI hiện có 11 test.

Các tích hợp repo khác:

- `crates/cli/src/main.rs` chọn nhánh `#[cfg(target_os = "linux")]` và delegate Linux commands sang `crates/cli/src/linux.rs` cho status/prompt/snapshot/watch/setup; giữ history/search/prune. `crates/cli/Cargo.toml` dùng target dependencies cho `draftback-linux-daemon`, `draftback-platform-linux` và `draftback-desktop-ipc`.
- `crates/core/src/lib.rs`: thêm denylist Linux vào `PrivacyConfig::default()`: `org.keepassxc.KeePassXC`, `bitwarden`, `1password`, `org.gnome.seahorse.Application`, `keepass`.
- `gtk4` 0.11 cần Rust ≥1.92; CI và tài liệu build Linux phải ghi rõ toolchain này (README hiện ghi 1.89+).

## 2. Capture, privacy và IPC

### evdev

- Liệt kê `/dev/input/event*`, mở mọi thiết bị có phím chữ `KEY_A` (bao gồm bàn phím ảo VM như `AT Translated Set 2`/virtio).
- Một thread đọc bằng `poll()`; bỏ key repeat (`value == 2`) và modifier; map keycode US-ANSI sang `KeyInput` (chữ, backspace `\x08`, space, enter, digits và dấu).
- Theo dõi Ctrl/Shift để phát hiện hotkey `Ctrl+Shift+D`; tôn trọng tùy chọn lọc shortcut.

### AT-SPI2 và fallback

- Dùng listener sự kiện focus `object:state-changed:focused`, cache focus thay vì poll D-Bus liên tục.
- Đọc role/app name/text/value; `Role::PasswordText` được xem là secure. Xác định bundle/app id từ app name hoặc desktop-id; gọi `PrivacyConfig::is_allowed` trước khi đọc text hoặc buffer keystroke.
- Nếu AT-SPI bị tắt (`toolkit-accessibility=false`), `setup` hướng dẫn/bật accessibility khi phù hợp; fallback dùng tiêu đề X11 và evdev decoder, đồng thời cảnh báo về khả năng hạn chế.
- Dùng `x11rb` để đọc `_NET_ACTIVE_WINDOW`/`_NET_WM_NAME` khi có `DISPLAY`; đây chỉ là fallback, không thay AT-SPI.
- `LinuxCapture` đăng ký listener rồi kiểm tra focus hiện tại để không bỏ lỡ cửa sổ đang focus; `draftback snapshot` chờ snapshot tối đa khoảng 500 ms. Nếu AT-SPI không nhận diện được context thì không mở gate evdev toàn cục.

### Socket và dữ liệu

- NDJSON một request/response mỗi dòng, giới hạn `MAX_IPC_MESSAGE_BYTES = 1 MiB`; server xử lý kết nối blocking, socket chmod 0600.
- Socket: `$XDG_RUNTIME_DIR/draftback/ipc.sock`; lock: `$XDG_RUNTIME_DIR/draftback/lock`.
- Data dir: `~/.local/share/draftback` (không phải `~/.local/share/com.draftback.draftback`), được đặt mode `0700` bởi helper dùng chung của DB/settings; đã xác minh sau cài package cuối và setup (`700 sonnh:sonnh`). Gồm `drafts.db`, `settings.json`, `onboarding.json` khi được tạo. Trong lần test, `settings.json`/`onboarding.json` mode `0664` nằm trong directory `0700`; chấp nhận được theo kiểm thử hiện tại.
- Secret Service cho phép lưu encrypted DB bền vững. Nếu không có/chưa mở khóa, daemon dùng in-memory store với key ngẫu nhiên chỉ trong process, báo `store_ready=true` kèm `store_error`/cảnh báo RAM-only và tuyệt đối không ghi DB/key ra file thường. Nếu có DB cũ nhưng thiếu keychain key thì không tạo key thay thế. DB bền vững dùng SQLCipher; RAM drafts mất khi daemon thoát.

## 3. UI, CLI và cài đặt

### GTK baseline

Baseline là **GTK 4.6 / libadwaita 1.1**, tương ứng Ubuntu 22.04. Debian 12 có GTK 4.8/libadwaita 1.2; Ubuntu 24.04 có GTK 4.14/libadwaita 1.5. Không dùng API mới hơn baseline:

- Không dùng `AdwToolbarView` (1.4+), `AdwDialog` (1.5+) hoặc `AdwMessageDialog` (1.2+).
- Dùng `GtkHeaderBar`, `GtkWindow` và `GtkMessageDialog` modal.
- Onboarding 3 bước là màn hình riêng và không hiện tab switcher; sau khi hoàn tất, stack chính chỉ có Drafts/Settings/About. `--tab` được tôn trọng; `--tab onboarding` sau khi onboarding hoàn tất mở Drafts.
- Settings dùng `AdwPreferencesGroup`, `AdwActionRow`, `AdwComboRow` và `GtkSwitch`; About hiển thị version/link; Drafts có list/search/copy/delete. Toast là pill OSD tối tự ẩn sau 3 giây, không có Retry; banner lỗi riêng trong content có wrap và nút Retry, tự ẩn khi healthy.
- Danger Zone có **Uninstall Draftback** với confirm dialog. Khi xác nhận, UI gọi IPC `UninstallApp`, disable `draftback-daemon.service`, thử `pkexec apt-get remove -y draftback`; nếu không chạy được thì hướng dẫn `sudo apt remove draftback`. Chỉ test dialog/Cancel trên VM; chưa thực hiện uninstall thật. Package removal không xóa user data/autostart.
- Theme System/Dark/Light qua `AdwStyleManager`.

### CLI và `draftback setup`

CLI Linux cung cấp đủ bảy lệnh `status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune` cùng `setup`:

- `status`: thử IPC status; nếu daemon chưa chạy, chẩn đoán quyền evdev, DBUS và AT-SPI.
- `prompt`: chẩn đoán tương tự `setup --check`; `snapshot`: đọc AT-SPI một lần.
- `watch`: hybrid local, tương tự `run_macos` trong `crates/cli/src/main.rs:168-384`.
- `setup` idempotent, không cần root ngoài bước cài udev rule: kiểm tra đọc `/dev/input/event*`; bật `gsettings set org.gnome.desktop.interface toolkit-accessibility true` nếu phù hợp; kiểm tra `at-spi2-core` và Secret Service đã mở khóa; chạy `systemctl --user enable --now draftback-daemon.service`; hỏi người dùng có tạo autostart tray không; in hướng dẫn nếu thiếu điều kiện.
- Không tự enable service trong postinst.

### systemd user service

Đặt tại `packaging/linux/draftback-daemon.service`, cài vào `/usr/lib/systemd/user/`:

```ini
[Unit]
Description=Draftback capture daemon

[Service]
ExecStart=/usr/bin/draftback-daemon
Restart=on-failure

[Install]
WantedBy=default.target
```

### udev rule

Đặt tại `packaging/linux/65-draftback-input.rules`, cài vào `/usr/lib/udev/rules.d/65-draftback-input.rules`.

Rule trước đây dùng prefix `60-`; nó được chạy trước `60-input-id.rules`, khi `ENV{ID_INPUT_KEYBOARD}` chưa được gán nên không gắn ACL `uaccess`. Đổi sang `65-` để chạy sau khi thiết bị được phân loại. Trên Ubuntu 26.04 arm64 VM, `udevadm info /dev/input/event1` xác nhận `TAGS=:power-switch:seat:uaccess:`; `getfacl` cho thấy `user:sonnh:rw-` và người dùng đọc được node:

```udev
SUBSYSTEM=="input", ENV{ID_INPUT_KEYBOARD}=="1", TAG+="uaccess"
```

postinst chạy `udevadm control --reload` và `udevadm trigger --subsystem-match=input`; postrm reload rules. Nếu VM/bàn phím ảo không có `ID_INPUT_KEYBOARD`, cần ghi nhận thiết bị/session cụ thể trước khi cân nhắc nới rule thành `KERNEL=="event*"`.

## 4. Đóng gói `.deb`, CI và release

### cargo-deb

`crates/linux-package` khai báo `[package.metadata.deb]`: package `draftback`, section `utils`, priority `optional`. `assets` đóng gói bốn binary vào `usr/bin/` (mode 755): `draftback`, `draftback-daemon`, `draftback-tray`, `draftback-ui`; udev rule vào `usr/lib/udev/rules.d/`; systemd unit vào `usr/lib/systemd/user/`; `draftback.desktop` vào `usr/share/applications/`; icon vào `usr/share/icons/hicolor/...`; docs vào `usr/share/doc/draftback/`.

- `Depends`: `libgtk-4-1, libadwaita-1-0, at-spi2-core` (cargo-deb tự thêm shlibdeps).
- `Recommends`: `gnome-keyring, gnome-shell-extension-appindicator`.
- `maintainer-scripts`: `postinst`/`postrm`, có `#DEBHELPER#`.
- Phiên bản Debian dạng `0.1.0-1`, tạo bằng `--deb-version`; giữ package apt-ready nhưng chưa publish APT repo.

### Build/release script

`scripts/build-linux-release.sh` build bốn binary release và chạy `cargo deb -p draftback-linux-package --no-build --deb-version "$VER-1"` cho từng target. Đầu ra:

```text
draftback_<ver>-1_amd64.deb
draftback_<ver>-1_arm64.deb
SHA256SUMS
```

### CI

`.github/workflows/linux-ci.yml` chạy theo `workflow_dispatch`, matrix `ubuntu-24.04` + `ubuntu-24.04-arm`, trong container `ubuntu:22.04` (glibc 2.35, GTK 4.6 headers). Cài `build-essential pkg-config libgtk-4-dev libadwaita-1-dev`, dùng `dtolnay/rust-toolchain@stable` (≥1.92), cache Cargo/target và kiểm tra/test các crate Linux. Hướng dẫn build thủ công cần thêm `libssl-dev libudev-dev` cho dependency hệ thống.

```sh
cargo test -p draftback-core -p draftback-desktop-ipc -p draftback-platform-linux
cargo check -p draftback-linux-daemon -p draftback-linux-tray -p draftback-linux-ui
```

`.github/workflows/linux-release.yml` cũng `workflow_dispatch`, nhận input version, dùng cùng runner/container/toolchain, cài `cargo-deb`, chạy `scripts/build-linux-release.sh`, upload artifacts và dùng `softprops/action-gh-release` tạo tag `v<version>` kèm hai `.deb` và `SHA256SUMS`.

Runner `ubuntu-22.04` đã deprecated; dùng container `ubuntu:22.04` trên runner 24.04/24.04-arm.

## Kết quả xác minh thực tế (2026-12-22)

Môi trường: Ubuntu 26.04 arm64 desktop, GNOME Wayland, Rust 1.100.1, build release local. Đây **không** phải xác minh trên Ubuntu 22.04, Debian 12/13 hoặc amd64.

- `scripts/build-linux-release.sh 0.1.0` thành công (exit 0), tạo `draftback_0.1.0-1_arm64.deb` khoảng 13 MB và `SHA256SUMS`. SHA-256 của `.deb` cuối: `d4f99486c5f35eb481194e7f71009d5453236e07259ce62eb3cfb840a2aa9000`. `dpkg-deb -I/-c` xác nhận đủ bốn binary (`/usr/bin/draftback`, `draftback-daemon`, `draftback-tray`, `draftback-ui`), systemd user unit, udev rule `65-draftback-input.rules`, desktop entry, icon 128×128 và docs; `Depends`/`Recommends` được sinh đúng.
- `.deb` cài và cài lại bằng apt thành công; `apt remove` xoá binary và udev rule. Gói local build trên Ubuntu 26.04 có yêu cầu `libc6 >= 2.38/2.39`, do đó chỉ dùng để kiểm thử VM này. Bản phát hành cần build trong container `ubuntu:22.04` theo workflow.
- `draftback setup --autostart-tray`: các kiểm tra evdev (đọc được 1 keyboard node), session D-Bus, runtime dir, GNOME accessibility, Secret Service presence, AT-SPI, systemd user service và tray autostart đều báo thành công. Autostart desktop entry được tạo; `draftback-daemon.service` active/running. Udev `65-` đã được xác minh bằng tag `uaccess` và ACL `user:sonnh:rw-` trên `/dev/input/event1`.
- Capture/store fallback pass: khi Secret Service API lỗi `SS error: result not returned from SS API`, sau onboarding `draftback status` báo `connected (accessibility: true, input_monitoring: true, store_ready: true, paused: false, shortcut: Ctrl+Shift+D)` kèm warning keychain và thông báo dữ liệu chỉ giữ trong RAM tới khi Draftback thoát. `List/Search/Stats/Clear/Prune` qua daemon chạy trên RAM store; không ghi DB/key ra file. `draftback history` CLI vẫn mở DB trực tiếp và báo lỗi keyring; UI Drafts dùng IPC.
- Capture E2E pass trên GNOME Text Editor: gõ `yo yo, whatsup test linux capture`; Drafts list hiện `gnome-text-editor · 33 B · yo yo, whatsup…`, preview có đủ nội dung. Draft chỉ nằm trong RAM do keyring lỗi; restart daemon/`apt --reinstall` làm mất RAM drafts như warning. `onboarding.json` có `completed:true, step:2` sau khi hoàn tất UI onboarding.
- UI thực tế: trước onboarding chỉ có Welcome, không tab/switcher; Continue ×2 → Finish Setup (Start tray at login là tùy chọn) vào UI chính chỉ có Drafts/Settings/About. `--tab settings` mở Settings; `--tab onboarding` khi onboarding đã xong về Drafts. Banner keyring wrap hai dòng, có Retry riêng; toast “Settings saved” là pill OSD tối tự ẩn, không có Retry. Danger Zone confirm “Uninstall Draftback?” hiển thị Cancel/Uninstall; đã kiểm tra Cancel. Chưa xác nhận uninstall thật.
- Hotkey `Ctrl+Shift+D` đã được xác minh toàn cục trên VM: daemon chạy dưới systemd user env chỉ có DBus/XDG runtime (không `DISPLAY`/`WAYLAND_DISPLAY`) spawn `/usr/bin/draftback-ui --tab drafts`; UI mở đúng tab Drafts trong Wayland mặc định `wayland-0`, với ba tab Drafts/Settings/About và RAM-only banner.
- Secret Service có mặt trên bus nhưng API vẫn lỗi; do đó chưa xác minh lưu SQLCipher bền vững qua keyring đã unlock. PasswordText/denylist privacy E2E và tray SNI trong phiên xác minh này chưa test (tray connected trong đợt trước). `accessibility: true` xác nhận trong status sau onboarding; chặn password/denylist vẫn là mục mở.
- Hotkey implementation: `KeystrokeEvent::OpenUiHotkey` spawn UI detached với stdio null; resolve binary cạnh daemon rồi PATH, throttle 500 ms và log warning khi spawn lỗi. Bốn unit test mới; không đổi systemd unit environment.
- RAM sau setup, release build, GNOME Wayland/software rendering: số liệu trước đợt code/UI cập nhật gần nhất là daemon PSS ~**22.2 MiB** idle (trước đó thấy ~**31.9 MiB** sau chạy lâu/hoạt động), tray ~**14.3 MiB**, UI ~**95.5 MiB**. Các số đều vượt mục tiêu tương ứng; **sau build mới chưa đo lại**, cần profile daemon và đo lại trên build hiện tại, tốt nhất cả máy thật/không software rendering.
- Sau khi gỡ package, xóa data dir rỗng, cài `.deb` cuối và chạy setup, `stat -c '%a %U:%G %n' ~/.local/share/draftback` trả **`700 sonnh:sonnh`**; quyền data dir `0700` đã xác minh thực tế. `settings.json`/`onboarding.json` mode `0664` bên trong directory `0700` được chấp nhận. Udev vẫn có `TAGS=:seat:power-switch:uaccess:` và `ID_INPUT_KEYBOARD=1`.

## Còn mở

- Xác minh Secret Service/keyring đã unlock, tạo DB SQLCipher bền vững và đọc lại draft; thử trường hợp DB có sẵn nhưng keychain key thiếu.
- Xác minh PasswordText/denylist, tray SNI trong phiên hiện tại, và chạy đủ các thao tác RAM store kể cả khi keyring lỗi.
- Kiểm tra hotkey xung đột với IME/desktop-environment shortcuts và trên Wayland compositor khác GNOME; pause/resume interaction cũng cần xác minh thêm.
- Test Uninstall thật (`pkexec`/cancel/apt remove); Cancel đã pass, hành động Uninstall thật chưa chạy. `apt remove` không dọn `~/.local/share/draftback` hoặc `~/.config/autostart/draftback-tray.desktop`; tài liệu hướng dẫn người dùng xóa thủ công nếu muốn.
- Chạy kiểm thử thật trên Ubuntu 22.04 với GTK 4.6/libadwaita 1.1, Ubuntu 24.04, Debian 12/13, amd64, GNOME/KDE và X11/Wayland như có thể. VM hiện tại dùng thư viện mới hơn; crate ghim feature `v4_6`/`v1_1` và `AdwSwitchRow` đã được thay, nhưng chưa xác nhận runtime trên baseline distro.
- Chạy CI/release thật trên GitHub (chưa push) và build amd64. APT repository thuộc phase 2, chưa triển khai.

## 5. Milestones

| Trạng thái | Milestone | Phạm vi | Tiêu chí hoàn thành |
| --- | --- | --- | --- |
| [x] | **M0 — Nền và tách IPC** | `draftback-desktop-ipc` (protocol, Unix transport); `win-ipc` re-export. | Unit tests pass; macOS workspace checks pass. |
| [x] | **M1 — platform-linux capture** | evdev + AT-SPI + x11rb; keycode mapper. | Linux unit tests pass; Linux VM `cargo check` pass. |
| [x] | **M2 — linux-daemon** | Engine, systemd unit, IPC server, `--ipc-probe`. | Linux tests/check pass; user service active đã xác minh trên Ubuntu 26.04 arm64 VM. |
| [x] | **M3 — CLI Linux và setup** | Linux CLI and `setup`. | Setup/autostart checks pass trên VM; capture/CLI E2E còn mở. |
| [x] | **M4 — tray và UI GTK4** | Tray ksni; onboarding riêng, Settings/About/Drafts UI. | Onboarding, ba tab, Settings banner/toast, Cancel Uninstall, capture E2E và hotkey trên GNOME Wayland đã kiểm tra; keyring persistence và uninstall thật còn mở. |
| [x] | **M5 — đóng gói và CI** | `linux-package`, build script, two workflows. | Arm64 `.deb` build/install/reinstall/remove xác minh trên Ubuntu 26.04; GitHub CI và distro/architecture matrix còn mở. |
| [x] | **M6 — tài liệu + xác minh VM cơ bản** | README, runbook, `.deb`, setup/service, tray/UI trên Ubuntu 26.04 arm64 GNOME Wayland. | Tài liệu và kiểm thử cơ bản hoàn tất một phần; các kết quả VM được ghi ở trên và trong `docs/log.md`. |
| [ ] | **M6 còn mở — E2E và ma trận hỗ trợ** | Privacy/keyring; hotkey conflict/compositor matrix; RAM; Ubuntu 22.04, Debian, amd64, X11/KDE. | Hoàn tất checklist `docs/testing.md`, build/CI GitHub và ghi kết quả. |

APT repository **không nằm trong M0–M6**; đây là phase 2 tương lai.

## 6. Rủi ro và cách xử lý

| Rủi ro | Cách xử lý dự kiến |
| --- | --- |
| AT-SPI tắt | `setup` bật `toolkit-accessibility` khi phù hợp; fallback tiêu đề X11 + evdev và cảnh báo. |
| Debian GNOME thiếu SNI host | Khai báo extension appindicator trong Recommends; nếu thiếu tray, người dùng vẫn có hotkey và CLI. |
| Secret Service chưa mở khóa | RAM-only + cảnh báo; không ghi key ra file. |
| Khác biệt glibc | Build trong container Ubuntu 22.04, glibc 2.35. |
| gtk4 0.11 cần Rust 1.92 | Ghim/kiểm tra toolchain CI và cập nhật hướng dẫn build. Rust edition 2024 cũng cần stable mới. |
| udev không cấp quyền evdev | Rule `65-draftback-input.rules` chạy sau `60-input-id.rules`; đã xác minh tag/ACL trên Ubuntu 26.04 arm64 VM. Với thiết bị khác, kiểm tra `ID_INPUT_KEYBOARD` trước khi cân nhắc rule rộng. |
| Nhiều bàn phím | Mở các thiết bị có `KEY_A`; debouncer gộp sự kiện. |
| IBus/fcitx (Telex/VNI) | evdev gửi raw keycode để core decoder xử lý; AT-SPI trả text đã compose; debounce 600 ms xử lý preedit lag. `input_source_id` ở M1 trả `None`. |
| systemd user thiếu session D-Bus (SSH/headless) | Chỉ evdev + RAM; ghi rõ daemon cần graphical session để dùng đầy đủ tính năng. |
| RAM cao hơn dự kiến | Mục tiêu ban đầu daemon <15 MiB, tray <10 MiB, UI mở cửa sổ <80 MiB. Ubuntu 26.04 arm64 GNOME Wayland/software rendering: daemon PSS ~22.2 MiB sau ~2 giây idle, ~31.9 MiB sau khi chạy lâu/hoạt động; tray/UI PSS ~14.3/95.5 MiB. Profile daemon và đo lại trên máy thật/không software rendering trước khi đánh giá hoặc đổi mục tiêu. |

## 7. Checklist nghiệm thu

1. **Chức năng:** daemon nền; bảy lệnh CLI và `setup`; privacy/denylist/PasswordText; TTL/config; tray; onboarding/settings/about/history; hotkey và autostart. Không có auto-update.
2. **Kiến trúc/phân phối:** build `.deb` amd64 + arm64; cài, nâng cấp, gỡ sạch trên Ubuntu 22.04/24.04 và Debian 12, với X11 + Wayland trên GNOME/KDE.
3. **RAM/hiệu năng:** mục tiêu daemon idle <15 MiB, tray <10 MiB, UI mở cửa sổ <80 MiB; ghi cả RSS/PSS và trạng thái idle/hoạt động. Daemon gần 0% CPU khi idle (evdev không busy-poll; AT-SPI không poll 150 ms).
4. **GUI native:** GTK4 + libadwaita thuần Rust; chạy với baseline 4.6/1.1 trên Ubuntu 22.04.
5. **Privacy:** PasswordText/denylist bị chặn; DB mã hóa SQLCipher, key dùng Secret Service; data dir 0700, socket 0600; không lộ key hoặc plaintext.

## 8. Phase 2 tương lai — APT repository

Không triển khai trong milestone phát hành `.deb` ban đầu. Chỉ publish qua APT sau khi bản `.deb` chạy ổn định. Các quyết định để giữ apt-ready:

- Package `draftback`, version Debian `X.Y.Z-1`, một suite flat `stable` dùng chung; build trên glibc 2.35 để chạy trên các distro mục tiêu.
- Dự kiến host trên GitHub Pages; ký GPG và phát hành `InRelease`.
- Gói bootstrap `draftback-archive-keyring` cài key vào `/usr/share/keyrings/`.
- APT source sử dụng:

  ```text
  [signed-by=/usr/share/keyrings/draftback-archive.gpg] https://... stable main
  ```

- Workflow tạo `Packages`/`Release` bằng `apt-ftparchive` hoặc `reprepro`/`aptly`, sau đó deploy.
