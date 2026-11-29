//! Bounded reader and writer for sharutils option preset files.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

/// Maximum number of bytes accepted in a preset file.
pub const MAX_PRESET_BYTES: usize = 1024 * 1024;
/// Maximum length of a physical line in a preset file.
pub const MAX_PRESET_LINE_BYTES: usize = 64 * 1024;
const MAX_PRESET_OPTIONS: usize = 4096;

/// One option from a sharutils preset file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetOption {
    /// Long option name without leading dashes.
    pub name: String,
    /// Value associated with the option, if it takes one.
    pub value: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionStyle {
    Ini,
    ProcessingInstruction,
}

/// Parses common options and the selected program's section from preset text.
///
/// The `program` argument must be `shar` or `unshar`. Common options before
/// the first program section are returned along with options from the selected
/// section.
///
/// # Errors
///
/// Returns `InvalidData` for malformed, mixed-style, or oversized input.
pub fn parse(input: &str, program: &str) -> io::Result<Vec<PresetOption>> {
    validate_program(program)?;
    if input.len() > MAX_PRESET_BYTES {
        return Err(invalid_data("preset file exceeds the maximum size"));
    }

    let lines = logical_lines(input)?;
    let final_line = lines.last().map_or(1, |(number, _)| *number);
    let mut style = None;
    let mut selected = true;
    let mut compound = None;
    let mut options = Vec::new();

    for (line_number, line) in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }

        if line.starts_with('[') || line.starts_with("<?program") {
            let current_style = if line.starts_with('[') {
                SectionStyle::Ini
            } else {
                SectionStyle::ProcessingInstruction
            };
            if style.is_some_and(|existing| existing != current_style) {
                return Err(parse_error(line_number, "cannot mix preset section styles"));
            }
            style = Some(current_style);
            selected = match current_style {
                SectionStyle::Ini => {
                    let name = line
                        .strip_prefix('[')
                        .and_then(|value| value.strip_suffix(']'))
                        .ok_or_else(|| parse_error(line_number, "invalid preset section"))?;
                    section_matches(name, program, line_number)?
                }
                SectionStyle::ProcessingInstruction => {
                    let name = line
                        .strip_prefix("<?program ")
                        .and_then(|value| {
                            value.strip_suffix("?>").or_else(|| value.strip_suffix('>'))
                        })
                        .ok_or_else(|| parse_error(line_number, "invalid program section"))?;
                    section_matches(name, program, line_number)?
                }
            };
            continue;
        }

        if let Some(parent) = compound.as_ref() {
            let closing = format!("</{parent}>");
            if line == closing {
                compound = None;
                continue;
            }
            if let Some((child, value)) = parse_xml_element(line, line_number)? {
                let name = format!("{parent}.{child}");
                push_option(
                    &mut options,
                    selected,
                    PresetOption {
                        name,
                        value: Some(value),
                    },
                    line_number,
                )?;
                continue;
            }
            return Err(parse_error(
                line_number,
                "expected a compound option value or closing tag",
            ));
        }

        if line.starts_with('<') {
            if let Some((name, value)) = parse_xml_element(line, line_number)? {
                push_option(
                    &mut options,
                    selected,
                    PresetOption {
                        name,
                        value: Some(value),
                    },
                    line_number,
                )?;
                continue;
            }
            let name = line
                .strip_prefix('<')
                .and_then(|value| value.strip_suffix('>'))
                .ok_or_else(|| parse_error(line_number, "invalid compound option"))?;
            validate_name(name).map_err(|error| parse_error(line_number, &error))?;
            compound = Some(name.to_owned());
            continue;
        }

        let option = parse_assignment(line, line_number)?;
        push_option(&mut options, selected, option, line_number)?;
    }

    if compound.is_some() {
        return Err(parse_error(final_line, "unterminated compound option"));
    }
    Ok(options)
}

/// Reads and parses an explicit preset file.
pub fn read(path: &Path, program: &str) -> io::Result<Vec<PresetOption>> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take((MAX_PRESET_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PRESET_BYTES {
        return Err(invalid_data("preset file exceeds the maximum size"));
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid_data("preset file is not UTF-8"))?;
    parse(&text, program)
}

/// Reads the preset at `HOME/.sharrc`, or treats `home` itself as the file
/// when it names a regular file. A missing HOME path or missing `.sharrc`
/// produces an empty option list.
pub fn read_home(home: &Path, program: &str) -> io::Result<Vec<PresetOption>> {
    validate_program(program)?;
    match fs::metadata(home) {
        Ok(metadata) if metadata.is_file() => read(home, program),
        Ok(metadata) if metadata.is_dir() => read_optional(&home.join(".sharrc"), program),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HOME must be a regular file or directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Writes options to a program-specific preset section.
pub fn save(path: &Path, program: &str, options: &[PresetOption]) -> io::Result<()> {
    validate_program(program)?;
    if options.len() > MAX_PRESET_OPTIONS {
        return Err(invalid_data("too many preset options"));
    }
    let mut contents = format!("[{}]\n", program.to_ascii_uppercase());
    for option in options {
        validate_name(&option.name).map_err(|error| invalid_data(&error))?;
        if let Some(value) = &option.value {
            validate_value(value).map_err(|error| invalid_data(&error))?;
            contents.push_str(&format!("{}={value}\n", option.name));
        } else {
            contents.push_str(&format!("{}\n", option.name));
        }
        if contents.len() > MAX_PRESET_BYTES {
            return Err(invalid_data("preset file exceeds the maximum size"));
        }
    }
    let mut file = File::create(path)?;
    file.write_all(contents.as_bytes())?;
    file.flush()
}

fn read_optional(path: &Path, program: &str) -> io::Result<Vec<PresetOption>> {
    match read(path, program) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result,
    }
}

fn logical_lines(input: &str) -> io::Result<Vec<(usize, String)>> {
    let mut lines = Vec::new();
    let mut pending = String::new();
    let mut pending_line = 0;
    for (index, physical) in input.lines().enumerate() {
        let line_number = index + 1;
        if physical.len() > MAX_PRESET_LINE_BYTES {
            return Err(parse_error(
                line_number,
                "preset line exceeds the maximum length",
            ));
        }
        let trimmed_end = physical.trim_end();
        let continued = trimmed_end.ends_with('\\');
        let fragment = if continued {
            trimmed_end[..trimmed_end.len() - 1].trim_end()
        } else {
            physical.trim_start()
        };
        if pending.is_empty() {
            pending_line = line_number;
        } else if !fragment.is_empty() {
            pending.push(' ');
        }
        pending.push_str(fragment);
        if !continued {
            lines.push((pending_line, std::mem::take(&mut pending)));
        }
    }
    if !pending.is_empty() {
        return Err(parse_error(pending_line, "unfinished line continuation"));
    }
    Ok(lines)
}

fn section_matches(section: &str, program: &str, line: usize) -> io::Result<bool> {
    let section = section.trim();
    if section.eq_ignore_ascii_case(program) {
        Ok(true)
    } else if section.eq_ignore_ascii_case("shar") || section.eq_ignore_ascii_case("unshar") {
        Ok(false)
    } else {
        Err(parse_error(line, "unknown preset program section"))
    }
}

fn parse_assignment(line: &str, line_number: usize) -> io::Result<PresetOption> {
    let separator = line
        .char_indices()
        .find(|(_, character)| matches!(character, '=' | ':'))
        .map(|(index, character)| (index, character.len_utf8()));
    let (name, value) = if let Some((index, separator_length)) = separator {
        (
            line[..index].trim(),
            Some(line[index + separator_length..].trim().to_owned()),
        )
    } else if let Some(index) = line.find(char::is_whitespace) {
        (line[..index].trim(), Some(line[index..].trim().to_owned()))
    } else {
        (line, None)
    };
    validate_name(name).map_err(|error| parse_error(line_number, &error))?;
    if let Some(value) = &value {
        validate_value(value).map_err(|error| parse_error(line_number, &error))?;
    }
    Ok(PresetOption {
        name: name.to_owned(),
        value,
    })
}

fn parse_xml_element(line: &str, line_number: usize) -> io::Result<Option<(String, String)>> {
    let Some(open_end) = line.find('>') else {
        return Ok(None);
    };
    if !line.starts_with('<') || line.starts_with("</") {
        return Ok(None);
    }
    let name = &line[1..open_end];
    validate_name(name).map_err(|error| parse_error(line_number, &error))?;
    let close = format!("</{name}>");
    let Some(close_start) = line.rfind(&close) else {
        return Ok(None);
    };
    if close_start < open_end + 1 || close_start + close.len() != line.len() {
        return Err(parse_error(line_number, "malformed XML-style option value"));
    }
    let value = decode_entities(&line[open_end + 1..close_start])
        .map_err(|error| parse_error(line_number, &error))?;
    validate_value(&value).map_err(|error| parse_error(line_number, &error))?;
    Ok(Some((name.to_owned(), value)))
}

fn decode_entities(value: &str) -> Result<String, String> {
    let mut output = String::new();
    let mut remaining = value;
    while let Some(start) = remaining.find('&') {
        output.push_str(&remaining[..start]);
        let Some(end) = remaining[start..].find(';') else {
            return Err("unterminated XML entity".into());
        };
        let entity = &remaining[start + 1..start + end];
        match entity {
            "lt" => output.push('<'),
            "gt" => output.push('>'),
            "amp" => output.push('&'),
            "quot" => output.push('"'),
            "apos" => output.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| "invalid numeric XML entity")?;
                output.push(char::from_u32(code).ok_or("invalid numeric XML entity")?);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| "invalid numeric XML entity")?;
                output.push(char::from_u32(code).ok_or("invalid numeric XML entity")?);
            }
            _ => return Err("unknown XML entity".into()),
        }
        remaining = &remaining[start + end + 1..];
    }
    output.push_str(remaining);
    Ok(output)
}

fn push_option(
    options: &mut Vec<PresetOption>,
    selected: bool,
    option: PresetOption,
    line: usize,
) -> io::Result<()> {
    if selected {
        if options.len() == MAX_PRESET_OPTIONS {
            return Err(parse_error(line, "too many preset options"));
        }
        options.push(option);
    }
    Ok(())
}

fn validate_program(program: &str) -> io::Result<()> {
    if program.eq_ignore_ascii_case("shar") || program.eq_ignore_ascii_case("unshar") {
        Ok(())
    } else {
        Err(invalid_data("program must be shar or unshar"))
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    if name.is_empty()
        || name.len() > 256
        || !chars
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
        || !chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        return Err("invalid preset option name".into());
    }
    Ok(())
}

fn validate_value(value: &str) -> Result<(), String> {
    if value.len() > MAX_PRESET_LINE_BYTES || value.chars().any(|character| character.is_control())
    {
        return Err("invalid preset option value".into());
    }
    Ok(())
}

fn parse_error(line: usize, message: &str) -> io::Error {
    invalid_data(&format!("line {line}: {message}"))
}

fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}
