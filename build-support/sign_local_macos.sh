#!/bin/bash
# Sign the locally built Oink app for this Mac without an Apple Developer
# identity. Every rebuild gets a new ad-hoc CDHash, so codesign's default
# ad-hoc designated requirement (just that CDHash) makes macOS treat the app as
# a different binary after each build. Embed stable, identifier-based
# requirements instead. This is for local development builds only; public
# releases still need the Developer ID signing/notarization path.
#
# Usage: build-support/sign_local_macos.sh /path/to/Oink.app
set -euo pipefail

APP="${1:?usage: sign_local_macos.sh /path/to/Oink.app}"
case "$APP" in
  /*) ;;
  *) APP="$PWD/$APP" ;;
esac
if [ ! -d "$APP/Contents" ] || [ ! -f "$APP/Contents/Info.plist" ]; then
  echo "sign_local_macos: not an app bundle: $APP" >&2
  exit 2
fi

plist_value() {
  /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null | tr -d '\r'
}

sign_code() {
  local target="$1" identifier="$2"
  local requirement="=designated => identifier \"$identifier\""
  /usr/bin/codesign --force --sign - --identifier "$identifier" --requirements "$requirement" "$target"
  /usr/bin/codesign --verify --strict "$target"
}

# Drop any stale Finder quarantine flags before sealing the bundle.
/usr/bin/xattr -cr "$APP"

# Nested bundles (the native UI, paste helper and extensions) must be sealed
# before their host. Sign deepest bundles first.
NESTED=()
while IFS= read -r bundle; do
  [ -n "$bundle" ] && [ "$bundle" != "$APP" ] && NESTED+=("$bundle")
done < <(/usr/bin/find "$APP/Contents" -type d \( -name '*.app' -o -name '*.appex' \) \
  -not -path '*/Contents/Resources/*' -not -path "$APP" | awk -F/ '{ print NF "\t" $0 }' | sort -rn | cut -f2-)

for bundle in "${NESTED[@]}"; do
  identifier="$(plist_value "$bundle" CFBundleIdentifier)"
  if [ -z "$identifier" ]; then
    echo "sign_local_macos: missing CFBundleIdentifier in $bundle" >&2
    exit 3
  fi
  sign_code "$bundle" "$identifier"
done

# Standalone executables and dylibs in the host's MacOS and Helpers folders.
# The host's main executable is sealed by signing the outer bundle itself.
MAIN_EXEC="$(plist_value "$APP" CFBundleExecutable)"
while IFS= read -r file; do
  [ -n "$file" ] || continue
  [ "$file" = "$APP/Contents/MacOS/$MAIN_EXEC" ] && continue
  skip=0
  for bundle in "${NESTED[@]}"; do
    case "$file" in "$bundle"/*) skip=1; break ;; esac
  done
  [ "$skip" = 0 ] || continue
  /usr/bin/file -b "$file" | grep -q 'Mach-O' || continue
  base="$(basename "$file")"
  stem="$(printf '%s' "$base" | tr -c 'A-Za-z0-9._-' '-')"
  sign_code "$file" "com.hachiwii.oink.local.$stem"
done < <(/usr/bin/find "$APP/Contents/MacOS" "$APP/Contents/Helpers" -maxdepth 1 \
  -type f \( -perm -111 -o -name '*.dylib' \) -print | sort)

# Seal the resources, Info.plist and already-signed nested code into the host.
OUTER_ID="$(plist_value "$APP" CFBundleIdentifier)"
sign_code "$APP" "$OUTER_ID"

echo "Signed local build: $APP ($OUTER_ID)"
/usr/bin/codesign --verify --deep --strict --verbose=2 "$APP" 2>&1 | sed 's/^/  /'
