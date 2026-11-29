# unshar — safely unpack supported shell archives

## Synopsis

```text
unshar [-c|-f] [-d DIR] [-e|-E PATTERN] [-r FILE] [-R [FILE]]
       [--no-load-opts] [--unsafe-execute [-D]] [FILE...]
```

With no input files, `unshar` reads standard input. Input files are scanned for
archives, so email headers and other surrounding text may appear before,
between, or after archives. Multiple files and concatenated archives are
processed in order.

## Safe extraction (default)

The default parser does not run a shell. It accepts Rust-generated archives and
the tested GNU sharutils 4.15.2 text, uuencoded binary, directory, timestamp,
digest/size-check, gzip, bzip2, and xz forms. It rejects unknown shell commands,
unsupported syntax, malformed paths, and corrupt members. Archives using other
shell constructs require the explicit unsafe mode below.

Extracted files are staged until decoding and archive checks succeed. Existing
files are preserved unless `-c` or `-f` is supplied. File and directory
operations are rooted at the selected extraction directory; symbolic-link
components and paths escaping that directory are rejected. Relative symbolic
link members are supported on Unix.

Safe extraction enforces these limits per invocation, including across input
files:

| Limit | Maximum |
|---|---:|
| Archive line length | 64 KiB |
| Archive members | 100,000 |
| Path components | 64 |
| Expanded bytes per member | 4 GiB |
| Total expanded bytes | 16 GiB |

Temporary disk space is needed while validating and staging outputs. Split
archives that have not yet received all parts leave a private state directory
inside the extraction directory.

## Options

### `-d DIR`, `--directory=DIR`

Extract into the existing directory `DIR`. Archive member paths are relative to
that directory.

### `-c`, `--overwrite`; `-f`, `--force`

Allow replacing existing regular files. An archive's own overwrite setting
cannot override the safe default.

### `-E PATTERN`, `--split-at=PATTERN`; `-e`, `--exit-0`

Treat lines beginning with `PATTERN` as scan boundaries. `-e` uses `exit 0` as
the boundary. Archive framing is still validated by the safe parser, and
archives are detected while scanning each segment. `-e` and `-E` are mutually
exclusive.

### `--unsafe-execute`

Run archive commands through the system shell. This executes arbitrary code
with the current user's permissions; it has no sandbox or path-containment
protection. The program prints a warning before execution. Use only for
archives you fully trust.

### `-D`, `--debug`

Pass shell tracing to the shell. This option is available only with
`--unsafe-execute`; safe mode rejects it.

### `-v`, `--version`; `-h`, `--help`

Print version information or usage and exit.

## Option presets

`unshar` reads `$HOME/.sharrc` automatically. If `HOME` names a regular file,
that file is read directly; if it names a directory, `.sharrc` within it is
read. Use `-r FILE` / `--load-opts FILE` to add preset files. Presets are
applied in this order: HOME preset, explicit preset files in command-line
order, then command-line options. `--no-load-opts` disables all preset loading.

`-R FILE` / `--save-opts FILE` saves the effective safe options to `FILE`.
Without a file, `-R` / `--save-opts` writes to `$HOME/.sharrc` (or `$HOME`
itself when it is a file). Supported preset options are `directory`,
`overwrite`/`force`, `split-at`, and `exit-0`; unsafe execution and debug
options cannot be enabled by presets.

Preset files support key/value lines separated by whitespace, `:`, or `=`,
backslash continuations, common options, `[UNSHAR]` or `<?program unshar>`
sections, and XML-style compound values. The section styles cannot be mixed.
Preset files are bounded and malformed or unsupported options produce errors
that identify the file and option.

## Exit status

Exit status is zero on success and nonzero for invalid options, unsupported or
malformed archives, I/O errors, failed integrity checks, or failed shell
execution.
