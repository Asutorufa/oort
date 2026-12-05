#!/usr/bin/env bash
# Wraps an `oort-server` binary (built with `--features embed-web,tray`) into `Oort.app`.
#
# Usage: packaging/macos/build-app.sh <oort-server binary> <output dir> [version]
#
# Runs on macOS or Linux (release builds cross-compile with cargo-zigbuild). It needs `python3`,
# and for the ad-hoc signature `codesign` (macOS) or `rcodesign` (apple-codesign, any OS).
# The bundle is not notarized.
set -euo pipefail

bin=${1:?usage: build-app.sh <oort-server binary> <output dir> [version]}
out=${2:?usage: build-app.sh <oort-server binary> <output dir> [version]}
here=$(cd "$(dirname "$0")" && pwd)
version=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -n 1)}

app="$out/Oort.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp "$bin" "$app/Contents/MacOS/oort-server"
chmod 755 "$app/Contents/MacOS/oort-server"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
python3 -I "$here/make-icns.py" "$app/Contents/Resources/Oort.icns"

if command -v plutil > /dev/null; then
  plutil -lint "$app/Contents/Info.plist" > /dev/null
fi

# Apple silicon refuses unsigned code: sign ad hoc (no identity).
if command -v codesign > /dev/null; then
  codesign --force --sign - --timestamp=none "$app"
elif command -v rcodesign > /dev/null; then
  rcodesign sign "$app"
else
  echo "error: neither codesign nor rcodesign is installed; Oort.app would not launch" >&2
  exit 1
fi
echo "Built: $app"
