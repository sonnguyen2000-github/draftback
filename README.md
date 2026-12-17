# draftback

> **100% offline, open-source desktop draft-recovery daemon & quick-search app written in Rust.**  
> Never lose an unsent message, form entry, comment, or terminal command again.

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/macOS-Supported-blue?logo=apple)](https://www.apple.com/macos/)
[![Storage](https://img.shields.io/badge/Storage-SQLCipher%20%2B%20FTS5-green)](https://www.zetetic.net/sqlcipher/)
[![Offline](https://img.shields.io/badge/Network-100%25%20Offline-brightgreen)](#privacy--security)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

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
  - `Draftback` idles in the macOS menu bar with **~15–17 MB RAM**, **0.0% CPU**, and **0 idle wakeups**. The SwiftUI Liquid Glass window (`DraftbackUI`) launches on demand via `Cmd+Shift+D` / menu bar click and exits completely on close (`Cmd+W` / `Esc`), returning UI memory immediately. Includes green/yellow status dot, Basic/Advanced toggle, `Open at login`, and dedicated **Settings** & **About** tabs.

---

## Architecture

```mermaid
flowchart LR
    Focus["Active App Focus<br/>(CGWindowList + AX)"] -->|"AXTextField / AXTextArea"| AX["AXValue Snapshot<br/>(Baseline-on-focus, 64 KiB cap)"]
    Focus -->|"Canvas / IDE / Terminal"| Tap["CGEventTap (kCGHIDEventTap)<br/>Filters synthetic IME & shortcuts"]
    AX --> Privacy{"PrivacyConfig<br/>Denylist + AXSecureTextField"}
    Tap --> Privacy
    Privacy -->|"Allowed"| Debounce["600ms Debounce / App Switch"]
    Debounce -->|"Decode Telex / VNI / Raw"| Store[("SQLCipher + FTS5<br/>Key in OS Keychain")]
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

---

## Build from Source

### Prerequisites
- macOS with Xcode Command Line Tools (`xcode-select --install`)
- Rust toolchain (`rustc` 1.89+ / `cargo`)

### 1. Run the Menu Bar App

```sh
cargo run --release -p draftback-app
```

- Press **`Cmd+Shift+D`** (or click the menu bar icon) to open Quick Search.
- Grant **Accessibility** and **Input Monitoring** permissions in *System Settings → Privacy & Security* when prompted.

> **Tip for local development:** Rebuilding an unsigned binary can reset macOS TCC permissions. Sign local dev builds with a stable self-signed certificate if you rebuild frequently.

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

---

## Privacy & Security

- **100% Offline**: No network permissions, no analytics, no external API calls.
- **Secure Fields Skipped**: `AXSecureTextField` (password inputs) are checked and skipped **before** reading `AXValue` or buffering keystrokes.
- **Bundle-ID Denylist**: Password managers (`1Password`, `Bitwarden`, `Keychain Access`) are blocked by default.
- **Encrypted at Rest**: All drafts are encrypted on disk with SQLCipher (`AES-256`) using a randomly generated key stored in your OS Keychain (`com.draftback.daemon`).

---

## Workspace Layout

| Crate | Path | Responsibility |
| --- | --- | --- |
| `draftback-core` | [`crates/core`](crates/core) | Domain types, `PrivacyConfig`, `DraftDebouncer`, `vi` Telex/VNI decoder, `DraftStore` (SQLCipher + FTS5) |
| `draftback-macos` | [`crates/platform-macos`](crates/platform-macos) | macOS `AXUIElement` capture, `CGWindowList` focus resolution, `CGEventTap`, app icons |
| `draftback-cli` | [`crates/cli`](crates/cli) | Headless CLI (`status`, `prompt`, `snapshot`, `watch`, `history`, `search`, `prune`) |
| `draftback-app` | [`crates/app`](crates/app) | Tauri v2 menu bar daemon, Lazy WebView quick-search UI, global shortcut, Settings tab |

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
- [x] Tauri v2 menu bar app, Lazy WebView, app icons, Basic/Advanced & Settings tabs
- [ ] Pre-built signed `.dmg` / Homebrew Cask distribution
- [ ] Windows backend (`UIAutomation` + `SetWindowsHookEx`)
- [ ] Linux backend (`AT-SPI2` / `evdev`)

---

## License

MIT — see [Cargo.toml](Cargo.toml).
