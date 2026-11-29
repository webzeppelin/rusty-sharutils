#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rusty-shar-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

#[test]
fn net_headers_include_each_split_part_number() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"split header\n".repeat(4_000)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args([
            "--net-headers",
            "--archive-name=release",
            "--split-size-limit=8K",
            "--output-prefix=part",
            "file",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    let first = fs::read_to_string(dir.0.join("part.01")).unwrap();
    let second = fs::read_to_string(dir.0.join("part.02")).unwrap();
    assert!(first.starts_with("Submitted-by: "));
    assert!(first.contains("Archive-name: release/part01\n"));
    assert!(second.contains("Archive-name: release/part02\n"));
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn quiet_suppresses_nonfatal_oversized_member_warnings() {
    let dir = TestDir::new();
    fs::write(dir.0.join("large"), b"oversized\n".repeat(900)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args([
            "--quiet",
            "--whole-size-limit=8K",
            "--output-prefix=part",
            "large",
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(result.stderr.is_empty());
}

fn extract(script: &[u8], dir: &Path, overwrite: bool) {
    let mut command = Command::new("sh");
    command.current_dir(dir).stdin(Stdio::piped());
    if overwrite {
        command.args(["-s", "--", "-c"]);
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(script).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn shell_archive_restores_text_binary_and_nested_paths() {
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary extraction: uudecode is not installed");
        return;
    }
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir_all(input.join("nested")).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("nested/text file"), b"hello\n_SHAR_EOF_\n").unwrap();
    fs::write(input.join("nested/binary"), b"\0\xffbinary\nno newline").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("nested")
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(
        fs::read(output.join("nested/text file")).unwrap(),
        b"hello\n_SHAR_EOF_\n"
    );
    assert_eq!(
        fs::read(output.join("nested/binary")).unwrap(),
        b"\0\xffbinary\nno newline"
    );
}

#[test]
fn gnu_unshar_extracts_rust_archive() {
    let version = match Command::new("unshar").arg("--version").output() {
        Ok(version) => version,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping GNU compatibility: unshar is not installed");
            return;
        }
        Err(error) => panic!("cannot run unshar: {error}"),
    };
    if !String::from_utf8_lossy(&version.stdout)
        .lines()
        .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
    {
        eprintln!("skipping GNU compatibility: expected GNU sharutils 4.15.2");
        return;
    }
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file name"), b"GNU compatibility\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("file name")
        .output()
        .unwrap();
    assert!(archive.status.success());
    let archive_path = dir.0.join("archive.sh");
    fs::write(&archive_path, archive.stdout).unwrap();
    let extracted = Command::new("unshar")
        .current_dir(&output)
        .arg(&archive_path)
        .output()
        .unwrap();
    assert!(
        extracted.status.success(),
        "{}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    assert_eq!(
        fs::read(output.join("file name")).unwrap(),
        b"GNU compatibility\n"
    );
}

#[test]
fn archive_name_and_submitter_are_documented_without_changing_extraction() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"content\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args([
            "--archive-name=release",
            "-s",
            "author@example",
            "-x",
            "file",
        ])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let script = String::from_utf8(archive.stdout.clone()).unwrap();
    assert!(script.contains("# Archive-name: release\n"));
    assert!(script.contains("# Submitted-by: author@example\n"));
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"content\n");
    let unshar = PathBuf::from(env!("CARGO_BIN_EXE_shar")).with_file_name("unshar");
    if unshar.is_file() {
        fs::remove_file(output.join("file")).unwrap();
        let mut child = Command::new(unshar)
            .current_dir(&output)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&archive.stdout)
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read(output.join("file")).unwrap(), b"content\n");
    }
}

#[test]
fn archive_header_values_cannot_inject_commands() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    for args in [
        ["--archive-name", "release\n touch injected"],
        ["--submitter", "author\n touch injected"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args(args)
            .arg("file")
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(!dir.0.join("injected").exists());
    }
}

#[test]
fn archive_preserves_existing_files_unless_overwrite_requested() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"new\n").unwrap();
    fs::write(output.join("file"), b"old\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("file")
        .output()
        .unwrap();
    assert!(archive.status.success());
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"old\n");
    extract(&archive.stdout, &output, true);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"new\n");
}

#[test]
fn filename_shell_metacharacters_do_not_execute_commands() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let name = "a'$(touch injected).txt";
    fs::write(input.join(name), b"text\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg(name)
        .output()
        .unwrap();
    assert!(archive.status.success());
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join(name)).unwrap(), b"text\n");
    assert!(!output.join("injected").exists());
}

#[test]
fn rejects_parent_traversal_and_missing_inputs() {
    let dir = TestDir::new();
    for arg in ["../outside", "missing"] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .arg(arg)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn filename_starting_with_dash_is_not_a_command_option() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("-file"), b"text\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["--", "-file"])
        .output()
        .unwrap();
    assert!(archive.status.success());
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("-file")).unwrap(), b"text\n");
}

#[cfg(unix)]
#[test]
fn extraction_refuses_preexisting_symlink_directory() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    let outside = dir.0.join("outside");
    fs::create_dir_all(input.join("nested")).unwrap();
    fs::create_dir(&output).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(input.join("nested/file"), b"content\n").unwrap();
    symlink(&outside, output.join("nested")).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("nested")
        .output()
        .unwrap();
    assert!(archive.status.success());
    let mut child = Command::new("sh")
        .current_dir(&output)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&archive.stdout)
        .unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(!outside.join("file").exists());
}

#[test]
fn text_beginning_with_from_uses_mail_safe_encoding() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"From someone\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .arg("file")
        .output()
        .unwrap();
    assert!(archive.status.success());
    assert!(
        !archive
            .stdout
            .windows(b"From someone".len())
            .any(|s| s == b"From someone")
    );
}

#[test]
fn binary_option_forces_uuencoding_for_text() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"text\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-B", "file"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output
            .stdout
            .windows(b"begin 600 data\n".len())
            .any(|line| line == b"begin 600 data\n")
    );
}

#[test]
fn no_check_existing_archives_overwrite_without_c() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"new\n").unwrap();
    fs::write(output.join("file"), b"old\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-x", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"new\n");
}

#[test]
fn output_prefix_and_input_file_list_create_numbered_archive() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"text\n").unwrap();
    fs::write(dir.0.join("list"), b"file\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-q", "-I", "list", "-o", "package"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert!(
        fs::read(dir.0.join("package.01"))
            .unwrap()
            .starts_with(b"#!/bin/sh\n")
    );
}

#[test]
fn stdin_file_list_options_read_names_from_standard_input() {
    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    fs::write(dir.0.join("file name"), b"content\n").unwrap();
    for option in ["-S", "--stdin-file-list"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .arg(option)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"file name\n")
            .unwrap();
        let archive = child.wait_with_output().unwrap();
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        extract(&archive.stdout, &output, true);
        assert_eq!(fs::read(output.join("file name")).unwrap(), b"content\n");
    }
}

#[test]
fn force_prefix_options_preserve_text_when_extracted() {
    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    fs::write(dir.0.join("file"), b"plain\nFrom sender\n").unwrap();
    for option in ["-F", "--force-prefix"] {
        let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args(["-T", option, "file"])
            .output()
            .unwrap();
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        assert!(
            archive
                .stdout
                .windows(b"Xplain\nXFrom sender\n".len())
                .any(|window| window == b"Xplain\nXFrom sender\n")
        );
        extract(&archive.stdout, &output, true);
        assert_eq!(
            fs::read(output.join("file")).unwrap(),
            b"plain\nFrom sender\n"
        );
    }
}

#[test]
fn force_prefix_protects_uuencoded_records() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"\0binary\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-BF", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(
        archive
            .stdout
            .windows(b"Xbegin 600 data\n".len())
            .any(|window| window == b"Xbegin 600 data\n")
    );
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary shell extraction: uudecode is not installed");
        return;
    }
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"\0binary\n");
}

#[test]
fn force_prefix_and_no_piping_support_binary_members() {
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary extraction: uudecode is not installed");
        return;
    }

    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    fs::write(dir.0.join("file"), b"\0binary\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-BFP", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"\0binary\n");
}

#[test]
fn cut_mark_options_add_a_removable_archive_preamble() {
    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    for option in ["-c", "--cut-mark"] {
        let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args([option, "file"])
            .output()
            .unwrap();
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        let script = archive
            .stdout
            .strip_prefix(b"---- Cut Here and feed the following to sh ----\n\n")
            .unwrap();
        extract(script, &output, true);
        assert_eq!(fs::read(output.join("file")).unwrap(), b"content\n");
    }
}

#[test]
fn custom_here_delimiter_preserves_text_and_binary() {
    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    fs::write(dir.0.join("text"), b"_my'$(touch injected)_\nplain\n").unwrap();
    fs::write(dir.0.join("binary"), b"\0binary\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["--here-delimiter=my'$(touch injected)", "text", "binary"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary shell extraction: uudecode is not installed");
        return;
    }
    extract(&archive.stdout, &output, false);
    assert_eq!(
        fs::read(output.join("text")).unwrap(),
        b"_my'$(touch injected)_\nplain\n"
    );
    assert_eq!(fs::read(output.join("binary")).unwrap(), b"\0binary\n");
    assert!(!output.join("injected").exists());
}

#[test]
fn custom_here_delimiter_rejects_control_characters() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-d", "unsafe\ncommand", "file"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn gzip_option_compresses_and_shell_extracts_members() {
    for tool in ["uudecode", "gzip"] {
        if Command::new(tool).arg("--version").output().is_err() {
            eprintln!("skipping gzip shell extraction: {tool} is not installed");
            return;
        }
    }
    let dir = TestDir::new();
    let output = dir.0.join("output");
    fs::create_dir(&output).unwrap();
    let data = b"compressible content\n".repeat(4_000);
    fs::write(dir.0.join("file"), &data).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-z", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(archive.stdout.len() < data.len() / 4);
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), data);
}

#[test]
fn output_archive_inside_input_directory_is_rejected() {
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("input")).unwrap();
    fs::write(dir.0.join("input/file"), b"data\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-o", "input/output", "input"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!dir.0.join("input/output.01").exists());
}

#[cfg(unix)]
#[test]
fn output_prefix_does_not_follow_symlink_to_input() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"original\n").unwrap();
    symlink("file", dir.0.join("output.01")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-o", "output", "file"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"original\n");
}

#[test]
fn text_option_preserves_non_ascii_bytes_and_long_lines() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let mut payload = vec![b'a'; 70_000];
    payload.extend_from_slice(b"\xff\n");
    fs::write(input.join("file"), &payload).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-T", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(
        !archive
            .stdout
            .windows(b"begin 600 data".len())
            .any(|s| s == b"begin 600 data")
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), payload);
}

#[test]
fn basename_mode_accepts_absolute_inputs_and_keeps_directory_structure() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir_all(input.join("nested")).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("nested/file"), b"content\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .arg("-f")
        .arg(input.join("nested"))
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("nested/file")).unwrap(), b"content\n");
}

#[test]
fn combined_short_options_select_binary_encoding() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"text\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-qB", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(
        archive
            .stdout
            .windows(b"begin 600 data".len())
            .any(|s| s == b"begin 600 data")
    );
}

#[test]
fn vanilla_and_transmission_defense_flags_create_compatible_archive() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"plain text\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-V", "-mDP", "--no-character-count", "--no-i18n", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"plain text\n");
}

#[test]
fn generated_archive_detects_same_length_corruption() {
    if Command::new("md5sum").arg("--version").output().is_err() {
        eprintln!("skipping archive checksum test: md5sum is unavailable");
        return;
    }
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"hello\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("file")
        .output()
        .unwrap();
    assert!(archive.status.success());
    let script = String::from_utf8(archive.stdout)
        .unwrap()
        .replace("Xhello\n", "Xhullo\n");
    let mut child = Command::new("sh")
        .current_dir(&output)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success(), "corrupted archive was accepted");
}

#[test]
fn generated_archive_detects_length_change_when_md5_disabled() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"hello\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-D", "file"])
        .output()
        .unwrap();
    assert!(archive.status.success());
    let script = String::from_utf8(archive.stdout)
        .unwrap()
        .replace("Xhello\n", "Xhey\n");
    let mut child = Command::new("sh")
        .current_dir(&output)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(!child.wait_with_output().unwrap().status.success());
}

#[test]
fn disabling_checks_accepts_modified_archive_data() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("file"), b"hello\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-D", "--no-character-count", "file"])
        .output()
        .unwrap();
    assert!(archive.status.success());
    let script = String::from_utf8(archive.stdout)
        .unwrap()
        .replace("Xhello\n", "Xbye\n");
    extract(script.as_bytes(), &output, false);
    assert_eq!(fs::read(output.join("file")).unwrap(), b"bye\n");
}

#[test]
fn vanilla_rejects_binary_encoding() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"plain\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-VB", "file"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn vanilla_rejects_compression() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"plain\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-V", "--compactor=xz", "file"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn vanilla_mode_disables_per_file_integrity_checks() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"plain\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-V", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let script = String::from_utf8(archive.stdout).unwrap();
    assert!(!script.contains("sharutils-size"));
    assert!(!script.contains("sharutils-md5"));
}

#[test]
fn restores_file_modification_time_unless_disabled() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let file = input.join("file");
    fs::write(&file, b"hello\n").unwrap();
    let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    fs::File::open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("file")
        .output()
        .unwrap();
    assert!(archive.status.success());
    extract(&archive.stdout, &output, false);
    assert_eq!(
        fs::metadata(output.join("file"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
    let no_timestamp = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-m", "file"])
        .output()
        .unwrap();
    assert!(no_timestamp.status.success());
    assert!(
        !no_timestamp
            .stdout
            .windows(b"sharutils-mtime".len())
            .any(|s| s == b"sharutils-mtime")
    );
}

#[cfg(unix)]
#[test]
fn archives_relative_symlinks_without_following_them() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir_all(input.join("tree/sub")).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("tree/file"), b"content\n").unwrap();
    symlink("../file", input.join("tree/sub/link")).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .arg("tree")
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    extract(&archive.stdout, &output, false);
    assert_eq!(
        fs::read_link(output.join("tree/sub/link")).unwrap(),
        PathBuf::from("../file")
    );
    assert_eq!(
        fs::read(output.join("tree/sub/link")).unwrap(),
        b"content\n"
    );
}

#[cfg(unix)]
#[test]
fn rejects_symlink_target_that_escapes_archive_root() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    symlink("../outside", dir.0.join("link")).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .arg("link")
        .output()
        .unwrap();
    assert!(!archive.status.success());
    assert!(!archive.stderr.is_empty());
}

#[test]
fn whole_size_limit_splits_between_files_into_independent_parts() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let first = b"123456789\n".repeat(500);
    let second = b"abcdefghi\n".repeat(500);
    fs::write(input.join("a"), &first).unwrap();
    fs::write(input.join("b"), &second).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-l8", "-o", "part", "a", "b"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let part1 = fs::read(input.join("part.01")).unwrap();
    let part2 = fs::read(input.join("part.02")).unwrap();
    assert!(part1.len() <= 8192);
    assert!(part2.len() <= 8192);
    assert!(!input.join("part.03").exists());
    extract(&part2, &output, false);
    extract(&part1, &output, false);
    assert_eq!(fs::read(output.join("a")).unwrap(), first);
    assert_eq!(fs::read(output.join("b")).unwrap(), second);
}

#[test]
fn whole_size_limit_requires_output_prefix() {
    let dir = TestDir::new();
    fs::write(dir.0.join("a"), b"a\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-l8", "a"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("output"));
}

#[test]
fn split_size_limit_splits_large_files_into_bounded_ordered_parts() {
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary shell extraction: uudecode is not installed");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let payload: Vec<u8> = (0..35_000).map(|i| (i % 251) as u8).collect();
    fs::write(source.join("large"), &payload).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["-L8", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut parts = 0;
    loop {
        let path = source.join(format!("part.{:02}", parts + 1));
        if !path.exists() {
            break;
        }
        let script = fs::read(path).unwrap();
        assert!(script.len() <= 8192);
        extract(&script, &target, false);
        parts += 1;
    }
    assert!(parts > 2);
    assert_eq!(fs::read(target.join("large")).unwrap(), payload);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn split_size_limit_rejects_incompatible_or_invalid_options() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    for args in [
        vec!["-L8", "file"],
        vec!["-L7", "-o", "part", "file"],
        vec!["--split-size-limit=5M", "-o", "part", "file"],
        vec!["-l8", "-L8", "-o", "part", "file"],
        vec!["-V", "-L8", "-o", "part", "file"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!output.stderr.is_empty());
        assert!(!dir.0.join("part.01").exists());
    }
}

#[test]
fn gnu_unshar_extracts_split_file_parts() {
    let version = match Command::new("unshar").arg("--version").output() {
        Ok(version) => version,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping GNU compatibility: unshar is not installed");
            return;
        }
        Err(error) => panic!("cannot run GNU unshar: {error}"),
    };
    if !String::from_utf8_lossy(&version.stdout)
        .lines()
        .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
    {
        eprintln!("skipping GNU compatibility: expected GNU sharutils 4.15.2");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let mut state = 0x1234_5678u32;
    let payload: Vec<u8> = (0..20_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect();
    fs::write(source.join("large"), &payload).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["--cut-mark", "-z", "-F", "-L8", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut index = 1;
    while source.join(format!("part.{index:02}")).exists() {
        let extracted = Command::new("unshar")
            .current_dir(&target)
            .arg(source.join(format!("part.{index:02}")))
            .output()
            .unwrap();
        assert!(
            extracted.status.success(),
            "{}",
            String::from_utf8_lossy(&extracted.stderr)
        );
        index += 1;
    }
    assert!(index > 2);
    assert_eq!(fs::read(target.join("large")).unwrap(), payload);
}

#[test]
fn split_shell_rejects_a_missing_earlier_part_before_staging_the_last() {
    if Command::new("uudecode").arg("--version").output().is_err() {
        eprintln!("skipping binary shell extraction: uudecode is not installed");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("large"), vec![b'a'; 20_000]).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["-L8", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let mut parts = Vec::new();
    let mut index = 1;
    while source.join(format!("part.{index:02}")).exists() {
        parts.push(source.join(format!("part.{index:02}")));
        index += 1;
    }
    assert!(parts.len() > 2);
    for path in &parts[..parts.len() - 1] {
        assert!(
            Command::new("sh")
                .current_dir(&target)
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }
    let work = fs::read_dir(&target)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(work.join("part-0000000000000001")).unwrap();
    let result = Command::new("sh")
        .current_dir(&target)
        .arg(parts.last().unwrap())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!work.join(format!("part-{:016}", parts.len())).exists());
    assert!(!target.join("large").exists());
}

#[test]
fn whole_size_limit_keeps_oversized_file_intact() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let payload = b"a\n".repeat(9000);
    fs::write(input.join("large"), &payload).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["--whole-size-limit=8K", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("does not fit"));
    let part = fs::read(input.join("part.01")).unwrap();
    assert!(part.len() > 8192);
    assert!(!input.join("part.02").exists());
    extract(&part, &output, false);
    assert_eq!(fs::read(output.join("large")).unwrap(), payload);
}

#[test]
fn split_directory_parts_restore_in_any_order() {
    let dir = TestDir::new();
    let input = dir.0.join("input");
    let output = dir.0.join("output");
    fs::create_dir_all(input.join("tree")).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(input.join("tree/a"), b"123456789\n".repeat(500)).unwrap();
    fs::write(input.join("tree/b"), b"abcdefghi\n".repeat(500)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&input)
        .args(["-l8", "-o", "part", "tree"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let first = fs::read(input.join("part.01")).unwrap();
    let second = fs::read(input.join("part.02")).unwrap();
    assert!(first.len() <= 8192 && second.len() <= 8192);
    extract(&second, &output, false);
    extract(&first, &output, false);
    assert_eq!(
        fs::read(output.join("tree/a")).unwrap(),
        b"123456789\n".repeat(500)
    );
    assert_eq!(
        fs::read(output.join("tree/b")).unwrap(),
        b"abcdefghi\n".repeat(500)
    );
}

#[test]
fn whole_size_limit_enforces_documented_range() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    for (limit, succeeds) in [("7", false), ("8", true), ("4M", true), ("5M", false)] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .arg(format!("--whole-size-limit={limit}"))
            .args(["-o", &format!("part{limit}"), "file"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            succeeds,
            "limit {limit}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn gnu_unshar_extracts_whole_file_parts_out_of_order() {
    let version = match Command::new("unshar").arg("--version").output() {
        Ok(version) => version,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping GNU compatibility: unshar is not installed");
            return;
        }
        Err(error) => panic!("cannot run GNU unshar: {error}"),
    };
    if !String::from_utf8_lossy(&version.stdout)
        .lines()
        .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
    {
        eprintln!("skipping GNU compatibility: expected GNU sharutils 4.15.2");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("a"), b"123456789\n".repeat(500)).unwrap();
    fs::write(source.join("b"), b"abcdefghi\n".repeat(500)).unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["-l8", "-o", "part", "a", "b"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let result = Command::new("unshar")
        .current_dir(&target)
        .arg(source.join("part.02"))
        .arg(source.join("part.01"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read(target.join("a")).unwrap(),
        b"123456789\n".repeat(500)
    );
    assert_eq!(
        fs::read(target.join("b")).unwrap(),
        b"abcdefghi\n".repeat(500)
    );
}

#[test]
fn bzip2_and_xz_compactors_create_shell_extractable_archives() {
    for tool in ["uudecode", "bzip2", "xz"] {
        if Command::new(tool).arg("--version").output().is_err() {
            eprintln!("skipping compressed extraction: {tool} is not installed");
            return;
        }
    }

    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let content = b"compressed member\n".repeat(400);
    fs::write(source.join("file"), &content).unwrap();

    for compactor in ["bzip2", "xz"] {
        let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&source)
            .args(["--compactor", compactor, "file"])
            .output()
            .unwrap();
        assert!(
            archive.status.success(),
            "{compactor}: {}",
            String::from_utf8_lossy(&archive.stderr)
        );
        extract(&archive.stdout, &target, false);
        assert_eq!(fs::read(target.join("file")).unwrap(), content);
        fs::remove_file(target.join("file")).unwrap();
    }
}

#[test]
fn intermix_type_applies_encoding_and_compression_options_to_following_files() {
    for tool in ["uudecode", "xz"] {
        if Command::new(tool).arg("--version").output().is_err() {
            eprintln!("skipping per-file compression test: {tool} is not installed");
            return;
        }
    }

    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("binary"), b"\0\xffbinary").unwrap();
    fs::write(source.join("text"), b"plain text\n").unwrap();

    for option in ["-p", "--intermix-type"] {
        let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&source)
            .args([
                option,
                "-B",
                "--compactor=xz",
                "binary",
                "-T",
                "--compactor=none",
                "text",
            ])
            .output()
            .unwrap();
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        extract(&archive.stdout, &target, false);
        assert_eq!(fs::read(target.join("binary")).unwrap(), b"\0\xffbinary");
        assert_eq!(fs::read(target.join("text")).unwrap(), b"plain text\n");
        fs::remove_file(target.join("binary")).unwrap();
        fs::remove_file(target.join("text")).unwrap();
    }
}

#[test]
fn output_prefix_formats_the_part_number() {
    for tool in ["uudecode", "xz"] {
        if Command::new(tool).arg("--version").output().is_err() {
            eprintln!("skipping compressed split test: {tool} is not installed");
            return;
        }
    }

    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let mut state = 0x1234_5678u32;
    let first: Vec<_> = (0..6000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    let second: Vec<_> = first.iter().map(|byte| !*byte).collect();
    fs::write(source.join("first"), &first).unwrap();
    fs::write(source.join("second"), &second).unwrap();

    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args([
            "-B",
            "-l8K",
            "-o",
            "part-%02d",
            "--compactor=xz",
            "first",
            "second",
        ])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(source.join("part-02").exists());
    for number in ["01", "02"] {
        let archive = fs::read(source.join(format!("part-{number}"))).unwrap();
        extract(&archive, &target, false);
    }
    assert_eq!(fs::read(target.join("first")).unwrap(), first);
    assert_eq!(fs::read(target.join("second")).unwrap(), second);
}

#[test]
fn malformed_output_prefix_formats_are_rejected_before_output_creation() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    for prefix in ["bad-%s", "bad-%d-%d", "bad-%999d"] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args(["-o", prefix, "file"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}

#[test]
fn compressed_archives_support_no_piping() {
    for tool in ["uudecode", "xz"] {
        if Command::new(tool).arg("--version").output().is_err() {
            eprintln!("skipping no-piping compression test: {tool} is not installed");
            return;
        }
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let content = b"no-piping compressed member\n".repeat(200);
    fs::write(source.join("file"), &content).unwrap();
    for options in [["-P", "--compactor=xz"], ["-FP", "--compactor=xz"]] {
        let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&source)
            .args(options)
            .arg("file")
            .output()
            .unwrap();
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        extract(&archive.stdout, &target, false);
        assert_eq!(fs::read(target.join("file")).unwrap(), content);
        fs::remove_file(target.join("file")).unwrap();
    }
}

#[test]
fn net_headers_require_an_archive_name_and_include_part_number() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();

    let missing_name = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["--net-headers", "file"])
        .output()
        .unwrap();
    assert!(!missing_name.status.success());
    assert!(missing_name.stdout.is_empty());

    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args([
            "--net-headers",
            "--archive-name",
            "release",
            "--submitter",
            "author@example",
            "file",
        ])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert!(
        archive.stdout.starts_with(
            b"Submitted-by: author@example\nArchive-name: release/part01\n\n#!/bin/sh\n"
        )
    );
}

#[test]
fn query_user_prompts_on_a_terminal_and_leaves_existing_files_on_refusal() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipping interactive overwrite test: script is not installed");
        return;
    }

    let dir = TestDir::new();
    let source = dir.0.join("source");
    let output = dir.0.join("output");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(source.join("file"), b"new\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["--query-user", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    fs::write(output.join("archive.sh"), archive.stdout).unwrap();

    for (answer, expected) in [(b"y\n".as_slice(), b"new\n".as_slice()), (b"n\n", b"old\n")] {
        fs::write(output.join("file"), b"old\n").unwrap();
        let mut child = Command::new("script")
            .current_dir(&output)
            .args([
                "--quiet",
                "--return",
                "--command",
                "sh archive.sh",
                "/dev/null",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(answer).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read(output.join("file")).unwrap(), expected);
    }
}

#[test]
fn query_user_without_a_terminal_fails_without_overwriting() {
    let dir = TestDir::new();
    let source = dir.0.join("source");
    let output = dir.0.join("output");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(source.join("file"), b"new\n").unwrap();
    fs::write(output.join("file"), b"old\n").unwrap();
    let archive = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&source)
        .args(["-X", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    fs::write(output.join("archive.sh"), archive.stdout).unwrap();

    let result = Command::new("sh")
        .current_dir(&output)
        .arg("archive.sh")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(output.join("file")).unwrap(), b"old\n");
}

#[test]
fn query_user_is_incompatible_with_vanilla_operation() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .args(["-V", "-X", "file"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("query-user"));
}

#[test]
fn version_modes_help_aliases_and_text_domain_output_work() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"content\n").unwrap();

    for (args, expected) in [
        (vec!["--version"], "0.1.0"),
        (vec!["--version=c"], "Copyright"),
        (vec!["--version=n"], "GNU General Public License"),
        (vec!["-vc"], "Copyright"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
    }

    let invalid_version = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .arg("--version=")
        .output()
        .unwrap();
    assert!(!invalid_version.status.success());
    assert!(String::from_utf8_lossy(&invalid_version.stderr).contains("version mode"));

    for option in ["--help", "--more-help", "-!"] {
        let output = Command::new(env!("CARGO_BIN_EXE_shar"))
            .current_dir(&dir.0)
            .arg(option)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: shar"));
    }

    let domain = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .arg("--print-text-domain-dir")
        .output()
        .unwrap();
    assert!(domain.status.success());
    assert_eq!(domain.stdout, b"/usr/share/locale\n");
}

#[test]
fn preset_files_apply_in_order_and_command_line_options_override_them() {
    let dir = TestDir::new();
    let home = dir.0.join("home");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join(".sharrc"),
        "[SHAR]\nnet-headers\narchive-name=home\nsubmitter=home@example\n",
    )
    .unwrap();
    let first = dir.0.join("first.rc");
    let second = dir.0.join("second.rc");
    fs::write(&first, "[SHAR]\narchive-name=first\n").unwrap();
    fs::write(&second, "[SHAR]\narchive-name=second\n").unwrap();
    fs::write(dir.0.join("file"), b"content\n").unwrap();

    let loaded = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .args(["-r"])
        .arg(&first)
        .args(["--load-opts"])
        .arg(&second)
        .arg("file")
        .output()
        .unwrap();
    assert!(
        loaded.status.success(),
        "{}",
        String::from_utf8_lossy(&loaded.stderr)
    );
    assert!(String::from_utf8_lossy(&loaded.stdout).contains("Archive-name: second/part01"));
    assert!(String::from_utf8_lossy(&loaded.stdout).contains("Submitted-by: home@example"));

    let overridden = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .arg("--archive-name=command-line")
        .arg("file")
        .output()
        .unwrap();
    assert!(
        overridden.status.success(),
        "{}",
        String::from_utf8_lossy(&overridden.stderr)
    );
    assert!(
        String::from_utf8_lossy(&overridden.stdout).contains("Archive-name: command-line/part01")
    );
}

#[test]
fn no_load_opts_disables_home_presets_and_preset_errors_name_the_source() {
    let dir = TestDir::new();
    let home = dir.0.join("home");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join(".sharrc"),
        "[SHAR]\nnet-headers\narchive-name=from-home\n",
    )
    .unwrap();
    fs::write(dir.0.join("file"), b"content\n").unwrap();

    let disabled = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .args(["--no-load-opts", "file"])
        .output()
        .unwrap();
    assert!(disabled.status.success());
    assert!(!String::from_utf8_lossy(&disabled.stdout).contains("Archive-name:"));

    let invalid = dir.0.join("invalid.rc");
    fs::write(&invalid, "[SHAR]\nunknown-option\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .arg("--load-opts")
        .arg(&invalid)
        .arg("file")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains(invalid.to_str().unwrap()));
    assert!(error.contains("unknown-option"));
}

#[test]
fn save_opts_writes_effective_settings_and_default_home_path() {
    let dir = TestDir::new();
    let home = dir.0.join("home");
    fs::create_dir(&home).unwrap();
    let output = dir.0.join("saved.rc");

    let saved = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .args(["-R"])
        .arg(&output)
        .args([
            "--net-headers",
            "--archive-name=stored",
            "--submitter=author@example",
        ])
        .output()
        .unwrap();
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let contents = fs::read_to_string(&output).unwrap();
    assert!(contents.contains("net-headers"));
    assert!(contents.contains("archive-name=stored"));
    fs::write(dir.0.join("file"), b"content\n").unwrap();
    let reloaded = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .arg("--load-opts")
        .arg(&output)
        .arg("file")
        .output()
        .unwrap();
    assert!(
        reloaded.status.success(),
        "{}",
        String::from_utf8_lossy(&reloaded.stderr)
    );
    assert!(String::from_utf8_lossy(&reloaded.stdout).contains("Archive-name: stored/part01"));

    let default_saved = Command::new(env!("CARGO_BIN_EXE_shar"))
        .current_dir(&dir.0)
        .env("HOME", &home)
        .args(["-R", "--archive-name=default"])
        .output()
        .unwrap();
    assert!(default_saved.status.success());
    assert!(home.join(".sharrc").is_file());
}
