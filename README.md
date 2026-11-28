# rusty-sharutils
A self-contained, cross-platform Rust implementation of the GNU sharutils package - including the commands shar, unshar, uuencode, and uudecode.

## Status
`uuencode` and `uudecode` implement classic and base64 encoding/decoding, with unit, Rust round-trip, and GNU sharutils 4.15.2 compatibility coverage.

## Tests
Run the relevant suites with:

```sh
cargo test -p sharutils-core -p uuencode -p uudecode
```

GNU compatibility cases require GNU sharutils 4.15.2 and skip with a diagnostic when either command is unavailable or has a different version.
