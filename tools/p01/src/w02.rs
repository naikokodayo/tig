// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

pub(super) fn fixture_git(repo: &Path) -> Command {
    let mut command = Command::new("/usr/bin/git");
    command
        .current_dir(repo)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    command
}

fn git(repo: &Path, args: &[&OsStr]) -> io::Result<Vec<u8>> {
    let result = fixture_git(repo)
        .args([
            "-c",
            "user.name=W02",
            "-c",
            "user.email=w02@example.invalid",
        ])
        .args(args)
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&result.stderr)));
    }
    Ok(result.stdout)
}

fn text_git(repo: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    git(repo, &args.iter().map(OsStr::new).collect::<Vec<_>>())
}

pub(super) fn helper(args: &[OsString]) -> io::Result<()> {
    let mut record = std::env::current_dir()?.into_os_string().into_vec();
    for arg in args {
        record.push(0);
        record.extend_from_slice(arg.as_bytes());
    }
    let record_path = PathBuf::from(std::env::var_os("W02_RECORD").unwrap());
    fs::write(&record_path, record)?;
    if let Some(path) = args.last().map(Path::new).filter(|path| {
        path.file_name()
            .is_some_and(|name| name.as_bytes().starts_with(b"tigblob."))
    }) {
        fs::copy(path, record_path.with_extension("blob"))?;
    }
    if args.first().is_some_and(|arg| arg == "fail") {
        std::process::exit(17);
    }
    if args.first().is_some_and(|arg| arg == "signal") {
        check(unsafe { libc::raise(libc::SIGTERM) })?;
        std::process::exit(99);
    }
    if args.first().is_some_and(|arg| arg == "interrupt") {
        println!("w02-child-interrupt");
        unsafe { libc::pause() };
        std::process::exit(99);
    }
    if unsafe { libc::isatty(0) } == 1 {
        assert_eq!(unsafe { libc::tcgetpgrp(0) }, unsafe { libc::getpgrp() });
        let mut attrs = std::mem::MaybeUninit::uninit();
        check(unsafe { libc::tcgetattr(0, attrs.as_mut_ptr()) })?;
        let mut attrs = unsafe { attrs.assume_init() };
        assert_ne!(attrs.c_lflag & libc::ICANON, 0);
        unsafe { libc::cfmakeraw(&mut attrs) };
        check(unsafe { libc::tcsetattr(0, libc::TCSANOW, &attrs) })?;
    }
    Ok(())
}

struct Probe {
    session: Session,
    slave: File,
    before: libc::termios,
    record: PathBuf,
    transcript: PathBuf,
}

impl Probe {
    fn new(
        binary: &Path,
        cwd: &Path,
        evidence: &Path,
        name: &str,
        args: &[&str],
    ) -> io::Result<Self> {
        let (master, slave) = pty()?;
        let before = termios(&slave)?;
        let (control, peer) = UnixStream::pair()?;
        control.set_nonblocking(true)?;
        let driver = std::env::current_exe()?;
        let record = evidence.join(format!("{name}.argv"));
        let mut cmd = Command::new(&driver);
        cmd.arg("--supervise")
            .arg(peer.as_raw_fd().to_string())
            .arg(binary)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", evidence)
            .env("TMPDIR", evidence)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LANG", "en_US.UTF-8")
            .env("TERM", "xterm-256color")
            .env("TIGRC_SYSTEM", "")
            .env("TIGRC_USER", evidence.join("tigrc"))
            .env("TIG_EDITOR", format!("'{}' --w02-helper", driver.display()))
            .env("GIT_EDITOR", "/usr/bin/false")
            .env("W02_RECORD", &record)
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave.try_clone()?);
        fs::write(evidence.join(format!("{name}.command")), format!("{cmd:?}"))?;
        let (session, _) =
            spawn_session(cmd, master, control, peer, Duration::from_secs(8), false)?;
        Ok(Self {
            session,
            slave,
            before,
            record,
            transcript: evidence.join(format!("{name}.pty")),
        })
    }

    fn send(&mut self, keys: &[u8]) -> io::Result<()> {
        self.session.master.write_all(keys)
    }

    fn visible(&mut self, text: &str) -> io::Result<()> {
        if self.session.screen.screen().contents().contains(text)
            || self.session.anchor(Instant::now(), text)?.is_some()
        {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "missing {text:?} in {:?}",
                self.session.screen.screen().contents()
            )))
        }
    }

    fn resumed(&mut self, before: usize) -> io::Result<()> {
        self.received(before, b"\x1b[?1049h")
    }

    fn received(&mut self, before: usize, event: &[u8]) -> io::Result<()> {
        let started = Instant::now();
        while started.elapsed() < self.session.limit {
            self.session.read(10)?;
            if self.session.transcript[before..]
                .windows(event.len())
                .any(|bytes| bytes == event)
            {
                return Ok(());
            }
        }
        Err(io::Error::other(format!(
            "missing fresh PTY bytes {event:?}"
        )))
    }

    fn verify_argv(&self, root: &Path, args: &[&[u8]]) -> io::Result<()> {
        let actual = fs::read(&self.record)?;
        let mut expected = vec![root.as_os_str().as_bytes()];
        expected.extend_from_slice(args);
        assert_eq!(actual, expected.join(&0));
        Ok(())
    }

    fn finish(&mut self, quit: bool) -> io::Result<()> {
        assert!(self
            .session
            .finish(quit)?
            .is_some_and(|status| status.success()));
        assert!(tty_restored(&self.before, &termios(&self.slave)?));
        Ok(())
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = fs::write(&self.transcript, &self.session.transcript);
    }
}

pub(super) fn run(binary: &Path, evidence: &Path) -> io::Result<()> {
    let binary = binary.canonicalize()?;
    fs::create_dir(evidence)?;
    let evidence = evidence.canonicalize()?;
    let driver = std::env::current_exe()?;
    fs::write(evidence.join("tigrc"), format!(
        "set show-changes = no\nbind generic F ?>'{}' --w02-helper fail\nbind generic S !>'{}' --w02-helper signal\nbind generic I !>'{}' --w02-helper interrupt\nbind generic X ?<'{}' --w02-helper exit\nbind grep A @'{}' --w02-helper +%(lineno) %(file) '' 'a b'\n",
        driver.display(), driver.display(), driver.display(), driver.display(), driver.display(),
    ))?;
    let repo = evidence.join("repo");
    fs::create_dir(&repo)?;
    text_git(&repo, &["init", "-b", "main"])?;
    let name = OsString::from("nested/quo'te 雪\n.txt");
    let nested = repo.join("nested");
    fs::create_dir(&nested)?;
    fs::write(repo.join(&name), b"header\nneedle\n")?;
    text_git(&repo, &["add", "."])?;
    text_git(&repo, &["commit", "-m", "base-w02"])?;
    text_git(&repo, &["checkout", "-b", "next"])?;
    fs::write(repo.join(&name), b"header\nother\n")?;
    text_git(&repo, &["commit", "-am", "next-w02"])?;
    text_git(&repo, &["checkout", "main"])?;
    let head = || text_git(&repo, &["symbolic-ref", "--short", "HEAD"]);
    let mut checkout = Probe::new(&binary, &nested, &evidence, "checkout", &["refs"])?;
    checkout.visible("next-w02")?;
    checkout.send(b":3\rC")?;
    checkout.visible("Run ")?;
    checkout.send(b"n")?;
    checkout.send(b":exec +/bin/echo w02-ready\r")?;
    checkout.visible("w02-ready")?;
    assert_eq!(head()?, b"main\n");
    fs::write(repo.join(&name), b"local modification\n")?;
    text_git(&repo, &["add", "."])?;
    fs::write(repo.join(&name), b"worktree modification\n")?;
    let state = || text_git(&repo, &["status", "--porcelain=v1", "-z"]);
    let snapshot = state()?;
    let index = text_git(&repo, &["ls-files", "--stage", "-z"])?;
    checkout.send(b"C")?;
    checkout.visible("Run ")?;
    let before = checkout.session.transcript.len();
    checkout.send(b"y")?;
    checkout.received(before, b"Press Enter to continue")?;
    assert_eq!(head()?, b"main\n");
    assert_eq!(state()?, snapshot);
    assert_eq!(text_git(&repo, &["ls-files", "--stage", "-z"])?, index);
    assert_eq!(fs::read(repo.join(&name))?, b"worktree modification\n");
    let before = checkout.session.transcript.len();
    checkout.send(b"\r")?;
    checkout.resumed(before)?;
    checkout.visible("Command failed")?;
    text_git(&repo, &["reset", "--hard", "HEAD"])?;
    checkout.send(b":3\rC")?;
    checkout.visible("Run ")?;
    let before = checkout.session.transcript.len();
    checkout.send(b"Y")?;
    checkout.received(before, b"Press Enter to continue")?;
    assert_eq!(head()?, b"next\n");
    let before = checkout.session.transcript.len();
    checkout.send(b"\r")?;
    checkout.resumed(before)?;
    checkout.visible("All references")?;
    checkout.finish(true)?;

    let mut reflog = Probe::new(&binary, &nested, &evidence, "reflog", &["reflog"])?;
    reflog.visible("moving from main to next")?;
    reflog.send(b":2\rC")?;
    reflog.visible("Run ")?;
    let before = reflog.session.transcript.len();
    reflog.send(b"y")?;
    reflog.received(before, b"Press Enter to continue")?;
    assert_eq!(head()?, b"main\n");
    let before = reflog.session.transcript.len();
    reflog.send(b"\r")?;
    reflog.resumed(before)?;
    reflog.finish(true)?;

    fs::write(repo.join(&name), b"cross staged modification\n")?;
    let mut cross = Probe::new(&binary, &nested, &evidence, "w01-w02-cross", &["status"])?;
    cross.visible("quo'te")?;
    cross.send(b":/quo'te\r")?;
    cross.visible("Press u to stage")?;
    let before = cross.session.transcript.len();
    cross.send(b"e")?;
    cross.resumed(before)?;
    cross.verify_argv(&repo, &[name.as_bytes()])?;
    // The script entry waits for the status reread launched on editor return.
    let stage_script = evidence.join("cross-stage.script");
    fs::write(&stage_script, b":5\n:status-update\n")?;
    cross.send(format!(":script {}\r", stage_script.display()).as_bytes())?;
    assert!(
        cross
            .session
            .wait_for(Instant::now(), |screen| {
                screen
                    .split_once("Changes to be committed:")
                    .and_then(|(_, sections)| sections.split_once("Changes not staged for commit:"))
                    .is_some_and(|(staged, _)| staged.contains("quo'te"))
            })?
            .is_some(),
        "stage write must appear above the unstaged section"
    );
    assert_eq!(
        text_git(&repo, &["diff", "--cached", "--name-only", "-z"])?,
        [name.as_bytes(), b"\0"].concat()
    );
    cross.send(b":view-refs\r")?;
    cross.visible("next-w02")?;
    cross.send(b":3\rC")?;
    cross.visible("Run ")?;
    let before = cross.session.transcript.len();
    cross.send(b"y")?;
    cross.received(before, b"Press Enter to continue")?;
    assert_eq!(head()?, b"main\n");
    assert_eq!(
        text_git(&repo, &["diff", "--cached", "--name-only", "-z"])?,
        [name.as_bytes(), b"\0"].concat()
    );
    assert_eq!(fs::read(repo.join(&name))?, b"cross staged modification\n");
    let before = cross.session.transcript.len();
    cross.send(b"\r")?;
    cross.resumed(before)?;
    cross.finish(true)?;
    text_git(&repo, &["reset", "--hard", "HEAD"])?;

    let worktree = evidence.join("linked");
    text_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "linked",
            worktree.to_str().unwrap(),
        ],
    )?;
    let mut editor = Probe::new(
        &binary,
        &worktree.join("nested"),
        &evidence,
        "editor",
        &["grep", "needle"],
    )?;
    editor.visible("needle")?;
    let before = editor.session.transcript.len();
    editor.send(b":2\re")?;
    editor.resumed(before)?;
    editor.send(b":exec +/bin/echo w02-edited\r")?;
    editor.visible("w02-edited")?;
    editor.verify_argv(&worktree, &[b"+2", name.as_bytes()])?;
    let before = editor.session.transcript.len();
    editor.send(b":set editor-line-number = no\re")?;
    editor.resumed(before)?;
    editor.verify_argv(&worktree, &[name.as_bytes()])?;
    editor.send(b"A:exec +/bin/echo w02-expanded\r")?;
    editor.visible("w02-expanded")?;
    editor.verify_argv(&worktree, &[b"+2", name.as_bytes(), b"", b"a b"])?;
    editor.send(b"F")?;
    editor.visible("Run ")?;
    let before = editor.session.transcript.len();
    editor.send(b"y")?;
    editor.received(before, b"Press Enter to continue")?;
    let before = editor.session.transcript.len();
    editor.send(b"\r")?;
    editor.resumed(before)?;
    editor.visible("17")?;
    let before = editor.session.transcript.len();
    editor.send(b"S")?;
    editor.received(before, b"Press Enter to continue")?;
    let before = editor.session.transcript.len();
    editor.send(b"\r")?;
    editor.resumed(before)?;
    editor.visible("SIGTERM")?;
    editor.send(b"I")?;
    editor.visible("w02-child-interrupt")?;
    let before = editor.session.transcript.len();
    editor.send(b"\x03")?;
    editor.received(before, b"Press Enter to continue")?;
    let before = editor.session.transcript.len();
    editor.send(b"\r")?;
    editor.resumed(before)?;
    editor.visible("SIGINT")?;
    editor.send(b"X")?;
    editor.visible("and exit")?;
    editor.send(b"nX")?;
    editor.visible("and exit")?;
    editor.send(b"y")?;
    editor.finish(false)?;
    editor.verify_argv(&worktree, &[b"exit"])?;

    let superproject = evidence.join("superproject");
    fs::create_dir(&superproject)?;
    text_git(&superproject, &["init", "-b", "main"])?;
    text_git(
        &superproject,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            repo.to_str().unwrap(),
            "sub",
        ],
    )?;
    let submodule = superproject.join("sub");
    let mut probe = Probe::new(
        &binary,
        &submodule.join("nested"),
        &evidence,
        "submodule",
        &["grep", "needle"],
    )?;
    probe.visible("needle")?;
    let before = probe.session.transcript.len();
    probe.send(b":2\re")?;
    probe.resumed(before)?;
    probe.send(b":exec +/bin/echo w02-submodule\r")?;
    probe.visible("w02-submodule")?;
    probe.verify_argv(&submodule, &[b"+2", name.as_bytes()])?;
    probe.finish(true)?;

    let mut diff = Probe::new(&binary, &nested, &evidence, "diff", &["show", "HEAD"])?;
    diff.visible("+needle")?;
    let before = diff.session.transcript.len();
    diff.send(b":/needle\re")?;
    diff.resumed(before)?;
    diff.verify_argv(&repo, &[b"+2", name.as_bytes()])?;
    diff.finish(true)?;

    let mut tree = Probe::new(&binary, &nested, &evidence, "historical", &["show", "next"])?;
    tree.visible("+other")?;
    tree.send(b":view-tree\r")?;
    tree.visible("Directory path /nested/")?;
    let before = tree.session.transcript.len();
    tree.send(b":/quo'te\re")?;
    tree.resumed(before)?;
    let record = fs::read(&tree.record)?;
    let mut fields = record.splitn(2, |&byte| byte == 0);
    let (cwd, file) = (fields.next().unwrap(), fields.next().unwrap());
    assert_eq!(cwd, repo.as_os_str().as_bytes());
    let temp = Path::new(OsStr::from_bytes(file));
    assert_eq!(temp.parent(), Some(evidence.as_path()));
    assert_eq!(
        fs::read(tree.record.with_extension("blob"))?,
        b"header\nother\n"
    );
    tree.finish(true)?;
    assert!(!temp.exists());
    assert_eq!(fs::read(repo.join(name))?, b"header\nneedle\n");
    Ok(())
}
