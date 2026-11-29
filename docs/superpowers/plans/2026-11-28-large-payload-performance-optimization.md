# Large-Payload Performance Optimization Plan

> **For agentic workers:** Execute this plan task-by-task and verify the stated tests and benchmark before claiming completion.

**Goal:** Reduce large-payload runtime for Rust `uuencode` and `uudecode` without changing GNU-compatible output or streaming behavior.

**Architecture:** Keep the existing 45-byte classic uuencode record format, but read larger input blocks and batch encoded output. Decode classic records into one line buffer rather than writing each 3-byte group, buffer CLI output, and reuse Base64 line/decoded scratch allocations.

**Tech Stack:** Rust standard library only; GNU sharutils 4.15.2 for compatibility and performance comparison.

## Baseline and Causes

Latest release benchmark on this host (nine measured pairs, medians):

| Operation | Format | Payload | Rust | GNU |
|---|---|---:|---:|---:|
| uuencode | classic | 1 MiB | 37.043 ms | 4.524 ms |
| uuencode | Base64 | 1 MiB | 37.245 ms | 4.650 ms |
| uudecode | classic | 1 MiB | 299.254 ms | 4.416 ms |
| uudecode | Base64 | 1 MiB | 26.927 ms | 4.762 ms |

The encoder reads 45 bytes per `Read::read` and writes each line in several
separate calls. The classic decoder calls `write_all` for each 3-byte
quartet, potentially making roughly 350,000 writes for a 1 MiB payload.
Base64 decoding allocates new line and decoded vectors repeatedly. GNU's
reference paths use buffered `fread`/`fwrite` and stdio output buffering.
Small-input timings are dominated by process startup.

## Constraints

- Preserve byte-for-byte classic and Base64 compatibility.
- Keep processing streaming; do not load complete input or output files into memory.
- Correctly handle legal short reads from any `Read` implementation.
- Keep runtime dependencies at zero and retain explicit I/O error reporting.
- Compare before/after using the existing release benchmark, without flaky performance thresholds in tests.

## Tasks

### Task 1: Batch uuencode input and output

- Add a short-read `Read` test that currently truncates data, and verify classic and Base64 output round-trips the full input.
- Read larger fixed-size chunks, carry incomplete 45-byte records across reads, and encode the final partial record only after confirmed EOF.
- Assemble encoded records in reusable buffers and write them in larger batches.
- Run core round-trip and GNU uuencode compatibility tests.

### Task 2: Batch uudecode output

- Add a classic decoder test that verifies decoded bytes and counts writes at line granularity rather than per quartet.
- Decode each classic line into a 45-byte buffer and write the completed line once.
- Reuse Base64 input-line and decoded-output buffers instead of allocating them on each line.
- Buffer CLI output for files and stdout, explicitly flush it, and preserve mode/error behavior.
- Run core, round-trip, and GNU uudecode compatibility tests.

### Task 3: Measure and verify

- Run formatting, all workspace tests, and targeted Clippy.
- Run the release benchmark with GNU sharutils 4.15.2 and compare all 12 operation/format/size scenarios to the baseline.
- Confirm generated output remains byte-compatible and report observed large-payload changes without treating host-specific timings as guarantees.

## Results

The 9-pair release benchmark after the changes produced these 1 MiB medians:

| Operation | Format | Rust before | Rust after | GNU after |
|---|---|---:|---:|---:|
| uuencode | classic | 37.043 ms | 3.211 ms | 4.185 ms |
| uuencode | Base64 | 37.245 ms | 3.388 ms | 4.357 ms |
| uudecode | classic | 299.254 ms | 4.861 ms | 4.288 ms |
| uudecode | Base64 | 26.927 ms | 4.730 ms | 4.833 ms |

Rust is now about 11x faster for both encoder formats, about 62x faster for
classic decoding, and about 5.7x faster for Base64 decoding than its baseline.
At 1 MiB it is faster than GNU for both encoders and Base64 decoding; classic
decoding is about 13% slower than GNU's median. Host-dependent timings are
not performance guarantees.

`cargo fmt --all -- --check` and `cargo test --workspace` pass, including GNU
compatibility tests. Strict workspace Clippy reports two pre-existing
`sharutils-core` lints in the option parser (`unnecessary_map_or` and
`manual_strip`); neither location is changed by this work. Clippy passes with
those two lints allowed and all other warnings denied.
