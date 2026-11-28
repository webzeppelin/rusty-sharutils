use std::io::Cursor;

use sharutils_core::uudecode::{decode_body, read_header};
use sharutils_core::{encode, write_uuencode_header, write_uuencode_trailer};

fn round_trip(input: &[u8], use_base64: bool) -> Vec<u8> {
    let mut encoded = Vec::new();
    write_uuencode_header(&mut encoded, 0o640, "payload.bin", use_base64, true).unwrap();
    encode(&mut Cursor::new(input), &mut encoded, use_base64).unwrap();
    write_uuencode_trailer(&mut encoded, use_base64).unwrap();

    let mut reader = Cursor::new(encoded);
    let header = read_header(&mut reader).unwrap();
    assert_eq!(header.filename, "payload.bin");
    assert_eq!(header.mode, 0o640);

    let mut decoded = Vec::new();
    decode_body(&mut reader, &header, &mut decoded).unwrap();
    decoded
}

fn payloads() -> Vec<Vec<u8>> {
    let mut inputs = [0, 1, 2, 3, 44, 45, 46, 256, 1024]
        .into_iter()
        .map(|length| vec![b'x'; length])
        .collect::<Vec<_>>();
    inputs.push((0u8..=u8::MAX).collect());
    inputs.push((0..1024).map(|index| (index * 37 + 11) as u8).collect());
    inputs
}

#[test]
fn round_trips_classic_encoding_for_boundary_and_binary_payloads() {
    for input in payloads() {
        assert_eq!(
            round_trip(&input, false),
            input,
            "classic encoding failed for {} bytes",
            input.len()
        );
    }
}

#[test]
fn round_trips_base64_encoding_for_boundary_and_binary_payloads() {
    for input in payloads() {
        assert_eq!(
            round_trip(&input, true),
            input,
            "base64 encoding failed for {} bytes",
            input.len()
        );
    }
}
