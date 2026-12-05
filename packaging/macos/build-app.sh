#!/usr/bin/env bash
# Wraps an `oort-server` binary (built with `--features embed-web,tray`) into `Oort.app`.
#
# Usage: packaging/macos/build-app.sh <oort-server binary> <output dir> [version]
#
# Needs macOS (`iconutil`, `codesign`). The bundle is ad-hoc signed, not notarized.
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

iconset=$(mktemp -d "${TMPDIR:-/tmp}/oort-icon.XXXXXX")/Oort.iconset
python3 -I "$here/make-iconset.py" "$iconset"
iconutil -c icns -o "$app/Contents/Resources/Oort.icns" "$iconset"
rm -rf "$(dirname "$iconset")"

plutil -lint "$app/Contents/Info.plist" > /dev/null
codesign --force --sign - --timestamp=none "$app"
echo "Built: $app"
