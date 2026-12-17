#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${1:-0.1.0}"
ARCH="$(uname -m)"
if [[ -n "${DRAFTBACK_SIGN_IDENTITY:-}" ]]; then
    SIGN_IDENTITY="$DRAFTBACK_SIGN_IDENTITY"
else
    # Prefer a stable signing identity so Keychain ACL trust and macOS TCC
    # permissions (Accessibility / Input Monitoring) survive app updates.
    SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
        | awk '/Apple Development: Nguyen Son \(65AU67SL5A\)/ {print $2; exit}')"
    if [[ -z "$SIGN_IDENTITY" ]]; then
        echo "warning: stable signing identity not found; falling back to ad-hoc" >&2
        SIGN_IDENTITY="-"
    fi
fi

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
UI_BIN_PATH="$ROOT_DIR/apps/macos-swift/.build/release/DraftbackUI"
if [[ ! -x "$BIN_PATH" || ! -x "$UI_BIN_PATH" ]]; then
    echo "error: release binaries not found at $BIN_PATH / $UI_BIN_PATH" >&2
    exit 1
fi

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE" "$DMG_PATH" "${DMG_PATH}.sha256" "$BG_PNG"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Helpers" "$APP_BUNDLE/Contents/Resources"

cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/Draftback"
cp "$ROOT_DIR/crates/app/icons/icon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
cp "$ROOT_DIR/crates/app/icons/128x128@2x.png" "$APP_BUNDLE/Contents/Resources/128x128@2x.png"
cp "$ROOT_DIR/crates/app/icons/tray-active.png" "$APP_BUNDLE/Contents/Resources/tray-active.png"
cp "$ROOT_DIR/crates/app/icons/tray-paused.png" "$APP_BUNDLE/Contents/Resources/tray-paused.png"

XCASSETS_DIR="$DIST_DIR/.Assets.xcassets"
ICONSET_DIR="$XCASSETS_DIR/AppIcon.appiconset"
TMP_ICONSET="$DIST_DIR/.tmp.iconset"
rm -rf "$XCASSETS_DIR" "$TMP_ICONSET" "$DIST_DIR/.icon-info.plist"
mkdir -p "$XCASSETS_DIR"
iconutil -c iconset "$ROOT_DIR/crates/app/icons/icon.icns" -o "$TMP_ICONSET"
mv "$TMP_ICONSET" "$ICONSET_DIR"
cat > "$XCASSETS_DIR/Contents.json" <<'JSON'
{ "info": { "author": "xcode", "version": 1 } }
JSON
cat > "$ICONSET_DIR/Contents.json" <<'JSON'
{
  "images": [
    { "filename": "icon_16x16.png", "idiom": "mac", "scale": "1x", "size": "16x16" },
    { "filename": "icon_16x16@2x.png", "idiom": "mac", "scale": "2x", "size": "16x16" },
    { "filename": "icon_32x32.png", "idiom": "mac", "scale": "1x", "size": "32x32" },
    { "filename": "icon_32x32@2x.png", "idiom": "mac", "scale": "2x", "size": "32x32" },
    { "filename": "icon_128x128.png", "idiom": "mac", "scale": "1x", "size": "128x128" },
    { "filename": "icon_128x128@2x.png", "idiom": "mac", "scale": "2x", "size": "128x128" },
    { "filename": "icon_256x256.png", "idiom": "mac", "scale": "1x", "size": "256x256" },
    { "filename": "icon_256x256@2x.png", "idiom": "mac", "scale": "2x", "size": "256x256" },
    { "filename": "icon_512x512.png", "idiom": "mac", "scale": "1x", "size": "512x512" },
    { "filename": "icon_512x512@2x.png", "idiom": "mac", "scale": "2x", "size": "512x512" }
  ],
  "info": { "author": "xcode", "version": 1 }
}
JSON
xcrun actool "$XCASSETS_DIR" \
    --compile "$APP_BUNDLE/Contents/Resources" \
    --platform macosx \
    --minimum-deployment-target 14.0 \
    --app-icon AppIcon \
    --output-partial-info-plist "$DIST_DIR/.icon-info.plist" >/dev/null
rm -rf "$XCASSETS_DIR" "$DIST_DIR/.icon-info.plist"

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
    <string>AppIcon</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
    <key>LSUIElement</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>26.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "==> Assembling DraftbackUI.app helper bundle..."
UI_BUNDLE="$APP_BUNDLE/Contents/Helpers/DraftbackUI.app"
mkdir -p "$UI_BUNDLE/Contents/MacOS" "$UI_BUNDLE/Contents/Resources"
cp "$UI_BIN_PATH" "$UI_BUNDLE/Contents/MacOS/DraftbackUI"
cp "$APP_BUNDLE/Contents/Resources/AppIcon.icns" "$UI_BUNDLE/Contents/Resources/AppIcon.icns"
cp "$APP_BUNDLE/Contents/Resources/Assets.car" "$UI_BUNDLE/Contents/Resources/Assets.car"
cp "$APP_BUNDLE/Contents/Resources/128x128@2x.png" "$UI_BUNDLE/Contents/Resources/128x128@2x.png"

cat > "$UI_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Draftback</string>
    <key>CFBundleDisplayName</key>
    <string>Draftback</string>
    <key>CFBundleIdentifier</key>
    <string>com.draftback.ui</string>
    <key>CFBundleExecutable</key>
    <string>DraftbackUI</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
    <key>LSUIElement</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>26.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "==> Codesigning ($SIGN_IDENTITY)..."
codesign --force --deep --sign "$SIGN_IDENTITY" "$UI_BUNDLE"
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
