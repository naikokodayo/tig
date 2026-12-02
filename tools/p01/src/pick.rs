// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const FIRST: &[u8] = b"first-pick";
const SECOND: &[u8] = b"second-pick";
const ENTER: &[u8] = b"\r";
const QUIT: &[u8] = b"q";
const LEAVE: &[u8] = b"\x1b[?1049l";
const DATE: &str = "2025-01-01T00:00:00+00:00";

fn git(repo: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = w02::fixture_git(repo)
        .env("GIT_AUTHOR_DATE", DATE)
        .env("GIT_COMMITTER_DATE", DATE)
        .args(["-c", "user.name=Tester", "-c", "user.email=t@example.org"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr)));
    }
    Ok(output.stdout)
}

#[derive(Default)]
struct Case<'a> {
    args: &'a [&'a str],
    stdin: Option<&'a [u8]>,
    keys: &'a [(&'a [u8], &'a [u8])],
    extra: &'a [(&'a str, &'a str)],
    stderr: Option<&'a [u8]>,
    stdout: &'a [u8],
    alternate: Option<&'a Path>,
    ordinary: bool,
}

struct Runner<'a> {
    evidence: PathBuf,
    program: &'a Path,
    path: OsString,
    home: &'a Path,
    xdg: &'a Path,
    frozen: bool,
}

fn modes(tio: &libc::termios) -> String {
    format!(
        "{:?}\n",
        (
            tio.c_iflag,
            tio.c_oflag,
            tio.c_cflag,
            tio.c_lflag,
            tio.c_ispeed,
            tio.c_ospeed,
            tio.c_cc
        )
    )
}

impl Runner<'_> {
    fn case(&self, name: &str, cwd: &Path, case: Case<'_>) -> io::Result<()> {
        let evidence = self.evidence.join(name);
        fs::create_dir(&evidence)?;
        let (master, slave) = pty()?;
        let before = termios(&slave)?;
        let (control, peer) = UnixStream::pair()?;
        control.set_nonblocking(true)?;
        if let Some(input) = case.stdin {
            fs::write(evidence.join("stdin"), input)?;
        }
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("--supervise")
            .arg(peer.as_raw_fd().to_string())
            .arg(
                if self.frozen && case.stdin.is_none() && !case.keys.is_empty() {
                    "--pick-tty-stderr"
                } else {
                    "--pick-io"
                },
            )
            .arg(&evidence)
            .arg(case.alternate.unwrap_or(self.program))
            .args(case.args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", &self.path)
            .env("HOME", self.home)
            .env("XDG_CONFIG_HOME", self.xdg)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("TIGRC_SYSTEM", "")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C")
            .envs(case.extra.iter().copied())
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave.try_clone()?);

        let (mut session, started) = spawn_session(
            command,
            master,
            control,
            peer,
            Duration::from_secs(10),
            false,
        )?;
        let mut pending = case.keys.iter();
        let mut next = pending.next();
        let mut offset = 0;
        let result = loop {
            session.read(10)?;
            if let Some((marker, keys)) = next {
                if let Some(at) = session.transcript[offset..]
                    .windows(marker.len())
                    .position(|window| window == *marker)
                {
                    offset += at + marker.len();
                    session.master.write_all(keys)?;
                    next = pending.next();
                }
            }
            if let Some(status) = session.exit()? {
                while session.read(0)? {}
                break Some(status);
            }
            if started.elapsed() >= session.limit {
                break None;
            }
        };
        fs::write(evidence.join("tty"), &session.transcript)?;
        let status = result.ok_or_else(|| io::Error::other(format!("{name}: timed out")))?;
        let after = termios(&slave)?;
        fs::write(
            evidence.join("termios"),
            [modes(&before), modes(&after)].concat(),
        )?;
        fs::write(evidence.join("wait"), format!("{}\n", status.into_raw()))?;
        let stdout = fs::read(evidence.join("stdout"))?;
        let stderr = fs::read(evidence.join("stderr"))?;
        assert!(
            tty_restored(&before, &after),
            "{name}: terminal modes changed"
        );
        assert_eq!(stdout, case.stdout, "{name}: stdout");
        let code = i32::from(!case.ordinary && case.stdout.is_empty());
        assert_eq!(status.code(), Some(code), "{name}: stderr = {stderr:?}");
        assert_eq!(status.into_raw(), code << 8, "{name}: raw wait status");
        if let Some(expected) = case.stderr {
            assert_eq!(stderr, expected, "{name}: stderr");
        }
        if !case.keys.is_empty() {
            assert!(
                next.is_none()
                    && session
                        .transcript
                        .windows(LEAVE.len())
                        .any(|window| window == LEAVE),
                "{name}: PTY actions or restoration missing"
            );
        }
        if let Some(oid) = case.stdout.strip_suffix(b"\n") {
            assert!(
                !stderr.windows(oid.len()).any(|window| window == oid),
                "{name}: OID in stderr"
            );
        }
        println!(
            "{} {name}: wait={} stdout={} stderr={} tty={} termios=restored",
            if self.frozen { "C" } else { "Rust" },
            status.into_raw(),
            stdout.len(),
            stderr.len(),
            session.transcript.len()
        );
        Ok(())
    }
}

pub(super) fn editor() -> io::Result<()> {
    assert!((0..3).all(|fd| unsafe { libc::isatty(fd) } == 1));
    println!("editor-tty-ready");
    Ok(())
}

pub(super) fn native(binary: &Path, repo: &Path, evidence: &Path) -> io::Result<()> {
    let binary = binary.canonicalize()?;
    let repo = repo.canonicalize()?;
    fs::create_dir(evidence)?;
    let evidence = evidence.canonicalize()?;
    let home = evidence.join("home");
    fs::create_dir(&home)?;
    let oid = git(&repo, &["rev-parse", "HEAD"])?;
    Runner {
        evidence,
        program: &binary,
        path: "/usr/bin:/bin".into(),
        home: &home,
        xdg: &home,
        frozen: false,
    }
    .case(
        "select",
        &repo,
        Case {
            keys: &[(b"p01-small", ENTER)],
            stdout: &oid,
            ..Case::default()
        },
    )
}

pub(super) fn run(
    wrapper: &Path,
    c_bin: &Path,
    candidate: &Path,
    compat: &Path,
    root: &Path,
) -> io::Result<()> {
    let wrapper = wrapper.canonicalize()?;
    let c_bin = c_bin.canonicalize()?;
    let candidate = candidate.canonicalize()?;
    let compat = compat.canonicalize()?;
    fs::create_dir(root)?;
    let root = root.canonicalize()?;
    let repo = root.join("repo");
    let home = root.join("home");
    let empty = root.join("empty");
    let xdg = root.join("xdg");
    let worktree = root.join("work tree");
    let superproject = root.join("super");
    for path in [&repo, &home, &empty, &superproject, &xdg.join("tig")] {
        fs::create_dir_all(path)?;
    }
    git(&repo, &["init", "-q", "-b", "main", "--object-format=sha1"])?;
    for subject in ["first-pick", "second-pick"] {
        fs::write(repo.join("path with spaces"), subject)?;
        git(&repo, &["add", "--", "path with spaces"])?;
        git(&repo, &["commit", "-qm", subject])?;
    }
    let first = git(&repo, &["rev-parse", "HEAD~1"])?;
    let second = git(&repo, &["rev-parse", "HEAD"])?;
    assert_ne!(first, second);
    for oid in [&first, &second] {
        assert_eq!(oid.len(), 41);
        assert!(oid[..40].iter().all(u8::is_ascii_hexdigit));
        assert_eq!(oid[40], b'\n');
    }
    let repo_path = repo
        .to_str()
        .ok_or_else(|| io::Error::other("fixture path is not UTF-8"))?;
    let worktree_path = worktree.to_str().unwrap();
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", worktree_path, "HEAD"],
    )?;
    git(&superproject, &["init", "-q"])?;
    git(
        &superproject,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            repo_path,
            "sub dir",
        ],
    )?;
    fs::write(home.join(".tigrc"), "bind main <Enter> quit\n")?;
    fs::write(xdg.join("tig/config"), "bind main q move-down\n")?;
    let script = root.join("select-script");
    fs::write(&script, "<Enter>\n")?;
    let custom = root.join("custom-tigrc");
    fs::write(&custom, "bind main x quit\n")?;
    let raw = git(&repo, &["log", "--pretty=raw", "-1"])?;
    let ordinary = candidate.with_file_name("tig");
    let current_exe = std::env::current_exe()?;
    let editor = format!("'{}' --pick-editor", current_exe.display());
    let local = repo.join("untracked");
    let select = &[(SECOND, ENTER)];
    let cancel = &[(SECOND, QUIT)];
    let pager = &[(b"pager-input".as_slice(), QUIT)];
    let a = &[(FIRST, ENTER)];
    for (side, program, bin) in [
        ("c", &wrapper, c_bin.as_path()),
        ("rust", &candidate, candidate.parent().unwrap()),
    ] {
        let runner = Runner {
            evidence: root.join(side),
            program,
            path: std::env::join_paths([bin, Path::new("/usr/bin"), Path::new("/bin")])
                .map_err(io::Error::other)?,
            home: &home,
            xdg: &xdg,
            frozen: side == "c",
        };
        fs::create_dir(&runner.evidence)?;
        let selected = || Case {
            keys: select,
            stdout: &second,
            ..Case::default()
        };
        let selected_a = || Case {
            keys: a,
            stdout: &first,
            ..Case::default()
        };
        runner.case(
            "select",
            &repo,
            Case {
                stderr: Some(b""),
                ..selected()
            },
        )?;
        runner.case(
            "cancel",
            &repo,
            Case {
                keys: cancel,
                stderr: (!runner.frozen).then_some(b"\n"),
                ..Case::default()
            },
        )?;
        for (name, cwd, args, message) in [
            (
                "no-repo",
                empty.as_path(),
                [].as_slice(),
                b"tig: Not a git repository\n".as_slice(),
            ),
            (
                "bad-revision",
                &repo,
                ["absent-revision"].as_slice(),
                b"tig: No revisions match the given arguments.\n".as_slice(),
            ),
            (
                "bad-directory",
                &repo,
                ["-C", "missing"].as_slice(),
                b"tig: Failed to change directory to missing\n".as_slice(),
            ),
        ] {
            runner.case(
                name,
                cwd,
                Case {
                    args,
                    stderr: Some(message),
                    ..Case::default()
                },
            )?;
        }
        for (name, cwd, args, stdin) in [
            (
                "git-args",
                &empty,
                [
                    "-C",
                    repo_path,
                    "HEAD~1",
                    "--max-count=1",
                    "--",
                    "path with spaces",
                ]
                .as_slice(),
                None,
            ),
            ("initial-line", &repo, ["+2"].as_slice(), None),
            (
                "git-stdin",
                &repo,
                ["--stdin"].as_slice(),
                Some(b"HEAD~1\n".as_slice()),
            ),
        ] {
            runner.case(
                name,
                cwd,
                Case {
                    args,
                    stdin,
                    ..selected_a()
                },
            )?;
        }
        let trace = runner.evidence.join("classification.trace");
        runner.case(
            "implicit-path",
            &empty,
            Case {
                args: &[
                    "-C",
                    repo_path,
                    "HEAD~1",
                    "--max-count=1",
                    "path with spaces",
                ],
                extra: &[("TIG_TRACE", trace.to_str().unwrap())],
                ..selected_a()
            },
        )?;
        if !runner.frozen {
            let trace = fs::read_to_string(trace)?;
            assert!(
                trace.lines().any(|line| line.ends_with(
                    "rev-parse --no-revs --no-flags HEAD~1 --max-count=1 path with spaces "
                )),
                "picker did not exercise production Git path classification"
            );
        }
        for (name, cwd, args, stdin) in [
            ("worktree", &worktree, [].as_slice(), None),
            (
                "submodule",
                &superproject,
                ["-C", "sub dir"].as_slice(),
                None,
            ),
            (
                "raw",
                &repo,
                ["--pretty=raw"].as_slice(),
                Some(raw.as_slice()),
            ),
        ] {
            runner.case(
                name,
                cwd,
                Case {
                    args,
                    stdin,
                    ..selected()
                },
            )?;
        }
        runner.case(
            "scripted",
            &repo,
            Case {
                extra: &[
                    ("TIG_SCRIPT", script.to_str().unwrap()),
                    ("TIG_NO_DISPLAY", ""),
                ],
                stderr: Some(b"\n"),
                ..Case::default()
            },
        )?;
        runner.case(
            "custom-config",
            &repo,
            Case {
                keys: &[(SECOND, b"x")],
                extra: &[("TIGRC_USER", custom.to_str().unwrap())],
                ..Case::default()
            },
        )?;
        runner.case(
            "picker-pager",
            &empty,
            Case {
                keys: pager,
                stdin: Some(b"pager-input\n"),
                stderr: Some(b"\n"),
                ..Case::default()
            },
        )?;
        runner.case(
            "git-binding",
            &repo,
            Case {
                keys: select,
                extra: &[
                    ("GIT_CONFIG_COUNT", "1"),
                    ("GIT_CONFIG_KEY_0", "tig.bind.main"),
                    ("GIT_CONFIG_VALUE_0", "<Enter> quit"),
                ],
                ..Case::default()
            },
        )?;
        if !runner.frozen {
            runner.case(
                "compatibility",
                &repo,
                Case {
                    alternate: Some(&compat),
                    ..selected()
                },
            )?;
            let normal = || Case {
                ordinary: true,
                alternate: Some(&ordinary),
                stderr: Some(b""),
                ..Case::default()
            };
            runner.case(
                "ordinary",
                &repo,
                Case {
                    keys: cancel,
                    extra: &[("TIGRC_USER", "")],
                    ..normal()
                },
            )?;
            runner.case(
                "ordinary-pager",
                &empty,
                Case {
                    keys: pager,
                    stdin: Some(b"pager-input\n"),
                    ..normal()
                },
            )?;
            runner.case(
                "ordinary-editor",
                &repo,
                Case {
                    args: &["grep", "second-pick"],
                    extra: &[("TIGRC_USER", ""), ("TIG_EDITOR", &editor)],
                    keys: &[
                        (SECOND, b"e"),
                        (b"editor-tty-ready", b""),
                        (b"\x1b[?1049h", QUIT),
                    ],
                    ..normal()
                },
            )?;
        }
        File::create(&local)?;
        runner.case(
            "local-changes",
            &repo,
            Case {
                keys: &[(b"Untracked", ENTER)],
                stdout: b"0000000000000000000000000000000000000000\n",
                ..Case::default()
            },
        )?;
        fs::remove_file(&local)?;
    }
    for entry in fs::read_dir(root.join("c"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let peer = root.join("rust").join(entry.file_name());
        for artifact in ["stdout", "wait"] {
            assert_eq!(
                fs::read(entry.path().join(artifact))?,
                fs::read(peer.join(artifact))?,
                "{:?}: differing {artifact}",
                entry.file_name()
            );
        }
    }
    Ok(())
}
