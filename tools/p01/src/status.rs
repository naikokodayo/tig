// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

fn git(repo: &Path, args: &[&OsStr]) -> io::Result<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&out.stderr)))
    }
}

pub(super) fn fixture(repo: &Path) -> io::Result<()> {
    fs::create_dir(repo)?;
    let git = |args: &[&str]| git(repo, &args.iter().map(OsStr::new).collect::<Vec<_>>());
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "r05@example.invalid"])?;
    git(&["config", "user.name", "R05"])?;
    git(&["config", "core.fsmonitor", "false"])?;
    git(&["config", "commit.gpgsign", "false"])?;
    fs::write(repo.join("staged.txt"), b"base\n")?;
    fs::write(repo.join("unstaged.txt"), b"base\n")?;
    fs::write(repo.join("original.txt"), b"rename base\n")?;
    fs::write(repo.join("conflict.txt"), b"base\n")?;
    git(&["add", "."])?;
    git(&["commit", "-m", "r05-base"])?;
    git(&["checkout", "-b", "side"])?;
    fs::write(repo.join("conflict.txt"), b"side\n")?;
    git(&["commit", "-am", "side"])?;
    git(&["checkout", "main"])?;
    fs::write(repo.join("conflict.txt"), b"main\n")?;
    git(&["commit", "-am", "main"])?;
    let merge = git(&["merge", "side"]);
    if merge.is_ok() {
        return Err(io::Error::other("fixture merge did not conflict"));
    }
    git(&["mv", "original.txt", "renamed.txt"])?;
    fs::write(repo.join("staged.txt"), b"staged-preview\n")?;
    git(&["add", "staged.txt"])?;
    fs::write(repo.join("unstaged.txt"), b"unstaged-preview\n")?;
    fs::write(repo.join("untracked.txt"), b"untracked-preview\n")?;

    Ok(())
}

pub(super) fn byte_fixture(repo: &Path) -> io::Result<()> {
    fixture(repo)?;
    let path = OsString::from_vec(b"byte\xff\n".to_vec());
    let head = git(
        repo,
        &[OsStr::new("rev-parse"), OsStr::new("HEAD:conflict.txt")],
    )?;
    let head = head.strip_suffix(b"\n").unwrap_or(&head);
    git(
        repo,
        &[
            OsStr::new("update-index"),
            OsStr::new("--add"),
            OsStr::new("--cacheinfo"),
            OsStr::new("100644"),
            OsStr::from_bytes(head),
            &path,
        ],
    )?;
    Ok(())
}

pub(super) fn snapshot(repo: &Path, path: &Path) -> io::Result<()> {
    fn walk(root: &Path, path: &Path, output: &mut impl Write) -> io::Result<()> {
        let mut entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_unstable_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                walk(root, &path, output)?;
            } else {
                let relative = path.strip_prefix(root).unwrap().as_os_str().as_bytes();
                let bytes = fs::read(&path)?;
                let meta = fs::metadata(&path)?;
                writeln!(
                    output,
                    "{relative:?}\t{}\t{:?}",
                    meta.permissions().mode(),
                    meta.modified()?
                )?;
                output.write_all(&bytes.len().to_be_bytes())?;
                output.write_all(&bytes)?;
            }
        }
        Ok(())
    }
    walk(repo, repo, &mut File::create(path)?)
}

pub(super) fn steps(session: &mut Session, scenario: &str, evidence: &Path) -> io::Result<bool> {
    let first = session.screen.screen().contents();
    let mut passed = match scenario {
        "r05" => [
            "R renamed.txt",
            "M staged.txt",
            "U conflict.txt",
            "M unstaged.txt",
            "? untracked.txt",
        ]
        .iter()
        .all(|text| first.contains(text)),
        "r05-filter" => !first.contains("conflict.txt") && !first.contains("untracked.txt"),
        _ => true,
    };
    let actions: &[(&[u8], &str, &str)] = match scenario {
        "r05" => &[
            (b":2\r", "all files", "+staged-preview"),
            (b":3\r", "'renamed.txt'", "rename to renamed.txt"),
            (b":4\r", "'staged.txt'", "+staged-preview"),
            (b":6\r", "'conflict.txt'", "diff --cc conflict.txt"),
            (b":7\r", "'unstaged.txt'", "+unstaged-preview"),
            (b":9\r", "'untracked.txt'", "untracked-preview"),
        ],
        "r05-filter" => &[(b":5\r", "'unstaged.txt'", "+unstaged-preview")],
        _ => &[(b":3\r", "'byte", "+main")],
    };
    for (i, (keys, selected, expected)) in actions.iter().enumerate() {
        session.master.write_all(keys)?;
        passed &= session.anchor(Instant::now(), selected)?.is_some();
        session.master.write_all(b"\r")?;
        let ready = session.anchor(Instant::now(), expected)?.is_some();
        let screen = session.screen.screen().contents();
        fs::write(evidence.join(format!("status-{i}.screen")), &screen)?;
        if !ready {
            eprintln!("missing {:?} after {:?}\n{screen}", expected, keys);
            return Ok(false);
        }
        session.master.write_all(b"q")?;
        passed &= session
            .wait_for(Instant::now(), |screen| {
                screen.contains("Untracked files:") && !screen.contains("[stage")
            })?
            .is_some();
    }
    if scenario == "r05-filter" {
        for (index, (keys, expected)) in [
            (b":toggle file-filter\r".as_slice(), "U conflict.txt"),
            (b":toggle status-show-untracked-files\r", "(not shown)"),
        ]
        .into_iter()
        .enumerate()
        {
            session.master.write_all(keys)?;
            passed &= session.anchor(Instant::now(), expected)?.is_some();
            fs::write(
                evidence.join(format!("filter-{index}.screen")),
                session.screen.screen().contents(),
            )?;
        }
    }
    Ok(passed)
}
