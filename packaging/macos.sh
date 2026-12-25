#!/bin/sh
# Builds "ISO Manager.app" for Intel and Apple processors and zips it as $1.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target"
    cargo build --release --locked --target "$target"
done

app="target/ISO Manager.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/iso-manager" target/*-apple-darwin/release/iso-manager

icons=target/icon.iconset
mkdir -p "$icons"
for size in 16 32 128 256; do
    sips -z $size $size packaging/icon.png --out "$icons/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) packaging/icon.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/icon.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>ISO Manager</string>
    <key>CFBundleIdentifier</key><string>io.github.jannickdev.iso-manager</string>
    <key>CFBundleExecutable</key><string>iso-manager</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSRemovableVolumesUsageDescription</key>
    <string>ISO Manager reads and updates the images on your USB drive.</string>
</dict>
</plist>
PLIST
# No Apple certificate: this only makes the bundle consistent, macOS still asks before the first start.
codesign --force --sign - "$app"
ditto -c -k --keepParent "$app" "$1"
