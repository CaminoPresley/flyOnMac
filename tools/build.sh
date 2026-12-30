#!/bin/bash
# Builds the program for Apple Silicon and Intel, and puts these in run/:
# - flyOnMac: the Terminal version
# - flyOnMac.app: the same program, but it opens in its own window
# - flyOnMac.zip: the app, ready to download
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"

targets=(aarch64-apple-darwin x86_64-apple-darwin)
programs=()
for target in "${targets[@]}"; do
    cargo build --release --locked --manifest-path program/Cargo.toml --target "$target"
    programs+=("program/target/$target/release/fly-on-mac")
done
# Combine them into one program. macOS chooses the right one for each Mac.
lipo -create -output run/flyOnMac "${programs[@]}"
codesign --force --sign - run/flyOnMac

app="run/flyOnMac.app"
rm -rf "$app" run/flyOnMac.zip
mkdir -p "$app/Contents/MacOS"
cp program/Info.plist "$app/Contents/"
cp run/flyOnMac "$app/Contents/MacOS/"
# This signature doesn't say who made the app, but it covers the whole app.
# Without it, macOS can say a downloaded copy is damaged and refuse to open it.
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
# Zip files keep the app's permission to run. Browsers remove it from a plain
# program.
ditto -c -k --keepParent "$app" run/flyOnMac.zip

echo "Built run/flyOnMac, run/flyOnMac.app and run/flyOnMac.zip"
