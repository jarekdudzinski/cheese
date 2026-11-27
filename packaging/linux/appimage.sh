#!/bin/sh
# Builds Cheese-<version>-x86_64.AppImage and installs it into ~/Apps with a
# menu entry (cheese-mouse.desktop) and icon, replacing older Cheese builds.
#
# The finished AppImage is also copied into ./release, replacing older ones
# there. Nothing else is written into the project folder: Cargo builds into its
# own target directory (~/.cache/cargo-target here), and the AppDir and the
# appimagetool download live in ~/.cache/cheese.
#
#   sh packaging/linux/appimage.sh           build and install
#   NO_INSTALL=1 sh packaging/linux/appimage.sh   build only
#
# The AppImage runs on distributions with the same or a newer glibc than the
# build machine.
set -e
cd "$(dirname "$0")/../.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$VERSION" ] || { echo "No version in Cargo.toml" >&2; exit 1; }
# Panic messages hold source paths; keep the builder's home folder out of them.
RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$(pwd -P)=cheese --remap-path-prefix=$HOME=home"
export RUSTFLAGS
cargo build --release -p cheese
TARGET_DIR=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')

WORK="${XDG_CACHE_HOME:-$HOME/.cache}/cheese"
TOOL="$WORK/tools/appimagetool-1.9.1-x86_64.AppImage"
if [ ! -x "$TOOL" ]; then
  mkdir -p "$WORK/tools"
  curl -fL --proto =https -o "$TOOL.part" \
    https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
  chmod +x "$TOOL.part"
  mv "$TOOL.part" "$TOOL"
fi

DIR="$WORK/Cheese.AppDir"
rm -rf "$DIR"
mkdir -p "$DIR/usr/bin"
cp "$TARGET_DIR/release/cheese" "$DIR/usr/bin/cheese"
cp packaging/linux/cheese-mouse.svg "$DIR/cheese-mouse.svg"
cp packaging/linux/cheese-mouse.desktop "$DIR/cheese-mouse.desktop"
# Licence notices travel with the binary: Cheese's own and every crate's.
mkdir -p "$DIR/usr/share/doc/cheese"
cp LICENSE "$DIR/usr/share/doc/cheese/LICENSE"
python3 -I packaging/third-party-licenses.py x86_64-unknown-linux-gnu \
  "$DIR/usr/share/doc/cheese/THIRD-PARTY-LICENSES.txt"
cat > "$DIR/AppRun" <<'RUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/cheese" "$@"
RUN
chmod +x "$DIR/AppRun"
NAME="Cheese-$VERSION-x86_64.AppImage"
OUT="$WORK/$NAME"
ARCH=x86_64 "$TOOL" --no-appstream "$DIR" "$OUT" >/dev/null
rm -rf "$DIR"
echo "Built $OUT"

mkdir -p release
rm -f release/Cheese-*-x86_64.AppImage
cp "$OUT" "release/$NAME"
chmod +x "release/$NAME"
echo "Copied to release/$NAME"

[ -n "$NO_INSTALL" ] && exit 0

APPS="${INSTALL_DIR:-$HOME/Apps}"
DEST="$APPS/$NAME"
mkdir -p "$APPS"
cp "$OUT" "$DEST.new"
chmod +x "$DEST.new"
mv "$DEST.new" "$DEST"
# Older builds go, so no launcher can point at a stale version.
for old in "$APPS"/Cheese-*-x86_64.AppImage; do
  [ "$old" = "$DEST" ] || rm -f "$old"
done

ICONS="$HOME/.local/share/icons/hicolor/scalable/apps"
ENTRIES="$HOME/.local/share/applications"
mkdir -p "$ICONS" "$ENTRIES"
cp packaging/linux/cheese-mouse.svg "$ICONS/cheese-mouse.svg"
sed -e "s|^Exec=cheese|Exec=\"$DEST\"|" packaging/linux/cheese-mouse.desktop > "$ENTRIES/cheese-mouse.desktop"
desktop-file-validate "$ENTRIES/cheese-mouse.desktop" 2>/dev/null || true
update-desktop-database "$ENTRIES" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
echo "Installed $DEST with menu entry $ENTRIES/cheese-mouse.desktop"
