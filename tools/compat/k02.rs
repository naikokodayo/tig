// SPDX-License-Identifier: GPL-2.0-or-later
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::{fs::symlink, process::ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

const UPSTREAM: &str = "d0e095978f15f90f273cb3dc7c496d65d290afe6";
const TEST_TREE: &str = "ad43550d792f22dc2ecd3d5725b01ebb2b024fae";
const ARCHIVE_SHA: &str = "640a70234cfece7443e1d538c439fd3da544b9ea736c157867c8aef90c3e194f";
const PATH: &str = "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin";

fn acceptance_path() -> String {
    match env::var("K02_HOMEBREW_PREFIX") {
        Ok(prefix) => format!("{prefix}/bin:/usr/bin:/bin:/usr/sbin:/sbin"),
        Err(_) => PATH.to_owned(),
    }
}

fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("PATH", acceptance_path())
        .env("LANG", "en_US.UTF-8")
        .env("TERM", "xterm-256color")
        .env("SHELL", "/bin/sh")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(prefix) = env::var_os("K02_HOMEBREW_PREFIX") {
        cmd.env("K02_HOMEBREW_PREFIX", &prefix)
            .env("HOMEBREW_PREFIX", prefix);
    }
    cmd
}

fn log_status_with_input(
    cmd: &mut Command,
    path: &Path,
    keep_input_open: bool,
) -> io::Result<ExitStatus> {
    let mut log = File::create(path)?;
    writeln!(log, "{cmd:?}")?;
    let mut child = cmd
        .stdin(if keep_input_open {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .spawn()?;
    // Hold the input open for cases where script must not inject a PTY EOF.
    let input = child.stdin.take();
    let status = child.wait()?;
    drop(input);
    writeln!(log, "\nexit: {status}")?;
    Ok(status)
}

fn require(status: ExitStatus, message: &str) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{message}: {status}")))
    }
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[derive(Debug, PartialEq)]
struct Outcome {
    code: Option<i32>,
    ok: usize,
    fail: usize,
    skip: Option<Vec<u8>>,
    skipped_cases: Vec<OsString>,
}

impl Outcome {
    fn state(&self) -> &'static str {
        match self.code {
            None => "not-run",
            Some(_) if self.fail > 0 || self.code != Some(0) => "failed",
            Some(0) if self.skip.is_some() => "skipped",
            Some(0) if self.ok > 0 => "passed",
            Some(0) => "not-reached",
            Some(_) => unreachable!(),
        }
    }

    fn matches(&self, baseline: &Self) -> bool {
        matches!(self.state(), "passed" | "skipped") && self == baseline
    }
}

fn outcome(source: &Path, path: &str) -> io::Result<Outcome> {
    let dir = source
        .join("test/tmp")
        .join(path.strip_prefix("test/").unwrap());
    let code = read_optional(&dir.join(".k02-exit"))?
        .map(|value| {
            String::from_utf8_lossy(&value)
                .trim()
                .parse()
                .map_err(io::Error::other)
        })
        .transpose()?;
    let result = read_optional(&dir.join(".test-result"))?.unwrap_or_default();
    let mut ok = 0;
    let mut fail = 0;
    for line in result.split(|&byte| byte == b'\n') {
        let line = line.trim_ascii_start();
        ok += usize::from(line.starts_with(b"[OK]"));
        fail += usize::from(line.starts_with(b"[FAIL]"));
    }
    let mut skipped_cases = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(&dir)? {
            let name = entry?.file_name();
            if name
                .as_encoded_bytes()
                .starts_with(b".test-skipped-subtest-")
            {
                skipped_cases.push(name);
            }
        }
    }
    skipped_cases.sort();
    Ok(Outcome {
        code,
        ok,
        fail,
        skip: read_optional(&dir.join(".test-skipped"))?,
        skipped_cases,
    })
}

// Each Makefile recipe calls this executable via TEST_SHELL. Keep shell exits
// independently of the aggregate assertion count and upstream make status.
fn test_shell(path: &OsStr) -> io::Result<u8> {
    let path = Path::new(path);
    let graph_only = path.starts_with("test/graph")
        && path.file_name() != Some(OsStr::new("gh-490-heap-buffer-overflow-test"));
    if graph_only && env::var_os("K02_WITHOUT_GRAPH").is_some() {
        return Ok(0);
    }
    let status = Command::new("/bin/sh").arg(path).status()?;
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap());
    let dir = Path::new("test/tmp").join(path.strip_prefix("test").map_err(io::Error::other)?);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(".k02-exit"), format!("{code}\n"))?;
    Ok(u8::try_from(code).map_err(io::Error::other)?)
}

fn extract(archive: &Path, source: &Path) -> io::Result<()> {
    fs::create_dir(source)?;
    require(
        command("/usr/bin/tar")
            .arg("-xf")
            .arg(archive)
            .current_dir(source)
            .status()?,
        "extract frozen source",
    )
}

fn digest(path: &Path) -> io::Result<String> {
    let hash = command("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()?;
    require(hash.status, "hash archive or artifact")?;
    let value = hash.stdout.split(|b| *b == b' ').next().unwrap_or_default();
    if value.len() != 64 || !value.iter().all(u8::is_ascii_hexdigit) {
        return Err(io::Error::other("invalid SHA-256 output"));
    }
    String::from_utf8(value.to_vec()).map_err(io::Error::other)
}

fn frozen_archive(archive: &Path) -> io::Result<()> {
    let tree = command("/usr/bin/git")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(["rev-parse", "--verify", &format!("{UPSTREAM}:test")])
        .output()?;
    require(tree.status, "resolve frozen test tree")?;
    if tree.stdout != format!("{TEST_TREE}\n").as_bytes() {
        return Err(io::Error::other("frozen test tree mismatch"));
    }
    require(
        command("/usr/bin/git")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args(["archive", "--format=tar", UPSTREAM])
            .stdout(File::create(archive)?)
            .status()?,
        "git archive frozen upstream",
    )?;
    verify_frozen_archive(archive)
}

fn verify_frozen_archive(archive: &Path) -> io::Result<()> {
    if digest(archive)? != ARCHIVE_SHA {
        return Err(io::Error::other("frozen C archive checksum mismatch"));
    }
    Ok(())
}

fn verify_frozen_fixture(archive: &Path, source: &Path) -> io::Result<()> {
    verify_frozen_archive(archive)?;
    let reference = source.with_extension("frozen-reference");
    fs::create_dir(&reference)?;
    let comparison = (|| {
        require(
            command("/usr/bin/tar")
                .args(["-xf"])
                .arg(archive)
                .arg("test")
                .current_dir(&reference)
                .status()?,
            "extract frozen test reference",
        )?;
        require(
            command("/usr/bin/git")
                .args([
                    "diff",
                    "--no-index",
                    "--quiet",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                ])
                .arg(reference.join("test"))
                .arg(source.join("test"))
                .status()?,
            "derived fixture test tree differs from frozen archive",
        )
    })();
    fs::remove_dir_all(reference)?;
    comparison
}

fn extract_frozen(archive: &Path, source: &Path) -> io::Result<()> {
    verify_frozen_archive(archive)?;
    extract(archive, source)?;
    verify_frozen_fixture(archive, source)
}

fn run_suite(
    root: &Path,
    source: &Path,
    name: &str,
    candidate: Option<&Path>,
    graph: Option<&Path>,
    keep_input_open: bool,
) -> io::Result<ExitStatus> {
    let home = root.join(format!("{name}-home"));
    fs::create_dir(&home)?;
    let runner = env::current_exe()?.canonicalize()?;
    let mut make = command("/usr/bin/script");
    let shell = format!("TEST_SHELL={}", runner.display());
    let mut make_args = vec!["/usr/bin/make", "-k", "test", "V=1"];
    make_args.push(if cfg!(target_os = "macos") {
        "CC=/usr/bin/clang"
    } else {
        "CC=/usr/bin/cc"
    });
    make_args.push(&shell);
    if let Some(tig) = candidate {
        let bin = root.join("candidate-bin");
        fs::create_dir(&bin)?;
        symlink(tig, bin.join("tig"))?;
        if let Some(graph) = graph {
            symlink(graph, bin.join("test-graph"))?;
        } else {
            make.env("K02_WITHOUT_GRAPH", "1");
        }
        make.env("PATH", format!("{}:{}", bin.display(), acceptance_path()));
        make_args.extend(["SYSTEM_TIG=1", "-o", "test/tools/test-graph"]);
    }
    if cfg!(target_os = "macos") {
        make.args(["-q", "/dev/null"]).args(make_args);
    } else {
        // Linux util-linux script accepts a command string. Paths interpolated
        // into it have already passed safe_path in run_with_input.
        make.args(["-q", "-e", "-c", &make_args.join(" "), "/dev/null"]);
    }
    make.env("K02_TEST_SHELL", "1")
        .env("TEST_OPTS", "verbose")
        .env("HOME", home)
        .env("GIT_CEILING_DIRECTORIES", root)
        .current_dir(source);
    log_status_with_input(
        &mut make,
        &root.join(format!("{name}.log")),
        keep_input_open,
    )
}

fn safe_path(path: &Path) -> bool {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(byte))
}

fn executable(path: &OsStr) -> io::Result<PathBuf> {
    let path = Path::new(path).canonicalize()?;
    require(
        command("/bin/test")
            .arg("-x")
            .arg(&path)
            .arg("-a")
            .arg("-f")
            .arg(&path)
            .status()?,
        "expected executable file",
    )?;
    Ok(path)
}

fn run(args: &[OsString]) -> io::Result<u8> {
    run_with_input(args, false)
}

fn run_with_input(args: &[OsString], keep_input_open: bool) -> io::Result<u8> {
    if !(1..=3).contains(&args.len()) || !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(io::Error::other(
            "macOS/Linux usage: k02 NEW-RUN-DIR [CANDIDATE-TIG [CANDIDATE-TEST-GRAPH]]",
        ));
    }
    let root = Path::new(&args[0]);
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = parent.canonicalize()?.join(
        root.file_name()
            .ok_or_else(|| io::Error::other("expected new run directory"))?,
    );
    if !safe_path(&root) || !safe_path(&env::current_exe()?.canonicalize()?) {
        return Err(io::Error::other(
            "run and runner paths must use only ASCII letters, digits, /._-",
        ));
    }
    let candidate = args.get(1).map(|p| executable(p)).transpose()?;
    let graph = args.get(2).map(|p| executable(p)).transpose()?;
    fs::create_dir(&root)?;

    let archive = root.join("upstream.tar");
    frozen_archive(&archive)?;
    let inventory = command("/usr/bin/git")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(["ls-tree", "-r", "--name-only", UPSTREAM, "--", "test"])
        .output()?;
    require(inventory.status, "list frozen tests")?;
    let inventory = String::from_utf8(inventory.stdout).map_err(io::Error::other)?;
    let mut tests: Vec<_> = inventory.lines().filter(|p| p.ends_with("-test")).collect();
    tests.sort_unstable();
    assert_eq!(tests.len(), 158);
    fs::write(root.join("inventory.txt"), tests.join("\n") + "\n")?;

    let c = root.join("c");
    extract_frozen(&archive, &c)?;
    let baseline_status = run_suite(&root, &c, "c", None, None, keep_input_open)?;
    let rust = root.join("candidate");
    let candidate_status = if let Some(tig) = candidate.as_deref() {
        extract_frozen(&archive, &rust)?;
        Some(run_suite(
            &root,
            &rust,
            "candidate",
            Some(tig),
            graph.as_deref(),
            keep_input_open,
        )?)
    } else {
        None
    };

    let mut tsv = File::create(root.join("results.tsv"))?;
    writeln!(
        tsv,
        "script\tsuite\tstate\tshell_exit\tok\tfail\tskipped_cases\tmatches_c"
    )?;
    let mut success =
        baseline_status.success() && candidate_status.map_or(true, |status| status.success());
    for path in tests {
        let baseline = outcome(&c, path)?;
        let candidate = outcome(&rust, path)?;
        for (suite, result) in [("c", &baseline), ("candidate", &candidate)] {
            let mut state = result.state();
            let matched = if suite == "c" {
                success &= matches!(state, "passed" | "skipped");
                "-".to_owned()
            } else if candidate_status.is_some() {
                let matched = result.matches(&baseline);
                if state == "passed" && result.ok < baseline.ok {
                    state = "not-reached";
                }
                success &= matched;
                matched.to_string()
            } else {
                continue;
            };
            writeln!(
                tsv,
                "{path}\t{suite}\t{}\t{}\t{}\t{}\t{}\t{matched}",
                state,
                result.code.map(|code| code.to_string()).unwrap_or_default(),
                result.ok,
                result.fail,
                result.skipped_cases.len()
            )?;
        }
    }
    Ok(u8::from(!success))
}

fn main() -> std::process::ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = if env::var_os("K02_TEST_SHELL").is_some() && args.len() == 1 {
        test_shell(&args[0])
    } else {
        run(&args)
    };
    match result {
        Ok(code) => code.into(),
        Err(err) => {
            eprintln!("k02: {err}");
            2.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_partial_assertions_cannot_match() {
        let mut result = Outcome {
            code: None,
            ok: 0,
            fail: 0,
            skip: None,
            skipped_cases: vec![],
        };
        assert_eq!(result.state(), "not-run");
        result.code = Some(0);
        assert_eq!(result.state(), "not-reached");
        assert!(!result.matches(&result));
        result.ok = 1;
        let baseline = Outcome { ok: 2, ..result };
        let partial = Outcome {
            skip: None,
            ok: 1,
            skipped_cases: vec![],
            ..baseline
        };
        assert_eq!(partial.state(), "passed");
        assert!(!partial.matches(&baseline));
    }
}
