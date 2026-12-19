#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_TRIPLE="${1:-}"
if [ -n "$TARGET_TRIPLE" ]; then
  BIN_DIR="$ROOT_DIR/target/$TARGET_TRIPLE/release"
else
  BIN_DIR="$ROOT_DIR/target/release"
fi

GUI_BIN="$BIN_DIR/parquetutils-gui"
CLI_BIN="$BIN_DIR/parquetutils-cli"
ICON_PNG="$ROOT_DIR/crates/parquetutils-gui/assets/app_icon.png"

if [ ! -f "$GUI_BIN" ] || [ ! -f "$CLI_BIN" ]; then
  echo "Release binaries not found in $BIN_DIR. Build with cargo build --release first." >&2
  exit 1
fi

STAGE_DIR="$(mktemp -d /tmp/parquetutils-dmg.XXXXXX)"
trap 'rm -rf "$STAGE_DIR"' EXIT

ICONSET_DIR="$STAGE_DIR/ParquetUtils.iconset"
mkdir -p "$ICONSET_DIR"
for sz in 16 32 128 256; do
  sips -s format png -z "$sz" "$sz" "$ICON_PNG" --out "$ICONSET_DIR/icon_${sz}x${sz}.png" >/dev/null
  sz2=$((sz * 2))
  sips -s format png -z "$sz2" "$sz2" "$ICON_PNG" --out "$ICONSET_DIR/icon_${sz}x${sz}@2x.png" >/dev/null
done
sips -s format png -z 512 512 "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512.png" >/dev/null
sips -s format png -z 1024 1024 "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512@2x.png" >/dev/null

ICNS_OUT="$STAGE_DIR/ParquetUtils.icns"
iconutil -c icns "$ICONSET_DIR" -o "$ICNS_OUT"

DIST_DIR="$ROOT_DIR/dist"
mkdir -p "$DIST_DIR"

DMG_ROOT="$STAGE_DIR/dmg"
APP_DIR="$DMG_ROOT/ParquetUtils.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$GUI_BIN" "$APP_DIR/Contents/MacOS/parquetutils-gui"
chmod +x "$APP_DIR/Contents/MacOS/parquetutils-gui"
cp "$ICNS_OUT" "$APP_DIR/Contents/Resources/ParquetUtils.icns"

cat > "$APP_DIR/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>ParquetUtils</string>
  <key>CFBundleDisplayName</key>
  <string>ParquetUtils</string>
  <key>CFBundleIdentifier</key>
  <string>com.parquetutils.app</string>
  <key>CFBundleVersion</key>
  <string>0.1.0</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleExecutable</key>
  <string>parquetutils-gui</string>
  <key>CFBundleIconFile</key>
  <string>ParquetUtils</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

cp "$CLI_BIN" "$DMG_ROOT/parquetutils-cli"
chmod +x "$DMG_ROOT/parquetutils-cli"
cp "$CLI_BIN" "$DIST_DIR/parquetutils-cli"
chmod +x "$DIST_DIR/parquetutils-cli"

# Ad-hoc sign so Apple Silicon Gatekeeper does not treat the bundle as damaged after download.
codesign --force --deep --sign - "$APP_DIR"
codesign --force --sign - "$DMG_ROOT/parquetutils-cli"

ln -s /Applications "$DMG_ROOT/Applications"

DMG_PATH="$DIST_DIR/ParquetUtils-macos-arm64.dmg"
rm -f "$DMG_PATH"
hdiutil create -volname "ParquetUtils" -srcfolder "$DMG_ROOT" -ov -format UDZO "$DMG_PATH" >/dev/null
echo "Created $DMG_PATH"
