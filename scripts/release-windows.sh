#!/bin/bash
# Cross-compile the x64 portable build from macOS with LLVM-MinGW.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="${LLVM_MINGW:-$PWD/.build/mingw}/bin:$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-gcc
export CXX_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-g++
export AR_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-ar
npm run build
target=x86_64-pc-windows-gnullvm
cargo build --locked --manifest-path src-tauri/Cargo.toml --release --features custom-protocol --target "$target" --bin folio-csv --bin folio-cli
base=src-tauri/target/$target/release
dest="release/Folio CSV Windows"
rm -rf "$dest" "release/Folio-CSV-Windows-x64.zip"
mkdir -p "$dest"
cp "$base/folio-csv.exe" "$dest/Folio CSV.exe"
cp "$base/folio-cli.exe" "$dest/folio-cli.exe"
loader=$(find "$base/build" -path '*/out/x64/WebView2Loader.dll' -print -quit)
cp "$loader" "$dest/WebView2Loader.dll"
cp scripts/Windows.txt "$dest/LEEME.txt"
llvm-objdump -p "$dest/Folio CSV.exe" | grep 'DLL Name'
(cd release && zip -q -r -X Folio-CSV-Windows-x64.zip "Folio CSV Windows")
