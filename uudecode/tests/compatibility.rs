use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sharutils-uudecode-{}-{id}", std::process::id()));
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

fn run_with_stdin(
    program: &OsStr,
    args: &[OsString],
    input: &[u8],
    current_dir: Option<&Path>,
) -> Output {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = current_dir {
        command.current_dir(path);
    }

    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn rust_uudecode(args: &[OsString], input: &[u8], current_dir: Option<&Path>) -> Output {
    run_with_stdin(
        OsStr::new(env!("CARGO_BIN_EXE_uudecode")),
        args,
        input,
        current_dir,
    )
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
    assert!(is_sharutils_4_15_2("uudecode (GNU sharutils) 4.15.2\n"));
    assert!(!is_sharutils_4_15_2("uudecode (GNU sharutils) 4.15.3\n"));
    assert!(!is_sharutils_4_15_2("uudecode (BSD) 4.15.2\n"));
}

fn gnu_uuencode(data: &[u8], use_base64: bool, output_name: &str) -> Vec<u8> {
    let mut args = Vec::new();
    if use_base64 {
        args.push(OsString::from("-m"));
    }
    args.push(OsString::from(output_name));
    let output = run_with_stdin(OsStr::new("uuencode"), &args, data, None);
    assert!(output.status.success());
    output.stdout
}

fn rust_uuencode(data: &[u8], use_base64: bool, output_name: &str) -> Vec<u8> {
    let mut output = Vec::new();
    sharutils_core::write_uuencode_header(&mut output, 0o644, output_name, use_base64, false)
        .unwrap();
    let mut input = data;
    sharutils_core::encode(&mut input, &mut output, use_base64).unwrap();
    sharutils_core::write_uuencode_trailer(&mut output, use_base64).unwrap();
    output
}

#[test]
fn decodes_classic_stdin_to_the_requested_file() {
    let dir = TestDir::new();
    let output_path = dir.path().join("decoded.bin");
    let encoded = b"begin 644 payload.bin\n#0V%T\n`\nend\n";
    let args = vec![OsString::from("-o"), output_path.as_os_str().to_os_string()];

    let output = rust_uudecode(&args, encoded, None);

    assert!(output.status.success());
    assert!(
        output_path.exists(),
        "uudecode did not create its requested output; stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(fs::read(output_path).unwrap(), b"Cat");
}

#[test]
fn decodes_explicit_stdin_marker_to_header_filename() {
    let dir = TestDir::new();
    let encoded = b"begin 640 explicit.bin\n#0V%T\n`\nend\n";

    let output = rust_uudecode(&[OsString::from("-")], encoded, Some(dir.path()));

    assert!(output.status.success());
    assert_eq!(fs::read(dir.path().join("explicit.bin")).unwrap(), b"Cat");
}

#[test]
fn decodes_base64_file_input_to_stdout() {
    let dir = TestDir::new();
    let input_path = dir.path().join("encoded.txt");
    fs::write(&input_path, b"begin-base64 644 payload.bin\nQ2F0\n====\n").unwrap();

    for destination in ["-", "/dev/stdout"] {
        let output = Command::new(env!("CARGO_BIN_EXE_uudecode"))
            .arg(format!("--output-file={destination}"))
            .arg(&input_path)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "uudecode failed for {destination}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.stdout, b"Cat",
            "unexpected decoded stdout for {destination}"
        );
    }
}

#[test]
fn config_option_notices_do_not_pollute_decoded_stdout() {
    let dir = TestDir::new();
    let input_path = dir.path().join("encoded.txt");
    fs::write(&input_path, b"begin-base64 644 payload.bin\nQ2F0\n====\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_uudecode"))
        .args(["--output-file=-", "--save-opts=ignored"])
        .arg(&input_path)
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout, b"Cat");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Would save current options"));
}

#[test]
fn decodes_multiple_gnu_files_and_preserves_non_executable_mode_bits() {
    if !require_gnu_tools() {
        return;
    }

    let dir = TestDir::new();
    let first_input = dir.path().join("first.source");
    let second_input = dir.path().join("second.source");
    fs::write(&first_input, b"first").unwrap();
    fs::write(&second_input, b"second").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&first_input, fs::Permissions::from_mode(0o640)).unwrap();
        fs::set_permissions(&second_input, fs::Permissions::from_mode(0o640)).unwrap();
    }

    let first_encoded = Command::new("uuencode")
        .arg(&first_input)
        .arg("first.bin")
        .output()
        .unwrap();
    let second_encoded = Command::new("uuencode")
        .arg("-e")
        .arg(&second_input)
        .arg("second file.bin")
        .output()
        .unwrap();
    assert!(first_encoded.status.success());
    assert!(second_encoded.status.success());

    let first_path = dir.path().join("first.uu");
    let second_path = dir.path().join("second.uu");
    fs::write(&first_path, first_encoded.stdout).unwrap();
    fs::write(&second_path, second_encoded.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_uudecode"))
        .args([&first_path, &second_path])
        .current_dir(dir.path())
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(
        dir.path().join("first.bin").exists(),
        "uudecode did not create output files; stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        fs::read(dir.path().join("first.bin")).unwrap() == b"first",
        "first decoded file had incorrect contents"
    );
    assert!(
        fs::read(dir.path().join("second file.bin")).unwrap() == b"second",
        "second decoded file had incorrect contents"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join("first.bin"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o640);
    }
}

#[test]
fn decodes_gnu_streams_and_accepts_rust_streams() {
    if !require_gnu_tools() {
        return;
    }

    let dir = TestDir::new();
    let output_path = dir.path().join("decoded.bin");
    let gnu_decode_dir = dir.path().join("gnu-output");
    fs::create_dir(&gnu_decode_dir).unwrap();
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

    for data in cases {
        for use_base64 in [false, true] {
            let gnu_encoded = gnu_uuencode(&data, use_base64, "decoded.bin");
            let output = rust_uudecode(
                &[
                    OsString::from("--output-file"),
                    output_path.as_os_str().to_os_string(),
                ],
                &gnu_encoded,
                None,
            );
            assert!(output.status.success());
            assert!(
                output_path.exists(),
                "uudecode did not write output for input length {}",
                data.len()
            );
            assert!(
                fs::read(&output_path).unwrap() == data,
                "decoded output differs for input length {}",
                data.len()
            );

            let rust_encoded = rust_uuencode(&data, use_base64, "decoded.bin");
            let gnu_decoded = run_with_stdin(
                OsStr::new("uudecode"),
                &[],
                &rust_encoded,
                Some(&gnu_decode_dir),
            );
            assert!(gnu_decoded.status.success());
            assert!(
                gnu_decode_dir.join("decoded.bin").exists(),
                "GNU uudecode did not create output for input length {}",
                data.len()
            );
            assert!(
                fs::read(gnu_decode_dir.join("decoded.bin")).unwrap() == data,
                "GNU decoded output differs for input length {}",
                data.len()
            );
            fs::remove_file(gnu_decode_dir.join("decoded.bin")).unwrap();
        }
    }
}

#[test]
fn rust_and_gnu_decoders_produce_matching_stdout() {
    if !require_gnu_tools() {
        return;
    }

    let data: Vec<u8> = (0..=255).collect();
    let args = [OsString::from("--output-file=-")];

    for use_base64 in [false, true] {
        let format = if use_base64 { "Base64" } else { "classic" };
        let streams = [
            ("GNU", gnu_uuencode(&data, use_base64, "decoded.bin")),
            ("Rust", rust_uuencode(&data, use_base64, "decoded.bin")),
        ];

        for (producer, encoded) in streams {
            let rust_decoded = rust_uudecode(&args, &encoded, None);
            let gnu_decoded = run_with_stdin(OsStr::new("uudecode"), &args, &encoded, None);

            assert!(
                rust_decoded.status.success(),
                "Rust uudecode failed on {producer} {format} input: {}",
                String::from_utf8_lossy(&rust_decoded.stderr)
            );
            assert!(
                gnu_decoded.status.success(),
                "GNU uudecode failed on {producer} {format} input: {}",
                String::from_utf8_lossy(&gnu_decoded.stderr)
            );
            assert_eq!(
                rust_decoded.stdout, data,
                "Rust uudecode stdout differed for {producer} {format} input"
            );
            assert_eq!(
                gnu_decoded.stdout, data,
                "GNU uudecode stdout differed for {producer} {format} input"
            );
            assert_eq!(
                rust_decoded.stdout, gnu_decoded.stdout,
                "uudecode stdout differed for {producer} {format} input"
            );
        }
    }
}
