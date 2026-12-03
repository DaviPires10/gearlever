#!/usr/bin/env bash
#
# Build a Gear Lever AppImage.
#
# Requirements on the build host:
#   - meson, ninja, gettext, desktop-file-utils
#   - rustc and cargo
#   - GTK 4 and libadwaita 1.6+ development files
#   - appimagetool in PATH
#
# The resulting AppImage bundles the Gear Lever Rust binary and its data files.
# GTK and libadwaita are provided by the host, which keeps the image small.
#
# Usage:
#   build-aux/build-appimage.sh
#
# Environment variables:
#   BUILD_DIR  Meson build directory (default: <repo>/builddir)
#   APPDIR     Staging AppDir (default: <BUILD_DIR>/GearLever.AppDir)
#   DIST_DIR   Output directory (default: <repo>/dist)
#   ARCH       Target architecture (default: host architecture)

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_ID="it.mijorus.gearlever"
APP_NAME="gearlever"

for arg in "$@"; do
  case "$arg" in
    --no-deps)
      # Kept for backwards compatibility; there are no bundled dependencies.
      ;;
    -h|--help)
      sed -n '2,22p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) echo "Unknown argument: $arg" >&2; exit 2 ;;
  esac
done

VERSION="$(sed -n "s/^ *version: *'\([^']*\)'.*/\1/p" "$ROOT/meson.build" | head -n 1)"
if [ -z "$VERSION" ]; then
  echo "Unable to determine the project version from meson.build" >&2
  exit 1
fi

BUILD_DIR="${BUILD_DIR:-$ROOT/builddir}"
APPDIR="${APPDIR:-$BUILD_DIR/GearLever.AppDir}"
DIST_DIR="${DIST_DIR:-$ROOT/dist}"
ARCH="${ARCH:-$(uname -m)}"

for tool in meson ninja cargo appimagetool; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Missing required tool: $tool" >&2
    exit 1
  fi
done

echo "==> Building Gear Lever $VERSION ($ARCH)"

rm -rf "$APPDIR"
mkdir -p "$APPDIR"

if [ ! -f "$BUILD_DIR/build.ninja" ]; then
  meson setup "$BUILD_DIR" "$ROOT" --prefix=/usr --buildtype=release
fi
meson compile -C "$BUILD_DIR"
DESTDIR="$APPDIR" meson install -C "$BUILD_DIR" --no-rebuild

# AppImage entry point. The installed binary detects the mount point at
# runtime, so the AppDir can live anywhere.
install -Dm755 "$ROOT/build-aux/appimage/AppRun" "$APPDIR/AppRun"
install -Dm755 "$ROOT/build-aux/get_appimage_offset.sh" "$APPDIR/usr/bin/get_appimage_offset"

# Compile the GSettings schema shipped in the AppDir.
glib-compile-schemas "$APPDIR/usr/share/glib-2.0/schemas"

# AppImage metadata: the desktop entry and icon must live at the AppDir root.
install -Dm644 "$APPDIR/usr/share/applications/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
install -Dm644 "$APPDIR/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg" "$APPDIR/$APP_ID.svg"
ln -sfn "$APP_ID.svg" "$APPDIR/.DirIcon"

mkdir -p "$DIST_DIR"
OUTPUT="$DIST_DIR/${APP_NAME}-${VERSION}-${ARCH}.AppImage"

echo "==> Generating $OUTPUT"
ARCH="$ARCH" appimagetool --no-appstream "$APPDIR" "$OUTPUT"
chmod +x "$OUTPUT"

echo "==> Done: $OUTPUT"
"$OUTPUT" --help | head -n 5 || true
