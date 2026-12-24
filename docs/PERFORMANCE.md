# Performance

## Targets (v1)

- macOS idle memory about 100 MB including the webview, Windows about 200 MB
- Cold start in 1 to 2 seconds, idle CPU about 1%
- Search about 100 ms on a 100k-message index
- Installer under about 25 MB (excluding the system webview)
- Smooth 60 fps scrolling with a 100k-message mailbox

## How to measure

- Engine benchmark: `cargo run --release -p emayl-client --example perf_probe -- 10000` builds a synthetic mailbox in a temporary database and times listing, thread loading,
  search and sanitizing. Change the number to test other mailbox sizes.
- App level: time launch to first paint, sample idle memory with `ps` over a few minutes,
  and record a scrolling trace in the webview devtools.
- Always record hardware and method with a result.

## Results so far

Single runs on an Apple Silicon Mac with a release build:

| Measure | Result | Target |
|---------|--------|--------|
| App bundle / DMG size | 16 MB / 9 MB | under ~25 MB |
| Process start | 0.11 s | 1 to 2 s |
| Idle memory (incl. webview) | ~110 MB | ~100 MB |
| `get_thread` at 10k messages | 0.018 ms | |
| List page of 50 at 10k messages | ~16 ms | |
| Search at 10k messages | 0.13 to 9 ms depending on the query | ~100 ms at 100k |

The release profile in `Cargo.toml` (strip, fat LTO, one codegen unit, `opt-level = "s"`,
`panic = "abort"`) is what brings the bundle down from about 83 MiB.

Not measured yet: 100k-message mailboxes, Windows and Linux.
