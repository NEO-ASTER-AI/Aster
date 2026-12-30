#!/usr/bin/env bash
# Build the ARM package on an Intel host separately from native ARM tests.
set -euo pipefail
test "$(uname -s)" = Darwin
test -f Packager.toml
export CARGO_BUILD_TARGET=aarch64-apple-darwin
export MACOSX_DEPLOYMENT_TARGET=13.0
out="$PWD/target/apple-silicon"
bin="$PWD/target/$CARGO_BUILD_TARGET/release"
mkdir -p "$out"
rustup target add "$CARGO_BUILD_TARGET"
cargo build --release --locked -p aster-desktop --target "$CARGO_BUILD_TARGET"
lipo "$bin/aster-desktop" -verify_arch arm64
# cargo-packager 0.11.8 parses --binaries-dir but does not apply it to an
# existing config. Otherwise the previous Intel build can land in this DMG.
cfg=$(python3 - "$bin" <<'PY'
import json, sys, tomllib
with open("Packager.toml", "rb") as f:
    config = tomllib.load(f)
config["binariesDir"] = sys.argv[1]
print(json.dumps(config))
PY
)
cargo packager --config "$cfg" --target "$CARGO_BUILD_TARGET" \
    --formats app,dmg --out-dir "$out"

apps=("$out"/*.app)
images=("$out"/*.dmg)
test "${#apps[@]}" -eq 1
test "${#images[@]}" -eq 1
app="${apps[0]}"
test -d "$app" && test -f "${images[0]}" || exit 1
info="$app/Contents/Info.plist"
executable=$(plutil -extract CFBundleExecutable raw -o - "$info")
test "$(plutil -extract CFBundleIdentifier raw -o - "$info")" = io.github.neo-aster-ai.aster
test "$(plutil -extract LSMinimumSystemVersion raw -o - "$info")" = 13.0
lipo -info "$app/Contents/MacOS/$executable"
lipo "$app/Contents/MacOS/$executable" -verify_arch arm64
cmp "$bin/aster-desktop" "$app/Contents/MacOS/$executable"
hdiutil verify "${images[0]}"
ditto -c -k --keepParent "$app" "$out/Aster-arm64.app.zip"
echo "Verified arm64 binary and application bundle, disk image and minimum system version"
