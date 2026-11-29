//! Compatibility wrappers for gzip streams.
//!
//! New code should use [`crate::compression`] to select a format explicitly.

use std::io::{self, BufReader, Read, Write};

/// Compresses input into a gzip member with compression level 1 through 9.
///
/// # Errors
///
/// Returns an error for an invalid level or a read or write failure.
///
/// # Examples
///
/// ```
/// let mut gzip = Vec::new();
/// sharutils_core::gzip::compress(&mut &b"hello"[..], &mut gzip, 6).unwrap();
/// let mut plain = Vec::new();
/// sharutils_core::gzip::decompress(&mut &gzip[..], &mut plain).unwrap();
/// assert_eq!(plain, b"hello");
/// ```
pub fn compress(input: &mut impl Read, output: &mut impl Write, level: u8) -> io::Result<()> {
    crate::compression::compress(
        crate::compression::CompressionFormat::Gzip,
        input,
        output,
        level,
    )
}

/// Decompresses one gzip member, verifying its header, CRC and size.
///
/// Bytes may be written before checksum verification; callers handling
/// untrusted data should stage output until this function succeeds.
///
/// # Errors
///
/// Returns an error for malformed or truncated gzip/DEFLATE data, checksum
/// mismatches, and read or write failures.
///
/// # Examples
///
/// ```
/// let mut compressed = Vec::new();
/// sharutils_core::gzip::compress(&mut &b"hello"[..], &mut compressed, 1).unwrap();
/// let mut decoded = Vec::new();
/// sharutils_core::gzip::decompress(&mut &compressed[..], &mut decoded).unwrap();
/// assert_eq!(decoded, b"hello");
/// ```
pub fn decompress(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    crate::compression::decompress(
        crate::compression::CompressionFormat::Gzip,
        &mut BufReader::new(input),
        output,
    )
}
