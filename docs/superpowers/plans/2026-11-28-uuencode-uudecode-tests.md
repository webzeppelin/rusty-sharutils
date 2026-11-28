# uuencode and uudecode test harness Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add standard-library-only unit, CLI integration, round-trip, and GNU compatibility tests for uuencode and uudecode.

**Architecture:** Keep encoder algorithm tests in `sharutils-core`, and CLI workflow/oracle tests in each command crate's `tests/` directory. GNU comparisons are conditional on launching the system GNU binaries; Rust uudecode expectations stay active to expose the current placeholder.

**Tech Stack:** Rust 2024, Cargo test harness, `std::process`, `std::fs`, `std::io`.

**Spec:** `docs/superpowers/specs/2026-11-28-uuencode-uudecode-tests-design.md`

## Global Constraints

- Use only the Rust standard library.
- Do not add error-case tests or implement uudecode in this change.
- Run GNU-oracle cases only with GNU sharutils 4.15.2; otherwise skip them with a diagnostic.
- Keep Rust uudecode tests active despite the current placeholder.

## Review Focus

- Empty, 1-, 2-, 3-, 44-, 45-, and 46-byte inputs: pin block padding and line boundaries in core and command tests.
- All byte values and deterministic long payloads: pin binary preservation and GNU output parity in round-trip and compatibility tests.
- Traditional, base64, and encoded-filename headers: pin format and filename/mode handling in encoder compatibility tests.
- File input versus standard input: pin both command workflows in CLI integration tests.
- GNU-produced classic/base64 streams and Rust-produced streams: pin both decode directions, including Rust uudecode's currently unimplemented behavior.

---

### Task 1: Core Encoder Unit Tests

**Files:**
- Modify: `core/src/lib.rs`

**Interfaces:**
- Consumes: `uuencode_block`, `base64_encode_block`, `encode`, `write_uuencode_header`, `write_uuencode_trailer`.
- Produces: `#[cfg(test)]` unit cases for exact block output and empty/boundary stream output.

- [ ] Add tests for known traditional and base64 blocks, including one- and two-byte tails, and run `cargo test -p sharutils-core`.
- [ ] Add streaming tests for lengths 0, 1, 2, 3, 44, 45, and 46, asserting encoded line lengths and expected trailers; run the same package tests.

### Task 2: uuencode CLI and GNU Compatibility Tests

**Files:**
- Create: `uuencode/tests/compatibility.rs`

**Interfaces:**
- Consumes: Cargo's `CARGO_BIN_EXE_uuencode`, system `uuencode`, and standard-library process/filesystem APIs.
- Produces: process helpers with isolated temporary directories and test cases for stdin/file input, classic/base64 output, encoded filenames, modes, boundaries, and GNU output comparisons.

- [ ] Add deterministic CLI tests covering stdin and file input plus classic/base64/encoded-filename output; run `cargo test -p uuencode --test compatibility`.
- [ ] Add conditional GNU oracle cases comparing Rust output with GNU 4.15.2 for empty, boundary, binary, and deterministic long inputs; run the targeted test binary.

### Task 3: uudecode CLI and Compatibility Tests

**Files:**
- Create: `uudecode/tests/compatibility.rs`

**Interfaces:**
- Consumes: Cargo's `CARGO_BIN_EXE_uudecode`, `sharutils-core` encoding APIs, system `uuencode`/`uudecode`, and standard-library process/filesystem APIs.
- Produces: CLI decode and bidirectional round-trip expectations for GNU and Rust streams, including explicit output-path and stdout cases.

- [ ] Add tests for GNU classic/base64 streams decoded by Rust uudecode and Rust-produced streams decoded by GNU; run `cargo test -p uudecode --test compatibility`.
- [ ] Add multi-boundary and binary round trips with file and stdin/stdout paths; run the targeted test binary and retain failures that identify placeholder behavior.

### Task 4: Workspace Verification

**Files:**
- No additional files.

**Interfaces:**
- Consumes: test suites from Tasks 1–3.
- Produces: recorded verification outcomes for the focused suites and formatting.

- [ ] Run `cargo fmt --all -- --check`.
- [ ] Run `cargo test -p sharutils-core -p uuencode -p uudecode`; report any expected uudecode behavior failures separately from harness/build failures.
