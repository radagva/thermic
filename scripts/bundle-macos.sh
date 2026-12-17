#!/usr/bin/env bash
# Build thermic.app.
#
#   scripts/bundle-macos.sh            # build target/release/thermic.app
#   scripts/bundle-macos.sh --install  # ...and copy it to /Applications
#
# The app opens a window, starting the background server if needed. Closing
# the window detaches; sessions keep running. The same binary serves as the
# CLI: target/release/thermic.app/Contents/MacOS/thermic.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$PWD
APP="$ROOT/target/release/thermic.app"
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)

echo "==> icon"
ICON_FULL="$ROOT/assets/icon-full.png"
ICON_PNG="$ROOT/assets/icon.png"
ICON_DOCK="$ROOT/assets/icon-dock.png"
if [[ ! -f "$ICON_PNG" || "$ICON_FULL" -nt "$ICON_PNG" || scripts/make-icon.py -nt "$ICON_PNG" ]]; then
  python3 scripts/make-icon.py "$ICON_PNG" --source "$ICON_FULL"
fi
if [[ ! -f "$ICON_DOCK" || "$ICON_PNG" -nt "$ICON_DOCK" ]]; then
  sips -z 256 256 "$ICON_PNG" --out "$ICON_DOCK" >/dev/null
fi

echo "==> building release binary"
cargo build --release

ICONSET=$(mktemp -d)/thermic.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$ICON_PNG" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done

echo "==> bundle"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/thermic "$APP/Contents/MacOS/thermic"

if xcrun --find actool >/dev/null 2>&1; then
  ICON_COMPOSER=$(mktemp -d)/thermic.icon
  mkdir -p "$ICON_COMPOSER/Assets"
  cp "$ICON_FULL" "$ICON_COMPOSER/Assets/icon.png"
  cat >"$ICON_COMPOSER/icon.json" <<'ICONJSON'
{
  "fill": {
    "linear-gradient": [
      "srgb:0.10980,0.11373,0.12157,1.00000",
      "srgb:0.07059,0.07451,0.07843,1.00000"
    ]
  },
  "groups": [
    {
      "layers": [
        {
          "image-name": "icon.png",
          "name": "icon"
        }
      ],
      "shadow": {
        "kind": "neutral",
        "opacity": 0.0
      },
      "translucency": {
        "enabled": false,
        "value": 0.0
      }
    }
  ],
  "supported-platforms": {
    "circles": ["watchOS"],
    "squares": "shared"
  }
}
ICONJSON
  xcrun actool "$ICON_COMPOSER" \
    --compile "$APP/Contents/Resources" \
    --app-icon thermic \
    --enable-on-demand-resources NO \
    --development-region en \
    --target-device mac \
    --platform macosx \
    --minimum-deployment-target 11.0 \
    --output-partial-info-plist "$(dirname "$ICON_COMPOSER")/partial.plist" >/dev/null
else
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/thermic.icns"
fi

cat >"$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>               <string>thermic</string>
  <key>CFBundleDisplayName</key>        <string>thermic</string>
  <key>CFBundleIdentifier</key>         <string>dev.thermic</string>
  <key>CFBundleExecutable</key>         <string>thermic</string>
  <key>CFBundleIconFile</key>           <string>thermic</string>
  <key>CFBundleIconName</key>           <string>thermic</string>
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
  DEST=/Applications/thermic.app
  echo "==> installing to $DEST"
  rm -rf "$DEST"
  cp -R "$APP" "$DEST"
  # Refresh Launch Services so Spotlight/Dock pick up the icon.
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST" || true
  echo "installed. Open it with Spotlight (thermic) or: open -a thermic"
  if "$DEST/Contents/MacOS/thermic" ls 2>/dev/null | grep -qv "^no server running"; then
    echo "note: a server from the previous build is still running your sessions."
    echo "      run 'thermic kill-server' (layout is saved and restored) to use the new build."
  fi
fi
