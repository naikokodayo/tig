// SPDX-License-Identifier: GPL-2.0-or-later
use crate::platform::OsStrExt;
#[cfg(unix)]
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Output},
    sync::{Mutex, OnceLock},
};

static TRACE: OnceLock<PathBuf> = OnceLock::new();
static APPEND: Mutex<()> = Mutex::new(());

pub(crate) fn configure(cwd: &Path) {
    if let Some(path) = std::env::var_os("TIG_TRACE").filter(|path| !path.is_empty()) {
        let _ = TRACE.set(cwd.join(path));
    }
}

pub(crate) fn enabled() -> bool {
    TRACE.get().is_some()
}

fn argv(command: &Command) -> Option<Vec<u8>> {
    let mut args = command.get_args();
    #[cfg(windows)]
    let launcher = command
        .get_args()
        .next()
        .is_some_and(|arg| arg == crate::platform::windows::git::LAUNCH);
    #[cfg(unix)]
    let launcher = false;
    let program = match command.get_program().as_bytes() {
        _ if launcher => {
            args.next();
            std::ffi::OsStr::new("git.exe")
        }
        b"/usr/bin/sandbox-exec" => {
            // Skip the launcher and its profile. Record the actual Git argv.
            if args.next()? != "-p" {
                return None;
            }
            args.nth(1)?
        }
        #[cfg(target_os = "linux")]
        value if value == super::sandbox::PROGRAM.as_bytes() => {
            args.by_ref().find(|arg| *arg == "--")?;
            args.next()?
        }
        _ => command.get_program(),
    };
    let name = Path::new(program).file_name()?;
    #[cfg(unix)]
    let git = name == "git";
    #[cfg(windows)]
    let git = name.eq_ignore_ascii_case("git.exe");
    if !git {
        return None;
    }
    let mut row = Vec::new();
    for arg in std::iter::once(program).chain(args) {
        row.extend_from_slice(arg.as_bytes());
        row.push(b' ');
    }
    row.push(b'\n');
    Some(row)
}

fn append(bytes: &[u8]) {
    let Some(path) = TRACE.get() else { return };
    if bytes.is_empty() {
        return;
    }
    let Ok(_guard) = APPEND.lock() else { return };
    #[cfg(unix)]
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        // SAFETY: this descriptor remains valid until the end of the block.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            let _ = file.write_all(bytes);
        }
    }
    #[cfg(windows)]
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(bytes);
    }
}

pub(super) fn preflight(command: &Command) -> io::Result<()> {
    #[cfg(windows)]
    crate::platform::windows::check_spawn(command)?;
    let _ = command;
    Ok(())
}

fn record(command: &Command) -> bool {
    if enabled()
        && let Some(row) = argv(command)
    {
        append(&row);
        return true;
    }
    false
}

fn startup_error(_command: &Command, error: io::Error) -> io::Error {
    #[cfg(target_os = "linux")]
    if _command.get_program() == super::sandbox::PROGRAM {
        return io::Error::other(format!(
            "Linux read-only Git and previews require {} and Linux 5.11+ with namespaces and seccomp: {error}",
            super::sandbox::PROGRAM,
        ));
    }
    error
}

pub(crate) trait TraceCommand {
    fn traced_output(&mut self) -> io::Result<Output>;
    fn traced_spawn(&mut self) -> io::Result<Child>;
    fn traced_status(&mut self) -> io::Result<ExitStatus>;
}

impl TraceCommand for Command {
    fn traced_output(&mut self) -> io::Result<Output> {
        preflight(self)?;
        let trace = record(self);
        let result = self.output().map_err(|error| startup_error(self, error))?;
        if trace {
            append(&result.stderr);
        }
        Ok(result)
    }

    fn traced_spawn(&mut self) -> io::Result<Child> {
        preflight(self)?;
        record(self);
        self.spawn().map_err(|error| startup_error(self, error))
    }

    fn traced_status(&mut self) -> io::Result<ExitStatus> {
        preflight(self)?;
        record(self);
        self.status().map_err(|error| startup_error(self, error))
    }
}

pub(super) fn stderr_tracing(command: &Command) -> bool {
    enabled() && argv(command).is_some()
}

pub(super) fn stderr(bytes: &[u8]) {
    append(bytes);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn trace_records_git_argv_after_sandbox_prefix_without_reencoding() {
        let path = OsStr::from_bytes(b"path with space\n\xff");
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command.args(["-p", "profile", "git", "--no-pager", "log", "--"]);
        command.arg(path);
        assert_eq!(
            argv(&command).unwrap(),
            b"git --no-pager log -- path with space\n\xff \n"
        );
        assert!(argv(&Command::new("other")).is_none());
    }
}
