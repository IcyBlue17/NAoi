#!/usr/bin/env bash
# Imports the Developer ID Application certificate from MACOS_CERT_P12 (base64)
# into a temporary keychain and exports KEYCHAIN_PATH and SIGNING_IDENTITY
# (the identity's SHA-1) to later CI steps through GITHUB_ENV.
set -euo pipefail

for name in MACOS_CERT_P12 MACOS_CERT_PASSWORD APPLE_TEAM_ID; do
  if [ -z "$(printenv "$name" || true)" ]; then
    echo "secret $name is not set" >&2
    exit 1
  fi
done

TMP="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
KEYCHAIN_PATH="$TMP/build.keychain-db"
KEYCHAIN_PASSWORD="$(openssl rand -hex 24)"
P12_PATH="$TMP/signing.p12"

printf '%s' "$MACOS_CERT_P12" \
  | python3 -c "import base64, sys; sys.stdout.buffer.write(base64.b64decode(sys.stdin.read()))" > "$P12_PATH"
if [ -s "$P12_PATH" ]; then
  :
else
  echo "MACOS_CERT_P12 did not decode to a file; it must be the base64 of the .p12" >&2
  exit 1
fi

echo "Creating temporary keychain"
security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
security set-keychain-settings -lut 21600 "$KEYCHAIN_PATH"
security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"

# The runner image may lack the Developer ID intermediates, without which the
# identity does not show up as valid.
for ca in DeveloperIDG2CA.cer DeveloperIDCA.cer; do
  if curl -fsSL --retry 3 -o "$TMP/$ca" "https://www.apple.com/certificateauthority/$ca"; then
    security import "$TMP/$ca" -k "$KEYCHAIN_PATH" -T /usr/bin/codesign >/dev/null 2>&1 || true
    rm -f "$TMP/$ca"
  else
    echo "::warning::could not download $ca"
  fi
done

echo "Importing PKCS12 identity"
if security import "$P12_PATH" \
  -k "$KEYCHAIN_PATH" \
  -P "$MACOS_CERT_PASSWORD" \
  -f pkcs12 \
  -T /usr/bin/codesign \
  -T /usr/bin/security; then
  :
else
  echo "security import failed: check MACOS_CERT_PASSWORD and that MACOS_CERT_P12 is a .p12 export (certificate plus private key)" >&2
  exit 1
fi
rm -f "$P12_PATH"

security set-key-partition-list \
  -S apple-tool:,apple:,codesign: \
  -s -k "$KEYCHAIN_PASSWORD" \
  "$KEYCHAIN_PATH" >/dev/null

EXISTING_KEYCHAINS="$(security list-keychains -d user | tr -d '"' | tr '\n' ' ')"
# shellcheck disable=SC2086
security list-keychains -d user -s "$KEYCHAIN_PATH" $EXISTING_KEYCHAINS

IDENTITIES="$(security find-identity -v -p codesigning "$KEYCHAIN_PATH")"
printf '%s\n' "$IDENTITIES"
SIGNING_IDENTITY="$(printf '%s\n' "$IDENTITIES" | awk '/"Developer ID Application: / { print $2; exit }')"
if [ "${#SIGNING_IDENTITY}" -eq 40 ]; then
  :
else
  echo "no valid Developer ID Application identity in MACOS_CERT_P12" >&2
  echo "Export the 'Developer ID Application' certificate together with its private key from Keychain Access." >&2
  security find-identity -p codesigning "$KEYCHAIN_PATH" >&2 || true
  exit 1
fi

CERT_PEM="$TMP/signing-cert.pem"
security find-certificate -a -Z -p "$KEYCHAIN_PATH" \
  | awk -v want="$SIGNING_IDENTITY" '
      /^SHA-1 hash:/ { keep = ($3 == want); next }
      keep { print }
    ' > "$CERT_PEM"
openssl x509 -in "$CERT_PEM" -noout -subject -enddate -fingerprint -sha256
# The certificate is public (it ships inside every signed build); printing it makes
# the team and serial easy to read from the log.
cat "$CERT_PEM"

CERT_TEAM="$(openssl x509 -in "$CERT_PEM" -noout -subject -nameopt multiline \
  | awk -F'= ' '/organizationalUnitName/ { print $2; exit }' | tr -d ' ')"
if [ "$CERT_TEAM" = "$APPLE_TEAM_ID" ]; then
  echo "certificate team matches APPLE_TEAM_ID"
else
  echo "certificate team does not match APPLE_TEAM_ID" >&2
  exit 1
fi

if openssl x509 -in "$CERT_PEM" -noout -checkend 0 >/dev/null; then
  :
else
  echo "signing certificate has expired" >&2
  exit 1
fi
if openssl x509 -in "$CERT_PEM" -noout -checkend 15552000 >/dev/null; then
  :
else
  echo "::warning::signing certificate expires within 180 days"
fi
rm -f "$CERT_PEM"

if [ -n "${GITHUB_ENV:-}" ]; then
  {
    echo "KEYCHAIN_PATH=$KEYCHAIN_PATH"
    echo "SIGNING_IDENTITY=$SIGNING_IDENTITY"
  } >> "$GITHUB_ENV"
fi
