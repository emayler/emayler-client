#!/usr/bin/env bash
# Headless verification that a DR-stable (designated-requirement) signed
# build can read keychain items created by a different build of the same
# identity, on a machine that does NOT trust the self-signed certificate.
#
# Safety: uses ONLY fresh random probe service names and dummy secrets.
# Never launches any app, never touches real credentials or trust
# settings, and NEVER attempts a cross-build read unless the recorded
# ACL requirement first passes the codesign -R gate against the other
# binaries. Re-runnable end-to-end.
set -uo pipefail
umask 077

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROBE_SRC="$REPO_ROOT/scripts/keychain-probe/probe.c"
BUILD_DIR="$REPO_ROOT/scripts/keychain-probe/build"
IDENT="com.emayler.emayl.keychain-probe"
SIGN_DIR="$HOME/.config/emayl/local-signing"
KC="$HOME/Library/Keychains/emayl-local-signing.keychain-db"
PASS_FILE="$SIGN_DIR/keychain-passphrase"
SHA1_FILE="$SIGN_DIR/certificate-sha1.txt"
ACCOUNT="probe-account"
SECRET="dummy-probe-secret-not-real"

PASS=0; FAIL=0
ok()   { PASS=$((PASS+1)); printf 'PASS: %s\n' "$*"; }
bad()  { FAIL=$((FAIL+1)); printf 'FAIL: %s\n' "$*"; }
note() { printf 'INFO: %s\n' "$*"; }

[ -f "$PROBE_SRC" ] || { echo "probe source not found: $PROBE_SRC" >&2; exit 1; }
[ -f "$KC" ] || { echo "dedicated keychain not found: $KC" >&2; exit 1; }
[ -f "$PASS_FILE" ] || { echo "passphrase file not found: $PASS_FILE" >&2; exit 1; }
SHA1=""
[ -f "$SHA1_FILE" ] && SHA1="$(tr -d '[:space:]' < "$SHA1_FILE")"
[ "${#SHA1}" -eq 40 ] || SHA1="6d627995a85f6eca62a7e31831cbd8de48979448"
note "leaf SHA1 pinned for signing: $SHA1"
REQ_DESIGNATED="=designated => identifier \"$IDENT\" and certificate leaf = H\"$SHA1\""

mkdir -p "$BUILD_DIR"
V1="$BUILD_DIR/probe-v1"; V2="$BUILD_DIR/probe-v2"; V101="$BUILD_DIR/probe-v1.0.1"; ADHOC="$BUILD_DIR/probe-adhoc"

ensure_unlocked() {
  local _pw _rc
  _pw="$(cat "$PASS_FILE")"
  security unlock-keychain -p "$_pw" "$KC" >/dev/null 2>&1
  _rc=$?
  unset _pw
  return $_rc
}
# Deliberately NO lock-on-exit trap: another agent may be using the
# dedicated keychain concurrently, and locking it under them makes the
# user's screen pop a SecurityAgent prompt. Unlock freshly before every
# signing touch instead (same shell invocation).

compile() {
  clang -O0 -framework Security -framework CoreFoundation -DBUILD_STAMP="\"$1\"" "$PROBE_SRC" -o "$2" || return 1
  printf 'compiled stamp=%s -> %s\n' "$1" "$2"
}
compile v1 "$V1" || { echo "compile v1 failed" >&2; exit 1; }
compile v2 "$V2" || { echo "compile v2 failed" >&2; exit 1; }
compile v1.0.1 "$V101" || { echo "compile v1.0.1 failed" >&2; exit 1; }
compile adhoc "$ADHOC" || { echo "compile adhoc failed" >&2; exit 1; }

ensure_unlocked || { echo "unlock dedicated keychain failed" >&2; exit 1; }

sign_dr() {
  ensure_unlocked || return 1
  codesign --force --timestamp=none --keychain "$KC" --sign "$SHA1" --identifier "$IDENT" -r "$REQ_DESIGNATED" "$1" >/dev/null 2>&1
}
sign_dr "$V1"; sign_dr "$V2"; sign_dr "$V101"
ensure_unlocked || true
codesign --force --timestamp=none -s - --identifier "$IDENT" "$ADHOC" >/dev/null 2>&1

cdhash_of() { codesign -dv --verbose=4 "$1" 2>&1 | awk -F= '/^CDHash=/{print $2; exit}'; }
dr_of() { codesign -d -r - "$1" 2>&1 | sed -n 's/.*designated => //p' | head -1; }

for b in "$V1" "$V2" "$V101"; do
  if codesign --verify --deep --strict "$b" >/dev/null 2>&1; then
    ok "codesign verify deep strict $(basename "$b")"
  else
    bad "codesign verify deep strict $(basename "$b")"
    codesign --verify --deep --strict --verbose=2 "$b" 2>&1 | tail -3
  fi
done
H1="$(cdhash_of "$V1")"; H2="$(cdhash_of "$V2")"; H101="$(cdhash_of "$V101")"
note "CDHash v1=$H1 v2=$H2 v1.0.1=$H101"
if [ -n "$H1" ] && [ -n "$H2" ] && [ "$H1" != "$H2" ]; then ok "CDHashes differ v1 vs v2"; else bad "CDHashes v1/v2 not distinct"; fi
if [ -n "$H1" ] && [ -n "$H101" ] && [ "$H1" != "$H101" ]; then ok "CDHashes differ v1 vs v1.0.1"; else bad "CDHashes v1/v1.0.1 not distinct"; fi
D1="$(dr_of "$V1")"; D2="$(dr_of "$V2")"; D101="$(dr_of "$V101")"
note "designated requirement: $D1"
if [ -n "$D1" ] && [ "$D1" = "$D2" ] && [ "$D1" = "$D101" ]; then ok "designated requirement identical across builds"; else bad "designated requirements differ v2=$D2 v101=$D101"; fi

make_bundle() {
  tag="$1"; src="$2"; ver="$3"
  bdir="$BUILD_DIR/bundles/probe-$tag.app"
  rm -rf "$bdir"; mkdir -p "$bdir/Contents/MacOS"
  cp "$src" "$bdir/Contents/MacOS/probe"
  chmod +x "$bdir/Contents/MacOS/probe"
  {
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict>\n'
    printf '<key>CFBundleIdentifier</key><string>%s</string>\n' "$IDENT"
    printf '<key>CFBundleExecutable</key><string>probe</string>\n'
    printf '<key>CFBundlePackageType</key><string>APPL</string>\n'
    printf '<key>CFBundleShortVersionString</key><string>%s</string>\n' "$ver"
    printf '<key>CFBundleVersion</key><string>%s</string>\n' "$ver"
    printf '</dict></plist>\n'
  } > "$bdir/Contents/Info.plist"
  ensure_unlocked || return 1
  codesign --force --timestamp=none --keychain "$KC" --sign "$SHA1" --identifier "$IDENT" -r "$REQ_DESIGNATED" "$bdir" >/dev/null 2>&1
  printf '%s' "$bdir/Contents/MacOS/probe"
}
BV1_BIN="$(make_bundle v1 "$V1" 1.0.0)"
BV2_BIN="$(make_bundle v2 "$V2" 1.0.0)"
BV101_BIN="$(make_bundle v101 "$V101" 1.0.1)"
for bb in "$BV1_BIN" "$BV2_BIN" "$BV101_BIN"; do
  bdir2="$(dirname "$(dirname "$(dirname "$bb")")")"
  if codesign --verify --deep --strict "$bdir2" >/dev/null 2>&1; then ok "bundle verify $(basename "$bdir2")"; else bad "bundle verify $(basename "$bdir2")"; fi
done
BH1="$(cdhash_of "$BV1_BIN")"; BH2="$(cdhash_of "$BV2_BIN")"; BH101="$(cdhash_of "$BV101_BIN")"
note "bundle CDHash v1=$BH1 v2=$BH2 v1.0.1=$BH101"
if [ -n "$BH1" ] && [ -n "$BH2" ] && [ "$BH1" != "$BH2" ]; then ok "bundle CDHashes differ v1 vs v2"; else bad "bundle CDHashes v1/v2 not distinct"; fi
if [ -n "$BH1" ] && [ -n "$BH101" ] && [ "$BH1" != "$BH101" ]; then ok "bundle CDHashes differ v1 vs v1.0.1"; else bad "bundle CDHashes v1/v1.0.1 not distinct"; fi
BD1="$(dr_of "$BV1_BIN")"; BD2="$(dr_of "$BV2_BIN")"; BD101="$(dr_of "$BV101_BIN")"
note "bundle designated requirement: $BD1"
if [ -n "$BD1" ] && [ "$BD1" = "$BD2" ] && [ "$BD1" = "$BD101" ]; then ok "bundle designated requirement identical across builds"; else bad "bundle designated requirements differ v2=$BD2 v101=$BD101"; fi
for dom in "-d" ""; do
  if [ -n "$dom" ]; then label="user domain (-d)"; else label="admin domain"; fi
  OUT="$(security dump-trust-settings $dom 2>&1 || true)"
  if printf '%s' "$OUT" | grep -q "Emayl Local Signing"; then
    bad "cert IS trusted in $label (premise broken)"
  else
    ok "cert absent from trust settings ($label)"
  fi
done

extract_req() { grep -m1 'KIND=designated-requirement VALUE=' "$1" 2>/dev/null | sed 's/.*VALUE=//' || true; }
extract_req2() { grep -m1 'KIND=requirement VALUE=' "$1" 2>/dev/null | sed 's/.*VALUE=//' || true; }
extract_cdhash() { grep -m1 'KIND=cdhash VALUE=' "$1" 2>/dev/null | sed 's/.*hex=//' | cut -d' ' -f1 || true; }
extract_partition() { grep -o 'cdhash:[0-9a-fA-F]*' "$1" 2>/dev/null | head -1 | cut -d: -f2 || true; }

run_read() {
  out="$("$1" read "$2" "$ACCOUNT" 2>&1)"; rc=$?
  if [ $rc -eq 0 ] && printf '%s' "$out" | grep -q "$SECRET"; then
    ok "silent read: $3 (exit 0, dummy secret returned)"
  else
    bad "read failed: $3 rc=$rc out=$out"
  fi
}

positive_flow() {
  label="$1"; creator="$2"; r2="$3"; r3="$4"
  svc="emayl-probe-$(date +%s)-${label}-$$"
  note "--- positive flow $label service=$svc ---"
  if ! "$creator" create "$svc" "$ACCOUNT" "$SECRET" >/dev/null 2>&1; then bad "[$label] creator create"; return; fi
  ok "[$label] creator create"
  insp="$BUILD_DIR/inspect-${label}.txt"
  if ! "$creator" inspect "$svc" "$ACCOUNT" > "$insp" 2>&1; then bad "[$label] creator inspect"; cat "$insp"; "$creator" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; return; fi
  cat "$insp"
  req="$(extract_req "$insp")"; [ -z "$req" ] && req="$(extract_req2 "$insp")"
  note "[$label] recorded requirement: ${req:-NONE}"
  if [ -z "$req" ]; then
    pcd="$(extract_partition "$insp")"
    if [ -n "$pcd" ]; then
      if codesign verify -R "cdhash H\"$pcd\"" "$r2" >/dev/null 2>&1; then grc=0; else grc=1; fi
      bad "[$label] ACL partition is per-CDHash cdhash:$pcd (verify -R vs other build rc=$grc); reads SKIPPED (safety gate)"
      note "[$label] trusted-app entry is creator-path based (see ACL_APP trusted-app-text in inspect dump)"
    else
      bad "[$label] no requirement extracted; reads SKIPPED (safety gate)"
    fi
    "$creator" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; return
  fi
  case "$req" in
    *"cdhash"*)
      case "$req" in
        *"certificate leaf"*) : ;;
        *)
          bad "[$label] ACL form is per-CDHash ($req); cross-build reads SKIPPED (safety gate)"
          "$creator" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; return ;;
      esac ;;
  esac
  if codesign verify -R "$req" "$r2" >/dev/null 2>&1 && codesign verify -R "$req" "$r3" >/dev/null 2>&1 && codesign verify -R "$req" "$creator" >/dev/null 2>&1; then
    ok "[$label] safety gate: recorded requirement satisfies creator, rebuild, upgrade binaries"
  else
    bad "[$label] safety gate FAILED; reads SKIPPED to avoid any GUI prompt"
    "$creator" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; return
  fi
  run_read "$creator" "$svc" "[$label] creator restart (separate process)"
  run_read "$r2" "$svc" "[$label] rebuild, different CDHash"
  run_read "$r3" "$svc" "[$label] version upgrade binary"
  if "$creator" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; then note "[$label] probe item cleaned up"; else note "[$label] cleanup failed (dummy only)"; fi
}

positive_flow run1 "$V1" "$V2" "$V101"

note "--- negative control: ad-hoc creator (inspection only, no cross-read) ---"
svc="emayl-probe-$(date +%s)-adhoc-$$"
if "$ADHOC" create "$svc" "$ACCOUNT" "$SECRET" >/dev/null 2>&1; then ok "adhoc create"; else bad "adhoc create"; fi
insp="$BUILD_DIR/inspect-adhoc.txt"
if "$ADHOC" inspect "$svc" "$ACCOUNT" > "$insp" 2>&1; then ok "adhoc inspect (no prompt)"; else bad "adhoc inspect"; cat "$insp"; fi
cat "$insp"
areq="$(extract_req "$insp")"; [ -z "$areq" ] && areq="$(extract_req2 "$insp")"
if [ -z "$areq" ]; then
  ah="$(extract_cdhash "$insp")"
  if [ -n "$ah" ]; then areq="cdhash H\"$(printf '%s' "$ah" | tr 'A-F' 'a-f')\""; fi
fi
if [ -z "$areq" ]; then
  pcd="$(extract_partition "$insp")"
  if [ -n "$pcd" ]; then areq="cdhash H\"$pcd\""; note "adhoc ACL partition form: cdhash:$pcd (no DR string recorded)"; fi
fi
note "adhoc recorded requirement form: ${areq:-NONE}"
if [ -n "$areq" ]; then
  if codesign verify -R "$areq" "$V1" >/dev/null 2>&1; then
    bad "adhoc requirement unexpectedly satisfies DR-signed v1"
  else
    ok "adhoc requirement does NOT satisfy DR-signed v1 (inspection only)"
  fi
else
  bad "adhoc: no requirement/cdhash extracted"
fi
if "$ADHOC" delete "$svc" "$ACCOUNT" >/dev/null 2>&1; then note "adhoc probe item cleaned up"; else note "adhoc cleanup failed (dummy only)"; fi

positive_flow run2 "$V1" "$V2" "$V101"
positive_flow bundle1 "$BV1_BIN" "$BV2_BIN" "$BV101_BIN"
positive_flow bundle2 "$BV1_BIN" "$BV2_BIN" "$BV101_BIN"

printf '\n=== SUMMARY: PASS=%s FAIL=%s ===\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]