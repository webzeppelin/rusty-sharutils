# Command Performance Benchmarks Design

## Intent

Measure end-to-end wall-clock performance of the Rust `uuencode` and
`uudecode` commands against GNU sharutils 4.15.2. The results are intended
to characterize relative performance, not to serve as a strict CI gate.

## Goals and constraints

- Cover 1 KiB, 10 KiB, and 1024 KiB binary payloads.
- Measure classic uuencode and Base64 modes for both commands.
- Run several sequential samples per tool and alternate which tool runs
  first, reducing order-related host-state bias.
- Verify output correctness outside the timed interval.
- Keep runtime dependencies at zero; require GNU sharutils 4.15.2 for
  comparisons.
- Generate deterministic input files at runtime rather than checking in
  large binary fixtures.

## Approaches

- **Criterion around subprocesses:** provides statistical tooling but adds
  a development dependency and is oriented toward in-process benchmarks.
- **Shell benchmark script:** is lightweight but makes portable process
  control, correctness checks, and structured summaries less consistent.
- **Chosen: standard-library Rust benchmark runner:** explicitly times the
  real command-line programs, runs paired samples in alternating order,
  verifies the decoded and encoded outputs, and reports medians, ranges,
  throughput, and relative speed.

## Design

Add a small workspace package that accepts the Rust executable paths and
locates GNU `uuencode`/`uudecode` on `PATH`. It generates deterministic
payloads of the three exact sizes in a temporary directory. For each size
and encoding format, it compares encoder output and then decodes the same
GNU-generated stream with both decoders. Timed runs write to separate
temporary files; correctness checks run outside the measured interval.
The runner performs warmup rounds, then a configurable number of measured
paired rounds (nine by default), alternating tool order. It prints a
machine-readable CSV summary, with median duration and MiB/s for each
command and relative GNU/Rust speed. The default is two warmup pairs and
nine measured pairs; at least three measured pairs are required. The
payload bytes follow a deterministic pattern, cycling through every byte
value, and are generated in a temporary directory rather than committed
as binary fixtures.

CSV rows include operation, format, payload byte count, measured run
count, Rust and GNU median/minimum/maximum milliseconds, Rust and GNU
MiB/s based on the unencoded payload size, and `rust_speedup_vs_gnu`
(GNU median divided by Rust median; values above 1 mean Rust was faster).
Encoder results are compared byte-for-byte, and each decoder's output is
verified against the source payload after timing. The benchmark includes
process startup and file I/O, so host and filesystem differences remain
part of the measured result.

README instructions will explain build prerequisites, default and custom
binary paths, the methodology, and the fact that results depend on the
host and filesystem.
