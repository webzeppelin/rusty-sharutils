use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

const HEADER: &str = "# Shell archive created by rusty-sharutils\n";
const GNU_HEADER: &str = "# This is a shell archive (produced by GNU sharutils 4.15.2).\n";
const MAX_LINE: u64 = 65536;
const MAX_MEMBERS: usize = 100_000;
const MAX_PATH_COMPONENTS: usize = 64;
const MAX_MEMBER_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct ResolvedPresetArgs {
    preset_args: Vec<OsString>,
    cli_args: Vec<OsString>,
    save_path: Option<PathBuf>,
}

#[derive(Clone, Copy)]
struct InputOptions<'a> {
    overwrite: bool,
    execute: bool,
    split: Option<&'a [u8]>,
    debug: bool,
}

struct ExtractionLimits {
    max_members: usize,
    max_member_bytes: u64,
    max_total_bytes: u64,
    members: usize,
    expanded_bytes: u64,
}

impl Default for ExtractionLimits {
    fn default() -> Self {
        Self {
            max_members: MAX_MEMBERS,
            max_member_bytes: MAX_MEMBER_BYTES,
            max_total_bytes: MAX_TOTAL_BYTES,
            members: 0,
            expanded_bytes: 0,
        }
    }
}

impl ExtractionLimits {
    #[cfg(test)]
    fn with_limits(max_members: usize, max_member_bytes: u64, max_total_bytes: u64) -> Self {
        Self {
            max_members,
            max_member_bytes,
            max_total_bytes,
            members: 0,
            expanded_bytes: 0,
        }
    }

    fn add_member(&mut self) -> io::Result<()> {
        self.members = self
            .members
            .checked_add(1)
            .ok_or_else(|| invalid("archive member count overflow"))?;
        if self.members > self.max_members {
            return Err(invalid("archive exceeds the member limit"));
        }
        Ok(())
    }
}

struct LimitedWriter<'a, W> {
    output: W,
    limits: &'a mut ExtractionLimits,
    member_bytes: u64,
}

impl<'a, W> LimitedWriter<'a, W> {
    fn new(output: W, limits: &'a mut ExtractionLimits) -> Self {
        Self {
            output,
            limits,
            member_bytes: 0,
        }
    }
}

impl<W: Write> Write for LimitedWriter<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let requested = data.len() as u64;
        if self.member_bytes.saturating_add(requested) > self.limits.max_member_bytes {
            return Err(invalid("archive member exceeds the expanded size limit"));
        }
        if self.limits.expanded_bytes.saturating_add(requested) > self.limits.max_total_bytes {
            return Err(invalid("archive exceeds the total expanded size limit"));
        }
        let written = self.output.write(data)?;
        self.member_bytes += written as u64;
        self.limits.expanded_bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("unshar: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let raw_args = env::args_os().skip(1).collect::<Vec<_>>();
    let resolved = resolve_preset_args(&raw_args)?;
    let mut args = resolved.preset_args.into_iter().chain(resolved.cli_args);
    let mut directory = PathBuf::from(".");
    let mut overwrite = false;
    let mut files = Vec::new();
    let mut options = true;
    let mut execute = false;
    let mut split = None;
    let mut debug = false;
    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "-h" || arg == "--help") {
            println!(
                "Usage: unshar [-c] [-d DIRECTORY] [--unsafe-execute [-e|-E PATTERN] [-D]] [FILE...]\nBy default, extract supported Rust archives without executing shell code.\n--unsafe-execute runs arbitrary archive commands with your permissions."
            );
            return Ok(());
        } else if options && (arg == "-v" || arg == "--version") {
            println!("unshar (rusty-sharutils) {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else if options && (arg == "--overwrite" || arg == "--force") {
            overwrite = true;
        } else if options && arg == "--no-overwrite" {
            overwrite = false;
        } else if options && arg == "--unsafe-execute" {
            execute = true;
        } else if options && arg == "--debug" {
            debug = true;
        } else if options && arg == "--exit-0" {
            if split.replace(b"exit 0".to_vec()).is_some() {
                return Err("only one split option may be used".into());
            }
        } else if options && arg == "--split-at" {
            let value = args.next().ok_or("split option requires a value")?;
            let value = value.to_str().ok_or("split pattern must be UTF-8")?;
            if value.is_empty() || split.replace(value.as_bytes().to_vec()).is_some() {
                return Err("split pattern must be nonempty and specified only once".into());
            }
        } else if options && arg == "--directory" {
            directory = args
                .next()
                .ok_or("directory option requires a value")?
                .into();
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--directory="))
        {
            directory = value.into();
        } else if let Some(value) = arg
            .to_str()
            .filter(|_| options)
            .and_then(|s| s.strip_prefix("--split-at="))
        {
            let value = value.as_bytes().to_vec();
            if value.is_empty() || split.replace(value).is_some() {
                return Err("split pattern must be nonempty and specified only once".into());
            }
        } else if options
            && arg
                .to_str()
                .is_some_and(|s| s.starts_with('-') && !s.starts_with("--") && s != "-")
        {
            let flags = arg.to_str().ok_or("short options must be valid UTF-8")?;
            let mut chars = flags[1..].chars().peekable();
            while let Some(flag) = chars.next() {
                match flag {
                    'c' | 'f' => overwrite = true,
                    'D' => debug = true,
                    'e' => {
                        if split.replace(b"exit 0".to_vec()).is_some() {
                            return Err("only one split option may be used".into());
                        }
                    }
                    'd' | 'E' => {
                        let value = if chars.peek().is_some() {
                            std::ffi::OsString::from(chars.collect::<String>())
                        } else {
                            args.next()
                                .ok_or_else(|| format!("-{flag} requires a value"))?
                        };
                        if flag == 'd' {
                            directory = value.into();
                        } else {
                            let value = value.to_str().ok_or("split pattern must be UTF-8")?;
                            if value.is_empty()
                                || split.replace(value.as_bytes().to_vec()).is_some()
                            {
                                return Err(
                                    "split pattern must be nonempty and specified only once".into(),
                                );
                            }
                        }
                        break;
                    }
                    _ => return Err(format!("unsupported option: -{flag}").into()),
                }
            }
        } else if options && arg.to_string_lossy().starts_with('-') && arg != "-" {
            return Err(format!("unsupported option: {}", arg.to_string_lossy()).into());
        } else {
            files.push(PathBuf::from(arg));
        }
    }
    let root_path = fs::canonicalize(&directory)?;
    if !root_path.is_dir() {
        return Err("extraction directory is not a directory".into());
    }
    if !execute && debug {
        return Err("debug requires --unsafe-execute".into());
    }
    if let Some(path) = resolved.save_path {
        sharutils_core::presets::save(
            &path,
            "unshar",
            &saved_options(&directory, overwrite, split.as_deref()),
        )?;
    }
    let root = Dir::open_ambient_dir(&root_path, ambient_authority())?;
    if execute {
        eprintln!("unshar: warning: executing archive commands without a sandbox");
    }
    let input_options = InputOptions {
        overwrite,
        execute,
        split: split.as_deref(),
        debug,
    };
    let mut limits = ExtractionLimits::default();
    if files.is_empty() {
        extract_input(
            &mut io::stdin().lock(),
            &root,
            &root_path,
            input_options,
            &mut limits,
        )?;
    } else {
        for path in files {
            if path == Path::new("-") {
                extract_input(
                    &mut io::stdin().lock(),
                    &root,
                    &root_path,
                    input_options,
                    &mut limits,
                )?;
            } else {
                extract_input(
                    &mut BufReader::new(File::open(path)?),
                    &root,
                    &root_path,
                    input_options,
                    &mut limits,
                )?;
            }
        }
    }
    Ok(())
}

fn resolve_preset_args(
    args: &[OsString],
) -> Result<ResolvedPresetArgs, Box<dyn std::error::Error>> {
    let mut no_load = false;
    let mut load_paths = Vec::new();
    let mut save_request = None;
    let mut cli_args = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cli_args.extend_from_slice(&args[index..]);
            break;
        }
        if arg == "--no-load-opts" {
            no_load = true;
        } else if arg == "-r" || arg == "--load-opts" {
            index += 1;
            let path = args.get(index).ok_or("load-opts requires a file")?;
            load_paths.push(PathBuf::from(path));
        } else if arg == "-R" || arg == "--save-opts" {
            let path = args.get(index + 1).filter(|value| {
                !value.to_string_lossy().starts_with('-') || value.as_os_str() == "-"
            });
            let request = path.map(PathBuf::from);
            if request.is_some() {
                index += 1;
            }
            if save_request.replace(request).is_some() {
                return Err("save-opts may only be specified once".into());
            }
        } else if let Some(value) = arg
            .to_str()
            .and_then(|value| value.strip_prefix("--load-opts="))
        {
            if value.is_empty() {
                return Err("load-opts requires a file".into());
            }
            load_paths.push(PathBuf::from(value));
        } else if let Some(value) = arg
            .to_str()
            .and_then(|value| value.strip_prefix("--save-opts="))
        {
            if value.is_empty() || save_request.replace(Some(PathBuf::from(value))).is_some() {
                return Err("save-opts requires one file and may only be specified once".into());
            }
        } else if let Some(value) = arg.to_str().and_then(|value| value.strip_prefix("-r"))
            && !value.is_empty()
        {
            load_paths.push(PathBuf::from(value));
        } else if let Some(value) = arg.to_str().and_then(|value| value.strip_prefix("-R"))
            && !value.is_empty()
        {
            if save_request.replace(Some(PathBuf::from(value))).is_some() {
                return Err("save-opts may only be specified once".into());
            }
        } else {
            cli_args.push(arg.clone());
        }
        index += 1;
    }

    let mut preset_args = Vec::new();
    if !no_load {
        if let Some(home) = env::var_os("HOME") {
            let home = PathBuf::from(home);
            let options = sharutils_core::presets::read_home(&home, "unshar")
                .map_err(|error| format!("cannot load HOME preset {}: {error}", home.display()))?;
            preset_args.extend(preset_options_to_args(
                &options,
                &format!("HOME preset {}", home.display()),
            )?);
        }
        for path in load_paths {
            let options = sharutils_core::presets::read(&path, "unshar")
                .map_err(|error| format!("cannot load preset {}: {error}", path.display()))?;
            preset_args.extend(preset_options_to_args(
                &options,
                &format!("preset {}", path.display()),
            )?);
        }
    }

    let save_path = match save_request {
        Some(Some(path)) => Some(path),
        Some(None) => Some(default_save_path()?),
        None => None,
    };
    Ok(ResolvedPresetArgs {
        preset_args,
        cli_args,
        save_path,
    })
}

fn preset_options_to_args(
    options: &[sharutils_core::presets::PresetOption],
    source: &str,
) -> Result<Vec<OsString>, String> {
    let mut args = Vec::new();
    for option in options {
        let name = option.name.to_ascii_lowercase();
        let argument = match name.as_str() {
            "directory" | "split-at" => {
                let value = option
                    .value
                    .as_deref()
                    .ok_or_else(|| format!("{source}: option {name} requires a value"))?;
                format!("--{name}={value}")
            }
            "overwrite" | "force" => match option.value.as_deref() {
                None => "--overwrite".to_owned(),
                Some(value)
                    if ["true", "yes", "1"]
                        .iter()
                        .any(|allowed| value.eq_ignore_ascii_case(allowed)) =>
                {
                    "--overwrite".to_owned()
                }
                Some(value)
                    if ["false", "no", "0"]
                        .iter()
                        .any(|disabled| value.eq_ignore_ascii_case(disabled)) =>
                {
                    "--no-overwrite".to_owned()
                }
                Some(_) => return Err(format!("{source}: invalid value for option {name}")),
            },
            "exit-0" => match option.value.as_deref() {
                None => "--exit-0".to_owned(),
                Some(value)
                    if ["true", "yes", "1"]
                        .iter()
                        .any(|allowed| value.eq_ignore_ascii_case(allowed)) =>
                {
                    "--exit-0".to_owned()
                }
                Some(_) => return Err(format!("{source}: invalid value for option {name}")),
            },
            _ => return Err(format!("{source}: unsupported option {name}")),
        };
        args.push(OsString::from(argument));
    }
    Ok(args)
}

fn default_save_path() -> io::Result<PathBuf> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    match fs::metadata(&home) {
        Ok(metadata) if metadata.is_file() => Ok(home),
        Ok(metadata) if metadata.is_dir() => Ok(home.join(".sharrc")),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HOME must be a regular file or directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(home.join(".sharrc")),
        Err(error) => Err(error),
    }
}

fn saved_options(
    directory: &Path,
    overwrite: bool,
    split: Option<&[u8]>,
) -> Vec<sharutils_core::presets::PresetOption> {
    use sharutils_core::presets::PresetOption;
    let mut options = Vec::new();
    if directory != Path::new(".") {
        options.push(PresetOption {
            name: "directory".into(),
            value: Some(directory.to_string_lossy().into_owned()),
        });
    }
    if overwrite {
        options.push(PresetOption {
            name: "overwrite".into(),
            value: None,
        });
    }
    if let Some(split) = split {
        let (name, value) = if split == b"exit 0" {
            ("exit-0", None)
        } else {
            (
                "split-at",
                Some(String::from_utf8_lossy(split).into_owned()),
            )
        };
        options.push(PresetOption {
            name: name.into(),
            value,
        });
    }
    options
}

fn extract_input(
    reader: &mut impl BufRead,
    root: &Dir,
    root_path: &Path,
    options: InputOptions<'_>,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    if options.execute {
        execute_archives(
            reader,
            root_path,
            options.overwrite,
            options.split,
            options.debug,
        )
    } else {
        scan_and_extract(reader, root, options.overwrite, options.split, limits)
    }
}

fn scan_and_extract(
    reader: &mut impl BufRead,
    root: &Dir,
    overwrite: bool,
    split: Option<&[u8]>,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let mut found = false;
    loop {
        let first = raw_line(reader)?;
        if first.is_empty() {
            return if found {
                Ok(())
            } else {
                Err(invalid("no shell archive found"))
            };
        }
        if first == b"#!/bin/sh\n" || first == b"---- Cut Here and feed the following to sh ----\n"
        {
            let mut archive = PrefixedBufRead::new(first, reader);
            extract_with_policy(&mut archive, root, overwrite, true, limits)?;
            found = true;
        } else if split.is_some_and(|separator| first.starts_with(separator)) {
            continue;
        }
    }
}

struct PrefixedBufRead<'a, R> {
    prefix: Vec<u8>,
    offset: usize,
    inner: &'a mut R,
}

impl<'a, R> PrefixedBufRead<'a, R> {
    fn new(prefix: Vec<u8>, inner: &'a mut R) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl<R: BufRead> BufRead for PrefixedBufRead<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.offset < self.prefix.len() {
            Ok(&self.prefix[self.offset..])
        } else {
            self.inner.fill_buf()
        }
    }

    fn consume(&mut self, amount: usize) {
        let remaining = self.prefix.len() - self.offset;
        let prefix_amount = amount.min(remaining);
        self.offset += prefix_amount;
        if amount > prefix_amount {
            self.inner.consume(amount - prefix_amount);
        }
    }
}

impl<R: BufRead> Read for PrefixedBufRead<'_, R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let size = available.len().min(output.len());
        output[..size].copy_from_slice(&available[..size]);
        self.consume(size);
        Ok(size)
    }
}

fn raw_line(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut value = Vec::new();
    (&mut *reader)
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut value)?;
    if value.len() as u64 > MAX_LINE {
        return Err(invalid("oversized archive line"));
    }
    Ok(value)
}

fn looks_like_shell(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    line.starts_with(b"#")
        || line.starts_with(b":")
        || [b"echo".as_slice(), b"sed", b"cat", b"if"]
            .iter()
            .any(|command| {
                line.strip_prefix(*command)
                    .is_some_and(|tail| tail.first().is_some_and(u8::is_ascii_whitespace))
            })
}

fn execute_archives(
    reader: &mut impl BufRead,
    root: &Path,
    overwrite: bool,
    split: Option<&[u8]>,
    debug: bool,
) -> io::Result<()> {
    let mut found = false;
    loop {
        let first = loop {
            let input = raw_line(reader)?;
            if input.is_empty() {
                return if found {
                    Ok(())
                } else {
                    Err(invalid("no shell archive found"))
                };
            }
            if looks_like_shell(&input) {
                break input;
            }
        };
        found = true;
        let mut command = Command::new("sh");
        command.current_dir(root).stdin(Stdio::piped());
        if debug {
            command.arg("-x");
        }
        command.args(["-s", "--"]);
        if overwrite {
            command.arg("-c");
        }
        let mut child = command.spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("shell stdin unavailable"))?;
        let write_result: io::Result<()> = (|| {
            let mut closed = match stdin.write_all(&first) {
                Ok(()) => false,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => true,
                Err(error) => return Err(error),
            };
            if let Some(separator) = split {
                loop {
                    let input = raw_line(reader)?;
                    if input.is_empty() {
                        break;
                    }
                    if !closed {
                        match stdin.write_all(&input) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                                closed = true
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    if input.starts_with(separator) {
                        break;
                    }
                }
            } else {
                if !closed {
                    match io::copy(reader, &mut stdin) {
                        Ok(_) => {}
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => closed = true,
                        Err(error) => return Err(error),
                    }
                }
                if closed {
                    io::copy(reader, &mut io::sink())?;
                }
            }
            Ok(())
        })();
        drop(stdin);
        let status = child.wait()?;
        write_result?;
        if !status.success() {
            return Err(io::Error::other(format!("shell failed: {status}")));
        }
        if split.is_none() {
            return Ok(());
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut value = String::new();
    (&mut *reader).take(MAX_LINE + 1).read_line(&mut value)?;
    if value.len() as u64 > MAX_LINE || !value.ends_with('\n') {
        return Err(invalid("missing, incomplete, or oversized archive line"));
    }
    Ok(value)
}

fn extract_with_policy(
    reader: &mut impl BufRead,
    root: &Dir,
    overwrite: bool,
    allow_split: bool,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let first = line(reader)?;
    let cut_mark = first == "---- Cut Here and feed the following to sh ----\n";
    let shebang = if cut_mark {
        if line(reader)? != "\n" {
            return Err(invalid("invalid cut mark"));
        }
        line(reader)?
    } else {
        first
    };
    if shebang != "#!/bin/sh\n" {
        return Err(invalid("unsupported shell archive"));
    }
    let marker = line(reader)?;
    if marker == GNU_HEADER {
        return extract_gnu(reader, root, overwrite, limits);
    }
    if marker.starts_with("# Rusty-shar-part ") {
        if !allow_split {
            return Err(invalid("nested split archives are not supported"));
        }
        return extract_part(reader, root, overwrite, cut_mark, &marker, limits);
    }
    if marker != HEADER || line(reader)? != "set -e\n" {
        return Err(invalid("unsupported shell archive"));
    }
    let mut first = true;
    loop {
        let current = line(reader)?;
        if first
            && (current.starts_with("# Archive-name: ") || current.starts_with("# Submitted-by: "))
        {
            continue;
        }
        if first && current == "set -- -c\n" {
            first = false;
            continue;
        }
        first = false;
        if current == "exit 0\n" {
            return Ok(());
        }
        let quoted = current
            .strip_prefix("if [ -L ")
            .and_then(|s| {
                s.strip_suffix(" ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n")
            })
            .ok_or_else(|| invalid("unsupported archive command"))?;
        let relative = parse_path(quoted)?;
        limits.add_member()?;
        let next = line(reader)?;
        if next == format!("mkdir -p {quoted}\n") {
            ensure_directory(root, &relative)?;
            continue;
        }
        if next != format!("if [ ! -e {quoted} ] || [ \"${{1-}}\" = -c ]; then\n") {
            return Err(invalid("unexpected file check"));
        }
        let destination = checked_destination(root, &relative)?;
        let command_line = line(reader)?;
        let initial_guard = if command_line.starts_with("if [ -e ") {
            Some(parse_shar_temp_guard(&command_line)?)
        } else {
            None
        };
        let command = if initial_guard.is_some() {
            line(reader)?
        } else {
            command_line
        };
        if command == format!("rm -f {quoted}\n") {
            let link_command = line(reader)?;
            let target = link_command
                .strip_prefix("ln -s -- ")
                .and_then(|value| value.strip_suffix(&format!(" {quoted}\n")))
                .ok_or_else(|| invalid("invalid symbolic link command"))?;
            let target = PathBuf::from(parse_quoted(target)?);
            sharutils_core::archive_path::validate_link_target(&relative, &target)?;
            validate_link_target_components(root, &relative, &target)?;
            if line(reader)? != "fi\n" {
                return Err(invalid("missing symbolic link terminator"));
            }
            create_symlink(root, &target, &destination, overwrite)?;
            continue;
        }
        let mut file = create_output(root, &destination, overwrite)?;
        let (actual_size, actual_digest) = {
            let output: Box<dyn Write> = match file.as_ref() {
                Some(file) => Box::new(file.file.try_clone()?),
                None => Box::new(io::sink()),
            };
            let mut output = CheckedWriter {
                output: BufWriter::new(output),
                digest: sharutils_core::md5::Md5::new(),
                size: 0,
            };
            let mut limited_output = LimitedWriter::new(&mut output, limits);
            let text = command
                .strip_prefix(&format!("sed 's/^X//' > {quoted} <<"))
                .and_then(|value| value.strip_suffix('\n'));
            let encoded = command
                .strip_prefix(&format!("uudecode -o {quoted} <<"))
                .and_then(|value| value.strip_suffix('\n'));
            let prefixed = command
                .strip_prefix("sed 's/^X//' <<")
                .and_then(|value| value.strip_suffix(&format!(" | uudecode -o {quoted}\n")));
            let compressed = parse_compressed_data_command(&command, quoted, false);
            let prefixed_compressed = parse_compressed_data_command(&command, quoted, true);
            let no_piping = parse_no_piping_compressed_command(&command, false);
            let prefixed_no_piping = parse_no_piping_compressed_command(&command, true);
            let raw_delimiter = text
                .or(encoded)
                .or(prefixed)
                .or(compressed.map(|(delimiter, _)| delimiter))
                .or(prefixed_compressed.map(|(delimiter, _)| delimiter))
                .or(no_piping.map(|value| value.delimiter))
                .or(prefixed_no_piping.map(|value| value.delimiter))
                .ok_or_else(|| invalid("unsupported archive data command"))?;
            let delimiter = parse_quoted(raw_delimiter)?;
            if delimiter != "SHAR_EOF"
                && !(delimiter.starts_with('_')
                    && delimiter.ends_with('_')
                    && delimiter.len() > 2
                    && !delimiter.chars().any(char::is_control))
            {
                return Err(invalid("invalid archive delimiter"));
            }
            if text.is_some() {
                if initial_guard.is_some() {
                    return Err(invalid("unexpected temporary-file guard"));
                }
                extract_text(reader, &mut limited_output, &delimiter)?;
            } else {
                let compression = compressed.or(prefixed_compressed).map(|(_, format)| format);
                let no_piping = no_piping.or(prefixed_no_piping);
                let prefixed = prefixed.is_some()
                    || prefixed_compressed.is_some()
                    || no_piping.is_some_and(|spec| spec.encoded_path.is_some());
                let expected_header = if prefixed {
                    "Xbegin 600 data\n"
                } else {
                    "begin 600 data\n"
                };
                if line(reader)? != expected_header {
                    return Err(invalid("unexpected uuencode header"));
                }
                let mut header = io::Cursor::new(b"begin 600 data\n");
                let header = sharutils_core::uudecode::read_header(&mut header)?;
                if let Some(spec) = no_piping {
                    let expected_guard = spec
                        .encoded_path
                        .or(spec.compressed_path)
                        .ok_or_else(|| invalid("missing no-piping temporary path"))?;
                    if initial_guard.as_deref() != Some(expected_guard) {
                        return Err(invalid("invalid temporary-file guard"));
                    }
                    let mut compressed_temp = create_output(root, &destination, true)?
                        .ok_or_else(|| invalid("could not stage compressed data"))?;
                    {
                        let mut limited = LimitedLines::new(&mut *reader, prefixed);
                        let mut writer = BufWriter::new(&mut compressed_temp.file);
                        sharutils_core::uudecode::decode_body(&mut limited, &header, &mut writer)?;
                        writer.flush()?;
                    }
                    if line(reader)? != format!("{delimiter}\n") {
                        return Err(invalid("missing archive delimiter"));
                    }
                    let compressed_path = if let Some(encoded_path) = spec.encoded_path {
                        let guard = line(reader)?;
                        let decode_command = line(reader)?;
                        let compressed_path =
                            parse_no_piping_decode_command(&decode_command, encoded_path)?;
                        if parse_shar_temp_guard(&guard)? != compressed_path
                            || !valid_shar_temp_path(&compressed_path, "compressed")
                        {
                            return Err(invalid("invalid compressed temporary-file guard"));
                        }
                        compressed_path
                    } else {
                        spec.compressed_path
                            .ok_or_else(|| invalid("missing compressed temporary path"))?
                            .to_owned()
                    };
                    let operation = line(reader)?;
                    let format =
                        parse_no_piping_compression_operation(&operation, &compressed_path, quoted)
                            .ok_or_else(|| invalid("unsupported no-piping compressor command"))?;
                    let cleanup = if let Some(encoded_path) = spec.encoded_path {
                        format!("rm -f {encoded_path} {compressed_path}\n")
                    } else {
                        format!("rm -f {compressed_path}\n")
                    };
                    if line(reader)? != cleanup {
                        return Err(invalid("invalid no-piping temporary-file cleanup"));
                    }
                    compressed_temp.file.rewind()?;
                    let mut compressed_input = BufReader::new(&mut compressed_temp.file);
                    sharutils_core::compression::decompress(
                        format,
                        &mut compressed_input,
                        &mut limited_output,
                    )?;
                    let mut trailing = [0];
                    if compressed_input.read(&mut trailing)? != 0 {
                        return Err(invalid("unexpected content after compressed member"));
                    }
                } else if let Some(format) = compression {
                    if initial_guard.is_some() {
                        return Err(invalid("unexpected temporary-file guard"));
                    }
                    let mut compressed = create_output(root, &destination, true)?
                        .ok_or_else(|| invalid("could not stage compressed data"))?;
                    {
                        let mut limited = LimitedLines::new(&mut *reader, prefixed);
                        let mut writer = BufWriter::new(&mut compressed.file);
                        sharutils_core::uudecode::decode_body(&mut limited, &header, &mut writer)?;
                        writer.flush()?;
                    }
                    compressed.file.rewind()?;
                    let mut compressed_input = BufReader::new(&mut compressed.file);
                    sharutils_core::compression::decompress(
                        format,
                        &mut compressed_input,
                        &mut limited_output,
                    )?;
                    let mut trailing = [0];
                    if compressed_input.read(&mut trailing)? != 0 {
                        return Err(invalid("unexpected content after gzip member"));
                    }
                } else {
                    if initial_guard.is_some() {
                        return Err(invalid("unexpected temporary-file guard"));
                    }
                    let mut limited = LimitedLines::new(&mut *reader, prefixed);
                    sharutils_core::uudecode::decode_body(
                        &mut limited,
                        &header,
                        &mut limited_output,
                    )?;
                }
                if no_piping.is_none() && line(reader)? != format!("{delimiter}\n") {
                    return Err(invalid("missing archive delimiter"));
                }
            }
            limited_output.flush()?;
            (output.size, output.digest.finalize())
        };
        let mut following = line(reader)?;
        if let Some(size) = following
            .strip_prefix("# sharutils-size ")
            .and_then(|s| s.strip_suffix('\n'))
        {
            let expected: u64 = size.parse().map_err(|_| invalid("invalid size check"))?;
            if line(reader)?
                != format!(
                    "test \"$(wc -c < {quoted})\" -eq {size} || {{ echo 'size verification failed' >&2; exit 1; }}\n"
                )
            {
                return Err(invalid("invalid size check command"));
            }
            if actual_size != expected {
                return Err(invalid("size verification failed"));
            }
            following = line(reader)?;
        }
        if let Some(digest) = following
            .strip_prefix("# sharutils-md5 ")
            .and_then(|s| s.strip_suffix('\n'))
        {
            if digest.len() != 32
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(invalid("invalid digest check"));
            }
            if line(reader)?
                != format!(
                    "if command -v md5sum >/dev/null 2>&1; then shar_md5=$(md5sum < {quoted}) || exit 1; test \"${{shar_md5%% *}}\" = {digest} || {{ echo 'digest verification failed' >&2; exit 1; }}; fi\n"
                )
            {
                return Err(invalid("invalid digest check command"));
            }
            let actual: String = actual_digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if actual != digest {
                return Err(invalid("digest verification failed"));
            }
            following = line(reader)?;
        }
        if let Some(value) = following
            .strip_prefix("# sharutils-mtime ")
            .and_then(|s| s.strip_suffix('\n'))
        {
            let seconds: i64 = value
                .parse()
                .map_err(|_| invalid("invalid modification time"))?;
            let formatted = sharutils_core::timestamp::format_touch_utc(seconds)
                .ok_or_else(|| invalid("modification time is outside supported range"))?;
            if line(reader)? != format!("TZ=UTC0 touch -t {formatted} {quoted}\n") {
                return Err(invalid("invalid modification time command"));
            }
            let duration = std::time::Duration::from_secs(seconds.unsigned_abs());
            let timestamp = if seconds < 0 {
                std::time::UNIX_EPOCH.checked_sub(duration)
            } else {
                std::time::UNIX_EPOCH.checked_add(duration)
            }
            .ok_or_else(|| invalid("modification time is outside supported range"))?;
            if let Some(file) = file.as_ref() {
                file.file.set_modified(timestamp)?;
            }
            following = line(reader)?;
        }
        let final_line = if following.starts_with("chmod ") {
            let mode = following
                .strip_prefix("chmod ")
                .and_then(|s| s.strip_suffix(&format!(" {quoted}\n")))
                .ok_or_else(|| invalid("invalid permission command"))?;
            let mode = u32::from_str_radix(mode, 8).map_err(|_| invalid("invalid file mode"))?;
            if mode > 0o777 {
                return Err(invalid("invalid file mode"));
            }
            #[cfg(unix)]
            if let Some(file) = file.as_mut() {
                use std::os::unix::fs::PermissionsExt;
                file.file
                    .set_permissions(fs::Permissions::from_mode(mode))?;
            }
            line(reader)?
        } else {
            following
        };
        if final_line != "fi\n" {
            return Err(invalid("missing file terminator"));
        }
        if let Some(file) = file {
            file.commit(overwrite)?;
        }
    }
}

fn extract_gnu(
    reader: &mut impl BufRead,
    root: &Dir,
    overwrite: bool,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let mut lock_dir = None;
    let mut saw_member = false;
    let mut lock_setup = false;
    loop {
        let current = line(reader)?;
        if let Some(value) = current
            .strip_prefix("lock_dir=")
            .and_then(|value| value.strip_suffix('\n'))
        {
            if lock_dir.is_some()
                || !value.starts_with("_sh")
                || value.len() <= 3
                || !value[3..].bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(invalid("invalid GNU shar staging directory"));
            }
            lock_dir = Some(value.to_owned());
            continue;
        }
        if current.starts_with("# ============= ") {
            let lock_dir = lock_dir
                .as_deref()
                .ok_or_else(|| invalid("missing GNU shar staging directory"))?;
            if !lock_setup {
                return Err(invalid("missing GNU shar lock setup"));
            }
            let member = current
                .strip_prefix("# ============= ")
                .and_then(|value| value.strip_suffix(" ==============\n"))
                .ok_or_else(|| invalid("invalid GNU shar member marker"))?;
            let relative = parse_gnu_path(member)?;
            extract_gnu_member(reader, root, &relative, lock_dir, overwrite, limits)?;
            saw_member = true;
            continue;
        }
        if current == "if test ! -d ${lock_dir} ; then :\n" {
            if lock_dir.is_none() {
                return Err(invalid("missing GNU shar staging directory"));
            }
            skip_gnu_lock_setup(reader)?;
            lock_setup = true;
            continue;
        }
        if current == "if rm -fr ${lock_dir}\n" {
            if lock_dir.is_none() || !lock_setup {
                return Err(invalid("missing GNU shar staging directory"));
            }
            if !saw_member {
                return Err(invalid("GNU shar archive contains no members"));
            }
            expect_line(
                reader,
                "then ${echo} \"x - removed lock directory ${lock_dir}.\"\n",
            )?;
            expect_line(
                reader,
                "else ${echo} \"x - failed to remove lock directory ${lock_dir}.\"\n",
            )?;
            expect_line(reader, "     exit 1\n")?;
            expect_line(reader, "fi\n")?;
            expect_line(reader, "exit 0\n")?;
            return Ok(());
        }
        if current.trim().is_empty() || current.starts_with('#') {
            continue;
        }
        if saw_member {
            return Err(invalid("unsupported GNU shar command"));
        }
        match current.as_str() {
            "MD5SUM=${MD5SUM-md5sum}\n" => skip_gnu_md5_setup(reader)?,
            "if test \"X$1\" = \"X-c\"\n" => skip_gnu_overwrite_setup(reader)?,
            "echo=echo\n" => {}
            "save_IFS=\"${IFS}\"\n" => skip_gnu_gettext_setup(reader)?,
            "if (echo \"testing\\c\"; echo 1,2,3) | grep c >/dev/null\n" => {
                skip_gnu_echo_setup(reader)?
            }
            "f=shar-touch.$$\n" => skip_gnu_timestamp_setup(reader)?,
            _ => return Err(invalid("unsupported GNU shar prologue")),
        }
    }
}

fn skip_gnu_overwrite_setup(reader: &mut impl BufRead) -> io::Result<()> {
    expect_line(reader, "then keep_file=''\n")?;
    expect_line(reader, "else keep_file=true\n")?;
    expect_line(reader, "fi\n")
}

fn skip_gnu_md5_setup(reader: &mut impl BufRead) -> io::Result<()> {
    expect_line(
        reader,
        "f=`${MD5SUM} --version | egrep '^md5sum .*(core|text)utils'`\n",
    )?;
    expect_line(
        reader,
        "test -n \"${f}\" && md5check=true || md5check=false\n",
    )?;
    expect_line(reader, "${md5check} || \\\n")?;
    expect_line(
        reader,
        "  echo 'Note: not verifying md5sums.  Consider installing GNU coreutils.'\n",
    )
}

fn skip_gnu_gettext_setup(reader: &mut impl BufRead) -> io::Result<()> {
    for expected in [
        "IFS=\"${IFS}:\"\n",
        "gettext_dir=\n",
        "locale_dir=\n",
        "set_echo=false\n",
        "\n",
        "for dir in $PATH\n",
        "do\n",
        "  if test -f $dir/gettext \\\n",
        "     && ($dir/gettext --version >/dev/null 2>&1)\n",
        "  then\n",
        "    case `$dir/gettext --version 2>&1 | sed 1q` in\n",
        "      *GNU*) gettext_dir=$dir\n",
        "      set_echo=true\n",
        "      break ;;\n",
        "    esac\n",
        "  fi\n",
        "done\n",
        "\n",
        "if ${set_echo}\n",
        "then\n",
        "  set_echo=false\n",
        "  for dir in $PATH\n",
        "  do\n",
        "    if test -f $dir/shar \\\n",
        "       && ($dir/shar --print-text-domain-dir >/dev/null 2>&1)\n",
        "    then\n",
        "      locale_dir=`$dir/shar --print-text-domain-dir`\n",
        "      set_echo=true\n",
        "      break\n",
        "    fi\n",
        "  done\n",
        "\n",
        "  if ${set_echo}\n",
        "  then\n",
        "    TEXTDOMAINDIR=$locale_dir\n",
        "    export TEXTDOMAINDIR\n",
        "    TEXTDOMAIN=sharutils\n",
        "    export TEXTDOMAIN\n",
        "    echo=\"$gettext_dir/gettext -s\"\n",
        "  fi\n",
        "fi\n",
        "IFS=\"$save_IFS\"\n",
    ] {
        expect_line(reader, expected)?;
    }
    Ok(())
}

fn skip_gnu_echo_setup(reader: &mut impl BufRead) -> io::Result<()> {
    for expected in [
        "then if (echo -n test; echo 1,2,3) | grep n >/dev/null\n",
        "     then shar_n= shar_c='\n",
        "'\n",
        "     else shar_n=-n shar_c= ; fi\n",
        "else shar_n= shar_c='\\c' ; fi\n",
    ] {
        expect_line(reader, expected)?;
    }
    Ok(())
}

fn skip_gnu_timestamp_setup(reader: &mut impl BufRead) -> io::Result<()> {
    for expected in [
        "st1=200112312359.59\n",
        "st2=123123592001.59\n",
        "st2tr=123123592001.5 # old SysV 14-char limit\n",
        "st3=1231235901\n",
        "\n",
        "if   touch -am -t ${st1} ${f} >/dev/null 2>&1 && \\\n",
        "     test ! -f ${st1} && test -f ${f}; then\n",
        "  shar_touch='touch -am -t $1$2$3$4$5$6.$7 \"$8\"'\n",
        "\n",
        "elif touch -am ${st2} ${f} >/dev/null 2>&1 && \\\n",
        "     test ! -f ${st2} && test ! -f ${st2tr} && test -f ${f}; then\n",
        "  shar_touch='touch -am $3$4$5$6$1$2.$7 \"$8\"'\n",
        "\n",
        "elif touch -am ${st3} ${f} >/dev/null 2>&1 && \\\n",
        "     test ! -f ${st3} && test -f ${f}; then\n",
        "  shar_touch='touch -am $3$4$5$6$2 \"$8\"'\n",
        "\n",
        "else\n",
        "  shar_touch=:\n",
        "  echo\n",
        "  ${echo} 'WARNING: not restoring timestamps.  Consider getting and\n",
        "installing GNU '\\''touch'\\'', distributed in GNU coreutils...'\n",
        "  echo\n",
        "fi\n",
        "rm -f ${st1} ${st2} ${st2tr} ${st3} ${f}\n",
    ] {
        expect_line(reader, expected)?;
    }
    Ok(())
}

fn skip_gnu_lock_setup(reader: &mut impl BufRead) -> io::Result<()> {
    expect_line(
        reader,
        "else ${echo} \"lock directory ${lock_dir} exists\"\n",
    )?;
    expect_line(reader, "     exit 1\n")?;
    expect_line(reader, "fi\n")?;
    expect_line(reader, "if mkdir ${lock_dir}\n")?;
    expect_line(
        reader,
        "then ${echo} \"x - created lock directory ${lock_dir}.\"\n",
    )?;
    expect_line(
        reader,
        "else ${echo} \"x - failed to create lock directory ${lock_dir}.\"\n",
    )?;
    expect_line(reader, "     exit 1\n")?;
    expect_line(reader, "fi\n")
}

fn extract_gnu_directory(
    reader: &mut impl BufRead,
    root: &Dir,
    first: &str,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let quoted = first
        .strip_prefix("if test ! -d ")
        .and_then(|value| value.strip_suffix("; then\n"))
        .ok_or_else(|| invalid("invalid GNU shar directory check"))?;
    let relative = parse_gnu_quoted_path(quoted)?;
    limits.add_member()?;
    expect_line(reader, &format!("  mkdir {quoted}\n"))?;
    expect_line(reader, "if test $? -eq 0\n")?;
    let name = relative.to_string_lossy();
    expect_line(
        reader,
        &format!("then ${{echo}} \"x - created directory {name}.\"\n"),
    )?;
    expect_line(
        reader,
        &format!("else ${{echo}} \"x - failed to create directory {name}.\"\n"),
    )?;
    expect_line(reader, "     exit 1\n")?;
    expect_line(reader, "fi\n")?;
    expect_line(reader, "fi\n")?;
    ensure_directory(root, &relative)
}

fn extract_gnu_member(
    reader: &mut impl BufRead,
    root: &Dir,
    relative: &Path,
    lock_dir: &str,
    overwrite: bool,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let mut file_check = line(reader)?;
    while file_check.starts_with("if test ! -d ") {
        extract_gnu_directory(reader, root, &file_check, limits)?;
        file_check = line(reader)?;
    }
    limits.add_member()?;
    let quoted_path = file_check
        .strip_prefix("if test -n \"${keep_file}\" && test -f ")
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(|| invalid(&format!("invalid GNU shar file check: {file_check:?}")))?;
    if parse_gnu_quoted_path(quoted_path)? != relative {
        return Err(invalid(
            "GNU shar member path does not match its file check",
        ));
    }
    expect_line(reader, "then\n")?;
    expect_gnu_message(
        reader,
        "${echo} \"x - SKIPPING ",
        " (file already exists)\"\n",
    )?;
    expect_line(reader, "\n")?;
    expect_line(reader, "else\n")?;
    expect_gnu_message(reader, "${echo} \"x - extracting ", "\"\n")?;

    let command = line(reader)?;
    let (delimiter, data_target) = parse_gnu_data_command(&command, quoted_path)?;
    let destination = checked_destination(root, relative)?;
    let mut file = create_output(root, &destination, overwrite)?;
    let output: Box<dyn Write> = match file.as_ref() {
        Some(file) => Box::new(file.file.try_clone()?),
        None => Box::new(io::sink()),
    };
    let (size, digest) = {
        let mut output = CheckedWriter {
            output: BufWriter::new(output),
            digest: sharutils_core::md5::Md5::new(),
            size: 0,
        };
        let mut limited_output = LimitedWriter::new(&mut output, limits);
        if data_target {
            extract_gnu_text(reader, &mut limited_output, &delimiter)?;
        } else {
            let (compressed, mut compressed_file) = {
                let prefixed = reader.fill_buf()?.first() == Some(&b'X');
                let mut encoded = LimitedLines::new(reader, prefixed);
                let header = sharutils_core::uudecode::read_header(&mut encoded)?;
                let compressed = gnu_compression(lock_dir, relative, &header.filename)?;
                let mut compressed_file = if compressed.is_some() {
                    Some(
                        create_output(root, &destination, true)?
                            .ok_or_else(|| invalid("could not stage compressed GNU shar member"))?,
                    )
                } else {
                    None
                };
                if let Some(temp) = compressed_file.as_mut() {
                    let mut writer = BufWriter::new(&mut temp.file);
                    sharutils_core::uudecode::decode_body(&mut encoded, &header, &mut writer)?;
                    writer.flush()?;
                } else {
                    sharutils_core::uudecode::decode_body(
                        &mut encoded,
                        &header,
                        &mut limited_output,
                    )?;
                }
                (compressed, compressed_file)
            };
            expect_line(reader, &format!("{delimiter}\n"))?;
            if let (Some(format), Some(mut temp)) = (compressed, compressed_file.take()) {
                temp.file.rewind()?;
                let mut compressed_input = BufReader::new(&mut temp.file);
                sharutils_core::compression::decompress(
                    format,
                    &mut compressed_input,
                    &mut limited_output,
                )?;
                let mut trailing = [0];
                if compressed_input.read(&mut trailing)? != 0 {
                    return Err(invalid("unexpected content after GNU compressed member"));
                }
                read_gnu_compactor_command(reader, relative, quoted_path, format)?;
            }
        }
        limited_output.flush()?;
        (output.size, output.digest.finalize())
    };
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();

    let current = line(reader)?;
    let mode = if current.starts_with("  (set ") {
        let modified = parse_gnu_timestamp(reader, &current, quoted_path)?;
        if let Some(file) = file.as_ref() {
            file.file.set_modified(modified)?;
        }
        let chmod = line(reader)?;
        Some(parse_gnu_chmod(&chmod, quoted_path)?)
    } else if current == ":\n" {
        None
    } else {
        Some(parse_gnu_chmod(&current, quoted_path)?)
    };
    if let (Some(mode), Some(file)) = (mode, file.as_mut()) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.file
                .set_permissions(fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
    }
    expect_line(reader, "if test $? -ne 0\n")?;
    expect_gnu_message(reader, "then ${echo} \"restore of ", " failed\"\n")?;
    expect_line(reader, "fi\n")?;

    let check = line(reader)?;
    if check == "  if ${md5check}\n" {
        let (expected_digest, check_size) = parse_gnu_integrity_checks(reader, relative)?;
        if expected_digest.is_some_and(|expected| expected != digest) {
            return Err(invalid("GNU shar digest verification failed"));
        }
        if check_size.is_some_and(|expected| expected != size) {
            return Err(invalid("GNU shar size verification failed"));
        }
    } else if let Some(expected_size) = parse_gnu_size_check(reader, &check, relative)? {
        if expected_size != size {
            return Err(invalid("GNU shar size verification failed"));
        }
    } else if check != "fi\n" {
        return Err(invalid("unsupported GNU shar integrity check"));
    }
    if check != "fi\n" {
        expect_line(reader, "fi\n")?;
    }
    if let Some(file) = file {
        file.commit(overwrite)?;
    }
    Ok(())
}

fn parse_compressed_data_command<'a>(
    command: &'a str,
    quoted_path: &str,
    prefixed: bool,
) -> Option<(&'a str, sharutils_core::compression::CompressionFormat)> {
    use sharutils_core::compression::CompressionFormat;

    let prefix = if prefixed {
        "sed 's/^X//' <<"
    } else {
        "uudecode -o - <<"
    };
    let rest = command.strip_prefix(prefix)?;
    for (program, format) in [
        ("gzip", CompressionFormat::Gzip),
        ("bzip2", CompressionFormat::Bzip2),
        ("xz", CompressionFormat::Xz),
    ] {
        let suffix = if prefixed {
            format!(" | uudecode -o - | {program} -dc > {quoted_path}\n")
        } else {
            format!(" | {program} -dc > {quoted_path}\n")
        };
        if let Some(delimiter) = rest.strip_suffix(&suffix) {
            return Some((delimiter, format));
        }
    }
    None
}

#[derive(Clone, Copy)]
struct NoPipingCompression<'a> {
    delimiter: &'a str,
    compressed_path: Option<&'a str>,
    encoded_path: Option<&'a str>,
}

fn parse_no_piping_compressed_command(
    command: &str,
    prefixed: bool,
) -> Option<NoPipingCompression<'_>> {
    if prefixed {
        let rest = command.strip_prefix("sed 's/^X//' <<")?;
        let (delimiter, rest) = split_quoted_token(rest).ok()?;
        let rest = rest.strip_prefix(" > ")?;
        let (encoded_path, tail) = split_quoted_token(rest).ok()?;
        if tail != "\n" || !valid_shar_temp_path(encoded_path, "encoded") {
            return None;
        }
        Some(NoPipingCompression {
            delimiter,
            compressed_path: None,
            encoded_path: Some(encoded_path),
        })
    } else {
        let rest = command.strip_prefix("uudecode -o ")?;
        let (compressed_path, rest) = split_quoted_token(rest).ok()?;
        if !valid_shar_temp_path(compressed_path, "compressed") {
            return None;
        }
        let rest = rest.strip_prefix(" <<")?;
        let (delimiter, tail) = split_quoted_token(rest).ok()?;
        if tail != "\n" {
            return None;
        }
        Some(NoPipingCompression {
            delimiter,
            compressed_path: Some(compressed_path),
            encoded_path: None,
        })
    }
}

fn parse_shar_temp_guard(command: &str) -> io::Result<String> {
    let rest = command
        .strip_prefix("if [ -e ")
        .ok_or_else(|| invalid("invalid temporary-file guard"))?;
    let (path, tail) = split_quoted_token(rest)?;
    if tail
        != format!(
            " ] || [ -L {path} ]; then echo 'refusing existing temporary file' >&2; exit 1; fi\n"
        )
        || !(valid_shar_temp_path(path, "encoded") || valid_shar_temp_path(path, "compressed"))
    {
        return Err(invalid("invalid temporary-file guard"));
    }
    Ok(path.to_owned())
}

fn valid_shar_temp_path(quoted: &str, suffix: &str) -> bool {
    let Ok(path) = parse_quoted(quoted) else {
        return false;
    };
    let Some(rest) = path.strip_prefix("./_shar_") else {
        return false;
    };
    let Some((pid, rest)) = rest.split_once('_') else {
        return false;
    };
    let Some((sequence, actual_suffix)) = rest.split_once('_') else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && !sequence.is_empty()
        && sequence.bytes().all(|byte| byte.is_ascii_digit())
        && actual_suffix == suffix
}

fn parse_no_piping_decode_command(command: &str, encoded_path: &str) -> io::Result<String> {
    let rest = command
        .strip_prefix("uudecode -o ")
        .ok_or_else(|| invalid("invalid no-piping uuencode command prefix"))?;
    let (compressed_path, rest) = split_quoted_token(rest)?;
    let rest = rest
        .strip_prefix(" < ")
        .ok_or_else(|| invalid("invalid no-piping uuencode command"))?;
    let (actual_encoded_path, tail) = split_quoted_token(rest)?;
    if tail != "\n" {
        return Err(invalid(
            "invalid trailing data in no-piping uuencode command",
        ));
    }
    if actual_encoded_path != encoded_path {
        return Err(invalid(
            "no-piping uuencode input does not match encoded member",
        ));
    }
    if !valid_shar_temp_path(compressed_path, "compressed") {
        return Err(invalid(
            "invalid compressed temporary path in uuencode command",
        ));
    }
    Ok(compressed_path.to_owned())
}

fn parse_no_piping_compression_operation(
    command: &str,
    compressed_path: &str,
    output_path: &str,
) -> Option<sharutils_core::compression::CompressionFormat> {
    use sharutils_core::compression::CompressionFormat;

    [
        ("gzip", CompressionFormat::Gzip),
        ("bzip2", CompressionFormat::Bzip2),
        ("xz", CompressionFormat::Xz),
    ]
    .into_iter()
    .find_map(|(program, format)| {
        (command == format!("{program} -dc {compressed_path} > {output_path}\n")).then_some(format)
    })
}

fn parse_gnu_data_command(command: &str, quoted_path: &str) -> io::Result<(String, bool)> {
    let rest = command
        .strip_prefix("  sed 's/^X//' << ")
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(|| invalid("unsupported GNU shar data command"))?;
    let (quoted_delimiter, suffix) = split_quoted_token(rest)?;
    let delimiter = parse_quoted(quoted_delimiter)?;
    if let Some(output) = suffix.strip_prefix(" > ") {
        let (quoted_output, ending) = split_quoted_token(output)?;
        if parse_gnu_quoted_path(quoted_output)?.to_string_lossy()
            != parse_gnu_quoted_path(quoted_path)?.to_string_lossy()
            || ending != " &&"
        {
            return Err(invalid("invalid GNU shar text output command"));
        }
        Ok((delimiter, true))
    } else if suffix == " | uudecode &&" {
        Ok((delimiter, false))
    } else {
        Err(invalid("unsupported GNU shar data command"))
    }
}

fn extract_gnu_text(
    reader: &mut impl BufRead,
    output: &mut impl Write,
    delimiter: &str,
) -> io::Result<()> {
    loop {
        let current = line(reader)?;
        if current == format!("{delimiter}\n") {
            return Ok(());
        }
        let content = current.strip_prefix('X').unwrap_or(&current);
        output.write_all(content.as_bytes())?;
    }
}

fn gnu_compression(
    lock_dir: &str,
    member: &Path,
    filename: &str,
) -> io::Result<Option<sharutils_core::compression::CompressionFormat>> {
    let member = member.to_string_lossy();
    let format = match filename {
        value if value == format!("{lock_dir}/gzi") => {
            Some(sharutils_core::compression::CompressionFormat::Gzip)
        }
        value if value == format!("{lock_dir}/bzi") => {
            Some(sharutils_core::compression::CompressionFormat::Bzip2)
        }
        value if value == format!("{lock_dir}/xzi") => {
            Some(sharutils_core::compression::CompressionFormat::Xz)
        }
        value if value == member => None,
        _ => return Err(invalid("invalid GNU shar uuencode target")),
    };
    Ok(format)
}

fn read_gnu_compactor_command(
    reader: &mut impl BufRead,
    relative: &Path,
    quoted_path: &str,
    format: sharutils_core::compression::CompressionFormat,
) -> io::Result<()> {
    let path = relative.to_string_lossy();
    let (message, command) = match format {
        sharutils_core::compression::CompressionFormat::Gzip => (
            format!("${{echo}} gunzipping file {path} &&\n"),
            format!("gzip -dc ${{lock_dir}}/gzi > {quoted_path} && \\\n"),
        ),
        sharutils_core::compression::CompressionFormat::Bzip2 => (
            format!("${{echo}} bunzipping file {path} &&\n"),
            format!("bzip2 -dkc ${{lock_dir}}/bzi > {quoted_path} && \\\n"),
        ),
        sharutils_core::compression::CompressionFormat::Xz => (
            format!("${{echo}} xz-decompressing file {path} &&\n"),
            format!("xz -dc ${{lock_dir}}/xzi > {quoted_path} && \\\n"),
        ),
    };
    expect_line(reader, &message)?;
    expect_line(reader, "\n")?;
    expect_line(reader, &command)?;
    Ok(())
}

fn parse_gnu_timestamp(
    reader: &mut impl BufRead,
    command: &str,
    quoted_path: &str,
) -> io::Result<std::time::SystemTime> {
    let fields = command
        .strip_prefix("  (set ")
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(|| invalid("invalid GNU shar timestamp command"))?;
    let mut rest = fields;
    let mut values = [0u32; 7];
    for value in &mut values {
        let (field, remaining) = rest
            .split_once(' ')
            .ok_or_else(|| invalid("invalid GNU shar timestamp fields"))?;
        *value = field
            .parse()
            .map_err(|_| invalid("invalid GNU shar timestamp fields"))?;
        rest = remaining;
    }
    let (quoted_file, tail) = split_quoted_token(rest)?;
    if !tail.is_empty() || quoted_file != quoted_path {
        return Err(invalid("GNU shar timestamp path does not match its member"));
    }
    expect_line(reader, "   eval \"${shar_touch}\") && \\\n")?;
    let year = values[0]
        .checked_mul(100)
        .and_then(|value| value.checked_add(values[1]))
        .ok_or_else(|| invalid("invalid GNU shar timestamp year"))?;
    let year = if year < 100 {
        if year < 69 { year + 2000 } else { year + 1900 }
    } else {
        year
    };
    let seconds = civil_timestamp(
        year as i64,
        values[2],
        values[3],
        values[4],
        values[5],
        values[6],
    )?;
    let duration = std::time::Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        std::time::UNIX_EPOCH
            .checked_sub(duration)
            .ok_or_else(|| invalid("GNU shar timestamp is outside supported range"))
    } else {
        std::time::UNIX_EPOCH
            .checked_add(duration)
            .ok_or_else(|| invalid("GNU shar timestamp is outside supported range"))
    }
}

fn civil_timestamp(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> io::Result<i64> {
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return Err(invalid("invalid GNU shar timestamp month")),
    };
    if day == 0 || day > days_in_month || hour > 23 || minute > 59 || second > 59 {
        return Err(invalid("invalid GNU shar timestamp"));
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let adjusted_month = i64::from(month) + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    days.checked_mul(86_400)
        .and_then(|seconds| seconds.checked_add(i64::from(hour) * 3_600))
        .and_then(|seconds| seconds.checked_add(i64::from(minute) * 60))
        .and_then(|seconds| seconds.checked_add(i64::from(second)))
        .ok_or_else(|| invalid("GNU shar timestamp is outside supported range"))
}

fn parse_gnu_chmod(command: &str, quoted_path: &str) -> io::Result<u32> {
    let mode = command
        .strip_prefix("  chmod ")
        .and_then(|value| value.strip_suffix(&format!(" {quoted_path}\n")))
        .ok_or_else(|| invalid("invalid GNU shar permission command"))?;
    let mode = u32::from_str_radix(mode, 8).map_err(|_| invalid("invalid GNU shar file mode"))?;
    if mode > 0o777 {
        return Err(invalid("invalid GNU shar file mode"));
    }
    Ok(mode)
}

fn parse_gnu_integrity_checks(
    reader: &mut impl BufRead,
    relative: &Path,
) -> io::Result<(Option<String>, Option<u64>)> {
    expect_line(reader, "  then (\n")?;
    let message = line(reader)?;
    let path = message
        .strip_prefix("       ${MD5SUM} -c >/dev/null 2>&1 || ${echo} ")
        .and_then(|value| value.strip_suffix(": 'MD5 check failed'\n"))
        .ok_or_else(|| invalid("invalid GNU shar digest check"))?;
    if parse_gnu_quoted_path(path)? != relative {
        return Err(invalid("GNU shar digest path does not match its member"));
    }
    expect_line(reader, "       ) << \\SHAR_EOF\n")?;
    let digest_line = line(reader)?;
    let (digest, name) = digest_line
        .split_once("  ")
        .and_then(|(digest, name)| name.strip_suffix('\n').map(|name| (digest, name)))
        .ok_or_else(|| invalid("invalid GNU shar digest record"))?;
    if digest.len() != 32
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || name != relative.to_string_lossy()
    {
        return Err(invalid("invalid GNU shar digest record"));
    }
    expect_line(reader, "SHAR_EOF\n")?;
    expect_line(reader, "\n")?;
    expect_line(reader, "else\n")?;
    let size_line = line(reader)?;
    let size = parse_gnu_size_check(reader, &size_line, relative)?;
    if size.is_some() {
        expect_line(reader, "  fi\n")?;
    } else if size_line != "  fi\n" {
        return Err(invalid("invalid GNU shar size check"));
    }
    Ok((Some(digest.to_owned()), size))
}

fn parse_gnu_size_check(
    reader: &mut impl BufRead,
    command: &str,
    relative: &Path,
) -> io::Result<Option<u64>> {
    let name = relative.to_string_lossy();
    let prefix = format!("test `LC_ALL=C wc -c < '{name}'` -ne ");
    let Some(rest) = command.strip_prefix(&prefix) else {
        return Ok(None);
    };
    let (size, suffix) = rest
        .split_once(" && \\\n")
        .ok_or_else(|| invalid("invalid GNU shar size check"))?;
    if !suffix.is_empty() {
        return Err(invalid("invalid GNU shar size check"));
    }
    let size = size
        .parse()
        .map_err(|_| invalid("invalid GNU shar size check"))?;
    if line(reader)?
        != format!("  ${{echo}} \"restoration warning:  size of '{name}' is not {size}\"\n")
    {
        return Err(invalid("invalid GNU shar size check message"));
    }
    Ok(Some(size))
}

fn expect_gnu_message(reader: &mut impl BufRead, prefix: &str, suffix: &str) -> io::Result<()> {
    let value = line(reader)?;
    if !value.starts_with(prefix) || !value.ends_with(suffix) {
        return Err(invalid("invalid GNU shar status message"));
    }
    Ok(())
}

fn expect_line(reader: &mut impl BufRead, expected: &str) -> io::Result<()> {
    let actual = line(reader)?;
    if actual != expected {
        return Err(invalid(&format!(
            "unsupported GNU shar command: expected {expected:?}, found {actual:?}"
        )));
    }
    Ok(())
}

fn parse_gnu_path(value: &str) -> io::Result<PathBuf> {
    let path = PathBuf::from(value);
    if value.is_empty()
        || value.chars().any(char::is_control)
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid("unsafe GNU shar path"));
    }
    if path.components().count() > MAX_PATH_COMPONENTS {
        return Err(invalid("archive path exceeds the component limit"));
    }
    Ok(path)
}

fn parse_gnu_quoted_path(value: &str) -> io::Result<PathBuf> {
    parse_gnu_path(&parse_quoted(value)?)
}

fn split_quoted_token(value: &str) -> io::Result<(&str, &str)> {
    if !value.starts_with('\'') {
        return Err(invalid("invalid quoted GNU shar value"));
    }
    let bytes = value.as_bytes();
    let mut index = 1;
    while index < bytes.len() {
        if bytes[index] == b'\'' {
            if bytes.get(index..index + 4) == Some(b"'\\''") {
                index += 4;
                continue;
            }
            return Ok((&value[..=index], &value[index + 1..]));
        }
        index += 1;
    }
    Err(invalid("unterminated quoted GNU shar value"))
}

fn extract_part(
    reader: &mut impl BufRead,
    root: &Dir,
    overwrite: bool,
    cut_mark: bool,
    marker: &str,
    limits: &mut ExtractionLimits,
) -> io::Result<()> {
    let mut fields = marker
        .strip_prefix("# Rusty-shar-part ")
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or_else(|| invalid("invalid split archive marker"))?
        .split(' ');
    let id = fields
        .next()
        .ok_or_else(|| invalid("missing split archive ID"))?;
    let number: u64 = fields
        .next()
        .ok_or_else(|| invalid("missing part number"))?
        .parse()
        .map_err(|_| invalid("invalid part number"))?;
    let total: u64 = fields
        .next()
        .ok_or_else(|| invalid("missing part count"))?
        .parse()
        .map_err(|_| invalid("invalid part count"))?;
    if fields.next().is_some() {
        return Err(invalid("invalid split archive marker"));
    }
    let part = sharutils_core::split_archive::Part::new(id, number, total, cut_mark)?;
    if marker != format!("# Rusty-shar-part {id} {number} {total}\n") {
        return Err(invalid("invalid split archive marker"));
    }
    let header = part.header();
    let skip = if cut_mark { 4 } else { 2 };
    for expected in header.split_inclusive('\n').skip(skip) {
        if line(reader)? != expected {
            return Err(invalid("invalid split archive header"));
        }
    }

    let work = PathBuf::from(part.directory());
    let mut cleanup = NewPartDirectory {
        root: root.open_dir(".")?,
        path: work.clone(),
        active: false,
    };
    if number == 1 {
        let mut builder = cap_std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use cap_std::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        root.create_dir_with(&work, &builder)?;
        cleanup.active = true;
        let mut options = cap_std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        writeln!(root.open_with(work.join("total"), &options)?, "{total}")?;
    } else {
        let metadata = root.symlink_metadata(&work)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(invalid("split archive directory is not a real directory"));
        }
        #[cfg(unix)]
        {
            use cap_std::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(invalid("split archive directory is not private"));
            }
        }
        let total_path = work.join("total");
        require_regular_file(root, &total_path)?;
        let mut contents = String::new();
        root.open(total_path)?
            .take(32)
            .read_to_string(&mut contents)?;
        if contents != format!("{total}\n") {
            return Err(invalid("split archive part count does not match"));
        }
        require_regular_file(root, &work.join(format!("part-{:016}", number - 1)))?;
    }
    let destination = work.join(part.filename());
    let mut staged = create_output(root, &destination, false)?
        .ok_or_else(|| invalid("split archive part already exists"))?;
    {
        let mut limited = LimitedLines::new(&mut *reader, false);
        let mut output = BufWriter::new(SplitChunkWriter {
            output: &mut staged.file,
            remaining: 4_194_304,
        });
        let mut header = io::Cursor::new(b"begin 600 data\n");
        let header = sharutils_core::uudecode::read_header(&mut header)?;
        sharutils_core::uudecode::decode_body(&mut limited, &header, &mut output)?;
        output.flush()?;
    }
    for expected in part.footer().split_inclusive('\n') {
        if line(reader)? != expected {
            return Err(invalid("invalid split archive footer"));
        }
    }
    staged.commit(false)?;
    cleanup.active = false;

    if number == total {
        let archive_path = work.join("archive");
        let mut archive = create_output(root, &archive_path, false)?
            .ok_or_else(|| invalid("split archive assembly file already exists"))?;
        for index in 1..=total {
            let path = work.join(format!("part-{index:016}"));
            require_regular_file(root, &path)?;
            io::copy(&mut root.open(path)?, &mut archive.file)?;
        }
        archive.file.rewind()?;
        extract_with_policy(
            &mut BufReader::new(&archive.file),
            root,
            overwrite,
            false,
            limits,
        )?;
        drop(archive);
        for index in 1..=total {
            root.remove_file(work.join(format!("part-{index:016}")))?;
        }
        root.remove_file(work.join("total"))?;
        root.remove_dir(&work)?;
    }
    Ok(())
}

fn require_regular_file(root: &Dir, path: &Path) -> io::Result<()> {
    let metadata = root.symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid("split archive state is not a regular file"));
    }
    Ok(())
}

struct NewPartDirectory {
    root: Dir,
    path: PathBuf,
    active: bool,
}

impl Drop for NewPartDirectory {
    fn drop(&mut self) {
        if self.active {
            match self.root.remove_file(self.path.join("total")) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    eprintln!("unshar: could not remove split archive state: {error}");
                }
            }
            if let Err(error) = self.root.remove_dir(&self.path) {
                eprintln!("unshar: could not remove split archive directory: {error}");
            }
        }
    }
}

struct SplitChunkWriter<W> {
    output: W,
    remaining: u64,
}

impl<W: Write> Write for SplitChunkWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.remaining {
            return Err(invalid("split archive chunk exceeds size limit"));
        }
        let written = self.output.write(data)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

struct CheckedWriter<W> {
    output: W,
    digest: sharutils_core::md5::Md5,
    size: u64,
}

impl<W: Write> Write for CheckedWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let count = self.output.write(data)?;
        self.size = self
            .size
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("output size exceeds u64"))?;
        self.digest.update(&data[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn extract_text(
    reader: &mut impl BufRead,
    output: &mut impl Write,
    delimiter: &str,
) -> io::Result<()> {
    loop {
        let next = reader.fill_buf()?.first().copied();
        match next {
            Some(b'X') => reader.consume(1),
            Some(_) => {
                if line(reader)? == format!("{delimiter}\n") {
                    return Ok(());
                }
                return Err(invalid("invalid text record"));
            }
            None => return Err(invalid("missing archive delimiter")),
        }
        loop {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Err(invalid("incomplete text record"));
            }
            let newline = buffer.iter().position(|byte| *byte == b'\n');
            let size = newline.map_or(buffer.len(), |position| position + 1);
            output.write_all(&buffer[..size])?;
            reader.consume(size);
            if newline.is_some() {
                break;
            }
        }
    }
}

fn parse_path(quoted: &str) -> io::Result<PathBuf> {
    let name = parse_quoted(quoted)?;
    let path = name
        .strip_prefix("./")
        .ok_or_else(|| invalid("unsafe archive path"))?;
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err(invalid("unsafe archive path"));
    }
    let path = PathBuf::from(path);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid("unsafe archive path"));
    }
    if path.components().count() > MAX_PATH_COMPONENTS {
        return Err(invalid("archive path exceeds the component limit"));
    }
    Ok(path)
}

fn parse_quoted(quoted: &str) -> io::Result<String> {
    let body = quoted
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or_else(|| invalid("invalid quoted filename"))?;
    let name = body.replace("'\\''", "'");
    if format!("'{}'", name.replace('\'', "'\\''")) != quoted {
        return Err(invalid("invalid quoted filename"));
    }
    Ok(name)
}

fn validate_link_target_components(root: &Dir, member: &Path, target: &Path) -> io::Result<()> {
    let parent = member
        .parent()
        .ok_or_else(|| invalid("invalid symbolic link path"))?;
    let mut resolved = PathBuf::new();
    for component in parent.components().chain(target.components()) {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return Err(invalid("unsafe symbolic link target"));
                }
            }
            _ => return Err(invalid("unsafe symbolic link target")),
        }
    }
    let mut current = PathBuf::new();
    for component in resolved.components() {
        current.push(component);
        match root.symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(invalid("symbolic link target traverses a symbolic link"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn create_symlink(root: &Dir, target: &Path, path: &Path, overwrite: bool) -> io::Result<()> {
    match root.symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(invalid("output is not a regular file"));
        }
        Ok(_) if !overwrite => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && !overwrite => {
            return root.symlink(target, path);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = PathBuf::from(format!(".unshar-link-{}-{sequence}", std::process::id()));
        match root.symlink(target, &temporary) {
            Ok(()) => {
                return match root.rename(&temporary, root, path) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        if let Err(cleanup_error) = root.remove_file(&temporary) {
                            eprintln!(
                                "unshar: could not remove temporary link {}: {cleanup_error}",
                                temporary.display()
                            );
                        }
                        Err(error)
                    }
                };
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "could not create a temporary symbolic link",
    ))
}

#[cfg(not(unix))]
fn create_symlink(_root: &Dir, _target: &Path, _path: &Path, _overwrite: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic link extraction is not supported on this platform",
    ))
}

fn ensure_directory(root: &Dir, path: &Path) -> io::Result<()> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match root.symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(invalid("output directory is not a real directory"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match root.create_dir(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                let metadata = root.symlink_metadata(&current)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(invalid("output directory is not a real directory"));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn checked_destination(root: &Dir, path: &Path) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("invalid output path"))?;
    let mut current = PathBuf::new();
    for component in parent.components() {
        current.push(component);
        let metadata = root.symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(invalid("output directory is not a real directory"));
        }
    }
    Ok(path.to_path_buf())
}

struct StagedFile {
    file: File,
    root: Dir,
    path: PathBuf,
    destination: PathBuf,
}

impl StagedFile {
    fn commit(self, overwrite: bool) -> io::Result<()> {
        if overwrite {
            self.root
                .rename(&self.path, &self.root, &self.destination)?;
        } else {
            self.root
                .hard_link(&self.path, &self.root, &self.destination)?;
            self.root.remove_file(&self.path)?;
        }
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        match self.root.remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => eprintln!(
                "unshar: could not remove temporary file {}: {error}",
                self.path.display()
            ),
        }
    }
}

fn create_output(root: &Dir, path: &Path, overwrite: bool) -> io::Result<Option<StagedFile>> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("invalid output path"))?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    root.open_dir(parent)?;
    match root.symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(invalid("output is not a regular file"));
        }
        Ok(_) if !overwrite => return Ok(None),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        // Keep staged data under the root so replacing a member directory cannot move it out.
        let temporary = PathBuf::from(format!(".unshar-stage-{}-{sequence}", std::process::id()));
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match root.open_with(&temporary, &options) {
            Ok(file) => {
                return Ok(Some(StagedFile {
                    file: file.into_std(),
                    root: root.open_dir(".")?,
                    path: temporary,
                    destination: path.to_path_buf(),
                }));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("could not create a temporary output file"))
}

struct LimitedLines<'a, R> {
    inner: &'a mut R,
    line_len: usize,
    newline: Option<usize>,
    prefixed: bool,
}

impl<'a, R> LimitedLines<'a, R> {
    fn new(inner: &'a mut R, prefixed: bool) -> Self {
        Self {
            inner,
            line_len: 0,
            newline: None,
            prefixed,
        }
    }
}

impl<R: BufRead> BufRead for LimitedLines<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.prefixed && self.line_len == 0 {
            if self.inner.fill_buf()?.first() != Some(&b'X') {
                return Err(invalid("missing encoded record prefix"));
            }
            self.inner.consume(1);
            self.line_len = 1;
        }
        let buffer = self.inner.fill_buf()?;
        if buffer.is_empty() {
            return Ok(buffer);
        }
        let remaining = MAX_LINE as usize - self.line_len;
        if remaining == 0 {
            return Err(invalid("oversized encoded record"));
        }
        let end = buffer.len().min(remaining);
        self.newline = buffer[..end].iter().position(|byte| *byte == b'\n');
        let end = self.newline.map_or(end, |position| position + 1);
        Ok(&buffer[..end])
    }

    fn consume(&mut self, amount: usize) {
        if self.newline.is_some_and(|position| position < amount) {
            self.line_len = 0;
        } else {
            self.line_len += amount;
        }
        self.inner.consume(amount);
    }
}

impl<R: BufRead> Read for LimitedLines<'_, R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let size = available.len().min(output.len());
        output[..size].copy_from_slice(&available[..size]);
        self.consume(size);
        Ok(size)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn staged_output_is_private_before_permissions_are_restored() {
        let directory = env::temp_dir().join(format!("unshar-private-test-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let root = Dir::open_ambient_dir(&directory, ambient_authority()).unwrap();
        let staged = create_output(&root, Path::new("file"), false)
            .unwrap()
            .unwrap();
        assert_eq!(
            staged.file.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
        drop(staged);
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn refuses_commit_after_output_parent_is_replaced_by_an_external_symlink() {
        use std::os::unix::fs::symlink;

        let directory = env::temp_dir().join(format!("unshar-race-test-{}", std::process::id()));
        let outside = directory.join("outside");
        fs::create_dir(&directory).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::create_dir(directory.join("nested")).unwrap();
        let root = Dir::open_ambient_dir(&directory, ambient_authority()).unwrap();
        let mut staged = create_output(&root, Path::new("nested/file"), true)
            .unwrap()
            .unwrap();
        staged.file.write_all(b"confined\n").unwrap();

        fs::rename(directory.join("nested"), directory.join("moved")).unwrap();
        symlink(&outside, directory.join("nested")).unwrap();

        assert!(staged.commit(true).is_err());
        assert!(!outside.join("file").exists());
        fs::remove_file(directory.join("nested")).unwrap();
        fs::remove_dir(directory.join("moved")).unwrap();
        fs::remove_dir(outside).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;
    use std::io::Cursor;

    fn archive(name: &str, body: &str) -> String {
        format!(
            "#!/bin/sh\n{HEADER}set -e\n\
             if [ -L './{name}' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
             if [ ! -e './{name}' ] || [ \"${{1-}}\" = -c ]; then\n\
             sed 's/^X//' > './{name}' <<'SHAR_EOF'\nX{body}\nSHAR_EOF\n\
             chmod 644 './{name}'\nfi\nexit 0\n"
        )
    }

    fn test_root(name: &str) -> (PathBuf, Dir) {
        let path = env::temp_dir().join(format!(
            "unshar-{name}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let root = Dir::open_ambient_dir(&path, ambient_authority()).unwrap();
        (path, root)
    }

    #[test]
    fn limits_expanded_member_and_total_bytes_before_writing() {
        let mut limits = ExtractionLimits::with_limits(2, 3, 5);
        let mut first = Vec::new();
        {
            let mut writer = LimitedWriter::new(&mut first, &mut limits);
            writer.write_all(b"123").unwrap();
            assert!(writer.write_all(b"4").is_err());
        }
        assert_eq!(first, b"123");

        let mut second = Vec::new();
        let mut writer = LimitedWriter::new(&mut second, &mut limits);
        assert!(writer.write_all(b"456").is_err());
        assert!(second.is_empty());
        assert_eq!(limits.expanded_bytes, 3);
    }

    #[test]
    fn enforces_archive_member_count_and_path_depth() {
        let mut limits = ExtractionLimits::with_limits(1, 100, 100);
        limits.add_member().unwrap();
        assert!(limits.add_member().is_err());

        let sixty_four = vec!["d"; MAX_PATH_COMPONENTS].join("/");
        parse_gnu_path(&sixty_four).unwrap();
        let sixty_five = vec!["d"; MAX_PATH_COMPONENTS + 1].join("/");
        assert!(parse_gnu_path(&sixty_five).is_err());
    }

    #[test]
    fn member_limit_preserves_existing_output() {
        let (path, root) = test_root("limits");
        fs::write(path.join("existing"), b"original\n").unwrap();
        let input = archive("existing", "replacement");
        let mut reader = BufReader::new(Cursor::new(input));
        let mut limits = ExtractionLimits::with_limits(10, 3, 100);

        assert!(scan_and_extract(&mut reader, &root, true, None, &mut limits).is_err());
        assert_eq!(fs::read(path.join("existing")).unwrap(), b"original\n");
        drop(root);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn total_expansion_limit_is_shared_across_archives() {
        let (path, root) = test_root("total-limit");
        let input = format!("{}{}", archive("first", "one"), archive("second", "two"));
        let mut reader = BufReader::new(Cursor::new(input));
        let mut limits = ExtractionLimits::with_limits(10, 100, 6);

        assert!(scan_and_extract(&mut reader, &root, false, None, &mut limits).is_err());
        assert_eq!(fs::read(path.join("first")).unwrap(), b"one\n");
        assert!(!path.join("second").exists());
        drop(root);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn extraction_member_limit_rejects_next_archive_before_output() {
        let (path, root) = test_root("member-limit");
        let input = format!("{}{}", archive("first", "one"), archive("second", "two"));
        let mut reader = BufReader::new(Cursor::new(input));
        let mut limits = ExtractionLimits::with_limits(1, 100, 100);

        assert!(scan_and_extract(&mut reader, &root, false, None, &mut limits).is_err());
        assert_eq!(fs::read(path.join("first")).unwrap(), b"one\n");
        assert!(!path.join("second").exists());
        drop(root);
        fs::remove_dir_all(path).unwrap();
    }
}
