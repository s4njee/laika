#!/usr/bin/env bash
set -euo pipefail

profile=${1:?Usage: package-macos.sh PROFILE TARGET OUTPUT_DMG}
target=${2?Pass the Rust target triple, or an empty string for a native build}
output=${3:?Pass the output DMG path}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$(dirname "$output")"
output=$(cd "$(dirname "$output")" && pwd)/$(basename "$output")

identity=${LAIKA_MAC_SIGN_IDENTITY:-}
notary_profile=${LAIKA_MAC_NOTARY_PROFILE:-}
if [[ -n "$identity" && -z "$notary_profile" || -z "$identity" && -n "$notary_profile" ]]; then
    printf '%s\n' 'Set both LAIKA_MAC_SIGN_IDENTITY and LAIKA_MAC_NOTARY_PROFILE for a notarized DMG.' >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
set --
if [[ -n "${LAIKA_MAC_KEYCHAIN:-}" ]]; then set -- --keychain "$LAIKA_MAC_KEYCHAIN"; fi

notarize() {
    local artifact=$1 name=$2 status=0 submission id
    shift 2
    local logs=${LAIKA_MAC_NOTARY_LOG_DIR:-"$(dirname "$output")/notary"}
    mkdir -p "$logs"
    submission="$logs/$name-submission.json"
    xcrun notarytool submit "$artifact" --keychain-profile "$notary_profile" "$@" \
        --wait --output-format json > "$submission" || status=$?
    if id=$(/usr/bin/plutil -extract id raw -o - "$submission" 2>/dev/null); then
        xcrun notarytool log "$id" --keychain-profile "$notary_profile" "$@" "$logs/$name-log.json"
    fi
    cat "$submission"
    [[ $status == 0 && $(/usr/bin/plutil -extract status raw -o - "$submission") == Accepted ]]
}

app=$("$root/scripts/bundle.sh" "$profile" "$target")
if [[ -n "$identity" ]]; then
    codesign -dv --verbose=4 "$app" 2>&1 | grep '^Authority=Developer ID Application:'
    ditto -c -k --keepParent "$app" "$work/Laika.zip"
    notarize "$work/Laika.zip" app "$@"
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    spctl --assess --type execute "$app"
fi

# dmgbuild writes Finder's layout directly, so CI does not need a GUI session.
"${LAIKA_DMGBUILD:-dmgbuild}" -s "$root/packaging/macos/dmg-settings.py" \
    -D "root=$root" -D "app=$app" Laika "$work/Laika.dmg"
if [[ -n "$identity" ]]; then
    codesign --force --timestamp --sign "$identity" "$@" "$work/Laika.dmg"
    notarize "$work/Laika.dmg" dmg "$@"
    xcrun stapler staple "$work/Laika.dmg"
    xcrun stapler validate "$work/Laika.dmg"
    codesign --verify --strict "$work/Laika.dmg"
    spctl --assess --type open --context context:primary-signature "$work/Laika.dmg"
fi
hdiutil verify "$work/Laika.dmg"
mv -f "$work/Laika.dmg" "$output"
