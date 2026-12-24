# Packaging for macOS

Most people only need `cargo tauri dev` or `cargo tauri build`. The rest of this
page is for the maintainer.

Releases are signed with our own certificate and a
[minisign](https://jedisct1.github.io/minisign/) key. They are not notarized by
Apple, so macOS asks before the first launch.

## Build it for yourself

```bash
cd apps/client
cargo tauri build --bundles app
```

The app lands in `target/release/bundle/macos/Emayler.app`. It is ad-hoc signed,
which is enough for your own Mac. A "skipping app notarization" warning is
expected. macOS ties saved passwords to the app's signature, so a rebuilt app may
ask to read them again.

## Check a download

Run these in the folder with the downloaded files:

```bash
shasum -a 256 -c SHA256SUMS
minisign -Vm Emayler_0.1.0_aarch64.dmg -P RWTzU+1AzB7VbDt+V1/n6jBEZd+SMgTuBK3Isjrex2AlAfUb2PD91yBF
codesign --verify --deep --strict --verbose=2 Emayler_0.1.0_aarch64.dmg
```

The same public key is in [`keys/emayl-updates.pub`](../keys/emayl-updates.pub).
To check the app itself, compare its certificate with
[`keys/emayl-local-signing.pem`](../keys/emayl-local-signing.pem):

```bash
codesign -d -r - /Applications/Emayler.app 2>&1 | grep "certificate leaf"
openssl x509 -in keys/emayl-local-signing.pem -noout -fingerprint -sha1
```

This proves the download came from us. It does not mean Apple checked it, and
`spctl` will still reject it.

## Make a release

1. Raise the version in both `package.json` files, the client `Cargo.toml` and
   `tauri.conf.json`. Update `Cargo.lock` and `CHANGELOG.md`.
2. If libraries changed, run `python3 scripts/third-party-licenses.py`.
3. Run `scripts/check-release.sh`. It compares versions and runs the tests.
4. Run `scripts/macos-release.sh`. It builds, signs, makes the DMG, signs it with
   minisign, writes `SHA256SUMS`, and makes the update archive with
   `latest.json`. It checks each step and publishes nothing.
5. Open the DMG on a Mac, install the app, and check an account, a saved draft and
   sending.
6. Create a GitHub release tagged `v<version>` and attach the DMG, its `.minisig`,
   the `.app.tar.gz`, its `.sig`, `latest.json` and `SHA256SUMS`, all from the same
   build. Mark it as the latest release. Never replace the files of a published
   version. If something is wrong, publish a higher version.

Installed apps read
`https://github.com/emayler/emayler-client/releases/latest/download/latest.json`,
which only works while the repository is public and a stable release exists. The
app checks the archive's signature and the signed version before installing.

## Signing keys

Both private keys stay on the maintainer's Mac, outside the repository:

| Signs | Where the key is |
| --- | --- |
| App and DMG | Its own keychain, `~/Library/Keychains/emayl-local-signing.keychain-db`. Passphrase and certificate SHA-1 in `~/.config/emayl/local-signing/` |
| DMG and updates (minisign) | `~/.config/emayl/release-signing/minisign.key` with its passphrase beside it |

Keep a backup of both. Without the minisign key, installed apps can't accept
another update.

To sign a fork, make your own keys and replace the two files in `keys/`, the
`pubkey` and `endpoints` in `apps/client/src-tauri/tauri.macos.conf.json`, and the
address in `scripts/macos-release.sh`.

`scripts/check-local-keychain-upgrade.sh` tests whether a rebuilt app can read the
passwords an older one saved. With a self-signed certificate macOS may ask again
after an update. Never widen keychain permissions to avoid that.

## If Apple notarization is added later

Sign with an Apple Developer ID certificate, turn on the hardened runtime with an
entitlements file, then notarize and staple before the minisign step so the
checksums cover the final files. Moving from today's certificate will ask people
for their Mac password once.
