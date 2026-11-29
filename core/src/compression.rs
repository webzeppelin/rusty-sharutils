//! Streaming compression and decompression for shell-archive members.

use std::io::{self, BufRead, Read, Write};

/// A compression format supported by `shar` and `unshar`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionFormat {
    /// The gzip container format.
    Gzip,
    /// The bzip2 container format.
    Bzip2,
    /// The xz container format.
    Xz,
}

/// Compresses `input` into `output` using the selected format and level.
///
/// Levels must be between 1 and 9 inclusive.
///
/// # Errors
///
/// Returns an error for an invalid level or if reading, writing, or finalizing
/// the compressed stream fails.
///
/// # Examples
///
/// ```
/// use sharutils_core::compression::{self, CompressionFormat};
/// let mut compressed = Vec::new();
/// compression::compress(
///     CompressionFormat::Gzip,
///     &mut &b"hello"[..],
///     &mut compressed,
///     6,
/// )
/// .unwrap();
/// ```
pub fn compress(
    format: CompressionFormat,
    input: &mut impl Read,
    output: &mut impl Write,
    level: u8,
) -> io::Result<()> {
    if !(1..=9).contains(&level) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "compression level must be 1 through 9",
        ));
    }

    match format {
        CompressionFormat::Gzip => {
            let mut encoder =
                flate2::write::GzEncoder::new(output, flate2::Compression::new(u32::from(level)));
            io::copy(input, &mut encoder)?;
            encoder.finish()?;
        }
        CompressionFormat::Bzip2 => {
            let mut encoder =
                bzip2::write::BzEncoder::new(output, bzip2::Compression::new(u32::from(level)));
            io::copy(input, &mut encoder)?;
            encoder.finish()?;
        }
        CompressionFormat::Xz => {
            let mut encoder = xz2::write::XzEncoder::new(output, u32::from(level));
            io::copy(input, &mut encoder)?;
            encoder.finish()?;
        }
    }
    Ok(())
}

/// Decompresses exactly one member from `input` into `output`.
///
/// The reader is buffered so each decoder can stop at its stream boundary
/// without consuming unrelated bytes that follow it.
///
/// # Errors
///
/// Returns an error for malformed or truncated streams, checksum failures, or
/// read/write errors. The caller should stage output until this function
/// succeeds and reject any unexpected bytes remaining in `input`.
///
/// # Examples
///
/// ```
/// use std::io::{BufReader, Cursor};
/// use sharutils_core::compression::{self, CompressionFormat};
/// let mut compressed = Vec::new();
/// compression::compress(
///     CompressionFormat::Gzip,
///     &mut &b"hello"[..],
///     &mut compressed,
///     6,
/// )
/// .unwrap();
/// let mut decoded = Vec::new();
/// compression::decompress(
///     CompressionFormat::Gzip,
///     &mut BufReader::new(Cursor::new(compressed)),
///     &mut decoded,
/// )
/// .unwrap();
/// assert_eq!(decoded, b"hello");
/// ```
pub fn decompress(
    format: CompressionFormat,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<()> {
    match format {
        CompressionFormat::Gzip => {
            let mut decoder = flate2::bufread::GzDecoder::new(input);
            io::copy(&mut decoder, output)?;
            let _ = decoder.into_inner();
        }
        CompressionFormat::Bzip2 => {
            let mut decoder = bzip2::bufread::BzDecoder::new(input);
            io::copy(&mut decoder, output)?;
            let _ = decoder.into_inner();
        }
        CompressionFormat::Xz => {
            decompress_xz(input, output)?;
        }
    }
    Ok(())
}

fn decompress_xz(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    let mut stream =
        xz2::stream::Stream::new_stream_decoder(u64::MAX, 0).map_err(|error| invalid_xz(error))?;
    let mut decoded = [0; 8192];
    let mut finishing = false;

    loop {
        let (consumed, produced, status) = {
            let compressed = input.fill_buf()?;
            finishing |= compressed.is_empty();
            let before_in = stream.total_in();
            let before_out = stream.total_out();
            let action = if finishing {
                xz2::stream::Action::Finish
            } else {
                xz2::stream::Action::Run
            };
            let status = stream
                .process(compressed, &mut decoded, action)
                .map_err(invalid_xz)?;
            (
                (stream.total_in() - before_in) as usize,
                (stream.total_out() - before_out) as usize,
                status,
            )
        };
        input.consume(consumed);
        output.write_all(&decoded[..produced])?;
        if status == xz2::stream::Status::StreamEnd {
            return Ok(());
        }
        if consumed == 0 && produced == 0 {
            return Err(io::Error::new(
                if finishing {
                    io::ErrorKind::UnexpectedEof
                } else {
                    io::ErrorKind::InvalidData
                },
                "xz decoder made no progress",
            ));
        }
    }
}

fn invalid_xz(error: xz2::stream::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid xz stream: {error:?}"),
    )
}
