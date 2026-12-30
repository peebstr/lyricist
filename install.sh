#!/bin/sh
set -e
cd "$(dirname "$0")"
cargo build --release
lib=~/.local/lib/lyricist
# ONNX Runtime looks for the Dawn library beside the program; install follows cargo's link to the real file.
install -Dm755 target/release/lyricist "$lib/lyricist"
install -Dm755 target/release/libwebgpu_dawn.so "$lib/libwebgpu_dawn.so"
mkdir -p ~/.local/bin
ln -sf "$lib/lyricist" ~/.local/bin/lyricist
install -Dm644 local.lyricist.desktop ~/.local/share/applications/local.lyricist.desktop
# Launchers started by Hyprland do not have ~/.local/bin in their PATH.
sed -i "s#^Exec=lyricist#Exec=$lib/lyricist#" ~/.local/share/applications/local.lyricist.desktop
install -Dm644 local.lyricist.svg ~/.local/share/icons/hicolor/scalable/apps/local.lyricist.svg
update-desktop-database -q ~/.local/share/applications
