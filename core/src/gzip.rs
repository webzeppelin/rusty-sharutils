//! Streaming gzip compression and decompression using DEFLATE.
//!
//! The compressor emits fixed-Huffman blocks. The decoder accepts stored,
//! fixed-Huffman, and dynamic-Huffman blocks from one gzip member.

use std::io::{self, BufWriter, Read, Write};

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

const fn crc_table() -> [[u32; 256]; 8] {
    let mut table = [[0; 256]; 8];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = (value >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(value & 1)));
            bit += 1;
        }
        table[0][index] = value;
        index += 1;
    }
    let mut slice = 1;
    while slice < 8 {
        let mut index = 0;
        while index < 256 {
            let previous = table[slice - 1][index];
            table[slice][index] = table[0][(previous & 255) as usize] ^ (previous >> 8);
            index += 1;
        }
        slice += 1;
    }
    table
}

const CRC_TABLE: [[u32; 256]; 8] = crc_table();

fn crc_update(crc: u32, byte: u8) -> u32 {
    CRC_TABLE[0][((crc as u8) ^ byte) as usize] ^ (crc >> 8)
}

fn crc_update_slice(mut crc: u32, bytes: &[u8]) -> u32 {
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let value = crc ^ u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        crc = CRC_TABLE[7][(value & 255) as usize]
            ^ CRC_TABLE[6][((value >> 8) & 255) as usize]
            ^ CRC_TABLE[5][((value >> 16) & 255) as usize]
            ^ CRC_TABLE[4][(value >> 24) as usize]
            ^ CRC_TABLE[3][chunk[4] as usize]
            ^ CRC_TABLE[2][chunk[5] as usize]
            ^ CRC_TABLE[1][chunk[6] as usize]
            ^ CRC_TABLE[0][chunk[7] as usize];
    }
    for &byte in chunks.remainder() {
        crc = crc_update(crc, byte);
    }
    crc
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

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
    if !(1..=9).contains(&level) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "gzip level must be 1 through 9",
        ));
    }
    let mut output = BufWriter::new(output);
    output.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255])?;
    let mut bits = BitWriter::new(&mut output);
    let mut block = vec![0u8; 65_536];
    let mut crc = !0u32;
    let mut size = 0u32;
    loop {
        let mut length = 0;
        while length < block.len() {
            match input.read(&mut block[length..]) {
                Ok(0) => break,
                Ok(count) => length += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if length == 0 {
            break;
        }
        crc = crc_update_slice(crc, &block[..length]);
        size = size.wrapping_add(length as u32);
        bits.write_bits(2, 3)?;
        encode_block(&block[..length], &mut bits, level)?;
        fixed_symbol(&mut bits, 256)?;
    }
    bits.write_bits(3, 3)?;
    fixed_symbol(&mut bits, 256)?;
    bits.align()?;
    bits.output.write_all(&(!crc).to_le_bytes())?;
    bits.output.write_all(&size.to_le_bytes())?;
    bits.output.flush()
}

fn hash(bytes: &[u8], position: usize) -> usize {
    ((usize::from(bytes[position]) * 251 + usize::from(bytes[position + 1])) * 251
        + usize::from(bytes[position + 2]))
        & 65535
}

fn encode_block(
    input: &[u8],
    output: &mut BitWriter<&mut impl Write>,
    level: u8,
) -> io::Result<()> {
    // A block is at most 65,536 bytes; its last two positions cannot be hashed.
    let mut heads = vec![u16::MAX; 65_536];
    let mut previous = vec![u16::MAX; input.len()];
    let mut position = 0;
    while position < input.len() {
        let mut best_length = 0;
        let mut best_distance = 0;
        if position + 2 < input.len() {
            let slot = hash(input, position);
            let mut candidate = heads[slot];
            let mut steps = 0;
            while candidate != u16::MAX
                && position - usize::from(candidate) <= 32_768
                && steps < usize::from(level) * 8
            {
                let candidate_index = usize::from(candidate);
                let maximum = (input.len() - position).min(258);
                let mut length = 0;
                while length + 8 <= maximum
                    && input[candidate_index + length..candidate_index + length + 8]
                        == input[position + length..position + length + 8]
                {
                    length += 8;
                }
                while length < maximum
                    && input[candidate_index + length] == input[position + length]
                {
                    length += 1;
                }
                if length >= 3 && length > best_length {
                    best_length = length;
                    best_distance = position - candidate_index;
                    if length == maximum {
                        break;
                    }
                }
                candidate = previous[candidate_index];
                steps += 1;
            }
        }
        let consumed = if best_length >= 3 {
            encode_match(output, best_length, best_distance)?;
            best_length
        } else {
            fixed_symbol(output, u16::from(input[position]))?;
            1
        };
        for (index, previous_entry) in previous
            .iter_mut()
            .enumerate()
            .skip(position)
            .take(consumed)
        {
            if index + 2 < input.len() {
                let slot = hash(input, index);
                *previous_entry = heads[slot];
                heads[slot] = index as u16;
            }
        }
        position += consumed;
    }
    Ok(())
}

fn encode_match(
    output: &mut BitWriter<&mut impl Write>,
    length: usize,
    distance: usize,
) -> io::Result<()> {
    let length_code = LENGTH_BASE
        .iter()
        .rposition(|&base| usize::from(base) <= length)
        .ok_or_else(|| invalid("invalid match length"))?;
    fixed_symbol(output, 257 + length_code as u16)?;
    output.write_bits(
        (length - usize::from(LENGTH_BASE[length_code])) as u32,
        LENGTH_EXTRA[length_code],
    )?;
    let distance_code = DIST_BASE
        .iter()
        .rposition(|&base| usize::from(base) <= distance)
        .ok_or_else(|| invalid("invalid match distance"))?;
    output.write_bits(reverse(distance_code as u32, 5), 5)?;
    output.write_bits(
        (distance - usize::from(DIST_BASE[distance_code])) as u32,
        DIST_EXTRA[distance_code],
    )
}

fn reverse(value: u32, length: u8) -> u32 {
    value.reverse_bits() >> (32 - length)
}

fn fixed_symbol(output: &mut BitWriter<&mut impl Write>, symbol: u16) -> io::Result<()> {
    let (code, length) = match symbol {
        0..=143 => (0x30 + u32::from(symbol), 8),
        144..=255 => (0x190 + u32::from(symbol - 144), 9),
        256..=279 => (u32::from(symbol - 256), 7),
        280..=287 => (0xc0 + u32::from(symbol - 280), 8),
        _ => return Err(invalid("invalid fixed Huffman symbol")),
    };
    output.write_bits(reverse(code, length), length)
}

struct BitWriter<W> {
    output: W,
    bits: u64,
    count: u8,
}

impl<W: Write> BitWriter<W> {
    fn new(output: W) -> Self {
        Self {
            output,
            bits: 0,
            count: 0,
        }
    }

    fn write_bits(&mut self, value: u32, length: u8) -> io::Result<()> {
        self.bits |= u64::from(value) << self.count;
        self.count += length;
        while self.count >= 8 {
            self.output.write_all(&[self.bits as u8])?;
            self.bits >>= 8;
            self.count -= 8;
        }
        Ok(())
    }

    fn align(&mut self) -> io::Result<()> {
        if self.count != 0 {
            self.output.write_all(&[self.bits as u8])?;
            self.bits = 0;
            self.count = 0;
        }
        Ok(())
    }
}

/// Decompresses one gzip member, verifying its header, CRC and size.
/// Bytes may be written before checksum verification; callers handling
/// untrusted data should stage output until this function succeeds.
/// Buffer file input to avoid small operating-system reads.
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
    read_header(input)?;
    let mut bits = BitReader::new(input);
    let mut decoded = Decoded::new(output);
    loop {
        let final_block = bits.read_bits(1)? != 0;
        match bits.read_bits(2)? {
            0 => {
                bits.align();
                let length = bits.read_bits(16)? as u16;
                let complement = bits.read_bits(16)? as u16;
                if length != !complement {
                    return Err(invalid("invalid stored block length"));
                }
                for _ in 0..length {
                    decoded.push(bits.read_bits(8)? as u8)?;
                }
            }
            1 => {
                let mut lengths = vec![8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let literals = Huffman::new(&lengths, false)?;
                let distances = Huffman::new(&[5; 32], false)?;
                decode_block(&mut bits, &mut decoded, &literals, &distances)?;
            }
            2 => {
                let (literals, distances) = dynamic_trees(&mut bits)?;
                decode_block(&mut bits, &mut decoded, &literals, &distances)?;
            }
            _ => return Err(invalid("reserved DEFLATE block type")),
        }
        if final_block {
            break;
        }
    }
    decoded.flush()?;
    bits.align();
    let mut trailer = [0u8; 8];
    bits.input.read_exact(&mut trailer)?;
    let expected_crc = u32::from_le_bytes(trailer[..4].try_into().unwrap());
    let expected_size = u32::from_le_bytes(trailer[4..].try_into().unwrap());
    if !decoded.crc != expected_crc || decoded.size != expected_size {
        return Err(invalid("gzip checksum or size mismatch"));
    }
    Ok(())
}

fn read_header(input: &mut impl Read) -> io::Result<()> {
    let mut header = [0u8; 10];
    input.read_exact(&mut header)?;
    if header[..3] != [0x1f, 0x8b, 8] || header[3] & 0xe0 != 0 {
        return Err(invalid("invalid gzip header"));
    }
    let mut crc = !0u32;
    for &byte in &header {
        crc = crc_update(crc, byte);
    }
    let flags = header[3];
    if flags & 4 != 0 {
        let lo = header_byte(input, &mut crc)?;
        let hi = header_byte(input, &mut crc)?;
        for _ in 0..u16::from_le_bytes([lo, hi]) {
            header_byte(input, &mut crc)?;
        }
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let mut count = 0;
            loop {
                count += 1;
                if count > 65_536 {
                    return Err(invalid("oversized gzip header"));
                }
                if header_byte(input, &mut crc)? == 0 {
                    break;
                }
            }
        }
    }
    if flags & 2 != 0 {
        let mut value = [0u8; 2];
        input.read_exact(&mut value)?;
        if u16::from_le_bytes(value) != (!crc as u16) {
            return Err(invalid("gzip header checksum mismatch"));
        }
    }
    Ok(())
}

fn header_byte(input: &mut impl Read, crc: &mut u32) -> io::Result<u8> {
    let mut value = [0];
    input.read_exact(&mut value)?;
    *crc = crc_update(*crc, value[0]);
    Ok(value[0])
}

struct BitReader<R> {
    input: R,
    bits: u64,
    count: u8,
}

impl<R: Read> BitReader<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            bits: 0,
            count: 0,
        }
    }
    fn read_bits(&mut self, length: u8) -> io::Result<u32> {
        while self.count < length {
            let mut byte = [0];
            self.input.read_exact(&mut byte)?;
            self.bits |= u64::from(byte[0]) << self.count;
            self.count += 8;
        }
        let value = (self.bits & ((1u64 << length) - 1)) as u32;
        self.bits >>= length;
        self.count -= length;
        Ok(value)
    }
    fn align(&mut self) {
        self.bits = 0;
        self.count = 0;
    }
}

struct Huffman {
    tables: Vec<Vec<Option<u16>>>,
    max_length: usize,
}

impl Huffman {
    fn new(lengths: &[u8], allow_empty: bool) -> io::Result<Self> {
        let mut counts = [0u32; 16];
        for &length in lengths {
            if length > 15 {
                return Err(invalid("invalid Huffman code length"));
            }
            if length != 0 {
                counts[length as usize] += 1;
            }
        }
        let mut next = [0u32; 16];
        let mut code = 0;
        for length in 1..=15 {
            code = (code + counts[length - 1]) << 1;
            if code + counts[length] > (1 << length) {
                return Err(invalid("oversubscribed Huffman tree"));
            }
            next[length] = code;
        }
        let max_length = (1..=15)
            .rev()
            .find(|&length| counts[length] != 0)
            .unwrap_or(0);
        if max_length == 0 && !allow_empty {
            return Err(invalid("empty Huffman tree"));
        }
        let mut tables = vec![Vec::new(); max_length + 1];
        for length in 1..=max_length {
            if counts[length] != 0 {
                tables[length] = vec![None; 1 << length];
            }
        }
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let length = length as usize;
                tables[length][next[length] as usize] = Some(symbol as u16);
                next[length] += 1;
            }
        }
        Ok(Self { tables, max_length })
    }
    fn read(&self, bits: &mut BitReader<&mut impl Read>) -> io::Result<u16> {
        let mut code = 0;
        for length in 1..=self.max_length {
            code = (code << 1) | bits.read_bits(1)? as usize;
            if let Some(Some(symbol)) = self.tables[length].get(code) {
                return Ok(*symbol);
            }
        }
        Err(invalid("invalid Huffman code"))
    }
}

fn dynamic_trees(bits: &mut BitReader<&mut impl Read>) -> io::Result<(Huffman, Huffman)> {
    let literal_count = bits.read_bits(5)? as usize + 257;
    let distance_count = bits.read_bits(5)? as usize + 1;
    let code_count = bits.read_bits(4)? as usize + 4;
    if literal_count > 286 || distance_count > 32 {
        return Err(invalid("invalid Huffman tree sizes"));
    }
    let order = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &symbol in &order[..code_count] {
        code_lengths[symbol] = bits.read_bits(3)? as u8;
    }
    let codes = Huffman::new(&code_lengths, false)?;
    let total = literal_count + distance_count;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        match codes.read(bits)? {
            value @ 0..=15 => lengths.push(value as u8),
            symbol @ 16..=18 => {
                let (value, repeat) = match symbol {
                    16 => (
                        *lengths
                            .last()
                            .ok_or_else(|| invalid("missing repeated code length"))?,
                        bits.read_bits(2)? as usize + 3,
                    ),
                    17 => (0, bits.read_bits(3)? as usize + 3),
                    18 => (0, bits.read_bits(7)? as usize + 11),
                    _ => unreachable!(),
                };
                if lengths.len() + repeat > total {
                    return Err(invalid("code length repeat exceeds tree"));
                }
                lengths.extend(std::iter::repeat_n(value, repeat));
            }
            _ => return Err(invalid("invalid code length symbol")),
        }
    }
    if lengths[256] == 0 {
        return Err(invalid("missing end-of-block code"));
    }
    Ok((
        Huffman::new(&lengths[..literal_count], false)?,
        Huffman::new(&lengths[literal_count..], true)?,
    ))
}

fn decode_block(
    bits: &mut BitReader<&mut impl Read>,
    output: &mut Decoded<&mut impl Write>,
    literals: &Huffman,
    distances: &Huffman,
) -> io::Result<()> {
    loop {
        match literals.read(bits)? {
            byte @ 0..=255 => output.push(byte as u8)?,
            256 => return Ok(()),
            symbol @ 257..=285 => {
                let index = usize::from(symbol - 257);
                let length =
                    usize::from(LENGTH_BASE[index]) + bits.read_bits(LENGTH_EXTRA[index])? as usize;
                let code = usize::from(distances.read(bits)?);
                if code >= DIST_BASE.len() {
                    return Err(invalid("invalid distance code"));
                }
                let distance =
                    usize::from(DIST_BASE[code]) + bits.read_bits(DIST_EXTRA[code])? as usize;
                if distance > output.history_len() {
                    return Err(invalid("distance exceeds output history"));
                }
                for _ in 0..length {
                    let byte = output.history[(output.position - distance) % 32_768];
                    output.push(byte)?;
                }
            }
            _ => return Err(invalid("invalid literal/length code")),
        }
    }
}

struct Decoded<W> {
    output: W,
    history: Vec<u8>,
    position: usize,
    size: u32,
    crc: u32,
    buffer: Vec<u8>,
}

impl<W: Write> Decoded<W> {
    fn new(output: W) -> Self {
        Self {
            output,
            history: vec![0; 32_768],
            position: 0,
            size: 0,
            crc: !0,
            buffer: Vec::with_capacity(8192),
        }
    }
    fn history_len(&self) -> usize {
        self.position.min(32_768)
    }
    fn push(&mut self, byte: u8) -> io::Result<()> {
        self.history[self.position % 32_768] = byte;
        self.position = self
            .position
            .checked_add(1)
            .ok_or_else(|| invalid("output size overflow"))?;
        self.size = self.size.wrapping_add(1);
        self.buffer.push(byte);
        if self.buffer.len() == 8192 {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.crc = crc_update_slice(self.crc, &self.buffer);
        self.output.write_all(&self.buffer)?;
        self.buffer.clear();
        Ok(())
    }
}
