use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const HEADER: &str = "# Shell archive created by rusty-sharutils\n";
const MAX_LINE: u64 = 65536;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn main() {
    if let Err(error) = run() {
        eprintln!("unshar: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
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
    let root = fs::canonicalize(directory)?;
    if !root.is_dir() {
        return Err("extraction directory is not a directory".into());
    }
    if !execute && (split.is_some() || debug) {
        return Err("split and debug options require --unsafe-execute".into());
    }
    if execute {
        eprintln!("unshar: warning: executing archive commands without a sandbox");
    }
    if files.is_empty() {
        extract_input(
            &mut io::stdin().lock(),
            &root,
            overwrite,
            execute,
            split.as_deref(),
            debug,
        )?;
    } else {
        for path in files {
            if path == Path::new("-") {
                extract_input(
                    &mut io::stdin().lock(),
                    &root,
                    overwrite,
                    execute,
                    split.as_deref(),
                    debug,
                )?;
            } else {
                extract_input(
                    &mut BufReader::new(File::open(path)?),
                    &root,
                    overwrite,
                    execute,
                    split.as_deref(),
                    debug,
                )?;
            }
        }
    }
    Ok(())
}

fn extract_input(
    reader: &mut impl BufRead,
    root: &Path,
    overwrite: bool,
    execute: bool,
    split: Option<&[u8]>,
    debug: bool,
) -> io::Result<()> {
    if execute {
        execute_archives(reader, root, overwrite, split, debug)
    } else {
        extract(reader, root, overwrite)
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

fn extract(reader: &mut impl BufRead, root: &Path, overwrite: bool) -> io::Result<()> {
    extract_with_policy(reader, root, overwrite, true)
}

fn extract_with_policy(
    reader: &mut impl BufRead,
    root: &Path,
    overwrite: bool,
    allow_split: bool,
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
    if marker.starts_with("# Rusty-shar-part ") {
        if !allow_split {
            return Err(invalid("nested split archives are not supported"));
        }
        return extract_part(reader, root, overwrite, cut_mark, &marker);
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
            let mut trailing = [0];
            if reader.read(&mut trailing)? != 0 {
                return Err(invalid("unexpected content after archive"));
            }
            return Ok(());
        }
        let quoted = current
            .strip_prefix("if [ -L ")
            .and_then(|s| {
                s.strip_suffix(" ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n")
            })
            .ok_or_else(|| invalid("unsupported archive command"))?;
        let relative = parse_path(quoted)?;
        let next = line(reader)?;
        if next == format!("mkdir -p {quoted}\n") {
            ensure_directory(root, &relative)?;
            continue;
        }
        if next != format!("if [ ! -e {quoted} ] || [ \"${{1-}}\" = -c ]; then\n") {
            return Err(invalid("unexpected file check"));
        }
        let destination = checked_destination(root, &relative)?;
        let command = line(reader)?;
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
            create_symlink(&target, &destination, overwrite)?;
            continue;
        }
        let mut file = create_output(&destination, overwrite)?;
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
            let text = command
                .strip_prefix(&format!("sed 's/^X//' > {quoted} <<"))
                .and_then(|value| value.strip_suffix('\n'));
            let encoded = command
                .strip_prefix(&format!("uudecode -o {quoted} <<"))
                .and_then(|value| value.strip_suffix('\n'));
            let prefixed = command
                .strip_prefix("sed 's/^X//' <<")
                .and_then(|value| value.strip_suffix(&format!(" | uudecode -o {quoted}\n")));
            let gzip = command
                .strip_prefix("uudecode -o - <<")
                .and_then(|value| value.strip_suffix(&format!(" | gzip -dc > {quoted}\n")));
            let prefixed_gzip = command.strip_prefix("sed 's/^X//' <<").and_then(|value| {
                value.strip_suffix(&format!(" | uudecode -o - | gzip -dc > {quoted}\n"))
            });
            let raw_delimiter = text
                .or(encoded)
                .or(prefixed)
                .or(gzip)
                .or(prefixed_gzip)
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
                extract_text(reader, &mut output, &delimiter)?;
            } else {
                let prefixed = prefixed.is_some() || prefixed_gzip.is_some();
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
                let mut limited = LimitedLines::new(&mut *reader, prefixed);
                if gzip.is_some() || prefixed_gzip.is_some() {
                    let mut compressed = create_output(&destination, true)?
                        .ok_or_else(|| invalid("could not stage compressed data"))?;
                    {
                        let mut writer = BufWriter::new(&mut compressed.file);
                        sharutils_core::uudecode::decode_body(&mut limited, &header, &mut writer)?;
                        writer.flush()?;
                    }
                    compressed.file.rewind()?;
                    let mut compressed_input = BufReader::new(&mut compressed.file);
                    sharutils_core::gzip::decompress(&mut compressed_input, &mut output)?;
                    let mut trailing = [0];
                    if compressed_input.read(&mut trailing)? != 0 {
                        return Err(invalid("unexpected content after gzip member"));
                    }
                } else {
                    sharutils_core::uudecode::decode_body(&mut limited, &header, &mut output)?;
                }
                if line(reader)? != format!("{delimiter}\n") {
                    return Err(invalid("missing archive delimiter"));
                }
            }
            output.flush()?;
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
            file.commit(&destination, overwrite)?;
        }
    }
}

fn extract_part(
    reader: &mut impl BufRead,
    root: &Path,
    overwrite: bool,
    cut_mark: bool,
    marker: &str,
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

    let work = root.join(part.directory());
    let mut cleanup = NewPartDirectory {
        path: work.clone(),
        active: false,
    };
    if number == 1 {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&work)?;
        cleanup.active = true;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        writeln!(options.open(work.join("total"))?, "{total}")?;
    } else {
        let metadata = fs::symlink_metadata(&work)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(invalid("split archive directory is not a real directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(invalid("split archive directory is not private"));
            }
        }
        let total_path = work.join("total");
        require_regular_file(&total_path)?;
        let mut contents = String::new();
        File::open(total_path)?
            .take(32)
            .read_to_string(&mut contents)?;
        if contents != format!("{total}\n") {
            return Err(invalid("split archive part count does not match"));
        }
        require_regular_file(&work.join(format!("part-{:016}", number - 1)))?;
    }
    let destination = work.join(part.filename());
    let mut staged = create_output(&destination, false)?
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
    let mut trailing = [0];
    if reader.read(&mut trailing)? != 0 {
        return Err(invalid("unexpected content after split archive"));
    }
    staged.commit(&destination, false)?;
    cleanup.active = false;

    if number == total {
        let archive_path = work.join("archive");
        let mut archive = create_output(&archive_path, false)?
            .ok_or_else(|| invalid("split archive assembly file already exists"))?;
        for index in 1..=total {
            let path = work.join(format!("part-{index:016}"));
            require_regular_file(&path)?;
            io::copy(&mut File::open(path)?, &mut archive.file)?;
        }
        archive.file.rewind()?;
        extract_with_policy(&mut BufReader::new(&archive.file), root, overwrite, false)?;
        drop(archive);
        for index in 1..=total {
            fs::remove_file(work.join(format!("part-{index:016}")))?;
        }
        fs::remove_file(work.join("total"))?;
        fs::remove_dir(&work)?;
    }
    Ok(())
}

fn require_regular_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid("split archive state is not a regular file"));
    }
    Ok(())
}

struct NewPartDirectory {
    path: PathBuf,
    active: bool,
}

impl Drop for NewPartDirectory {
    fn drop(&mut self) {
        if self.active {
            match fs::remove_file(self.path.join("total")) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    eprintln!("unshar: could not remove split archive state: {error}");
                }
            }
            if let Err(error) = fs::remove_dir(&self.path) {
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

fn validate_link_target_components(root: &Path, member: &Path, target: &Path) -> io::Result<()> {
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
    let mut current = root.to_path_buf();
    for component in resolved.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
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
fn create_symlink(target: &Path, path: &Path, overwrite: bool) -> io::Result<()> {
    use std::os::unix::fs::symlink;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(invalid("output is not a regular file"));
        }
        Ok(_) if !overwrite => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && !overwrite => {
            return symlink(target, path);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = path
        .parent()
        .ok_or_else(|| invalid("invalid output path"))?;
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".unshar-{}-{sequence}", std::process::id()));
        match symlink(target, &temporary) {
            Ok(()) => {
                return match fs::rename(&temporary, path) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        if let Err(cleanup_error) = fs::remove_file(&temporary) {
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
fn create_symlink(_target: &Path, _path: &Path, _overwrite: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic link extraction is not supported on this platform",
    ))
}

fn ensure_directory(root: &Path, path: &Path) -> io::Result<()> {
    let mut current = root.to_path_buf();
    for component in path.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(invalid("output directory is not a real directory"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&current)?,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn checked_destination(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("invalid output path"))?;
    let mut current = root.to_path_buf();
    for component in parent.components() {
        current.push(component);
        let metadata = fs::symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(invalid("output directory is not a real directory"));
        }
    }
    Ok(root.join(path))
}

struct StagedFile {
    file: File,
    path: PathBuf,
}

impl StagedFile {
    fn commit(self, destination: &Path, overwrite: bool) -> io::Result<()> {
        if overwrite {
            fs::rename(&self.path, destination)?;
        } else {
            fs::hard_link(&self.path, destination)?;
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => eprintln!(
                "unshar: could not remove temporary file {}: {error}",
                self.path.display()
            ),
        }
    }
}

fn create_output(path: &Path, overwrite: bool) -> io::Result<Option<StagedFile>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(invalid("output is not a regular file"));
        }
        Ok(_) if !overwrite => return Ok(None),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = path
        .parent()
        .ok_or_else(|| invalid("invalid output path"))?;
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".unshar-{}-{sequence}", std::process::id()));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temporary) {
            Ok(file) => {
                return Ok(Some(StagedFile {
                    file,
                    path: temporary,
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
        let staged = create_output(&directory.join("file"), false)
            .unwrap()
            .unwrap();
        assert_eq!(
            staged.file.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
        drop(staged);
        fs::remove_dir(directory).unwrap();
    }
}
