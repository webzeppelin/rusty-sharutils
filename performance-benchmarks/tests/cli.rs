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
    assert!(help.contains("1024"));
    assert!(help.contains("10240"));
    assert!(help.contains("1048576"));
    assert!(help.contains("warmup pairs"));
    assert!(help.contains("CSV columns"));
}
