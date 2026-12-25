#!/usr/bin/env bash
# Sign a staged copy of the Tauri macOS app with the dedicated local
# signing keychain (see docs/PACKAGING_MACOS.md). Never installs
# into /Applications and never prints secrets.
set -euo pipefail
umask 077

SIGN_DIR="${EMAYL_SIGNING_DIR:-$HOME/.config/emayl/local-signing}"
KC="${EMAYL_SIGNING_KEYCHAIN:-$HOME/Library/Keychains/emayl-local-signing.keychain-db}"
PASS_FILE="$SIGN_DIR/keychain-passphrase"
SHA1_FILE="$SIGN_DIR/certificate-sha1.txt"
IDENT="com.emayler.emayl"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="${1:-$REPO_ROOT/target/aarch64-apple-darwin/release/bundle/macos/OpenMayl.app}"
DST="${2:-$SIGN_DIR/staged/OpenMayl.app}"

[ -d "$SRC" ] || { echo "source app not found: $SRC" >&2; exit 1; }
[ -f "$KC" ] || { echo "dedicated keychain not found: $KC (provision per docs)" >&2; exit 1; }
[ -f "$PASS_FILE" ] || { echo "passphrase file not found: $PASS_FILE" >&2; exit 1; }
[ -f "$SHA1_FILE" ] || { echo "leaf SHA1 file not found: $SHA1_FILE" >&2; exit 1; }
case "$DST" in
  /Applications/*) echo "refusing to sign/install directly into /Applications; sign a staged copy" >&2; exit 1 ;;
esac
SHA1="$(tr -d '[:space:]' < "$SHA1_FILE")"
[ "${#SHA1}" -eq 40 ] || { echo "bad leaf SHA1 length" >&2; exit 1; }

PASS="$(cat "$PASS_FILE")"
trap 'security lock-keychain "$KC" 2>/dev/null || true; unset PASS' EXIT

mkdir -p "$(dirname "$DST")"
rm -rf "$DST"
ditto "$SRC" "$DST"

REQ_DESIGNATED="=designated => identifier \"$IDENT\" and certificate leaf = H\"$SHA1\""
REQ_BARE="=identifier \"$IDENT\" and certificate leaf = H\"$SHA1\""

security unlock-keychain -p "$PASS" "$KC"
codesign --force --timestamp=none --keychain "$KC" --sign "$SHA1" \
  --identifier "$IDENT" -r "$REQ_DESIGNATED" "$DST"

codesign --verify --deep --strict --verbose=2 "$DST"
codesign --verify -R "$REQ_BARE" --verbose=2 "$DST"
codesign -dv --verbose=4 "$DST" 2>&1 | grep -E '^(Identifier|Signature|Authority|CDHash)='
if codesign -dv "$DST" 2>&1 | grep -q '^Signature=adhoc'; then
  echo "FAIL: staged app is still ad-hoc signed" >&2; exit 1
fi
codesign -d -r - "$DST" 2>&1 | grep -q "$SHA1" || { echo "FAIL: DR does not pin leaf" >&2; exit 1; }
echo "staged signed app: $DST"
