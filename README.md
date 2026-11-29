# rusty-sharutils
A Rust implementation of the GNU sharutils commands `shar`, `unshar`, `uuencode`, and `uudecode`.

## Status
`uuencode` and `uudecode` support classic and base64 encoding/decoding, with unit,
round-trip, and GNU sharutils 4.15.2 compatibility coverage.

`shar` creates archives for regular files, directories, and constrained relative
symbolic links. It supports text/binary/intermixed input, gzip/bzip2/xz
compression, headers, transmission checks, option presets, and archive splitting.
See the [shar manual](docs/man/invoke-shar.md) for supported options and limits.
Shell extraction of compressed or binary members requires the matching system
tools (`uudecode`, and the selected compressor). Rust `unshar` handles supported
GNU-compatible members without invoking those tools.

By default, `unshar` scans stdin or input files for archives, including archives
embedded in email and concatenated archives. It safely extracts Rust archives
and tested GNU sharutils 4.15.2 text, uuencoded binary, directory, timestamp,
and gzip/bzip2/xz forms. Unknown commands and unsupported shell syntax are
rejected; the safe parser never executes archive commands. It stages outputs
until checks pass and uses rooted filesystem capabilities for extraction.
Supported relative symbolic links are extracted on Unix.

Safe extraction limits each line to 64 KiB, each archive to 100,000 members,
paths to 64 components, each expanded member to 4 GiB, and total expanded data
to 16 GiB per invocation. Use `-d DIR` to select an existing extraction
directory and `-c`/`-f` to allow overwriting files. `-r`, `-R`, and
`--no-load-opts` support bounded `.sharrc` presets; see the [unshar
manual](docs/man/invoke-unshar.md).

`unshar --unsafe-execute` is a separate, explicit opt-in that runs arbitrary
archive commands with your permissions and is not sandboxed. Never use it on
untrusted archives.

## Dependencies

Small command-line, parsing, encoding, and validation functionality stays in
this repository. Focused dependencies are used for complex compression formats
and capability-based filesystem operations; GNU extraction in safe mode does
not require external programs.

## Building and using archives

```sh
cargo build --release -p shar -p unshar
target/release/shar my-directory > archive.sh
mkdir extracted
target/release/unshar -d extracted archive.sh
```

The archive member paths above are relative to the directory where `shar`
runs. Do not pass an untrusted archive to `--unsafe-execute`.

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

To include archive comparisons, build `shar` and `unshar` as well, then pass
`--archives`:

```sh
cargo build --release -p shar -p unshar
cargo run --release -p performance-benchmarks -- --archives
```

This mode also requires GNU `shar`, `unshar`, and `gzip`. It benchmarks both
mixed and gzip archives and verifies extracted payloads outside the timed
interval. Both extractors process the same Rust-generated archive; the
GNU-created archive is separately checked with GNU `unshar`.
Creation timings are not fully equivalent: GNU and Rust generate different
archive scripts and support different sets of metadata and options.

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
benchmarks classic and Base64 formats for both commands. The generated data
repeats every 256 bytes, so gzip results represent a compressible workload,
not random or already-compressed data. Each comparison
uses two warmup pairs followed by nine measured pairs by default (at least
three measured pairs); Rust/GNU invocation order alternates per pair.
Encoder output and decoded payloads are checked outside the timed interval.

The CSV output reports median, minimum, and maximum process wall time,
throughput in MiB/s based on payload bytes, and `rust_speedup_vs_gnu`
(GNU median divided by Rust median; values above 1 mean Rust was faster).
These measurements include process startup and file I/O and are
host/filesystem dependent. Repetitions and alternating order reduce
variation but do not replace controlled benchmarking conditions.
