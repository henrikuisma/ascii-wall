#!/usr/bin/env bash
set -euo pipefail

# Packages ASCIIWALL as a native macOS .app bundle (zero Terminal window, custom AppIcon.icns)
# and builds a drag-to-Applications .dmg image in dist/.
# Pass --install to also install into /Applications/ASCIIWALL.app.

export PATH="$HOME/.cargo/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
APP_BUNDLE="$DIST_DIR/ASCIIWALL.app"
DMG_PATH="$DIST_DIR/ASCIIWALL-macos.dmg"
ICONSET_DIR="$DIST_DIR/AppIcon.iconset"
ICON_PNG="$DIST_DIR/AppIcon-1024.png"

cd "$ROOT_DIR"

echo "==> Building optimized release binary..."
cargo build --release

echo "==> Creating ASCIIWALL.app + nested ASCIIWALLHelper.app bundle structure..."
rm -rf "$APP_BUNDLE" "$ICONSET_DIR" "$DMG_PATH"
HELPER_BUNDLE="$APP_BUNDLE/Contents/Helpers/ASCIIWALLHelper.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" \
         "$HELPER_BUNDLE/Contents/MacOS" "$ICONSET_DIR"

cp "$ROOT_DIR/target/release/ascii-wall" "$APP_BUNDLE/Contents/MacOS/ascii-wall"
chmod +x "$APP_BUNDLE/Contents/MacOS/ascii-wall"
cp "$ROOT_DIR/assets/Info.plist" "$APP_BUNDLE/Contents/Info.plist"

# Separate LSUIElement helper bundle (com.asciiwall.helper) so the background wallpaper daemon
# never collides with ASCIIWALL.app's Dock icon, pinned Dock state, or Raycast/Spotlight launching!
cp "$ROOT_DIR/target/release/ascii-wall" "$HELPER_BUNDLE/Contents/MacOS/ascii-wall-helper"
chmod +x "$HELPER_BUNDLE/Contents/MacOS/ascii-wall-helper"
cp "$ROOT_DIR/assets/HelperInfo.plist" "$HELPER_BUNDLE/Contents/Info.plist"

echo "==> Generating native macOS AppIcon.icns..."
"$APP_BUNDLE/Contents/MacOS/ascii-wall" --generate-icon "$ICON_PNG"

sips -z 16 16     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16.png"      >/dev/null
sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16@2x.png"   >/dev/null
sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32.png"      >/dev/null
sips -z 64 64     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32@2x.png"   >/dev/null
sips -z 128 128   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128.png"    >/dev/null
sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256.png"    >/dev/null
sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512.png"    >/dev/null
cp "$ICON_PNG"                      "$ICONSET_DIR/icon_512x512@2x.png"

iconutil -c icns "$ICONSET_DIR" -o "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET_DIR"

echo "==> Signing ASCIIWALLHelper.app and ASCIIWALL.app (ad-hoc local signature)..."
codesign --force --deep --sign - "$HELPER_BUNDLE"
codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

echo "==> Creating drag-to-Applications DMG..."
DMG_STAGE="$DIST_DIR/dmg_stage"
rm -rf "$DMG_STAGE"
mkdir -p "$DMG_STAGE"
cp -R "$APP_BUNDLE" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
hdiutil create -volname "ASCIIWALL" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null
rm -rf "$DMG_STAGE"

if [[ "${1:-}" == "--install" ]]; then
  echo "==> Installing to /Applications/ASCIIWALL.app..."
  rm -rf /Applications/ASCIIWALL.app
  cp -R "$APP_BUNDLE" /Applications/ASCIIWALL.app
  # Register immediately with macOS LaunchServices so Raycast & Spotlight find ASCIIWALL right away
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/ASCIIWALL.app || true
  echo "Installed: /Applications/ASCIIWALL.app"
fi

echo "==> Done!"
ls -lh "$DMG_PATH"
