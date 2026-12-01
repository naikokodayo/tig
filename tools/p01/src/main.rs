// SPDX-License-Identifier: GPL-2.0-or-later
#[cfg(not(target_os = "macos"))]
compile_error!("The P01 runner requires macOS");

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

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
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: ROWS,
        ws_col: COLS,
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
        && before.c_ispeed == after.c_ispeed
        && before.c_ospeed == after.c_ospeed
}

struct Session {
    child: Child,
    master: File,
    control: UnixStream,
    screen: vt100::Parser,
    transcript: Vec<u8>,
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
        let mut raw = [0; 4];
        match self.control.read(&mut raw) {
            Ok(0) => Err(io::Error::other("TTY supervisor exited without a status")),
            Ok(4) => Ok(Some(ExitStatus::from_raw(i32::from_ne_bytes(raw)))),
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
        while since.elapsed() < LIMIT {
            if self.read(10)? && self.screen.screen().contents().contains(text) {
                return Ok(Some(since.elapsed().as_micros()));
            }
        }
        Ok(None)
    }

    fn finish(&mut self) -> io::Result<Option<ExitStatus>> {
        self.master.write_all(b"Q")?;
        let started = Instant::now();
        loop {
            self.read(10)?;
            if let Some(status) = self.exit()? {
                while self.read(0)? {}
                return Ok(Some(status));
            }
            if started.elapsed() >= LIMIT {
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
    let status = Command::new(&args[1]).args(&args[2..]).status()?;
    control.write_all(&status.into_raw().to_ne_bytes())?;
    control.read(&mut [0])?;
    Ok(())
}

fn measure(binary: &Path, repo: &Path, evidence: &Path, scenario: &str) -> io::Result<bool> {
    let (args, input, anchor, action): (&[&str], Option<Vec<u8>>, &str, _) = match scenario {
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
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown scenario",
            ))
        }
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
        format!("cwd={repo:?}\nexe={binary:?}\nargs={args:?}\nPTY={ROWS}x{COLS}\nresize_rows={RESIZED_ROWS}\nstart={anchor:?}\naction={action:?}\nquit=Q\n"),
    )?;
    let (control, peer) = UnixStream::pair()?;
    control.set_nonblocking(true)?;
    let fd = peer.as_raw_fd();
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--supervise")
        .arg(fd.to_string())
        .arg(binary)
        .args(args)
        .current_dir(repo)
        .stdin(stdin)
        .stdout(slave.try_clone()?)
        .stderr(File::create(evidence.join("stderr.bin"))?);
    unsafe {
        cmd.pre_exec(move || {
            check(libc::setsid())?;
            check(libc::ioctl(libc::STDOUT_FILENO, libc::TIOCSCTTY.into(), 0))?;
            check(libc::fcntl(fd, libc::F_SETFD, 0))
        });
    }
    let start = Instant::now();
    let child = cmd
        .spawn()
        .map_err(|error| io::Error::other(format!("spawn: {error}")))?;
    drop(cmd);
    drop(peer);
    let mut session = Session {
        child,
        master,
        control,
        screen: vt100::Parser::new(ROWS, COLS, 0),
        transcript: Vec::new(),
    };
    let ready = session.anchor(start, anchor)?;
    let first = session.screen.screen().contents();
    let response = if let (Some(_), Some((input, loaded, expected))) = (ready, action) {
        let mut screen = session.screen.screen().contents();
        if !screen.contains(loaded) {
            session.anchor(Instant::now(), loaded)?;
            screen = session.screen.screen().contents();
        }
        let done = screen.contains(loaded) && !screen.contains(expected);
        let response = if done {
            let sent = Instant::now();
            match input {
                Action::Key(key) => session.master.write_all(&[key])?,
                Action::Resize => session.resize()?,
            }
            session.anchor(sent, expected)?
        } else {
            None
        };
        fs::write(evidence.join("before-action.screen"), screen)?;
        response
    } else {
        None
    };
    let last = session.screen.screen().contents();
    let exit = session.finish()?;
    let timeout = exit.is_none();
    let elapsed = start.elapsed().as_micros();
    let after = termios(&slave)?;
    let restored = tty_restored(&before, &after);
    let cursor = !session.screen.screen().hide_cursor();
    fs::write(evidence.join("first.screen"), first)?;
    fs::write(evidence.join("last.screen"), last)?;
    fs::write(evidence.join("tty.bin"), &session.transcript)?;
    fs::write(
        evidence.join("termios.txt"),
        format!("{before:?}\n{after:?}\n"),
    )?;
    let success = ready.is_some()
        && (action.is_none() || response.is_some())
        && exit.is_some_and(|status| status.success())
        && restored
        && cursor;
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
    if !timeout {
        session.control.shutdown(std::net::Shutdown::Write)?;
        if !session.child.wait()?.success() {
            return Err(io::Error::other("TTY supervisor failed"));
        }
    }
    Ok(success)
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--supervise") {
        return supervise(&args[1..]);
    }
    let [binary, repo, evidence, scenario] = args.as_slice() else {
        eprintln!("usage: tig-pty-baseline BIN REPO NEW-EVIDENCE-DIR SCENARIO");
        std::process::exit(2);
    };
    let binary = PathBuf::from(binary).canonicalize()?;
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
