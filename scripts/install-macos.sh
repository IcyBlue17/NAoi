#!/usr/bin/env bash
# Installs or updates NAoi from the latest GitHub Release.
#
#   curl -fsSL https://raw.githubusercontent.com/IcyBlue17/NAoi/main/scripts/install-macos.sh | bash
#
# Files downloaded with curl carry no quarantine flag, so Gatekeeper does not ask
# again after each update. Before replacing anything the script checks the DMG
# checksum, has codesign verify the app against NAoi's Developer ID requirement
# (Apple-issued certificate, NAoi's team, NAoi's bundle id) and asks Gatekeeper
# whether the app is notarized.
#
# The app's own updater runs this script with NAOI_APP_PATH (bundle to replace),
# NAOI_WAIT_PID (the running app) and NAOI_RELAUNCH=1. Once the download is
# verified it prints NAOI_READY, waits for that process to quit, then installs.
set -euo pipefail

REPO="IcyBlue17/NAoi"
# Apple Developer Team that signs NAoi releases. CI fails if it differs from APPLE_TEAM_ID.
TEAM_ID="2VTXNMR2GL"
BUNDLE_ID="io.github.icyblue17.naoi"
REQUIREMENT="anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"${TEAM_ID}\" and identifier \"${BUNDLE_ID}\""
INSTALL_DIR="${NAOI_INSTALL_DIR:-/Applications}"

if [ "$(uname -s)" = "Darwin" ] && [ "$(uname -m)" = "arm64" ]; then
  :
else
  echo "NAoi only ships an Apple Silicon build for macOS" >&2
  exit 1
fi

if [ -n "${NAOI_VERSION:-}" ]; then
  TAG="v${NAOI_VERSION#v}"
else
  LATEST_URL="$(curl -fsSLo /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest")"
  TAG="${LATEST_URL##*/}"
fi
VERSION="${TAG#v}"
if [ -z "$VERSION" ] || [ "$VERSION" = "latest" ]; then
  echo "could not find the latest NAoi release" >&2
  exit 1
fi

DMG_NAME="NAoi-${VERSION}-macos-arm64.dmg"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/naoi-install.XXXXXX")"
MOUNT_DIR="$WORK_DIR/mnt"

cleanup() {
  if [ -d "$MOUNT_DIR" ]; then
    hdiutil detach "$MOUNT_DIR" -quiet >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

echo "Downloading NAoi ${VERSION}"
curl -fL --progress-bar -o "$WORK_DIR/$DMG_NAME" "$BASE_URL/$DMG_NAME"
curl -fsSL -o "$WORK_DIR/$DMG_NAME.sha256" "$BASE_URL/$DMG_NAME.sha256"

(cd "$WORK_DIR" && shasum -a 256 -c "$DMG_NAME.sha256" >/dev/null)
echo "Checksum OK"

mkdir -p "$MOUNT_DIR"
hdiutil attach "$WORK_DIR/$DMG_NAME" -nobrowse -readonly -mountpoint "$MOUNT_DIR" -quiet

APP_SRC="$MOUNT_DIR/NAoi.app"
# codesign itself evaluates the requirement against the certificate chain, so a
# signer cannot get past it by writing its own designated requirement.
if codesign --verify --deep --strict -R="$REQUIREMENT" "$APP_SRC"; then
  echo "Signature OK (NAoi Developer ID, team ${TEAM_ID})"
else
  echo "NAoi.app is not signed by the NAoi developer, not installing" >&2
  exit 1
fi
if spctl --assess --type execute "$APP_SRC" 2>/dev/null; then
  echo "Notarization OK"
else
  echo "NAoi.app is not notarized by Apple, not installing" >&2
  spctl --assess --type execute --verbose=2 "$APP_SRC" >&2 || true
  exit 1
fi

if [ -n "${NAOI_WAIT_PID:-}" ]; then
  echo "NAOI_READY"
  # The app quits after reading the line above; keep logging to stderr only.
  exec >&2
  for _ in $(seq 1 300); do
    if kill -0 "$NAOI_WAIT_PID" 2>/dev/null; then
      sleep 0.2
    else
      break
    fi
  done
  if kill -0 "$NAOI_WAIT_PID" 2>/dev/null; then
    echo "NAoi did not quit, not installing" >&2
    exit 1
  fi
elif pgrep -xq naoi-app; then
  echo "Quitting the running NAoi"
  osascript -e "tell application id \"${BUNDLE_ID}\" to quit" >/dev/null 2>&1 || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    if pgrep -xq naoi-app; then
      sleep 1
    else
      break
    fi
  done
fi

TARGET="${NAOI_APP_PATH:-$INSTALL_DIR/NAoi.app}"
INSTALL_DIR="$(dirname "$TARGET")"
STAGED="$INSTALL_DIR/.NAoi.app.installing"
rm -rf "$STAGED"
ditto "$APP_SRC" "$STAGED"
xattr -dr com.apple.quarantine "$STAGED" 2>/dev/null || true
rm -rf "$TARGET"
mv "$STAGED" "$TARGET"

echo "Installed NAoi ${VERSION} to $TARGET"

if [ "${NAOI_RELAUNCH:-}" = "1" ]; then
  open "$TARGET"
fi
