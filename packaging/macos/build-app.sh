#!/bin/sh
# Builds Cheese.app and Cheese-<version>-macos-<arch>.zip, and installs the app
# into ~/Apps, replacing the copy from the previous build.
#
# The finished zip is also copied into ./release, replacing older ones there.
# Nothing else is written into the project folder: Cargo builds into its own
# target directory, and the bundle and zip are made in ~/Library/Caches/cheese.
#
#   sh packaging/macos/build-app.sh               build and install
#   NO_INSTALL=1 sh packaging/macos/build-app.sh  build only
#
# Needs rsvg-convert (`brew install librsvg`) to draw the icon. The app is
# built for the Mac it is built on, signed ad hoc and not notarized.
set -e
cd "$(dirname "$0")/../.."

command -v rsvg-convert >/dev/null || { echo "rsvg-convert is missing: brew install librsvg" >&2; exit 1; }
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$VERSION" ] || { echo "No version in Cargo.toml" >&2; exit 1; }
HOST=$(rustc -vV | sed -n 's/^host: //p')
case "$HOST" in
  aarch64-apple-darwin) ARCH=arm64 ;;
  x86_64-apple-darwin) ARCH=x86_64 ;;
  *) echo "This script runs on a Mac, not $HOST" >&2; exit 1 ;;
esac
export MACOSX_DEPLOYMENT_TARGET=11.0
# Panic messages hold source paths; keep the builder's home folder out of them.
RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=cargo --remap-path-prefix=$PWD=cheese --remap-path-prefix=$HOME=home"
export RUSTFLAGS
cargo build --release -p cheese --target "$HOST"
TARGET_DIR=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')

WORK="$HOME/Library/Caches/cheese"
STAGE="$WORK/stage"
APP="$STAGE/Cheese.app"
rm -rf "$STAGE"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 755 "$TARGET_DIR/$HOST/release/cheese" "$APP/Contents/MacOS/cheese"

# The icon, with the margin macOS leaves around app icons.
ICONSET="$WORK/cheese-mouse.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
icon() {
  rsvg-convert --page-width "$1" --page-height "$1" --width $(($1 * 13 / 16)) \
    --height $(($1 * 13 / 16)) --left $(($1 * 3 / 32)) --top $(($1 * 3 / 32)) \
    packaging/linux/cheese-mouse.svg -o "$ICONSET/$2.png"
}
for size in 16 32 128 256 512; do
  icon "$size" "icon_${size}x${size}"
  icon "$((size * 2))" "icon_${size}x${size}@2x"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/cheese-mouse.icns"
rm -rf "$ICONSET"

# Licence notices travel with the binary: Cheese's own and every crate's.
cp LICENSE "$APP/Contents/Resources/LICENSE"
python3 -I packaging/third-party-licenses.py "$HOST" \
  "$APP/Contents/Resources/THIRD-PARTY-LICENSES.txt"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Cheese</string>
    <key>CFBundleDisplayName</key>
    <string>Cheese</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.jarekdudzinski.cheese</string>
    <key>CFBundleExecutable</key>
    <string>cheese</string>
    <key>CFBundleIconFile</key>
    <string>cheese-mouse</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>
    <string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null
codesign --force --sign - "$APP"

OUT="$WORK/Cheese-$VERSION-macos-$ARCH.zip"
rm -f "$OUT"
# ditto keeps the bundle and its signature intact; extended attributes of this
# Mac are left out.
ditto -c -k --norsrc --noextattr --keepParent "$APP" "$OUT"
echo "Built $OUT"
mkdir -p release
rm -f release/Cheese-*-macos-"$ARCH".zip
cp "$OUT" release/
echo "Copied to release/$(basename "$OUT")"

if [ -z "$NO_INSTALL" ]; then
  APPS="${INSTALL_DIR:-$HOME/Apps}"
  mkdir -p "$APPS"
  rm -rf "$APPS/Cheese.app"
  mv "$APP" "$APPS/Cheese.app"
  echo "Installed $APPS/Cheese.app"
fi
rm -rf "$STAGE"
