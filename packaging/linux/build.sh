#!/bin/sh
# Builds the Linux release: dist/TX-RZ50-<version>-x86_64.AppImage and
# dist/TX-RZ50-<version>-x86_64-linux.tar.gz. Needs the build packages of the README
# and linuxdeploy (downloaded here when absent).
set -eu
cd "$(dirname "$0")/../.."
version=$(cargo metadata --format-version 1 --no-deps |
    python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="tx-rz50"))')
[ "${NO_BUILD:-}" ] || cargo build --release -p tx-rz50 -p rz50
mkdir -p dist
name="TX-RZ50-$version-x86_64"

# Archive: the same tree as an installation under /usr/local.
rm -rf "dist/$name-linux"
sh packaging/linux/install-tree.sh "dist/$name-linux"
cp README.md "dist/$name-linux/"
tar -C dist -czf "dist/$name-linux.tar.gz" "$name-linux"
rm -rf "dist/$name-linux"

# AppImage.
tools=${TMPDIR:-/tmp}/tx-rz50-tools
mkdir -p "$tools"
deploy="$tools/linuxdeploy-x86_64.AppImage"
if [ ! -x "$deploy" ]; then
    curl -fsSL -o "$deploy" \
        https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
    chmod +x "$deploy"
fi
appdir=$(mktemp -d)/AppDir
sh packaging/linux/install-tree.sh "$appdir/usr"
# No FUSE in containers and CI runners: the tool runs from its extracted copy.
APPIMAGE_EXTRACT_AND_RUN=1 LDAI_OUTPUT="dist/$name.AppImage" "$deploy" \
    --appdir "$appdir" \
    --desktop-file "$appdir/usr/share/applications/tx-rz50.desktop" \
    --icon-file assets/icon/png/256.png --icon-filename tx-rz50 \
    --output appimage
ls -l dist
