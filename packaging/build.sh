#!/bin/sh
# Build one release archive:  packaging/build.sh TARGET OUT_DIR
set -eu
T=$1; mkdir -p "$2"; OUT=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --locked --target "$T"
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
D=$TMP/foreshell; mkdir "$D"
cp "target/$T/release/foreshell" LICENSE README.md "$D/"
if [ "$T" = aarch64-apple-darwin ]; then # connects to Apple's model; needs the macOS 26 SDK
  swiftc -O -parse-as-library -suppress-warnings -target arm64-apple-macos26.0 apple/helper.swift -o "$D/foreshell-apple"
  strip -x "$D/foreshell-apple"
  codesign --force --sign - "$D/foreshell-apple"
fi
F=foreshell-$T.tar.gz
COPYFILE_DISABLE=1 tar -czf "$OUT/$F" -C "$TMP" foreshell
cd "$OUT"
if command -v sha256sum >/dev/null; then sha256sum "$F"; else shasum -a 256 "$F"; fi > "$F.sha256"
cat "$F.sha256"
