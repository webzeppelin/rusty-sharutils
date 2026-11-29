use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::process::{Command, Stdio};

use sharutils_core::compression::{self, CompressionFormat};

const FORMATS: [CompressionFormat; 3] = [
    CompressionFormat::Gzip,
    CompressionFormat::Bzip2,
    CompressionFormat::Xz,
];

fn sample() -> Vec<u8> {
    (0..200_000).map(|index| (index % 251) as u8).collect()
}

fn round_trip(format: CompressionFormat, input: &[u8], level: u8) {
    let mut compressed = Vec::new();
    compression::compress(format, &mut Cursor::new(input), &mut compressed, level).unwrap();
    let mut decoded = Vec::new();
    compression::decompress(
        format,
        &mut BufReader::new(Cursor::new(compressed)),
        &mut decoded,
    )
    .unwrap();
    assert_eq!(decoded, input);
}

fn run_filter(program: &str, args: &[&str], input: &[u8]) -> Option<Vec<u8>> {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping {program} interoperability check: command is not installed");
            return None;
        }
        Err(error) => panic!("cannot run {program}: {error}"),
    };
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{program} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Some(reader.join().unwrap())
}

#[test]
fn round_trips_empty_and_large_payloads_for_each_format() {
    let input = sample();
    for format in FORMATS {
        round_trip(format, b"", 1);
        round_trip(format, &input, 6);
        round_trip(format, &input, 9);
    }
}

#[test]
fn rejects_compression_levels_outside_one_through_nine() {
    for format in FORMATS {
        for level in [0, 10] {
            let result =
                compression::compress(format, &mut Cursor::new(b"input"), &mut Vec::new(), level);
            assert!(result.is_err(), "{format:?} accepted level {level}");
        }
    }
}

#[test]
fn decompression_leaves_trailing_bytes_unread() {
    let input = b"one member only";
    for format in FORMATS {
        let mut compressed = Vec::new();
        compression::compress(format, &mut Cursor::new(input), &mut compressed, 6).unwrap();
        compressed.extend_from_slice(b"trailing-data");

        let mut reader = BufReader::new(Cursor::new(compressed));
        let mut decoded = Vec::new();
        compression::decompress(format, &mut reader, &mut decoded).unwrap();

        assert_eq!(decoded, input);
        assert_eq!(reader.fill_buf().unwrap(), b"trailing-data");
    }
}

#[test]
fn rejects_truncated_and_corrupt_streams_for_each_format() {
    for format in FORMATS {
        let mut compressed = Vec::new();
        compression::compress(
            format,
            &mut Cursor::new(b"integrity check"),
            &mut compressed,
            6,
        )
        .unwrap();

        let truncated = &compressed[..compressed.len() - 1];
        assert!(
            compression::decompress(
                format,
                &mut BufReader::new(Cursor::new(truncated)),
                &mut Vec::new(),
            )
            .is_err(),
            "{format:?} accepted a truncated stream"
        );

        let mut corrupt = compressed;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        assert!(
            compression::decompress(
                format,
                &mut BufReader::new(Cursor::new(corrupt)),
                &mut Vec::new(),
            )
            .is_err(),
            "{format:?} accepted a corrupt stream"
        );
    }
}

#[test]
fn reads_and_writes_streams_compatible_with_gnu_tools() {
    let input = sample();
    let cases = [
        ("gzip", "-c", "-dc", CompressionFormat::Gzip),
        ("bzip2", "-c", "-dc", CompressionFormat::Bzip2),
        ("xz", "-c", "-dc", CompressionFormat::Xz),
    ];

    for (program, encode, decode, format) in cases {
        let Some(gnu_stream) = run_filter(program, &[encode], &input) else {
            continue;
        };
        let mut decoded = Vec::new();
        compression::decompress(
            format,
            &mut BufReader::new(Cursor::new(gnu_stream)),
            &mut decoded,
        )
        .unwrap();
        assert_eq!(decoded, input, "Rust failed to decode GNU {program} output");

        let mut rust_stream = Vec::new();
        compression::compress(format, &mut Cursor::new(&input), &mut rust_stream, 6).unwrap();
        assert_eq!(
            run_filter(program, &[decode], &rust_stream).as_deref(),
            Some(input.as_slice()),
            "GNU {program} failed to decode Rust output"
        );
    }
}
