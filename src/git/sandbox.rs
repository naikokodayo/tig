// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Seek, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::Command,
};

pub(super) const PROGRAM: &str = "/usr/bin/bwrap";

pub(super) fn command(program: impl AsRef<OsStr>, cwd: &Path) -> Command {
    let mut command = Command::new(PROGRAM);
    command.args([
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--chdir",
    ]);
    command.arg(cwd);
    let policy = socket_policy();
    if let Ok(file) = &policy {
        command.arg("--seccomp").arg(file.as_raw_fd().to_string());
    }
    command.arg("--").arg(program);
    // SAFETY: pre_exec uses the owned policy FD and raw syscalls. Preserve
    // only the intended extra FD on exec, keeping Rust's error pipe intact.
    unsafe {
        command.pre_exec(move || {
            let file = policy.as_ref().map_err(|error| {
                io::Error::from_raw_os_error(error.raw_os_error().unwrap_or(libc::EIO))
            })?;
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == -1
                || libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

fn socket_policy() -> io::Result<File> {
    use libc::*;

    // Mounts protect filesystem operations. Existing pathname Unix sockets
    // remain reachable across network namespaces, so also disable socket
    // creation and io_uring (which can submit socket operations).
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xc000_00b7;
    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xc000_003e;
    const LOAD: u16 = (BPF_LD | BPF_W | BPF_ABS) as u16;
    const EQ: u16 = (BPF_JMP | BPF_JEQ | BPF_K) as u16;
    const BITS: u16 = (BPF_JMP | BPF_JSET | BPF_K) as u16;
    const RET: u16 = (BPF_RET | BPF_K) as u16;
    let policy = [
        (LOAD, 0, 0, 4), // seccomp_data.arch
        (EQ, 1, 0, AUDIT_ARCH),
        (RET, 0, 0, SECCOMP_RET_KILL_PROCESS),
        (LOAD, 0, 0, 0),           // seccomp_data.nr
        (BITS, 2, 0, 0x4000_0000), // x32 syscall numbering
        (EQ, 1, 0, SYS_socket as u32),
        (EQ, 0, 1, SYS_io_uring_setup as u32),
        (RET, 0, 0, SECCOMP_RET_ERRNO | EACCES as u32),
        (RET, 0, 0, SECCOMP_RET_ALLOW),
    ];

    // SAFETY: name is NUL-terminated, and a successful call returns our FD.
    let fd = unsafe { memfd_create(c"tig-read-policy".as_ptr(), MFD_CLOEXEC) };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    for (code, on_true, on_false, value) in policy {
        file.write_all(&code.to_ne_bytes())?;
        file.write_all(&[on_true, on_false])?;
        file.write_all(&value.to_ne_bytes())?;
    }
    file.rewind()?;
    Ok(file)
}
