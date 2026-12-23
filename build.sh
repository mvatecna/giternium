#!/bin/bash
# Fabrique build/Giternium.app. Avec --install, la copie aussi dans ~/Applications.
set -euo pipefail
cd "$(dirname "$0")"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release

app=build/Giternium.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/giternium "$app/Contents/MacOS/giternium"
cp LICENSE LICENSES.md "$app/Contents/Resources/"

icons=$(mktemp -d)/giternium.iconset
mkdir -p "$icons"
for size in 16 32 128 256 512; do
  sips -s format png -z $size $size assets/icon.png --out "$icons/icon_${size}x${size}.png" >/dev/null
  sips -s format png -z $((size * 2)) $((size * 2)) assets/icon.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/giternium.icns"
rm -rf "$(dirname "$icons")"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Giternium</string>
  <key>CFBundleDisplayName</key><string>Giternium</string>
  <key>CFBundleIdentifier</key><string>local.giternium</string>
  <key>CFBundleExecutable</key><string>giternium</string>
  <key>CFBundleIconFile</key><string>giternium</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>fr</string></array>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$app"
echo "→ $app"

if [ "${1:-}" = "--install" ]; then
  mkdir -p ~/Applications
  rm -rf ~/Applications/Giternium.app
  cp -R "$app" ~/Applications/
  echo "→ ~/Applications/Giternium.app"
fi
