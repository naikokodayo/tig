// SPDX-License-Identifier: GPL-2.0-or-later

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};

#[path = "../../../p03/gate.rs"]
mod gate;
#[path = "../../../p03/history.rs"]
mod history;
#[path = "../../../p03/idle.rs"]
mod idle;
#[path = "../../../p02/check.rs"]
mod p02;
#[path = "../../../p03/run.rs"]
mod p03;
#[path = "../../../p03/summary.rs"]
mod p03_summary;
#[path = "../summary.rs"]
mod summary;

const UPSTREAM: &str = "d0e095978f15f90f273cb3dc7c496d65d290afe6";
const LEGACY: &str = "4508bc0f8ea07ba7c6a38277774589f17bb90c87";
const TIGRC: &str = "set refresh-mode = manual\nset show-changes = no\nbind main Z move-last-line\nbind diff Z move-last-line\n";
const DRIVER: &str = "driver/release/tig-pty-baseline";
const REPOS: [&str; 3] = ["small", "merge", "large"];
const SCENARIOS: [&str; 8] = [
    "small", "merge", "history", "diff", "pipe", "raw", "rev", "resize",
];
const SAMPLE_FIELDS: &str = "first_us\tresponse_us\ttotal_us\texit\tsignal\tkilled\ttermios_restored\ttty_bytes\tpassed\tcursor_visible\tdriver_exit";

struct Run {
    root: PathBuf,
    environment: Vec<(&'static str, OsString)>,
}

fn status_code(status: process::ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

// Keep the tool's exit status all the way up to the CLI, including failed builds.
#[derive(Debug)]
enum Error {
    Io(io::Error),
    Tool(String, i32),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Result<T> = std::result::Result<T, Error>;

impl Run {
    fn new(root: PathBuf) -> Self {
        let environment = vec![
            ("PATH", env::var_os("PATH").unwrap_or_default()),
            ("HOME", root.join("home").into_os_string()),
            ("LC_ALL", "en_US.UTF-8".into()),
            ("TZ", "UTC".into()),
            ("TERM", "xterm-256color".into()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_SYSTEM", "/dev/null".into()),
            ("TIGRC_SYSTEM", "".into()),
            ("TIGRC_USER", root.join("tigrc").into_os_string()),
        ];
        Self { root, environment }
    }

    fn command(&self, dir: &str, tool: impl AsRef<OsStr>, args: &[impl AsRef<OsStr>]) -> Command {
        let mut command = Command::new(tool);
        command
            .env_clear()
            .envs(self.environment.iter().map(|(k, v)| (k, v)));
        command.current_dir(self.root.join(dir)).args(args);
        command
    }

    fn logged(
        &self,
        log: &mut File,
        dir: &str,
        tool: &str,
        args: &[impl AsRef<OsStr>],
    ) -> Result<()> {
        let mut command = self.command(dir, tool, args);
        writeln!(log, "{}", self.root.join(dir).display())?;
        run_logged(log, &mut command)
    }

    fn output(&self, dir: &str, tool: &str, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>> {
        let output = self
            .command(dir, tool, args)
            .stderr(Stdio::inherit())
            .output()?;
        checked(tool, output.status)?;
        Ok(output.stdout)
    }

    fn log_file(&self, path: &str) -> io::Result<File> {
        File::create(self.root.join(path))
    }

    fn log_environment(&self, log: &mut File) -> io::Result<()> {
        let mut vars = self.environment.clone();
        vars.sort_by_key(|(key, _)| *key);
        for (key, value) in vars {
            write!(log, "{key}=")?;
            log.write_all(value.as_bytes())?;
            writeln!(log)?;
        }
        Ok(())
    }

    fn fixed_head(&self, dir: &str, expected: &str) -> Result<()> {
        let head = self.output(dir, "git", &["rev-parse", "HEAD"])?;
        if head.strip_suffix(b"\n") != Some(expected.as_bytes()) {
            return Err(io::Error::other(format!("{dir}: expected HEAD {expected}")).into());
        }
        Ok(())
    }

    fn measure(
        &self,
        source: &Path,
        rounds: u64,
        rounds_text: &str,
        prototype: Option<&Path>,
    ) -> Result<()> {
        let package = source.join("tools/p01");
        fs::write(self.root.join("tigrc"), TIGRC)?;
        let mut log = self.log_file("environment.txt")?;
        for (tool, args) in [
            ("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"][..]),
            ("uname", &["-mrs"][..]),
            ("sw_vers", &[][..]),
            (
                "sysctl",
                &[
                    "hw.model",
                    "hw.memsize",
                    "hw.ncpu",
                    "machdep.cpu.brand_string",
                ][..],
            ),
            ("xcrun", &["--show-sdk-version"][..]),
            ("which", &["git", "cc", "cargo", "rustc"][..]),
            ("git", &["--version"][..]),
            ("cc", &["--version"][..]),
            ("/usr/bin/make", &["--version"][..]),
            ("cargo", &["--version"][..]),
            ("rustc", &["-vV"][..]),
        ] {
            // The historical environment block continued through failed probes.
            if let Err(error) = self.logged(&mut log, "", tool, args) {
                writeln!(log, "{error:?}")?;
            }
        }
        self.log_environment(&mut log)?;
        let head = self.output(
            "",
            "git",
            &[
                OsStr::new("-C"),
                source.as_os_str(),
                OsStr::new("rev-parse"),
                OsStr::new("HEAD"),
            ],
        )?;
        writeln!(log, "warm_repetitions={rounds_text}")?;
        write!(log, "driver_checkout=")?;
        log.write_all(&head)?;
        let mut hashes = vec![OsString::from("-a"), "256".into()];
        hashes.extend(
            [
                "Cargo.toml",
                "src/main.rs",
                "src/c03.rs",
                "src/bin/p01-run.rs",
                "src/summary.rs",
            ]
            .map(|path| package.join(path).into_os_string()),
        );
        self.logged(&mut log, "", "shasum", &hashes)?;

        let mut log = self.log_file("c-build.log")?;
        self.logged(
            &mut log,
            "",
            "git",
            &[
                OsStr::new("clone"),
                OsStr::new("--no-checkout"),
                OsStr::new("--no-hardlinks"),
                source.as_os_str(),
                OsStr::new("c"),
            ],
        )?;
        self.logged(&mut log, "c", "git", &["checkout", "--detach", UPSTREAM])?;
        self.fixed_head("c", UPSTREAM)?;
        self.logged(
            &mut log,
            "c",
            "/usr/bin/make",
            &["V=1", "CC=/usr/bin/clang"],
        )?;

        let mut log = self.log_file("rust-build.log")?;
        self.logged(&mut log, "", "git", &["init", "-q", "rust"])?;
        self.logged(
            &mut log,
            "rust",
            "git",
            &[
                "fetch",
                "--depth=1",
                "https://github.com/naikokodayo/tig.git",
                LEGACY,
            ],
        )?;
        self.logged(
            &mut log,
            "rust",
            "git",
            &["checkout", "--detach", "FETCH_HEAD"],
        )?;
        self.fixed_head("rust", LEGACY)?;
        self.logged(
            &mut log,
            "rust",
            "cargo",
            &["build", "--release", "--locked", "--bin", "tig"],
        )?;

        let mut log = self.log_file("driver-build.log")?;
        let manifest = package.join("Cargo.toml");
        let target = self.root.join("driver");
        for mut args in [
            vec![OsStr::new("test")],
            vec![OsStr::new("build"), OsStr::new("--release")],
        ] {
            args.extend([
                OsStr::new("--locked"),
                OsStr::new("--manifest-path"),
                manifest.as_os_str(),
                OsStr::new("--target-dir"),
                target.as_os_str(),
            ]);
            self.logged(&mut log, "", "cargo", &args)?;
        }

        let mut log = self.log_file("binaries.txt")?;
        let bins = ["c/src/tig", "rust/target/release/tig", DRIVER];
        self.logged(&mut log, "", "file", &bins)?;
        self.logged(&mut log, "", "otool", &["-L", bins[0], bins[1], bins[2]])?;
        for repo in ["c", "rust"] {
            self.logged(&mut log, "", "git", &["-C", repo, "rev-parse", "HEAD"])?;
        }
        let lock = package.join("Cargo.lock");
        let mut hashes: Vec<_> = [
            "-a",
            "256",
            bins[0],
            bins[1],
            bins[2],
            "rust/Cargo.lock",
            "tigrc",
        ]
        .map(OsStr::new)
        .into();
        hashes.insert(6, lock.as_os_str());
        self.logged(&mut log, "", "shasum", &hashes)?;
        if let Some(path) = prototype {
            self.logged(&mut log, "", "file", &[path.as_os_str()])?;
            self.logged(&mut log, "", "otool", &[OsStr::new("-L"), path.as_os_str()])?;
            self.logged(
                &mut log,
                "",
                "shasum",
                &[OsStr::new("-a"), OsStr::new("256"), path.as_os_str()],
            )?;
        }
        self.fixtures("fixtures.log")?;
        self.fixture_hashes()?;
        self.samples(rounds, prototype)
    }

    fn fixtures(&self, logfile: &str) -> Result<()> {
        let mut log = self.log_file(logfile)?;
        let mut git = |args: &[&str]| {
            let mut command = self.command("", "git", args);
            for role in ["AUTHOR", "COMMITTER"] {
                command
                    .env(format!("GIT_{role}_NAME"), "P01 Fixture")
                    .env(format!("GIT_{role}_EMAIL"), "p01@example.invalid")
                    .env(format!("GIT_{role}_DATE"), "2020-01-02T03:04:05Z");
            }
            run_logged(&mut log, &mut command)
        };
        for repo in REPOS {
            git(&[
                "init",
                "-q",
                "--template=",
                "--object-format=sha1",
                "-b",
                "main",
                repo,
            ])?;
        }
        fs::write(self.root.join("small/haystack"), b"p01-small-content\n")?;
        git(&["-C", "small", "add", "haystack"])?;
        git(&["-C", "small", "commit", "-qm", "p01-small"])?;
        fs::write(
            self.root.join("raw.in"),
            self.output("small", "git", &["log", "--pretty=raw", "-1"])?,
        )?;
        git(&[
            "-C",
            "merge",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "p01-base",
        ])?;
        git(&["-C", "merge", "switch", "-qc", "side"])?;
        fs::write(self.root.join("merge/side"), b"side\n")?;
        git(&["-C", "merge", "add", "side"])?;
        git(&["-C", "merge", "commit", "-qm", "p01-side"])?;
        git(&["-C", "merge", "switch", "-q", "main"])?;
        fs::write(self.root.join("merge/main"), b"main\n")?;
        git(&["-C", "merge", "add", "main"])?;
        git(&["-C", "merge", "commit", "-qm", "p01-main"])?;
        git(&[
            "-C",
            "merge",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "p01-merge",
            "side",
        ])?;

        for i in 1..256 {
            git(&[
                "-C",
                "large",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("p01-history-{i:04}"),
            ])?;
        }
        let mut long = io::BufWriter::new(self.log_file("large/long.txt")?);
        for i in 1..=4096 {
            writeln!(long, "p01-line-{i:04}")?;
        }
        long.flush()?;
        git(&["-C", "large", "add", "long.txt"])?;
        git(&["-C", "large", "commit", "-qm", "p01-history-0256"])?;

        Ok(())
    }

    fn fixture_hashes(&self) -> Result<()> {
        let mut evidence = self.log_file("fixtures.txt")?;
        for repo in REPOS {
            write!(evidence, "{repo}\t")?;
            evidence.write_all(&self.output(repo, "git", &["rev-parse", "HEAD"])?)?;
            for args in [
                &["rev-list", "--all", "--parents"][..],
                &["archive", "HEAD"][..],
            ] {
                let mut producer = self
                    .command(repo, "git", args)
                    .stdout(Stdio::piped())
                    .spawn()?;
                let digest = self
                    .command("", "shasum", &["-a", "256"])
                    .stdin(producer.stdout.take().unwrap())
                    .output();
                checked("git", producer.wait()?)?;
                let digest = digest?;
                checked("shasum", digest.status)?;
                evidence.write_all(&digest.stdout)?;
            }
        }
        evidence.write_all(&self.output("", "shasum", &["-a", "256", "raw.in"])?)?;
        Ok(())
    }

    fn samples(&self, rounds: u64, prototype: Option<&Path>) -> Result<()> {
        fs::create_dir(self.root.join("samples"))?;
        let mut samples = self.log_file("samples.tsv")?;
        writeln!(samples, "round\tscenario\timplementation\t{SAMPLE_FIELDS}")?;
        let mut bins = vec![
            ("c", self.root.join("c/src/tig")),
            ("rust", self.root.join("rust/target/release/tig")),
        ];
        if let Some(path) = prototype {
            bins.push(("prototype", path.to_owned()));
        }
        for round in 0..=rounds {
            for scenario in SCENARIOS {
                let repo = self.root.join(match scenario {
                    "history" | "diff" | "resize" => "large",
                    "merge" => "merge",
                    _ => "small",
                });
                for (implementation, binary) in &bins {
                    let sample = format!("samples/{round}-{scenario}-{implementation}");
                    let (row, status) =
                        self.sample(Path::new(DRIVER), binary, &repo, &sample, scenario)?;
                    if status > 1
                        || !self
                            .root
                            .join(&sample)
                            .join("tty.bin")
                            .metadata()
                            .is_ok_and(|meta| meta.len() != 0)
                    {
                        eprintln!("{sample} 的 PTY 记录缺失或驱动异常");
                    }
                    write_sample(&mut samples, round, scenario, implementation, &row, status)?;
                }
            }
        }
        summarize(
            &self.root.join("samples.tsv"),
            self.log_file("summary.tsv")?,
        )?;
        self.sample_hashes()
    }

    fn sample(
        &self,
        driver: &Path,
        binary: &Path,
        repo: &Path,
        sample: &str,
        scenario: &str,
    ) -> Result<(String, i32)> {
        let stderr = format!("{sample}.driver-stderr");
        let row = format!("{sample}.tsv");
        let status = self
            .command(
                "",
                self.root.join(driver),
                &[
                    binary.as_os_str(),
                    repo.as_os_str(),
                    OsStr::new(sample),
                    OsStr::new(scenario),
                ],
            )
            .stdout(self.log_file(&row)?)
            .stderr(self.log_file(&stderr)?)
            .status();
        let status = driver_exit(status, &self.root.join(stderr), driver)?;
        Ok((fs::read_to_string(self.root.join(row))?, status))
    }

    fn sample_hashes(&self) -> Result<()> {
        let mut files = Vec::new();
        collect_files(&self.root, Path::new("samples"), &mut files)?;
        files.sort_unstable_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
        let mut manifest = self.log_file("samples.sha256")?;
        for chunk in files.chunks(128) {
            let mut args = vec![OsStr::new("-a"), OsStr::new("256")];
            args.extend(chunk.iter().map(|path| path.as_os_str()));
            manifest.write_all(&self.output("", "shasum", &args)?)?;
        }
        Ok(())
    }
}

fn checked(tool: &str, status: process::ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(Error::Tool(tool.to_owned(), status_code(status)))
    }
}

fn run_logged(log: &mut File, command: &mut Command) -> Result<()> {
    writeln!(
        log,
        "+ {:?} {:?}",
        command.get_program(),
        command.get_args()
    )?;
    let status = command
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .status()?;
    checked(&command.get_program().to_string_lossy(), status)
}

fn driver_exit(
    status: io::Result<process::ExitStatus>,
    stderr: &Path,
    driver: &Path,
) -> io::Result<i32> {
    match status {
        Ok(status) => Ok(status_code(status)),
        Err(error) => {
            fs::write(stderr, format!("{}: {error}\n", driver.display()))?;
            Ok(if error.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            })
        }
    }
}

fn write_sample(
    mut out: impl Write,
    round: u64,
    scenario: &str,
    implementation: &str,
    row: &str,
    status: i32,
) -> io::Result<()> {
    writeln!(
        out,
        "{round}\t{scenario}\t{implementation}\t{}\t{status}",
        sample_fields(row)
    )
}

fn sample_fields(row: &str) -> &str {
    let row = row.trim_end_matches('\n');
    if row.is_empty() {
        "\t\t\t\t\t\t\t\tfalse\t"
    } else {
        row
    }
}

fn collect_files(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(dir))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = dir.join(entry.file_name());
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn summarize(path: &Path, out: impl Write) -> io::Result<()> {
    summary::write(&fs::read_to_string(path)?, out)
}

fn executable(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

fn usage() -> ! {
    eprintln!("usage: p01-run NEW-RUN-DIR [WARM-REPETITIONS] [PROTOTYPE-BINARY]\n       p01-run --summary SAMPLES.tsv\n       p01-run --p02-check NEW-RUN-DIR\n       p01-run --p03-run NEW-RUN-DIR C-BINARY LEGACY-BINARY NSH-BINARY\n       p01-run --p03-gate SUMMARY.tsv\n       p01-run --l01-idle NEW-RUN-DIR FIXED-P04-PERFORMANCE-DIR C-BINARY NSH-BINARY\n       p01-run --l01-idle-check RUN-DIR\n       p01-run --l01-original RUN-DIR");
    process::exit(2);
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [mode, path] if mode == "--summary" => {
            summarize(Path::new(path), io::stdout().lock()).map_err(Error::from)
        }
        [mode, path] if mode == "--p03-gate" => {
            gate::write(Path::new(path), io::stdout().lock()).map_err(Error::from)
        }
        [mode, path] if mode == "--p02-check" => p02::check(Path::new(path)),
        [mode, path, c, legacy, nsh] if mode == "--p03-run" => {
            p03::run(Path::new(path), [c, legacy, nsh].map(Path::new))
        }
        [mode, path, fixture, c, nsh] if mode == "--l01-idle" => {
            idle::run(Path::new(path), Path::new(fixture), [c, nsh].map(Path::new))
        }
        [mode, path] if mode == "--l01-idle-check" => idle::check(Path::new(path)),
        [mode, path] if mode == "--l01-original" => idle::original(Path::new(path)),
        [mode, ..]
            if [
                "--summary",
                "--p02-check",
                "--p03-run",
                "--p03-gate",
                "--l01-idle",
                "--l01-idle-check",
                "--l01-original",
            ]
            .iter()
            .any(|flag| mode == *flag) =>
        {
            usage()
        }
        _ => run(&args),
    };
    match result {
        Ok(()) => {}
        Err(Error::Io(error)) => {
            eprintln!("p01-run: {error}");
            process::exit(1);
        }
        Err(Error::Tool(tool, status)) => {
            eprintln!("p01-run: {tool} exited {status}");
            process::exit(status);
        }
    }
}

fn run(args: &[OsString]) -> Result<()> {
    if !(1..=3).contains(&args.len()) {
        usage();
    }
    if !cfg!(target_os = "macos") {
        eprintln!("P01 requires macOS");
        process::exit(2);
    }
    let rounds_text = args
        .get(1)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_str().unwrap_or(""))
        .unwrap_or("30");
    if !rounds_text.bytes().all(|byte| byte.is_ascii_digit()) {
        usage();
    }
    let rounds = rounds_text.parse().unwrap_or_else(|_| usage());
    let prototype = args.get(2).map(|arg| {
        let path = Path::new(arg);
        let Some(name) = path.file_name() else {
            usage()
        };
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let path = parent.canonicalize().unwrap_or_else(|_| usage()).join(name);
        if !executable(&path) {
            usage();
        }
        path
    });
    create_run(Path::new(&args[0]))?.measure(&source()?, rounds, rounds_text, prototype.as_deref())
}

fn source() -> io::Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
}

fn arm64_only() {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        usage();
    }
}

fn create_run(root: &Path) -> io::Result<Run> {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::umask(0o022);
    }
    fs::create_dir(root)?;
    let root = root.canonicalize()?;
    fs::create_dir(root.join("home"))?;
    Ok(Run::new(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_keeps_driver_status_and_pads_missing_output() {
        let mut out = Vec::new();
        for code in [0, 1, 2, 127] {
            let status = driver_exit(
                Ok(process::ExitStatus::from_raw(code << 8)),
                Path::new(""),
                Path::new(DRIVER),
            )
            .unwrap();
            write_sample(&mut out, 1, "small", "c", "\n", status).unwrap();
        }
        let output = String::from_utf8(out).unwrap();
        for (row, expected) in output.lines().zip(["0", "1", "2", "127"]) {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 14);
            assert_eq!(&fields[11..], &["false", "", expected]);
        }
        assert_eq!(status_code(process::ExitStatus::from_raw(15)), 143);
    }
}
