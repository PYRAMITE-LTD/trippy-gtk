#!/bin/sh
# Install the release build, by default to /usr/local. Run `cargo build --release` first, then
#
#   sudo ./install.sh [prefix]
#
# Only the helper is given the capability to open raw sockets.
set -eu
prefix=${1:-/usr/local}
cd "$(dirname "$0")"
for file in trippy-gtk trippy-gtk-helper; do
    [ -x "target/release/$file" ] || { echo "Run 'cargo build --release' first." >&2; exit 1; }
done
id=io.github.trippy_gtk.TrippyGtk
install -Dm755 target/release/trippy-gtk "$prefix/bin/trippy-gtk"
install -Dm755 target/release/trippy-gtk-helper "$prefix/libexec/trippy-gtk/trippy-gtk-helper"
install -Dm644 "data/$id.desktop" "$prefix/share/applications/$id.desktop"
install -Dm644 "data/$id.svg" "$prefix/share/icons/hicolor/scalable/apps/$id.svg"
setcap cap_net_raw=p "$prefix/libexec/trippy-gtk/trippy-gtk-helper"
echo "Installed to $prefix"
