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

## First-Pass Results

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

## Follow-up: Decoder Ratios

The reported 1 MiB classic decoder ratio below 1 reproduced locally (4.523 ms
Rust vs. 4.146 ms GNU in a 9-pair run). Adding a second output staging buffer
on top of the CLI's existing `BufWriter` reduced sink calls in a direct-writer
test but did not improve the command benchmark, so that extra copy was removed.

The GNU classic decoder transforms quartets directly into buffered output.
The Rust classic loop had built a temporary three-byte array, copied it into a
second line buffer, and computed a per-quartet remaining-byte count. It now
decodes directly into the reusable input-line vector. The Base64 fast path
similarly decodes complete, quartet-aligned lines in place, avoiding a
per-line decoded vector and pending-buffer copy; the existing fallback remains
for lines whose wrapping splits a quartet.

The final 15-pair release benchmark produced positive Rust/GNU ratios in all
12 scenarios:

| Operation | Format | Payload | Rust median | GNU median | Ratio |
|---|---|---:|---:|---:|---:|
| uuencode | classic | 1 KiB | 0.920 ms | 1.467 ms | 1.594 |
| uudecode | classic | 1 KiB | 0.903 ms | 1.563 ms | 1.731 |
| uuencode | Base64 | 1 KiB | 0.832 ms | 1.430 ms | 1.719 |
| uudecode | Base64 | 1 KiB | 0.912 ms | 1.501 ms | 1.646 |
| uuencode | classic | 10 KiB | 0.845 ms | 1.478 ms | 1.749 |
| uudecode | classic | 10 KiB | 0.945 ms | 1.547 ms | 1.637 |
| uuencode | Base64 | 10 KiB | 0.847 ms | 1.466 ms | 1.732 |
| uudecode | Base64 | 10 KiB | 0.936 ms | 1.527 ms | 1.631 |
| uuencode | classic | 1 MiB | 2.959 ms | 3.891 ms | 1.315 |
| uudecode | classic | 1 MiB | 3.615 ms | 4.049 ms | 1.120 |
| uuencode | Base64 | 1 MiB | 3.048 ms | 3.915 ms | 1.284 |
| uudecode | Base64 | 1 MiB | 4.419 ms | 4.543 ms | 1.028 |

These are host-specific measurements, not guarantees; the 1 MiB Base64
decoder lead is narrow and can vary with system load.
A fresh 9-pair run also measured positive ratios in all 12 scenarios,
including 1 MiB classic decode at 3.685 ms Rust vs. 4.013 ms GNU (1.089),
and Base64 decode at 4.186 ms vs. 4.562 ms (1.090).
