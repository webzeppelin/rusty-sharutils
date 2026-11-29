use sharutils_core::presets::{self, PresetOption};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rusty-shar-presets-{}-{}",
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

fn option(name: &str, value: Option<&str>) -> PresetOption {
    PresetOption {
        name: name.into(),
        value: value.map(str::to_owned),
    }
}

#[test]
fn parses_key_value_separators_and_continuations() {
    let parsed = presets::parse(
        "archive-name release\nsubmitter: author@example\nlevel-of-compression=7\nno-md5-digest\nmessage first \\\n  second line\n",
        "shar",
    )
    .unwrap();

    assert_eq!(
        parsed,
        vec![
            option("archive-name", Some("release")),
            option("submitter", Some("author@example")),
            option("level-of-compression", Some("7")),
            option("no-md5-digest", None),
            option("message", Some("first second line")),
        ]
    );
}

#[test]
fn parses_ini_sections_and_keeps_common_options() {
    let parsed = presets::parse(
        "quiet\n[SHAR]\narchive-name=release\n[UNSHAR]\nunsafe-execute\n",
        "shar",
    )
    .unwrap();

    assert_eq!(
        parsed,
        vec![
            option("quiet", None),
            option("archive-name", Some("release"))
        ]
    );
}

#[test]
fn parses_program_processing_instruction_sections() {
    let parsed = presets::parse(
        "quiet\n<?program unshar>\nunsafe-execute\n<?program shar>\nnet-headers\n",
        "shar",
    )
    .unwrap();

    assert_eq!(
        parsed,
        vec![option("quiet", None), option("net-headers", None)]
    );
}

#[test]
fn parses_xml_compound_values_and_entities() {
    let parsed = presets::parse(
        "<archive>\n  <name>release &lt;one&gt;</name>\n  <mode>binary</mode>\n</archive>\n",
        "shar",
    )
    .unwrap();

    assert_eq!(
        parsed,
        vec![
            option("archive.name", Some("release <one>")),
            option("archive.mode", Some("binary"))
        ]
    );
}

#[test]
fn rejects_mixed_section_styles_and_malformed_input() {
    for config in [
        "[SHAR]\nquiet\n<?program shar>\nnet-headers\n",
        "[SHAR]\n[UNKNOWN]\nquiet\n",
        "bad option name=1\n",
        "<archive>\n  <name>missing close\n",
        "unfinished value \\\n",
    ] {
        let error = presets::parse(config, "shar").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn bounds_preset_size_and_line_length() {
    let oversized = "x".repeat(presets::MAX_PRESET_BYTES + 1);
    assert_eq!(
        presets::parse(&oversized, "shar").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    let long_line = format!("quiet {}", "x".repeat(presets::MAX_PRESET_LINE_BYTES));
    assert_eq!(
        presets::parse(&long_line, "shar").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn reads_home_as_either_a_file_or_a_directory() {
    let dir = TestDir::new();
    let home_file = dir.0.join("home-file");
    fs::write(&home_file, "quiet\n").unwrap();
    assert_eq!(
        presets::read_home(&home_file, "shar").unwrap(),
        vec![option("quiet", None)]
    );

    let home_dir = dir.0.join("home-dir");
    fs::create_dir(&home_dir).unwrap();
    fs::write(home_dir.join(".sharrc"), "archive-name=release\n").unwrap();
    assert_eq!(
        presets::read_home(&home_dir, "shar").unwrap(),
        vec![option("archive-name", Some("release"))]
    );

    assert!(
        presets::read_home(&dir.0.join("missing-home"), "shar")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reads_explicit_files_and_saves_options_for_a_program_section() {
    let dir = TestDir::new();
    let path = dir.0.join("options.rc");
    let options = vec![
        option("quiet", None),
        option("archive-name", Some("release")),
    ];

    presets::save(&path, "shar", &options).unwrap();
    assert_eq!(presets::read(&path, "shar").unwrap(), options);
    assert!(presets::read(&path, "unshar").unwrap().is_empty());
    assert!(Path::new(&path).is_file());
}

#[test]
fn refuses_to_save_an_oversized_preset_without_creating_the_file() {
    let dir = TestDir::new();
    let path = dir.0.join("oversized.rc");
    let value = "x".repeat(presets::MAX_PRESET_LINE_BYTES - 1);
    let options = (0..17)
        .map(|index| option(&format!("value-{index}"), Some(&value)))
        .collect::<Vec<_>>();

    let error = presets::save(&path, "shar", &options).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(!path.exists());
}
