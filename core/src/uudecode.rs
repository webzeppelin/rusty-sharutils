use std::io::{self, BufRead, Write};

/// Payload format used by a uuencoded header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// Traditional 6-bit uuencoding.
    Uu,
    /// GNU's base64 uuencode format.
    Base64,
}

/// Metadata read from a `begin` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Output file mode, represented as Unix permission bits.
    pub mode: u32,
    /// Suggested output filename, decoded from Base64 when necessary.
    pub filename: String,
    /// Encoding used by the payload.
    pub encoding: Encoding,
}

/// Scans through leading text and parses the first supported uuencode header.
///
/// # Examples
///
/// ```
/// use std::io::Cursor;
/// use sharutils_core::uudecode::{Encoding, read_header};
///
/// let mut input = Cursor::new(b"begin 644 output.bin\n");
/// let header = read_header(&mut input).unwrap();
/// assert_eq!(header.filename, "output.bin");
/// assert_eq!(header.mode, 0o644);
/// assert_eq!(header.encoding, Encoding::Uu);
/// ```
pub fn read_header<R: BufRead>(reader: &mut R) -> io::Result<Header> {
    loop {
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Err(invalid_data("missing uuencode begin header"));
        }

        if line.last() != Some(&b'\n') {
            return Err(invalid_data("incomplete uuencode header line"));
        }
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }

        if line.starts_with(b"begin")
            && line
                .get(b"begin".len())
                .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'-')
        {
            return parse_header(&line);
        }
    }
}

/// Decodes the body following a parsed header into the supplied writer.
///
/// The function stops after the encoding-specific terminator, leaving any
/// subsequent input available to the caller.
///
/// # Examples
///
/// ```
/// use std::io::{Cursor, Read};
/// use sharutils_core::uudecode::{decode_body, read_header};
///
/// let mut input = Cursor::new(b"begin 644 cat\n#0V%T\n`\nend\n");
/// let header = read_header(&mut input).unwrap();
/// let mut decoded = Vec::new();
/// decode_body(&mut input, &header, &mut decoded).unwrap();
/// assert_eq!(decoded, b"Cat");
/// ```
pub fn decode_body<R: BufRead, W: Write>(
    reader: &mut R,
    header: &Header,
    output: &mut W,
) -> io::Result<()> {
    match header.encoding {
        Encoding::Uu => decode_uu_body(reader, output),
        Encoding::Base64 => decode_base64_body(reader, output),
    }
}

fn decode_uu_body<R: BufRead, W: Write>(reader: &mut R, output: &mut W) -> io::Result<()> {
    let mut line = Vec::new();
    let mut decoded_line = [0u8; 45];

    loop {
        if !read_body_line_into(reader, &mut line)? {
            return Err(invalid_data("unexpected end of classic uuencode body"));
        }
        let count =
            line.first()
                .copied()
                .map(decode_uu_character)
                .ok_or_else(|| invalid_data("empty classic uuencode line"))? as usize;

        if count == 0 {
            if !read_body_line_into(reader, &mut line)? || line != b"end" {
                return Err(invalid_data("missing classic uuencode end line"));
            }
            return Ok(());
        }
        if count > 45 {
            return Err(invalid_data("classic uuencode line exceeds 45 bytes"));
        }

        let encoded_len = count.div_ceil(3) * 4;
        if line.len() < encoded_len + 1 {
            return Err(invalid_data("short classic uuencode data line"));
        }

        let mut remaining = count;
        let mut decoded_len = 0;
        for quartet in line[1..encoded_len + 1].chunks_exact(4) {
            let a = decode_uu_character(quartet[0]) as u16;
            let b = decode_uu_character(quartet[1]) as u16;
            let c = decode_uu_character(quartet[2]) as u16;
            let d = decode_uu_character(quartet[3]) as u16;
            let decoded = [
                ((a << 2) | (b >> 4)) as u8,
                ((b << 4) | (c >> 2)) as u8,
                ((c << 6) | d) as u8,
            ];
            let bytes_to_write = remaining.min(3);
            decoded_line[decoded_len..decoded_len + bytes_to_write]
                .copy_from_slice(&decoded[..bytes_to_write]);
            decoded_len += bytes_to_write;
            remaining -= bytes_to_write;
        }
        output.write_all(&decoded_line[..decoded_len])?;
    }
}

fn decode_base64_body<R: BufRead, W: Write>(reader: &mut R, output: &mut W) -> io::Result<()> {
    let mut pending = Vec::new();
    let mut line = Vec::new();
    let mut decoded = Vec::new();
    let mut padded = false;

    loop {
        if !read_body_line_into(reader, &mut line)? {
            return Err(invalid_data("unexpected end of base64 uuencode body"));
        }
        if line.starts_with(b"====") {
            if pending.is_empty() {
                return Ok(());
            }
            return Err(invalid_data("incomplete base64 quartet"));
        }
        if padded {
            return Err(invalid_data("data follows base64 padding"));
        }

        pending.extend_from_slice(&line);
        let complete_len = pending.len() / 4 * 4;
        if complete_len > 0 {
            decode_base64_into(&pending[..complete_len], &mut decoded)?;
            padded = pending[..complete_len]
                .chunks_exact(4)
                .last()
                .is_some_and(|quartet| quartet[2] == b'=' || quartet[3] == b'=');
            output.write_all(&decoded)?;
            pending.drain(..complete_len);
        }
    }
}

fn read_body_line_into<R: BufRead>(reader: &mut R, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    if reader.read_until(b'\n', line)? == 0 {
        return Ok(false);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(true)
}

fn decode_uu_character(byte: u8) -> u8 {
    byte.wrapping_sub(b' ') & 0x3f
}

fn parse_header(line: &[u8]) -> io::Result<Header> {
    let line = std::str::from_utf8(line)
        .map_err(|_| invalid_data("uuencode header is not valid UTF-8"))?;
    let mut rest = line
        .strip_prefix("begin")
        .ok_or_else(|| invalid_data("missing uuencode begin header"))?;
    let mut encoding = Encoding::Uu;
    let mut encoded_filename = false;

    loop {
        if let Some(after_option) = rest.strip_prefix("-base64") {
            if encoding == Encoding::Base64 {
                return Err(invalid_data("duplicate base64 header option"));
            }
            encoding = Encoding::Base64;
            rest = after_option;
        } else if let Some(after_option) = rest.strip_prefix("-encoded") {
            if encoded_filename {
                return Err(invalid_data("duplicate encoded-filename header option"));
            }
            encoded_filename = true;
            rest = after_option;
        } else {
            break;
        }
    }

    if !rest.starts_with(char::is_whitespace) {
        return Err(invalid_data("invalid uuencode header options"));
    }
    let fields = rest.trim_start();
    let mode_end = fields
        .find(char::is_whitespace)
        .ok_or_else(|| invalid_data("missing uuencode filename"))?;
    let mode = u32::from_str_radix(&fields[..mode_end], 8)
        .map_err(|_| invalid_data("invalid octal mode in uuencode header"))?;
    let filename = fields[mode_end..].trim();
    if filename.is_empty() {
        return Err(invalid_data("missing uuencode filename"));
    }

    let filename = if encoded_filename {
        let decoded = decode_base64(filename.as_bytes())?;
        String::from_utf8(decoded).map_err(|_| invalid_data("filename is not valid UTF-8"))?
    } else {
        filename.to_owned()
    };

    Ok(Header {
        mode,
        filename,
        encoding,
    })
}

fn decode_base64(input: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(input.len() / 4 * 3);
    decode_base64_into(input, &mut output)?;
    Ok(output)
}

fn decode_base64_into(input: &[u8], output: &mut Vec<u8>) -> io::Result<()> {
    output.clear();
    if !input.chunks_exact(4).remainder().is_empty() {
        return Err(invalid_data("incomplete base64 quartet"));
    }

    for (index, quartet) in input.chunks_exact(4).enumerate() {
        let last = index + 1 == input.len() / 4;
        let a = base64_value(quartet[0]).ok_or_else(|| invalid_data("invalid base64 data"))?;
        let b = base64_value(quartet[1]).ok_or_else(|| invalid_data("invalid base64 data"))?;
        output.push((a << 2) | (b >> 4));

        match quartet[2] {
            b'=' if quartet[3] == b'=' && last => {}
            b'=' => return Err(invalid_data("invalid base64 padding")),
            c => {
                let c = base64_value(c).ok_or_else(|| invalid_data("invalid base64 data"))?;
                output.push((b << 4) | (c >> 2));
                match quartet[3] {
                    b'=' if last => {}
                    b'=' => return Err(invalid_data("invalid base64 padding")),
                    d => {
                        let d =
                            base64_value(d).ok_or_else(|| invalid_data("invalid base64 data"))?;
                        output.push((c << 6) | d);
                    }
                }
            }
        }
    }
    Ok(())
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
