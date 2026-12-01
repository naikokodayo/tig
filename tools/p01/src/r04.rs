// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use std::collections::BTreeMap;

pub(super) type Scenario = (
    &'static [&'static str],
    Option<Vec<u8>>,
    &'static str,
    Option<(Action, &'static str, &'static str)>,
);

pub(super) fn scenario(name: &str) -> Option<Scenario> {
    let result: Scenario = match name {
        "r04-cross" => (&["refs"], None, "All references", None),
        "r04-tags" => (&["refs", "--tags"], None, "r04-annotated", None),
        "r04-remotes" => (&["refs", "--remotes"], None, "origin/r04-remote", None),
        "r04-replace" => (&["refs", "--all"], None, "r04-other", None),
        "r04-ref-diff" => (
            &["refs", "+2"],
            None,
            "main",
            Some((Action::Key(b'd'), "r04-tip", "+r04-tip")),
        ),
        "r04-replace-diff" => (
            &["refs", "+7"],
            None,
            "r04-other",
            Some((Action::Key(b'd'), "r04-other", "+r04-base")),
        ),
        "r04-reflog-diff" => (
            &["reflog"],
            None,
            "commit: r04-tip",
            Some((Action::Key(b'd'), "commit: r04-tip", "+r04-tip")),
        ),
        "r04-stash-diff" => (
            &["stash", "+2"],
            None,
            "r04-stash-one",
            Some((Action::Key(b'\r'), "r04-stash-two", "+r04-stash-one")),
        ),
        "r04-worktree" => (&["refs", "--branches"], None, "r04-worktree", None),
        "r04-refresh" => (&["refs", "--branches"], None, "r04-worktree", None),
        _ => return None,
    };
    Some(result)
}

fn git(repo: &Path, args: &[&OsStr]) -> io::Result<Vec<u8>> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(output.stdout)
}

fn fixture_git(repo: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    git(repo, &args.iter().map(OsStr::new).collect::<Vec<_>>())
}

fn contents(path: &Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir)? {
            let item = item?;
            let file = item.path();
            let kind = item.file_type()?;
            if kind.is_dir() {
                pending.push(file);
            } else if kind.is_file() {
                files.insert(file.strip_prefix(path).unwrap().into(), fs::read(file)?);
            } else {
                return Err(io::Error::other(format!(
                    "unexpected fixture file {file:?}"
                )));
            }
        }
    }
    Ok(files)
}

pub(super) fn refresh(session: &mut Session, repo: &Path, evidence: &Path) -> io::Result<bool> {
    // Only the fixture driver creates the ref, before the snapshot and R keystroke.
    fixture_git(repo, &["branch", "r04-added"])?;
    let full_fixture = repo.parent().unwrap();
    let before = contents(full_fixture)?;
    let sent = Instant::now();
    session.master.write_all(b"R")?;
    let appeared = session.anchor(sent, "r04-added")?.is_some();
    let unchanged = before == contents(full_fixture)?;
    fs::write(
        evidence.join("read-only.txt"),
        format!("{} files byte-identical: {unchanged}\n", before.len()),
    )?;
    Ok(appeared && unchanged)
}

pub(super) fn cross(session: &mut Session, evidence: &Path) -> io::Result<bool> {
    for (i, (keys, anchor)) in [
        (b"h".as_slice(), "[help"),
        (b":bind generic xy view-refs\r", "r, xy view-refs"),
        (b"q", "All references"),
        (b"s", "? untracked.txt"),
        (b":4\r", "'staged.txt'"),
        (b"\r", "+staged-preview"),
        (b"h", "[help"),
        (b"q", "+staged-preview"),
        (b":view-reflog\r", "commit: main"),
    ]
    .into_iter()
    .enumerate()
    {
        session.master.write_all(keys)?;
        let ready = session.anchor(Instant::now(), anchor)?.is_some();
        fs::write(
            evidence.join(format!("cross-{i}.screen")),
            session.screen.screen().contents(),
        )?;
        if !ready {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn run(binary: &Path, evidence: &Path) -> io::Result<()> {
    fs::create_dir(evidence)?;
    let evidence = evidence.canonicalize()?;
    let binary = binary.canonicalize()?;
    let fixture = evidence.join("fixture");
    let repo = fixture.join("main");
    let linked = fixture.join("linked");
    fs::create_dir_all(&repo)?;
    let git = |args: &[&str]| fixture_git(&repo, args);
    git(&["init", "-q", "-b", "main"])?;
    git(&["config", "user.name", "Tig R04"])?;
    git(&["config", "user.email", "tig-r04@example.invalid"])?;
    for subject in ["r04-base", "r04-other", "r04-tip"] {
        fs::write(repo.join("tracked"), format!("{subject}\n"))?;
        git(&["add", "tracked"])?;
        git(&["commit", "-qm", subject])?;
    }
    git(&["branch", "r04-other", "HEAD^"])?;
    git(&["tag", "-am", "annotated", "r04-annotated", "HEAD~2"])?;
    git(&["update-ref", "refs/remotes/origin/r04-remote", "HEAD"])?;
    for subject in ["r04-stash-one", "r04-stash-two"] {
        fs::write(repo.join("tracked"), format!("r04-tip\n{subject}\n"))?;
        git(&["stash", "push", "-qm", subject])?;
    }
    git(&["replace", "HEAD^", "HEAD~2"])?;
    git(&["pack-refs", "--all"])?;
    git(&[
        "worktree",
        "add",
        "-qb",
        "r04-worktree",
        linked.to_str().unwrap(),
    ])?;
    // APFS rejects a non-UTF-8 filename, but packed ref names are file bytes.
    let packed = repo.join(".git/packed-refs");
    let file = fs::read(&packed)?;
    let header = file.iter().position(|&byte| byte == b'\n').unwrap();
    let head = git(&["rev-parse", "HEAD"])?;
    fs::write(
        &packed,
        [
            b"# pack-refs with: peeled fully-peeled\n".as_slice(),
            &file[header + 1..],
            head.trim_ascii_end(),
            b" refs/heads/r04-byte-\xff\n",
        ]
        .concat(),
    )?;
    fs::write(repo.join("tracked"), b"local unstaged change\n")?;
    fs::write(repo.join("untracked"), b"untracked \xff\n")?;
    let mut passed = true;
    for name in [
        "r04-tags",
        "r04-remotes",
        "r04-replace",
        "r04-ref-diff",
        "r04-replace-diff",
        "r04-reflog-diff",
        "r04-stash-diff",
        "r04-worktree",
        "r04-refresh",
    ] {
        let path = evidence.join(name);
        fs::create_dir(&path)?;
        let before = contents(&fixture)?;
        let worktree = if name == "r04-worktree" {
            &linked
        } else {
            &repo
        };
        let success = measure(&binary, worktree, &path, name)?;
        let screen = fs::read_to_string(path.join("last.screen"))?;
        let filter = match name {
            "r04-tags" => Some(("All tags", ["r04-worktree", "origin/r04-remote"])),
            "r04-remotes" => Some(("All remotes", ["r04-worktree", "r04-annotated"])),
            "r04-worktree" => Some(("All branches", ["r04-annotated", "origin/r04-remote"])),
            _ => None,
        };
        let success = success
            && filter.map_or(true, |(title, excluded)| {
                screen.contains(title) && excluded.iter().all(|name| !screen.contains(name))
            });
        let unchanged = if name == "r04-refresh" {
            success
        } else {
            let unchanged = before == contents(&fixture)?;
            fs::write(
                path.join("read-only.txt"),
                format!("{} files byte-identical: {unchanged}\n", before.len()),
            )?;
            unchanged
        };
        println!("{name}\t{success}\t{unchanged}");
        passed &= success && unchanged;
    }
    if !passed {
        return Err(io::Error::other("R04 PTY acceptance failed"));
    }
    Ok(())
}
