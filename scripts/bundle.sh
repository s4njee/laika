#!/bin/sh
# Wrap the built binary in a minimal macOS app bundle: target/<profile>/Laika.app
set -e
profile="${1:-debug}"
root="$(cd "$(dirname "$0")/.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
if [ -n "${2:-}" ]; then
  target_dir="$target_dir/$2"
fi
build_dir="$target_dir/$profile"
app="$build_dir/Laika.app"
version="$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' "$root/Cargo.toml")"
test -n "$version"
build_number=${LAIKA_MAC_BUILD_NUMBER:-$version}
mkdir -p "$app/Contents/MacOS"
# Replace (not overwrite) the binary: macOS caches signatures per inode and
# SIGKILLs a bundle whose executable changed underneath it.
rm -f "$app/Contents/MacOS/laika"
cp "$build_dir/laika" "$app/Contents/MacOS/laika"
# The icon is built from logo.jpg by scripts/make-icon.py.
mkdir -p "$app/Contents/Resources"
cp "$root/assets/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
cp "$root/LICENSE" "$root/THIRD-PARTY-NOTICES.md" "$app/Contents/Resources/"
mkdir -p "$app/Contents/Resources/licenses"
cp "$root"/assets/fonts/LICENSE-* "$root/vendor/mkit/NOTICE" "$app/Contents/Resources/licenses/"
# Lens profiles: the Lensfun database (CC BY-SA 3.0; see assets/lensfun/README.md).
rm -rf "$app/Contents/Resources/lensfun"
cp -R "$root/assets/lensfun" "$app/Contents/Resources/lensfun"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Laika</string>
  <key>CFBundleIdentifier</key><string>dev.laika.app</string>
  <key>CFBundleExecutable</key><string>laika</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$build_number</string>
  <key>NSHumanReadableCopyright</key><string>Copyright © Laika contributors</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Folder</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.folder</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Image</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.image</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
if [ -n "${LAIKA_MAC_SIGN_IDENTITY:-}" ]; then
  if [ -n "${LAIKA_MAC_KEYCHAIN:-}" ]; then
    set -- --keychain "$LAIKA_MAC_KEYCHAIN"
  else
    set --
  fi
  codesign --force --options runtime --timestamp --sign "$LAIKA_MAC_SIGN_IDENTITY" "$@" "$app" >&2
else
  codesign --force --sign - "$app" >&2
fi
codesign --verify --deep --strict "$app"
echo "$app"
