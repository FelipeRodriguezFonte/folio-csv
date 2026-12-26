#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
npm run bundle -- --target universal-apple-darwin --bundles app
mkdir -p release
app="release/Folio CSV.app"
rm -rf "$app" "release/Folio-CSV-macOS-universal.zip"
ditto "src-tauri/target/universal-apple-darwin/release/bundle/macos/Folio CSV.app" "$app"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
lipo -archs "$app/Contents/MacOS/folio-csv"
ditto -c -k --keepParent "$app" "release/Folio-CSV-macOS-universal.zip"
