#!/usr/bin/env bash
# Build, locally sign, and package a self-signed OpenMayl release.
#
# SELF-SIGNED: this artifact is NOT Apple-notarized and NOT
# verified by Apple. Nothing here publishes or uploads anything, and nothing
# touches /Applications. Safe to re-run: only this script's own outputs are
# overwritten. See docs/PACKAGING_MACOS.md .
#
# Why the identity is applied AFTER bundling (not via tauri.conf.json
# bundle.macOS.signingIdentity): the OpenMayl local-signing identity lives in a
# dedicated, locked keychain that is deliberately outside the default
# keychain search list, so the Tauri bundler (which signs during the build)
# cannot use it. scripts/macos-local-sign.sh signs a staged copy with that
# keychain instead. This also keeps the pipeline drop-in compatible with a
# future Apple Developer ID: keep this same script, swap the identity source
# to a Developer ID Application certificate, and add notarization +
# stapling steps - no app-code change needed.
#
# Secrets (never printed, never in the repo):
#   signing keychain passphrase + leaf SHA1 : ~/.config/emayl/local-signing/
#   minisign secret key + passphrase        : ~/.config/emayl/release-signing/
# Public material safe to publish alongside artifacts:
#   keys/emayl-updates.pub        (minisign Ed25519 public key)
#   keys/emayl-local-signing.pem  (code-signing certificate, public half)
set -euo pipefail
umask 077

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SIGN_DIR="${EMAYL_SIGNING_DIR:-$HOME/.config/emayl/local-signing}"
KC="${EMAYL_SIGNING_KEYCHAIN:-$HOME/Library/Keychains/emayl-local-signing.keychain-db}"
SIGN_PASS_FILE="$SIGN_DIR/keychain-passphrase"
SHA1_FILE="$SIGN_DIR/certificate-sha1.txt"
LOCAL_SIGN="$REPO_ROOT/scripts/macos-local-sign.sh"
MINISIGN_DIR="${EMAYL_MINISIGN_DIR:-$HOME/.config/emayl/release-signing}"
MINISIGN_KEY="$MINISIGN_DIR/minisign.key"
MINISIGN_PASS_FILE="$MINISIGN_DIR/minisign-passphrase"
PUBKEY_REPO="$REPO_ROOT/keys/emayl-updates.pub"

WORK=""
SUCCESS=0
cleanup() {
  local rc=$?
  security lock-keychain "$KC" 2>/dev/null || true
  if [ -n "$WORK" ]; then
    if [ -d "$WORK/mount/OpenMayl.app" ]; then
      hdiutil detach "$WORK/mount" >/dev/null || { echo "Detach $WORK/mount manually" >&2; exit 1; }
    fi
    rm -rf "$WORK/image"
    rmdir "$WORK/mount" "$WORK" 2>/dev/null || true
  fi
  unset KC_PASS SHA1 2>/dev/null || true
  if [ "$SUCCESS" -ne 1 ]; then
    echo "FAIL: release packaging incomplete (exit $rc); any outputs above may be partial - do not distribute them." >&2
  fi
  exit "$rc"
}
trap cleanup EXIT

die() { echo "FAIL: $*" >&2; exit 1; }

echo "==> Preflight: tools, non-notarized env, signing material (existence/modes only)"
for cmd in cargo codesign hdiutil minisign python3 shasum base64; do
  command -v "$cmd" >/dev/null 2>&1 || die "missing required tool: $cmd"
done
# These builds must never attempt notarization: fail loudly if APPLE_* is set.
for v in APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID APPLE_API_KEY APPLE_API_ISSUER \
         APPLE_API_KEY_PATH APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD; do
  if [ -n "${!v:-}" ]; then
    die "$v is set - unset all APPLE_* notarization variables for this self-signed pipeline"
  fi
done
[ -x "$LOCAL_SIGN" ] || die "local signing script not executable: $LOCAL_SIGN"
[ -f "$KC" ] || die "dedicated signing keychain not found: $KC (provision per docs/PACKAGING_MACOS.md)"
[ -f "$SIGN_PASS_FILE" ] || die "signing keychain passphrase file not found: $SIGN_PASS_FILE"
[ -f "$SHA1_FILE" ] || die "leaf SHA1 file not found: $SHA1_FILE"
[ -f "$MINISIGN_KEY" ] || die "minisign secret key not found: $MINISIGN_KEY (generate per docs; never commit it)"
[ -f "$MINISIGN_PASS_FILE" ] || die "minisign passphrase file not found: $MINISIGN_PASS_FILE"
[ -f "$PUBKEY_REPO" ] || die "published minisign public key not found: $PUBKEY_REPO"
SHA1="$(tr -d '[:space:]' < "$SHA1_FILE")"
[ "${#SHA1}" -eq 40 ] || die "bad leaf SHA1 length in $SHA1_FILE"
case "$SHA1" in *[!0-9a-fA-F]*) die "leaf SHA1 in $SHA1_FILE is not hex" ;; esac
for f in "$MINISIGN_KEY" "$MINISIGN_PASS_FILE"; do
  mode="$(stat -f %Lp "$f")"
  [ "$mode" = "600" ] || die "$f has mode $mode, expected 600 (chmod 600 it)"
done

VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$REPO_ROOT/apps/client/src-tauri/tauri.conf.json")"
[ -n "$VERSION" ] || die "could not read version from apps/client/src-tauri/tauri.conf.json"
BUILT_APP="$REPO_ROOT/target/aarch64-apple-darwin/release/bundle/macos/OpenMayl.app"
STAGED_APP="$SIGN_DIR/staged/OpenMayl.app"
DMG_DIR="$REPO_ROOT/target/aarch64-apple-darwin/release/bundle/dmg-unpublished-arm64"
DMG="$DMG_DIR/OpenMayl_${VERSION}_aarch64.dmg"
SIG="$DMG.minisig"
MANIFEST="$DMG_DIR/latest.json"
echo "version: $VERSION (APPLE_* notarization env verified unset)"

echo "==> [1/7] Build app bundle (arm64, bundles=app only; DMG is built below from the signed app)"
# Keep this Mac's folder names, and so its username, out of the app.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=/build"
(cd "$REPO_ROOT/apps/client" && cargo tauri build --bundles app --target aarch64-apple-darwin)
[ -d "$BUILT_APP" ] || die "built app not found: $BUILT_APP"
if grep -rqaF "$HOME" "$BUILT_APP"; then die "the built app contains paths from $HOME"; fi

echo "==> [2/7] Sign staged app with dedicated local identity (macos-local-sign.sh verifies deep/strict/DR, rejects ad-hoc)"
"$LOCAL_SIGN" "$BUILT_APP" "$STAGED_APP"
[ -d "$STAGED_APP" ] || die "staged signed app not found: $STAGED_APP"
APP_CDHASH="$(codesign -dv --verbose=4 "$STAGED_APP" 2>&1 | sed -n 's/^CDHash=//p' | head -1)"
[ -n "$APP_CDHASH" ] || die "could not read staged app CDHash"
echo "staged app CDHash: $APP_CDHASH"

echo "==> [3/7] Build DMG from the SIGNED staged app"
mkdir -p "$DMG_DIR"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/emayler-release.XXXXXXXX")"
mkdir "$WORK/image" "$WORK/mount"
ditto "$STAGED_APP" "$WORK/image/OpenMayl.app"
ln -s /Applications "$WORK/image/Applications"
hdiutil create -volname OpenMayl -srcfolder "$WORK/image"  -ov -format UDZO "$DMG"
[ -f "$DMG" ] || die "DMG not created: $DMG"
hdiutil verify "$DMG" | tail -1

echo "==> [4/7] Code-sign the DMG itself with the OpenMayl local identity"
KC_PASS="$(cat "$SIGN_PASS_FILE")"
security unlock-keychain -p "$KC_PASS" "$KC"
unset KC_PASS
codesign --force --timestamp=none --keychain "$KC" --sign "$SHA1" "$DMG"
codesign --verify --deep --strict --verbose=2 "$DMG"
DMG_CDHASH="$(codesign -dv --verbose=4 "$DMG" 2>&1 | sed -n 's/^CDHash=//p' | head -1)"
DMG_AUTHORITY="$(codesign -dv --verbose=4 "$DMG" 2>&1 | sed -n 's/^Authority=//p' | head -1)"
[ -n "$DMG_CDHASH" ] || die "DMG codesign produced no CDHash - DMG signing did not take effect"
[ -n "$DMG_AUTHORITY" ] || die "DMG codesign produced no Authority - DMG signing did not take effect"
hdiutil verify "$DMG" | tail -1
security lock-keychain "$KC"
hdiutil attach -readonly -nobrowse -mountpoint "$WORK/mount" "$DMG" >/dev/null
PACKAGED="$WORK/mount/OpenMayl.app"
[ "$(readlink "$WORK/mount/Applications")" = /Applications ] || die "Missing Applications link"
codesign --verify --deep --strict "$PACKAGED"
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$PACKAGED/Contents/Info.plist")" = "$VERSION" ] || die "DMG version mismatch"
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$PACKAGED/Contents/Info.plist")" = com.emayler.emayl ] || die "DMG identifier mismatch"
cmp "$PACKAGED/Contents/MacOS/emayl-client" "$STAGED_APP/Contents/MacOS/emayl-client"
hdiutil detach "$WORK/mount"
echo "DMG CDHash: $DMG_CDHASH  Authority: $DMG_AUTHORITY"

echo "==> [5/7] minisign (Ed25519) the signed DMG (passphrase fed from file on stdin, never echoed)"
minisign -Sm "$DMG" -s "$MINISIGN_KEY" -x "$SIG" < "$MINISIGN_PASS_FILE"
[ -f "$SIG" ] || die "minisign signature not created: $SIG"

echo "==> [6/7] SHA256SUMS + verification (minisign -Vm against keys/emayl-updates.pub, shasum -c)"
(cd "$DMG_DIR" && shasum -a 256 "$(basename "$DMG")" "$(basename "$SIG")" > SHA256SUMS.tmp && mv SHA256SUMS.tmp SHA256SUMS)
(cd "$DMG_DIR" && shasum -a 256 -c SHA256SUMS)
minisign -Vm "$DMG" -p "$PUBKEY_REPO" -x "$SIG"

echo "==> [7/7] Sign the updater archive and verify the GitHub release manifest"
ARCHIVE="$DMG_DIR/OpenMayl_${VERSION}_aarch64.app.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" -C "$(dirname "$STAGED_APP")" OpenMayl.app
COMMENT="$(printf 'timestamp:%s\tfile:%s\tversion:%s' "$(date +%s)" "$(basename "$ARCHIVE")" "$VERSION")"
minisign -Sm "$ARCHIVE" -s "$MINISIGN_KEY" -x "$ARCHIVE.minisig" -t "$COMMENT" < "$MINISIGN_PASS_FILE"
minisign -Vm "$ARCHIVE" -p "$PUBKEY_REPO" -x "$ARCHIVE.minisig"
base64 -i "$ARCHIVE.minisig" | tr -d '\n' > "$ARCHIVE.sig"
python3 - "$MANIFEST" "$VERSION" "$ARCHIVE" "$REPO_ROOT" <<'PYEOF'
import base64, datetime, json, pathlib, sys, tarfile
path, version, archive, root = sys.argv[1:]
root = pathlib.Path(root)
config = json.loads((root/'apps/client/src-tauri/tauri.macos.conf.json').read_text())['plugins']['updater']
assert base64.b64decode(config['pubkey']) == (root/'keys/emayl-updates.pub').read_bytes()
signature = pathlib.Path(archive + '.sig').read_text()
assert base64.b64decode(signature) == pathlib.Path(archive + '.minisig').read_bytes()
with tarfile.open(archive) as tar:
    assert tar.getmember('OpenMayl.app/Contents/MacOS/emayl-client').mode & 0o111
asset = pathlib.Path(archive).name
url = f'https://github.com/emayler/openmayl/releases/download/v{version}/{asset}'
manifest = dict(version=version, pub_date=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                platforms={'darwin-aarch64':dict(url=url, signature=signature)})
pathlib.Path(path).write_text(json.dumps(manifest, indent=2)+'\n')
PYEOF
(cd "$DMG_DIR" && shasum -a 256 "$(basename "$ARCHIVE")" "$(basename "$ARCHIVE").sig" latest.json >> SHA256SUMS && shasum -a 256 -c SHA256SUMS)

SUCCESS=1
DMG_SHA="$(shasum -a 256 "$DMG" | awk '{print $1}')"
SIG_SHA="$(shasum -a 256 "$SIG" | awk '{print $1}')"
DMG_BYTES="$(stat -f %z "$DMG")"
SIG_BYTES="$(stat -f %z "$SIG")"
echo ""
echo "==> Release packaging complete (self-signed; NOT Apple-notarized, NOT verified by Apple)"
echo "PASS [1/7] build            : $BUILT_APP"
echo "PASS [2/7] local-sign       : $STAGED_APP"
echo "         app CDHash        : $APP_CDHASH"
echo "PASS [3/7] dmg (signed app) : $DMG ($DMG_BYTES bytes)"
echo "PASS [4/7] dmg codesign     : CDHash=$DMG_CDHASH Authority=$DMG_AUTHORITY"
echo "PASS [5/7] minisign         : $SIG ($SIG_BYTES bytes)"
echo "PASS [6/7] sha256+verify    : $DMG_DIR/SHA256SUMS"
echo "         SHA256(DMG)       : $DMG_SHA"
echo "         SHA256(minisig)   : $SIG_SHA"
echo "PASS [7/7] updater manifest : $MANIFEST"
echo "Nothing was published or uploaded. First launch of a downloaded copy will need the per-app Gatekeeper override documented in docs/PACKAGING_MACOS.md."