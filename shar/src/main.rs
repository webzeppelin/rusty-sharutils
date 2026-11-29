use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Mixed,
    Binary,
    Text,
}

#[derive(Clone)]
struct ArchiveSettings {
    digest: bool,
    size: bool,
    timestamp: bool,
    force_prefix: bool,
    no_piping: bool,
    query_user: bool,
    quiet: bool,
    delimiter: String,
    compression: Option<sharutils_core::compression::CompressionFormat>,
    compression_level: u8,
}

struct PreparedArguments {
    args: Vec<OsString>,
    save_path: Option<PathBuf>,
}

fn prepare_arguments(arguments: Vec<OsString>) -> Result<PreparedArguments, String> {
    let no_load = arguments
        .iter()
        .any(|argument| argument == "--no-load-opts");
    let mut command_args = Vec::new();
    let mut load_paths = Vec::new();
    let mut save_path = None;
    let mut save_requested = false;
    let mut options = true;
    let mut intermix_type = false;
    let mut index = 0;
    while index < arguments.len() {
        let argument = &arguments[index];
        if !options {
            command_args.push(argument.clone());
            index += 1;
            continue;
        }
        if argument == "--" {
            options = false;
            command_args.push(argument.clone());
            index += 1;
            continue;
        }
        if argument == "--no-load-opts" {
            index += 1;
            continue;
        }
        if argument == "-r" || argument == "--load-opts" {
            let path = arguments
                .get(index + 1)
                .ok_or_else(|| format!("{argument:?} requires a file"))?;
            load_paths.push(PathBuf::from(path));
            index += 2;
            continue;
        }
        if let Some(path) = argument
            .to_str()
            .and_then(|value| value.strip_prefix("--load-opts="))
            .or_else(|| argument.to_str().and_then(|value| value.strip_prefix("-r")))
        {
            if path.is_empty() {
                return Err("load-opts requires a file".into());
            }
            load_paths.push(PathBuf::from(path));
            index += 1;
            continue;
        }
        if argument == "-R" || argument == "--save-opts" {
            save_requested = true;
            if let Some(path) = arguments
                .get(index + 1)
                .filter(|path| !path.to_string_lossy().starts_with('-'))
            {
                save_path = Some(PathBuf::from(path));
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if let Some(path) = argument
            .to_str()
            .and_then(|value| value.strip_prefix("--save-opts="))
            .or_else(|| argument.to_str().and_then(|value| value.strip_prefix("-R")))
        {
            save_requested = true;
            if !path.is_empty() {
                save_path = Some(PathBuf::from(path));
            }
            index += 1;
            continue;
        }
        command_args.push(argument.clone());
        if argument
            .to_str()
            .is_some_and(|value| value == "-p" || value == "--intermix-type" || value == "-P")
        {
            intermix_type |= argument == "-p" || argument == "--intermix-type";
            index += 1;
            continue;
        }
        if expects_separate_value(argument) {
            index += 1;
            if index < arguments.len() {
                command_args.push(arguments[index].clone());
                index += 1;
            }
            continue;
        }
        if !argument.to_string_lossy().starts_with('-') && !intermix_type {
            options = false;
        }
        index += 1;
    }

    let mut preset_args = Vec::new();
    if !no_load {
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            let source = if fs::metadata(&home).is_ok_and(|metadata| metadata.is_dir()) {
                home.join(".sharrc")
            } else {
                home.clone()
            };
            let loaded = sharutils_core::presets::read_home(&home, "shar")
                .map_err(|error| format!("{}: {error}", source.display()))?;
            append_preset_args(&mut preset_args, &source, loaded)?;
            for path in load_paths {
                let loaded = sharutils_core::presets::read(&path, "shar")
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                append_preset_args(&mut preset_args, &path, loaded)?;
            }
        } else if !load_paths.is_empty() {
            for path in load_paths {
                let loaded = sharutils_core::presets::read(&path, "shar")
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                append_preset_args(&mut preset_args, &path, loaded)?;
            }
        }
    }
    if save_requested && save_path.is_none() {
        save_path = Some(default_preset_path()?);
    }
    preset_args.extend(command_args);
    Ok(PreparedArguments {
        args: preset_args,
        save_path,
    })
}

fn expects_separate_value(argument: &OsString) -> bool {
    matches!(
        argument.to_str(),
        Some(
            "-I" | "-o"
                | "-l"
                | "-L"
                | "-d"
                | "-C"
                | "-g"
                | "-n"
                | "-s"
                | "--archive-name"
                | "--compactor"
                | "--here-delimiter"
                | "--input-file-list"
                | "--level-for-gzip"
                | "--level-of-compression"
                | "--output-prefix"
                | "--split-size-limit"
                | "--submitter"
                | "--whole-size-limit"
        )
    )
}
fn append_preset_args(
    args: &mut Vec<OsString>,
    source: &Path,
    options: Vec<sharutils_core::presets::PresetOption>,
) -> Result<(), String> {
    for option in options {
        validate_preset_option(&option)
            .map_err(|error| format!("{}: option --{}: {error}", source.display(), option.name))?;
        let argument = match option.value {
            Some(value) => format!("--{}={value}", option.name),
            None => format!("--{}", option.name),
        };
        args.push(OsString::from(argument));
    }
    Ok(())
}

fn add_saved_option(
    options: &mut Vec<sharutils_core::presets::PresetOption>,
    name: &str,
    value: Option<String>,
) {
    options.push(sharutils_core::presets::PresetOption {
        name: name.into(),
        value,
    });
}

fn path_value(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "preset paths must be valid UTF-8".into())
}

fn validate_version_mode(mode: Option<&str>) -> Result<(), String> {
    if let Some(mode) = mode {
        if mode.is_empty() {
            return Err("version mode must not be empty".into());
        }
        for character in mode.chars() {
            if !matches!(character, 'v' | 'c' | 'n') {
                return Err(format!("invalid version mode: {mode}"));
            }
        }
    }
    Ok(())
}

fn print_version(mode: Option<&str>) -> io::Result<()> {
    validate_version_mode(mode)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mode = mode.unwrap_or("v");
    for character in mode.chars() {
        let mode = match character {
            'v' => "v",
            'c' => "c",
            'n' => "verbose",
            _ => unreachable!("version mode validated"),
        };
        sharutils_core::handle_version_output(Some(std::ffi::OsStr::new(mode)), "shar");
    }
    Ok(())
}

fn print_help() {
    println!(
        "shar (rusty-sharutils) - create a shell archive\n\
         Usage: shar [OPTION]... [FILE]...\n\
         \n\
         Encoding: -M, -B, -T, -V\n\
         Compression: -C PROGRAM, -g LEVEL, --gzip, -p, -P\n\
         Output: -o PREFIX, -l SIZE, -L SIZE, -I FILE\n\
         Headers: -a, -n NAME, -s NAME, -c\n\
         Extraction policy: -x, -X, -Q, -f\n\
         Configuration: -r FILE, -R[FILE], --no-load-opts\n\
         Other: -q, -t, --no-i18n, --print-text-domain-dir, -v[MODE], -h, -!"
    );
}

fn validate_preset_option(option: &sharutils_core::presets::PresetOption) -> Result<(), String> {
    let name = option.name.as_str();
    let takes_value = matches!(
        name,
        "archive-name"
            | "compactor"
            | "here-delimiter"
            | "input-file-list"
            | "level-for-gzip"
            | "level-of-compression"
            | "output-prefix"
            | "split-size-limit"
            | "submitter"
            | "version"
            | "whole-size-limit"
    );
    let known = takes_value
        || matches!(
            name,
            "basename"
                | "cut-mark"
                | "force-prefix"
                | "gzip"
                | "help"
                | "intermix-type"
                | "more-help"
                | "mixed-uuencode"
                | "net-headers"
                | "no-character-count"
                | "no-check-existing"
                | "no-i18n"
                | "no-md5-digest"
                | "no-piping"
                | "no-timestamp"
                | "print-text-domain-dir"
                | "quiet"
                | "quiet-unshar"
                | "query-user"
                | "silent"
                | "stdin-file-list"
                | "text-files"
                | "translate"
                | "uuencode"
                | "vanilla-operation"
        );
    if !known {
        return Err("unknown preset option".into());
    }
    let Some(value) = &option.value else {
        if takes_value && name != "version" {
            return Err("option requires a value".into());
        }
        return Ok(());
    };
    if !takes_value {
        return Err("option does not accept a value".into());
    }
    match name {
        "archive-name" | "submitter" => {
            header_value(std::ffi::OsStr::new(value))?;
        }
        "compactor" => {
            parse_compactor(std::ffi::OsStr::new(value))?;
        }
        "here-delimiter" => {
            custom_delimiter(std::ffi::OsStr::new(value))?;
        }
        "level-for-gzip" | "level-of-compression" => {
            parse_compression_level(std::ffi::OsStr::new(value))?;
        }
        "split-size-limit" | "whole-size-limit" => {
            parse_size(std::ffi::OsStr::new(value))?;
        }
        "version" => {
            validate_version_mode(Some(value))?;
        }
        _ => {}
    }
    Ok(())
}

fn default_preset_path() -> Result<PathBuf, String> {
    let home = env::var_os("HOME").ok_or("HOME is not set; cannot choose preset save path")?;
    let home = PathBuf::from(home);
    match fs::metadata(&home) {
        Ok(metadata) if metadata.is_file() => Ok(home),
        Ok(metadata) if metadata.is_dir() => Ok(home.join(".sharrc")),
        Ok(_) => Err("HOME must be a regular file or directory".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(home.join(".sharrc")),
        Err(error) => Err(format!("{}: {error}", home.display())),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("shar: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let prepared = prepare_arguments(env::args_os().skip(1).collect())?;
    let save_path = prepared.save_path;
    let mut paths = Vec::new();
    let mut options = true;
    let mut intermix_type = false;
    let mut args = prepared.args.into_iter();
    let mut encoding = Encoding::Mixed;
    let mut basename = false;
    let mut cut_mark = false;
    let mut archive_name = None;
    let mut submitter = None;
    let mut net_headers = false;
    let mut query_user = false;
    let mut quiet = false;
    let mut quiet_unshar = false;
    let mut translate = false;
    let mut no_i18n = false;
    let mut vanilla = false;
    let mut checks = ArchiveSettings {
        digest: true,
        size: true,
        timestamp: true,
        force_prefix: false,
        no_piping: false,
        query_user: false,
        quiet: false,
        delimiter: "SHAR_EOF".into(),
        compression: None,
        compression_level: 9,
    };
    let mut overwrite = false;
    let mut input_list = None;
    let mut output_prefix = None;
    let mut whole_size = None;
    let mut split_size = None;
    let mut delimiter_value = None;
    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "--help" || arg == "--more-help" || arg == "-h" || arg == "-!")
        {
            print_help();
            return Ok(());
        } else if options && arg == "--version" {
            print_version(None)?;
            return Ok(());
        } else if let Some(mode) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|value| value.strip_prefix("--version="))
        {
            print_version(Some(mode))?;
            return Ok(());
        } else if options && arg == "--print-text-domain-dir" {
            println!("/usr/share/locale");
            return Ok(());
        } else if options && (arg == "--net-headers" || arg == "-a") {
            net_headers = true;
        } else if options && (arg == "--query-user" || arg == "-X") {
            query_user = true;
            checks.query_user = true;
        } else if options && (arg == "-B" || arg == "--uuencode") {
            encoding = Encoding::Binary;
        } else if options && (arg == "-M" || arg == "--mixed-uuencode") {
            encoding = Encoding::Mixed;
        } else if options && (arg == "-T" || arg == "--text-files") {
            encoding = Encoding::Text;
        } else if options && (arg == "-f" || arg == "--basename") {
            basename = true;
        } else if options && arg == "--cut-mark" {
            cut_mark = true;
        } else if options && (arg == "--archive-name" || arg == "--submitter") {
            let value = header_value(&args.next().ok_or("header option requires a value")?)?;
            if arg == "--archive-name" {
                archive_name = Some(value);
            } else {
                submitter = Some(value);
            }
        } else if options && (arg == "-V" || arg == "--vanilla-operation") {
            vanilla = true;
            encoding = Encoding::Text;
        } else if options && (arg == "-q" || arg == "--quiet" || arg == "--silent") {
            quiet = true;
            checks.quiet = true;
        } else if options && (arg == "-Q" || arg == "--quiet-unshar") {
            quiet_unshar = true;
        } else if options && (arg == "-t" || arg == "--translate") {
            translate = true;
        } else if options && arg == "--no-i18n" {
            no_i18n = true;
        } else if options && arg == "--force-prefix" {
            checks.force_prefix = true;
        } else if options && arg == "--no-piping" {
            checks.no_piping = true;
        } else if options && (arg == "-p" || arg == "--intermix-type") {
            intermix_type = true;
        } else if options && arg == "--gzip" {
            checks.compression = Some(sharutils_core::compression::CompressionFormat::Gzip);
        } else if options && arg == "--compactor" {
            checks.compression =
                parse_compactor(&args.next().ok_or("compactor requires a value")?)?;
        } else if options && (arg == "--level-of-compression" || arg == "--level-for-gzip") {
            checks.compression_level =
                parse_compression_level(&args.next().ok_or("compression level requires a value")?)?;
        } else if options && arg == "--no-md5-digest" {
            checks.digest = false;
        } else if options && arg == "--no-character-count" {
            checks.size = false;
        } else if options && arg == "--no-timestamp" {
            checks.timestamp = false;
        } else if options && (arg == "-x" || arg == "--no-check-existing") {
            overwrite = true;
        } else if options && (arg == "-I" || arg == "--input-file-list") {
            input_list = Some(PathBuf::from(
                args.next().ok_or("input file list requires a value")?,
            ));
        } else if options && arg == "--stdin-file-list" {
            input_list = Some(PathBuf::from("-"));
        } else if options && (arg == "-o" || arg == "--output-prefix") {
            output_prefix = Some(PathBuf::from(
                args.next().ok_or("output prefix requires a value")?,
            ));
        } else if options && arg == "--here-delimiter" {
            let value = args.next().ok_or("here delimiter requires a value")?;
            checks.delimiter = custom_delimiter(&value)?;
            delimiter_value = Some(value.to_string_lossy().into_owned());
        } else if options && arg == "--whole-size-limit" {
            whole_size = Some(parse_size(
                &args.next().ok_or("whole size limit requires a value")?,
            )?);
        } else if options && arg == "--split-size-limit" {
            split_size = Some(parse_size(
                &args.next().ok_or("split size limit requires a value")?,
            )?);
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--input-file-list="))
        {
            input_list = Some(PathBuf::from(value));
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--archive-name="))
        {
            archive_name = Some(header_value(std::ffi::OsStr::new(value))?);
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--submitter="))
        {
            submitter = Some(header_value(std::ffi::OsStr::new(value))?);
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--output-prefix="))
        {
            output_prefix = Some(PathBuf::from(value));
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--whole-size-limit="))
        {
            whole_size = Some(parse_size(std::ffi::OsStr::new(value))?);
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--split-size-limit="))
        {
            split_size = Some(parse_size(std::ffi::OsStr::new(value))?);
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--here-delimiter="))
        {
            checks.delimiter = custom_delimiter(std::ffi::OsStr::new(value))?;
            delimiter_value = Some(value.to_owned());
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--compactor="))
        {
            checks.compression = parse_compactor(std::ffi::OsStr::new(value))?;
        } else if let Some(value) = arg.to_str().filter(|_| options).and_then(|s| {
            s.strip_prefix("--level-of-compression=")
                .or_else(|| s.strip_prefix("--level-for-gzip="))
        }) {
            checks.compression_level = parse_compression_level(std::ffi::OsStr::new(value))?;
        } else if options
            && arg
                .to_str()
                .is_some_and(|s| s.starts_with('-') && !s.starts_with("--"))
        {
            let flags = arg.to_str().ok_or("short options must be valid UTF-8")?;
            let mut chars = flags[1..].chars().peekable();
            while let Some(flag) = chars.next() {
                match flag {
                    'q' => {
                        quiet = true;
                        checks.quiet = true;
                    }
                    'Q' => quiet_unshar = true,
                    'a' => net_headers = true,
                    'X' => {
                        query_user = true;
                        checks.query_user = true;
                    }
                    't' => translate = true,
                    'v' => {
                        let mode = chars
                            .next()
                            .map(|first| first.to_string() + &chars.collect::<String>());
                        print_version(mode.as_deref())?;
                        return Ok(());
                    }
                    'P' => checks.no_piping = true,
                    'F' => checks.force_prefix = true,
                    'D' => checks.digest = false,
                    'm' => checks.timestamp = false,
                    'S' => input_list = Some(PathBuf::from("-")),
                    'z' => {
                        checks.compression =
                            Some(sharutils_core::compression::CompressionFormat::Gzip)
                    }
                    'p' => intermix_type = true,
                    'B' => encoding = Encoding::Binary,
                    'M' => encoding = Encoding::Mixed,
                    'T' => encoding = Encoding::Text,
                    'x' => overwrite = true,
                    'f' => basename = true,
                    'c' => cut_mark = true,
                    'V' => {
                        vanilla = true;
                        encoding = Encoding::Text;
                    }
                    'I' | 'o' | 'l' | 'L' | 'd' | 'C' | 'g' | 'n' | 's' => {
                        let value = if chars.peek().is_some() {
                            std::ffi::OsString::from(chars.collect::<String>())
                        } else {
                            args.next()
                                .ok_or_else(|| format!("-{flag} requires a value"))?
                        };
                        if flag == 'I' {
                            input_list = Some(value.into());
                        } else if flag == 'o' {
                            output_prefix = Some(value.into());
                        } else if flag == 'l' {
                            whole_size = Some(parse_size(&value)?);
                        } else if flag == 'L' {
                            split_size = Some(parse_size(&value)?);
                        } else if flag == 'C' {
                            checks.compression = parse_compactor(&value)?;
                        } else if flag == 'g' {
                            checks.compression_level = parse_compression_level(&value)?;
                        } else if flag == 'n' {
                            archive_name = Some(header_value(&value)?);
                        } else if flag == 's' {
                            submitter = Some(header_value(&value)?);
                        } else {
                            checks.delimiter = custom_delimiter(&value)?;
                            delimiter_value = Some(value.to_string_lossy().into_owned());
                        }
                        break;
                    }
                    _ => return Err(format!("unsupported option: -{flag}").into()),
                }
            }
        } else if options && arg.to_string_lossy().starts_with('-') {
            return Err(format!("unsupported option: {}", arg.to_string_lossy()).into());
        } else {
            paths.push((PathBuf::from(arg), encoding, checks.clone()));
            if !intermix_type {
                options = false;
            }
        }
    }
    if intermix_type && vanilla {
        return Err("intermix-type cannot be combined with vanilla operation".into());
    }
    if vanilla && encoding != Encoding::Text {
        return Err("vanilla operation requires text encoding".into());
    }
    if vanilla && checks.compression.is_some() {
        return Err("compression cannot be combined with vanilla operation".into());
    }
    if net_headers && archive_name.is_none() {
        return Err("--net-headers requires --archive-name".into());
    }
    if query_user && vanilla {
        return Err("--query-user cannot be combined with vanilla operation".into());
    }
    if query_user && overwrite {
        return Err("--query-user cannot be combined with --no-check-existing".into());
    }
    if net_headers && submitter.is_none() {
        let submitter_value = env::var("USER")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| env::var("LOGNAME").ok().filter(|value| !value.is_empty()))
            .unwrap_or_else(|| "unknown".into());
        submitter = Some(header_value(std::ffi::OsStr::new(&submitter_value))?);
    }
    if vanilla {
        checks.digest = false;
        checks.size = false;
        for (_, _, file_checks) in &mut paths {
            file_checks.digest = false;
            file_checks.size = false;
        }
    }
    if input_list.is_some() && !paths.is_empty() {
        return Err("input file list cannot be combined with file arguments".into());
    }
    if whole_size.is_some() && split_size.is_some() {
        return Err("whole and split size limits cannot be combined".into());
    }
    if (whole_size.is_some() || split_size.is_some()) && output_prefix.is_none() {
        return Err("size limit requires an output prefix".into());
    }
    if vanilla && split_size.is_some() {
        return Err("split size limit is not supported with vanilla operation".into());
    }
    if let Some(path) = save_path.as_deref() {
        let mut saved = Vec::new();
        if basename {
            add_saved_option(&mut saved, "basename", None);
        }
        if cut_mark {
            add_saved_option(&mut saved, "cut-mark", None);
        }
        if let Some(name) = archive_name {
            add_saved_option(&mut saved, "archive-name", Some(name));
        }
        if let Some(name) = submitter {
            add_saved_option(&mut saved, "submitter", Some(name));
        }
        if net_headers {
            add_saved_option(&mut saved, "net-headers", None);
        }
        if query_user {
            add_saved_option(&mut saved, "query-user", None);
        }
        if quiet {
            add_saved_option(&mut saved, "quiet", None);
        }
        if quiet_unshar {
            add_saved_option(&mut saved, "quiet-unshar", None);
        }
        if translate {
            add_saved_option(&mut saved, "translate", None);
        }
        if no_i18n {
            add_saved_option(&mut saved, "no-i18n", None);
        }
        if vanilla {
            add_saved_option(&mut saved, "vanilla-operation", None);
        }
        if encoding != Encoding::Mixed {
            let name = match encoding {
                Encoding::Binary => "uuencode",
                Encoding::Mixed => unreachable!(),
                Encoding::Text => "text-files",
            };
            add_saved_option(&mut saved, name, None);
        }
        if checks.force_prefix {
            add_saved_option(&mut saved, "force-prefix", None);
        }
        if checks.no_piping {
            add_saved_option(&mut saved, "no-piping", None);
        }
        if let Some(format) = checks.compression {
            let name = match format {
                sharutils_core::compression::CompressionFormat::Gzip => "gzip",
                sharutils_core::compression::CompressionFormat::Bzip2 => "compactor",
                sharutils_core::compression::CompressionFormat::Xz => "compactor",
            };
            let value = match format {
                sharutils_core::compression::CompressionFormat::Gzip => None,
                sharutils_core::compression::CompressionFormat::Bzip2 => Some("bzip2".into()),
                sharutils_core::compression::CompressionFormat::Xz => Some("xz".into()),
            };
            add_saved_option(&mut saved, name, value);
        }
        if checks.compression_level != 9 {
            add_saved_option(
                &mut saved,
                "level-of-compression",
                Some(checks.compression_level.to_string()),
            );
        }
        if !checks.digest {
            add_saved_option(&mut saved, "no-md5-digest", None);
        }
        if !checks.size {
            add_saved_option(&mut saved, "no-character-count", None);
        }
        if !checks.timestamp {
            add_saved_option(&mut saved, "no-timestamp", None);
        }
        if overwrite {
            add_saved_option(&mut saved, "no-check-existing", None);
        }
        if let Some(path) = input_list.as_deref() {
            if path == Path::new("-") {
                add_saved_option(&mut saved, "stdin-file-list", None);
            } else {
                add_saved_option(&mut saved, "input-file-list", Some(path_value(path)?));
            }
        }
        if let Some(prefix) = output_prefix.as_deref() {
            add_saved_option(&mut saved, "output-prefix", Some(path_value(prefix)?));
        }
        if let Some(size) = whole_size {
            add_saved_option(&mut saved, "whole-size-limit", Some(size.to_string()));
        }
        if let Some(size) = split_size {
            add_saved_option(&mut saved, "split-size-limit", Some(size.to_string()));
        }
        if intermix_type {
            add_saved_option(&mut saved, "intermix-type", None);
        }
        if let Some(delimiter) = delimiter_value {
            add_saved_option(&mut saved, "here-delimiter", Some(delimiter));
        }
        sharutils_core::presets::save(path, "shar", &saved)?;
        return Ok(());
    }
    if paths.is_empty() {
        let reader: Box<dyn BufRead> = match input_list {
            Some(path) if path != Path::new("-") => Box::new(BufReader::new(File::open(path)?)),
            _ => {
                let stdin = io::stdin();
                if stdin.is_terminal() {
                    return Err("file list must not be a terminal".into());
                }
                Box::new(BufReader::new(stdin))
            }
        };
        for line in reader.lines() {
            let line = line?;
            if !line.is_empty() {
                paths.push((PathBuf::from(line), encoding, checks.clone()));
            }
        }
    }
    if paths.is_empty() {
        return Err("no input files".into());
    }
    let output: Box<dyn Write> = if let Some(prefix) = output_prefix.as_ref() {
        let output = part_path(prefix, 1)?;
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let resolved =
            fs::canonicalize(parent)?.join(output.file_name().ok_or("invalid output prefix")?);
        for (path, _, _) in &paths {
            let input = fs::canonicalize(path)?;
            if resolved == input || (input.is_dir() && resolved.starts_with(&input)) {
                return Err("output archive must not be inside an input directory or overwrite an input file".into());
            }
        }
        Box::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?,
        )
    } else {
        Box::new(io::stdout())
    };
    let mut out = BufWriter::new(output);
    let archive_header = ArchiveHeader {
        cut_mark,
        archive_name,
        submitter,
        net_headers,
        overwrite,
        quiet_unshar,
    };
    let header = archive_header.render(1, split_size.is_none());
    let header_size = header.len() as u64;
    let mut out = if let Some(limit) = split_size {
        let mut archive = TemporaryFile::new()?;
        archive
            .file
            .write_all(archive_header.script_header(false).as_bytes())?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let id = format!("{:032x}", now.as_nanos() ^ u128::from(std::process::id()));
        ArchiveOutput::Chunked(ChunkedOutput {
            writer: out,
            archive,
            header: archive_header.clone(),
            prefix: output_prefix.ok_or("size limit requires an output prefix")?,
            limit,
            cut_mark,
            id,
        })
    } else if let Some(limit) = whole_size {
        out.write_all(header.as_bytes())?;
        ArchiveOutput::Split(SplitOutput {
            writer: out,
            prefix: output_prefix.ok_or("whole size limit requires an output prefix")?,
            limit,
            header: archive_header,
            current_size: header_size,
            members: 0,
            part: 1,
        })
    } else {
        out.write_all(header.as_bytes())?;
        ArchiveOutput::Single(out)
    };
    for (path, file_encoding, file_checks) in paths {
        let name = if basename {
            match path.file_name() {
                Some(name) => PathBuf::from(name),
                None if path == Path::new(".") => PathBuf::new(),
                None => return Err("cannot determine input basename".into()),
            }
        } else {
            path.clone()
        };
        archive_path(&path, &name, &mut out, file_encoding, &file_checks)?;
    }
    out.finish()?;
    Ok(())
}

fn header_value(value: &std::ffi::OsStr) -> Result<String, String> {
    let value = value.to_str().ok_or("header value must be UTF-8")?;
    if value.is_empty() || value.len() > 60_000 || value.chars().any(char::is_control) {
        return Err("invalid header value".into());
    }
    Ok(value.to_owned())
}

fn custom_delimiter(value: &std::ffi::OsStr) -> Result<String, String> {
    let value = value.to_str().ok_or("here delimiter must be UTF-8")?;
    if value.is_empty() || value.len() > 60_000 || value.chars().any(char::is_control) {
        return Err("invalid here delimiter".into());
    }
    Ok(format!("_{value}_"))
}

fn parse_compactor(
    value: &std::ffi::OsStr,
) -> Result<Option<sharutils_core::compression::CompressionFormat>, String> {
    match value.to_str() {
        Some("gzip") => Ok(Some(sharutils_core::compression::CompressionFormat::Gzip)),
        Some("bzip2") => Ok(Some(sharutils_core::compression::CompressionFormat::Bzip2)),
        Some("xz") => Ok(Some(sharutils_core::compression::CompressionFormat::Xz)),
        Some("none") => Ok(None),
        _ => Err("unsupported compactor (supported: gzip, bzip2, xz, none)".into()),
    }
}

fn parse_compression_level(value: &std::ffi::OsStr) -> Result<u8, String> {
    let level: u8 = value
        .to_str()
        .ok_or("compression level must be UTF-8")?
        .parse()
        .map_err(|_| "invalid compression level")?;
    if !(1..=9).contains(&level) {
        return Err("compression level must be 1 through 9".into());
    }
    Ok(level)
}

fn parse_size(value: &std::ffi::OsStr) -> Result<u64, String> {
    let value = value.to_str().ok_or("size limit must be UTF-8")?;
    let (number, scale) = match value.as_bytes().last() {
        Some(b'k') => (&value[..value.len() - 1], 1000),
        Some(b'K') => (&value[..value.len() - 1], 1024),
        Some(b'm') => (&value[..value.len() - 1], 1_000_000),
        Some(b'M') => (&value[..value.len() - 1], 1_048_576),
        Some(b'g') => (&value[..value.len() - 1], 1_000_000_000),
        Some(b'G') => (&value[..value.len() - 1], 1_073_741_824),
        Some(b't') => (&value[..value.len() - 1], 1_000_000_000_000),
        Some(b'T') => (&value[..value.len() - 1], 1_099_511_627_776),
        _ => (value, 1),
    };
    let number: u64 = number.parse().map_err(|_| "invalid size limit")?;
    let size = number.checked_mul(scale).ok_or("size limit is too large")?;
    let size = if scale == 1 && size < 1024 {
        size.checked_mul(1024).ok_or("size limit is too large")?
    } else {
        size
    };
    if !(8192..=4_194_304).contains(&size) {
        return Err("size limit must be between 8 KiB and 4 MiB".into());
    }
    Ok(size)
}

fn part_path(prefix: &Path, part: u64) -> io::Result<PathBuf> {
    if let Some(value) = prefix.to_str() {
        if value.contains('%') {
            return format_part_path(value, part).map(PathBuf::from);
        }
    } else if prefix.as_os_str().to_string_lossy().contains('%') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "formatted output prefix must be UTF-8",
        ));
    }
    let mut name = prefix.as_os_str().to_os_string();
    name.push(format!(".{part:02}"));
    Ok(PathBuf::from(name))
}

fn format_part_path(format: &str, part: u64) -> io::Result<String> {
    let mut output = String::new();
    let mut chars = format.chars().peekable();
    let mut conversions = 0;
    while let Some(character) = chars.next() {
        if character != '%' {
            output.push(character);
            continue;
        }
        let zero_pad = chars.peek() == Some(&'0');
        if zero_pad {
            chars.next();
        }
        let mut width = 0usize;
        while let Some(digit) = chars.peek().and_then(|value| value.to_digit(10)) {
            chars.next();
            width = width
                .checked_mul(10)
                .and_then(|value| value.checked_add(digit as usize))
                .filter(|value| *value <= 32)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "output prefix width is too large",
                    )
                })?;
        }
        if chars.next() != Some('d') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "output prefix must contain one decimal conversion",
            ));
        }
        conversions += 1;
        if conversions > 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "output prefix may contain only one decimal conversion",
            ));
        }
        if zero_pad {
            output.push_str(&format!("{part:0width$}"));
        } else if width == 0 {
            output.push_str(&part.to_string());
        } else {
            output.push_str(&format!("{part:width$}"));
        }
    }
    if conversions == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output prefix must contain one decimal conversion",
        ));
    }
    Ok(output)
}

#[derive(Clone)]
struct ArchiveHeader {
    cut_mark: bool,
    archive_name: Option<String>,
    submitter: Option<String>,
    net_headers: bool,
    overwrite: bool,
    quiet_unshar: bool,
}

impl ArchiveHeader {
    fn network_headers(&self, part: u64) -> String {
        if !self.net_headers {
            return String::new();
        }
        let archive_name = self.archive_name.as_deref().unwrap_or_default();
        let suffix = if archive_name.contains('/') {
            String::new()
        } else {
            format!("/part{part:02}")
        };
        format!(
            "Submitted-by: {}\nArchive-name: {archive_name}{suffix}\n\n",
            self.submitter.as_deref().unwrap_or("unknown")
        )
    }

    fn script_header(&self, include_cut_mark: bool) -> String {
        let mut header = String::new();
        if include_cut_mark && self.cut_mark {
            header.push_str("---- Cut Here and feed the following to sh ----\n\n");
        }
        header.push_str("#!/bin/sh\n");
        if !self.quiet_unshar {
            header.push_str("# Shell archive created by rusty-sharutils\n");
        }
        header.push_str("set -e\n");
        if !self.net_headers {
            if let Some(name) = &self.archive_name {
                header.push_str(&format!("# Archive-name: {name}\n"));
            }
            if let Some(name) = &self.submitter {
                header.push_str(&format!("# Submitted-by: {name}\n"));
            }
        }
        if self.overwrite {
            header.push_str("set -- -c\n");
        }
        header
    }

    fn render(&self, part: u64, include_cut_mark: bool) -> String {
        let mut header = self.network_headers(part);
        header.push_str(&self.script_header(include_cut_mark));
        header
    }
}

enum ArchiveOutput {
    Single(BufWriter<Box<dyn Write>>),
    Split(SplitOutput),
    Chunked(ChunkedOutput),
}

struct ChunkedOutput {
    writer: BufWriter<Box<dyn Write>>,
    archive: TemporaryFile,
    header: ArchiveHeader,
    prefix: PathBuf,
    limit: u64,
    cut_mark: bool,
    id: String,
}

struct SplitOutput {
    writer: BufWriter<Box<dyn Write>>,
    prefix: PathBuf,
    limit: u64,
    header: ArchiveHeader,
    current_size: u64,
    members: usize,
    part: u64,
}

impl ArchiveOutput {
    fn write_entry(
        &mut self,
        path: &Path,
        member: &Path,
        metadata: &fs::Metadata,
        encoding: Encoding,
        checks: &ArchiveSettings,
    ) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            Self::Single(writer) => archive_entry(path, member, metadata, writer, encoding, checks),
            Self::Chunked(chunked) => {
                let mut writer = BufWriter::new(&mut chunked.archive.file);
                archive_entry(path, member, metadata, &mut writer, encoding, checks)?;
                writer.flush()?;
                Ok(())
            }
            Self::Split(split) => {
                let mut temp = TemporaryFile::new()?;
                {
                    let mut writer = BufWriter::new(&mut temp.file);
                    archive_entry(path, member, metadata, &mut writer, encoding, checks)?;
                    writer.flush()?;
                }
                let size = temp.file.metadata()?.len();
                if size == 0 {
                    return Ok(());
                }
                let required = split
                    .current_size
                    .checked_add(size)
                    .and_then(|n| n.checked_add(7))
                    .ok_or("archive size is too large")?;
                if required > split.limit && split.members != 0 {
                    writeln!(split.writer, "exit 0")?;
                    split.writer.flush()?;
                    split.part = split.part.checked_add(1).ok_or("too many archive parts")?;
                    let output = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(part_path(&split.prefix, split.part)?)?;
                    split.writer = BufWriter::new(Box::new(output));
                    let header = split.header.render(split.part, true);
                    split.writer.write_all(header.as_bytes())?;
                    split.current_size = header.len() as u64;
                    split.members = 0;
                }
                if split.current_size + size + 7 > split.limit && !checks.quiet {
                    eprintln!(
                        "shar: warning: {} does not fit within the whole-file size limit",
                        path.display()
                    );
                }
                temp.file.rewind()?;
                io::copy(&mut temp.file, &mut split.writer)?;
                split.current_size += size;
                split.members += 1;
                Ok(())
            }
        }
    }

    fn finish(self) -> io::Result<()> {
        match self {
            Self::Single(mut writer) => {
                writeln!(writer, "exit 0")?;
                writer.flush()
            }
            Self::Split(mut split) => {
                writeln!(split.writer, "exit 0")?;
                split.writer.flush()
            }
            Self::Chunked(mut chunked) => {
                writeln!(chunked.archive.file, "exit 0")?;
                let length = chunked.archive.file.metadata()?.len();
                chunked.archive.file.rewind()?;
                let chunk_size = ((chunked.limit - 2048) / 62) * 45;
                let count = length.div_ceil(chunk_size);
                for number in 1..=count {
                    let part = sharutils_core::split_archive::Part::new(
                        &chunked.id,
                        number,
                        count,
                        chunked.cut_mark,
                    )?;
                    let header = part.header();
                    let footer = part.footer();
                    let size = (length - (number - 1) * chunk_size).min(chunk_size);
                    let bound =
                        header.len() as u64 + size.div_ceil(45) * 62 + 6 + footer.len() as u64;
                    if bound > chunked.limit {
                        return Err(io::Error::other("split archive framing exceeds size limit"));
                    }
                    if number != 1 {
                        chunked.writer = BufWriter::new(Box::new(
                            OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(part_path(&chunked.prefix, number)?)?,
                        ));
                    }
                    chunked
                        .writer
                        .write_all(chunked.header.network_headers(number).as_bytes())?;
                    chunked.writer.write_all(header.as_bytes())?;
                    let mut input = Read::by_ref(&mut chunked.archive.file).take(size);
                    sharutils_core::encode(&mut input, &mut chunked.writer, false)?;
                    sharutils_core::write_uuencode_trailer(&mut chunked.writer, false)?;
                    chunked.writer.write_all(footer.as_bytes())?;
                    chunked.writer.flush()?;
                }
                Ok(())
            }
        }
    }
}

struct TemporaryFile {
    file: File,
    path: PathBuf,
}

impl TemporaryFile {
    fn new() -> io::Result<Self> {
        for _ in 0..128 {
            let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path =
                env::temp_dir().join(format!("rusty-shar-{}-{sequence}", std::process::id()));
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => return Ok(Self { file, path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("could not create temporary archive file"))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.path) {
            eprintln!(
                "shar: could not remove temporary file {}: {error}",
                self.path.display()
            );
        }
    }
}

fn archive_path(
    path: &Path,
    member: &Path,
    out: &mut ArchiveOutput,
    encoding: Encoding,
    checks: &ArchiveSettings,
) -> Result<(), Box<dyn std::error::Error>> {
    let metadata = fs::symlink_metadata(path)?;
    out.write_entry(path, member, &metadata, encoding, checks)?;
    if metadata.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            archive_path(
                &entry.path(),
                &member.join(entry.file_name()),
                out,
                encoding,
                checks,
            )?;
        }
    }
    Ok(())
}

fn archive_entry(
    path: &Path,
    member: &Path,
    metadata: &fs::Metadata,
    out: &mut impl Write,
    encoding: Encoding,
    checks: &ArchiveSettings,
) -> Result<(), Box<dyn std::error::Error>> {
    let name = safe_name(member)?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(path)?;
        sharutils_core::archive_path::validate_link_target(member, &target)?;
        if let Some(parent) = member.parent() {
            write_directories(parent, out)?;
        }
        let quoted = shell_quote(&format!("./{name}"));
        let target = shell_quote(target.to_str().ok_or("link target is not valid UTF-8")?);
        writeln!(
            out,
            "if [ -L {quoted} ]; then echo 'refusing symbolic link' >&2; exit 1; fi"
        )?;
        write_overwrite_guard(out, &quoted, checks.query_user)?;
        writeln!(out, "rm -f {quoted}")?;
        writeln!(out, "ln -s -- {target} {quoted}")?;
        writeln!(out, "fi")?;
        return Ok(());
    }
    if metadata.is_dir() {
        write_directories(member, out)?;
    } else if metadata.is_file() {
        if let Some(parent) = member.parent() {
            write_directories(parent, out)?;
        }
        let quoted = shell_quote(&format!("./{name}"));
        writeln!(
            out,
            "if [ -L {quoted} ]; then echo 'refusing symbolic link' >&2; exit 1; fi"
        )?;
        write_overwrite_guard(out, &quoted, checks.query_user)?;
        let mut file = File::open(path)?;
        let use_text = if checks.compression.is_some() {
            false
        } else {
            match encoding {
                Encoding::Binary => false,
                Encoding::Mixed => is_text(&mut file)?,
                Encoding::Text => {
                    if metadata.len() > 0 {
                        file.seek(SeekFrom::End(-1))?;
                        let mut last = [0];
                        file.read_exact(&mut last)?;
                        if last[0] != b'\n' {
                            return Err(format!("text input lacks a final newline: {name}").into());
                        }
                    }
                    true
                }
            }
        };
        file.rewind()?;
        let mut reader = CheckedReader {
            input: file,
            digest: checks.digest.then(sharutils_core::md5::Md5::new),
            size: 0,
        };
        let delimiter = shell_quote(&checks.delimiter);
        if delimiter
            .len()
            .saturating_add(quoted.len())
            .saturating_add(64)
            > 65_536
        {
            return Err("archive data command is too long".into());
        }
        if use_text {
            writeln!(out, "sed 's/^X//' > {quoted} <<{delimiter}")?;
            write_text(&mut reader, out)?;
            writeln!(out, "{}", checks.delimiter)?;
        } else {
            let mut compressed = if let Some(format) = checks.compression {
                let mut temp = TemporaryFile::new()?;
                sharutils_core::compression::compress(
                    format,
                    &mut reader,
                    &mut temp.file,
                    checks.compression_level,
                )?;
                temp.file.rewind()?;
                Some(temp)
            } else {
                None
            };
            let input: &mut dyn Read = match compressed.as_mut() {
                Some(temp) => &mut temp.file,
                None => &mut reader,
            };
            if checks.no_piping {
                if checks.force_prefix {
                    let encoded_temp = script_temp_path("encoded");
                    write_temp_guard(out, &encoded_temp)?;
                    writeln!(out, "sed 's/^X//' <<{delimiter} > {encoded_temp}")?;
                    write_uuencoded(input, out, true)?;
                    writeln!(out, "{}", checks.delimiter)?;
                    if let Some(format) = checks.compression {
                        let compressed_temp = script_temp_path("compressed");
                        write_temp_guard(out, &compressed_temp)?;
                        writeln!(out, "uudecode -o {compressed_temp} < {encoded_temp}")?;
                        writeln!(
                            out,
                            "{} -dc {compressed_temp} > {quoted}",
                            compression_program(format)
                        )?;
                        writeln!(out, "rm -f {encoded_temp} {compressed_temp}")?;
                    } else {
                        writeln!(out, "uudecode -o {quoted} < {encoded_temp}")?;
                        writeln!(out, "rm -f {encoded_temp}")?;
                    }
                } else if let Some(format) = checks.compression {
                    let compressed_temp = script_temp_path("compressed");
                    write_temp_guard(out, &compressed_temp)?;
                    writeln!(out, "uudecode -o {compressed_temp} <<{delimiter}")?;
                    write_uuencoded(input, out, false)?;
                    writeln!(out, "{}", checks.delimiter)?;
                    writeln!(
                        out,
                        "{} -dc {compressed_temp} > {quoted}",
                        compression_program(format)
                    )?;
                    writeln!(out, "rm -f {compressed_temp}")?;
                } else {
                    writeln!(out, "uudecode -o {quoted} <<{delimiter}")?;
                    write_uuencoded(input, out, false)?;
                    writeln!(out, "{}", checks.delimiter)?;
                }
            } else if checks.force_prefix {
                if let Some(format) = checks.compression {
                    writeln!(
                        out,
                        "sed 's/^X//' <<{delimiter} | uudecode -o - | {} -dc > {quoted}",
                        compression_program(format)
                    )?;
                } else {
                    writeln!(out, "sed 's/^X//' <<{delimiter} | uudecode -o {quoted}")?;
                }
            } else {
                if let Some(format) = checks.compression {
                    writeln!(
                        out,
                        "uudecode -o - <<{delimiter} | {} -dc > {quoted}",
                        compression_program(format)
                    )?;
                } else {
                    writeln!(out, "uudecode -o {quoted} <<{delimiter}")?;
                }
            }
            if !checks.no_piping {
                write_uuencoded(input, out, checks.force_prefix)?;
                writeln!(out, "{}", checks.delimiter)?;
            }
        }
        if checks.size {
            writeln!(out, "# sharutils-size {}", reader.size)?;
            writeln!(
                out,
                "test \"$(wc -c < {quoted})\" -eq {} || {{ echo 'size verification failed' >&2; exit 1; }}",
                reader.size
            )?;
        }
        if let Some(digest) = reader.digest {
            let digest: String = digest
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            writeln!(out, "# sharutils-md5 {digest}")?;
            writeln!(
                out,
                "if command -v md5sum >/dev/null 2>&1; then shar_md5=$(md5sum < {quoted}) || exit 1; test \"${{shar_md5%% *}}\" = {digest} || {{ echo 'digest verification failed' >&2; exit 1; }}; fi"
            )?;
        }
        if checks.timestamp {
            let modified = metadata.modified()?;
            let seconds = match modified.duration_since(std::time::UNIX_EPOCH) {
                Ok(duration) => i64::try_from(duration.as_secs())?,
                Err(error) => {
                    let duration = error.duration();
                    let whole = i64::try_from(duration.as_secs())?;
                    whole
                        .checked_neg()
                        .and_then(|value| {
                            value.checked_sub(i64::from(duration.subsec_nanos() != 0))
                        })
                        .ok_or("timestamp is outside supported range")?
                }
            };
            let timestamp = sharutils_core::timestamp::format_touch_utc(seconds)
                .ok_or("timestamp is outside supported range")?;
            writeln!(out, "# sharutils-mtime {seconds}")?;
            writeln!(out, "TZ=UTC0 touch -t {timestamp} {quoted}")?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            writeln!(
                out,
                "chmod {:o} {quoted}",
                metadata.permissions().mode() & 0o777
            )?;
        }
        writeln!(out, "fi")?;
    } else {
        return Err(format!("unsupported file type: {name}").into());
    }
    Ok(())
}

fn write_overwrite_guard(
    out: &mut impl Write,
    quoted_path: &str,
    query_user: bool,
) -> io::Result<()> {
    if !query_user {
        return writeln!(
            out,
            "if [ ! -e {quoted_path} ] || [ \"${{1-}}\" = -c ]; then"
        );
    }

    writeln!(out, "shar_extract=yes")?;
    writeln!(
        out,
        "if [ -e {quoted_path} ] && [ \"${{1-}}\" != -c ]; then"
    )?;
    writeln!(
        out,
        "if [ ! -r /dev/tty ]; then echo 'cannot query for overwrite: /dev/tty is unavailable' >&2; exit 1; fi"
    )?;
    writeln!(
        out,
        "printf 'Overwrite %s? [y/N] ' {quoted_path} >/dev/tty || exit 1"
    )?;
    writeln!(
        out,
        "if IFS= read -r shar_answer </dev/tty; then :; else shar_answer=; fi"
    )?;
    writeln!(
        out,
        "case \"$shar_answer\" in [yY]|[yY][eE][sS]) ;; *) shar_extract=no ;; esac"
    )?;
    writeln!(out, "fi")?;
    writeln!(out, "if [ \"$shar_extract\" = yes ]; then")
}

fn compression_program(format: sharutils_core::compression::CompressionFormat) -> &'static str {
    match format {
        sharutils_core::compression::CompressionFormat::Gzip => "gzip",
        sharutils_core::compression::CompressionFormat::Bzip2 => "bzip2",
        sharutils_core::compression::CompressionFormat::Xz => "xz",
    }
}

fn script_temp_path(suffix: &str) -> String {
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    shell_quote(&format!(
        "./_shar_{}_{}_{suffix}",
        std::process::id(),
        sequence
    ))
}

fn write_temp_guard(output: &mut impl Write, path: &str) -> io::Result<()> {
    writeln!(
        output,
        "if [ -e {path} ] || [ -L {path} ]; then echo 'refusing existing temporary file' >&2; exit 1; fi"
    )
}

fn write_uuencoded(
    mut input: &mut dyn Read,
    output: &mut impl Write,
    force_prefix: bool,
) -> io::Result<()> {
    if force_prefix {
        let mut prefixed = PrefixWriter {
            output,
            beginning: true,
        };
        sharutils_core::write_uuencode_header(&mut prefixed, 0o600, "data", false, false)?;
        sharutils_core::encode(&mut input, &mut prefixed, false)?;
        sharutils_core::write_uuencode_trailer(&mut prefixed, false)
    } else {
        sharutils_core::write_uuencode_header(output, 0o600, "data", false, false)?;
        sharutils_core::encode(&mut input, output, false)?;
        sharutils_core::write_uuencode_trailer(output, false)
    }
}

struct PrefixWriter<W> {
    output: W,
    beginning: bool,
}

impl<W: Write> Write for PrefixWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut start = 0;
        while start < data.len() {
            if self.beginning {
                self.output.write_all(b"X")?;
            }
            let length = data[start..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(data.len() - start, |position| position + 1);
            self.output.write_all(&data[start..start + length])?;
            self.beginning = data[start + length - 1] == b'\n';
            start += length;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

struct CheckedReader<R> {
    input: R,
    digest: Option<sharutils_core::md5::Md5>,
    size: u64,
}

impl<R: Read> Read for CheckedReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.input.read(buffer)?;
        self.size = self
            .size
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("input size exceeds u64"))?;
        if let Some(digest) = &mut self.digest {
            digest.update(&buffer[..count]);
        }
        Ok(count)
    }
}

fn write_text(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut buffer = [0u8; 8192];
    let mut beginning = true;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        let mut start = 0;
        while start < count {
            if beginning {
                output.write_all(b"X")?;
            }
            let length = buffer[start..count]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(count - start, |position| position + 1);
            output.write_all(&buffer[start..start + length])?;
            beginning = buffer[start + length - 1] == b'\n';
            start += length;
        }
    }
}

fn safe_name(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err(format!("unsafe input path: {}", path.display()).into()),
        }
    }
    let name = clean.to_str().ok_or("input path is not valid UTF-8")?;
    if name.chars().any(char::is_control) {
        return Err("input path contains control characters".into());
    }
    Ok(name.to_string())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_directories(path: &Path, out: &mut impl Write) -> Result<(), Box<dyn std::error::Error>> {
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => current.push(part),
            _ => return Err(format!("unsafe input path: {}", path.display()).into()),
        }
        let name = shell_quote(&format!("./{}", safe_name(&current)?));
        writeln!(
            out,
            "if [ -L {name} ]; then echo 'refusing symbolic link' >&2; exit 1; fi"
        )?;
        writeln!(out, "mkdir -p {name}")?;
    }
    Ok(())
}

fn is_text(file: &mut File) -> io::Result<bool> {
    let mut buffer = [0; 8192];
    let mut line_len = 0;
    let mut from_prefix = true;
    let mut last = b'\n';
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(last == b'\n');
        }

        for &byte in &buffer[..count] {
            last = byte;
            if byte == b'\n' {
                line_len = 0;
                from_prefix = true;
            } else {
                if line_len < 5 {
                    from_prefix &= byte.eq_ignore_ascii_case(&b"from "[line_len]);
                    if line_len == 4 && from_prefix {
                        return Ok(false);
                    }
                }

                line_len += 1;
                if line_len > 200 || !matches!(byte, 8 | 9 | 12 | 32..=126) {
                    return Ok(false);
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn temporary_archive_file_is_private() {
        let temp = TemporaryFile::new().unwrap();
        assert_eq!(
            temp.file.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
    }
}
