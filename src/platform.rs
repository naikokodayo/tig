// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs::{Metadata, OpenOptions};
#[cfg(unix)]
use std::{fs::File, io};

#[cfg(unix)]
pub(crate) use libc::{gmtime_r as gmtime, localtime_r as localtime, strftime};
#[cfg(unix)]
pub(crate) use std::os::unix::ffi::{OsStrExt, OsStringExt};

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(any(windows, test))]
#[path = "platform/windows/git_policy.rs"]
mod windows_git_policy;
#[cfg(unix)]
pub(crate) fn duplicate_stdin() -> io::Result<File> {
    use std::os::fd::AsFd;
    Ok(File::from(io::stdin().as_fd().try_clone_to_owned()?))
}

#[cfg(windows)]
pub(crate) use windows::duplicate_stdin;
#[cfg(windows)]
pub(crate) use windows::{gmtime, localtime, strftime, OsStrExt, OsStringExt};

pub(crate) trait PrivateOpenOptions {
    fn no_follow(&mut self) -> &mut Self;
    fn private_nonblocking(&mut self) -> &mut Self;
}

impl PrivateOpenOptions for OpenOptions {
    fn no_follow(&mut self) -> &mut Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            self.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            self.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        }
    }

    fn private_nonblocking(&mut self) -> &mut Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            self.mode(0o600).custom_flags(libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        self.no_follow();
        self
    }
}

pub(crate) fn regular_metadata(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_file()
}

pub(crate) fn home_directory() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    #[cfg(windows)]
    let home = home
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(std::env::home_dir);
    home
}
