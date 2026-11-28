# rusty-sharutils
A self-contained, cross-platform Rust implementation of the GNU sharutils package - including the commands shar, unshar, uuencode, and uudecode.

## Status
`uuencode` has a working initial implementation with unit and GNU compatibility tests. `uudecode` is currently a command-line parsing placeholder; its new compatibility tests document the missing behavior.

## Tests
Run the relevant suites with:

```sh
cargo test -p sharutils-core -p uuencode -p uudecode
```

GNU compatibility cases require GNU sharutils 4.15.2 and skip with a diagnostic when either command is unavailable or has a different version.

## Next Steps
- Implement `uudecode` functionality and make its CLI compatibility tests pass.
- Make `uuencode --encode-file-name` output acceptable to GNU `uudecode`.
