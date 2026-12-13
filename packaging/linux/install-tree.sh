#!/bin/sh
# Lays out the installed files under $1 (a prefix such as AppDir/usr or $pkgdir/usr):
# the programs, the desktop entry, the hicolor icons and the licences.
# Run from the repository, after `cargo build --release -p tx-rz50 -p rz50`.
set -eu
prefix=$1
target=${CARGO_TARGET_DIR:-target}
install -Dm755 "$target/release/tx-rz50" "$prefix/bin/tx-rz50"
install -Dm755 "$target/release/rz50" "$prefix/bin/rz50"
install -Dm644 packaging/linux/tx-rz50.desktop "$prefix/share/applications/tx-rz50.desktop"
for size in 16 20 24 32 40 48 64 128 256 512; do
    install -Dm644 "assets/icon/png/$size.png" "$prefix/share/icons/hicolor/${size}x${size}/apps/tx-rz50.png"
done
install -Dm644 assets/icon/icon.svg "$prefix/share/icons/hicolor/scalable/apps/tx-rz50.svg"
for f in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md app/ui/fonts/OFL-Barlow.txt \
         app/ui/fonts/OFL-ShareTechMono.txt data/eiscp-commands.LICENSE; do
    install -Dm644 "$f" "$prefix/share/licenses/tx-rz50/$(basename "$f")"
done
