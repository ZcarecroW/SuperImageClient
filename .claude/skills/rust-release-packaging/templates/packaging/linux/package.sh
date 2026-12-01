#!/usr/bin/env bash
# Builds the Linux release files from binaries that are already built:
#   dist/superimage-<version>-linux-<arch>.AppImage
#   dist/superimage-<version>-linux-<arch>.tar.gz
#   dist/superimage_<version>_<debarch>.deb        (skipped with --no-deb)
#
# Usage:  packaging/linux/package.sh <version> [--no-deb]
#   Build first: cargo build --release --locked -p superimage -p superimage-cli
#
# Tools: appimagetool (path in $APPIMAGETOOL, else on PATH; an extracted squashfs-root/AppRun
# works without FUSE), optional $APPIMAGE_RUNTIME (pinned type2 runtime file, else appimagetool
# downloads the latest one), file, desktop-file-validate, cargo-deb 3.x for the .deb, and
# appstreamcli if present (its verdict is reported, not fatal).
set -euo pipefail

usage() { echo "usage: $0 <version> [--no-deb]" >&2; exit 2; }
[ $# -ge 1 ] || usage
version=$1
shift
make_deb=1
while [ $# -gt 0 ]; do
    case "$1" in
        --no-deb) make_deb=0 ;;
        *) usage ;;
    esac
    shift
done

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

app_id=io.github.zcarecrow.superimage
bin_dir=${CARGO_TARGET_DIR:-target}/release
icons=assets/app-icon
out=dist
work=target/packaging/linux

arch=$(uname -m)
case "$arch" in
    x86_64) deb_arch=amd64 ;;
    aarch64) deb_arch=arm64 ;;
    *) echo "unsupported architecture: $arch" >&2; exit 1 ;;
esac

for bin in superimage superimage-cli; do
    [ -x "$bin_dir/$bin" ] || { echo "missing $bin_dir/$bin; run cargo build --release first" >&2; exit 1; }
done
for file in LICENSE "$icons/superimage.svg" "$icons/superimage-256.png"; do
    [ -f "$file" ] || { echo "missing $file" >&2; exit 1; }
done

rm -rf "$work"
mkdir -p "$work" "$out"

desktop-file-validate "packaging/linux/$app_id.desktop"
if command -v appstreamcli >/dev/null; then
    appstreamcli validate --no-net "packaging/linux/$app_id.metainfo.xml" \
        || echo "::warning::appstreamcli reported problems in $app_id.metainfo.xml"
fi

# install_tree PREFIX: the FHS layout (bin/, share/) shared by the AppDir and the tarball.
install_tree() {
    local prefix=$1 size
    install -Dm755 "$bin_dir/superimage" "$prefix/bin/superimage"
    install -Dm755 "$bin_dir/superimage-cli" "$prefix/bin/superimage-cli"
    install -Dm644 "packaging/linux/$app_id.desktop" "$prefix/share/applications/$app_id.desktop"
    install -Dm644 "packaging/linux/$app_id.metainfo.xml" "$prefix/share/metainfo/$app_id.metainfo.xml"
    install -Dm644 "$icons/superimage.svg" "$prefix/share/icons/hicolor/scalable/apps/$app_id.svg"
    for size in 16 24 32 48 64 128 256 512; do
        if [ -f "$icons/superimage-$size.png" ]; then
            install -Dm644 "$icons/superimage-$size.png" "$prefix/share/icons/hicolor/${size}x${size}/apps/$app_id.png"
        fi
    done
    install -Dm644 LICENSE "$prefix/share/doc/superimage/LICENSE"
}

# Tarball: extract into ~/.local (or /usr/local) with --strip-components=1.
stem="superimage-$version-linux-$arch"
install_tree "$work/$stem"
tar -C "$work" --owner=0 --group=0 -czf "$out/$stem.tar.gz" "$stem"
echo "wrote $out/$stem.tar.gz"

# AppImage: AppRun, the desktop file and its icon at the root, the tree under usr/.
appdir="$work/AppDir"
install_tree "$appdir/usr"
install -Dm755 packaging/linux/AppRun "$appdir/AppRun"
cp "packaging/linux/$app_id.desktop" "$appdir/"
cp "$icons/superimage-256.png" "$appdir/$app_id.png"
appimagetool=${APPIMAGETOOL:-appimagetool}
runtime_args=()
if [ -n "${APPIMAGE_RUNTIME:-}" ]; then runtime_args=(--runtime-file "$APPIMAGE_RUNTIME"); fi
# ARCH is required: the AppDir has no .so files for appimagetool to guess it from.
# --no-appstream: appimagetool only looks for the legacy *.appdata.xml name; validated above.
ARCH=$arch "$appimagetool" --no-appstream "${runtime_args[@]}" "$appdir" "$out/$stem.AppImage"
echo "wrote $out/$stem.AppImage"

if [ "$make_deb" = 1 ]; then
    # Metadata, assets and dependencies: [package.metadata.deb] in apps/superimage/Cargo.toml.
    # --no-build packages the binaries built above (both packages' binaries are assets).
    deb="$out/superimage_${version}_${deb_arch}.deb"
    cargo deb -p superimage --no-build --output "$deb"
    echo "wrote $deb"
fi
