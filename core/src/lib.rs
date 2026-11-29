use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::Path;

/// Streaming decoder for traditional uuencode and GNU base64 archives.
pub mod uudecode;

/// Streaming MD5 checksums for GNU shell-archive compatibility.
pub mod md5;

/// UTC timestamp formatting for shell archives.
pub mod timestamp;

/// Path validation shared by archive creation and extraction.
pub mod archive_path;

/// Framing for ordered shell-archive parts.
pub mod split_archive;

/// Streaming compression and decompression for supported archive formats.
pub mod compression;

/// Bounded parser and writer for sharutils option preset files.
pub mod presets;

/// Streaming gzip compression and decompression.
pub mod gzip;

/// Validation error for option values
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    message: String,
}

impl ValidationError {
    pub fn new(message: String) -> Self {
        Self { message }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ValidationError {}

/// Function type for validating option values
pub type OptionValidator = fn(&OsStr) -> Result<(), ValidationError>;

/// Defines a single command-line option with validation
pub struct OptionDefinition {
    pub flag: char,
    pub name: String,
    pub has_value: bool,
    pub default_value: Option<OsString>, // Used when option is specified but without value
    pub validator: Option<OptionValidator>,
    pub help_text: String,
}

/// Contains the fully parsed and validated command line
pub struct ParsedCommand {
    pub executable_path: OsString,
    pub options: HashMap<String, Option<OsString>>,
    pub arguments: Vec<OsString>,
}

impl ParsedCommand {
    /// Returns true if the named option was specified on the command line
    pub fn is_option_set(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }

    /// Returns the value associated with an option, or None if not set
    pub fn option_value(&self, name: &str) -> Option<&OsStr> {
        self.options.get(name).and_then(|v| v.as_deref())
    }

    /// Returns the value for an option or its default value
    pub fn option_value_or_default<'a>(&'a self, name: &str, default: &'a OsStr) -> &'a OsStr {
        self.option_value(name).unwrap_or(default)
    }

    /// Returns true if the option has an explicit value (not just present)
    pub fn has_option_value(&self, name: &str) -> bool {
        self.options.get(name).map_or(false, |v| v.is_some())
    }
}

/// Command line parsing errors
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    ValidationError(ValidationError),
    UnknownOption(String),
    MissingValue(String),
    InvalidFlagCombination(String),
    DuplicateOption(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::ValidationError(e) => write!(f, "Validation error: {}", e),
            ParseError::UnknownOption(opt) => write!(f, "Unknown option: {}", opt),
            ParseError::MissingValue(opt) => write!(f, "Option '{}' requires a value", opt),
            ParseError::InvalidFlagCombination(flags) => {
                write!(f, "Invalid flag combination: {}", flags)
            }
            ParseError::DuplicateOption(opt) => {
                write!(f, "Option '{}' specified multiple times", opt)
            }
        }
    }
}

impl std::error::Error for ParseError {}

/// Returns the standard options that all commands must support
pub fn standard_options() -> Vec<OptionDefinition> {
    vec![
        OptionDefinition {
            flag: 'h',
            name: "help".to_string(),
            has_value: false,
            default_value: None,
            validator: None,
            help_text: "Display this help message and exit".to_string(),
        },
        OptionDefinition {
            flag: 'V',
            name: "version".to_string(),
            has_value: false,
            default_value: None,
            validator: None,
            help_text: "Display version information and exit".to_string(),
        },
    ]
}

/// Parses command line arguments according to the provided option definitions
pub fn parse_command_line(
    option_definitions: &[OptionDefinition],
    args: impl Iterator<Item = OsString>,
) -> Result<ParsedCommand, ParseError> {
    let mut args = args.collect::<Vec<_>>();

    if args.is_empty() {
        return Err(ParseError::UnknownOption(
            "No executable path provided".to_string(),
        ));
    }

    let executable_path = args.remove(0);

    // Build lookup tables
    let mut by_flag: HashMap<char, &OptionDefinition> = HashMap::new();
    let mut by_name: HashMap<&str, &OptionDefinition> = HashMap::new();

    for def in option_definitions {
        if by_flag.insert(def.flag, def).is_some() {
            return Err(ParseError::DuplicateOption(format!("flag '{}'", def.flag)));
        }
        if by_name.insert(&def.name, def).is_some() {
            return Err(ParseError::DuplicateOption(def.name.clone()));
        }
    }

    let mut options: HashMap<String, Option<OsString>> = HashMap::new();
    let mut arguments: Vec<OsString> = Vec::new();
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        let arg_str = arg.to_string_lossy();

        if arg_str == "--" {
            // Everything after -- is arguments
            arguments.extend_from_slice(&args[i + 1..]);
            break;
        } else if arg_str.starts_with("--") {
            // Long option
            let (option_name, value) = if let Some(eq_pos) = arg_str.find('=') {
                (
                    &arg_str[2..eq_pos],
                    Some(OsString::from(&arg_str[eq_pos + 1..])),
                )
            } else {
                (&arg_str[2..], None)
            };

            let def = by_name
                .get(option_name)
                .ok_or_else(|| ParseError::UnknownOption(format!("--{}", option_name)))?;

            if options.contains_key(&def.name) {
                return Err(ParseError::DuplicateOption(def.name.clone()));
            }

            let final_value = if def.has_value {
                if let Some(v) = value {
                    Some(v)
                } else if i + 1 < args.len() && !args[i + 1].to_string_lossy().starts_with('-') {
                    i += 1;
                    Some(args[i].clone())
                } else if let Some(default) = &def.default_value {
                    Some(default.clone())
                } else {
                    return Err(ParseError::MissingValue(def.name.clone()));
                }
            } else {
                if value.is_some() {
                    return Err(ParseError::ValidationError(ValidationError::new(format!(
                        "Option '{}' does not accept a value",
                        def.name
                    ))));
                }
                None
            };

            // Validate if there's a validator and a value
            if let (Some(validator), Some(val)) = (def.validator, &final_value) {
                validator(val).map_err(ParseError::ValidationError)?;
            }

            options.insert(def.name.clone(), final_value);
        } else if arg_str.starts_with('-') && arg_str.len() > 1 {
            // Short flag(s)
            let flags = &arg_str[1..];
            let flag_chars: Vec<char> = flags.chars().collect();

            for (j, &flag_char) in flag_chars.iter().enumerate() {
                let def = by_flag
                    .get(&flag_char)
                    .ok_or_else(|| ParseError::UnknownOption(format!("-{}", flag_char)))?;

                if options.contains_key(&def.name) {
                    return Err(ParseError::DuplicateOption(def.name.clone()));
                }

                let is_last_flag = j == flag_chars.len() - 1;

                if def.has_value {
                    if !is_last_flag {
                        return Err(ParseError::InvalidFlagCombination(format!(
                            "Flag '{}' requires a value but is not the last in combination '{}'",
                            flag_char, flags
                        )));
                    }

                    let final_value =
                        if i + 1 < args.len() && !args[i + 1].to_string_lossy().starts_with('-') {
                            i += 1;
                            Some(args[i].clone())
                        } else if let Some(default) = &def.default_value {
                            Some(default.clone())
                        } else {
                            return Err(ParseError::MissingValue(def.name.clone()));
                        };

                    // Validate if there's a validator
                    if let (Some(validator), Some(val)) = (def.validator, &final_value) {
                        validator(val).map_err(ParseError::ValidationError)?;
                    }

                    options.insert(def.name.clone(), final_value);
                } else {
                    options.insert(def.name.clone(), None);
                }
            }
        } else {
            // Regular argument - collect all remaining as arguments
            arguments.extend_from_slice(&args[i..]);
            break;
        }

        i += 1;
    }

    // Apply default values only for options that were explicitly specified
    // (Don't auto-add all options with defaults to the result)
    // The defaults are already applied above when options are processed

    Ok(ParsedCommand {
        executable_path,
        options,
        arguments,
    })
}

/// Generates formatted help text for the command
pub fn generate_help(
    command_name: &str,
    description: &str,
    usage_pattern: &str,
    option_definitions: &[OptionDefinition],
) -> String {
    let mut help = String::new();
    help.push_str(&format!("Usage: {} {}\n\n", command_name, usage_pattern));
    help.push_str(&format!("{}\n\n", description));
    help.push_str("Options:\n");

    for def in option_definitions {
        let short_flag = format!("-{}", def.flag);
        let long_flag = format!("--{}", def.name);
        let flags = format!("{}, {}", short_flag, long_flag);
        help.push_str(&format!("  {:<20} {}\n", flags, def.help_text));
    }

    help
}

// Common validators
pub fn validate_existing_file(value: &OsStr) -> Result<(), ValidationError> {
    let path = Path::new(value);
    if path.exists() {
        Ok(())
    } else {
        Err(ValidationError::new(format!(
            "File does not exist: {}",
            path.display()
        )))
    }
}

pub fn validate_positive_integer(value: &OsStr) -> Result<(), ValidationError> {
    let s = value
        .to_str()
        .ok_or_else(|| ValidationError::new("Invalid UTF-8 in number".to_string()))?;
    let n: u32 = s
        .parse()
        .map_err(|_| ValidationError::new("Not a valid positive integer".to_string()))?;
    if n == 0 {
        return Err(ValidationError::new(
            "Value must be greater than zero".to_string(),
        ));
    }
    Ok(())
}

/// Handles version option output consistently across all commands
pub fn handle_version_output(version_mode: Option<&std::ffi::OsStr>, command_name: &str) {
    let mode = version_mode
        .map(|v| v.to_string_lossy())
        .unwrap_or_else(|| "copyright".into());

    let version_str = mode.to_lowercase();
    match version_str.as_str() {
        "version" | "v" => {
            // Just version number
            println!("{} {}", command_name, env!("CARGO_PKG_VERSION"));
        }
        "copyright" | "c" => {
            // Copyright info (default)
            println!(
                "{} {} (rusty-sharutils)",
                command_name,
                env!("CARGO_PKG_VERSION")
            );
            println!("Copyright (C) 2025 rusty-sharutils contributors");
            println!("This is free software; see the source for copying conditions.");
            println!("There is NO warranty; not even for MERCHANTABILITY or FITNESS FOR A");
            println!("PARTICULAR PURPOSE.");
        }
        "verbose" => {
            // Verbose - full licensing terms
            println!(
                "{} {} (rusty-sharutils)",
                command_name,
                env!("CARGO_PKG_VERSION")
            );
            println!("Copyright (C) 2025 rusty-sharutils contributors");
            println!();
            println!("This program is free software: you can redistribute it and/or modify");
            println!("it under the terms of the GNU General Public License as published by");
            println!("the Free Software Foundation, either version 3 of the License, or");
            println!("(at your option) any later version.");
            println!();
            println!("This program is distributed in the hope that it will be useful,");
            println!("but WITHOUT ANY WARRANTY; without even the implied warranty of");
            println!("MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the");
            println!("GNU General Public License for more details.");
            println!();
            println!("You should have received a copy of the GNU General Public License");
            println!("along with this program.  If not, see <https://www.gnu.org/licenses/>.");
        }
        _ => {
            // Default to copyright for unknown modes
            println!(
                "{} {} (rusty-sharutils)",
                command_name,
                env!("CARGO_PKG_VERSION")
            );
            println!("Copyright (C) 2025 rusty-sharutils contributors");
            println!("This is free software; see the source for copying conditions.");
            println!("There is NO warranty; not even for MERCHANTABILITY or FITNESS FOR A");
            println!("PARTICULAR PURPOSE.");
        }
    }
}

/// Handles more-help option consistently across all commands
pub fn handle_more_help(
    command_name: &str,
    description: &str,
    usage: &str,
    options: &[OptionDefinition],
) {
    let help_text = generate_help(command_name, description, usage, options);

    // Try to use a pager, fall back to direct output
    match std::process::Command::new("less")
        .arg("-F") // exit if content fits on one screen
        .arg("-R") // allow ANSI color codes
        .stdin(std::process::Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            use std::io::Write;
            if let Some(stdin) = child.stdin.take() {
                let mut stdin = stdin;
                let _ = stdin.write_all(help_text.as_bytes());
            }
            let _ = child.wait();
        }
        Err(_) => {
            // Fall back to direct output if pager fails
            println!("{}", help_text);
        }
    }
}

/// Debug print the parsed command structure consistently
pub fn debug_print_parsed_command(parsed: &ParsedCommand) {
    eprintln!("DEBUG: Parsed Command Structure:");
    eprintln!("  Executable: {:?}", parsed.executable_path);
    eprintln!("  Options:");
    for (name, value) in &parsed.options {
        match value {
            Some(v) => eprintln!("    --{} = {:?}", name, v),
            None => eprintln!("    --{}", name),
        }
    }
    eprintln!("  Arguments:");
    for (i, arg) in parsed.arguments.iter().enumerate() {
        eprintln!("    [{}]: {:?}", i, arg);
    }
    eprintln!();
}

/// Print config file option notices to standard error if specified.
pub fn print_config_file_options(parsed: &ParsedCommand) {
    if let Some(save_file) = parsed.option_value("save-opts") {
        eprintln!("Note: Would save current options to: {:?}", save_file);
    }

    if let Some(load_file) = parsed.option_value("load-opts") {
        eprintln!("Note: Would load options from: {:?}", load_file);
    }
}

// Uuencoding functionality
// Standard uuencoding translation table (from GNU sharutils)
const UU_STD: [u8; 64] = [
    b'`', b'!', b'"', b'#', b'$', b'%', b'&', b'\'', b'(', b')', b'*', b'+', b',', b'-', b'.',
    b'/', b'0', b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b':', b';', b'<', b'=', b'>',
    b'?', b'@', b'A', b'B', b'C', b'D', b'E', b'F', b'G', b'H', b'I', b'J', b'K', b'L', b'M', b'N',
    b'O', b'P', b'Q', b'R', b'S', b'T', b'U', b'V', b'W', b'X', b'Y', b'Z', b'[', b'\\', b']',
    b'^', b'_',
];

// Base64 encoding table (from GNU sharutils base64.c)
const BASE64_TABLE: [u8; 64] = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// ENC macro equivalent - encode 6-bit value using uuencoding table
#[inline]
fn enc(value: u8) -> u8 {
    UU_STD[(value & 0o77) as usize]
}

/// Encode a block of data using traditional uuencoding
/// Converts 3 input bytes into 4 encoded characters
/// Returns the number of output bytes written
pub fn uuencode_block(input: &[u8], output: &mut [u8]) -> usize {
    let mut out_pos = 0;
    let mut in_pos = 0;

    while in_pos + 3 <= input.len() && out_pos + 4 <= output.len() {
        let b0 = input[in_pos];
        let b1 = input[in_pos + 1];
        let b2 = input[in_pos + 2];

        output[out_pos] = enc(b0 >> 2);
        output[out_pos + 1] = enc(((b0 & 0x03) << 4) | ((b1 >> 4) & 0x0F));
        output[out_pos + 2] = enc(((b1 & 0x0F) << 2) | ((b2 >> 6) & 0x03));
        output[out_pos + 3] = enc(b2 & 0x3F);

        in_pos += 3;
        out_pos += 4;
    }

    // Handle remaining bytes (padding)
    if in_pos < input.len() && out_pos + 4 <= output.len() {
        let b0 = input[in_pos];
        let b1 = if in_pos + 1 < input.len() {
            input[in_pos + 1]
        } else {
            0
        };

        output[out_pos] = enc(b0 >> 2);
        output[out_pos + 1] = enc(((b0 & 0x03) << 4) | ((b1 >> 4) & 0x0F));
        output[out_pos + 2] = enc((b1 & 0x0F) << 2);
        output[out_pos + 3] = enc(0);

        out_pos += 4;
    }

    out_pos
}

/// Encode data using base64 encoding (RFC 4648 compatible)
/// Converts 3 input bytes into 4 encoded characters
/// Returns the number of output bytes written
pub fn base64_encode_block(input: &[u8], output: &mut [u8]) -> usize {
    let mut out_pos = 0;
    let mut in_pos = 0;

    while in_pos + 3 <= input.len() && out_pos + 4 <= output.len() {
        let b0 = input[in_pos];
        let b1 = input[in_pos + 1];
        let b2 = input[in_pos + 2];

        output[out_pos] = BASE64_TABLE[(b0 >> 2) as usize];
        output[out_pos + 1] = BASE64_TABLE[(((b0 & 0x03) << 4) | ((b1 >> 4) & 0x0F)) as usize];
        output[out_pos + 2] = BASE64_TABLE[(((b1 & 0x0F) << 2) | ((b2 >> 6) & 0x03)) as usize];
        output[out_pos + 3] = BASE64_TABLE[(b2 & 0x3F) as usize];

        in_pos += 3;
        out_pos += 4;
    }

    // Handle remaining bytes (with padding)
    if in_pos < input.len() && out_pos + 4 <= output.len() {
        let b0 = input[in_pos];
        let b1 = if in_pos + 1 < input.len() {
            input[in_pos + 1]
        } else {
            0
        };

        output[out_pos] = BASE64_TABLE[(b0 >> 2) as usize];
        output[out_pos + 1] = BASE64_TABLE[(((b0 & 0x03) << 4) | ((b1 >> 4) & 0x0F)) as usize];

        if in_pos + 1 < input.len() {
            output[out_pos + 2] = BASE64_TABLE[((b1 & 0x0F) << 2) as usize];
        } else {
            output[out_pos + 2] = b'=';
        }
        output[out_pos + 3] = b'=';

        out_pos += 4;
    }

    out_pos
}

/// Encode filename using base64 (for --encode-file-name option)
pub fn base64_encode_filename(filename: &str) -> String {
    let input_bytes = filename.as_bytes();
    let output_len = input_bytes.len().div_ceil(3) * 4; // BASE64_LENGTH macro equivalent
    let mut output = vec![0u8; output_len];

    let written = base64_encode_block(input_bytes, &mut output);
    output.truncate(written);

    // Convert to string while retaining Base64 padding required by GNU headers.
    String::from_utf8(output).unwrap_or_else(|_| filename.to_string())
}

const ENCODE_READ_BUFFER_SIZE: usize = 8192;
const ENCODE_WRITE_BUFFER_SIZE: usize = 8192;

/// Encodes input as classic uuencode or Base64 records.
///
/// Input and output are processed in bounded buffers while preserving the
/// format's 45-byte record size.
pub fn encode<R: std::io::Read, W: std::io::Write>(
    input: &mut R,
    output: &mut W,
    use_base64: bool,
) -> std::io::Result<()> {
    let mut input_buffer = [0u8; ENCODE_READ_BUFFER_SIZE];
    let mut pending = [0u8; 45];
    let mut pending_len = 0;
    let mut output_buffer = [0u8; ENCODE_WRITE_BUFFER_SIZE];
    let mut output_len = 0;

    loop {
        let read_len = loop {
            match input.read(&mut input_buffer) {
                Ok(read_len) => break read_len,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    if output_len > 0 {
                        output.write_all(&output_buffer[..output_len])?;
                    }
                    return Err(error);
                }
            }
        };

        if read_len == 0 {
            if pending_len > 0 {
                append_encoded_line(
                    &pending[..pending_len],
                    use_base64,
                    &mut output_buffer,
                    &mut output_len,
                    output,
                )?;
            }
            break;
        }

        let mut position = 0;
        if pending_len > 0 {
            let copied = (pending.len() - pending_len).min(read_len);
            pending[pending_len..pending_len + copied].copy_from_slice(&input_buffer[..copied]);
            pending_len += copied;
            position += copied;

            if pending_len == pending.len() {
                append_encoded_line(
                    &pending,
                    use_base64,
                    &mut output_buffer,
                    &mut output_len,
                    output,
                )?;
                pending_len = 0;
            }
        }

        while position + pending.len() <= read_len {
            append_encoded_line(
                &input_buffer[position..position + pending.len()],
                use_base64,
                &mut output_buffer,
                &mut output_len,
                output,
            )?;
            position += pending.len();
        }

        if position < read_len {
            pending_len = read_len - position;
            pending[..pending_len].copy_from_slice(&input_buffer[position..read_len]);
        }
    }

    if output_len > 0 {
        output.write_all(&output_buffer[..output_len])?;
    }

    Ok(())
}

fn append_encoded_line<W: std::io::Write>(
    input: &[u8],
    use_base64: bool,
    output_buffer: &mut [u8; ENCODE_WRITE_BUFFER_SIZE],
    output_len: &mut usize,
    output: &mut W,
) -> std::io::Result<()> {
    let mut line = [0u8; 62];
    let encoded_len = if use_base64 {
        base64_encode_block(input, &mut line)
    } else {
        line[0] = enc(input.len() as u8);
        1 + uuencode_block(input, &mut line[1..])
    };
    line[encoded_len] = b'\n';
    let line_len = encoded_len + 1;

    if line_len > output_buffer.len() - *output_len {
        output.write_all(&output_buffer[..*output_len])?;
        *output_len = 0;
    }
    output_buffer[*output_len..*output_len + line_len].copy_from_slice(&line[..line_len]);
    *output_len += line_len;
    Ok(())
}

/// Generate the header line for uuencoded output
/// Format: "begin[-base64][-encoded] mode filename\n"
pub fn write_uuencode_header<W: std::io::Write>(
    output: &mut W,
    mode: u32,
    filename: &str,
    use_base64: bool,
    encode_filename: bool,
) -> std::io::Result<()> {
    let mut header = String::from("begin");

    if use_base64 {
        header.push_str("-base64");
    }

    if encode_filename {
        header.push_str("-encoded");
    }

    let display_filename = if encode_filename {
        base64_encode_filename(filename)
    } else {
        filename.to_string()
    };

    writeln!(output, "{} {:o} {}", header, mode, display_filename)?;
    Ok(())
}

/// Generate the trailer line for uuencoded output  
/// Traditional uuencoding: "end\n"
/// Base64 encoding: "====\n"
pub fn write_uuencode_trailer<W: std::io::Write>(
    output: &mut W,
    use_base64: bool,
) -> std::io::Result<()> {
    if use_base64 {
        writeln!(output, "====")?;
    } else {
        // Traditional uuencoding writes a zero-length line first
        let zero_char = enc(0);
        writeln!(output, "{}", zero_char as char)?;
        writeln!(output, "end")?;
    }
    Ok(())
}
pub fn validate_version_mode(value: &OsStr) -> Result<(), ValidationError> {
    let s = value
        .to_str()
        .ok_or_else(|| ValidationError::new("Invalid UTF-8 in version mode".to_string()))?;

    match s.to_lowercase().as_str() {
        "version" | "v" | "copyright" | "c" | "verbose" => Ok(()),
        _ => Err(ValidationError::new(
            "Version mode must be 'version', 'copyright', or 'verbose'".to_string(),
        )),
    }
}

/// Validates that a file path is valid (basic check for reasonable characters)
/// Used for config files and other file path options across all sharutils commands
pub fn validate_file_path(value: &OsStr) -> Result<(), ValidationError> {
    let s = value
        .to_str()
        .ok_or_else(|| ValidationError::new("Invalid UTF-8 in file path".to_string()))?;

    // Basic validation - just check for null bytes and excessive length
    if s.contains('\0') {
        return Err(ValidationError::new(
            "File path cannot contain null bytes".to_string(),
        ));
    }
    if s.len() > 4096 {
        return Err(ValidationError::new("File path too long".to_string()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_standard_options() {
        let options = standard_options();
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].name, "help");
        assert_eq!(options[1].name, "version");
    }

    #[test]
    fn test_parse_simple_command() {
        let options = standard_options();
        let args = vec![OsString::from("test-cmd"), OsString::from("--help")];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("help"));
        assert!(!result.is_option_set("version"));
        assert_eq!(result.arguments.len(), 0);
    }

    #[test]
    fn test_parse_with_arguments() {
        let options = standard_options();
        let args = vec![
            OsString::from("test-cmd"),
            OsString::from("file1.txt"),
            OsString::from("file2.txt"),
        ];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert_eq!(result.arguments.len(), 2);
        assert_eq!(result.arguments[0], OsString::from("file1.txt"));
        assert_eq!(result.arguments[1], OsString::from("file2.txt"));
    }

    #[test]
    fn test_unknown_option_error() {
        let options = standard_options();
        let args = vec![OsString::from("test-cmd"), OsString::from("--unknown")];

        let result = parse_command_line(&options, args.into_iter());
        assert!(matches!(result, Err(ParseError::UnknownOption(_))));
    }

    #[test]
    fn test_combined_short_flags() {
        let mut options = standard_options();
        options.push(OptionDefinition {
            flag: 'm',
            name: "mode".to_string(),
            has_value: false,
            default_value: None,
            validator: None,
            help_text: "Test mode".to_string(),
        });

        let args = vec![OsString::from("test-cmd"), OsString::from("-hm")];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("help"));
        assert!(result.is_option_set("mode"));
    }

    #[test]
    fn test_long_option_with_value() {
        let mut options = standard_options();
        options.push(OptionDefinition {
            flag: 'f',
            name: "file".to_string(),
            has_value: true,
            default_value: None,
            validator: None,
            help_text: "File path".to_string(),
        });

        let args = vec![
            OsString::from("test-cmd"),
            OsString::from("--file=test.txt"),
        ];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("file"));
        assert_eq!(result.option_value("file").unwrap(), OsStr::new("test.txt"));
    }

    #[test]
    fn test_short_flag_with_value() {
        let mut options = standard_options();
        options.push(OptionDefinition {
            flag: 'f',
            name: "file".to_string(),
            has_value: true,
            default_value: None,
            validator: None,
            help_text: "File path".to_string(),
        });

        let args = vec![
            OsString::from("test-cmd"),
            OsString::from("-f"),
            OsString::from("test.txt"),
        ];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("file"));
        assert_eq!(result.option_value("file").unwrap(), OsStr::new("test.txt"));
    }

    #[test]
    fn test_missing_required_value() {
        let mut options = standard_options();
        options.push(OptionDefinition {
            flag: 'f',
            name: "file".to_string(),
            has_value: true,
            default_value: None,
            validator: None,
            help_text: "File path".to_string(),
        });

        let args = vec![OsString::from("test-cmd"), OsString::from("-f")];

        let result = parse_command_line(&options, args.into_iter());
        assert!(matches!(result, Err(ParseError::MissingValue(_))));
    }

    #[test]
    fn test_default_value_when_no_value_provided() {
        let mut options = standard_options();
        options.push(OptionDefinition {
            flag: 'o',
            name: "output".to_string(),
            has_value: true,
            default_value: Some(OsString::from("default.txt")),
            validator: None,
            help_text: "Output file".to_string(),
        });

        let args = vec![OsString::from("test-cmd"), OsString::from("-o")];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("output"));
        assert_eq!(
            result.option_value("output").unwrap(),
            OsStr::new("default.txt")
        );
    }

    #[test]
    fn test_duplicate_option_error() {
        let options = standard_options();
        let args = vec![
            OsString::from("test-cmd"),
            OsString::from("--help"),
            OsString::from("--help"),
        ];

        let result = parse_command_line(&options, args.into_iter());
        assert!(matches!(result, Err(ParseError::DuplicateOption(_))));
    }

    #[test]
    fn test_double_dash_separator() {
        let options = standard_options();
        let args = vec![
            OsString::from("test-cmd"),
            OsString::from("--help"),
            OsString::from("--"),
            OsString::from("--not-an-option"),
            OsString::from("file.txt"),
        ];

        let result = parse_command_line(&options, args.into_iter()).unwrap();
        assert!(result.is_option_set("help"));
        assert_eq!(result.arguments.len(), 2);
        assert_eq!(result.arguments[0], OsString::from("--not-an-option"));
        assert_eq!(result.arguments[1], OsString::from("file.txt"));
    }

    #[test]
    fn test_option_value_or_default() {
        let mut cmd = ParsedCommand {
            executable_path: OsString::from("test"),
            options: HashMap::new(),
            arguments: Vec::new(),
        };

        cmd.options
            .insert("test".to_string(), Some(OsString::from("value")));

        assert_eq!(
            cmd.option_value_or_default("test", OsStr::new("default")),
            OsStr::new("value")
        );
        assert_eq!(
            cmd.option_value_or_default("missing", OsStr::new("default")),
            OsStr::new("default")
        );
    }

    #[test]
    fn test_generate_help() {
        let options = standard_options();
        let help = generate_help("testcmd", "Test command", "[OPTIONS] files...", &options);

        assert!(help.contains("testcmd"));
        assert!(help.contains("Test command"));
        assert!(help.contains("--help"));
        assert!(help.contains("--version"));
    }

    #[test]
    fn test_validate_positive_integer() {
        assert!(validate_positive_integer(OsStr::new("42")).is_ok());
        assert!(validate_positive_integer(OsStr::new("1")).is_ok());
        assert!(validate_positive_integer(OsStr::new("0")).is_err());
        assert!(validate_positive_integer(OsStr::new("-1")).is_err());
        assert!(validate_positive_integer(OsStr::new("abc")).is_err());
    }

    #[test]
    fn test_validate_existing_file() {
        // Test with a file that should exist (current dir)
        assert!(validate_existing_file(OsStr::new(".")).is_ok());

        // Test with a file that shouldn't exist
        assert!(validate_existing_file(OsStr::new("/nonexistent/file/path")).is_err());
    }

    #[test]
    fn test_validate_version_mode() {
        // Test valid modes
        assert!(validate_version_mode(OsStr::new("version")).is_ok());
        assert!(validate_version_mode(OsStr::new("v")).is_ok());
        assert!(validate_version_mode(OsStr::new("copyright")).is_ok());
        assert!(validate_version_mode(OsStr::new("c")).is_ok());
        assert!(validate_version_mode(OsStr::new("verbose")).is_ok());
        assert!(validate_version_mode(OsStr::new("VERSION")).is_ok()); // case insensitive

        // Test invalid modes
        assert!(validate_version_mode(OsStr::new("invalid")).is_err());
        assert!(validate_version_mode(OsStr::new("")).is_err());
        assert!(validate_version_mode(OsStr::new("help")).is_err());
    }

    #[test]
    fn test_validate_file_path() {
        // Test valid paths
        assert!(validate_file_path(OsStr::new("valid/path.txt")).is_ok());
        assert!(validate_file_path(OsStr::new("simple.txt")).is_ok());
        assert!(validate_file_path(OsStr::new("/absolute/path")).is_ok());
        assert!(validate_file_path(OsStr::new("./relative/path")).is_ok());

        // Test path with null byte (should fail)
        let null_path = unsafe {
            std::str::from_utf8_unchecked(&[b'f', b'i', b'l', b'e', 0, b't', b'x', b't'])
        };
        assert!(validate_file_path(OsStr::new(null_path)).is_err());

        // Test excessively long path
        let long_path = "a".repeat(5000);
        assert!(validate_file_path(OsStr::new(&long_path)).is_err());

        // Test reasonable length path
        let ok_path = "a".repeat(100);
        assert!(validate_file_path(OsStr::new(&ok_path)).is_ok());
    }

    #[test]
    fn test_uuencode_and_base64_blocks_encode_short_inputs() {
        let mut output = [0; 4];

        assert_eq!(uuencode_block(b"A", &mut output), 4);
        assert_eq!(&output, b"00``");
        assert_eq!(uuencode_block(b"AB", &mut output), 4);
        assert_eq!(&output, b"04(`");
        assert_eq!(uuencode_block(b"Cat", &mut output), 4);
        assert_eq!(&output, b"0V%T");

        assert_eq!(base64_encode_block(b"A", &mut output), 4);
        assert_eq!(&output, b"QQ==");
        assert_eq!(base64_encode_block(b"AB", &mut output), 4);
        assert_eq!(&output, b"QUI=");
        assert_eq!(base64_encode_block(b"Cat", &mut output), 4);
        assert_eq!(&output, b"Q2F0");
    }

    #[test]
    fn base64_encoded_filename_retains_required_padding() {
        assert_eq!(base64_encode_filename("filename"), "ZmlsZW5hbWU=");
    }

    #[test]
    fn reads_uuencode_headers_after_preamble() {
        let variants = [
            ("begin 640 output.bin", 0o640, "output.bin", false),
            ("begin-base64 640 output.bin", 0o640, "output.bin", true),
            (
                "begin-encoded 600 b3V0cHV0LmJpbg==",
                0o600,
                "output.bin",
                false,
            ),
            (
                "begin-base64-encoded 600 b3V0cHV0LmJpbg==",
                0o600,
                "output.bin",
                true,
            ),
            (
                "begin-encoded-base64 600 b3V0cHV0LmJpbg==",
                0o600,
                "output.bin",
                true,
            ),
        ];

        for (line, mode, filename, is_base64) in variants {
            let input = format!("mail preamble\r\n{line}\r\n");
            let mut reader = std::io::Cursor::new(input);
            let header = uudecode::read_header(&mut reader).unwrap();

            assert_eq!(header.mode, mode, "{line}");
            assert_eq!(header.filename, filename, "{line}");
            assert_eq!(
                header.encoding,
                if is_base64 {
                    uudecode::Encoding::Base64
                } else {
                    uudecode::Encoding::Uu
                },
                "{line}"
            );
        }
    }

    #[test]
    fn skips_preamble_lines_that_only_start_with_begin() {
        let encoded = b"beginning of the message\nbegin 640 output.bin\n";
        let mut reader = std::io::Cursor::new(encoded);

        let header = uudecode::read_header(&mut reader).unwrap();

        assert_eq!(header.filename, "output.bin");
        assert_eq!(header.mode, 0o640);
    }

    #[test]
    fn decodes_classic_body_and_leaves_trailing_text_unread() {
        let encoded = b"begin 640 output.bin\n\"04(`\r\n`\r\nend\r\ntrailing text\n";
        let mut reader = std::io::Cursor::new(encoded);
        let header = uudecode::read_header(&mut reader).unwrap();
        let mut output = Vec::new();

        uudecode::decode_body(&mut reader, &header, &mut output).unwrap();

        assert_eq!(output, b"AB");
        let mut trailing = String::new();
        std::io::BufRead::read_line(&mut reader, &mut trailing).unwrap();
        assert_eq!(trailing, "trailing text\n");
    }

    #[test]
    fn decodes_wrapped_base64_body_and_leaves_trailing_text_unread() {
        let encoded = b"begin-base64 640 output.bin\nQ2\r\nF0\r\n====\r\ntrailing text\n";
        let mut reader = std::io::Cursor::new(encoded);
        let header = uudecode::read_header(&mut reader).unwrap();
        let mut output = Vec::new();

        uudecode::decode_body(&mut reader, &header, &mut output).unwrap();

        assert_eq!(output, b"Cat");
        let mut trailing = String::new();
        std::io::BufRead::read_line(&mut reader, &mut trailing).unwrap();
        assert_eq!(trailing, "trailing text\n");
    }

    #[test]
    fn test_encode_stream_line_boundaries_and_trailers() {
        for length in [0, 1, 2, 3, 44, 45, 46] {
            let input = vec![b'a'; length];

            for use_base64 in [false, true] {
                let mut encoded = Vec::new();
                encode(&mut input.as_slice(), &mut encoded, use_base64).unwrap();
                let encoded = String::from_utf8(encoded).unwrap();
                let lines: Vec<&str> = encoded.lines().collect();
                let expected_line_count = length.div_ceil(45);
                assert_eq!(lines.len(), expected_line_count, "length {length}");

                for (line_index, line) in lines.iter().enumerate() {
                    let chunk_len = (length - line_index * 45).min(45);
                    let expected_len = if use_base64 {
                        4 * chunk_len.div_ceil(3)
                    } else {
                        1 + 4 * chunk_len.div_ceil(3)
                    };
                    assert_eq!(line.len(), expected_len, "length {length}");
                }

                let mut trailer = Vec::new();
                write_uuencode_trailer(&mut trailer, use_base64).unwrap();
                assert_eq!(
                    trailer,
                    if use_base64 {
                        b"====\n".as_slice()
                    } else {
                        b"`\nend\n".as_slice()
                    }
                );
            }
        }
    }

    struct ShortReader<'a> {
        remaining: &'a [u8],
        max_read: usize,
    }

    impl std::io::Read for ShortReader<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = buffer.len().min(self.max_read).min(self.remaining.len());
            buffer[..count].copy_from_slice(&self.remaining[..count]);
            self.remaining = &self.remaining[count..];
            Ok(count)
        }
    }

    struct FailingReader<'a> {
        remaining: &'a [u8],
    }

    impl std::io::Read for FailingReader<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if !self.remaining.is_empty() {
                let count = buffer.len().min(self.remaining.len());
                buffer[..count].copy_from_slice(&self.remaining[..count]);
                self.remaining = &self.remaining[count..];
                return Ok(count);
            }
            Err(std::io::Error::other("injected read failure"))
        }
    }

    struct CountingWriter {
        bytes: Vec<u8>,
        write_calls: usize,
    }

    impl std::io::Write for CountingWriter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.write_calls += 1;
            self.bytes.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn encode_preserves_data_across_short_reads() {
        let input = (0..=255).cycle().take(4097).collect::<Vec<_>>();

        for use_base64 in [false, true] {
            let mut short_read_output = Vec::new();
            encode(
                &mut ShortReader {
                    remaining: &input,
                    max_read: 7,
                },
                &mut short_read_output,
                use_base64,
            )
            .unwrap();

            let mut regular_output = Vec::new();
            encode(&mut input.as_slice(), &mut regular_output, use_base64).unwrap();

            assert_eq!(short_read_output, regular_output);
        }
    }

    #[test]
    fn encode_writes_buffered_records_before_returning_a_read_error() {
        let input = [b'x'; 45];
        let mut output = Vec::new();

        let error =
            encode(&mut FailingReader { remaining: &input }, &mut output, false).unwrap_err();

        let mut expected = Vec::new();
        encode(&mut input.as_slice(), &mut expected, false).unwrap();

        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(output, expected);
    }

    #[test]
    fn encode_batches_writes_for_large_inputs() {
        let input = (0..=255).cycle().take(20_000).collect::<Vec<_>>();

        for use_base64 in [false, true] {
            let mut output = CountingWriter {
                bytes: Vec::new(),
                write_calls: 0,
            };
            encode(&mut input.as_slice(), &mut output, use_base64).unwrap();

            let mut expected = Vec::new();
            encode(&mut input.as_slice(), &mut expected, use_base64).unwrap();

            assert_eq!(output.bytes, expected);
            assert!(
                output.write_calls < input.len() / 45,
                "expected batched writes for {use_base64} format, got {} for {} bytes",
                output.write_calls,
                input.len()
            );
        }
    }

    #[test]
    fn decodes_classic_records_with_one_write_per_line() {
        let input = (0..=255).cycle().take(451).collect::<Vec<_>>();
        let mut encoded = Vec::new();
        write_uuencode_header(&mut encoded, 0o644, "payload.bin", false, false).unwrap();
        encode(&mut input.as_slice(), &mut encoded, false).unwrap();
        write_uuencode_trailer(&mut encoded, false).unwrap();

        let mut reader = std::io::Cursor::new(encoded);
        let header = uudecode::read_header(&mut reader).unwrap();
        let mut output = CountingWriter {
            bytes: Vec::new(),
            write_calls: 0,
        };
        uudecode::decode_body(&mut reader, &header, &mut output).unwrap();

        assert_eq!(output.bytes, input);
        assert_eq!(output.write_calls, input.len().div_ceil(45));
    }

    #[test]
    fn preserves_classic_output_when_a_later_record_is_invalid() {
        let encoded = b"begin 644 payload.bin\n#0V%T\nshort\n";
        let mut reader = std::io::Cursor::new(encoded);
        let header = uudecode::read_header(&mut reader).unwrap();
        let mut output = Vec::new();

        assert!(uudecode::decode_body(&mut reader, &header, &mut output).is_err());
        assert_eq!(output, b"Cat");
    }
}
