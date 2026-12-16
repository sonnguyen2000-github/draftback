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
RW_DMG="$DIST_DIR/.Draftback-rw.dmg"
STAGE_DIR="$DIST_DIR/.dmg-stage"
BG_PNG="$DIST_DIR/.dmg-bg.png"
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
rm -rf "$APP_BUNDLE" "$STAGE_DIR" "$RW_DMG" "$DMG_PATH" "${DMG_PATH}.sha256" "$BG_PNG"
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

echo "==> Creating styled DMG..."
if [[ -d "$MOUNT_DIR" ]]; then
    hdiutil detach "$MOUNT_DIR" -force >/dev/null 2>&1 || true
fi

mkdir -p "$STAGE_DIR"
cp -R "$APP_BUNDLE" "$STAGE_DIR/Draftback.app"
ln -s /Applications "$STAGE_DIR/Applications"
cp "$ROOT_DIR/crates/app/icons/icon.icns" "$STAGE_DIR/.VolumeIcon.icns"
if command -v SetFile >/dev/null 2>&1; then
    SetFile -a C "$STAGE_DIR" || true
fi

hdiutil create \
    -volname "Draftback" \
    -srcfolder "$STAGE_DIR" \
    -fs HFS+ \
    -ov \
    -format UDRW \
    "$RW_DMG"

hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG" >/dev/null

osascript <<'OSA'
tell application "Finder"
    tell disk "Draftback"
        open
        delay 1
        set current view of container window to icon view
        set toolbar visible of container window to false
        set statusbar visible of container window to false
        try
            set pathbar visible of container window to false
        end try
        set the bounds of container window to {200, 140, 860, 500}
        delay 0.5
        set viewOptions to the icon view options of container window
        set arrangement of viewOptions to not arranged
        set icon size of viewOptions to 128
        set text size of viewOptions to 14
        set position of item "Draftback.app" of container window to {195, 175}
        set position of item "Applications" of container window to {465, 175}
        close
        open
        update without registering applications
        delay 2
        close
    end tell
end tell
OSA

sync
hdiutil detach "$MOUNT_DIR" >/dev/null

hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -ov -o "$DMG_PATH"
rm -rf "$STAGE_DIR" "$RW_DMG" "$BG_PNG"

hdiutil verify "$DMG_PATH" >/dev/null
(cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
echo "==> Done:"
ls -lh "$DMG_PATH" "${DMG_PATH}.sha256"
