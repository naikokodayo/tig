// SPDX-License-Identifier: GPL-2.0-or-later
use super::trace::{self, TraceCommand as _};
#[cfg(windows)]
use crate::platform::windows::{console::pipe_ready, job::Job};
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::{
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
};

#[cfg(unix)]
type Cancel = UnixStream;
#[cfg(windows)]
type Cancel = Arc<AtomicBool>;
use std::{
    fmt,
    io::{self, Read},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        mpsc::{SyncSender, TrySendError},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Debug)]
pub struct OutputStatus {
    pub status: ExitStatus,
    pub stderr: Vec<u8>,
}

impl OutputStatus {
    pub(crate) fn unknown_revision(&self) -> bool {
        self.status.code() == Some(128)
            && self.stderr.split(|&byte| byte == b'\n').any(|line| {
                line.starts_with(b"fatal: bad revision ")
                    || line.starts_with(b"fatal: invalid object name ")
                    || (line.starts_with(b"fatal: ambiguous argument ")
                        && (line.ends_with(b"unknown revision or path not in the working tree.")
                            || line.ends_with(b"both revision and filename")))
            })
    }
}

impl fmt::Display for OutputStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "git {}", self.status)?;
        if !self.stderr.is_empty() {
            write!(
                formatter,
                ": {}",
                String::from_utf8_lossy(&self.stderr).trim_end()
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for OutputStatus {}

#[derive(Debug)]
pub struct ReadEvent {
    pub request_id: u64,
    pub kind: ReadEventKind,
}

#[derive(Debug)]
pub enum ReadEventKind {
    Batch(Vec<u8>),
    Finished(OutputStatus),
    Error(io::Error),
}

pub struct ReadProcess {
    stop: Cancel,
    worker: Option<JoinHandle<()>>,
}

impl ReadProcess {
    /// The receiver should retire this request ID before cancelling. Batches
    /// already enqueued remain available to drain. The wake callback must return
    /// promptly so the worker can observe cancellation.
    pub fn spawn(
        request_id: u64,
        mut command: Command,
        events: SyncSender<ReadEvent>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        Self::spawn_inner(request_id, &mut command, None, false, events, wake)
    }

    pub fn spawn_filtered(
        request_id: u64,
        command: Option<Command>,
        mut filter: Command,
        events: SyncSender<ReadEvent>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        let producer = if let Some(mut command) = command {
            let mut producer = spawn_child(&mut command, false)?;
            let input = producer.0.as_mut().unwrap().stdout.take().unwrap();
            filter.stdin(Stdio::from(input));
            Some(producer)
        } else {
            None
        };
        Self::spawn_inner(request_id, &mut filter, producer, true, events, wake)
    }

    fn spawn_inner(
        request_id: u64,
        command: &mut Command,
        producer: Option<ReadChild>,
        isolate: bool,
        events: SyncSender<ReadEvent>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        #[cfg(unix)]
        let (cancel, stop) = {
            let (cancel, stop) = UnixStream::pair()?;
            cancel.set_nonblocking(true)?;
            (cancel, stop)
        };
        #[cfg(windows)]
        let (cancel, stop) = {
            let cancel = Arc::new(AtomicBool::new(false));
            (Arc::clone(&cancel), cancel)
        };
        let child = spawn_child(command, isolate)?;
        let worker = thread::Builder::new()
            .name("tig-git-read".into())
            .spawn(move || {
                let send = |kind| {
                    let mut event = ReadEvent { request_id, kind };
                    while !cancelled(&cancel) {
                        match events.try_send(event) {
                            Ok(()) => {
                                wake();
                                return true;
                            }
                            Err(TrySendError::Full(pending)) => {
                                event = pending;
                                thread::park_timeout(Duration::from_millis(2));
                            }
                            Err(TrySendError::Disconnected(_)) => return false,
                        }
                    }
                    false
                };
                let result = read_child(child, producer, &cancel, &send);
                match result {
                    Ok(Some(status)) => {
                        send(ReadEventKind::Finished(status));
                    }
                    Err(error) => {
                        send(ReadEventKind::Error(error));
                    }
                    Ok(None) => {}
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }

    pub fn cancel(&mut self) {
        if let Some(worker) = self.worker.take() {
            #[cfg(unix)]
            let _ = self.stop.shutdown(Shutdown::Write);
            #[cfg(windows)]
            self.stop.store(true, Ordering::Relaxed);
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

impl Drop for ReadProcess {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(unix)]
fn cancelled(mut stream: &Cancel) -> bool {
    loop {
        match stream.read(&mut [0]) {
            Ok(_) => return true,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return error.kind() != io::ErrorKind::WouldBlock,
        }
    }
}

#[cfg(windows)]
fn cancelled(cancel: &Cancel) -> bool {
    cancel.load(Ordering::Relaxed)
}

#[cfg(unix)]
fn spawn_child(command: &mut Command, isolate: bool) -> io::Result<ReadChild> {
    if isolate {
        // SAFETY: setsid is async-signal-safe and detaches the filter from Tig's terminal.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    } else {
        command.process_group(0);
    }
    let trace_stderr = trace::stderr_tracing(command);
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .traced_spawn()?;
    Ok(ReadChild(Some(child), trace_stderr))
}

#[cfg(windows)]
fn spawn_child(command: &mut Command, _isolate: bool) -> io::Result<ReadChild> {
    trace::preflight(command)?;
    let trace_stderr = trace::stderr_tracing(command);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (job, child) = Job::spawn(command, |command| command.traced_spawn())?;
    Ok(ReadChild(Some(child), trace_stderr, Some(job)))
}

struct ReadChild(Option<Child>, bool, #[cfg(windows)] Option<Job>);

impl ReadChild {
    #[cfg(unix)]
    fn terminate(&mut self) -> io::Result<ExitStatus> {
        let child = self.0.as_mut().unwrap();
        // SAFETY: this unreaped child owns its process group.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        let result = child.wait();
        if result.is_ok() {
            self.0 = None;
        }
        result
    }

    #[cfg(unix)]
    fn try_finish(&mut self) -> io::Result<Option<ExitStatus>> {
        let child = self.0.as_mut().unwrap();
        // WNOWAIT holds the PID and group identity until descendants are signalled.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: waitid writes to a valid siginfo_t for the owned child.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id() as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        // SAFETY: WEXITED with P_PID reports a SIGCHLD record, or a zero PID.
        if unsafe { info.si_pid() } == 0 {
            return Ok(None);
        }
        self.terminate().map(Some)
    }
    #[cfg(windows)]
    fn try_finish(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = self.0.as_mut().unwrap().try_wait()?;
        if result.is_some() {
            self.0 = None;
            drop(self.2.take());
        }
        Ok(result)
    }

    #[cfg(windows)]
    fn terminate(&mut self) -> io::Result<ExitStatus> {
        drop(self.2.take());
        self.0.take().unwrap().wait()
    }
}

impl Drop for ReadChild {
    fn drop(&mut self) {
        if self.0.is_some() {
            let _ = self.terminate();
        }
    }
}

fn read_child(
    mut child: ReadChild,
    mut producer: Option<ReadChild>,
    cancel: &Cancel,
    send: &impl Fn(ReadEventKind) -> bool,
) -> io::Result<Option<OutputStatus>> {
    let process = child.0.as_mut().unwrap();
    let mut stdout = process.stdout.take();
    let mut stderr = process.stderr.take();
    let mut producer_stderr = producer
        .as_mut()
        .and_then(|child| child.0.as_mut()?.stderr.take());
    let mut errors = Vec::new();
    let mut bytes = [0; 64 * 1024];

    loop {
        let pipes_closed = stdout.is_none() && stderr.is_none();
        if pipes_closed && let Some(mut status) = child.try_finish()? {
            if let Some(upstream) = &mut producer
                && let Some(result) = upstream.try_finish()?
            {
                if status.success() && !result.success() {
                    status = result;
                }
            }
            return Ok(Some(OutputStatus {
                status,
                stderr: errors,
            }));
        }
        #[cfg(unix)]
        let [cancel_ready, stdout_ready, stderr_ready, producer_ready] = {
            let mut descriptors = [
                cancel.as_raw_fd(),
                stdout.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                stderr.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                producer_stderr.as_ref().map_or(-1, AsRawFd::as_raw_fd),
            ]
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: descriptors is a live, initialized array for the duration of poll().
            let ready = unsafe {
                libc::poll(
                    descriptors.as_mut_ptr(),
                    descriptors.len() as _,
                    if pipes_closed { 10 } else { -1 },
                )
            };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            descriptors.map(|fd| fd.revents != 0)
        };
        #[cfg(windows)]
        let [cancel_ready, stdout_ready, stderr_ready, producer_ready] = {
            if cancelled(cancel) {
                return Ok(None);
            }
            let stdout_ready = stdout
                .as_ref()
                .map(pipe_ready)
                .transpose()?
                .unwrap_or(false);
            let stderr_ready = stderr
                .as_ref()
                .map(pipe_ready)
                .transpose()?
                .unwrap_or(false);
            let producer_ready = producer_stderr
                .as_ref()
                .map(pipe_ready)
                .transpose()?
                .unwrap_or(false);
            if !stdout_ready && !stderr_ready && !producer_ready {
                thread::park_timeout(Duration::from_millis(4));
            }
            [
                cancelled(cancel),
                stdout_ready,
                stderr_ready,
                producer_ready,
            ]
        };
        if cancel_ready {
            return Ok(None);
        }
        if stdout_ready {
            match read(stdout.as_mut().unwrap(), &mut bytes)? {
                0 => stdout = None,
                count if !send(ReadEventKind::Batch(bytes[..count].to_vec())) => return Ok(None),
                _ => {}
            }
        }
        if producer_ready {
            match read(producer_stderr.as_mut().unwrap(), &mut bytes)? {
                0 => producer_stderr = None,
                count => {
                    if producer.as_ref().is_some_and(|child| child.1) {
                        trace::stderr(&bytes[..count]);
                    }
                    errors.extend_from_slice(&bytes[..count]);
                }
            }
        }
        if stderr_ready {
            match read(stderr.as_mut().unwrap(), &mut bytes)? {
                0 => stderr = None,
                count => {
                    if child.1 {
                        trace::stderr(&bytes[..count]);
                    }
                    errors.extend_from_slice(&bytes[..count]);
                }
            }
        }
    }
}

fn read(pipe: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    loop {
        match pipe.read(bytes) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}
