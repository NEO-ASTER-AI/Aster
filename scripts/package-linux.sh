#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked -p aster-desktop
# AppRun 0.11.8 is cached as 0764. appimagetool requires all users to have execute access.
export XDG_CACHE_HOME="$PWD/target/cache"
arch=$(uname -m)
app_run="$XDG_CACHE_HOME/.cargo-packager/AppImage/AppRun-$arch"
if [ ! -f "$app_run" ]; then
  mkdir -p "$(dirname "$app_run")"
  curl -fsSL "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$arch" -o "$app_run.tmp"
  mv "$app_run.tmp" "$app_run"
fi
chmod 755 "$app_run"
cargo-packager --config Packager.toml --formats deb,pacman,appimage
