# rusty-sharutils
A self-contained, cross-platform Rust implementation of the GNU sharutils package - including the commands shar, unshar, uuencode, and uudecode.

## Status
`uuencode` and `uudecode` implement classic and base64 encoding/decoding, with unit, Rust round-trip, and GNU sharutils 4.15.2 compatibility coverage.

## Tests
Run the relevant suites with:

```sh
cargo test --workspace
```

GNU compatibility cases require GNU sharutils 4.15.2 and skip with a diagnostic when either command is unavailable or has a different version.

## Performance Benchmarks

The `performance-benchmarks` runner compares the release `uuencode` and
`uudecode` executables with GNU sharutils 4.15.2. GNU `uuencode` and
`uudecode` must be installed on `PATH`.

Build the Rust commands in release mode, then run the benchmark:

```sh
cargo build --release -p uuencode -p uudecode
cargo run --release -p performance-benchmarks
```

By default, the runner looks for the Rust executables under
`target/release`. For a custom build location or a different number of
measured repetitions, pass:

```sh
cargo run --release -p performance-benchmarks -- \
  --rust-uuencode /path/to/uuencode \
  --rust-uudecode /path/to/uudecode \
  --runs 15
```

The runner deterministically generates temporary binary inputs of 1 KiB
(1024 bytes), 10 KiB (10240 bytes), and 1024 KiB (1048576 bytes), and
benchmarks classic and Base64 formats for both commands. Each comparison
uses two warmup pairs followed by nine measured pairs by default (at least
three measured pairs); Rust/GNU invocation order alternates per pair.
Encoder output and decoded payloads are checked outside the timed interval.

The CSV output reports median, minimum, and maximum process wall time,
throughput in MiB/s based on payload bytes, and `rust_speedup_vs_gnu`
(GNU median divided by Rust median; values above 1 mean Rust was faster).
These measurements include process startup and file I/O and are
host/filesystem dependent. Repetitions and alternating order reduce
variation but do not replace controlled benchmarking conditions.
