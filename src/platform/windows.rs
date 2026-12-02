// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt as WideStr, OsStringExt as WideString},
        io::{AsRawHandle, BorrowedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) mod console;
pub(crate) mod job;
pub(crate) mod temp;

pub(crate) trait OsStrExt {
    fn from_bytes(bytes: &[u8]) -> &OsStr;
    fn as_bytes(&self) -> &[u8];
}

impl OsStrExt for OsStr {
    fn from_bytes(bytes: &[u8]) -> &OsStr {
        // An historical Git name outside UTF-8 cannot be addressed by git.exe.
        // An embedded NUL makes native file/argv APIs reject that path.
        OsStr::new(std::str::from_utf8(bytes).unwrap_or("\0"))
    }

    fn as_bytes(&self) -> &[u8] {
        self.as_encoded_bytes()
    }
}

pub(crate) trait OsStringExt {
    fn from_vec(bytes: Vec<u8>) -> OsString;
}

impl OsStringExt for OsString {
    fn from_vec(bytes: Vec<u8>) -> OsString {
        match String::from_utf8(bytes) {
            Ok(value) => value.into(),
            Err(_) => OsString::from("\0"),
        }
    }
}

pub(crate) const UNSANDBOXED_GIT: &str = "git.exe\0";
pub(crate) const UNSANDBOXED_HELPER: &str = "read-only helper\0";

pub(crate) fn check_spawn(command: &Command) -> io::Result<()> {
    if matches!(
        command.get_program().to_str(),
        Some(UNSANDBOXED_GIT | UNSANDBOXED_HELPER)
    ) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Git read-only isolation is unavailable on Windows",
        ));
    }
    Ok(())
}

pub(crate) fn native_program(program: &OsStr) -> io::Result<PathBuf> {
    let mut name = PathBuf::from(program);
    if name.extension().is_none() {
        name.set_extension("exe");
    }
    if !name
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a native executable (.exe)",
        ));
    }
    if name.is_absolute() {
        return name.canonicalize();
    }
    if name.components().count() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "executable path must be absolute",
        ));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("executable not found: {}", name.display()),
            )
        })?
        .canonicalize()
}

pub(crate) fn editor(value: &OsStr) -> io::Result<Command> {
    if Path::new(value).is_absolute() && Path::new(value).is_file() {
        return Ok(Command::new(native_program(value)?));
    }
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid editor command",
        ));
    }
    wide.push(0);
    let argv = split_command_line(&wide)?;
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::other("Editor command is empty"))?;
    let mut command = Command::new(native_program(program)?);
    command.args(args);
    Ok(command)
}

fn split_command_line(command: &[u16]) -> io::Result<Vec<OsString>> {
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
    let mut argc = 0;
    // SAFETY: callers pass a terminated command line, and argc is writable.
    let argv = unsafe { CommandLineToArgvW(command.as_ptr(), &mut argc) };
    if argv.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the API returns argc NUL-terminated strings in a single allocation.
    let args = unsafe {
        let args = (0..argc as usize)
            .map(|i| {
                let start = *argv.add(i);
                let len = (0..).take_while(|&n| *start.add(n) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(start, len))
            })
            .collect();
        LocalFree(argv.cast());
        args
    };
    Ok(args)
}

pub(crate) fn duplicate_stdin() -> io::Result<File> {
    let raw = std::io::stdin().as_raw_handle();
    if raw.is_null() || raw == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(io::Error::other("standard input is unavailable"));
    }
    // SAFETY: standard input is owned by the process and is not replaced by Tig on Windows.
    let input = unsafe { BorrowedHandle::borrow_raw(raw) };
    Ok(File::from(input.try_clone_to_owned()?))
}

pub(crate) unsafe fn localtime(time: *const libc::time_t, out: *mut libc::tm) -> *mut libc::tm {
    if unsafe { libc::localtime_s(out, time) } == 0 {
        out
    } else {
        std::ptr::null_mut()
    }
}

pub(crate) unsafe fn gmtime(time: *const libc::time_t, out: *mut libc::tm) -> *mut libc::tm {
    if unsafe { libc::gmtime_s(out, time) } == 0 {
        out
    } else {
        std::ptr::null_mut()
    }
}

unsafe extern "C" {
    pub(crate) fn strftime(
        output: *mut libc::c_char,
        capacity: usize,
        format: *const libc::c_char,
        time: *const libc::tm,
    ) -> usize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readonly_git_and_helpers_cannot_spawn() {
        use crate::git::{trace::TraceCommand as _, Context};
        let context = Context::new(std::env::current_dir().unwrap());
        assert_eq!(
            context
                .command(["status"], false)
                .traced_output()
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            context
                .read_only_command(["status"])
                .traced_spawn()
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            context
                .sandboxed_command("helper.exe")
                .traced_status()
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn editor_parser_preserves_unicode_and_backslashes() {
        let command: Vec<_> = r#""C:\Program Files\编辑器.exe" "" "C:\目录
ew file.txt""#
            .encode_utf16()
            .chain([0])
            .collect();
        assert_eq!(
            split_command_line(&command).unwrap(),
            [
                OsString::from(r"C:\Program Files\编辑器.exe"),
                OsString::new(),
                OsString::from(
                    r"C:\目录
ew file.txt"
                ),
            ]
        );
    }

    #[test]
    fn invalid_git_names_cannot_become_a_different_native_argument() {
        assert_eq!(OsStr::from_bytes("目录".as_bytes()), "目录");
        assert!(OsStr::from_bytes(b"path\xff")
            .as_encoded_bytes()
            .contains(&0));
        assert!(OsString::from_vec(b"path\xff".to_vec())
            .as_encoded_bytes()
            .contains(&0));
    }
}
