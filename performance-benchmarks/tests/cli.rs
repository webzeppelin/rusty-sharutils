use std::path::PathBuf;
use std::process::Command;

#[test]
fn help_describes_runner_options_and_payload_sizes() {
    let output = Command::new(env!("CARGO_BIN_EXE_performance-benchmarks"))
        .arg("--help")
        .output()
        .unwrap();

    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("--runs"));
    assert!(help.contains("--rust-uuencode"));
    assert!(help.contains("--rust-uudecode"));
    assert!(help.contains("--archives"));
    assert!(help.contains("gzip"));
    assert!(help.contains("--rust-shar"));
    assert!(help.contains("--rust-unshar"));
    assert!(help.contains("1024"));
    assert!(help.contains("10240"));
    assert!(help.contains("1048576"));
    assert!(help.contains("warmup pairs"));
    assert!(help.contains("CSV columns"));
}

#[test]
fn archive_benchmark_reports_gzip_rows_for_each_payload_size() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_performance-benchmarks"));
    let executable = |name: &str| {
        exe.with_file_name(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        })
    };
    for name in ["uuencode", "uudecode", "shar", "unshar"] {
        if !executable(name).is_file() {
            eprintln!("skipping archive benchmark: build all Rust binaries first");
            return;
        }
        let version = match Command::new(name).arg("--version").output() {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipping archive benchmark: GNU {name} is unavailable");
                return;
            }
            Err(error) => panic!("cannot run {name}: {error}"),
        };
        if !String::from_utf8_lossy(&version.stdout)
            .lines()
            .any(|line| line.contains("(GNU sharutils)") && line.ends_with("4.15.2"))
        {
            eprintln!("skipping archive benchmark: expected GNU sharutils 4.15.2");
            return;
        }
    }
    if Command::new("gzip").arg("--version").output().is_err() {
        eprintln!("skipping archive benchmark: gzip is unavailable");
        return;
    }
    let output = Command::new(&exe)
        .args(["--archives", "--runs", "3", "--rust-uuencode"])
        .arg(executable("uuencode"))
        .arg("--rust-uudecode")
        .arg(executable("uudecode"))
        .arg("--rust-shar")
        .arg(executable("shar"))
        .arg("--rust-unshar")
        .arg(executable("unshar"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let csv = String::from_utf8(output.stdout).unwrap();
    for operation in ["shar", "unshar"] {
        for size in [1024, 10240, 1048576] {
            let prefix = format!("{operation},gzip,{size},3,");
            let row = csv.lines().find(|line| line.starts_with(&prefix)).unwrap();
            let columns: Vec<_> = row.split(',').collect();
            assert_eq!(columns.len(), 13);
            assert!(columns[12].parse::<f64>().unwrap().is_finite());
        }
    }
}

#[test]
fn archive_mode_reports_missing_rust_shar_before_running() {
    let exe = env!("CARGO_BIN_EXE_performance-benchmarks");
    let missing =
        std::env::temp_dir().join(format!("nonexistent-shar-benchmark-{}", std::process::id()));
    let output = Command::new(exe)
        .args([
            "--archives",
            "--rust-uuencode",
            exe,
            "--rust-uudecode",
            exe,
            "--rust-shar",
        ])
        .arg(&missing)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Rust shar executable not found"));
}
