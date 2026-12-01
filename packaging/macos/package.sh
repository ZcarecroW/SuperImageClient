#!/usr/bin/env bash
# Builds the macOS release files from binaries that are already built:
#   dist/superimage-<version>-macos-universal.dmg       SuperImage Studio.app + an /Applications link
#   dist/superimage-cli-<version>-macos-universal.zip   the CLI on its own
#
# Usage:  packaging/macos/package.sh <version>
#   Build both architectures first, with the same deployment target as Info.plist:
#     export MACOSX_DEPLOYMENT_TARGET=11.0
#     cargo build --release --locked --target aarch64-apple-darwin -p superimage -p superimage-cli
#     cargo build --release --locked --target x86_64-apple-darwin  -p superimage -p superimage-cli
#
# Signing: ad-hoc (`codesign -s -`), which Apple Silicon needs to run the code at all, unless
# MACOS_SIGN_IDENTITY names a Developer ID Application certificate in the keychain (then the
# hardened runtime and a timestamp are added; notarisation is a separate step not done here).
# Written for macOS's bash 3.2: no arrays, no ${var,,}.
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: $0 <version>" >&2; exit 2; }
version=$1
# CFBundleShortVersionString / CFBundleVersion allow digits and dots only: 1.3.0-rc.1 -> 1.3.0.
plist_version=${version%%[-+]*}
case "$plist_version" in
    "" | *[!0-9.]*) echo "version $version is not major.minor.patch[-pre]" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

app_name="SuperImage Studio"
target_dir=${CARGO_TARGET_DIR:-target}
icons=assets/app-icon
out=dist
work=target/packaging/macos
app="$work/$app_name.app"
identity=${MACOS_SIGN_IDENTITY:--}
if [ "$identity" = "-" ]; then
    sign_opts="--timestamp=none"
else
    sign_opts="--timestamp --options runtime"
fi

sign() {
    # shellcheck disable=SC2086 # sign_opts holds several flags on purpose
    codesign --force $sign_opts --sign "$identity" "$1"
}

rm -rf "$work"
mkdir -p "$work/universal" "$out"

# 1. Universal binaries.
for bin in superimage superimage-cli; do
    for triple in aarch64-apple-darwin x86_64-apple-darwin; do
        [ -x "$target_dir/$triple/release/$bin" ] || { echo "missing $target_dir/$triple/release/$bin" >&2; exit 1; }
    done
    lipo -create -output "$work/universal/$bin" \
        "$target_dir/aarch64-apple-darwin/release/$bin" \
        "$target_dir/x86_64-apple-darwin/release/$bin"
    lipo "$work/universal/$bin" -verify_arch arm64 x86_64
    for arch in arm64 x86_64; do
        echo "$bin $arch: $(vtool -arch "$arch" -show-build "$work/universal/$bin" | awk '/minos/ {print "minos", $2}')"
    done
done

# 2. Icon: iconutil wants exactly these names; the @2x of N is the 2N-pixel PNG.
iconset="$work/superimage.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    cp "$icons/superimage-$size.png" "$iconset/icon_${size}x${size}.png"
    cp "$icons/superimage-$((size * 2)).png" "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns -o "$work/superimage.icns" "$iconset"

# 3. The bundle. The CLI rides along in Contents/MacOS so one update replaces both, and an MCP
#    client can be pointed at "/Applications/SuperImage Studio.app/Contents/MacOS/superimage-cli".
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$work/universal/superimage" "$work/universal/superimage-cli" "$app/Contents/MacOS/"
cp "$work/superimage.icns" "$app/Contents/Resources/"
cp LICENSE "$app/Contents/Resources/LICENSE"
sed "s/@VERSION@/$plist_version/g" packaging/macos/Info.plist.in > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# 4. Sign inside out (nested code first, then the bundle, which seals Resources). No --deep.
sign "$app/Contents/MacOS/superimage-cli"
sign "$app"
codesign --verify --strict --verbose=2 "$app"

# 5. CLI zip: a folder with the signed universal CLI and the licence.
cli_stem="superimage-cli-$version-macos-universal"
mkdir -p "$work/$cli_stem"
cp "$work/universal/superimage-cli" "$work/$cli_stem/"
cp LICENSE "$work/$cli_stem/"
sign "$work/$cli_stem/superimage-cli"
ditto -c -k --keepParent "$work/$cli_stem" "$out/$cli_stem.zip"
echo "wrote $out/$cli_stem.zip"

# 6. DMG: the app plus a link to /Applications to drag it onto. hdiutil sometimes fails with
#    "Resource busy" on CI runners, hence the retries.
staging="$work/dmg"
mkdir -p "$staging"
ditto "$app" "$staging/$app_name.app"
ln -s /Applications "$staging/Applications"
dmg="$out/superimage-$version-macos-universal.dmg"
attempt=1
until hdiutil create -volname "$app_name" -srcfolder "$staging" -fs HFS+ -format UDZO -ov "$dmg"; do
    if [ "$attempt" -ge 4 ]; then echo "hdiutil create failed $attempt times" >&2; exit 1; fi
    echo "hdiutil create failed (attempt $attempt), retrying" >&2
    attempt=$((attempt + 1))
    sleep $((attempt * 5))
done
if [ "$identity" != "-" ]; then sign "$dmg"; fi
hdiutil verify "$dmg"
echo "wrote $dmg"
