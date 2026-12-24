# Platform status

What has been built and run, per platform. Anything not checked here is untested, not known to work.

| Platform | Builds | Runs | Notes |
|----------|--------|------|-------|
| macOS (Apple silicon) | Yes | Yes | The main platform. Releases are signed with our own certificate and are not notarized by Apple (see [PACKAGING_MACOS.md](PACKAGING_MACOS.md)). |
| macOS (Intel) | Not attempted | Not verified | Releases are for Apple silicon only. |
| Linux | CI only | Not verified | `cargo test --workspace` compiles the Tauri app on Ubuntu in CI. The desktop app has not been tested by hand. |
| Windows | Not attempted | Not verified | The engine crates are plain Rust and are expected to build; the bundle needs an `icon.ico`, which is not in the repo yet. |
| iOS | Not attempted | Not verified | The Tauri app uses the mobile-ready library layout, but no iOS project has been generated or built. |
| Android | Not attempted | Not verified | Same as iOS. |

## Where data lives

The SQLite database lives in the OS app-data folder for the bundle id `com.emayler.emayl`
(for example `~/Library/Application Support/com.emayler.emayl/` on macOS).
Credentials live in the OS keychain under the same service name (on macOS,
`com.emayler.emayl.secrets`).

## Mobile notes

Tauri 2 mobile builds reuse the same Rust crates. Mobile operating systems don't allow a
continuously running IMAP connection, so background sync on mobile would run in
OS-scheduled windows (iOS BGTaskScheduler, Android WorkManager) rather than with IDLE.
