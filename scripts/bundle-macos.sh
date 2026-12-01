#!/usr/bin/env bash
# Build rgvaterm.app.
#
#   scripts/bundle-macos.sh            # build target/release/rgvaterm.app
#   scripts/bundle-macos.sh --install  # ...and copy it to /Applications
#
# The app opens a window, starting the background server if needed. Closing
# the window detaches; sessions keep running. The same binary serves as the
# CLI: target/release/rgvaterm.app/Contents/MacOS/rgvaterm.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$PWD
APP="$ROOT/target/release/rgvaterm.app"
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)

echo "==> building release binary"
cargo build --release

echo "==> icon"
ICON_PNG="$ROOT/assets/icon.png"
if [[ ! -f "$ICON_PNG" || scripts/make-icon.py -nt "$ICON_PNG" ]]; then
  python3 scripts/make-icon.py "$ICON_PNG"
fi
ICONSET=$(mktemp -d)/rgvaterm.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done

echo "==> bundle"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/rgvaterm "$APP/Contents/MacOS/rgvaterm"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/rgvaterm.icns"

cat >"$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>               <string>rgvaterm</string>
  <key>CFBundleDisplayName</key>        <string>rgvaterm</string>
  <key>CFBundleIdentifier</key>         <string>dev.rgvaterm</string>
  <key>CFBundleExecutable</key>         <string>rgvaterm</string>
  <key>CFBundleIconFile</key>           <string>rgvaterm</string>
  <key>CFBundlePackageType</key>        <string>APPL</string>
  <key>CFBundleShortVersionString</key> <string>${VERSION}</string>
  <key>CFBundleVersion</key>            <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>     <string>11.0</string>
  <key>LSApplicationCategoryType</key>  <string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key>    <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key> <true/>
</dict>
</plist>
PLIST

echo "==> ad-hoc signing"
codesign --force --deep --sign - "$APP" >/dev/null
codesign --verify "$APP"

echo "built $APP"

if [[ "${1:-}" == "--install" ]]; then
  DEST=/Applications/rgvaterm.app
  echo "==> installing to $DEST"
  rm -rf "$DEST"
  cp -R "$APP" "$DEST"
  # Refresh Launch Services so Spotlight/Dock pick up the icon.
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST" || true
  echo "installed. Open it with Spotlight (rgvaterm) or: open -a rgvaterm"
  if "$DEST/Contents/MacOS/rgvaterm" ls 2>/dev/null | grep -q .; then
    echo "note: a server from the previous build is still running your sessions."
    echo "      run 'rgvaterm kill-server' (layout is saved and restored) to use the new build."
  fi
fi
