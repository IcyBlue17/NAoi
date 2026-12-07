#!/usr/bin/env bash
# Notarizes dist/NAoi-*-macos-arm64.dmg with an App Store Connect API key,
# staples the ticket, checks the result with Gatekeeper and rewrites the .sha256.
#
# Needs APPLE_API_KEY_P8 (the .p8 text, or its base64), APPLE_API_KEY_ID,
# APPLE_TEAM_ID and, for team keys, APPLE_API_ISSUER_ID.
set -euo pipefail

for name in APPLE_API_KEY_P8 APPLE_API_KEY_ID APPLE_TEAM_ID; do
  if [ -z "$(printenv "$name" || true)" ]; then
    echo "secret $name is not set" >&2
    exit 1
  fi
done

if grep -q "^TEAM_ID=\"${APPLE_TEAM_ID}\"\$" scripts/install-macos.sh; then
  :
else
  MSG="TEAM_ID in scripts/install-macos.sh does not match APPLE_TEAM_ID; installs and in-app updates would reject this build"
  if [ "${GITHUB_REF_TYPE:-}" = "tag" ]; then
    echo "$MSG" >&2
    exit 1
  fi
  echo "::warning::$MSG"
fi

DMG_PATH="$(ls dist/NAoi-*-macos-arm64.dmg | head -n 1)"
DMG_NAME="$(basename "$DMG_PATH")"
TMP="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
KEY_PATH="$TMP/AuthKey.p8"
trap 'rm -f "$KEY_PATH"' EXIT

if printf '%s' "$APPLE_API_KEY_P8" | grep -q 'BEGIN PRIVATE KEY'; then
  printf '%s\n' "$APPLE_API_KEY_P8" > "$KEY_PATH"
else
  printf '%s' "$APPLE_API_KEY_P8" \
    | python3 -c "import base64, sys; sys.stdout.buffer.write(base64.b64decode(sys.stdin.read()))" > "$KEY_PATH"
  if grep -q 'BEGIN PRIVATE KEY' "$KEY_PATH"; then
    :
  else
    echo "APPLE_API_KEY_P8 is neither the .p8 text nor its base64" >&2
    exit 1
  fi
fi

AUTH=(--key "$KEY_PATH" --key-id "$APPLE_API_KEY_ID")
if [ -n "${APPLE_API_ISSUER_ID:-}" ]; then
  AUTH+=(--issuer "$APPLE_API_ISSUER_ID")
fi

RESULT="$TMP/notary-result.json"
echo "Submitting $DMG_NAME to the Apple notary service"
set +e
xcrun notarytool submit "$DMG_PATH" "${AUTH[@]}" --wait --timeout 40m --output-format json > "$RESULT"
SUBMIT_STATUS=$?
set -e
cat "$RESULT"
echo

json_field() {
  python3 -c "import json, sys; print(json.load(open(sys.argv[1])).get(sys.argv[2], ''))" "$RESULT" "$1" 2>/dev/null || true
}
SUBMISSION_ID="$(json_field id)"
STATUS="$(json_field status)"

if [ -n "$SUBMISSION_ID" ]; then
  echo "Notary log for $SUBMISSION_ID:"
  xcrun notarytool log "$SUBMISSION_ID" "${AUTH[@]}" || true
fi

if [ "$STATUS" = "Accepted" ]; then
  echo "Notarization accepted"
else
  echo "notarization failed (exit $SUBMIT_STATUS, status '${STATUS:-none}'); see the log above" >&2
  exit 1
fi

# The ticket can take a moment to be served after acceptance.
STAPLED=0
for attempt in 1 2 3 4 5; do
  if xcrun stapler staple "$DMG_PATH"; then
    STAPLED=1
    break
  fi
  echo "stapler attempt $attempt failed, retrying" >&2
  sleep 20
done
if [ "$STAPLED" -eq 1 ]; then
  :
else
  echo "could not staple the notarization ticket" >&2
  exit 1
fi

xcrun stapler validate "$DMG_PATH"
spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG_PATH"

MNT="$(mktemp -d)"
hdiutil attach "$DMG_PATH" -nobrowse -readonly -mountpoint "$MNT" -quiet
spctl --assess --type execute --verbose=2 "$MNT/NAoi.app"
codesign --verify --deep --strict \
  -R="anchor apple generic and certificate leaf[subject.OU] = \"${APPLE_TEAM_ID}\" and identifier \"io.github.icyblue17.naoi\"" \
  "$MNT/NAoi.app"
hdiutil detach "$MNT" -quiet

(cd dist && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
ls -lh dist
