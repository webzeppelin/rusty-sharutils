use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sharutils-uuencode-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run_with_stdin(program: &OsStr, args: &[OsString], input: &[u8]) -> Output {
    run_with_stdin_in_dir(program, args, input, None)
}

fn run_with_stdin_in_dir(
    program: &OsStr,
    args: &[OsString],
    input: &[u8],
    current_dir: Option<&Path>,
) -> Output {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(current_dir.unwrap_or_else(|| Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    wait(child)
}

fn wait(child: Child) -> Output {
    child.wait_with_output().unwrap()
}

fn rust_uuencode(args: &[OsString], input: &[u8]) -> Output {
    run_with_stdin(OsStr::new(env!("CARGO_BIN_EXE_uuencode")), args, input)
}

fn require_gnu_tools() -> bool {
    for program in ["uuencode", "uudecode"] {
        match Command::new(program).arg("--version").output() {
            Ok(output) if output.status.success() => {
                let version = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if !is_sharutils_4_15_2(&version) {
                    eprintln!(
                        "skipping GNU compatibility cases: expected GNU sharutils 4.15.2 for {program}, got {version:?}"
                    );
                    return false;
                }
            }
            Ok(output) => panic!(
                "GNU {program} --version failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipping GNU compatibility cases: {program} is not installed");
                return false;
            }
            Err(error) => panic!("could not launch GNU {program}: {error}"),
        }
    }
    true
}

fn is_sharutils_4_15_2(version: &str) -> bool {
    version.lines().any(|line| {
        line.contains("(GNU sharutils)") && line.split_whitespace().last() == Some("4.15.2")
    })
}

#[test]
fn recognizes_only_the_expected_gnu_sharutils_version() {
    assert!(is_sharutils_4_15_2("uuencode (GNU sharutils) 4.15.2\n"));
    assert!(!is_sharutils_4_15_2("uuencode (GNU sharutils) 4.15.3\n"));
    assert!(!is_sharutils_4_15_2("uuencode (BSD) 4.15.2\n"));
}

fn assert_gnu_decodes_rust_encoded_filename(use_base64: bool) {
    if !require_gnu_tools() {
        return;
    }

    let dir = TestDir::new();
    let input_path = dir.path().join("input.bin");
    let output_name = OsString::from("file name.bin");
    let data = b"filename compatibility payload";
    fs::write(&input_path, data).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&input_path, fs::Permissions::from_mode(0o644)).unwrap();
    }

    let mut args = Vec::new();
    if use_base64 {
        args.push(OsString::from("--base64"));
    }
    args.extend([
        OsString::from("--encode-file-name"),
        input_path.as_os_str().to_os_string(),
        output_name.clone(),
    ]);
    let encoded = Command::new(env!("CARGO_BIN_EXE_uuencode"))
        .args(args)
        .output()
        .unwrap();
    assert!(encoded.status.success());

    let decoded_dir = dir.path().join("decoded");
    fs::create_dir(&decoded_dir).unwrap();
    let decoded = run_with_stdin_in_dir(
        OsStr::new("uudecode"),
        &[],
        &encoded.stdout,
        Some(&decoded_dir),
    );
    assert!(
        decoded.status.success(),
        "GNU uudecode rejected Rust encoded filename output: {}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    assert_eq!(fs::read(decoded_dir.join(output_name)).unwrap(), data);
}

#[test]
fn encodes_stdin_as_classic_uuencode() {
    let output = rust_uuencode(&[OsString::from("cat")], b"Cat");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"begin 644 cat\n#0V%T\n`\nend\n");
}

#[test]
fn config_option_notices_do_not_pollute_encoded_stdout() {
    let output = rust_uuencode(
        &[OsString::from("--save-opts=ignored"), OsString::from("cat")],
        b"Cat",
    );

    assert!(output.status.success());
    assert_eq!(output.stdout, b"begin 644 cat\n#0V%T\n`\nend\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Would save current options"));
}

#[test]
fn encodes_stdin_as_base64_with_an_encoded_filename() {
    let output = rust_uuencode(
        &[
            OsString::from("--base64"),
            OsString::from("--encode-file-name"),
            OsString::from("file name.bin"),
        ],
        b"A",
    );

    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"begin-base64-encoded 644 ZmlsZSBuYW1lLmJpbg==\nQQ==\n====\n"
    );
}

#[test]
fn encodes_file_with_its_mode_and_output_filename() {
    let dir = TestDir::new();
    let input_path = dir.path().join("input.bin");
    fs::write(&input_path, [0, 1, 2, 255]).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&input_path, fs::Permissions::from_mode(0o640)).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_uuencode"))
        .arg(&input_path)
        .arg("output.bin")
        .output()
        .unwrap();

    assert!(output.status.success());
    #[cfg(unix)]
    assert!(output.stdout.starts_with(b"begin 640 output.bin\n"));
    #[cfg(not(unix))]
    assert!(output.stdout.starts_with(b"begin 644 output.bin\n"));
    assert!(output.stdout.ends_with(b"`\nend\n"));
}

#[test]
fn output_matches_gnu_sharutils_for_binary_boundaries() {
    if !require_gnu_tools() {
        return;
    }

    let dir = TestDir::new();
    let input_path = dir.path().join("input.bin");
    let output_name = OsString::from("file name.bin");
    let mut cases = vec![
        Vec::new(),
        vec![0x41],
        vec![0x41, 0x42],
        vec![0x41, 0x42, 0x43],
        vec![b'x'; 44],
        vec![b'x'; 45],
        vec![b'x'; 46],
        (0..=255).collect(),
    ];
    cases.push((0..1024).map(|i| (i * 37 + 11) as u8).collect());

    for (case_index, data) in cases.into_iter().enumerate() {
        fs::write(&input_path, &data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&input_path, fs::Permissions::from_mode(0o644)).unwrap();
        }

        for (variant_index, (rust_options, gnu_options)) in [
            (Vec::<&str>::new(), Vec::<&str>::new()),
            (vec!["--base64"], vec!["-m"]),
        ]
        .into_iter()
        .enumerate()
        {
            let rust_args = rust_options
                .iter()
                .map(OsString::from)
                .chain([input_path.as_os_str().to_os_string(), output_name.clone()])
                .collect::<Vec<_>>();
            let gnu_args = gnu_options
                .iter()
                .map(OsString::from)
                .chain([input_path.as_os_str().to_os_string(), output_name.clone()])
                .collect::<Vec<_>>();
            let rust_output = Command::new(env!("CARGO_BIN_EXE_uuencode"))
                .args(rust_args)
                .output()
                .unwrap();
            let gnu_output = Command::new("uuencode").args(gnu_args).output().unwrap();

            assert!(rust_output.status.success());
            assert!(gnu_output.status.success());
            assert_eq!(
                rust_output.stdout,
                gnu_output.stdout,
                "input length {}, options {:?}",
                data.len(),
                rust_options
            );
            for (producer, encoded) in [("rust", &rust_output.stdout), ("gnu", &gnu_output.stdout)]
            {
                let decoded_dir = dir
                    .path()
                    .join(format!("decoded-{case_index}-{variant_index}-{producer}"));
                fs::create_dir(&decoded_dir).unwrap();
                let decoded =
                    run_with_stdin_in_dir(OsStr::new("uudecode"), &[], encoded, Some(&decoded_dir));
                assert!(
                    decoded.status.success(),
                    "GNU uudecode rejected {producer} output, input length {}, options {:?}: {}",
                    data.len(),
                    rust_options,
                    String::from_utf8_lossy(&decoded.stderr)
                );
                assert_eq!(fs::read(decoded_dir.join(&output_name)).unwrap(), data);
            }
        }
    }
}

#[test]
fn classic_encoded_filename_is_accepted_by_gnu() {
    assert_gnu_decodes_rust_encoded_filename(false);
}

#[test]
fn base64_encoded_filename_is_accepted_by_gnu() {
    assert_gnu_decodes_rust_encoded_filename(true);
}
