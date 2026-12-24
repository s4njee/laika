#!/usr/bin/env bash
# Package the x86-64 Ubuntu release binary as an AppImage and a packager tarball.
set -euo pipefail

binary=$(realpath "${1:?Usage: package-linux.sh BINARY OUTPUT_STEM}")
output=${2:?Pass an output path without an extension}
mkdir -p "$(dirname "$output")"
output=$(realpath -m "$output")
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d "$(dirname "$output")/.laika-package.XXXXXX")
trap 'rm -rf "$work"' EXIT

stage=$work/Laika
install -Dm755 "$binary" "$stage/laika"
cp -R "$root/assets/lensfun" "$stage/"
cp "$root/LICENSE" "$root/THIRD-PARTY-NOTICES.md" "$stage/"
mkdir -p "$stage/licenses"
cp "$root"/assets/fonts/LICENSE-* "$root/vendor/mkit/NOTICE" "$stage/licenses/"
tar -czf "$work/Laika.tar.gz" -C "$work" Laika

appdir=$work/Laika.AppDir
mkdir -p "$appdir/usr" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/512x512/apps"
mv "$stage" "$appdir/usr/bin"
# AVIF uses dav1d. The AppImage carries this decoder so opening AVIF does not depend on a host package.
read -r av1_library av1_path < <(ldd "$binary" | awk '$1 ~ /^libdav1d\.so\.[0-9]+$/ && $2 == "=>" && $3 ~ /^\// { print $1, $3; exit }')
install -Dm755 "$av1_path" "$appdir/usr/lib/$av1_library"
install -Dm644 "/usr/share/doc/libdav1d${av1_library##*.}/copyright" "$appdir/usr/bin/licenses/dav1d-copyright"
install -m 644 "$root/packaging/linux/AppImage-NOTICES.txt" "$appdir/usr/bin/licenses/"
install -m 755 "$root/packaging/linux/AppRun" "$appdir/"
install -m 644 "$root/packaging/linux/dev.laika.app.desktop" "$appdir/usr/share/applications/"
install -m 644 "$root/packaging/linux/dev.laika.app.png" "$appdir/usr/share/icons/hicolor/512x512/apps/"
install -Dm644 "$root/packaging/linux/dev.laika.app.metainfo.xml" \
    "$appdir/usr/share/metainfo/dev.laika.app.appdata.xml"
ln -s usr/share/applications/dev.laika.app.desktop "$appdir/dev.laika.app.desktop"
ln -s usr/share/icons/hicolor/512x512/apps/dev.laika.app.png "$appdir/dev.laika.app.png"
ln -s dev.laika.app.png "$appdir/.DirIcon"

# Supply a pinned runtime so appimagetool does not fetch a moving build.
curl -fsSL --retry 3 -o "$work/appimagetool" \
    https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
curl -fsSL --retry 3 -o "$work/runtime" \
    https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
(
    cd "$work"
    sha256sum --check <<'CHECKSUMS'
ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  appimagetool
2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  runtime
CHECKSUMS
    chmod +x appimagetool
    ./appimagetool --appimage-extract >/dev/null
    ARCH=x86_64 ./squashfs-root/AppRun --runtime-file "$work/runtime" "$appdir" "$work/Laika.AppImage"
)
mv -f "$work/Laika.tar.gz" "$output.tar.gz"
mv -f "$work/Laika.AppImage" "$output.AppImage"
