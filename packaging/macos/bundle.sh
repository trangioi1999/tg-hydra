#!/bin/bash
# bundle.sh <folder with the built programs> <output folder>: makes "TG Hydra.app".
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
bin="$1"
app="$2/TG Hydra.app"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -1)"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/tg-hydra-app" "$bin/tg-hydra" "$app/Contents/MacOS/"
set="$(mktemp -d)/icon.iconset"
mkdir "$set"
for s in 16 32 128 256; do
  sips -z $s $s "$here/icon-1024.png" --out "$set/icon_${s}x${s}.png" > /dev/null
  sips -z $((s * 2)) $((s * 2)) "$here/icon-1024.png" --out "$set/icon_${s}x${s}@2x.png" > /dev/null
done
iconutil -c icns "$set" -o "$app/Contents/Resources/icon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>TG Hydra</string>
  <key>CFBundleDisplayName</key><string>TG Hydra</string>
  <key>CFBundleIdentifier</key><string>io.github.trangioi1999.tg-hydra</string>
  <key>CFBundleExecutable</key><string>tg-hydra-app</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
# Signed for this machine only; Apple's notarisation needs a developer account.
codesign --force --deep --sign - "$app"
