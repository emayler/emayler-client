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

Version 0.1.1 on a Mac with an M5 chip and 16 GB of memory, release build, December 2026:

| Measure | Result | Target |
|---------|--------|--------|
| Download / installed size | 9.2 MB / 16 MB | under ~25 MB |
| Launch until the window is on screen | ~0.2 s (5 starts) | 1 to 2 s |
| Memory, inbox showing, incl. webview | 230 to 280 MB | ~100 MB, not met |
| Memory, one email open, incl. webview | 330 to 350 MB | |
| First 50 search results at 100k messages | 22 to 240 ms depending on the query | ~100 ms, not always met |
| First 50 inbox rows at 100k messages | ~190 ms | |
| `get_thread` at 100k messages | 0.02 ms | |

Search is timed in the mail engine on made-up mail, along the same path the search box uses.
Drawing the results on screen isn't included. Memory is the macOS footprint of the app
and every helper process it is responsible for.

For comparison, on the same Mac Thunderbird 162 takes 582 MB installed and Microsoft Outlook 16.115 takes 1.6 GB.
With one short email open, memory was about 250 MB for Apple Mail, 330 MB for Outlook, 340 MB for OpenMayl and
735 to 820 MB for Thunderbird. The accounts and mailbox sizes differed between the apps, so treat these as rough.

The release profile in `Cargo.toml` (strip, fat LTO, one codegen unit, `opt-level = "s"`,
`panic = "abort"`) is what brings the bundle down from about 83 MiB.

Not measured yet: Windows and Linux.
