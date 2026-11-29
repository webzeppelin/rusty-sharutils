use std::io::{Cursor, Read, Write};
use std::process::{Command, Stdio};

#[test]
fn gzip_round_trips_boundaries_and_compresses_repetition() {
    let inputs = [
        Vec::new(),
        b"hello world\n".to_vec(),
        vec![b'a'; 150_000],
        (0..100_000).map(|i| (i % 251) as u8).collect(),
    ];
    for input in inputs {
        let mut compressed = Vec::new();
        sharutils_core::gzip::compress(&mut Cursor::new(&input), &mut compressed, 6).unwrap();
        let mut decoded = Vec::new();
        sharutils_core::gzip::decompress(&mut Cursor::new(&compressed), &mut decoded).unwrap();
        assert_eq!(decoded, input);
        if input.len() == 150_000 {
            assert!(compressed.len() < input.len() / 4);
        }
    }
}

#[test]
fn system_gzip_accepts_streams_created_by_rust() {
    let mut child = match Command::new("gzip")
        .arg("-dc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => panic!("cannot run gzip: {error}"),
    };
    let input = b"GNU interoperability\n".repeat(100);
    let mut compressed = Vec::new();
    sharutils_core::gzip::compress(&mut Cursor::new(&input), &mut compressed, 6).unwrap();
    child.stdin.take().unwrap().write_all(&compressed).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, input);
}

#[test]
fn system_gzip_accepts_multiblock_binary_stream() {
    let mut child = match Command::new("gzip")
        .arg("-dc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => panic!("cannot run gzip: {error}"),
    };
    let mut state = 0x1234_5678u32;
    let input: Vec<u8> = (0..150_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect();
    let mut compressed = Vec::new();
    sharutils_core::gzip::compress(&mut Cursor::new(&input), &mut compressed, 9).unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    child.stdin.take().unwrap().write_all(&compressed).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(reader.join().unwrap(), input);
}

#[test]
fn decodes_system_gzip_dynamic_huffman_stream() {
    let mut child = match Command::new("gzip")
        .args(["-9", "-c"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => panic!("cannot run gzip: {error}"),
    };
    let input = b"lorem ipsum dolor sit amet, consectetur adipiscing elit\n".repeat(2000);
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let compressed = child.wait_with_output().unwrap();
    assert!(compressed.status.success());
    assert_eq!((compressed.stdout[10] >> 1) & 3, 2);
    let mut decoded = Vec::new();
    sharutils_core::gzip::decompress(&mut Cursor::new(compressed.stdout), &mut decoded).unwrap();
    assert_eq!(decoded, input);
}

#[test]
fn decodes_stored_block_and_optional_filename() {
    let gzip = [
        31, 139, 8, 8, 0, 0, 0, 0, 4, 3, b'f', b'i', b'l', b'e', 0, 1, 3, 0, 252, 255, 67, 97, 116,
        72, 5, 19, 166, 3, 0, 0, 0,
    ];
    let mut decoded = Vec::new();
    sharutils_core::gzip::decompress(&mut Cursor::new(gzip), &mut decoded).unwrap();
    assert_eq!(decoded, b"Cat");
}

#[test]
fn gzip_rejects_bad_checksum_and_truncated_streams() {
    let mut compressed = Vec::new();
    sharutils_core::gzip::compress(&mut Cursor::new(b"integrity"), &mut compressed, 6).unwrap();
    let last = compressed.len() - 8;
    compressed[last] ^= 1;
    assert!(
        sharutils_core::gzip::decompress(&mut Cursor::new(&compressed), &mut Vec::new()).is_err()
    );
    compressed.truncate(12);
    assert!(
        sharutils_core::gzip::decompress(&mut Cursor::new(&compressed), &mut Vec::new()).is_err()
    );
}

#[test]
fn gzip_handles_short_reads_and_rejects_every_truncated_prefix() {
    struct ShortReads<R>(R);
    impl<R: Read> Read for ShortReads<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = buf.len().min(3);
            self.0.read(&mut buf[..len])
        }
    }

    let input = b"short reads across gzip blocks\n".repeat(3000);
    let mut compressed = Vec::new();
    sharutils_core::gzip::compress(&mut ShortReads(Cursor::new(&input)), &mut compressed, 6)
        .unwrap();
    let mut decoded = Vec::new();
    sharutils_core::gzip::decompress(&mut ShortReads(Cursor::new(&compressed)), &mut decoded)
        .unwrap();
    assert_eq!(decoded, input);
    for end in 0..compressed.len() {
        assert!(
            sharutils_core::gzip::decompress(&mut Cursor::new(&compressed[..end]), &mut Vec::new())
                .is_err(),
            "accepted truncated gzip stream at byte {end}"
        );
    }
}
