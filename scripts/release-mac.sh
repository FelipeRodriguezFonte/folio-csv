#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --locked --manifest-path src-tauri/Cargo.toml --release --target aarch64-apple-darwin --bin folio-cli
cargo build --locked --manifest-path src-tauri/Cargo.toml --release --target x86_64-apple-darwin --bin folio-cli
mkdir -p src-tauri/target/universal-apple-darwin/release
lipo -create \
  src-tauri/target/aarch64-apple-darwin/release/folio-cli \
  src-tauri/target/x86_64-apple-darwin/release/folio-cli \
  -output src-tauri/target/universal-apple-darwin/release/folio-cli
npm run bundle -- --target universal-apple-darwin --bundles app
mkdir -p release
app="release/Folio CSV.app"
rm -rf "$app" "release/Folio-CSV-macOS-universal.zip"
ditto "src-tauri/target/universal-apple-darwin/release/bundle/macos/Folio CSV.app" "$app"
codesign --force --sign - "$app/Contents/MacOS/folio-cli"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
lipo -archs "$app/Contents/MacOS/folio-csv"
lipo -archs "$app/Contents/MacOS/folio-cli"
ditto -c -k --keepParent "$app" "release/Folio-CSV-macOS-universal.zip"
