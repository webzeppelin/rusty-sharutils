use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::process;

use sharutils_core::uudecode::{Header, decode_body, read_header};
use sharutils_core::{
    OptionDefinition, generate_help, handle_more_help, handle_version_output, parse_command_line,
    print_config_file_options, standard_options, validate_file_path, validate_version_mode,
};

/// Returns uudecode-specific command line options.
fn uudecode_options() -> Vec<OptionDefinition> {
    vec![
        OptionDefinition {
            flag: 'o',
            name: "output-file".to_string(),
            has_value: true,
            default_value: None,
            validator: Some(validate_file_path),
            help_text: "Direct output to file".to_string(),
        },
        OptionDefinition {
            flag: 'c',
            name: "ignore-chmod".to_string(),
            has_value: false,
            default_value: None,
            validator: None,
            help_text: "Ignore fchmod(3P) errors".to_string(),
        },
        OptionDefinition {
            flag: 'v',
            name: "version".to_string(),
            has_value: true,
            default_value: Some(OsString::from("copyright")),
            validator: Some(validate_version_mode),
            help_text: "Output version information and exit [=MODE]".to_string(),
        },
        OptionDefinition {
            flag: '!',
            name: "more-help".to_string(),
            has_value: false,
            default_value: None,
            validator: None,
            help_text: "Extended usage information passed through pager".to_string(),
        },
        OptionDefinition {
            flag: 'R',
            name: "save-opts".to_string(),
            has_value: true,
            default_value: None,
            validator: Some(validate_file_path),
            help_text: "Save the option state to a config file [=FILE]".to_string(),
        },
        OptionDefinition {
            flag: 'r',
            name: "load-opts".to_string(),
            has_value: true,
            default_value: None,
            validator: Some(validate_file_path),
            help_text: "Load options from the config file FILE".to_string(),
        },
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = standard_options();
    options.retain(|option| option.name != "version");
    options.extend(uudecode_options());

    let args: Vec<OsString> = std::env::args_os().collect();
    let parsed = match parse_command_line(&options, args.into_iter()) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("Error: {error}");
            eprintln!("\nUse --help for usage information.");
            process::exit(1);
        }
    };

    if parsed.is_option_set("help") {
        println!(
            "{}",
            generate_help(
                "uudecode",
                "Decode an encoded file",
                "[OPTIONS] [input-file...]",
                &options
            )
        );
        return Ok(());
    }

    if parsed.is_option_set("more-help") {
        handle_more_help(
            "uudecode",
            "Decode an encoded file",
            "[OPTIONS] [input-file...]",
            &options,
        );
        return Ok(());
    }

    if parsed.is_option_set("version") {
        handle_version_output(parsed.option_value("version"), "uudecode");
        return Ok(());
    }

    if parsed.is_option_set("output-file") && parsed.arguments.len() > 1 {
        eprintln!("Error: --output-file cannot be used when multiple input files are provided");
        eprintln!(
            "When decoding multiple files, each must specify its own output filename in the encoded data"
        );
        process::exit(1);
    }

    let output_file = parsed.option_value("output-file");
    let ignore_chmod = parsed.is_option_set("ignore-chmod");
    if parsed.arguments.is_empty() {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        decode_input(&mut reader, output_file, ignore_chmod)?;
    } else {
        for input in &parsed.arguments {
            if input == OsStr::new("-") {
                let stdin = io::stdin();
                let mut reader = BufReader::new(stdin.lock());
                decode_input(&mut reader, output_file, ignore_chmod)?;
            } else {
                let file = File::open(Path::new(input))?;
                let mut reader = BufReader::new(file);
                decode_input(&mut reader, output_file, ignore_chmod)?;
            }
        }
    }

    print_config_file_options(&parsed);
    Ok(())
}

fn decode_input<R: BufRead>(
    reader: &mut R,
    output_override: Option<&OsStr>,
    ignore_chmod: bool,
) -> io::Result<()> {
    let header = read_header(reader)?;
    let output_name = output_override.unwrap_or_else(|| OsStr::new(&header.filename));
    if output_name == OsStr::new("-") || output_name == OsStr::new("/dev/stdout") {
        let stdout = io::stdout();
        let mut output = BufWriter::new(stdout.lock());
        let decode_result = decode_body(reader, &header, &mut output);
        let flush_result = output.flush();
        decode_result?;
        flush_result
    } else {
        let output_file = File::create(Path::new(output_name))?;
        apply_mode(&output_file, &header, output_name, ignore_chmod)?;
        let mut output = BufWriter::new(output_file);
        let decode_result = decode_body(reader, &header, &mut output);
        let flush_result = output.flush();
        decode_result?;
        flush_result
    }
}

#[cfg(unix)]
fn apply_mode(
    file: &File,
    header: &Header,
    filename: &OsStr,
    ignore_chmod: bool,
) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let permissions = std::fs::Permissions::from_mode(header.mode & 0o777);
    if let Err(error) = file.set_permissions(permissions) {
        if ignore_chmod {
            eprintln!("uudecode: warning: could not set permissions for {filename:?}: {error}");
        } else {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_mode(
    _file: &File,
    _header: &Header,
    _filename: &OsStr,
    _ignore_chmod: bool,
) -> io::Result<()> {
    Ok(())
}
