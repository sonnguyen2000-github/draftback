# draftback

> **Local-first, open-source desktop draft-recovery daemon & quick-search app (Rust core + native macOS SwiftUI/AppKit).**  
> Never lose an unsent message, form entry, comment, or terminal command again.

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/macOS-Supported-blue?logo=apple)](https://www.apple.com/macos/)
[![Windows](https://img.shields.io/badge/Windows-10%2F11%20(x64%20%26%20ARM64)-blue?logo=windows)](https://github.com/sonnguyen2000-github/draftback/releases/latest)
[![Storage](https://img.shields.io/badge/Storage-SQLCipher%20%2B%20FTS5-green)](https://www.zetetic.net/sqlcipher/)
[![Local](https://img.shields.io/badge/Drafts-100%25%20Local-brightgreen)](#privacy--security)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![PayPal](https://img.shields.io/badge/Donate-PayPal-00457C?logo=paypal&logoColor=white)](https://paypal.me/nsonnh)
[![Website](https://img.shields.io/badge/Website-GitHub%20Pages-2563eb?logo=githubpages&logoColor=white)](https://draftback.pages.dev/)

---

## Why `draftback`?

Browser tabs crash, web forms reset on session timeout, Slack/Discord/chat inputs vanish on accidental refresh, and terminal commands disappear before you hit Enter.

`draftback` quietly watches your active text inputs in the background, keeps each input burst in an **encrypted local SQLite + FTS5 database**, and lets you recover anything in milliseconds via **`Cmd+Shift+D`** — with **zero cloud sync, zero telemetry, and ~15 MB background RAM / 0.0% CPU**.

---

## Key Features

- **Hybrid Capture Engine (macOS)**
  - **Primary (`AXValue`)**: Reads native text fields/areas via macOS Accessibility API (`AXManualAccessibility` enabled automatically for Chromium & Electron apps).
  - **Fallback (`CGEventTap`)**: Automatically activates for apps that don't expose `AXValue` (Sublime Text, terminals, embedded `xterm.js`, custom canvases), filtering out synthetic IME events and configurable shortcut modifiers (`Cmd`, `Ctrl`, `Fn`, `Option`).
- **Offline Vietnamese IME Decoding (`Telex` / `VNI` / `Raw`)**
  - Captures physical keystrokes without interfering with EVKey/OpenKey/UniKey, and decodes Vietnamese offline using [`vi`](https://crates.io/crates/vi). Switch between `Telex`, `VNI`, and `Raw` views anytime.
- **Smart Noise Prevention**
  - **Baseline-on-focus**: Opening or scrolling through a file without editing stores **0 bytes**.
  - **Code Editor & Terminal Awareness**: IDEs (`VS Code`, `Cursor`, `Zed`, `Xcode`, `JetBrains`, `Sublime Text`) and terminals (`Terminal.app`, `iTerm2`, `Warp`, `Ghostty`, `Kitty`, `Termius`, embedded `xterm.js`) bypass `AXValue` so source files and stdout scrollback are never dumped.
  - **Session Upsert & Fast Save**: Saves within ~600ms of pausing while merging mid-sentence pauses in the same input into one cohesive draft.
- **Encrypted Local Storage & Budget Controls**
  - **SQLCipher + FTS5 (`unicode61`)** with a 256-bit key stored in the **macOS Keychain**.
  - Configurable **Retention TTL** (default 48h), **Disk Limit** (default 50 MB), **RAM/Cache Limit** (default 16 MB), and `BoundedIconCache` with automatic WAL checkpointing.
- **Lightweight 2-Process Native macOS App (SwiftUI Liquid Glass + AppKit Daemon)**
  - `Draftback` idles in the macOS menu bar with **~15–17 MB RAM**, **0.0% CPU**, and **0 idle wakeups**. Clicking the menu bar icon opens the menu only; choose **Open Draftback** (or press `Cmd+Shift+D`) to launch/focus the SwiftUI Liquid Glass window (`DraftbackUI`), which exits completely on close (`Cmd+W` / `Esc`). Includes green/yellow status dot, Basic/Advanced toggle, `Open at login`, **auto-update** (manual CTA + opt-in background auto-install toggle in Settings & Onboarding) with signed in-place updates, progress stages and installer cleanup, dedicated **Settings** & **About** tabs, and **Support Draftback** (PayPal + VietQR/PayPal QR) in About.
  - **Stable-signed & Keychain/TCC friendly**: releases are signed with a stable Apple Development identity so macOS Keychain ACL and Accessibility/Input Monitoring permissions persist across updates.

---

## Architecture

```mermaid
flowchart LR
    Focus["Active App Focus<br/>(CGWindowList + AX)"] -->|"AXTextField / AXTextArea"| AX["AXValue Snapshot<br/>(Baseline-on-focus, 64 KiB cap)"]
    Focus -->|"Canvas / IDE / Terminal"| Tap["CGEventTap (kCGHIDEventTap)<br/>Filters synthetic IME & shortcuts"]
    AX --> Privacy{"PrivacyConfig<br/>Denylist + AXSecureTextField"}
    Tap --> Privacy
    Privacy -->|"Allowed"| Debounce["600ms Debounce / App Switch"]
    Debounce -->|"Decode Telex / VNI / Raw"| Store[("SQLCipher + FTS5<br/>OS key store / Linux vault.key fallback")]
    Store --> UI["Native SwiftUI Quick Search<br/>(Cmd+Shift+D) & CLI"]
```

---

## Quick Start (macOS)

### Install via Homebrew (Recommended — Apple Silicon)

```sh
brew tap sonnguyen2000-github/tap
brew trust --cask sonnguyen2000-github/tap/draftback
brew install --cask draftback
```

> `brew trust` marks the third-party cask as trusted on modern Homebrew, and `postflight` automatically clears `com.apple.quarantine` after install so macOS Gatekeeper will not block launching `Draftback.app`. You only need to grant **Accessibility** and **Input Monitoring** in *System Settings → Privacy & Security* during onboarding.

Or download the `.dmg` manually from [GitHub Releases](https://github.com/sonnguyen2000-github/draftback/releases/latest).

> Updates can be installed from **Settings → Updates → Update Now**, from the menu bar **⤓ Update Available — vX.Y.Z** CTA, or automatically when **Auto-update in background** is enabled. Homebrew installs upgrade via `brew update-reset` + `brew upgrade --cask draftback`; DMG installs download and verify the release DMG before swapping the app and relaunching.

---

## Quick Start (Windows 10/11 — x64 & ARM64)

Download the latest installer (`Draftback-vX.Y.Z-windows-<arch>-setup.exe`) or portable ZIP from [GitHub Releases](https://github.com/sonnguyen2000-github/draftback/releases/latest):

- Installs per-user to `%LOCALAPPDATA%\Programs\Draftback` (no Administrator privileges required).
- `draftback-daemon.exe` idles in the System Tray (**~4 MB Private RAM**); press **`Ctrl+Shift+D`** or click the tray icon to open `draftback-ui.exe` (`iced` Pure Rust UI).
- Optional **Capture Administrator windows** mode in Settings configures an elevated Scheduled Task (`RL HIGHEST`, 1-time UAC).
- Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

---

## Linux (Ubuntu/Debian — amd64 & arm64)

Linux packages target Ubuntu 22.04/24.04 and Debian 12/13. The release workflow attaches the Linux `.deb` packages and combined `SHA256SUMS` to the shared version release; rerunning for an existing tag replaces assets without changing the release title/body. Until assets are published, build `draftback_<version>-1_<arch>.deb` locally using the instructions below. Packages are distributed through [GitHub Releases](https://github.com/sonnguyen2000-github/draftback/releases/latest):

```sh
sudo apt install ./draftback_*.deb
draftback setup
```

`draftback setup` checks GNOME AT-SPI accessibility, Secret Service availability, and evdev permissions, enables the `draftback-daemon` systemd user service, and can optionally configure tray autostart. The `65-draftback-input.rules` udev rule grants the logged-in user access with `uaccess`; Draftback does **not** add users to the `input` group. Draft data is stored in `~/.local/share/draftback`; the IPC socket is `$XDG_RUNTIME_DIR/draftback/ipc.sock`.

The installed desktop entry and icon make Draftback available in GNOME Applications and Super search (Ubuntu's Utilities folder is a fixed app list, so third-party apps appear at the Applications root/search). The Linux UI has a separate three-step onboarding screen, then Drafts / Settings / About tabs; temporary feedback uses auto-hiding toasts, and Settings includes a confirmed **Uninstall Draftback** action. The daemon initializes its store at startup, before onboarding, so capture can start immediately. Linux uses SQLCipher for `drafts.db`: it reuses an existing `vault.key`; if none exists, it tries Secret Service/keyring, then falls back to a local `vault.key` (64 hex characters, mode `0600`) in the data directory (mode `0700`). This allows persistent encrypted drafts without a keyring, but the same logged-in user can read both the key and database; this fallback is not equivalent to Secret Service protection. A RAM-only fallback remains for cases where the file-backed store also cannot open. While the daemon is running, `draftback history`, `search` and `prune` use daemon IPC; when it is stopped, they fall back to opening the store directly. `history [N]`, `search <query> [--limit N]`, and `--telex`/`--vni`/`--raw` are supported.

The initial Linux distribution is a `.deb`; an APT repository is planned for a later phase. Build/install/upgrade/setup/UI, app-grid visibility, AT-SPI capture, CLI history/search/prune, global `Ctrl+Shift+D`, and persistent SQLCipher storage via `vault.key` fallback have been verified on an Ubuntu 26.04 arm64 GNOME Wayland VM. The VM's Secret Service API failed, so use of a real unlocked keyring is **not yet verified**; with the local fallback, status has no Vault-unavailable warning and drafts survive daemon restart. Password/denylist blocking, actual uninstall, RAM after the latest changes, and Ubuntu 22.04/Debian/amd64 are **not yet verified**. Hotkey conflicts with IME/desktop shortcuts and non-GNOME Wayland compositors are also untested. See the [Linux testing runbook](docs/testing.md#linux-ubuntudebian-amd64--arm64) and [implementation notes](docs/linux-plan.md) for details. Build Linux with Rust **1.92 or newer**.

---

## Support Draftback

Draftback is free and open source. If it saves your unsaved text, consider buying me a coffee ☕

- **PayPal (international)**: [paypal.me/nsonnh](https://paypal.me/nsonnh)
- **VietQR — Techcombank (Vietnam)**: **NGUYEN HONG SON** · `1907 1652 4240 10`

| PayPal QR (international) | VietQR (Vietnam) |
| :---: | :---: |
| <img src="docs/assets/paypal-qr.png" alt="PayPal QR — paypal.me/nsonnh" width="200" /> | <img src="docs/assets/vietqr.png" alt="VietQR — NGUYEN HONG SON — Techcombank 1907 1652 4240 10" width="200" /> |
| Scan with camera or PayPal app | Scan with any Vietnamese bank app |

You can also open **About → Support Draftback** inside the app for the same PayPal button, VietQR code, and one-click account number copy.

---

## Build from Source

### Prerequisites
- macOS with Xcode Command Line Tools (`xcode-select --install`)
- Rust toolchain (`rustc` 1.89+ / `cargo`)
- Python 3 + `dmgbuild` (the release script creates a local venv automatically)

### 1. Build & Run the Native macOS App

```sh
# Build the Rust FFI static library + Swift binaries
cargo build --release -p draftback-ffi
(cd apps/macos-swift && swift build -c release)

# Run the daemon (opens the UI window with --open)
apps/macos-swift/.build/release/Draftback --open
```

Or build a signed `Draftback.app` + styled DMG (output in `dist/`):

```sh
./scripts/build-macos-release.sh 0.1.0
```

> The release script auto-detects the stable Apple Development signing identity (`DRAFTBACK_SIGN_IDENTITY` overrides it; ad-hoc fallback if no identity exists). Using a stable identity keeps Keychain ACL and Accessibility / Input Monitoring permissions across rebuilds and updates.
>
> Press **`Cmd+Shift+D`** or click the menu bar icon → **Open Draftback** to open the app window. Grant **Accessibility** and **Input Monitoring** permissions in *System Settings → Privacy & Security* during onboarding.

### 2. Run the CLI

```sh
# Check Accessibility & Input Monitoring permissions
cargo run -p draftback-cli -- status

# Watch and persist drafts in the terminal
cargo run -p draftback-cli -- watch --telex   # or --vni / --raw / --debug

# Browse recent drafts or search via FTS5
cargo run -p draftback-cli -- history 20
cargo run -p draftback-cli -- search "meeting"

# Manually prune expired or over-quota drafts
cargo run -p draftback-cli -- prune
```

### 3. Build for Linux

Linux builds require Rust **1.92 or newer** and these development packages:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libssl-dev libudev-dev
```

Build the Linux crates directly or use the release script to produce `.deb` packages:

```sh
cargo build --release -p draftback-platform-linux -p draftback-linux-daemon \
  -p draftback-cli -p draftback-linux-tray -p draftback-linux-ui
./scripts/build-linux-release.sh 0.1.0
```

The legacy Tauri prototype in `crates/app` is not used for Linux; it requires GTK3/WebKit dependencies.

---

## Privacy & Security

- **Local-first & Private**: Drafts, keystrokes, and metadata stay on your Mac. No analytics, no telemetry, no cloud accounts, and no draft data is ever sent anywhere.
- **Update check (only outbound request)**: Contacts GitHub Releases (`github.com/.../releases/latest` redirect, no API key) to check for new versions. Manual **Check for Updates** is explicit; background **auto-install/restart** is opt-in via the auto-update toggle in Settings and Onboarding.
- **Stable-signed updates**: Release builds are signed with a stable Apple Development identity so macOS Keychain ACL and Accessibility / Input Monitoring permissions persist across updates.
- **Secure Fields Skipped**: `AXSecureTextField` (password inputs) are checked and skipped **before** reading `AXValue` or buffering keystrokes.
- **Bundle-ID Denylist**: Password managers (`1Password`, `Bitwarden`, `Keychain Access`) are blocked by default.
- **Encrypted at Rest**: Drafts use SQLCipher (`AES-256`). Keys use the platform credential store where available; Linux can fall back to `~/.local/share/draftback/vault.key` (mode `0600` in a mode-`0700` directory), which is readable by the logged-in user and is not equivalent to a keyring.
- **Donations are opt-in**: PayPal/VietQR links in About and README open only when you click them; the app makes no request to PayPal or banking servers.

---

## Privacy Policy

Draftback is an **offline-first, zero-telemetry** desktop application:

- **No data collection or transmission**: Draftback does not collect, store remotely, or transmit any user text, keystrokes, window titles, analytics, crash reports, or personal information.
- **100% local encrypted storage**: Captured drafts remain on the device in an AES-256 SQLCipher database (`drafts.db`). Keys use macOS Keychain or Windows Credential Manager; Linux tries Secret Service/keyring and can fall back to `~/.local/share/draftback/vault.key` (mode `0600` in a mode-`0700` directory). The Linux file fallback is readable by the logged-in user and is not equivalent to Secret Service protection.
- **Strict input filtering**: Password fields (`AXSecureTextField` on macOS, `UIA IsPassword` on Windows) and password managers (`1Password`, `Bitwarden`, `KeePass`, `KeePassXC`, `Keychain Access`, `CredentialUIBroker`) are skipped before reading text or buffering keystrokes.
- **Optional update check**: The only outbound network request is checking `https://github.com/sonnguyen2000-github/draftback/releases/latest` for newer versions.

---

## Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- **Scope**: Applies to official Windows release binaries and installers (`draftback-daemon.exe`, `draftback-ui.exe`, `draftback.exe`, and `Draftback-v*-windows-*-setup.exe`).
- **Build & Provenance**: Signed Windows releases are built exclusively from tagged commits on `main` via the public GitHub Actions workflow [`.github/workflows/windows-release.yml`](.github/workflows/windows-release.yml).
- **Roles**:
  - **Committers & Reviewers**: Repository maintainers (`sonnguyen2000-github`).
  - **Approvers**: Project owner (`sonnguyen2000-github`).

---

## Workspace Layout

| Path | Responsibility |
| --- | --- |
| [`crates/core`](crates/core) | Domain types, `PrivacyConfig`, `DraftDebouncer`, `vi` Telex/VNI decoder, `DraftStore` (SQLCipher + FTS5), settings persistence |
| [`crates/platform-macos`](crates/platform-macos) | macOS `AXUIElement` capture, `CGWindowList` focus resolution, `CGEventTap`, app icons |
| [`crates/platform-windows`](crates/platform-windows) | Windows `IUIAutomation` capture, `WH_KEYBOARD_LL` fallback, `HKL`/IME detection |
| [`crates/win-ipc`](crates/win-ipc) | NDJSON IPC protocol & per-user Named Pipe transport (`\\.\pipe\draftback-<USER_SID>`) |
| [`crates/win-daemon`](crates/win-daemon) | Windows daemon (`draftback-daemon.exe`): System Tray, `Ctrl+Shift+D`, capture, Task Scheduler, updater |
| [`crates/win-ui`](crates/win-ui) | On-demand Pure Rust (`iced` + `tiny-skia`) Windows UI helper (`draftback-ui.exe`) |
| [`crates/ffi`](crates/ffi) | C-ABI static library (`draftback-ffi`) consumed by the native Swift daemon |
| [`crates/cli`](crates/cli) | Headless CLI (`status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`) |
| [`apps/macos-swift`](apps/macos-swift) | Current native macOS app: AppKit daemon (`DraftbackDaemon`) + on-demand SwiftUI helper (`DraftbackUI`), stable signing, auto-update, Support sheet |
| [`crates/app`](crates/app) | Legacy Tauri v2 menu bar prototype (kept for reference) |
| [`scripts/build-macos-release.sh`](scripts/build-macos-release.sh) | Signed `Draftback.app` + styled DMG + `.sha256` release builder |
| [`scripts/build-windows-release.ps1`](scripts/build-windows-release.ps1) | Windows NSIS `setup.exe` + `portable.zip` + `.sha256` release builder |

---

## Development & Testing

```sh
cargo check --workspace
cargo test --workspace
```

---

## Roadmap

- [x] macOS Accessibility capture (`AXValue` + `AXManualAccessibility`) & baseline-on-focus
- [x] Hardware `CGEventTap` fallback + offline Telex/VNI decoder
- [x] Encrypted SQLCipher + FTS5 storage + OS Keychain + TTL/disk/RAM limits
- [x] Native macOS 2-process app (AppKit daemon + SwiftUI Liquid Glass helper, 3-step onboarding, Settings/About, Support sheet)
- [x] Tauri v2 prototype (legacy) with Lazy WebView, app icons, Basic/Advanced & Settings tabs
- [x] Pre-built signed `.dmg` / Homebrew Cask distribution
- [x] Stable-signed auto-update (manual CTA + opt-in background auto-install with progress & cleanup)
- [x] PayPal + VietQR donation support (About sheet + README + GitHub FUNDING.yml)
- [x] Windows backend (`IUIAutomation` + `WH_KEYBOARD_LL`, 2-process Pure Rust daemon + `iced` UI, NSIS installer)
- [x] Linux backend and initial `.deb` packaging (Ubuntu 26.04 arm64 VM verified; supported distro/architecture matrix and desktop runtime checklist remain in progress).

### Linux

The Linux implementation uses a separate daemon, StatusNotifierItem tray, and native GTK4/libadwaita UI, with capture through evdev and AT-SPI2. Compilation and unit tests have been cross-checked on an Ubuntu arm64 VM; full interactive desktop testing and `.deb` install/upgrade verification are still pending. See the [implementation plan](docs/linux-plan.md) and [testing runbook](docs/testing.md#linux-ubuntudebian-amd64--arm64).

---

## License

MIT — see [Cargo.toml](Cargo.toml).
