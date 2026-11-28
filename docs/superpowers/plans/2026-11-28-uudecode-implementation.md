# uuencode and uudecode Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Rust `uuencode` and `uudecode` interoperable with GNU sharutils 4.15.2, with a reusable streaming decoder, comprehensive compatibility tests, and Rust round-trip coverage.

**Architecture:** Keep byte-level encoding and decoding in `sharutils-core`; let the `uudecode` CLI own input/output paths and file permissions. Use the existing process-level GNU compatibility suites as behavioral tests, add deterministic core round trips, and finish by formatting the Rust workspace.

**Tech Stack:** Rust 2024, Cargo, `std::io`, `std::fs`, `std::process`.

**Spec:** `docs/superpowers/specs/2026-11-28-uuencode-uudecode-tests-design.md`

## Global Constraints

- Use only the Rust standard library.
- GNU compatibility tests require GNU sharutils 4.15.2; skip with a diagnostic when those exact commands are unavailable.
- Keep core parsing/decoding independent of CLI file handling and use streaming I/O.
- GNU reference files are in `ref-src/sharutils-4.15.2`; use them as behavioral guidance, not as code to copy.
- Run `cargo fmt --all` and verify the full workspace tests.

## Review Focus

- Padded encoded filenames of lengths both divisible and not divisible by three: test `base64_encode_filename("filename") == "ZmlsZW5hbWU="` and keep GNU encoded-filename interoperability cases in Task 1.
- Leading text, CRLF line endings, trailing text, and both GNU header-option orders: test header scanning and body termination in Task 2.
- Classic and base64 bodies with empty, partial, and 45-byte boundary lines: test both decoders and exact bytes in Task 2.
- Empty, binary/all-byte-value, and deterministic longer payloads: test bidirectional codec round trips in Task 4.
- Multiple inputs, stdin, explicit output, stdout destinations, and mode handling: preserve and run the CLI compatibility cases in Task 3.

---

### Task 1: GNU-Compatible Filename Padding

**Files:**
- Modify: `core/src/lib.rs`
- Test: `uuencode/tests/compatibility.rs`

**Interfaces:**
- Consumes: `base64_encode_filename(&str) -> String` and existing `uuencode` compatibility helpers.
- Produces: RFC 4648-padded filename encoding accepted by GNU sharutils.

- [ ] **Step 1: Add a failing unit test** asserting `base64_encode_filename("filename")` is `"ZmlsZW5hbWU="`; run `cargo test -p sharutils-core base64_encode_filename`.
- [ ] **Step 2: Remove the padding trim in `base64_encode_filename`** while retaining the existing encoder and UTF-8 conversion behavior.
- [ ] **Step 3: Run the focused core and GNU compatibility tests** with `cargo test -p sharutils-core` and `cargo test -p uuencode --test compatibility`; all filename interoperability cases must pass.

### Task 2: Streaming Decoder in `sharutils-core`

**Files:**
- Create: `core/src/uudecode.rs`
- Modify: `core/src/lib.rs`

**Interfaces:**
- Consumes: Existing encoding helpers and the Rust standard library's `BufRead`, `Read`, and `Write`.
- Produces:
  - `pub enum Encoding { Uu, Base64 }`
  - `pub struct Header { pub mode: u32, pub filename: String, pub encoding: Encoding }`
  - `pub fn read_header<R: BufRead>(reader: &mut R) -> io::Result<Header>`
  - `pub fn decode_body<R: BufRead, W: Write>(reader: &mut R, header: &Header, output: &mut W) -> io::Result<()>`

- [ ] **Step 1: Add failing module tests** for `read_header` scanning leading text and parsing classic, base64, and encoded-filename headers in both GNU option orders; assert mode, decoded filename, and encoding.
- [ ] **Step 2: Run the focused tests** with `cargo test -p sharutils-core uudecode`; confirm the new module/API is missing.
- [ ] **Step 3: Add the public `uudecode` module** and implement the header type/parser, recognizing GNU `begin`, `begin-base64`, `begin-encoded`, `begin-base64-encoded`, and `begin-encoded-base64` forms with octal mode parsing.
- [ ] **Step 4: Add failing body tests** for classic and base64 payloads, including partial lines, CRLF, and stopping at their terminators without consuming trailing text.
- [ ] **Step 5: Implement `decode_body`** to decode classic count-prefixed 6-bit lines and GNU base64 lines incrementally, returning I/O errors for malformed input without buffering the complete payload.
- [ ] **Step 6: Run `cargo test -p sharutils-core`;** header and body tests must pass.

### Task 3: `uudecode` CLI Workflow

**Files:**
- Modify: `uudecode/src/main.rs`
- Modify: `uudecode/tests/compatibility.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `sharutils_core::uudecode::{read_header, decode_body, Header}` from Task 2 and the existing CLI option parser.
- Produces: A working CLI for stdin/files, decoded header filenames, explicit output paths, stdout, multiple inputs, and mode preservation.

- [ ] **Step 1: Extend CLI compatibility coverage** with explicit `-` stdin input and both stdout destination spellings; retain existing cases for GNU classic/base64 inputs, Rust streams decoded by GNU, header/explicit output paths, multiple inputs, and mode bits. Do not add chmod-failure tests because error-case coverage remains out of scope.
- [ ] **Step 2: Run `cargo test -p uudecode --test compatibility`;** identify failures in the current placeholder behavior.
- [ ] **Step 3: Implement input selection** so no file arguments or `-` read stdin, while named inputs are processed independently.
- [ ] **Step 4: Implement output selection and streaming** so `--output-file` overrides the header filename, `-` and `/dev/stdout` write to stdout, and ordinary header filenames create files.
- [ ] **Step 5: Apply the header's permission bits to created files** unless `--ignore-chmod` is set; surface filesystem and decoding failures through the existing CLI error path.
- [ ] **Step 6: Update README command status/usage** to describe the now-implemented decoder, then run `cargo test -p uudecode --test compatibility`; all Rust CLI and GNU interoperability cases must pass.

### Task 4: Core Encoder/Decoder Round Trips

**Files:**
- Create: `core/tests/roundtrip.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `encode`, `write_uuencode_header`, `write_uuencode_trailer`, and Task 2's `read_header` and `decode_body`.
- Produces: Deterministic Rust-to-Rust round-trip coverage for both encodings.

- [ ] **Step 1: Add a round-trip helper** that writes a header, calls `encode`, writes the matching trailer, parses the resulting header, and decodes the body.
- [ ] **Step 2: Add tests for both encodings** over lengths `0, 1, 2, 3, 44, 45, 46, 256, 1024`, asserting decoded bytes equal the original payload; include all 256 byte values and a deterministic longer pattern.
- [ ] **Step 3: Run `cargo test -p sharutils-core --test roundtrip`;** every encoding/length combination must pass.
- [ ] **Step 4: Update README test coverage wording** to include the new Rust round-trip tests.

### Task 5: Formatting and Workspace Verification

**Files:**
- Format Rust files across the workspace with Cargo.

**Interfaces:**
- Consumes: Completed Tasks 1–4.
- Produces: Formatted sources and green workspace test results.

- [ ] **Step 1: Run `cargo fmt --all`** to resolve the existing formatting differences and format the new implementation/tests.
- [ ] **Step 2: Run `cargo fmt --all -- --check`;** expect no formatting diff.
- [ ] **Step 3: Run `cargo test --workspace`;** expect all unit, integration, round-trip, and GNU compatibility tests to pass or report the documented GNU skip.
