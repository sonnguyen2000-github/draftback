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
STAGE_DIR="$DIST_DIR/.dmg-stage"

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
rm -rf "$APP_BUNDLE" "$STAGE_DIR" "$DMG_PATH" "${DMG_PATH}.sha256"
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

echo "==> Creating $DMG_PATH..."
mkdir -p "$STAGE_DIR"
cp -R "$APP_BUNDLE" "$STAGE_DIR/Draftback.app"
ln -s /Applications "$STAGE_DIR/Applications"

hdiutil create \
    -volname "Draftback" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

rm -rf "$STAGE_DIR"

(cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
echo "==> Done:"
ls -lh "$DMG_PATH" "${DMG_PATH}.sha256"
