# Kế hoạch hỗ trợ Linux (Ubuntu/Debian)

> **Trạng thái: M0–M5 đã triển khai; M6 tài liệu và xác minh VM cơ bản đã hoàn tất một phần.** `.deb`, desktop entry/app visibility, setup/service, CLI history/search/prune, capture/UI, hotkey, SQLCipher persistence qua Linux key-file fallback và Uninstall (cancel + success) đã được kiểm tra trên Ubuntu 26.04 arm64 desktop GNOME Wayland. Secret Service/keyring thật, privacy edge cases, pkexec auth thật, hiệu năng mục tiêu và ma trận distro/architecture vẫn còn mở.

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
  -> DraftStore (SQLCipher + FTS5; Secret Service/keyring, Linux local key-file fallback)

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
| `crates/linux-daemon` (`draftback-daemon`) | `main.rs` hỗ trợ `--ipc-probe`/`--ipc-quit`, `SingleInstanceGuard` qua flock tại `$XDG_RUNTIME_DIR/draftback/lock`, Tokio runtime, engine và `UnixIpcServer`. `engine.rs` dựa trên `win-daemon/src/engine.rs`, thay `WindowsCapture` bằng `LinuxCapture`; bỏ `UpdateChecker`/trả `ok_empty`; `SetOpenAtLogin` gọi `startup::set_autostart`; `SetElevatedMode` trả `ok_empty`. Linux dùng `vault.key` đã có trước; nếu chưa có thì thử keyring rồi tạo file fallback; chỉ khi không mở được encrypted store mới dùng in-memory fallback, giữ `store_error` để cảnh báo. Nếu DB đã tồn tại nhưng thiếu key thì trả lỗi, không tạo key mới/xóa DB. Capture worker adaptive 50/200/500 ms; Status và worker dùng chung `Arc<LinuxCapture>`. `startup.rs` quản lý `~/.config/autostart/draftback-tray.desktop` và kiểm tra `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`. |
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
- Trên Linux, `DraftStore::open_default()` ưu tiên `<data_dir>/vault.key` nếu file đã tồn tại; nếu chưa có thì thử Secret Service/keyring như trước. Khi keyring lỗi, Linux tạo/đọc `vault.key` (64 ký tự hex, mode `0600`, ghi atomic) trong data dir mode `0700`; `drafts.db` vẫn mã hóa SQLCipher. Khi mở thành công, `store_error=None`, status `store_ready=true` và UI không hiện banner “Vault unavailable”. Nếu DB đã tồn tại nhưng thiếu key thì trả lỗi, giữ nguyên DB và không tạo key thay thế. `delete_default_keychain_key()` cũng xóa `vault.key` trên Linux. Không log key.
- Đây là fallback tiện dụng nhưng kém bảo vệ hơn Secret Service: key nằm cạnh DB, cùng user có thể đọc file trong thư mục `0700`; file key mode `0600`. Không ghi plaintext DB hoặc key ra log. Nếu cả keyring lẫn fallback file không mở được, daemon vẫn có RAM-only fallback (key ngẫu nhiên chỉ tồn tại trong process), giữ `store_error`/warning; dữ liệu RAM mất khi daemon thoát. Store được khởi tạo lúc daemon start, không chờ onboarding. List/Search/Stats/Clear/Prune qua daemon IPC dùng store hiện tại; Linux CLI `history`/`search`/`prune` ưu tiên IPC khi daemon chạy.
- Worker capture và IPC `Status` dùng chung `Arc<LinuxCapture>`. AT-SPI sau khi đăng ký listener truy vấn focus hiện tại; lỗi connect/register được log. Linux capture API có snapshot chờ bounded khoảng 500 ms, được dùng bởi `draftback snapshot`.
- Evdev vẫn fail-closed: không bật capture toàn cục khi AT-SPI không xác định được focus; fallback chỉ cho phép khi AT-SPI hoạt động và context hiện tại không secure/denylist.
- UI sau onboarding chỉ hiển thị Drafts/Settings/About; onboarding là màn hình riêng trước đó. Toast OSD tự ẩn sau 3 giây, banner lỗi có wrap và Retry riêng; Danger Zone có Uninstall confirm. UI dùng `AdwHeaderBar`/menu Pause-Quit, wake IPC worker qua `MainContext::invoke`, debounce search 180 ms, giữ selection/không rebuild list nếu dữ liệu không đổi, và lưu numeric settings khi Enter/mất focus nếu giá trị đổi. Unit test UI hiện có 11 test.

Các tích hợp repo khác:

- `crates/cli/src/main.rs` chọn nhánh `#[cfg(target_os = "linux")]` và delegate Linux commands sang `crates/cli/src/linux.rs` cho status/prompt/snapshot/watch/setup/history/search/prune. History/search/prune ưu tiên daemon IPC (`ListDrafts`/`PruneNow`), sau đó fallback sang store trực tiếp nếu daemon không chạy. `history [N]`, `search <query> [--limit N]` và `--telex`/`--vni`/`--raw` được hỗ trợ. `crates/cli/Cargo.toml` dùng target dependencies cho `draftback-linux-daemon`, `draftback-platform-linux` và `draftback-desktop-ipc`.
- `crates/core/src/lib.rs`: thêm denylist Linux vào `PrivacyConfig::default()`: `org.keepassxc.KeePassXC`, `bitwarden`, `1password`, `org.gnome.seahorse.Application`, `keepass`.
- Linux storage: keyring được thử trước khi tạo key file mới; `vault.key` hiện có được tái sử dụng trước keyring. Key file là 64 hex, atomic, mode `0600` trong data dir `0700`; DB SQLCipher ở `drafts.db`. Đây là fallback local cùng-user, không tương đương keyring/Secret Service.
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
- Ưu tiên Secret Service/keyring để giữ key của encrypted DB. Trên Linux, nếu Secret Service lỗi, file `vault.key` (mode `0600`) trong data dir mode `0700` là fallback bền vững; đây là lựa chọn cùng-user, không có bảo vệ tương đương keyring. Nếu cả hai cách đều không mở được, daemon mới dùng in-memory store với key ngẫu nhiên chỉ trong process và báo `store_error`/warning RAM-only. Nếu có DB cũ nhưng thiếu key thì không tạo key thay thế. DB bền vững dùng SQLCipher; RAM drafts mất khi daemon thoát.

## 3. UI, CLI và cài đặt

### GTK baseline

Baseline là **GTK 4.6 / libadwaita 1.1**, tương ứng Ubuntu 22.04. Debian 12 có GTK 4.8/libadwaita 1.2; Ubuntu 24.04 có GTK 4.14/libadwaita 1.5. Không dùng API mới hơn baseline:

- Không dùng `AdwToolbarView` (1.4+), `AdwDialog` (1.5+) hoặc `AdwMessageDialog` (1.2+).
- Dùng `GtkHeaderBar`, `GtkWindow` và `GtkMessageDialog` modal.
- Onboarding 3 bước là màn hình riêng và không hiện tab switcher; sau khi hoàn tất, stack chính chỉ có Drafts/Settings/About. `--tab` được tôn trọng; `--tab onboarding` sau khi onboarding hoàn tất mở Drafts.
- Settings dùng `AdwPreferencesGroup`, `AdwActionRow`, `AdwComboRow` và `GtkSwitch`; About hiển thị version/link; Drafts có list/search/copy/delete. Toast là pill OSD tối tự ẩn sau 3 giây, không có Retry; banner lỗi riêng trong content có wrap và nút Retry, tự ẩn khi healthy.
- Danger Zone có **Uninstall Draftback** với confirm dialog. Luồng: chạy `pkexec apt-get purge -y draftback` trước; nếu cancel/lỗi thì không xoá gì và báo “Uninstall cancelled — nothing was removed” (đã test cancel: package/data/daemon/autostart còn nguyên). Chỉ khi purge thành công mới gửi IPC `UninstallApp` dọn data/vault.key/keychain/autostart, disable/dọn systemd user symlink, dừng tray, xoá `$XDG_RUNTIME_DIR/draftback`; `postrm` cũng quét symlink `draftback-daemon.service` trong home user. Đã test purge thành công với polkit rule tạm: package/data/autostart/symlink systemd user/runtime dir/process đều sạch (chỉ còn thư mục systemd user rỗng chuẩn). Khi daemon tắt/không chạy, UI hiện trang lỗi riêng thân thiện “Draftback daemon isn’t running” + hướng dẫn + Retry (không lộ socket path/os error).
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

`.github/workflows/linux-release.yml` cũng `workflow_dispatch`, nhận input version, dùng cùng runner/container/toolchain, cài `cargo-deb`, chạy `scripts/build-linux-release.sh`. Nếu tag `v<VERSION>` đã tồn tại, chỉ upload/clobber hai `.deb` và `SHA256SUMS`, không tạo tag lẻ hay thay title/body; nếu tag chưa tồn tại mới tạo GitHub Release.

Runner `ubuntu-22.04` đã deprecated; dùng container `ubuntu:22.04` trên runner 24.04/24.04-arm.

## Kết quả xác minh thực tế (2026-12-22)

Môi trường: Ubuntu 26.04 arm64 desktop, GNOME Wayland, Rust 1.100.1, build release local. Đây **không** phải xác minh trên Ubuntu 22.04, Debian 12/13 hoặc amd64.

- `scripts/build-linux-release.sh 0.1.0` thành công (exit 0), tạo `draftback_0.1.0-1_arm64.deb` khoảng 13 MB và `SHA256SUMS`. SHA-256 `d4f99486c5f35eb481194e7f71009d5453236e07259ce62eb3cfb840a2aa9000` thuộc artifact ở checkpoint đóng gói trước follow-up vault; hash artifact local mới chưa được ghi ở đây. `dpkg-deb -I/-c` xác nhận đủ bốn binary (`/usr/bin/draftback`, `draftback-daemon`, `draftback-tray`, `draftback-ui`), systemd user unit, udev rule `65-draftback-input.rules`, desktop entry, icon, docs; `Depends`/`Recommends` được sinh đúng.
- `.deb` cài và cài lại bằng apt thành công; `apt remove` xoá binary và udev rule. Gói local build trên Ubuntu 26.04 có yêu cầu `libc6 >= 2.38/2.39`, do đó chỉ dùng để kiểm thử VM này. Bản phát hành cần build trong container `ubuntu:22.04` theo workflow.
- Desktop entry đã cập nhật với `Exec`/`TryExec=/usr/bin/draftback-ui`, `StartupWMClass=com.draftback.Draftback` và keywords tìm kiếm; icon cài trong hicolor 64/128/256. `postinst` chạy `update-desktop-database` và `gtk-update-icon-cache` có guard. Trên GNOME, app xuất hiện ở Applications (All apps) và tìm kiếm Super → “Draftback”. Ubuntu Utilities là app folder cố định (gsettings `org.gnome.desktop.app-folders.folder:.../Utilities/apps`), vì vậy app bên thứ ba nằm ở Applications root/search, không phải Utilities.
- `draftback setup --autostart-tray`: các kiểm tra evdev (đọc được 1 keyboard node), session D-Bus, runtime dir, GNOME accessibility, Secret Service presence, AT-SPI, systemd user service và tray autostart đều báo thành công. Autostart desktop entry được tạo; `draftback-daemon.service` active/running. Udev `65-` đã được xác minh bằng tag `uaccess` và ACL `user:sonnh:rw-` trên `/dev/input/event1`.
- Persistent vault E2E pass trên GNOME: Secret Service API lỗi `ReadAlias("default")="/"` / `SS error: result not returned from SS API`, nên Linux dùng `<data_dir>/vault.key`; `draftback status` báo `store_ready: true` không có store warning/banner “Vault unavailable”. Data dir mode `0700`, key `vault.key` mode `0600`, `drafts.db` được tạo mode `0644` bên trong data dir `0700`; header hex `93 3e 5b 23 …`, không phải SQLite plaintext header `SQLite format 3`. Onboarding step 2 hiện “Encrypted Local Vault — Encrypted local vault is ready.”
- Capture + persistence E2E pass trên GNOME Text Editor: sau khi gõ ` tent vault test 98765`, `draftback history` hiện `#1 ... text=" tent vault test 98765"`; restart `draftback-daemon.service` vẫn giữ draft. `draftback search vault` tìm thấy nội dung; UI Drafts hiện `gnome-control-center · 22 B · tent vault…` cùng preview, không có banner lỗi. `draftback prune` và `draftback setup --autostart-tray` cũng pass. History/search/prune đã hoạt động qua IPC cả khi RAM-only trong lần xác minh trước đó.
- Keyring/Secret Service persistence chưa được kiểm chứng với collection `default` đã mở khóa: VM không có collection đó nên E2E trên Linux key-file fallback, không phải keyring. Fallback file và SQLCipher persistence qua daemon restart đã được xác minh.
- UI thực tế: trước onboarding chỉ có Welcome, không tab/switcher; Back disabled ở step 1, switch “Start tray at login” chỉ hiện ở step 3; Continue ×2 → Finish Setup vào UI chính chỉ có Drafts/Settings/About. `--tab settings` mở Settings; `--tab onboarding` khi onboarding đã xong về Drafts. Với key-file fallback, vault báo ready và không có banner lỗi; toast “Settings saved” là pill OSD tối tự ẩn, không có Retry. Danger Zone confirm “Uninstall Draftback?” hiển thị Cancel/Uninstall; đã kiểm tra cả Cancel (không mất gì) và Uninstall thành công với polkit rule tạm (sau đó đã gỡ rule test): package purged, data/vault.key/autostart/systemd wants symlink/runtime dir/process đều mất; chỉ còn thư mục `.config/systemd/user` rỗng. Trang lỗi “Draftback daemon isn’t running” + Retry hiện đúng khi daemon tắt; daemon bật lại → Retry vào onboarding. Banner lỗi/Retry style gọn, không còn raw error.
- Hotkey `Ctrl+Shift+D` đã được xác minh toàn cục trên VM: daemon chạy dưới systemd user env chỉ có DBus/XDG runtime (không `DISPLAY`/`WAYLAND_DISPLAY`) spawn `/usr/bin/draftback-ui --tab drafts`; UI mở đúng tab Drafts trong Wayland mặc định `wayland-0`, với ba tab Drafts/Settings/About.
- Secret Service có mặt trên bus nhưng API lỗi; keyring thật với collection `default`/unlock chưa xác minh. PasswordText/denylist privacy E2E và tray SNI trong phiên xác minh này chưa test (tray connected trong đợt trước). `accessibility: true` xác nhận trong status sau onboarding; chặn password/denylist vẫn là mục mở.
- Hotkey implementation: `KeystrokeEvent::OpenUiHotkey` spawn UI detached với stdio null; resolve binary cạnh daemon rồi PATH, throttle 500 ms và log warning khi spawn lỗi. Bốn unit test mới; không đổi systemd unit environment.
- RAM sau setup, release build, GNOME Wayland/software rendering: số liệu trước đợt code/UI cập nhật gần nhất là daemon PSS ~**22.2 MiB** idle (trước đó thấy ~**31.9 MiB** sau chạy lâu/hoạt động), tray ~**14.3 MiB**, UI ~**95.5 MiB**. Các số đều vượt mục tiêu tương ứng; **sau build mới chưa đo lại**, cần profile daemon và đo lại trên build hiện tại, tốt nhất cả máy thật/không software rendering.
- Sau khi gỡ package, xóa data dir rỗng, cài `.deb` cuối và chạy setup, `stat -c '%a %U:%G %n' ~/.local/share/draftback` trả **`700 sonnh:sonnh`**; quyền data dir `0700` đã xác minh thực tế. `settings.json`/`onboarding.json` mode `0664` bên trong directory `0700` được chấp nhận. Udev vẫn có `TAGS=:seat:power-switch:uaccess:` và `ID_INPUT_KEYBOARD=1`.

## Còn mở

- Xác minh Secret Service/keyring có collection `default` đã unlock, tạo DB SQLCipher bền vững và đọc lại draft. Linux fallback `vault.key` + persistence qua restart đã pass; vẫn cần kiểm tra trường hợp DB có sẵn nhưng thiếu key để xác nhận không ghi đè/mất dữ liệu.
- Xác minh PasswordText/denylist, tray SNI trong phiên hiện tại, và chạy đủ các thao tác RAM store khi cả keyring lẫn `vault.key` fallback đều không mở được.
- Kiểm tra hotkey xung đột với IME/desktop-environment shortcuts và trên Wayland compositor khác GNOME; pause/resume interaction cũng cần xác minh thêm.
- Uninstall thật đã test cả cancel và success (polkit rule tạm cho `apt-get` đã đưa vào VM để test, sau đó xoá). Leftover ban đầu (systemd wants symlink, runtime socket/lock) đã fix; sau lần test cuối các file/symlink/process/runtime đều mất. Trường hợp xấu: nếu user gỡ `apt purge` ngoài UI, data/autostart vẫn còn (không xoá home data từ postrm); UI uninstall mới dọn hết.
- Còn mở: Privacy/PasswordText/denylist E2E, Secret Service/keyring thật có collection `default`, hotkey xung đột IME/DE và compositor khác GNOME, password confirm khi user không có quyền polkit, đo lại RAM sau các fix và ma trận Ubuntu 22.04/Debian 12/13/amd64/X11/KDE.
- Chạy kiểm thử thật trên Ubuntu 22.04 với GTK 4.6/libadwaita 1.1, Ubuntu 24.04, Debian 12/13, amd64, GNOME/KDE và X11/Wayland như có thể. VM hiện tại dùng thư viện mới hơn; crate ghim feature `v4_6`/`v1_1` và `AdwSwitchRow` đã được thay, nhưng chưa xác nhận runtime trên baseline distro.
- Chạy CI/release thật trên GitHub (chưa push) và build amd64. APT repository thuộc phase 2, chưa triển khai.

## 5. Milestones

| Trạng thái | Milestone | Phạm vi | Tiêu chí hoàn thành |
| --- | --- | --- | --- |
| [x] | **M0 — Nền và tách IPC** | `draftback-desktop-ipc` (protocol, Unix transport); `win-ipc` re-export. | Unit tests pass; macOS workspace checks pass. |
| [x] | **M1 — platform-linux capture** | evdev + AT-SPI + x11rb; keycode mapper. | Linux unit tests pass; Linux VM `cargo check` pass. |
| [x] | **M2 — linux-daemon** | Engine, systemd unit, IPC server, `--ipc-probe`. | Linux tests/check pass; user service active đã xác minh trên Ubuntu 26.04 arm64 VM. |
| [x] | **M3 — CLI Linux và setup** | Linux CLI and `setup`. | Setup/autostart và history/search/prune E2E pass trên VM; ma trận distro/architecture còn mở. |
| [x] | **M4 — tray và UI GTK4** | Tray ksni; onboarding riêng, Settings/About/Drafts UI. | Onboarding, ba tab, Settings/toast, Cancel Uninstall, capture E2E và hotkey trên GNOME Wayland đã kiểm tra; Secret Service/keyring thật và uninstall thật còn mở. |
| [x] | **M5 — đóng gói và CI** | `linux-package`, build script, two workflows. | Arm64 `.deb` build/install/reinstall/remove xác minh trên Ubuntu 26.04; GitHub CI và distro/architecture matrix còn mở. |
| [x] | **M6 — tài liệu + xác minh VM cơ bản** | README, runbook, `.deb`, setup/service, tray/UI trên Ubuntu 26.04 arm64 GNOME Wayland. | Tài liệu và kiểm thử cơ bản hoàn tất một phần; các kết quả VM được ghi ở trên và trong `docs/log.md`. |
| [ ] | **M6 còn mở — E2E và ma trận hỗ trợ** | Privacy/keyring thật; hotkey conflict/compositor matrix; RAM; Ubuntu 22.04, Debian, amd64, X11/KDE. | Hoàn tất checklist `docs/testing.md`, build/CI GitHub và ghi kết quả. |

APT repository **không nằm trong M0–M6**; đây là phase 2 tương lai.

## 6. Rủi ro và cách xử lý

| Rủi ro | Cách xử lý dự kiến |
| --- | --- |
| AT-SPI tắt | `setup` bật `toolkit-accessibility` khi phù hợp; fallback tiêu đề X11 + evdev và cảnh báo. |
| Debian GNOME thiếu SNI host | Khai báo extension appindicator trong Recommends; nếu thiếu tray, người dùng vẫn có hotkey và CLI. |
| Secret Service chưa mở khóa | Linux dùng `vault.key` mode 0600 trong data dir 0700; đây là fallback cùng-user. Nếu fallback file cũng thất bại, dùng RAM-only + cảnh báo. |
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
5. **Privacy:** PasswordText/denylist bị chặn; DB mã hóa SQLCipher, key dùng Secret Service hoặc Linux fallback `vault.key` 0600 trong data dir 0700; socket 0600; không log key hoặc plaintext.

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
