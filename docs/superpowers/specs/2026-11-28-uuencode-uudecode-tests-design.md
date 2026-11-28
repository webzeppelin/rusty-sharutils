# uuencode and uudecode test harness design

## Intent

Add focused unit, CLI integration, round-trip, and GNU sharutils 4.15.2
compatibility tests for uuencode and uudecode, using only the Rust standard
library. Compatibility tests should require GNU sharutils 4.15.2 and skip with
a clear message when those commands are unavailable or have a different
identity/version.

## Goals and non-goals

- Cover traditional uuencoding, base64 encoding, encoded filenames, input
  boundary lengths, binary data, file and standard-input workflows, and decoded
  output and permissions where portable.
- Keep tests executable through Cargo and avoid new dependencies.
- Do not add error-case tests or implement missing command functionality in
  this change. Tests for unsupported uudecode behavior may fail until that
  implementation is completed.

## Approaches

- **Tests only (chosen):** Add unit and process-level tests that expose gaps in
  current behavior while checking GNU compatibility. This directly addresses
  the requested harness without broadening product scope.
- **Decoder plus tests:** Implement uudecode along with its suite. This would
  make passing end-to-end coverage possible now, but changes the requested
  scope from testing to feature implementation.
- **Checked-in GNU output fixtures:** Avoid runtime GNU requirements, but the
  fixtures would be narrower and harder to extend than comparing against the
  installed GNU 4.15.2 tools.

## Constraints and remaining calls

Use temporary test directories and process helpers built from `std`; don't
depend on `/ref-src` because it is not present in the workspace. Skip only
GNU-oracle cases when GNU sharutils 4.15.2 cannot be launched. Keep tests for Rust
uudecode active so the current placeholder is reported rather than hidden.
