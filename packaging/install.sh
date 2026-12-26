#!/bin/sh
# Put a finished build in place: packaging/install.sh BUILD_FOLDER DESTINATION
set -eu
build=${1:?usage: packaging/install.sh BUILD_FOLDER DESTINATION}
dest=${2?usage: packaging/install.sh BUILD_FOLDER DESTINATION}
cd "$(dirname "$0")/.."
install -Dm755 "$build/wadi" "$dest/usr/bin/wadi"
install -Dm755 packaging/wadi-session "$dest/usr/bin/wadi-session"
# Login screens with a list of desktops show this one.
install -Dm644 packaging/wadi.desktop -t "$dest/usr/share/wayland-sessions"
# The compositor looks for its helpers in its own folder.
install -Dm755 "$build/wadi-nested" "$build/wadi-helper" "$build/wadi-panel" -t "$dest/usr/lib/wadi"
(cd share && find wadi -type f) | while read -r file; do
    install -Dm644 "share/$file" "$dest/usr/share/$file"
done
