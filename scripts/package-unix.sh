#!/bin/sh
# Builds Cairn on macOS or Linux and assembles it in ./dist:
#   Linux: dist/cairn-<version>-linux-<arch>.tar.gz  (run ./install.sh inside)
#   macOS: dist/Cairn-<version>-macos-<arch>.zip     (Cairn.app)
# Linux needs: gcc, pkg-config, libfontconfig1-dev (Debian/Ubuntu names).
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
cargo build --release -j 2 --bin cairn
mkdir -p dist
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

if [ "$(uname -s)" = Darwin ]; then
  app="$stage/Cairn.app/Contents"
  mkdir -p "$app/MacOS" "$app/Resources"
  cp target/release/cairn "$app/MacOS/"
  sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Info.plist"
  cp README.md LICENSES.md "$app/Resources/"
  # cairn.icns from the PNG, with the tools every Mac has
  set="$stage/cairn.iconset"; mkdir "$set"
  for s in 16 32 128 256 512; do
    sips -z $s $s assets/cairn-256.png --out "$set/icon_${s}x${s}.png" >/dev/null
    sips -z $((s * 2)) $((s * 2)) assets/cairn-256.png --out "$set/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$set" -o "$app/Resources/cairn.icns"
  # Ad-hoc signature: enough to run on this Mac, not a notarised release.
  codesign --force --deep --sign - "$stage/Cairn.app" || true
  out="$PWD/dist/Cairn-$version-macos-$arch.zip"
  rm -f "$out"
  (cd "$stage" && ditto -c -k --keepParent Cairn.app "$out")
else
  dir="$stage/cairn-$version"
  mkdir -p "$dir"
  cp target/release/cairn README.md LICENSES.md packaging/linux/cairn.desktop packaging/linux/install.sh "$dir/"
  cp assets/cairn-256.png "$dir/cairn.png"
  cp ui/icons/cairn.svg "$dir/"
  out="dist/cairn-$version-linux-$arch.tar.gz"
  tar -czf "$out" -C "$stage" "cairn-$version"
fi
echo "Created $out"
