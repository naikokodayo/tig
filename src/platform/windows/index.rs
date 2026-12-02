// SPDX-License-Identifier: GPL-3.0-or-later
use super::{git, temp};
use std::{
    fs::{self, File, FileTimes, OpenOptions},
    io::{self, Read},
    mem::{offset_of, size_of},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::{copy_nonoverlapping, null_mut},
    time::SystemTime,
};
use windows_sys::Win32::{
    Foundation::GENERIC_WRITE,
    Storage::FileSystem::{
        FileDispositionInfo, FileRenameInfo, GetFinalPathNameByHandleW, SetFileInformationByHandle,
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO,
        FILE_SHARE_READ,
    },
};

pub(crate) struct Edit {
    root: PathBuf,
    path: PathBuf,
    exe: PathBuf,
    _directories: Vec<File>,
    metadata: File,
    _config: File,
    _worktree: File,
    original: Option<(Vec<u8>, SystemTime)>,
    head: String,
    lock: File,
    scratch: Option<PathBuf>,
    committed: bool,
}

impl Edit {
    pub(crate) fn begin(expected_root: &Path, relative: &Path) -> io::Result<Self> {
        let (root, mut directories) = git::repo(expected_root)?;
        if root != expected_root {
            return Err(io::Error::other(
                "Working tree changed before updating the index",
            ));
        }
        let path = git::editable_path(&root, relative)?;
        for directory in path
            .parent()
            .unwrap()
            .ancestors()
            .take_while(|dir| *dir != root)
        {
            directories.push(git::pin_directory(directory)?);
        }
        let worktree = open_read(&path)?;
        let git_dir = root.join(".git");
        let metadata = git::pin_directory(&git_dir)?;
        let exe = git::git_executable()?;
        let config = git::checked_config(&exe, &root)?;
        let objects = git_dir.join("objects");
        directories.push(git::pin_directory(&objects)?);
        for entry in fs::read_dir(objects)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.as_encoded_bytes().len() == 2
                && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            {
                directories.push(git::pin_directory(&entry.path())?);
            }
        }

        // OpenOptions validates create_new against its write flag before using the access mask.
        let lock = OpenOptions::new()
            .write(true)
            .access_mode(GENERIC_WRITE | DELETE)
            .share_mode(0)
            .create_new(true)
            .open(git_dir.join("index.lock"))
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(error.kind(), "Git index.lock already exists")
                } else {
                    error
                }
            })?;
        let mut edit = Self {
            root,
            path: relative.to_owned(),
            exe,
            metadata,
            _directories: directories,
            _config: config,
            _worktree: worktree,
            original: None,
            head: String::new(),
            lock,
            scratch: None,
            committed: false,
        };
        edit.head = edit.read_head()?;
        edit.original = read_index(&git_dir.join("index"))?;
        edit.scratch = Some(temp::directory(&git_dir, "tig-index")?);
        if let Some((original, modified)) = &edit.original {
            use std::io::Write;
            let mut copy = File::create_new(edit.scratch.as_ref().unwrap().join("index"))?;
            copy.write_all(original)?;
            copy.set_times(FileTimes::new().set_modified(*modified))?;
        }
        Ok(edit)
    }

    fn command(&self) -> std::process::Command {
        let mut command = git::git(&self.exe, &self.root);
        let git_dir = self.root.join(".git");
        command
            .env("GIT_DIR", &git_dir)
            .env("GIT_COMMON_DIR", &git_dir)
            .env("GIT_WORK_TREE", &self.root);
        command
    }

    fn read_head(&self) -> io::Result<String> {
        let output = crate::git::checked(
            self.command()
                .args(["rev-parse", "--verify", "HEAD"])
                .output()?,
        )?;
        let head = std::str::from_utf8(&output)
            .map_err(io::Error::other)?
            .trim_end();
        if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::other("Expected an existing Git HEAD"));
        }
        Ok(head.into())
    }

    fn entries(&self, index: &Path) -> io::Result<(Vec<Vec<u8>>, Vec<Vec<u8>>)> {
        let output = crate::git::checked(
            self.command()
                .env("GIT_INDEX_FILE", index)
                .args(["ls-files", "--stage", "-z"])
                .output()?,
        )?;
        let target = self.path.to_str().unwrap().replace('\\', "/");
        let (mut selected, mut untouched) = (Vec::new(), Vec::new());
        for record in output
            .split(|&byte| byte == 0)
            .filter(|record| !record.is_empty())
        {
            let path = record
                .splitn(2, |&byte| byte == b'\t')
                .nth(1)
                .ok_or_else(|| io::Error::other("Invalid scratch index record"))?;
            if path == target.as_bytes() {
                selected.push(record.to_vec());
            } else {
                untouched.push(record.to_vec());
            }
        }
        Ok((selected, untouched))
    }

    pub(crate) fn apply(&mut self, unstage: bool) -> io::Result<()> {
        let scratch = self.scratch.as_ref().unwrap();
        let index = scratch.join("index");
        let git_dir = self.root.join(".git");
        let (before, untouched) = self.entries(&index)?;
        let mut command = self.command();
        let mut hooks = std::ffi::OsString::from("core.hooksPath=");
        hooks.push(scratch);
        command
            .args(["-c"])
            .arg(hooks)
            .args([
                "-c",
                "maintenance.auto=false",
                "-c",
                "gc.auto=0",
                "--literal-pathspecs",
            ])
            .env("GIT_INDEX_FILE", &index);
        if unstage {
            command.args(["reset", "-q", "--no-refresh", &self.head, "--"]);
        } else {
            command.args(["add", "--"]);
        }
        crate::git::checked(command.arg(&self.path).output()?)?;
        let (after, others) = self.entries(&index)?;
        if others != untouched || after == before {
            return Err(io::Error::other(
                "Git did not update only the selected index entry",
            ));
        }
        if self.read_head()? != self.head {
            return Err(io::Error::other("HEAD changed during the index operation"));
        }
        if read_index(&git_dir.join("index"))? != self.original {
            return Err(io::Error::other("Index changed outside Git's lock"));
        }
        let mut updated = open_read(&index)?;
        io::copy(&mut updated, &mut self.lock)?;
        self.lock
            .set_times(FileTimes::new().set_modified(updated.metadata()?.modified()?))?;
        self.lock.sync_all()?;
        publish(&self.lock, &self.metadata)
            .map_err(|error| io::Error::other(format!("Could not replace Git index: {error}")))?;
        self.committed = true;
        Ok(())
    }
}

fn open_read(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !crate::platform::regular_metadata(&file.metadata()?) {
        return Err(io::Error::other(
            "Expected a regular file without a reparse point",
        ));
    }
    Ok(file)
}

fn read_index(path: &Path) -> io::Result<Option<(Vec<u8>, SystemTime)>> {
    match open_read(path) {
        Ok(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(Some((bytes, file.metadata()?.modified()?)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn publish(lock: &File, parent: &File) -> io::Result<()> {
    // FileRenameInfo accepts a full destination path with a null RootDirectory.
    let mut name = vec![0_u16; 32768];
    // SAFETY: parent is the pinned directory and name is a writable UTF-16 buffer.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            parent.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        )
    } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= name.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Git directory path too long",
        ));
    }
    name.truncate(length);
    name.extend(r"\index".encode_utf16());
    let name_bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>() + name_bytes;
    let mut buffer = vec![0_usize; size.div_ceil(size_of::<usize>())];
    let rename = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the aligned buffer holds the header and the full name. The lock
    // and pinned directory stay open during the handle-based replacement.
    unsafe {
        (*rename).Anonymous.ReplaceIfExists = true;
        (*rename).RootDirectory = null_mut();
        (*rename).FileNameLength = name_bytes as u32;
        let filename = buffer
            .as_mut_ptr()
            .cast::<u8>()
            .add(offset_of!(FILE_RENAME_INFO, FileName))
            .cast::<u16>();
        copy_nonoverlapping(name.as_ptr(), filename, name.len());
        if SetFileInformationByHandle(
            lock.as_raw_handle(),
            FileRenameInfo,
            rename.cast(),
            size as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

impl Drop for Edit {
    fn drop(&mut self) {
        if !self.committed {
            let discard = FILE_DISPOSITION_INFO { DeleteFile: true };
            // SAFETY: the live lock was opened with DELETE; dropping it completes deletion.
            unsafe {
                SetFileInformationByHandle(
                    self.lock.as_raw_handle(),
                    FileDispositionInfo,
                    (&discard as *const FILE_DISPOSITION_INFO).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
        if let Some(scratch) = &self.scratch {
            let _ = fs::remove_dir_all(scratch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_and_index_paths_refuse_escape_and_git_metadata() -> io::Result<()> {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(temp::directory(&std::env::temp_dir(), "tig-edit-path")?);
        let root = fixture.0.join("repo");
        fs::create_dir(&root)?;
        fs::create_dir(root.join(".git"))?;
        fs::write(root.join(".git/config"), b"metadata")?;
        fs::write(root.join("selected.txt"), b"selected")?;
        fs::write(fixture.0.join("outside.txt"), b"outside")?;

        assert_eq!(
            git::editable_path(&root, Path::new("selected.txt"))?,
            root.join("selected.txt")
        );
        for path in ["../outside.txt", ".git/config", "GIT~1/config", "NUL"] {
            assert!(
                git::editable_path(&root, Path::new(path)).is_err(),
                "{path}"
            );
        }
        assert_eq!(fs::read(fixture.0.join("outside.txt"))?, b"outside");
        assert_eq!(fs::read(root.join(".git/config"))?, b"metadata");
        Ok(())
    }
}
