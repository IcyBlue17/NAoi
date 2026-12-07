#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY_PATH="${NAOI_BINARY_PATH:-$ROOT_DIR/target/aarch64-apple-darwin/release/naoi-app}"
ICON_PNG="${NAOI_ICON_PNG:-$ROOT_DIR/assets/icons/NAoi.png}"
INFO_PLIST_TEMPLATE="${NAOI_INFO_PLIST:-$ROOT_DIR/macos/Info.plist}"
DIST_DIR="${NAOI_DIST_DIR:-$ROOT_DIR/dist}"

if [ -f "$BINARY_PATH" ]; then
  :
else
  echo "missing release binary at $BINARY_PATH" >&2
  exit 1
fi

if [ -f "$ICON_PNG" ]; then
  :
else
  echo "missing icon png at $ICON_PNG" >&2
  exit 1
fi

if [ -f "$INFO_PLIST_TEMPLATE" ]; then
  :
else
  echo "missing Info.plist template at $INFO_PLIST_TEMPLATE" >&2
  exit 1
fi

if [ -n "${NAOI_VERSION:-}" ]; then
  VERSION="${NAOI_VERSION#v}"
elif [ "${GITHUB_REF_TYPE:-}" = "tag" ] && [ -n "${GITHUB_REF_NAME:-}" ]; then
  VERSION="${GITHUB_REF_NAME#v}"
else
  VERSION="$(awk -F'"' '/^version = "/ { print $2; exit }' "$ROOT_DIR/Cargo.toml")"
  VERSION="${VERSION#v}"
fi

if [ -z "$VERSION" ]; then
  echo "could not determine bundle version" >&2
  exit 1
fi

BUILD_NUMBER="${NAOI_BUILD_NUMBER:-${GITHUB_RUN_NUMBER:-1}}"
BUNDLE_ID="io.github.icyblue17.naoi"

# SIGNING_IDENTITY is a Developer ID Application identity (name or SHA-1) and
# APPLE_TEAM_ID its team. scripts/macos-import-cert.sh sets the first in CI.
if [ -n "${SIGNING_IDENTITY:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
  :
else
  echo "SIGNING_IDENTITY and APPLE_TEAM_ID must be set" >&2
  exit 1
fi
# What a genuine NAoi release satisfies: Apple-issued Developer ID certificate
# for our team, with our bundle identifier. install-macos.sh checks the same.
REQUIREMENT="anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"${APPLE_TEAM_ID}\" and identifier \"${BUNDLE_ID}\""

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/naoi-pkg.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

APP_DIR="$WORK_DIR/NAoi.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BINARY_PATH" "$APP_DIR/Contents/MacOS/naoi-app"
chmod 755 "$APP_DIR/Contents/MacOS/naoi-app"

# Generate NAoi.icns from 1024x1024 RGBA PNG
ICONSET_DIR="$WORK_DIR/NAoi.iconset"
mkdir -p "$ICONSET_DIR"
sips -z 16 16     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16.png" >/dev/null
sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16@2x.png" >/dev/null
sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32.png" >/dev/null
sips -z 64 64     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32@2x.png" >/dev/null
sips -z 128 128   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128.png" >/dev/null
sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256.png" >/dev/null
sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512.png" >/dev/null
sips -z 1024 1024 "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512@2x.png" >/dev/null
iconutil -c icns "$ICONSET_DIR" -o "$APP_DIR/Contents/Resources/NAoi.icns"

# Populate Info.plist and PkgInfo
sed -e "s/__VERSION__/${VERSION}/g" -e "s/__BUILD_NUMBER__/${BUILD_NUMBER}/g" \
  "$INFO_PLIST_TEMPLATE" > "$APP_DIR/Contents/Info.plist"
printf 'APPL????' > "$APP_DIR/Contents/PkgInfo"
plutil -lint "$APP_DIR/Contents/Info.plist"

echo "Signing NAoi.app with Developer ID (hardened runtime)"
codesign \
  --force \
  --timestamp \
  --options runtime \
  --entitlements "$ROOT_DIR/macos/NAoi.entitlements" \
  ${KEYCHAIN_PATH:+--keychain} ${KEYCHAIN_PATH:+"$KEYCHAIN_PATH"} \
  -s "$SIGNING_IDENTITY" \
  --identifier "$BUNDLE_ID" \
  "$APP_DIR"

codesign --verify --deep --strict --verbose=2 -R="$REQUIREMENT" "$APP_DIR"
codesign -d -r- "$APP_DIR"
CODESIGN_INFO="$(codesign -dv "$APP_DIR" 2>&1)"
if printf '%s\n' "$CODESIGN_INFO" | grep -q 'flags=0x10000(runtime)'; then
  :
else
  echo "hardened runtime flag missing from the signature" >&2
  printf '%s\n' "$CODESIGN_INFO" >&2
  exit 1
fi

# Package compressed DMG with /Applications symlink
mkdir -p "$DIST_DIR"
DMG_NAME="NAoi-${VERSION}-macos-arm64.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
rm -f "$DMG_PATH" "${DMG_PATH}.sha256"

DMG_STAGING="$WORK_DIR/dmg-staging"
mkdir -p "$DMG_STAGING"
ditto "$APP_DIR" "$DMG_STAGING/NAoi.app"
ln -s /Applications "$DMG_STAGING/Applications"

DMG_CREATED=0
for attempt in 1 2 3; do
  if hdiutil create -volname "NAoi" -srcfolder "$DMG_STAGING" -ov -format UDZO "$DMG_PATH"; then
    DMG_CREATED=1
    break
  fi
  echo "hdiutil create attempt $attempt failed, retrying" >&2
  rm -f "$DMG_PATH"
  sleep 2
done

if [ "$DMG_CREATED" -eq 1 ]; then
  :
else
  echo "hdiutil create failed after 3 attempts" >&2
  exit 1
fi

# Sign and verify the DMG
codesign --force --timestamp ${KEYCHAIN_PATH:+--keychain} ${KEYCHAIN_PATH:+"$KEYCHAIN_PATH"} \
  -s "$SIGNING_IDENTITY" "$DMG_PATH"
codesign --verify --strict --verbose=2 \
  -R="anchor apple generic and certificate leaf[subject.OU] = \"${APPLE_TEAM_ID}\"" "$DMG_PATH"

(cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
ls -lh "$DMG_PATH" "${DMG_PATH}.sha256"
