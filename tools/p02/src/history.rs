// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{git_command, git_status, HISTORY_ARGS};
use std::{
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, ChildStderr, ChildStdout, Stdio},
};

pub(crate) struct HistoryLoad {
    child: Child,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    partial: Vec<u8>,
    errors: Vec<u8>,
    reaped: bool,
}

impl HistoryLoad {
    pub(crate) fn start() -> io::Result<Self> {
        let mut child = git_command(&HISTORY_ARGS, false)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        Ok(Self {
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            partial: Vec::new(),
            errors: Vec::new(),
            reaped: false,
        })
    }

    pub(crate) fn poll_fds(&self) -> [libc::pollfd; 2] {
        [
            self.stdout.as_ref().map_or(-1, AsRawFd::as_raw_fd),
            self.stderr.as_ref().map_or(-1, AsRawFd::as_raw_fd),
        ]
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
    }

    pub(crate) fn read_ready(
        &mut self,
        stdout: bool,
        stderr: bool,
        history: &mut Vec<(String, String)>,
    ) -> io::Result<()> {
        let mut bytes = [0; 64 * 1024];
        if stdout && let Some(pipe) = &mut self.stdout {
            let count = read(pipe, &mut bytes)?;
            match count {
                Some(0) => {
                    self.stdout = None;
                    push_line(&self.partial, history);
                }
                Some(count) => parse(&bytes[..count], &mut self.partial, history),
                None => {}
            }
        }
        if stderr && let Some(pipe) = &mut self.stderr {
            match read(pipe, &mut bytes)? {
                Some(0) => self.stderr = None,
                Some(count) => self.errors.extend_from_slice(&bytes[..count]),
                None => {}
            }
        }
        Ok(())
    }

    pub(crate) fn finished(&mut self) -> io::Result<bool> {
        if self.stdout.is_none()
            && self.stderr.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.reaped = true;
            git_status(status, &self.errors)?;
            return Ok(true);
        }
        Ok(false)
    }
}

impl Drop for HistoryLoad {
    fn drop(&mut self) {
        if !self.reaped {
            // SAFETY: this unreaped child owns its process group.
            unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

fn read(pipe: &mut impl Read, bytes: &mut [u8]) -> io::Result<Option<usize>> {
    match pipe.read(bytes) {
        Ok(count) => Ok(Some(count)),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(error) => Err(error),
    }
}

fn push_line(line: &[u8], history: &mut Vec<(String, String)>) {
    let line = String::from_utf8_lossy(line);
    if let Some((oid, subject)) = line.split_once(' ') {
        history.push((oid.to_owned(), subject.to_owned()));
    }
}

fn parse(bytes: &[u8], partial: &mut Vec<u8>, history: &mut Vec<(String, String)>) {
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        if let Some(line) = line.strip_suffix(b"\n") {
            if partial.is_empty() {
                push_line(line.strip_suffix(b"\r").unwrap_or(line), history);
            } else {
                partial.extend_from_slice(line);
                push_line(partial.strip_suffix(b"\r").unwrap_or(partial), history);
                partial.clear();
            }
        } else {
            partial.extend_from_slice(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_preserves_rows_across_pipe_reads() {
        let mut partial = Vec::new();
        let mut rows = Vec::new();
        parse(b"first immediate\nsecond caf\xc3", &mut partial, &mut rows);
        assert_eq!(rows, [("first".into(), "immediate".into())]);
        parse(b"\xa9\r", &mut partial, &mut rows);
        parse(b"\nthird \xff", &mut partial, &mut rows);
        push_line(&partial, &mut rows);
        assert_eq!(
            rows,
            [
                ("first".into(), "immediate".into()),
                ("second".into(), "café".into()),
                ("third".into(), "�".into()),
            ]
        );
    }
}
