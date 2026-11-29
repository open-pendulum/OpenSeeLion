#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

if [ "$(uname -s)-$(uname -m)" != Darwin-arm64 ]; then
    printf '%s\n' 'This package must be built on Apple Silicon macOS.' >&2
    exit 1
fi

version=$(awk -F '"' '/^version = "/ { print $2; exit }' src-tauri/Cargo.toml)
case "${1-}" in
    '') version="$version.$(date -u +%Y%m%d%H%M%S)" ;;
    --release) ;;
    *) printf '%s\n' 'Usage: ./scripts/package-macos.sh [--release]' >&2; exit 2 ;;
esac

OPENSEELION_BUILD_VERSION="$version" npm run tauri build -- -- --locked

bundle="$(pwd)/src-tauri/target/release/bundle"
destination="$bundle/dmg/OpenSeeLion_${version}_aarch64.dmg"
if [ -e "$destination" ]; then
    printf 'Package already exists at %s\n' "$destination" >&2
    exit 1
fi
codesign --force --sign - "$bundle/macos/OpenSeeLion.app"
codesign --verify --deep --strict "$bundle/macos/OpenSeeLion.app"
mkdir -p "$bundle/dmg"
stage=$(mktemp -d "${TMPDIR:-/tmp}/openseelion-dmg.XXXXXXXX")
ditto "$bundle/macos/OpenSeeLion.app" "$stage/OpenSeeLion.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname OpenSeeLion -srcfolder "$stage" -format UDZO "$destination"
printf '%s\n' "$destination"
