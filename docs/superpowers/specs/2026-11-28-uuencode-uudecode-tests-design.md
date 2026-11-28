# uuencode and uudecode implementation design

## Intent

Complete the Rust uuencode/uudecode workflow and make the commands interoperable
with GNU sharutils 4.15.2. The work fixes encoded-filename padding, implements
streaming decode support, exercises both commands with compatibility and
round-trip tests, and applies the workspace Rust formatter.

## Goals

- Decode classic uuencoding and GNU base64 streams, including encoded filenames.
- Let `uudecode` read stdin or multiple input files, honor `--output-file` for a
  single input, write `-` and `/dev/stdout` to stdout, and apply safe file modes.
- Keep core parsing/decoding independent of CLI file handling and use only
  `std`.
- Verify GNU-produced data decodes in Rust, Rust-produced data decodes in GNU,
  and Rust encoding round-trips through Rust decoding for deterministic binary
  payloads and boundary lengths.
- Reformat Rust sources using `cargo fmt --all`.

## Non-goals

- No external runtime or test dependencies.
- No compression formats, MIME variants beyond GNU's `begin-base64`, or
  configuration-preset redesign.
- Do not alter unrelated command behavior beyond formatting.

## Approaches

- **Core decoder API (selected):** Add public header-reading and body-decoding
  functions to `sharutils-core`; keep input/output paths and permissions in the
  `uudecode` CLI. This follows the repository's separation-of-concerns design
  and enables unit and round-trip tests without spawning binaries.
- **CLI-only decoder:** Put parsing, decoding, and filesystem behavior in
  `uudecode/src/main.rs`. This is initially direct but would leave the shared
  core without a reusable decoder and make byte-level tests harder.
- **Buffer entire encoded files before decoding:** Simplifies output selection
  but scales memory with input size and conflicts with the project's streaming
  requirement.

## Architecture and behavior

- Add a `sharutils_core::uudecode` module with a public decoded-header type,
  `read_header<R: BufRead>`, and `decode_body<R: BufRead, W: Write>`.
- Header parsing scans leading text for `begin`, `begin-base64`, `begin-encoded`,
  `begin-base64-encoded`, or GNU's alternate `begin-encoded-base64` ordering;
  it parses the octal mode and filename and decodes padded Base64 filenames.
  The body decoder consumes only the payload and its corresponding terminator,
  leaving trailing text unread.
- Classic payload decoding honors the count character for each line and the
  `end` terminator; base64 decoding handles GNU line wrapping and `====`.
- The CLI chooses header filename or explicit output path before streaming the
  body. It treats `-` and `/dev/stdout` as stdout destinations, masks unsafe
  mode bits, supports `--ignore-chmod`, and rejects `--output-file` with more
  than one input.
- Fix `base64_encode_filename` to retain RFC 4648 padding; GNU 4.15.2 rejects
  the current unpadded header for filenames whose byte length is not divisible
  by three.
- Preserve existing GNU test oracles. Add core round-trip cases covering empty,
  short, 45-byte boundary, all-byte-value, and deterministic longer payloads
  in both encodings.

## Constraints

- GNU reference files are in `ref-src/sharutils-4.15.2`; use them as behavioral
  guidance, not as code to copy.
- GNU compatibility tests require GNU sharutils 4.15.2 and skip with a
  diagnostic when those exact commands are unavailable.
- All Rust sources must pass `cargo fmt --all`.
