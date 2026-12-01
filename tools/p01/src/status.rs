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

pub(super) fn main_refresh(
    session: &mut Session,
    repo: &Path,
    evidence: &Path,
) -> io::Result<bool> {
    while session.read(20)? {}
    let bytes = session.transcript.len();
    let idle = Instant::now();
    while idle.elapsed() < Duration::from_millis(2200) {
        session.read(40)?;
    }
    let emitted = session.transcript.len() - bytes;
    fs::write(evidence.join("idle-bytes.txt"), format!("{emitted}\n"))?;
    git(repo, &["add", "--", "unstaged.txt"].map(OsStr::new))?;
    let refreshed = session.anchor(Instant::now(), "Staged changes")?.is_some();
    fs::write(
        evidence.join("periodic.screen"),
        session.screen.screen().contents(),
    )?;
    session.master.write_all(b"\r")?;
    let staged = session
        .anchor(Instant::now(), "+unstaged-preview")?
        .is_some();
    Ok(emitted == 0 && refreshed && staged)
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

pub(super) fn write_fixture(repo: &Path) -> io::Result<()> {
    fixture(repo)?;
    let git = |args: &[&str]| git(repo, &args.iter().map(OsStr::new).collect::<Vec<_>>());
    fs::write(repo.join("binary[1]"), b"\0old\xff")?;
    fs::write(repo.join("mode.txt"), b"mode\n")?;
    fs::write(repo.join("text.txt"), b"one\nold\nctx\nlast")?;
    git(&["add", "--", "binary[1]", "mode.txt", "text.txt"])?;
    let index = repo.join(".git/write-base");
    let run = |args: &[&str]| -> io::Result<Vec<u8>> {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_INDEX_FILE", &index)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(io::Error::other(String::from_utf8_lossy(&out.stderr)))
        }
    };
    run(&["read-tree", "HEAD"])?;
    run(&["add", "--", "binary[1]", "mode.txt", "text.txt"])?;
    let tree = run(&["write-tree"])?;
    let tree = std::str::from_utf8(&tree).unwrap().trim();
    let head = git(&["rev-parse", "HEAD"])?;
    let head = std::str::from_utf8(&head).unwrap().trim();
    let commit = git(&["commit-tree", tree, "-p", head, "-m", "w01 base"])?;
    git(&[
        "update-ref",
        "HEAD",
        std::str::from_utf8(&commit).unwrap().trim(),
        head,
    ])?;
    fs::remove_file(index)?;
    fs::write(repo.join("binary[1]"), b"\0new\xff")?;
    fs::write(repo.join("binary1"), b"must stay untracked\n")?;
    fs::set_permissions(repo.join("mode.txt"), fs::Permissions::from_mode(0o755))?;
    fs::write(repo.join("text.txt"), b"one\nnew\nctx\nLAST")?;
    Ok(())
}

pub(super) fn write_steps(session: &mut Session, repo: &Path, evidence: &Path) -> io::Result<bool> {
    fn wait(session: &mut Session, expected: &str) -> io::Result<()> {
        while session.read(0)? {}
        if !session.screen.screen().contents().contains(expected)
            && session.anchor(Instant::now(), expected)?.is_none()
        {
            return Err(io::Error::other(format!(
                "Expected {expected:?}\n{}",
                session.screen.screen().contents()
            )));
        }
        Ok(())
    }
    fn select(session: &mut Session, line: &str, hint: &str) -> io::Result<()> {
        let group = if hint.starts_with("Press u to unstage") {
            Some("Changes to be committed:")
        } else if hint.ends_with("for addition") {
            Some("Untracked files:")
        } else if hint.starts_with("Press u to stage") {
            Some("Changes not staged for commit:")
        } else {
            None
        };
        let row_at = |screen: &str| {
            let first = if group.is_some() {
                screen
                    .lines()
                    .position(|text| text.trim_end() == "Merging main")?
            } else {
                1
            };
            let mut heading = None;
            screen.lines().enumerate().find_map(|(row, text)| {
                let text = text.trim_end();
                if matches!(
                    text,
                    "Changes to be committed:"
                        | "Changes not staged for commit:"
                        | "Untracked files:"
                ) {
                    heading = Some(text);
                }
                (text == line && heading == group && row >= first).then(|| row - first + 1)
            })
        };
        let started = Instant::now();
        let (row, screen) = loop {
            while session.read(30)? {}
            let screen = session.screen.screen().contents();
            if let Some(row) = row_at(&screen) {
                break (row, screen);
            }
            if session
                .wait_for(started, |screen| row_at(screen).is_some())?
                .is_none()
            {
                return Err(io::Error::other(format!(
                    "Missing row {line:?}\n{}",
                    session.screen.screen().contents()
                )));
            }
        };
        let selected = format!("{hint} line {row} of");
        if !screen.contains(&selected) {
            session.master.write_all(format!(":{}\r", row).as_bytes())?;
            wait(session, &selected)?;
        }
        // A parsed diff batch can render just before its Git completion event.
        while session.read(30)? {}
        Ok(())
    }
    let git = |args: &[&str]| git(repo, &args.iter().map(OsStr::new).collect::<Vec<_>>());
    let stages = || git(&["ls-files", "--stage", "-z"]);
    let hashes = || {
        git(&[
            "hash-object",
            "--no-filters",
            "--",
            "binary[1]",
            "binary1",
            "conflict.txt",
            "mode.txt",
            "renamed.txt",
            "staged.txt",
            "text.txt",
            "unstaged.txt",
            "untracked.txt",
        ])
    };
    let conflict = git(&["ls-files", "--unmerged", "-z"])?;
    let before = stages()?;
    let hashes_before = hashes()?;
    let record = |name: &str| -> io::Result<()> {
        fs::write(evidence.join(format!("{name}.index")), stages()?)?;
        fs::write(evidence.join(format!("{name}.hashes")), hashes()?)?;
        assert_eq!(
            git(&["ls-files", "--unmerged", "-z"])?,
            conflict,
            "{name}: conflict stages"
        );
        Ok(())
    };
    record("before")?;

    select(
        session,
        "M binary[1]",
        "Press u to stage 'binary[1]' for commit",
    )?;
    let lock = repo.join(".git/index.lock");
    fs::write(&lock, b"owned by another writer")?;
    session.master.write_all(b"u")?;
    wait(session, "File exists")?;
    assert_eq!(fs::read(&lock)?, b"owned by another writer");
    assert_eq!(stages()?, before);
    assert_eq!(hashes()?, hashes_before);
    record("locked")?;
    fs::remove_file(lock)?;

    select(
        session,
        "M binary[1]",
        "Press u to stage 'binary[1]' for commit",
    )?;
    session.master.write_all(b"u")?;
    wait(session, "Press u to unstage 'binary[1]' for commit")?;
    assert_eq!(git(&["show", ":binary[1]"])?, b"\0new\xff");
    assert!(git(&["ls-files", "--", "binary1"])?.is_empty());
    assert_eq!(hashes()?, hashes_before);
    record("binary-staged")?;
    session.master.write_all(b"u")?;
    wait(session, "Press u to stage 'binary[1]' for commit")?;
    assert_eq!(stages()?, before);
    record("binary-unstaged")?;

    session.master.write_all(b"!")?;
    wait(session, "[y/N]")?;
    session.master.write_all(b"n")?;
    wait(session, "Press u to stage 'binary[1]' for commit")?;
    assert_eq!(hashes()?, hashes_before);
    session.master.write_all(b"!")?;
    wait(session, "[y/N]")?;
    fs::write(repo.join("binary[1]"), b"\0newer\xff")?;
    let stale_hashes = hashes()?;
    session.master.write_all(b"y")?;
    wait(session, "Selected changes are stale")?;
    assert_eq!(hashes()?, stale_hashes);
    assert_eq!(stages()?, before);
    record("stale")?;
    select(
        session,
        "M binary[1]",
        "Press u to stage 'binary[1]' for commit",
    )?;
    session.master.write_all(b"!")?;
    wait(session, "[y/N]")?;
    session.master.write_all(b"y")?;
    if session
        .wait_for(Instant::now(), |screen| {
            screen.contains("? untracked.txt")
                && fs::read(repo.join("binary[1]")).is_ok_and(|bytes| bytes == b"\0old\xff")
        })?
        .is_none()
    {
        return Err(io::Error::other(format!(
            "binary discard did not finish\n{}",
            session.screen.screen().contents()
        )));
    }
    assert_eq!(fs::read(repo.join("binary[1]"))?, b"\0old\xff");
    assert_eq!(stages()?, before);
    record("binary-discarded")?;

    select(
        session,
        "M mode.txt",
        "Press u to stage 'mode.txt' for commit",
    )?;
    session.master.write_all(b"u")?;
    wait(session, "Press u to unstage 'mode.txt' for commit")?;
    assert!(git(&["ls-files", "--stage", "mode.txt"])?.starts_with(b"100755 "));
    record("mode-staged")?;
    session.master.write_all(b"u")?;
    wait(session, "Press u to stage 'mode.txt' for commit")?;
    assert!(git(&["ls-files", "--stage", "mode.txt"])?.starts_with(b"100644 "));
    session.master.write_all(b"!")?;
    wait(session, "[y/N]")?;
    session.master.write_all(b"y")?;
    let reverted = session.wait_for(Instant::now(), |screen| {
        screen.contains("? untracked.txt")
            && fs::metadata(repo.join("mode.txt"))
                .is_ok_and(|file| file.permissions().mode() & 0o111 == 0)
    })?;
    if reverted.is_none() {
        return Err(io::Error::other(format!(
            "mode discard did not finish\n{}",
            session.screen.screen().contents()
        )));
    }
    assert_eq!(
        fs::metadata(repo.join("mode.txt"))?.permissions().mode() & 0o111,
        0
    );
    record("mode-discarded")?;

    select(
        session,
        "R renamed.txt",
        "Press u to unstage 'renamed.txt' for commit",
    )?;
    session.master.write_all(b"u")?;
    wait(session, "? renamed.txt")?;
    assert_eq!(git(&["show", ":original.txt"])?, b"rename base\n");
    assert!(git(&["ls-files", "--", "renamed.txt"])?.is_empty());
    assert_eq!(fs::read(repo.join("renamed.txt"))?, b"rename base\n");
    record("rename-unstaged")?;
    select(
        session,
        "? renamed.txt",
        "Press u to stage 'renamed.txt' for addition",
    )?;
    session.master.write_all(b"u")?;
    wait(session, "A renamed.txt")?;
    assert_eq!(git(&["show", ":renamed.txt"])?, b"rename base\n");
    record("rename-destination-added")?;

    select(
        session,
        "D original.txt",
        "Press u to stage 'original.txt' for commit",
    )?;
    session.master.write_all(b"u")?;
    wait(session, "R renamed.txt")?;
    assert!(git(&["diff", "--cached", "--name-status", "-M"])?
        .windows(b"R100\toriginal.txt\trenamed.txt".len())
        .any(|line| line == b"R100\toriginal.txt\trenamed.txt"));
    record("rename-staged")?;

    select(
        session,
        "M text.txt",
        "Press u to stage 'text.txt' for commit",
    )?;
    session.master.write_all(b":view-stage\r")?;
    wait(session, "+LAST")?;
    select(session, "-old", "Unstaged changes to 'text.txt'")?;
    session.master.write_all(b"2")?;
    if session
        .wait_for(Instant::now(), |screen| {
            screen.contains("+LAST")
                && screen.contains("1 insertion(+), 1 deletion(-)")
                && !screen.lines().any(|line| line.trim_end() == "-old")
                && git(&["show", ":text.txt"]).is_ok_and(|index| index == b"one\nnew\nctx\nlast")
        })?
        .is_none()
    {
        return Err(io::Error::other(format!(
            "part stage did not finish\n{}",
            session.screen.screen().contents()
        )));
    }
    assert_eq!(git(&["show", ":text.txt"])?, b"one\nnew\nctx\nlast");
    record("part-staged")?;
    select(session, "+LAST", "Unstaged changes to 'text.txt'")?;
    session.master.write_all(b"u")?;
    wait(session, "[status*]")?;
    select(
        session,
        "M text.txt",
        "Press u to unstage 'text.txt' for commit",
    )?;
    assert_eq!(git(&["show", ":text.txt"])?, b"one\nnew\nctx\nLAST");
    record("hunk-staged")?;
    session.master.write_all(b":view-stage\r")?;
    wait(session, "+LAST")?;
    select(session, "+new", "Staged changes to 'text.txt'")?;
    session.master.write_all(b"1")?;
    if session
        .wait_for(Instant::now(), |screen| {
            screen.contains("+LAST")
                && !screen.lines().any(|line| line.trim_end() == "+new")
                && git(&["show", ":text.txt"]).is_ok_and(|index| index == b"one\nctx\nLAST")
        })?
        .is_none()
    {
        return Err(io::Error::other(format!(
            "line unstage did not finish\n{}",
            session.screen.screen().contents()
        )));
    }
    assert_eq!(git(&["show", ":text.txt"])?, b"one\nctx\nLAST");
    assert_eq!(fs::read(repo.join("text.txt"))?, b"one\nnew\nctx\nLAST");
    record("line-unstaged")?;
    session.master.write_all(b"q")?;
    wait(session, "[status*]")?;
    select(
        session,
        "M text.txt",
        "Press u to stage 'text.txt' for commit",
    )?;
    session.master.write_all(b":view-stage\r")?;
    wait(session, "+new")?;
    select(session, "+new", "Unstaged changes to 'text.txt'")?;
    let after_line = stages()?;
    session.master.write_all(b"!")?;
    wait(session, "[y/N]")?;
    session.master.write_all(b"y")?;
    if session
        .wait_for(Instant::now(), |screen| {
            screen.contains("[status*]")
                && !screen.contains("[stage")
                && fs::read(repo.join("text.txt")).is_ok_and(|bytes| bytes == b"one\nctx\nLAST")
        })?
        .is_none()
    {
        return Err(io::Error::other(format!(
            "hunk discard did not finish\n{}",
            session.screen.screen().contents()
        )));
    }
    assert_eq!(fs::read(repo.join("text.txt"))?, b"one\nctx\nLAST");
    assert_eq!(stages()?, after_line);
    record("hunk-discarded")?;

    fs::write(repo.join("text.txt"), b"one\nctx\noutside")?;
    session.master.write_all(b":refresh\r")?;
    select(
        session,
        "M text.txt",
        "Press u to stage 'text.txt' for commit",
    )?;
    session.master.write_all(b":view-stage\r")?;
    select(session, "+outside", "Unstaged changes to 'text.txt'")?;
    fs::write(repo.join("text.txt"), b"one\nctx\nchanged")?;
    let replaced = hashes()?;
    session.master.write_all(b"u")?;
    wait(session, "Selected changes are stale")?;
    assert_eq!(stages()?, after_line);
    assert_eq!(hashes()?, replaced);
    record("stale-patch")?;
    Ok(true)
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
