# shar and unshar Completion Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete the documented `shar` and `unshar` feature set with broad GNU sharutils 4.15.2 interoperability, streaming compression, and safe-by-default extraction.

**Architecture:** Keep archive generation, parsing, path validation, uuencoding, and checksums in the existing Rust code. Move gzip compression/decompression behind established streaming crates and add bzip2/xz there; extend `shar` and the restricted `unshar` parser around a shared, explicitly tested archive format. The ordinary `unshar` path will interpret only recognized archive operations; arbitrary shell scripts remain behind `--unsafe-execute`.

**Tech Stack:** Rust standard library; `flate2`, `bzip2`, and `xz2` for compression; GNU sharutils 4.15.2 as the compatibility oracle; `cap-std` for capability-based filesystem operations where needed to prevent extraction races.

**Spec:** `README.md`; `docs/man/invoke-shar.md`; `docs/man/invoke-unshar.md`; `docs/spec/command_syntax.md`. GNU reference source and tests: `ref-src/sharutils-4.15.2`.

## Global Constraints

- Keep small, general command functionality in this codebase: do not add dependencies for argument parsing, ordinary path validation, uuencoding, or checksums.
- Use streaming compression/decompression libraries instead of implementing additional compression algorithms; do not shell out to compressors from the safe extraction path.
- Preserve existing Rust archive behavior and GNU 4.15.2 interoperability for supported options and combinations.
- Never execute an unrecognized archive command in ordinary `unshar`; arbitrary shell execution requires the existing explicit `--unsafe-execute` opt-in and warning.
- Stage extracted files until decoding, integrity checks, and resource-limit checks succeed; never replace an existing destination before validation completes.
- Keep user-provided archive paths confined to the selected extraction directory, including when symlinks or concurrent filesystem changes are involved.

## Review Focus

- Malformed, truncated, or trailing compressed data: reject it and leave an existing destination unchanged; test in `core/tests/compression.rs` and `unshar/tests/cli.rs`.
- Shell metacharacters, unknown commands, and malformed GNU shell syntax: reject without execution in the safe path; test in `unshar/tests/cli.rs`.
- Large or highly expanding compressed members, excessive archive entries, and oversized lines: stop at documented limits without unbounded allocation or disk use; test in `unshar/tests/cli.rs`.
- Traversal paths and symlink/race attempts beneath the extraction root: refuse writes outside the root; test in `unshar/tests/cli.rs` on each supported platform.
- Conflicting or incomplete option combinations and missing external GNU compatibility tools: report a useful error or a clear test skip, not success-shaped output; test in both CLI integration suites.

---

## File Map

- `core/src/compression.rs` (new): shared streaming compression/decompression API for gzip, bzip2, and xz.
- `core/src/presets.rs` (new): shared, bounded reader/writer for documented sharutils option-preset files.
- `core/src/gzip.rs`: remove the hand-written DEFLATE implementation after callers and tests move to the compression API.
- `core/Cargo.toml`, `Cargo.lock`: declare the compression dependencies and lock their resolved versions.
- `core/tests/compression.rs` (new), `core/tests/presets.rs` (new), and `core/tests/gzip.rs`: cover streaming, round trips, external compatibility, presets, and invalid streams.
- `shar/src/main.rs`, `shar/tests/archive.rs`: complete option handling and archive generation.
- `unshar/src/main.rs`, `unshar/tests/cli.rs`: extend safe archive parsing, extraction, options, and boundary tests.
- `README.md`, `docs/man/invoke-shar.md`, `docs/man/invoke-unshar.md`: document implemented behavior, dependency requirements, limits, and safety boundaries.

## Tasks

### Task 1: Replace custom gzip with shared streaming compression

**Files:**
- Create: `core/src/compression.rs`
- Modify: `core/src/lib.rs`
- Modify: `core/src/gzip.rs`
- Modify: `core/Cargo.toml`
- Modify: `Cargo.lock`
- Create: `core/tests/compression.rs`
- Modify: `core/tests/gzip.rs`

**Interfaces:**
- Produce `CompressionFormat::{Gzip, Bzip2, Xz}`.
- Produce `compression::compress(format: CompressionFormat, input: &mut impl Read, output: &mut impl Write, level: u8) -> io::Result<()>`.
- Produce `compression::decompress(format: CompressionFormat, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()>`.
- Require levels 1 through 9 and return explicit errors for invalid levels, malformed streams, checksum failures, truncation, and I/O failures. The decoder must not consume bytes beyond one compressed member; callers remain responsible for staging output until decompression succeeds and for checking that no unexpected trailing data remains.

- [x] **Step 1: Add focused tests** for empty and multi-buffer payload round trips in all three formats, invalid levels, truncated input, corrupted checksums, trailing bytes, and GNU-produced streams when the matching GNU tool is installed.
- [x] **Step 2: Run `cargo test -p sharutils-core`** and confirm the new compression API tests fail before implementation.
- [x] **Step 3: Add the three crates and implement the streaming API** with explicit encoder finalization and decoder errors. Prefer their Rust/bundled backends over requiring separately installed compressor executables; record any unavoidable platform build requirement.
- [x] **Step 4: Move existing gzip callers to the new API and remove the in-house DEFLATE implementation** without changing gzip archive behavior.
- [x] **Step 5: Run `cargo test -p sharutils-core`** and confirm all round-trip, malformed-input, trailing-data, and available GNU interoperability cases pass.

### Task 2: Complete `shar` compression, input-mode, and split behavior

**Files:**
- Modify: `shar/src/main.rs`
- Modify: `shar/tests/archive.rs`
- Modify: `core/src/split_archive.rs` only if a shared framing change is required

**Interfaces:**
- Accept `-C/--compactor` values `none`, `gzip`, `bzip2`, and `xz`; retain `-z` as the gzip alias and apply `-g/--level-of-compression` to the selected compressor.
- Compressed members are always uuencoded and carry unambiguous format metadata that both the shell script and safe `unshar` parser can identify.
- Support `-p/--intermix-type` as a per-input mode switch; retain existing single-mode behavior when it is absent.
- Keep `-l/--whole-size-limit` and `-L/--split-size-limit` distinct: whole-size parts unpack independently; split-size parts are ordered and may span member data.

- [x] **Step 1: Add CLI tests** for gzip, bzip2, and xz shell extraction; per-file mode changes; size suffix/range validation; output-prefix `%` formatting; and the documented incompatible-option combinations.
- [x] **Step 2: Run the targeted `shar` tests** and confirm each new behavior fails before implementation.
- [x] **Step 3: Route compression through `sharutils_core::compression`** and emit each compressed member in a format that GNU shell tools can decode, retaining the existing integrity checks and `-P` temporary-file behavior.
- [x] **Step 4: Implement intermixed input modes, output-prefix formatting, and the specified whole/split size semantics**; reject invalid combinations before creating output files.
- [x] **Step 5: Add regression tests** for compressed archives combined with `-P`, splitting, force-prefix, and vanilla mode; assert supported cases extract correctly and unsupported combinations fail without leaving partial output.
- [x] **Step 6: Run `cargo test -p shar --test archive`** and confirm all `shar` archive tests pass.

### Task 3: Complete `shar` headers, overwrite policy, and option presets

**Files:**
- Create: `core/src/presets.rs`
- Modify: `core/src/lib.rs`
- Create: `core/tests/presets.rs`
- Modify: `shar/src/main.rs`
- Modify: `shar/tests/archive.rs`
- Modify: `docs/man/invoke-shar.md`

**Interfaces:**
- Implement `-a/--net-headers` with its required `-n/--archive-name` and `Submitted-by`/`Archive-name` output; preserve validated header values.
- Implement `-X/--query-user` as an interactive overwrite policy using `/dev/tty` when available; reject it with vanilla operation.
- Implement the documented quiet, timestamp, translation, and internationalization option behaviors, including aliases.
- Implement the documented version modes and text-domain-directory output; `--more-help` may use a pager only through a safely spawned command and must fall back to ordinary help when no pager is available.
- Provide shared preset read/write helpers for `$HOME/.sharrc`, `-r/--load-opts`, `-R/--save-opts`, and `--no-load-opts`. Support the documented key/value entries, continuations, command sections, and XML-style compound values for both `shar` and `unshar`; do not add a generic CLI or configuration dependency. Apply HOME presets first, explicit `-r` files in command-line order, then command-line options; `-R FILE` saves to `FILE` and `-R` without a value saves to `$HOME/.sharrc`.

- [ ] **Step 1: Add core preset parser tests** for key/value separators, continuations, `[SHAR]`/`[UNSHAR]` and `<?program ...>` sections, XML compound values, mixed-section-style rejection, malformed input, and `$HOME` as a file or directory.
- [ ] **Step 2: Run `cargo test -p sharutils-core`** and confirm the new preset tests fail before implementation.
- [ ] **Step 3: Implement bounded shared preset parsing and saving** in `core/src/presets.rs`, including explicit errors for invalid or oversized configuration input.
- [ ] **Step 4: Add `shar` CLI tests** for mail headers and required-option errors; overwrite approval, refusal, and unavailable-terminal behavior; version/help aliases and modes; text-domain output; precedence; repeated loads; `--no-load-opts`; and saved presets.
- [ ] **Step 5: Run the targeted `shar` tests** and confirm the new header, prompt, and preset cases fail before implementation.
- [ ] **Step 6: Implement and validate header and interactive overwrite behavior** without changing the existing non-interactive safe default.
- [ ] **Step 7: Integrate presets in `shar`** with command-line values overriding presets; reject unknown, malformed, or invalid preset values with the option name and source file in the error.
- [ ] **Step 8: Implement the remaining documented message, quiet, version, help, translation, and text-domain behaviors** while keeping the generated archive’s default messages compatible with the existing format.
- [ ] **Step 9: Update the `shar` man page** to distinguish implemented options from unsupported legacy AutoOpts features and document config precedence.
- [ ] **Step 10: Run `cargo test -p shar --test archive`** and confirm the complete targeted suite passes.

### Task 4: Safely recognize GNU-generated archives and compressed members

**Files:**
- Modify: `unshar/src/main.rs`
- Modify: `unshar/tests/cli.rs`

**Interfaces:**
- Extend the default parser to recognize the documented, tested GNU sharutils 4.15.2 archive constructs emitted by the supported `shar` options, without invoking a shell or interpreting arbitrary commands.
- Continue to reject any unrecognized operation in safe mode with an explicit unsupported-archive error.
- Decode gzip, bzip2, and xz members through `sharutils_core::compression`; validate the complete compressed stream and archive checks before committing a staged output file.
- Keep `--unsafe-execute` as the only path that invokes `sh`; preserve its warning, shell-status handling, and split behavior.

- [ ] **Step 1: Add golden integration cases** generated by GNU sharutils 4.15.2 for supported text, uuencoded binary, directory, timestamp, and compressed-member forms; verify the default mode extracts the expected bytes and metadata without running a shell.
- [ ] **Step 2: Add negative tests** containing arbitrary shell commands, command substitutions, malformed quoting, unsupported constructs, and compressed corruption; assert safe mode rejects them and leaves destinations unchanged.
- [ ] **Step 3: Run the new `unshar` tests** and confirm they fail before implementation; compatibility tests must skip with an explicit diagnostic if the exact GNU utilities are unavailable.
- [ ] **Step 4: Extend the parser as a narrow grammar of known archive operations** and dispatch recognized operations to existing staging, path validation, checksum, timestamp, link, and decode helpers. Do not use shell-pattern heuristics as authorization to execute or interpret commands.
- [ ] **Step 5: Add decompression staging and trailing-data checks**; enforce an output limit while streaming and do not commit a member until all integrity validation succeeds.
- [ ] **Step 6: Run `cargo test -p unshar --test cli`** and verify supported GNU archives extract while all unknown or malformed command forms remain rejected.

### Task 5: Complete `unshar` input options and extraction boundaries

**Files:**
- Modify: `unshar/src/main.rs`
- Modify: `unshar/Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `unshar/tests/cli.rs`
- Modify: `docs/man/invoke-unshar.md`

**Interfaces:**
- Support the documented `-d`, `-c/-f`, `-E`, and `-e` behaviors for safe input scanning where compatible with the restricted parser; keep `-D/--debug` limited to explicit unsafe execution.
- Integrate the shared preset reader/writer for `$HOME/.sharrc`, `-r/--load-opts`, `-R/--save-opts`, and `--no-load-opts`, using the `UNSHAR` section and HOME, explicit-file, then command-line precedence.
- Process stdin and multiple files consistently; split on complete matching lines and process each recognized archive in order.
- Enforce safe-mode limits of 64 KiB per line, 100,000 archive members, 64 path components, 4 GiB per decompressed member, and 16 GiB total expanded output. Check limits before allocating or committing additional data; stream the archive input rather than buffering it all.
- Use capability-based directory operations for extraction writes and symlink handling so validation and file creation remain rooted beneath the selected directory despite concurrent path changes. Preserve platform-specific support only where the implementation can enforce the same containment invariant.

- [ ] **Step 1: Add tests** for stdin/multiple files, concatenated archives, line-based split boundaries, option conflicts, preset precedence and save/load, each resource limit, pre-existing symlink components, and a concurrent path-replacement attempt where the platform supports it.
- [ ] **Step 2: Run the targeted `unshar` tests** and confirm the new cases fail before implementation.
- [ ] **Step 3: Implement safe scanning and splitting** for supported archive syntax; reject `-D` outside `--unsafe-execute` rather than silently ignoring it.
- [ ] **Step 4: Add and enforce the stated resource limits** in the reader, archive parser, and decompressor without reading complete unbounded inputs into memory.
- [ ] **Step 5: Add `cap-std` for rooted filesystem operations** and route staged file, directory, and symlink creation through the selected directory capability. If a target platform cannot enforce containment, reject the affected operation rather than claiming it is safe.
- [ ] **Step 6: Update the `unshar` man page and README** with safe-mode GNU coverage, explicit unsafe-execution behavior, platform limits, and resource bounds.
- [ ] **Step 7: Run `cargo test -p unshar --test cli`** and verify both safety and supported extraction cases pass.

### Task 6: Lock the compatibility contract and verify the workspace

**Files:**
- Modify: `README.md`
- Modify: `docs/man/invoke-shar.md`
- Modify: `docs/man/invoke-unshar.md`
- Modify: `shar/tests/archive.rs`
- Modify: `unshar/tests/cli.rs`

- [ ] **Step 1: Build a CLI compatibility matrix** from the two man pages covering every documented option, alias, prerequisite, prohibition, and supported combination; mark deliberately unsupported legacy behavior explicitly rather than implying full GNU parity.
- [ ] **Step 2: Add paired round-trip cases** for all documented `shar` member kinds and compression formats through safe `unshar`, plus GNU-created archive extraction and GNU extraction of Rust-created archives where applicable.
- [ ] **Step 3: Run `cargo fmt --all -- --check` and `cargo test --workspace`**; confirm formatting and all unit, integration, and compatibility tests pass (with explicit skips only for missing/wrong-version GNU tools).
- [ ] **Step 4: Run `cargo clippy --workspace --all-targets -- -D warnings -A clippy::unnecessary_map_or -A clippy::manual_strip`**; confirm there are no new warnings beyond these known baseline core lints.
- [ ] **Step 5: Review the README/man-page support matrix against the tests**, run `git diff --check`, and commit the implementation in focused conventional commits.

The README update in this task also replaces the old blanket zero-runtime-dependency claim with the revised policy: use the standard library for small functionality and accept focused runtime crates where they avoid reimplementing complex formats such as compression.
