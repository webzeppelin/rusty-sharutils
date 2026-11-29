use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PAYLOAD_SIZES: [(&str, usize); 3] = [
    ("small", 1024),
    ("medium", 10 * 1024),
    ("large", 1024 * 1024),
];
const DEFAULT_RUNS: usize = 9;
const MIN_RUNS: usize = 3;
const WARMUP_PAIRS: usize = 2;
const MEBIBYTE: f64 = 1024.0 * 1024.0;
const CSV_HEADER: &str = "operation,format,payload_bytes,runs,rust_median_ms,rust_min_ms,rust_max_ms,rust_mib_per_sec,gnu_median_ms,gnu_min_ms,gnu_max_ms,gnu_mib_per_sec,rust_speedup_vs_gnu";

type BenchResult<T> = Result<T, Box<dyn Error>>;

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct Options {
    runs: usize,
    rust_uuencode: PathBuf,
    rust_uudecode: PathBuf,
    archives: bool,
    rust_shar: PathBuf,
    rust_unshar: PathBuf,
}

enum Action {
    Help,
    Run(Options),
}

#[derive(Debug, PartialEq, Eq)]
struct Summary {
    min: Duration,
    median: Duration,
    max: Duration,
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> BenchResult<Self> {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let sequence = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "sharutils-command-bench-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "benchmark warning: could not remove temporary directory {:?}: {error}",
                self.0
            );
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("benchmark error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    match parse_options(env::args_os().skip(1))? {
        Action::Help => {
            print_help();
            Ok(())
        }
        Action::Run(options) => run_benchmarks(options),
    }
}

fn parse_options(args: impl IntoIterator<Item = OsString>) -> Result<Action, String> {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| "could not determine workspace root".to_string())?;
    let target_dir = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                workspace_root.join(path)
            }
        })
        .unwrap_or_else(|| workspace_root.join("target"));
    let release_dir = target_dir.join("release");
    let mut runs = DEFAULT_RUNS;
    let mut rust_uuencode = release_dir.join(executable_name("uuencode"));
    let mut rust_uudecode = release_dir.join(executable_name("uudecode"));
    let mut rust_shar = release_dir.join(executable_name("shar"));
    let mut rust_unshar = release_dir.join(executable_name("unshar"));
    let mut archives = false;
    let mut args = args.into_iter();

    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--help" | "-h") => return Ok(Action::Help),
            Some("--runs") => {
                let value = args
                    .next()
                    .ok_or_else(|| "--runs requires a positive integer".to_string())?;
                runs = value
                    .to_str()
                    .ok_or_else(|| "--runs must be valid UTF-8".to_string())?
                    .parse()
                    .map_err(|_| "--runs must be a positive integer".to_string())?;
                if runs < MIN_RUNS {
                    return Err(format!("--runs must be at least {MIN_RUNS}"));
                }
            }
            Some("--rust-uuencode") => {
                rust_uuencode = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or_else(|| "--rust-uuencode requires a path".to_string())?;
            }
            Some("--rust-uudecode") => {
                rust_uudecode = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or_else(|| "--rust-uudecode requires a path".to_string())?;
            }
            Some("--archives") => archives = true,
            Some("--rust-shar") => {
                rust_shar = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or_else(|| "--rust-shar requires a path".to_string())?;
            }
            Some("--rust-unshar") => {
                rust_unshar = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or_else(|| "--rust-unshar requires a path".to_string())?;
            }
            Some(option) => return Err(format!("unknown option: {option}")),
            None => return Err("options must be valid UTF-8".to_string()),
        }
    }

    Ok(Action::Run(Options {
        runs,
        rust_uuencode,
        rust_uudecode,
        archives,
        rust_shar,
        rust_unshar,
    }))
}

fn executable_name(name: &str) -> OsString {
    #[cfg(windows)]
    {
        OsString::from(format!("{name}.exe"))
    }
    #[cfg(not(windows))]
    {
        OsString::from(name)
    }
}

fn print_help() {
    println!(
        "Usage: performance-benchmarks [--runs N] [--rust-uuencode PATH] [--rust-uudecode PATH] [--archives] [--rust-shar PATH] [--rust-unshar PATH]\n\
         \n\
         Compare Rust uuencode/uudecode with GNU sharutils 4.15.2.\n\
         Payload sizes: 1024 (1 KiB), 10240 (10 KiB), and 1048576 (1024 KiB) bytes.\n\
         Two warmup pairs precede measured runs; --runs N sets measured paired runs (minimum 3, default 9).\n\
         --rust-uuencode PATH     Rust release uuencode executable.\n\
         --rust-uudecode PATH     Rust release uudecode executable.\n\
         --archives               Include mixed and gzip shar/unshar comparisons.\n\
         --rust-shar PATH         Rust release shar executable.\n\
         --rust-unshar PATH       Rust release unshar executable.\n\
         CSV columns include payload_bytes, median/min/max milliseconds,\n\
         MiB/s throughput, and rust_speedup_vs_gnu."
    );
}

fn run_benchmarks(options: Options) -> BenchResult<()> {
    if !options.rust_uuencode.is_file() {
        return Err(format!(
            "Rust uuencode executable not found at {:?}; run `cargo build --release -p uuencode -p uudecode` or pass --rust-uuencode PATH",
            options.rust_uuencode
        )
        .into());
    }
    if !options.rust_uudecode.is_file() {
        return Err(format!(
            "Rust uudecode executable not found at {:?}; run `cargo build --release -p uuencode -p uudecode` or pass --rust-uudecode PATH",
            options.rust_uudecode
        )
        .into());
    }
    if options.archives && !options.rust_shar.is_file() {
        return Err(format!("Rust shar executable not found at {:?}", options.rust_shar).into());
    }
    if options.archives && !options.rust_unshar.is_file() {
        return Err(format!(
            "Rust unshar executable not found at {:?}",
            options.rust_unshar
        )
        .into());
    }

    require_gnu_tool("uuencode")?;
    require_gnu_tool("uudecode")?;
    if options.archives {
        require_gnu_tool("shar")?;
        require_gnu_tool("unshar")?;
    }

    let temp_dir = TempDir::new()?;
    let mut rows = Vec::new();

    for (size_name, payload_size) in PAYLOAD_SIZES {
        let payload = generate_payload(payload_size);
        let input_path = temp_dir.path().join(format!("{size_name}.input"));
        fs::write(&input_path, &payload)?;

        for (format, use_base64) in [("classic", false), ("base64", true)] {
            let rust_encoded_path = temp_dir
                .path()
                .join(format!("{size_name}-{format}-rust.uu"));
            let gnu_encoded_path = temp_dir.path().join(format!("{size_name}-{format}-gnu.uu"));
            let (rust_encode_samples, gnu_encode_samples) = collect_samples(
                options.runs,
                || {
                    run_encoder(
                        options.rust_uuencode.as_os_str(),
                        use_base64,
                        &input_path,
                        &rust_encoded_path,
                    )
                },
                || {
                    run_encoder(
                        OsStr::new("uuencode"),
                        use_base64,
                        &input_path,
                        &gnu_encoded_path,
                    )
                },
            )?;
            require_identical_files(
                &rust_encoded_path,
                &gnu_encoded_path,
                &format!("Rust/GNU uuencode {format} output for {payload_size} bytes"),
            )?;
            rows.push(format_csv_row(
                "uuencode",
                format,
                payload_size,
                options.runs,
                &rust_encode_samples,
                &gnu_encode_samples,
            )?);

            let rust_decoded_path = temp_dir
                .path()
                .join(format!("{size_name}-{format}-rust.decoded"));
            let gnu_decoded_path = temp_dir
                .path()
                .join(format!("{size_name}-{format}-gnu.decoded"));
            let (rust_decode_samples, gnu_decode_samples) = collect_samples(
                options.runs,
                || {
                    run_decoder(
                        options.rust_uudecode.as_os_str(),
                        &gnu_encoded_path,
                        &rust_decoded_path,
                    )
                },
                || run_decoder(OsStr::new("uudecode"), &gnu_encoded_path, &gnu_decoded_path),
            )?;
            require_payload(&rust_decoded_path, &payload, "Rust uudecode", payload_size)?;
            require_payload(&gnu_decoded_path, &payload, "GNU uudecode", payload_size)?;
            rows.push(format_csv_row(
                "uudecode",
                format,
                payload_size,
                options.runs,
                &rust_decode_samples,
                &gnu_decode_samples,
            )?);
        }
        if options.archives {
            benchmark_archives(&options, temp_dir.path(), size_name, &payload, &mut rows)?;
        }
    }

    fn benchmark_archives(
        options: &Options,
        root: &Path,
        size_name: &str,
        payload: &[u8],
        rows: &mut Vec<String>,
    ) -> BenchResult<()> {
        let input_name = format!("{size_name}.input");
        let rust_shar = fs::canonicalize(&options.rust_shar)?;
        for (format, gzip) in [("mixed", false), ("gzip", true)] {
            let rust_archive = root.join(format!("{size_name}-{format}-rust.shar"));
            let gnu_archive = root.join(format!("{size_name}-{format}-gnu.shar"));
            let (rust_samples, gnu_samples) = collect_samples(
                options.runs,
                || {
                    run_shar(
                        rust_shar.as_os_str(),
                        false,
                        root,
                        &input_name,
                        &rust_archive,
                        gzip,
                    )
                },
                || {
                    run_shar(
                        OsStr::new("shar"),
                        true,
                        root,
                        &input_name,
                        &gnu_archive,
                        gzip,
                    )
                },
            )?;
            rows.push(format_csv_row(
                "shar",
                format,
                payload.len(),
                options.runs,
                &rust_samples,
                &gnu_samples,
            )?);

            let rust_dir = root.join(format!("{size_name}-{format}-rust-extracted"));
            let gnu_dir = root.join(format!("{size_name}-{format}-gnu-extracted"));
            let native_dir = root.join(format!("{size_name}-{format}-gnu-native"));
            fs::create_dir(&rust_dir)?;
            fs::create_dir(&gnu_dir)?;
            fs::create_dir(&native_dir)?;
            let (rust_samples, gnu_samples) = collect_samples(
                options.runs,
                || run_unshar(options.rust_unshar.as_os_str(), &rust_archive, &rust_dir),
                || run_unshar(OsStr::new("unshar"), &rust_archive, &gnu_dir),
            )?;
            require_payload(
                &rust_dir.join(&input_name),
                payload,
                "Rust unshar",
                payload.len(),
            )?;
            require_payload(
                &gnu_dir.join(&input_name),
                payload,
                "GNU unshar",
                payload.len(),
            )?;
            run_unshar(OsStr::new("unshar"), &gnu_archive, &native_dir)?;
            require_payload(
                &native_dir.join(&input_name),
                payload,
                "GNU shar/unshar",
                payload.len(),
            )?;
            rows.push(format_csv_row(
                "unshar",
                format,
                payload.len(),
                options.runs,
                &rust_samples,
                &gnu_samples,
            )?);
        }
        Ok(())
    }

    fn run_shar(
        program: &OsStr,
        gnu: bool,
        cwd: &Path,
        input: &str,
        output: &Path,
        gzip: bool,
    ) -> BenchResult<Duration> {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .stdout(Stdio::from(File::create(output)?))
            .stderr(Stdio::piped());
        if gnu {
            command.arg("-q");
        }
        if gzip {
            command.arg("-z");
        }
        command.arg(input);
        let start = Instant::now();
        let result = command.output()?;
        let elapsed = start.elapsed();
        if !result.status.success() {
            return Err(format!(
                "command {program:?} failed with {}: {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            )
            .into());
        }
        Ok(elapsed)
    }

    fn run_unshar(program: &OsStr, archive: &Path, directory: &Path) -> BenchResult<Duration> {
        let args = [
            OsString::from("-c"),
            OsString::from("-d"),
            directory.as_os_str().to_os_string(),
            archive.as_os_str().to_os_string(),
        ];
        run_process(program, &args, Stdio::null())
    }

    println!("{CSV_HEADER}");
    for row in rows {
        println!("{row}");
    }
    Ok(())
}

fn require_gnu_tool(program: &str) -> BenchResult<()> {
    let output = Command::new(program).arg("--version").output()?;
    if !output.status.success() {
        return Err(format!(
            "GNU {program} --version failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let version = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !is_sharutils_4_15_2(&version) {
        return Err(format!("expected GNU sharutils 4.15.2 for {program}, got {version:?}").into());
    }
    Ok(())
}

fn is_sharutils_4_15_2(version: &str) -> bool {
    version.lines().any(|line| {
        line.contains("(GNU sharutils)") && line.split_whitespace().last() == Some("4.15.2")
    })
}

fn run_encoder(
    program: &OsStr,
    use_base64: bool,
    input_path: &Path,
    output_path: &Path,
) -> BenchResult<Duration> {
    let mut args = Vec::new();
    if use_base64 {
        args.push(OsString::from("-m"));
    }
    args.push(input_path.as_os_str().to_os_string());
    args.push(OsString::from("benchmark.bin"));
    run_process(program, &args, Stdio::from(File::create(output_path)?))
}

fn run_decoder(program: &OsStr, input_path: &Path, output_path: &Path) -> BenchResult<Duration> {
    let args = [
        OsString::from("--output-file"),
        output_path.as_os_str().to_os_string(),
        input_path.as_os_str().to_os_string(),
    ];
    run_process(program, &args, Stdio::null())
}

fn run_process(program: &OsStr, args: &[OsString], stdout: Stdio) -> BenchResult<Duration> {
    let mut command = Command::new(program);
    command.args(args).stdout(stdout).stderr(Stdio::piped());
    let start = Instant::now();
    let output = command.output()?;
    let elapsed = start.elapsed();
    if !output.status.success() {
        return Err(format!(
            "command {program:?} failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(elapsed)
}

fn collect_samples<RustRun, GnuRun>(
    runs: usize,
    mut run_rust: RustRun,
    mut run_gnu: GnuRun,
) -> BenchResult<(Vec<Duration>, Vec<Duration>)>
where
    RustRun: FnMut() -> BenchResult<Duration>,
    GnuRun: FnMut() -> BenchResult<Duration>,
{
    let pair_count = WARMUP_PAIRS
        .checked_add(runs)
        .ok_or_else(|| io::Error::other("measured run count is too large"))?;
    let mut rust_samples = Vec::new();
    let mut gnu_samples = Vec::new();
    rust_samples.try_reserve_exact(runs)?;
    gnu_samples.try_reserve_exact(runs)?;
    for pair in 0..pair_count {
        let (rust_duration, gnu_duration) = if rust_first_for_pair(pair) {
            (run_rust()?, run_gnu()?)
        } else {
            let gnu_duration = run_gnu()?;
            let rust_duration = run_rust()?;
            (rust_duration, gnu_duration)
        };
        if pair >= WARMUP_PAIRS {
            rust_samples.push(rust_duration);
            gnu_samples.push(gnu_duration);
        }
    }
    Ok((rust_samples, gnu_samples))
}

fn rust_first_for_pair(pair_index: usize) -> bool {
    pair_index & 1 == 0
}

fn require_identical_files(first: &Path, second: &Path, context: &str) -> BenchResult<()> {
    if fs::read(first)? != fs::read(second)? {
        return Err(format!("{context} differs").into());
    }
    Ok(())
}

fn require_payload(
    path: &Path,
    expected: &[u8],
    tool: &str,
    payload_size: usize,
) -> BenchResult<()> {
    if fs::read(path)? != expected {
        return Err(format!("{tool} decoded incorrect data for {payload_size}-byte input").into());
    }
    Ok(())
}

fn format_csv_row(
    operation: &str,
    format: &str,
    payload_bytes: usize,
    runs: usize,
    rust_samples: &[Duration],
    gnu_samples: &[Duration],
) -> BenchResult<String> {
    let rust = summarize(rust_samples).map_err(io::Error::other)?;
    let gnu = summarize(gnu_samples).map_err(io::Error::other)?;
    if rust.median.is_zero() || gnu.median.is_zero() {
        return Err("measured duration was zero".into());
    }
    let throughput = |duration: Duration| payload_bytes as f64 / MEBIBYTE / duration.as_secs_f64();
    let speedup = gnu.median.as_secs_f64() / rust.median.as_secs_f64();

    Ok(format!(
        "{operation},{format},{payload_bytes},{runs},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}",
        rust.median.as_secs_f64() * 1000.0,
        rust.min.as_secs_f64() * 1000.0,
        rust.max.as_secs_f64() * 1000.0,
        throughput(rust.median),
        gnu.median.as_secs_f64() * 1000.0,
        gnu.min.as_secs_f64() * 1000.0,
        gnu.max.as_secs_f64() * 1000.0,
        throughput(gnu.median),
        speedup
    ))
}

fn generate_payload(size: usize) -> Vec<u8> {
    (0..size)
        .map(|index| (index.wrapping_mul(37).wrapping_add(11) % 256) as u8)
        .collect()
}

fn summarize(samples: &[Duration]) -> Result<Summary, &'static str> {
    if samples.is_empty() {
        return Err("at least one duration sample is required");
    }

    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let median = if sorted.len() & 1 == 0 {
        let upper = sorted[sorted.len() / 2];
        let lower = sorted[sorted.len() / 2 - 1];
        lower + (upper - lower) / 2
    } else {
        sorted[sorted.len() / 2]
    };

    Ok(Summary {
        min: sorted[0],
        median,
        max: sorted[sorted.len() - 1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_generator_produces_each_requested_size() {
        for (_, size) in PAYLOAD_SIZES {
            assert_eq!(generate_payload(size).len(), size);
        }
    }

    #[test]
    fn payload_generator_is_deterministic_and_contains_all_byte_values() {
        let first = generate_payload(1024);
        let second = generate_payload(1024);
        assert_eq!(first, second);
        for byte in 0..=u8::MAX {
            assert!(first.contains(&byte));
        }
    }

    #[test]
    fn summary_reports_minimum_median_and_maximum() {
        let samples = [
            Duration::from_secs(9),
            Duration::from_secs(1),
            Duration::from_secs(7),
            Duration::from_secs(3),
        ];
        let summary = summarize(&samples).unwrap();
        assert_eq!(summary.min, Duration::from_secs(1));
        assert_eq!(summary.median, Duration::from_secs(5));
        assert_eq!(summary.max, Duration::from_secs(9));
    }

    #[test]
    fn summary_rejects_empty_samples() {
        assert_eq!(
            summarize(&[]),
            Err("at least one duration sample is required")
        );
    }

    #[test]
    fn pair_order_alternates_and_starts_with_rust() {
        let order: Vec<bool> = (0..5).map(rust_first_for_pair).collect();
        assert_eq!(order, [true, false, true, false, true]);
    }

    #[test]
    fn csv_uses_payload_bytes_for_throughput() {
        let samples = [Duration::from_secs(2)];
        let row = format_csv_row("uudecode", "base64", 1024 * 1024, 1, &samples, &samples).unwrap();
        let columns: Vec<&str> = row.split(',').collect();
        assert_eq!(columns[2], "1048576");
        assert_eq!(columns[7], "0.500");
        assert_eq!(columns[11], "0.500");
        assert_eq!(columns[12], "1.000");
    }

    #[test]
    fn sample_collection_rejects_unrepresentable_run_counts_before_execution() {
        let rust_calls = std::cell::Cell::new(0);
        let gnu_calls = std::cell::Cell::new(0);
        let result = collect_samples(
            usize::MAX,
            || {
                rust_calls.set(rust_calls.get() + 1);
                Ok(Duration::from_secs(1))
            },
            || {
                gnu_calls.set(gnu_calls.get() + 1);
                Ok(Duration::from_secs(1))
            },
        );

        assert!(result.is_err());
        assert_eq!(rust_calls.get(), 0);
        assert_eq!(gnu_calls.get(), 0);
    }

    #[test]
    fn recognizes_only_gnu_sharutils_4_15_2() {
        assert!(is_sharutils_4_15_2("uudecode (GNU sharutils) 4.15.2\n"));
        assert!(!is_sharutils_4_15_2("uudecode (GNU sharutils) 4.15.3\n"));
        assert!(!is_sharutils_4_15_2("uudecode (BSD) 4.15.2\n"));
    }
}
