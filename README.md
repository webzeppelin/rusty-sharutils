# rusty-sharutils
A self-contained, cross-platform Rust implementation of the GNU sharutils package - including the commands shar, unshar, uuencode, and uudecode.

## Status
`uuencode` and `uudecode` implement classic and base64 encoding/decoding, with unit, Rust round-trip, and GNU sharutils 4.15.2 compatibility coverage.

`shar` currently creates shell archives for regular files, directories, and
constrained relative symbolic links.
It reads filenames from arguments, standard input (`-S`), or `-I FILE`, automatically
uuencodes binary data, supports `-B`, `-M`, `-T`, `-V`, `-f`, `-F`, `-c`,
`-d DELIM`, `-x`, `-n NAME`, and `-s SUBMITTER`, and writes
to `PREFIX.01` with `-o PREFIX`. `-l SIZE` produces independently extractable
parts without splitting files; a single oversized member may exceed the limit.
`-L SIZE` also splits files, producing bounded parts that must be extracted in
order. It stages the generated archive in a temporary file; shell extraction
requires `uudecode`, and extraction requires temporary disk space. Incomplete multipart extraction
leaves a private `.rusty-shar-split-*` directory in the extraction directory.
`-L` cannot be combined with `-V`.
`-T` and `-V` require empty files or a final newline; `-f` also permits absolute
source paths. Existing output archives are not overwritten. Extracting binary
members with a shell requires `uudecode`;
text members require `sed`. Archives include byte-count and MD5 corruption
checks by default; `-D` and `--no-character-count` disable the respective
checks, and `-V` omits both. Shell extraction skips MD5 verification if
`md5sum` is unavailable. MD5 does not authenticate untrusted archives. Most
GNU `shar` options are not yet supported. `-z` or `-C gzip` enables built-in
gzip compression (with `-g 1` through `-g 9`); shell extraction requires
`gzip` and `uudecode`, while restricted `unshar` decompresses internally.
Other compressors, gzip with `-P`, and gzip with `-V` are not supported. File modification
times are restored to whole-second precision
unless `-m` is specified. Relative symbolic links must resolve inside the
archive tree; safe link extraction is currently available on Unix. Archive
member paths must be relative, UTF-8, and free of `..` components and control
characters. With `-c`, remove the cut-mark preamble before running an archive
directly with `sh`; `unshar` recognizes it. Combining `-F` and `-P` with
binary encoding is not supported. Custom here-document delimiters must be
nonempty UTF-8 without control characters and fit within archive line limits.

By default, `unshar` extracts the supported Rust-generated archive format
without executing its shell commands; it rejects other formats. Use `-d DIR`
to select an existing output directory and `-c` to overwrite files. Even an
archive created with `shar -x` cannot overwrite files unless `unshar -c` is
also specified. This path checks for symlinks but is not a sandbox and does not
protect against concurrent filesystem changes.

GNU shell archives are executable programs. To process a **trusted** GNU
archive, explicitly opt in with `unshar --unsafe-execute ARCHIVE`; this runs
archive commands with your permissions, without sandboxing or path protection.
The `-e`, `-E PATTERN`, and `-D` options are available in this mode.

## Building and using archives

```sh
cargo build --release -p shar -p unshar
target/release/shar my-directory > archive.sh
mkdir extracted
target/release/unshar -d extracted archive.sh
```

The archive member paths above are relative to the directory where `shar`
runs. Do not pass an untrusted archive to `--unsafe-execute`.

## Outstanding archive work

This is an initial implementation, not a complete GNU replacement. Future
work includes:

- Add remaining GNU options and configuration behavior, including `-p`
  intermixed per-file modes, `-X` overwrite prompts, `-a` mail headers,
  translation options, and `.sharrc`/`-r`/`-R` option presets. The current
  `-n` and `-s` values appear as comments, not GNU mail headers.
- Implement xz and bzip2 compression without runtime dependencies, and
  support currently rejected combinations such as gzip with `-P` and
  forced-prefix binary archives with `-P`.
- Expand interoperability beyond the supported Rust archive format. GNU
  archives currently require explicit, unsandboxed shell execution; safely
  accepting other formats requires validation rather than assuming arbitrary
  shell scripts can be safely interpreted.
- Harden extraction against concurrent filesystem changes and add explicit
  resource limits for archive and decompressed data. Non-overwrite file
  commits currently require filesystem hard-link support. Add safe symbolic
  link extraction on other supported platforms.
- Broaden GNU compatibility and cross-platform tests, including malformed
  compressed data and option interactions, and benchmark varied inputs
  (including incompressible data). The current benchmark is not proof of
  faster performance for every workload.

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
