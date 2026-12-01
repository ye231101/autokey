#!/usr/bin/env bash
# Builds a universal (Apple Silicon + Intel) macOS app: dist/AutoKey.app and
# dist/AutoKey_macos_v<version>.zip, e.g. AutoKey_macos_v1.0.0.zip (the single file to distribute;
# the version comes from Cargo.toml).
#
# Requirements: macOS with Xcode Command Line Tools and Rust (https://rustup.rs).
# Usage:        ./scripts/build-macos.sh
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f2)
target_dir=${CARGO_TARGET_DIR:-target}

rustup target add aarch64-apple-darwin x86_64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --target aarch64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=10.15 cargo build --release --target x86_64-apple-darwin

app=dist/AutoKey.app
zip=AutoKey_macos_v$version.zip
rm -rf "$app" "dist/$zip"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

lipo -create -output "$app/Contents/MacOS/AutoKey" \
    "$target_dir/aarch64-apple-darwin/release/autokey" \
    "$target_dir/x86_64-apple-darwin/release/autokey"
cp assets/AutoKey.icns "$app/Contents/Resources/AutoKey.icns"
sed "s/__VERSION__/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# Ad-hoc signature: required for Apple Silicon and keeps the Accessibility
# permission attached to the app bundle.
codesign --force --deep --sign - "$app"
codesign --verify --verbose "$app"

(cd dist && ditto -c -k --sequesterRsrc --keepParent AutoKey.app "$zip")
lipo -info "$app/Contents/MacOS/AutoKey"
ls -lh dist
