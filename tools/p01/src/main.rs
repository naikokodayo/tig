// SPDX-License-Identifier: GPL-2.0-or-later
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("The P01 PTY runner requires macOS or Linux");

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

mod c03;
#[path = "../../p03/history.rs"]
mod history;
mod k01;
mod pick;
mod r04;
mod resources;
mod search;
mod status;
mod w02;

const ROWS: u16 = 24;
const COLS: u16 = 100;
const RESIZED_ROWS: u16 = 40;
const LIMIT: Duration = Duration::from_secs(2);

fn check(value: libc::c_int) -> io::Result<()> {
    if value == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn pty() -> io::Result<(File, File)> {
    sized_pty(ROWS, COLS)
}

fn sized_pty(rows: u16, cols: u16) -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        ))?;
        let master = File::from_raw_fd(master);
        let slave = File::from_raw_fd(slave);
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            check(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
        }
        Ok((master, slave))
    }
}

fn pipe_input(bytes: &[u8]) -> io::Result<File> {
    // A small fixture fits in the pipe before the child can read it.
    assert!(bytes.len() <= libc::PIPE_BUF as usize);
    let mut ends = [-1; 2];
    unsafe { check(libc::pipe(ends.as_mut_ptr()))? };
    let read = unsafe { File::from_raw_fd(ends[0]) };
    let mut write = unsafe { File::from_raw_fd(ends[1]) };
    write.write_all(bytes)?;
    Ok(read)
}

fn termios(slave: &File) -> io::Result<libc::termios> {
    let mut value = std::mem::MaybeUninit::uninit();
    unsafe {
        check(libc::tcgetattr(slave.as_raw_fd(), value.as_mut_ptr()))?;
        Ok(value.assume_init())
    }
}

fn tty_restored(before: &libc::termios, after: &libc::termios) -> bool {
    before.c_iflag == after.c_iflag
        && before.c_oflag == after.c_oflag
        && before.c_cflag == after.c_cflag
        && before.c_lflag == after.c_lflag
        && before.c_cc == after.c_cc
        && unsafe { libc::cfgetispeed(before) == libc::cfgetispeed(after) }
        && unsafe { libc::cfgetospeed(before) == libc::cfgetospeed(after) }
}

struct Session {
    child: Child,
    master: File,
    control: UnixStream,
    screen: vt100::Parser,
    transcript: Vec<u8>,
    limit: Duration,
    observed_exit: Option<ExitStatus>,
    profile_pid: Option<i32>,
    sampled_rss: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Before reaping on an error path, stop the entire foreground group.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            self.kill();
            let _ = self.child.wait();
        }
    }
}

impl Session {
    fn resize(&mut self) -> io::Result<()> {
        let size = libc::winsize {
            ws_row: RESIZED_ROWS,
            ws_col: COLS,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            check(libc::ioctl(
                self.master.as_raw_fd(),
                libc::TIOCSWINSZ.into(),
                &size,
            ))?;
        }
        self.screen.set_size(RESIZED_ROWS, COLS);
        Ok(())
    }

    fn exit(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.observed_exit.is_some() {
            return Ok(self.observed_exit);
        }
        let mut raw = [0; 4];
        match self.control.read(&mut raw) {
            Ok(0) => Err(io::Error::other("TTY supervisor exited without a status")),
            Ok(4) => {
                self.observed_exit = Some(ExitStatus::from_raw(i32::from_ne_bytes(raw)));
                Ok(self.observed_exit)
            }
            Ok(_) => Err(io::Error::other("incomplete TTY supervisor status")),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn kill(&self) {
        unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
    }

    fn read(&mut self, timeout: i32) -> io::Result<bool> {
        let mut event = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut event, 1, timeout) };
        check(ready)?;
        if let Some((rss, _)) = self.profile_pid.and_then(resources::snapshot) {
            self.sampled_rss = self.sampled_rss.max(rss);
        }
        if event.revents & libc::POLLIN == 0 {
            return Ok(false);
        }
        let mut buffer = [0; 8192];
        let n = self.master.read(&mut buffer)?;
        self.screen.process(&buffer[..n]);
        self.transcript.extend_from_slice(&buffer[..n]);
        Ok(n > 0)
    }

    fn anchor(&mut self, since: Instant, text: &str) -> io::Result<Option<u128>> {
        self.wait_for(since, |screen| screen.contains(text))
    }

    fn wait_for(
        &mut self,
        since: Instant,
        found: impl Fn(&str) -> bool,
    ) -> io::Result<Option<u128>> {
        while since.elapsed() < self.limit {
            if self.read(10)? {
                if found(&self.screen.screen().contents()) {
                    return Ok(Some(since.elapsed().as_micros()));
                }
            } else if self.profile_pid.is_some() && self.exit()?.is_some() {
                break;
            }
        }
        Ok(None)
    }

    fn finish(&mut self, quit: bool) -> io::Result<Option<ExitStatus>> {
        if quit {
            self.master.write_all(b"Q")?;
        }
        let started = Instant::now();
        loop {
            self.read(10)?;
            if let Some(status) = self.exit()? {
                while self.read(0)? {}
                return Ok(Some(status));
            }
            if started.elapsed() >= self.limit {
                return Ok(None);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Key(u8),
    Resize,
}

// Darwin revokes the slave when the session leader exits. Keep that leader
// alive until the parent has captured the subject's restored terminal modes.
fn supervise(args: &[std::ffi::OsString]) -> io::Result<()> {
    let fd = args[0].to_string_lossy().parse().expect("control fd");
    let mut control = unsafe { UnixStream::from_raw_fd(fd) };
    unsafe { check(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))? };
    let foreground = args[1] == "--foreground";
    let notify = foreground || args[1] == "--notify";
    let redirect = args[1] == "--redirect";
    let pick_io = matches!(args[1].to_str(), Some("--pick-io" | "--pick-tty-stderr"));
    let subject = &args[if notify {
        2
    } else if redirect || pick_io {
        3
    } else {
        1
    }..];
    let mut command = Command::new(&subject[0]);
    command.args(&subject[1..]);
    if redirect {
        command.stdout(File::create(&args[2])?);
    }
    if pick_io {
        let evidence = Path::new(&args[2]);
        command.stdout(File::create(evidence.join("stdout"))?);
        let stderr = File::create(evidence.join("stderr"))?;
        // Curses in the old wrapper uses stderr when stdin is a tty.
        if args[1] == "--pick-io" {
            command.stderr(stderr);
        }
        match fs::read(evidence.join("stdin")) {
            Ok(input) => {
                command.stdin(pipe_input(&input)?);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let resources = std::env::var_os("TIG_P03_RESOURCES").map(PathBuf::from);
    if let Some(dir) = &resources {
        command.env("GIT_TRACE2_EVENT", dir.join("git.jsonl"));
    }
    let mut child = command.spawn()?;
    if std::env::var_os("W02_RECORD").is_some() {
        // Keep the PTY session alive while the foreground client receives its terminal interrupt.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    }
    if notify {
        control.write_all(&child.id().to_ne_bytes())?;
    }
    if foreground {
        let mut token = [0];
        control.read_exact(&mut token)?;
        if token == *b"F" {
            let tty = File::open("/dev/tty")?;
            let probe = Command::new("/bin/sh")
                .args([
                    "-c",
                    "IFS= read -r line && printf 'p02-foreground:%s\\n' \"$line\"",
                ])
                .stdin(tty)
                .status()?;
            if !probe.success() {
                return Err(io::Error::other("foreground terminal client failed"));
            }
        }
    }
    let status = if let Some(dir) = resources {
        resources::reap(child.id(), &dir)?
    } else {
        child.wait()?.into_raw()
    };
    control.write_all(&status.to_ne_bytes())?;
    control.read(&mut [0])?;
    Ok(())
}

fn spawn_session(
    mut cmd: Command,
    master: File,
    control: UnixStream,
    peer: UnixStream,
    limit: Duration,
    no_tty: bool,
) -> io::Result<(Session, Instant)> {
    let fd = peer.as_raw_fd();
    unsafe {
        cmd.pre_exec(move || {
            check(libc::setsid())?;
            if !no_tty {
                check(libc::ioctl(libc::STDOUT_FILENO, libc::TIOCSCTTY.into(), 0))?;
            }
            check(libc::fcntl(fd, libc::F_SETFD, 0))
        });
    }
    let start = Instant::now();
    let child = cmd
        .spawn()
        .map_err(|error| io::Error::other(format!("spawn: {error}")))?;
    drop(cmd);
    drop(peer);
    Ok((
        Session {
            child,
            master,
            control,
            screen: vt100::Parser::new(ROWS, COLS, 0),
            transcript: Vec::new(),
            limit,
            observed_exit: None,
            profile_pid: None,
            sampled_rss: 0,
        },
        start,
    ))
}

fn measure(binary: &Path, repo: &Path, evidence: &Path, scenario: &str) -> io::Result<bool> {
    let limit = match std::env::var("TIG_PTY_TIMEOUT_MS") {
        Ok(value) => Duration::from_millis(value.parse().map_err(io::Error::other)?),
        Err(std::env::VarError::NotPresent) => LIMIT,
        Err(error) => return Err(io::Error::other(error)),
    };
    let profile = std::env::var_os("TIG_P03_RESOURCES").is_some();
    let terminal_case = scenario.starts_with("c02-");
    let active_signal = matches!(scenario, "signal" | "c02-signal");
    let notify = profile || active_signal || scenario == "suspend";
    let no_tty = scenario == "no-tty";
    let expected_error = match scenario {
        "no-tty" => "controlling terminal",
        "startup-error" => "git exit status",
        "runtime-error" => "git exit status",
        _ => "",
    };
    let (args, input, anchor, action): (&[&str], Option<Vec<u8>>, &str, _) = match scenario {
        "r03-tree" => (
            &[],
            None,
            "Initial",
            Some((Action::Key(b't'), "", "Directory path /")),
        ),
        "r03-blame-parent" => (
            &["blame", "+36", "project/Build.scala"],
            None,
            "clean in deltablue",
            Some((Action::Key(b','), "", "line 40 of 63")),
        ),
        "r03-grep-ref" => (
            &[
                "grep",
                "sudoku",
                "d92a308941e6ccb79cb02f96417cab7b67b998c2",
                "+2",
            ],
            None,
            "clean in sudoku",
            Some((Action::Key(b'\r'), "", "line 43 of 69")),
        ),
        "r03-grep-worktree" => (
            &["grep", "OK", "+2"],
            None,
            "-foo/-bar",
            Some((Action::Key(b'\r'), "", "line 1 of 1")),
        ),
        "r03-hunk" => (
            &["show", "+20", "a1dcf1a"],
            None,
            "git a/common/src/",
            Some((Action::Key(b'b'), "asInstanceOf", "[blame")),
        ),
        "r03-submodule" => (
            &[],
            None,
            "WIP: Upgrade to",
            Some((Action::Key(b't'), "", "Directory path /common/src/")),
        ),
        "native-status" | "r05" | "r05-bytes" | "w01" => {
            (&["status"], None, "? untracked.txt", None)
        }
        "r05-filter" => (
            &["status", "--", "unstaged.txt"],
            None,
            "M unstaged.txt",
            None,
        ),
        "main-refresh" => (&["unstaged.txt"], None, "Unstaged changes", None),
        "small" => (
            &[],
            None,
            "p01-small",
            Some((Action::Key(b'\r'), "", "diff --git")),
        ),
        "merge" => (&[], None, "p01-merge", None),
        "history" => (
            &[],
            None,
            "p01-history-0256",
            Some((Action::Key(b'Z'), "of 256", "p01-history-0001")),
        ),
        "large-history" => (
            &[],
            None,
            "Fixture commit 100000",
            Some((Action::Key(b'Z'), "of 100000", "Fixture commit 1")),
        ),
        "large-diff" => (
            &["show", "HEAD"],
            None,
            "+line 0001",
            Some((Action::Key(b'Z'), "of 4122", "+line 4096")),
        ),
        "split" | "large-split" => (
            &[],
            None,
            if scenario == "split" {
                "p01-history-0256"
            } else {
                "Fixture commit 100000"
            },
            Some((Action::Key(b'\r'), "", "diff --git")),
        ),
        "resize" => (
            &[],
            None,
            "p01-history-0256",
            Some((Action::Resize, "of 256", "p01-history-0220")),
        ),
        "diff" => (
            &["show", "HEAD"],
            None,
            "+p01-line-0001",
            Some((Action::Key(b'Z'), "of 4114", "+p01-line-4096")),
        ),
        "pipe" => (
            &[],
            Some(b"p01-pager-anchor\n".to_vec()),
            "p01-pager-anchor",
            None,
        ),
        "raw" => (
            &["--pretty=raw"],
            Some(fs::read(repo.join("../raw.in"))?),
            "p01-small",
            None,
        ),
        "rev" => (&["--stdin"], Some(b"HEAD\n".to_vec()), "p01-small", None),
        "focus" | "signal" | "suspend" | "c02-session" | "c02-cancel" | "c02-signal" => {
            (&[], None, "p01-history-0256", None)
        }
        "pager-scroll" => (
            &[],
            Some(
                (1..=32)
                    .map(|i| format!("p02-pager-{i:03}\n"))
                    .collect::<String>()
                    .into_bytes(),
            ),
            "p02-pager-001",
            Some((Action::Key(b'Z'), "of 32", "p02-pager-032")),
        ),
        "no-tty" => (&[], Some(b"unused\n".to_vec()), "", None),
        "startup-error" => (&["show", "p02-missing-revision"], None, "", None),
        "runtime-error" => (
            &["--pretty=raw"],
            Some(
                b"commit 0000000000000000000000000000000000000000\n\n    p02-missing-object\n"
                    .to_vec(),
            ),
            "p02-missing-object",
            None,
        ),
        _ => r04::scenario(scenario)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown scenario"))?,
    };
    let (master, slave) = pty()?;
    let before = termios(&slave)?;
    let stdin = match &input {
        Some(bytes) => pipe_input(bytes)?,
        None => slave.try_clone()?,
    };
    fs::write(
        evidence.join("stdin.bin"),
        input.as_deref().unwrap_or_default(),
    )?;
    fs::write(
        evidence.join("command.txt"),
        format!("cwd={repo:?}\nexe={binary:?}\nargs={args:?}\nscenario={scenario}\nPTY={ROWS}x{COLS}\nresize_rows={RESIZED_ROWS}\nlimit_ms={}\nstart={anchor:?}\naction={action:?}\n", limit.as_millis()),
    )?;
    let (control, peer) = UnixStream::pair()?;
    if notify {
        control.set_read_timeout(Some(limit))?;
    } else {
        control.set_nonblocking(true)?;
    }
    let fd = peer.as_raw_fd();
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--supervise").arg(fd.to_string());
    if scenario == "suspend" {
        cmd.arg("--foreground");
    } else if notify {
        cmd.arg("--notify");
    } else if scenario == "pager-scroll" {
        cmd.arg("--redirect")
            .arg(evidence.canonicalize()?.join("stdout.bin"));
    }
    if profile {
        cmd.env("TIG_P03_RESOURCES", evidence.canonicalize()?);
    }
    if scenario == "w01" {
        cmd.env("HOME", repo.parent().unwrap().join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("TIGRC_SYSTEM", "")
            .env("TIGRC_USER", "")
            .env_remove("TIG_SCRIPT");
    }
    if scenario == "main-refresh" {
        let tigrc = evidence.canonicalize()?.join("tigrc");
        fs::write(
            &tigrc,
            "set refresh-mode = periodic\nset refresh-interval = 1\n",
        )?;
        cmd.env("TIGRC_USER", tigrc)
            .env("TIGRC_SYSTEM", "")
            .env_remove("TIG_SCRIPT");
    }
    if scenario.starts_with("r04-") {
        cmd.env(
            "GIT_TRACE2_EVENT",
            evidence.canonicalize()?.join("git.jsonl"),
        );
    }
    let trace = evidence.canonicalize()?.join("git-processes.txt");
    if terminal_case {
        let driver = std::env::current_exe()?.canonicalize()?;
        let shim = trace.with_file_name("git");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real_git = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .filter_map(|git| git.canonicalize().ok())
            .find(|git| {
                git != &driver
                    && git
                        .metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
            .ok_or_else(|| io::Error::other("git not found"))?;
        symlink(driver, &shim)?;
        File::create(&trace)?;
        let shim_path = std::env::join_paths(
            std::iter::once(evidence.canonicalize()?).chain(std::env::split_paths(&path)),
        )
        .map_err(io::Error::other)?;
        cmd.env("PATH", shim_path)
            .env("TIG_C02_SHIM", shim)
            .env("TIG_C02_REAL_GIT", real_git)
            .env("TIG_C02_TRACE", &trace)
            .env(
                "TIG_C02_BLOCK_SHOW",
                if scenario == "c02-session" { "0" } else { "1" },
            );
    }
    cmd.arg(binary)
        .args(args)
        .current_dir(repo)
        .stdin(stdin)
        .stdout(slave.try_clone()?)
        .stderr(File::create(evidence.join("stderr.bin"))?);
    let (mut session, start) = spawn_session(cmd, master, control, peer, limit, no_tty)?;
    let pid = if notify {
        let mut bytes = [0; 4];
        session.control.read_exact(&mut bytes)?;
        session.control.set_nonblocking(true)?;
        u32::from_ne_bytes(bytes) as libc::pid_t
    } else {
        0
    };
    session.profile_pid = profile.then_some(pid);
    let ready = if anchor.is_empty() {
        None
    } else {
        session.anchor(start, anchor)?
    };
    let first = session.screen.screen().contents();
    let startup = profile.then(|| resources::snapshot(pid)).flatten();
    let startup_peak = session.sampled_rss;
    session.sampled_rss = 0;
    let response = if let (Some(_), Some((input, loaded, expected))) = (ready, action) {
        let mut screen = session.screen.screen().contents();
        if !screen.contains(loaded) {
            session.anchor(Instant::now(), loaded)?;
            screen = session.screen.screen().contents();
        }
        let found = |screen: &str| {
            if scenario == "large-history" {
                screen
                    .lines()
                    .any(|line| line.trim_end().ends_with(expected))
            } else {
                screen.contains(expected)
            }
        };
        let done = screen.contains(loaded) && !found(&screen);
        let response = if done {
            let sent = Instant::now();
            match input {
                Action::Key(key) => session.master.write_all(&[key])?,
                Action::Resize => session.resize()?,
            }
            session.wait_for(sent, found)?
        } else {
            None
        };
        fs::write(evidence.join("before-action.screen"), screen)?;
        response
    } else {
        None
    };
    let mut steps = true;
    if scenario == "r03-tree" && response.is_some() {
        for (index, (keys, expected)) in [
            (b"\r".as_slice(), "Directory path /-- foo bar/"),
            (b",", "-foo"),
            (b"j\r", "Directory path /-foo/"),
            (b"j\r", "OK"),
        ]
        .into_iter()
        .enumerate()
        {
            session.master.write_all(keys)?;
            steps &= session.anchor(Instant::now(), expected)?.is_some();
            fs::write(
                evidence.join(format!("tree-{index}.screen")),
                session.screen.screen().contents(),
            )?;
        }
    } else if scenario == "r03-hunk" && response.is_some() {
        steps &= session.anchor(Instant::now(), "34d6868")?.is_some();
    } else if scenario == "r03-submodule" && response.is_some() {
        for expected in ["Directory path /common/", "Directory path /"] {
            session.master.write_all(b",")?;
            steps &= session
                .wait_for(Instant::now(), |screen| {
                    screen.lines().any(|row| row.trim_end() == expected)
                })?
                .is_some();
        }
    } else if scenario == "main-refresh" && ready.is_some() {
        steps = status::main_refresh(&mut session, repo, evidence)?;
    } else if scenario == "r04-cross" {
        steps = ready.is_some() && r04::cross(&mut session, evidence)?;
    } else if scenario == "r04-refresh" {
        steps = ready.is_some() && r04::refresh(&mut session, repo, evidence)?;
    } else if matches!(scenario, "split" | "large-split") && response.is_some() {
        let (end, history_tail) = if scenario == "split" {
            ("+p01-line-4096", "1146f170cf14d2022")
        } else {
            ("+line 4096", "b7baaa2981d8bea6")
        };
        // The vertical C split clips the total in its title.
        // shortcut: settle for 150 ms on this fixed diff, use an explicit load event if larger fixtures are added.
        let settled = Instant::now();
        while settled.elapsed() < Duration::from_millis(150) {
            session.read(10)?;
        }
        fs::write(
            evidence.join("before-focus.screen"),
            session.screen.screen().contents(),
        )?;
        let mut focus = None;
        if !session.screen.screen().contents().contains(end) {
            let sent = Instant::now();
            session.master.write_all(b"\tZ")?;
            focus = session
                .wait_for(sent, |screen| {
                    screen.contains(end) || screen.contains(history_tail)
                })?
                .filter(|_| session.screen.screen().contents().contains(end));
        }
        fs::write(
            evidence.join("focus-diff-us"),
            focus.map(|n| n.to_string()).unwrap_or_default(),
        )?;
        steps = focus.is_some();
    } else if scenario == "focus" {
        for (index, (key, expected)) in [
            (b'\r', "diff --git"),
            (b'\t', "[diff*]"),
            (b'Z', "+p01-line-4096"),
            (b'\t', "[main*]"),
            (b'j', "[main*] line 2 of 256"),
        ]
        .into_iter()
        .enumerate()
        {
            let before = session.screen.screen().contents();
            let sent = Instant::now();
            session.master.write_all(&[key])?;
            let found = !before.contains(expected) && session.anchor(sent, expected)?.is_some();
            fs::write(
                evidence.join(format!("focus-{index}.screen")),
                session.screen.screen().contents(),
            )?;
            steps &= found;
        }
        // The selected commit's subject must occur in both independent panes.
        let linked = "    p01-history-0255";
        steps &= session.screen.screen().contents().contains(linked)
            || session.anchor(Instant::now(), linked)?.is_some();
        session.master.write_all(b"\x1b")?;
        steps &= session
            .wait_for(Instant::now(), |screen| !screen.contains("[diff ]"))?
            .is_some();
        fs::write(
            evidence.join("focus-closed.screen"),
            session.screen.screen().contents(),
        )?;
        session.master.write_all(b"\r")?;
        steps &= session.anchor(Instant::now(), linked)?.is_some();
    } else if scenario == "w01" {
        steps &= status::write_steps(&mut session, repo, evidence)?;
    } else if scenario.starts_with("r05") {
        steps &= status::steps(&mut session, scenario, evidence)?;
    } else if terminal_case {
        steps &= terminal_steps(&mut session, scenario, pid, &trace)?;
    } else if active_signal {
        unsafe { check(libc::kill(pid, libc::SIGTERM))? };
    } else if scenario == "suspend" {
        session.master.write_all(b"\x1a")?;
        let sent = Instant::now();
        let mut stopped = false;
        while sent.elapsed() < limit {
            session.read(10)?;
            let state = Command::new("/bin/ps")
                .args(["-o", "state=", "-p", &pid.to_string()])
                .output()?;
            if state.stdout.starts_with(b"T") {
                stopped = true;
                break;
            }
        }
        while session.read(0)? {}
        let paused = termios(&slave)?;
        fs::write(
            evidence.join("suspended-termios.txt"),
            format!("{paused:?}\n"),
        )?;
        steps = stopped
            && tty_restored(&before, &paused)
            && !session.screen.screen().hide_cursor()
            && !session.screen.screen().alternate_screen();
        if stopped {
            session.control.write_all(b"F")?;
            session.master.write_all(b"sentinel\n")?;
            steps &= session
                .anchor(Instant::now(), "p02-foreground:sentinel")?
                .is_some();
            fs::write(
                evidence.join("foreground.screen"),
                session.screen.screen().contents(),
            )?;
        } else {
            session.control.write_all(b"-")?;
        }
        unsafe { check(libc::kill(pid, libc::SIGCONT))? };
        steps &= session.anchor(Instant::now(), anchor)?.is_some();
    } else if scenario == "runtime-error" {
        session.master.write_all(b"\r")?;
    }

    let idle_implementation = if scenario == "large-split" && profile {
        std::env::var_os("TIG_L01_IDLE")
    } else {
        None
    };
    let idle_ready = match idle_implementation.as_deref() {
        Some(implementation) if response.is_some() && steps => {
            wait_history(&mut session, evidence, implementation)?
        }
        Some(_) => false,
        None => true,
    };
    if profile && ready.is_some() && idle_ready {
        while session.read(0)? {}
        let settled = Instant::now();
        while settled.elapsed() < Duration::from_millis(150) {
            session.read(10)?;
        }
        let action_peak = session.sampled_rss;
        session.sampled_rss = 0;
        let action = resources::snapshot(pid);
        let bytes = session.transcript.len();
        let idle = Instant::now();
        while idle.elapsed() < Duration::from_millis(250) {
            session.read(10)?;
        }
        fs::write(
            evidence.join("phase-peak-rss.tsv"),
            format!("{startup_peak}\t{action_peak}\t{}\n", session.sampled_rss),
        )?;
        resources::record(
            evidence,
            startup,
            action,
            resources::snapshot(pid),
            idle.elapsed(),
            session.transcript.len() - bytes,
        )?;
    }
    let last = session.screen.screen().contents();
    let quit = expected_error.is_empty()
        && !active_signal
        && (idle_implementation.is_none() || session.observed_exit.is_none());
    let quitting = Instant::now();
    let exit = session.finish(quit)?;
    let timeout = exit.is_none();
    let elapsed = start.elapsed().as_micros();
    let after = termios(&slave)?;
    let restored = tty_restored(&before, &after);
    let cursor = !session.screen.screen().hide_cursor();
    if profile && matches!(scenario, "pipe" | "raw" | "rev") && exit.is_some_and(|s| s.success()) {
        fs::write(
            evidence.join("recovery-us"),
            format!("{}\n", quitting.elapsed().as_micros()),
        )?;
    }
    fs::write(evidence.join("first.screen"), first)?;
    fs::write(evidence.join("last.screen"), last)?;
    fs::write(evidence.join("tty.bin"), &session.transcript)?;
    fs::write(
        evidence.join("termios.txt"),
        format!("{before:?}\n{after:?}\n"),
    )?;
    let expected_exit = exit.is_some_and(|status| {
        if scenario == "c02-signal" {
            status.code() == Some(1)
        } else if active_signal {
            status.signal() == Some(libc::SIGTERM)
        } else if expected_error.is_empty() {
            status.success()
        } else {
            status.code() == Some(1)
        }
    });
    let diagnostic = expected_error.is_empty()
        || String::from_utf8_lossy(&fs::read(evidence.join("stderr.bin"))?)
            .contains(expected_error);
    if scenario == "pager-scroll" {
        steps &= fs::metadata(evidence.join("stdout.bin"))?.len() == 0;
    }
    let recovered = (anchor.is_empty() || ready.is_some())
        && (action.is_none() || response.is_some())
        && expected_exit
        && diagnostic
        && steps
        && restored
        && cursor
        && !session.screen.screen().alternate_screen();
    if !timeout {
        session.control.shutdown(std::net::Shutdown::Write)?;
        if !session.child.wait()?.success() {
            return Err(io::Error::other("TTY supervisor failed"));
        }
    }
    let group_gone = !timeout && {
        // SAFETY: signal 0 checks existence without signalling any process.
        (unsafe { libc::kill(-(session.child.id() as libc::pid_t), 0) == -1 })
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    };
    let git_gone = !terminal_case || terminal_processes_gone(&trace, scenario, limit)?;
    let success = recovered && group_gone && git_gone && idle_ready;
    let elapsed_field = |value: Option<u128>| value.map(|n| n.to_string()).unwrap_or_default();
    println!(
        "{}\t{}\t{elapsed}\t{}\t{}\t{timeout}\t{restored}\t{}\t{success}\t{cursor}",
        elapsed_field(ready),
        elapsed_field(response),
        exit.and_then(|status| status.code())
            .map(|n| n.to_string())
            .unwrap_or_default(),
        exit.and_then(|status| status.signal())
            .map(|n| n.to_string())
            .unwrap_or_default(),
        session.transcript.len(),
    );
    fs::write(evidence.join("reaped.txt"), format!("{group_gone}\n"))?;
    Ok(success)
}

fn wait_history(
    session: &mut Session,
    evidence: &Path,
    implementation: &OsStr,
) -> io::Result<bool> {
    let candidate = match implementation.to_str() {
        Some("nsh") => true,
        Some("c") => false,
        _ => return Err(io::Error::other("TIG_L01_IDLE must be c or nsh")),
    };
    let path = evidence.join("git.jsonl");
    let started = Instant::now();
    while started.elapsed() < session.limit {
        session.read(10)?;
        if session.exit()?.is_some() {
            return Ok(false);
        }
        let screen = session.screen.screen().contents();
        let trace = match fs::read_to_string(&path) {
            Ok(trace) => trace,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if let Some((pid, exit)) = history::load_proof(&trace, &screen, candidate, pid_gone) {
            fs::write(evidence.join("after-load.screen"), screen)?;
            fs::write(evidence.join("history-exit.json"), format!("{exit}\n"))?;
            fs::write(
                evidence.join("history-reaped.txt"),
                format!("{pid}\ttrue\n"),
            )?;
            return Ok(true);
        }
    }
    fs::write(
        evidence.join("history-timeout.txt"),
        "history load did not complete\n",
    )?;
    Ok(false)
}

fn pid_gone(pid: i32) -> bool {
    (unsafe { libc::kill(pid, 0) } == -1)
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn terminal_steps(
    session: &mut Session,
    scenario: &str,
    pid: i32,
    trace: &Path,
) -> io::Result<bool> {
    fn key(session: &mut Session, key: u8, found: impl Fn(&str) -> bool) -> io::Result<bool> {
        session.master.write_all(&[key])?;
        let passed = session.wait_for(Instant::now(), found)?.is_some();
        if !passed {
            eprintln!(
                "C02 key {key:#04x} missed the expected screen:\n{}",
                session.screen.screen().contents()
            );
        }
        Ok(passed)
    }
    let split = |screen: &str| {
        screen
            .lines()
            .any(|line| line.contains("[main ") && line.contains("[diff*]"))
            && screen.contains("diff --git")
    };
    let mut pass = key(session, b'\r', split)?;
    if scenario == "c02-signal" {
        unsafe { check(libc::kill(pid, libc::SIGTERM))? };
        return Ok(pass);
    }
    if scenario == "c02-session" {
        pass &= key(session, b'O', |screen| {
            screen.contains("[diff*]") && !screen.contains("[main ")
        })?;
        pass &= key(session, b'O', split)?;
        session.resize()?;
        pass &= session
            .wait_for(Instant::now(), |screen| {
                screen
                    .lines()
                    .position(|line| line.contains("[diff*]"))
                    .is_some_and(|row| row >= 10)
                    && screen.contains("[main ")
            })?
            .is_some();
    }
    pass &= key(session, b'\t', |screen| {
        screen.contains("[main*]") && screen.contains("[diff ]")
    })?;
    pass &= key(session, b'j', |screen| {
        screen.contains("[main*] line 2 of 256") && screen.contains("    p01-history-0255")
    })?;
    if scenario == "c02-session" {
        let runs = |command: &str| {
            fs::read_to_string(trace).is_ok_and(|trace| {
                trace
                    .lines()
                    .filter(|line| line.rsplit_once(' ').is_some_and(|(_, cmd)| cmd == command))
                    .count()
                    == if command == "log" { 2 } else { 3 }
            })
        };
        pass &= key(session, b'R', |screen| {
            runs("log")
                && screen.contains("[main*] line 2 of 256")
                && screen.contains("    p01-history-0255")
        })?;
        pass &= key(session, b'\t', |screen| screen.contains("[diff*]"))?;
        pass &= key(session, b'R', |screen| {
            runs("show") && screen.contains("    p01-history-0255")
        })?;
        pass &= key(session, b'q', |screen| {
            screen.contains("[main*] line 2 of 256") && !screen.contains("[diff")
        })?;
    } else {
        pass &= key(session, b'z', |screen| {
            screen.contains("Stopped loading the diff view")
        })?;
        pass &= terminal_processes_gone(trace, scenario, session.limit)?;
    }
    Ok(pass)
}

fn terminal_processes_gone(trace: &Path, scenario: &str, limit: Duration) -> io::Result<bool> {
    let trace = fs::read_to_string(trace)?;
    let entries: Vec<(i32, i32, &str)> = trace
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, ' ');
            let mut id = || {
                fields
                    .next()
                    .and_then(|id| id.parse::<i32>().ok())
                    .filter(|&id| id > 1)
                    .ok_or_else(|| io::Error::other("invalid process trace"))
            };
            let (pid, pgid) = (id()?, id()?);
            let cmd = fields
                .next()
                .ok_or_else(|| io::Error::other("invalid process trace"))?;
            if !matches!(cmd, "log" | "show" | "descendant") || (cmd != "descendant" && pid != pgid)
            {
                return Err(io::Error::other("invalid process group in trace"));
            }
            Ok((pid, pgid, cmd))
        })
        .collect::<io::Result<_>>()?;
    let commands: Vec<_> = entries.iter().map(|&(_, _, cmd)| cmd).collect();
    let expected = match scenario {
        "c02-session" => &["log", "show", "show", "log", "show"][..],
        "c02-cancel" => &["log", "show", "descendant", "show", "descendant"],
        _ => &["log", "show", "descendant"],
    };
    let since = Instant::now();
    let alive = |pid: i32| unsafe {
        libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    };
    loop {
        if entries
            .iter()
            .all(|&(pid, pgid, _)| !alive(pid) && !alive(-pgid))
        {
            return Ok(commands == expected);
        }
        if since.elapsed() >= limit {
            eprintln!("residual Git fixture processes: {entries:?}");
            for &(_, pgid, cmd) in &entries {
                if cmd == "show" && alive(-pgid) {
                    unsafe { libc::kill(-pgid, libc::SIGKILL) };
                }
            }
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn c02_git_command(
    args: &[OsString],
    env: impl Fn(&str) -> Option<OsString>,
) -> io::Result<Option<&'static str>> {
    let mut rest = args;
    let mut no_pager = false;
    let mut fsmonitor_arg = false;
    loop {
        match rest {
            [flag, tail @ ..] if flag == "--no-pager" => {
                no_pager = true;
                rest = tail;
            }
            [flag, value, tail @ ..] if flag == "-c" && value == "core.fsmonitor=false" => {
                fsmonitor_arg = true;
                rest = tail;
            }
            _ => break,
        }
    }
    let no_pager = no_pager || env("GIT_PAGER").as_deref() == Some(OsStr::new("cat"));
    let exact = |expected: &[&str]| rest.iter().eq(expected.iter().copied());
    match rest {
        [command, ..] if no_pager && command == "log" => Ok(Some("log")),
        [command, ..] if no_pager && command == "show" => Ok(Some("show")),
        [command, head, deref]
            if no_pager
                && command == "show-ref"
                && head == "--head"
                && deref == "--dereference" =>
        {
            Ok(None)
        }
        _ if no_pager
            && (exact(&["config", "--null", "--list"])
                || exact(&["symbolic-ref", "-q", "HEAD"])
                || exact(&["rev-parse", "--symbolic-full-name", "@{upstream}"])
                || exact(&[
                    "rev-parse",
                    "--is-bare-repository",
                    "--is-inside-work-tree",
                    "--absolute-git-dir",
                ])
                || exact(&["rev-parse", "--show-toplevel"])) =>
        {
            Ok(None)
        }
        _ if no_pager
            && exact(&[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--ahead-behind",
                "--renames",
                "--untracked-files=all",
                "--",
            ]) =>
        {
            let fsmonitor_disabled = fsmonitor_arg
                || (env("GIT_CONFIG_PARAMETERS").map_or(true, |value| value.is_empty())
                    && env("GIT_CONFIG_COUNT")
                        .and_then(|count| count.to_str()?.parse::<u32>().ok()?.checked_sub(1))
                        .is_some_and(|slot| {
                            env(&format!("GIT_CONFIG_KEY_{slot}")).as_deref()
                                == Some(OsStr::new("core.fsmonitor"))
                                && env(&format!("GIT_CONFIG_VALUE_{slot}")).as_deref()
                                    == Some(OsStr::new("false"))
                        }));
            if !fsmonitor_disabled
                || env("GIT_OPTIONAL_LOCKS").as_deref() != Some(OsStr::new("0"))
                || env("GIT_NO_LAZY_FETCH").as_deref() != Some(OsStr::new("1"))
            {
                return Err(io::Error::other("unsafe C02 Git status environment"));
            }
            Ok(None)
        }
        _ => Err(io::Error::other(format!(
            "unexpected C02 Git argv: {args:?}"
        ))),
    }
}

fn c02_git_shim(argv0: &OsStr, args: &[OsString]) -> io::Result<()> {
    let shim = std::env::var_os("TIG_C02_SHIM")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing C02 shim context"))?;
    let trace = shim.with_file_name("git-processes.txt");
    let exe = std::env::current_exe()?.canonicalize()?;
    let real_git = std::env::var_os("TIG_C02_REAL_GIT")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("missing C02 Git path"))?;
    let block = std::env::var("TIG_C02_BLOCK_SHOW").unwrap_or_default();
    if !shim.is_absolute()
        || shim.file_name() != Some(OsStr::new("git"))
        || (argv0 != "git" && argv0 != shim.as_os_str())
        || shim.canonicalize()? != exe
        || std::env::var_os("TIG_C02_TRACE").as_deref() != Some(trace.as_os_str())
        || !real_git.is_absolute()
        || real_git.canonicalize()? == exe
        || !matches!(block.as_str(), "0" | "1")
    {
        return Err(io::Error::other("invalid C02 shim context"));
    }
    let mut git = Command::new(real_git);
    git.args(args);
    let Some(command) = c02_git_command(args, |name| std::env::var_os(name))? else {
        // Preliminary commands retain the original group, sandbox and exit status.
        return Err(git.exec());
    };
    let pid = std::process::id();
    let pgid = unsafe { libc::getpgrp() };
    if pgid as u32 != pid {
        return Err(io::Error::other("unexpected C02 Git process group"));
    }
    let mut trace = OpenOptions::new().append(true).open(trace)?;
    trace.write_all(format!("{pid} {pgid} {command}\n").as_bytes())?;
    if command != "show" || block == "0" {
        return Err(git.exec());
    }
    let mut descendant = Command::new("/bin/sleep").arg("30").spawn()?;
    let result = (|| {
        let child = descendant.id();
        let group = unsafe { libc::getpgid(child as libc::pid_t) };
        if group != pgid {
            return Err(io::Error::other("unexpected C02 descendant group"));
        }
        trace.write_all(format!("{child} {group} descendant\n").as_bytes())?;
        git.status()
    })();
    if !result.as_ref().is_ok_and(ExitStatus::success) {
        let _ = descendant.kill();
    }
    let waited = descendant.wait();
    let status = result?;
    let status = if status.success() { waited? } else { status };
    std::process::exit(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
    );
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os();
    let argv0 = args.next().unwrap_or_default();
    let args: Vec<_> = args.collect();
    if Path::new(&argv0).file_name() == Some(OsStr::new("git")) {
        return c02_git_shim(&argv0, &args);
    }
    if args.first().is_some_and(|arg| arg == "--pick-editor") {
        return pick::editor();
    }
    if args.first().is_some_and(|arg| arg == "--w02-helper") {
        return w02::helper(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--supervise") {
        return supervise(&args[1..]);
    }
    if let [option, repo] = args.as_slice() {
        if option == "--r05-fixture" {
            return status::fixture(Path::new(repo));
        }
        if option == "--r05-byte-fixture" {
            return status::byte_fixture(Path::new(repo));
        }
    }
    if let [option, binary, evidence] = args.as_slice() {
        if option == "--w02" {
            return w02::run(Path::new(binary), Path::new(evidence));
        }
        if option == "--r04" {
            return r04::run(Path::new(binary), Path::new(evidence));
        }
        if option == "--r05-snapshot" {
            return status::snapshot(Path::new(binary), Path::new(evidence));
        }
        if option == "--c03" {
            return c03::run(Path::new(binary), Path::new(evidence));
        }
        if let Some(scenario @ ("w01" | "main-refresh")) =
            option.to_str().and_then(|option| option.strip_prefix("--"))
        {
            let binary = Path::new(binary).canonicalize()?;
            let root = Path::new(evidence);
            fs::create_dir(root)?;
            let root = root.canonicalize()?;
            let repo = root.join("repo");
            let home = root.join("home");
            fs::create_dir(&home)?;
            let vars = Command::new("/usr/bin/git")
                .args(["rev-parse", "--local-env-vars"])
                .output()?;
            if !vars.status.success() {
                return Err(io::Error::other(
                    "Git could not list repository environment variables",
                ));
            }
            for var in String::from_utf8_lossy(&vars.stdout).lines() {
                std::env::remove_var(var);
            }
            std::env::remove_var("GIT_TEMPLATE_DIR");
            std::env::set_var("HOME", home);
            std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
            fs::create_dir(root.join("pty"))?;
            if scenario == "w01" {
                status::write_fixture(&repo)?;
            } else {
                status::fixture(&repo)?;
            }
            if !measure(&binary, &repo, &root.join("pty"), scenario)? {
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    if let [option, baseline, candidate, frozen, evidence] = args.as_slice() {
        if option == "--search-history" {
            return search::run(
                Path::new(baseline),
                Path::new(candidate),
                Path::new(frozen),
                Path::new(evidence),
            );
        }
    }
    if let [option, wrapper, c_bin, candidate, compat, evidence] = args.as_slice() {
        if option == "--tig-pick" {
            return pick::run(
                Path::new(wrapper),
                Path::new(c_bin),
                Path::new(candidate),
                Path::new(compat),
                Path::new(evidence),
            );
        }
    }
    if let [option, baseline, candidate, evidence] = args.as_slice() {
        if option == "--native-pick" {
            return pick::native(
                Path::new(baseline),
                Path::new(candidate),
                Path::new(evidence),
            );
        }
        if option == "--k01" {
            return k01::run(
                Path::new(baseline),
                Path::new(candidate),
                Path::new(evidence),
            );
        }
    }
    let [binary, repo, evidence, scenario] = args.as_slice() else {
        eprintln!("usage: tig-pty-baseline BIN REPO NEW-EVIDENCE-DIR SCENARIO");
        eprintln!("       tig-pty-baseline --c03|--r04|--r05-snapshot|--w02 BIN NEW-EVIDENCE-DIR");
        eprintln!("       tig-pty-baseline --k01 C_BIN RUST_BIN NEW-EVIDENCE-DIR");
        eprintln!("       tig-pty-baseline --native-pick PICK_BIN REPO NEW-EVIDENCE-DIR");
        eprintln!("       tig-pty-baseline --search-history C_BIN RUST_BIN FROZEN_TEST_TMP_MAIN NEW-EVIDENCE-DIR");
        eprintln!("       tig-pty-baseline --tig-pick C_WRAPPER C_BIN_DIR RUST_PICK COMPAT_WRAPPER NEW-EVIDENCE-DIR");
        std::process::exit(2);
    };
    let binary = PathBuf::from(binary).canonicalize()?;
    if matches!(scenario.to_str(), Some("w01" | "main-refresh")) {
        return Err(io::Error::other(
            "Use the scenario flag to create an isolated write fixture",
        ));
    }
    let repo = PathBuf::from(repo).canonicalize()?;
    let evidence = Path::new(evidence);
    fs::create_dir(evidence)?;
    if !measure(&binary, &repo, evidence, &scenario.to_string_lossy())? {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c02_classifies_git_prefixes_and_rejects_other_probes() {
        let classify = |args: &[&str]| {
            c02_git_command(&args.iter().map(OsString::from).collect::<Vec<_>>(), |_| {
                None
            })
        };
        assert_eq!(classify(&["--no-pager", "log"]).unwrap(), Some("log"));
        assert_eq!(
            classify(&["-c", "core.fsmonitor=false", "--no-pager", "show"]).unwrap(),
            Some("show")
        );
        assert_eq!(
            classify(&[
                "--no-pager",
                "-c",
                "core.fsmonitor=false",
                "show-ref",
                "--head",
                "--dereference",
            ])
            .unwrap(),
            None
        );
        assert!(classify(&["--no-pager", "show-ref", "--delete"]).is_err());
        assert!(classify(&["--no-pager", "-c", "core.fsmonitor=hook", "log"]).is_err());
        assert!(classify(&["--no-pager", "-c", "show"]).is_err());
        assert_eq!(
            classify(&["--no-pager", "rev-parse", "--show-toplevel"]).unwrap(),
            None
        );
        assert!(classify(&["--no-pager", "rev-parse", "--verify", "HEAD"]).is_err());
        assert!(classify(&["--no-pager", "symbolic-ref", "HEAD", "refs/heads/other"]).is_err());
        assert!(classify(&["--no-pager", "update-index", "--refresh"]).is_err());
    }

    #[test]
    fn c02_status_requires_production_read_only_environment() {
        let argv = [
            "--no-pager",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ahead-behind",
            "--renames",
            "--untracked-files=all",
            "--",
        ]
        .map(OsString::from);
        let safe_env = |name: &str| match name {
            "GIT_PAGER" => Some("cat".into()),
            "GIT_OPTIONAL_LOCKS" => Some("0".into()),
            "GIT_NO_LAZY_FETCH" | "GIT_CONFIG_COUNT" => Some("1".into()),
            "GIT_CONFIG_KEY_0" => Some("core.fsmonitor".into()),
            "GIT_CONFIG_VALUE_0" => Some("false".into()),
            _ => None,
        };
        assert_eq!(c02_git_command(&argv, safe_env).unwrap(), None);
        assert!(c02_git_command(&argv, |_| None).is_err());
        let parameters = |name: &str| match name {
            "GIT_CONFIG_PARAMETERS" => Some("'core.fsmonitor'='true'".into()),
            _ => safe_env(name),
        };
        assert!(c02_git_command(&argv, parameters).is_err());
        let prefixed = [OsString::from("-c"), OsString::from("core.fsmonitor=false")]
            .into_iter()
            .chain(argv)
            .collect::<Vec<_>>();
        assert_eq!(c02_git_command(&prefixed, parameters).unwrap(), None);
    }

    #[test]
    fn live_history_pid_blocks_idle_even_with_an_exit_record() -> io::Result<()> {
        let mut child = Command::new("/bin/sleep").arg("60").spawn()?;
        let pid = child.id();
        let sid = format!("history-P{pid:08x}");
        let trace = format!(
            r#"{{"event":"start","sid":"{sid}"}}
{{"event":"cmd_name","sid":"{sid}","name":"log","hierarchy":"log"}}
{{"event":"exit","sid":"{sid}","code":0}}
"#
        );
        let live = history::load_proof(&trace, "", false, pid_gone);
        child.kill()?;
        child.wait()?;
        assert!(live.is_none());
        assert!(history::load_proof(&trace, "", false, pid_gone).is_some());
        Ok(())
    }

    #[test]
    fn pty_decodes_visible_screen_and_preserves_size() -> io::Result<()> {
        let (mut master, mut slave) = pty()?;
        assert!(tty_restored(&termios(&slave)?, &termios(&slave)?));
        slave.write_all(b"hidden\x1b[2J\x1b[Hp01-visible")?;
        let mut buffer = [0; 256];
        let mut parser = vt100::Parser::new(ROWS, COLS, 0);
        while !parser.screen().contents().contains("p01-visible") {
            let n = master.read(&mut buffer)?;
            parser.process(&buffer[..n]);
        }
        assert!(!parser.screen().contents().contains("hidden"));
        assert_eq!(parser.screen().size(), (ROWS, COLS));
        Ok(())
    }
}
