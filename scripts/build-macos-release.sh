#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${1:-0.1.0}"
ARCH="$(uname -m)"
SIGN_IDENTITY="${DRAFTBACK_SIGN_IDENTITY:--}"

DIST_DIR="$ROOT_DIR/dist"
APP_BUNDLE="$DIST_DIR/Draftback.app"
DMG_NAME="Draftback-v${VERSION}-macos-${ARCH}.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
BG_PNG="$DIST_DIR/.dmg-bg.png"
VENV_DIR="$DIST_DIR/.dmg-venv"
MOUNT_DIR="/Volumes/Draftback"

echo "==> Building draftback-ffi (release)..."
cargo build --release -p draftback-ffi --manifest-path "$ROOT_DIR/Cargo.toml"

echo "==> Building Draftback (Swift release)..."
(cd "$ROOT_DIR/apps/macos-swift" && swift build -c release)

BIN_PATH="$ROOT_DIR/apps/macos-swift/.build/release/Draftback"
if [[ ! -x "$BIN_PATH" ]]; then
    echo "error: release binary not found at $BIN_PATH" >&2
    exit 1
fi

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE" "$DMG_PATH" "${DMG_PATH}.sha256" "$BG_PNG"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/Draftback"
cp "$ROOT_DIR/crates/app/icons/icon.icns" "$APP_BUNDLE/Contents/Resources/icon.icns"
cp "$ROOT_DIR/crates/app/icons/128x128@2x.png" "$APP_BUNDLE/Contents/Resources/128x128@2x.png"
cp "$ROOT_DIR/crates/app/icons/tray-active.png" "$APP_BUNDLE/Contents/Resources/tray-active.png"
cp "$ROOT_DIR/crates/app/icons/tray-paused.png" "$APP_BUNDLE/Contents/Resources/tray-paused.png"

cat > "$APP_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Draftback</string>
    <key>CFBundleDisplayName</key>
    <string>Draftback</string>
    <key>CFBundleIdentifier</key>
    <string>com.draftback.app</string>
    <key>CFBundleExecutable</key>
    <string>Draftback</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleIconFile</key>
    <string>icon</string>
    <key>LSMinimumSystemVersion</key>
    <string>26.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "==> Codesigning ($SIGN_IDENTITY)..."
codesign --force --deep --sign "$SIGN_IDENTITY" "$APP_BUNDLE"

echo "==> Ensuring dmgbuild venv..."
if [[ ! -x "$VENV_DIR/bin/dmgbuild" ]]; then
    python3 -m venv "$VENV_DIR"
    "$VENV_DIR/bin/pip" install --quiet --upgrade pip dmgbuild
fi

echo "==> Generating Retina DMG background..."
swift "$ROOT_DIR/scripts/generate-dmg-bg.swift" "$BG_PNG" "$VERSION"
sips -s dpiWidth 144 -s dpiHeight 144 "$BG_PNG" >/dev/null

echo "==> Building styled DMG via dmgbuild..."
if [[ -d "$MOUNT_DIR" ]]; then
    hdiutil detach "$MOUNT_DIR" -force >/dev/null 2>&1 || true
fi

"$VENV_DIR/bin/dmgbuild" \
    -s "$ROOT_DIR/scripts/dmgbuild-settings.py" \
    -D "app=$APP_BUNDLE" \
    -D "icon=$ROOT_DIR/crates/app/icons/icon.icns" \
    -D "background=$BG_PNG" \
    "Draftback" \
    "$DMG_PATH"

rm -f "$BG_PNG"

hdiutil verify "$DMG_PATH" >/dev/null
(cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
echo "==> Done:"
ls -lh "$DMG_PATH" "${DMG_PATH}.sha256"
