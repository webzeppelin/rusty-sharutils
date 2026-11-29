use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rusty-unshar-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run_archive(dir: &TestDir, archive: &str, options: &[&str]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .current_dir(&dir.0)
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(archive.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn archive(name: &str, body: &str) -> String {
    format!(
        "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
         if [ -L './{name}' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
         if [ ! -e './{name}' ] || [ \"${{1-}}\" = -c ]; then\n\
         sed 's/^X//' > './{name}' <<'SHAR_EOF'\n{body}SHAR_EOF\n\
         chmod 644 './{name}'\nfi\nexit 0\n"
    )
}

#[test]
fn extracts_rust_archive_without_executing_shell() {
    let dir = TestDir::new();
    let output = run_archive(&dir, &archive("file", "Xhello\nXworld\n"), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"hello\nworld\n");
}

#[test]
fn extracts_archive_with_cut_mark_without_executing_shell() {
    let dir = TestDir::new();
    let input = format!(
        "---- Cut Here and feed the following to sh ----\n\n{}",
        archive("file", "Xhello\n")
    );
    let output = run_archive(&dir, &input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"hello\n");
}

#[test]
fn extracts_archive_with_custom_quoted_delimiter() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './file' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './file' ] || [ \"${1-}\" = -c ]; then\n\
        sed 's/^X//' > './file' <<'_my'\\''end_'\nXhello\n_my'end_\n\
        chmod 644 './file'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"hello\n");
}

#[test]
fn extracts_long_non_utf8_text_records() {
    let dir = TestDir::new();
    let mut input = archive("file", "Xplaceholder\n").into_bytes();
    let replacement = [vec![b'X'], vec![b'a'; 70_000], vec![0xff, b'\n']].concat();
    let start = input
        .windows(b"Xplaceholder\n".len())
        .position(|s| s == b"Xplaceholder\n")
        .unwrap();
    input.splice(start..start + b"Xplaceholder\n".len(), replacement);
    let mut child = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .current_dir(&dir.0)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut expected = vec![b'a'; 70_000];
    expected.extend_from_slice(&[0xff, b'\n']);
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), expected);
}

#[test]
fn preserves_existing_file_unless_overwrite_requested() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"old").unwrap();
    let input = archive("file", "Xnew\n");
    let output = run_archive(&dir, &input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"old");
    let output = run_archive(&dir, &input, &["-c"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"new\n");
}

#[test]
fn combined_short_options_overwrite_in_attached_directory() {
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("dest")).unwrap();
    fs::write(dir.0.join("dest/file"), b"old").unwrap();
    let output = run_archive(&dir, &archive("file", "Xnew\n"), &["-cddest"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("dest/file")).unwrap(), b"new\n");
}

#[test]
fn archive_overwrite_marker_does_not_override_safe_default() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"old").unwrap();
    let input = archive("file", "Xnew\n").replacen("set -e\n", "set -e\nset -- -c\n", 1);
    let output = run_archive(&dir, &input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"old");
    let output = run_archive(&dir, &input, &["-c"]);
    assert!(output.status.success());
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"new\n");
}

#[test]
fn malformed_overwrite_does_not_destroy_existing_file() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"original").unwrap();
    let output = run_archive(&dir, &archive("file", "not a valid record\n"), &["-c"]);
    assert!(!output.status.success());
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"original");
    let entries: Vec<_> = fs::read_dir(&dir.0).unwrap().collect();
    assert_eq!(entries.len(), 1);
}

#[test]
fn detects_checksum_corruption_without_replacing_existing_file() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"original").unwrap();
    let digest = "b1946ac92492d2347c6235b4d2611184";
    let check = format!(
        "# sharutils-md5 {digest}\n\
         if command -v md5sum >/dev/null 2>&1; then shar_md5=$(md5sum < './file') || exit 1; \
         test \"${{shar_md5%% *}}\" = {digest} || {{ echo 'digest verification failed' >&2; exit 1; }}; fi\n"
    );
    let input = archive("file", "Xhullo\n").replace("chmod 644", &(check + "chmod 644"));
    let output = run_archive(&dir, &input, &["-c"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("digest"));
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"original");
}

#[test]
fn detects_size_corruption_without_replacing_existing_file() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"original").unwrap();
    let check = "# sharutils-size 6\n\
        test \"$(wc -c < './file')\" -eq 6 || { echo 'size verification failed' >&2; exit 1; }\n";
    let input = archive("file", "Xhey\n").replace("chmod 644", &(check.to_string() + "chmod 644"));
    let output = run_archive(&dir, &input, &["-c"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("size"));
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"original");
}

#[test]
fn rejects_traversal_and_arbitrary_shell_commands() {
    let dir = TestDir::new();
    let output = run_archive(&dir, &archive("../escape", "Xdata\n"), &[]);
    assert!(!output.status.success());
    let malicious =
        "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\ntouch injected\nexit 0\n";
    let output = run_archive(&dir, malicious, &[]);
    assert!(!output.status.success());
    assert!(!dir.0.join("injected").exists());
}

#[test]
fn extracts_classic_uuencoded_members() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './file' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './file' ] || [ \"${1-}\" = -c ]; then\n\
        uudecode -o './file' <<'SHAR_EOF'\nbegin 600 data\n#0V%T\n`\nend\nSHAR_EOF\n\
        chmod 644 './file'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"Cat");
}

#[test]
fn extracts_force_prefixed_uuencoded_members_without_executing_shell() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './file' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './file' ] || [ \"${1-}\" = -c ]; then\n\
        sed 's/^X//' <<'SHAR_EOF' | uudecode -o './file'\nXbegin 600 data\nX#0V%T\nX`\nXend\nSHAR_EOF\n\
        chmod 644 './file'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"Cat");
}

#[test]
fn rejects_uuencoded_record_missing_forced_prefix_without_overwriting() {
    let dir = TestDir::new();
    fs::write(dir.0.join("file"), b"original").unwrap();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './file' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './file' ] || [ \"${1-}\" = -c ]; then\n\
        sed 's/^X//' <<'SHAR_EOF' | uudecode -o './file'\nXbegin 600 data\nQ#0V%T\nX`\nXend\nSHAR_EOF\n\
        chmod 644 './file'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &["-c"]);
    assert!(!output.status.success());
    assert_eq!(fs::read(dir.0.join("file")).unwrap(), b"original");
}

#[test]
fn extracts_quoted_names_in_nested_directories() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './nested' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        mkdir -p './nested'\n\
        if [ -L './nested/a'\\''b' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './nested/a'\\''b' ] || [ \"${1-}\" = -c ]; then\n\
        sed 's/^X//' > './nested/a'\\''b' <<'SHAR_EOF'\nXdata\nSHAR_EOF\n\
        chmod 644 './nested/a'\\''b'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("nested/a'b")).unwrap(), b"data\n");
}

#[cfg(unix)]
#[test]
fn rejects_symlink_in_output_path() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("outside")).unwrap();
    symlink("outside", dir.0.join("link")).unwrap();
    let output = run_archive(&dir, &archive("link/file", "Xdata\n"), &[]);
    assert!(!output.status.success());
    assert!(!dir.0.join("outside/file").exists());
}

#[test]
fn explicitly_opted_in_shell_execution_accepts_other_archives() {
    let dir = TestDir::new();
    let input = "Subject: example\n\n#!/bin/sh\nprintf 'other archive\\n' > result\nexit 0\n";
    let output = run_archive(&dir, input, &["--unsafe-execute"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("result")).unwrap(), b"other archive\n");
}

#[test]
fn shell_execution_accepts_trailing_data_after_successful_exit() {
    let dir = TestDir::new();
    let mut input = String::from("#!/bin/sh\nprintf ok > result\nexit 0\n");
    input.push_str(&"# trailing message\n".repeat(100_000));
    let output = run_archive(&dir, &input, &["--unsafe-execute"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("result")).unwrap(), b"ok");
}

#[test]
fn opted_in_execution_reports_shell_failure() {
    let dir = TestDir::new();
    let output = run_archive(&dir, "#!/bin/sh\nexit 7\n", &["--unsafe-execute"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("7"));
}

#[test]
fn early_shell_failure_is_reported_after_draining_trailing_input() {
    let dir = TestDir::new();
    let mut input = String::from("#!/bin/sh\nexit 7\n");
    input.push_str(&"# trailing message\n".repeat(100_000));
    let output = run_archive(&dir, &input, &["--unsafe-execute"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains('7'));
}

#[test]
fn split_execution_continues_after_shell_closes_input_early() {
    let dir = TestDir::new();
    let mut input = String::from("#!/bin/sh\n  exit 0\n");
    input.push_str(&"# trailing message\n".repeat(100_000));
    input.push_str("exit 0\n#!/bin/sh\nprintf ok > result\nexit 0\n");
    let output = run_archive(&dir, &input, &["--unsafe-execute", "-e"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("result")).unwrap(), b"ok");
}

#[test]
fn opted_in_execution_splits_concatenated_archives() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\nprintf a > first\nexit 0\n#!/bin/sh\nprintf b > second\nexit 0\n";
    let output = run_archive(&dir, input, &["--unsafe-execute", "-e"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.0.join("first")).unwrap(), b"a");
    assert_eq!(fs::read(dir.0.join("second")).unwrap(), b"b");
}

#[test]
fn explicitly_opted_in_execution_extracts_gnu_shar_archive() {
    let version = match Command::new("shar").arg("--version").output() {
        Ok(version) => version,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping GNU compatibility: shar is not installed");
            return;
        }

        Err(error) => panic!("cannot run GNU shar: {error}"),
    };
    if !String::from_utf8_lossy(&version.stdout)
        .lines()
        .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
    {
        eprintln!("skipping GNU compatibility: expected GNU sharutils 4.15.2");
        return;
    }
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("src")).unwrap();
    fs::create_dir(dir.0.join("dest")).unwrap();
    fs::write(dir.0.join("src/file"), b"GNU shar content\n").unwrap();
    let archive = Command::new("shar")
        .current_dir(dir.0.join("src"))
        .args(["-q", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let archive_path = dir.0.join("source.shar");
    fs::write(&archive_path, archive.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .args(["--unsafe-execute", "-d"])
        .arg(dir.0.join("dest"))
        .arg(&archive_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(dir.0.join("dest/file")).unwrap(),
        b"GNU shar content\n"
    );
}

#[test]
fn round_trips_rust_shar_archive() {
    let shar = PathBuf::from(env!("CARGO_BIN_EXE_unshar")).with_file_name(if cfg!(windows) {
        "shar.exe"
    } else {
        "shar"
    });
    if !shar.is_file() {
        eprintln!("skipping Rust round-trip: build the shar binary first");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("nested/a'b"), b"quoted name\n").unwrap();
    fs::write(source.join("nested/binary"), [0, 255, 7, 42]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("a'b", source.join("nested/link")).unwrap();
    let archive = Command::new(shar)
        .current_dir(&source)
        .arg("--cut-mark")
        .arg("--force-prefix")
        .arg("--here-delimiter=my'end")
        .arg("nested")
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let archive_path = dir.0.join("archive.sh");
    fs::write(&archive_path, archive.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .arg("-d")
        .arg(&target)
        .arg(&archive_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(target.join("nested/a'b")).unwrap(),
        b"quoted name\n"
    );
    assert_eq!(
        fs::read(target.join("nested/binary")).unwrap(),
        [0, 255, 7, 42]
    );
    #[cfg(unix)]
    assert_eq!(
        fs::read_link(target.join("nested/link")).unwrap(),
        PathBuf::from("a'b")
    );
}

#[test]
fn safely_extracts_gzip_members_created_by_rust_shar() {
    let shar = PathBuf::from(env!("CARGO_BIN_EXE_unshar")).with_file_name(if cfg!(windows) {
        "shar.exe"
    } else {
        "shar"
    });
    if !shar.is_file() {
        eprintln!("skipping Rust round-trip: build the shar binary first");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let payload = b"compressible content\n".repeat(4_000);
    fs::write(source.join("file"), &payload).unwrap();
    let archive = Command::new(shar)
        .current_dir(&source)
        .args(["--compactor=gzip", "-F", "-d", "marker", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .current_dir(&target)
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
    assert_eq!(fs::read(target.join("file")).unwrap(), payload);
}

#[test]
fn corrupt_gzip_member_does_not_replace_existing_file() {
    let shar = PathBuf::from(env!("CARGO_BIN_EXE_unshar")).with_file_name(if cfg!(windows) {
        "shar.exe"
    } else {
        "shar"
    });
    if !shar.is_file() {
        eprintln!("skipping Rust round-trip: build the shar binary first");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("file"), b"compressed content\n".repeat(4_000)).unwrap();
    fs::write(target.join("file"), b"original").unwrap();
    let mut archive = Command::new(shar)
        .current_dir(&source)
        .args(["-z", "-F", "-D", "--no-character-count", "file"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let terminator = archive
        .stdout
        .windows(b"X`\nXend\n".len())
        .position(|window| window == b"X`\nXend\n")
        .unwrap();
    let position = terminator - 5;
    archive.stdout[position] = if archive.stdout[position] == b'!' {
        b'"'
    } else {
        b'!'
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .current_dir(&target)
        .arg("-c")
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
    assert!(!result.status.success());
    assert_eq!(fs::read(target.join("file")).unwrap(), b"original");
}

#[test]
fn safely_extracts_split_archives_in_order_across_invocations() {
    let shar = PathBuf::from(env!("CARGO_BIN_EXE_unshar")).with_file_name(if cfg!(windows) {
        "shar.exe"
    } else {
        "shar"
    });
    if !shar.is_file() {
        eprintln!("skipping Rust round-trip: build the shar binary first");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let payload: Vec<u8> = (0..35_000).map(|i| (i % 251) as u8).collect();
    fs::write(source.join("large"), &payload).unwrap();
    let created = Command::new(shar)
        .current_dir(&source)
        .args(["--split-size-limit=8K", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let run_part = |index| {
        Command::new(env!("CARGO_BIN_EXE_unshar"))
            .arg("-d")
            .arg(&target)
            .arg(source.join(format!("part.{index:02}")))
            .output()
            .unwrap()
    };
    assert!(!run_part(2).status.success());
    assert!(!target.join("large").exists());
    let first = fs::read_to_string(source.join("part.01")).unwrap();
    let bad = first.replace("exit 0\n", "touch injected\nexit 0\n");
    let corrupted = source.join("corrupted");
    fs::write(&corrupted, bad).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .arg("-d")
        .arg(&target)
        .arg(&corrupted)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    let first = run_part(1);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(!run_part(3).status.success());
    assert!(!target.join("large").exists());
    let mut index = 2;
    while source.join(format!("part.{index:02}")).exists() {
        let extracted = run_part(index);
        assert!(
            extracted.status.success(),
            "{}",
            String::from_utf8_lossy(&extracted.stderr)
        );
        index += 1;
    }
    assert!(index > 3);
    assert_eq!(fs::read(target.join("large")).unwrap(), payload);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn safely_extracts_gzip_archive_split_across_parts() {
    let shar = PathBuf::from(env!("CARGO_BIN_EXE_unshar")).with_file_name(if cfg!(windows) {
        "shar.exe"
    } else {
        "shar"
    });
    if !shar.is_file() {
        eprintln!("skipping Rust round-trip: build the shar binary first");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let mut state = 0x1234_5678u32;
    let payload: Vec<u8> = (0..35_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect();
    fs::write(source.join("large"), &payload).unwrap();
    let created = Command::new(shar)
        .current_dir(&source)
        .args(["-z", "-L", "8K", "-o", "part", "large"])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let mut index = 1;
    while source.join(format!("part.{index:02}")).exists() {
        let extracted = Command::new(env!("CARGO_BIN_EXE_unshar"))
            .arg("-d")
            .arg(&target)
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
    assert!(index > 3);
    assert_eq!(fs::read(target.join("large")).unwrap(), payload);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn explicitly_opted_in_execution_extracts_gnu_binary_archive() {
    let version = match Command::new("shar").arg("--version").output() {
        Ok(version) => version,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping GNU binary compatibility: shar is not installed");
            return;
        }
        Err(error) => panic!("cannot run GNU shar: {error}"),
    };
    if !String::from_utf8_lossy(&version.stdout)
        .lines()
        .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
        || Command::new("uudecode").arg("--version").output().is_err()
    {
        eprintln!("skipping GNU binary compatibility: GNU shar or uudecode is unavailable");
        return;
    }
    let dir = TestDir::new();
    let source = dir.0.join("src");
    let target = dir.0.join("dest");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let bytes = [0, 1, 0xff, b'\n', 42];
    fs::write(source.join("binary"), bytes).unwrap();
    let archive = Command::new("shar")
        .current_dir(&source)
        .args(["-q", "-B", "binary"])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let archive_path = dir.0.join("binary.shar");
    fs::write(&archive_path, archive.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .args(["--unsafe-execute", "-d"])
        .arg(&target)
        .arg(archive_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(target.join("binary")).unwrap(), bytes);
}

#[test]
fn reports_unsupported_archive_instead_of_claiming_success() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_unshar"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"#!/bin/sh\nexit 0\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}

#[test]
fn safely_restores_timestamp_from_archive() {
    let dir = TestDir::new();
    let timestamp = "# sharutils-mtime 1700000000\nTZ=UTC0 touch -t 202311142213.20 './file'\n";
    let input =
        archive("file", "Xhello\n").replace("chmod 644", &(timestamp.to_string() + "chmod 644"));
    let output = run_archive(&dir, &input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    assert_eq!(
        fs::metadata(dir.0.join("file"))
            .unwrap()
            .modified()
            .unwrap(),
        expected
    );
}

#[cfg(unix)]
#[test]
fn safely_restores_relative_symbolic_link() {
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("sub")).unwrap();
    fs::write(dir.0.join("file"), b"data").unwrap();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './sub/link' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './sub/link' ] || [ \"${1-}\" = -c ]; then\n\
        rm -f './sub/link'\nln -s -- '../file' './sub/link'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_link(dir.0.join("sub/link")).unwrap(),
        PathBuf::from("../file")
    );
    assert_eq!(fs::read(dir.0.join("sub/link")).unwrap(), b"data");
}

#[cfg(unix)]
#[test]
fn rejects_symbolic_link_target_escaping_destination() {
    let dir = TestDir::new();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './link' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './link' ] || [ \"${1-}\" = -c ]; then\n\
        rm -f './link'\nln -s -- '../outside' './link'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(!output.status.success());
    assert!(fs::symlink_metadata(dir.0.join("link")).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_target_traversing_an_existing_symbolic_link() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new();
    fs::create_dir(dir.0.join("outside")).unwrap();
    symlink("outside", dir.0.join("through")).unwrap();
    let input = "#!/bin/sh\n# Shell archive created by rusty-sharutils\nset -e\n\
        if [ -L './link' ]; then echo 'refusing symbolic link' >&2; exit 1; fi\n\
        if [ ! -e './link' ] || [ \"${1-}\" = -c ]; then\n\
        rm -f './link'\nln -s -- 'through/file' './link'\nfi\nexit 0\n";
    let output = run_archive(&dir, input, &[]);
    assert!(!output.status.success());
    assert!(!dir.0.join("link").exists());
}
