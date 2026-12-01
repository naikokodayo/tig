// SPDX-License-Identifier: GPL-2.0-or-later

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::{Command, ExitCode, ExitStatus, Stdio};

const DEFAULT_COMMITS: u32 = 100_000;
const DEFAULT_HEAD: &str = "ccd66125f4ab62ca27320d1422ad0ed6754dc1b7";
const SEED: u64 = 0x6a09_e667_f3bc_c909;
const EPOCH: u64 = 1_700_000_000;
const DIFF_LINES: usize = 4096;

fn generate(out: &mut impl Write, count: u32) -> io::Result<()> {
    let mut state = SEED;
    let mut main = 0;
    writeln!(out, "feature done")?;
    for mark in 1..=count {
        // A side commit starts at the first main commit of each complete group.
        let side = mark % 1000 == 3 && mark < count;
        let merge = mark % 1000 == 4;
        let branch = if side { "side" } else { "main" };
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let content = format!("{mark:08} {state:016x}\n");
        if side {
            let blob = u64::from(count) + u64::from(mark);
            writeln!(out, "blob\nmark :{blob}\ndata {}\n{content}", content.len())?;
        }
        let timestamp = EPOCH + u64::from(mark - 1);
        let message = format!("Fixture commit {mark}");
        writeln!(out, "commit refs/heads/{branch}\nmark :{mark}")?;
        writeln!(
            out,
            "committer Fixture <fixture@example.invalid> {timestamp} +0000"
        )?;
        writeln!(out, "data {}\n{message}", message.len())?;
        if side {
            writeln!(out, "from :{}", mark - 2)?;
        } else if main != 0 {
            writeln!(out, "from :{main}")?;
        }
        if merge {
            writeln!(out, "merge :{}", mark - 1)?;
        }
        if side {
            writeln!(
                out,
                "M 100644 :{} side.txt",
                u64::from(count) + u64::from(mark)
            )?;
        } else {
            writeln!(
                out,
                "M 100644 inline main.txt\ndata {}\n{content}",
                content.len()
            )?;
        }
        if merge {
            writeln!(
                out,
                "M 100644 :{} side.txt",
                u64::from(count) + u64::from(mark - 1)
            )?;
        }
        if mark == count {
            writeln!(out, "M 100644 inline long-diff.txt\ndata <<END")?;
            for line in 1..=DIFF_LINES {
                writeln!(out, "line {line:04} {state:016x} end")?;
            }
            writeln!(out, "END")?;
        }
        writeln!(out)?;
        if !side {
            main = mark;
        }
    }
    writeln!(out, "done")?;
    out.flush()
}

fn git(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("TMPDIR", "/tmp")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    command
}

fn check_git(operation: &str, status: ExitStatus) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "git {operation} failed ({status})"
        )))
    }
}

fn git_output(repo: &Path, args: &[&str]) -> io::Result<String> {
    let output = git(repo, args).output()?;
    check_git(args[0], output.status)?;
    let output = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    Ok(output.trim_end_matches('\n').to_owned())
}

fn create_repo(repo: &Path, count: u32) -> io::Result<()> {
    fs::create_dir(repo)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", repo.display())))?;
    check_git(
        "init",
        git(
            repo,
            &[
                "init",
                "--quiet",
                "--template=",
                "--initial-branch=main",
                "--object-format=sha1",
            ],
        )
        .status()?,
    )?;
    let mut import = git(repo, &["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()?;
    let generated = generate(&mut BufWriter::new(import.stdin.take().unwrap()), count);
    check_git("fast-import", import.wait()?)?;
    generated?;
    check_git(
        "reset",
        git(repo, &["reset", "--hard", "--quiet", "HEAD"]).status()?,
    )?;

    let commits = git_output(repo, &["rev-list", "--count", "HEAD"])?;
    let merges = git_output(
        repo,
        &[
            "rev-list",
            "--count",
            "--min-parents=2",
            "--max-parents=2",
            "HEAD",
        ],
    )?;
    let diffstat = git_output(
        repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "HEAD^1",
            "HEAD",
            "--",
            "long-diff.txt",
        ],
    )?;
    let head = git_output(repo, &["rev-parse", "HEAD"])?;
    let blob = git_output(repo, &["rev-parse", "HEAD:long-diff.txt"])?;
    if commits != count.to_string()
        || merges != ((count - 4) / 1000 + 1).to_string()
        || diffstat != format!("{DIFF_LINES}\t0\tlong-diff.txt")
        || (count == DEFAULT_COMMITS && head != DEFAULT_HEAD)
    {
        return Err(io::Error::other(format!(
            "fixture verification failed (commits={commits}, merges={merges}, diff={diffstat}, HEAD={head})"
        )));
    }
    let version = git_output(repo, &["--version"])?;
    let mut out = io::stdout().lock();
    writeln!(out, "schema=p03-large-fixture-v1\n{version}")?;
    writeln!(
        out,
        "commits={commits}\nmerges={merges}\nlong_diff_numstat={diffstat}"
    )?;
    writeln!(out, "HEAD={head}\nlong_diff_blob={blob}")?;
    out.flush()
}

fn parse_count(arg: Option<&OsStr>) -> Option<u32> {
    match arg {
        None => Some(DEFAULT_COMMITS),
        Some(arg) => arg
            .to_str()?
            .parse::<u32>()
            .ok()
            .filter(|&count| count >= 4),
    }
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let (repo, count) = if first.as_deref() == Some(OsStr::new("--repo")) {
        let repo = args.next();
        let count = args.next();
        let count = repo.as_ref().and_then(|_| parse_count(count.as_deref()));
        (repo, count)
    } else {
        (None, parse_count(first.as_deref()))
    };
    let Some(count) = count.filter(|_| args.next().is_none()) else {
        eprintln!("usage: large-fixture [commits >= 4] > fixture.fi");
        eprintln!("       large-fixture --repo NEW_REPO [commits >= 4]");
        return ExitCode::FAILURE;
    };
    let result = match repo {
        Some(repo) => create_repo(Path::new(&repo), count),
        None => generate(&mut BufWriter::new(io::stdout().lock()), count),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("large-fixture: {error}");
            ExitCode::FAILURE
        }
    }
}
