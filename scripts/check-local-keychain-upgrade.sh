#!/bin/bash
# Test the login-keychain API used by keyring 3, with no interaction and only disposable data.
set -euo pipefail
umask 077
work=$(mktemp -d)
sign="$HOME/.config/emayl/local-signing"
kc="$HOME/Library/Keychains/emayl-local-signing.keychain-db"
apple=${EMAYL_APPLE_SIGNING_SHA1:-}
if [[ -n "$apple" ]]; then
  [[ "$apple" =~ ^[a-fA-F0-9]{40}$ ]] || exit 2
  security find-identity -v -p codesigning | grep -Ei " $apple \"(Apple Development|Developer ID Application):" >/dev/null || { echo "Apple signing identity unavailable" >&2; exit 2; }
  signing=(--sign "$apple")
  requirement="certificate leaf = H\"$apple\" and anchor apple generic"
else
  leaf=$(cat "$sign/certificate-sha1.txt")
  signing=(--keychain "$kc" --sign "$leaf")
  requirement="certificate leaf = H\"$leaf\""
fi
id=com.emayler.emayl.upgrade-test
app="$work/Check.app"
bin="$app/Contents/MacOS/check"
service="emayl-upgrade-$(uuidgen)"
cleanup() {
  if [[ -z "$apple" ]]; then security lock-keychain "$kc" || true; fi
  if [[ -d "$work/old.app" ]]; then
    mv "$app" "$work/new.app" && mv "$work/old.app" "$app"
  fi
  if [[ -x "$bin" ]]; then "$bin" delete "$service" || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
cat > "$work/check.c" <<'C'
#include <Security/Security.h>
#include <string.h>
#include <stdio.h>
int main(int argc, char **argv) {
  if (argc != 3 || strncmp(argv[2],"emayl-upgrade-",14) || SecKeychainSetUserInteractionAllowed(false)) return 2;
  SecKeychainRef kc = NULL;
  OSStatus status = SecKeychainCopyDomainDefault(kSecPreferencesDomainUser, &kc);
  if (status || !kc) return 2;
  SecKeychainItemRef item = NULL;
  UInt32 size = 0; void *data = NULL;
  const char *service = argv[2];
  if (!strcmp(argv[1],"create"))
    status = SecKeychainAddGenericPassword(kc,strlen(service),service,4,"test",5,"dummy",NULL);
  else {
    status = SecKeychainFindGenericPassword(kc,strlen(service),service,4,"test",&size,&data,&item);
    if (!status && (size != 5 || memcmp(data,"dummy",5))) return 3;
    if (!status && !strcmp(argv[1],"delete")) status = SecKeychainItemDelete(item);
  }
  printf("build %d: %s status %d\n",VERSION,argv[1],(int)status);
  return status != 0;
}
C
if [[ -z "$apple" ]]; then
  security unlock-keychain -p "$(cat "$sign/keychain-passphrase")" "$kc"
  signing+=(-r "=designated => identifier \"$id\" and $requirement")
fi
for v in 1 2; do
  mkdir -p "$app/Contents/MacOS"
  echo "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>$id</string><key>CFBundleExecutable</key><string>check</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>" >"$app/Contents/Info.plist"
  clang -Wno-deprecated-declarations -DVERSION="$v" -framework Security "$work/check.c" -o "$bin"
  codesign --force --timestamp=none "${signing[@]}" --identifier "$id" "$app"
  codesign --verify --strict -R "=identifier \"$id\" and $requirement" "$app"
  hash=$(codesign -dv --verbose=4 "$app" 2>&1 | sed -n 's/^CDHash=//p')
  [[ -n "$hash" && "$hash" != "${previous:-}" ]] || exit 2
  previous=$hash
  echo "CDHash=$hash"
  if [[ "$v" == 1 ]]; then
    "$bin" create "$service"
    "$bin" read "$service"
    mv "$app" "$work/old.app"
  else
    "$bin" read "$service"
  fi
done
