// SPDX-License-Identifier: GPL-3.0-or-later
use super::native_program;
use crate::platform::windows_git_policy::{allowed_config, denied, relative_path, validate};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, ExitStatus, Stdio},
};
use windows_sys::Win32::Storage::FileSystem::{
    GetVolumeInformationW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

pub(crate) const LAUNCH: &str = "--internal-windows-git-read";
pub(crate) const HELPER: &str = "read-only helper\0";

pub(crate) fn command() -> Command {
    let mut command =
        Command::new(std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tig\0")));
    command.arg(LAUNCH);
    command
}

fn ordinary(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

pub(super) fn pin_directory(path: &Path) -> io::Result<File> {
    let directory = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || !ordinary(&metadata) {
        return Err(denied("reparse point or non-directory in repository path"));
    }
    Ok(directory)
}

pub(super) fn repo(cwd: &Path) -> io::Result<(PathBuf, Vec<File>)> {
    if !matches!(cwd.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
    {
        return Err(denied("expected a local drive path"));
    }
    let volume = cwd.ancestors().last().unwrap();
    let wide: Vec<_> = volume.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is a terminated drive root.
    if unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) }
        != DRIVE_FIXED
    {
        return Err(denied("only fixed local drives are supported"));
    }
    let mut filesystem = [0; 16];
    // SAFETY: the volume name is terminated and the only output buffer has the specified length.
    if unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if !filesystem.starts_with(&[b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0]) {
        return Err(denied("only NTFS repositories are supported"));
    }
    let mut root = None;
    let mut directories = Vec::new();
    // Keep directory handles without FILE_SHARE_DELETE across config validation and Git.
    for dir in cwd.ancestors().collect::<Vec<_>>().into_iter().rev() {
        directories.push(pin_directory(dir)?);
    }
    for dir in cwd.ancestors() {
        if root.is_none() {
            match fs::symlink_metadata(dir.join(".git")) {
                Ok(metadata) if metadata.is_dir() && ordinary(&metadata) => {
                    directories.push(pin_directory(&dir.join(".git"))?);
                    root = Some(dir.to_owned())
                }
                Ok(_) => return Err(denied("indirect .git directories are unsupported")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    root.map(|root| (root, directories))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not a git repository"))
}

fn reject_metadata(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(denied(format!(
            "unsupported repository metadata {}",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn config_file(root: &Path) -> io::Result<File> {
    let git = root.join(".git");
    for directory in ["objects", "objects/info", "objects/pack", "refs"] {
        let metadata = fs::symlink_metadata(git.join(directory))?;
        if !ordinary(&metadata) || !metadata.is_dir() {
            return Err(denied("indirect object or ref directories are unsupported"));
        }
    }
    for path in [
        "commondir",
        "config.worktree",
        "objects/info/alternates",
        "objects/info/http-alternates",
    ] {
        reject_metadata(&git.join(path))?;
    }
    for file in fs::read_dir(git.join("objects/pack"))? {
        let file = file?;
        if !ordinary(&fs::symlink_metadata(file.path())?)
            || file
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("promisor"))
        {
            return Err(denied("indirect or promisor packs are unsupported"));
        }
    }
    let config = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(git.join("config"))?;
    let metadata = config.metadata()?;
    if !metadata.is_file() || !ordinary(&metadata) {
        return Err(denied("repository config must be a regular file"));
    }
    Ok(config)
}

pub(super) fn git(exe: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(exe);
    command.current_dir(cwd).env_clear();
    if let Some(system) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system);
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.attributesFile=/dev/null",
        ]);
    command
}

pub(crate) fn editable_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
    if !ordinary(&fs::symlink_metadata(root)?) {
        return Err(denied("working tree root cannot be a reparse point"));
    }
    let path = path
        .to_str()
        .filter(|path| relative_path(path))
        .ok_or_else(|| denied("editor path must be relative to the working tree"))?;
    let mut cursor = root.to_owned();
    for component in Path::new(path).components() {
        let Component::Normal(component) = component else {
            return Err(denied("editor path must be a normal working tree file"));
        };
        if component.eq_ignore_ascii_case(".git") || component.as_encoded_bytes().contains(&b'~') {
            return Err(denied("Git metadata and short aliases are unsupported"));
        }
        cursor.push(component);
        if !ordinary(&fs::symlink_metadata(&cursor)?) {
            return Err(denied("editor paths cannot cross reparse points"));
        }
    }
    if !cursor.is_file() {
        return Err(denied("editor path must be a regular file"));
    }
    Ok(cursor)
}

pub(super) fn git_executable() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("TIG_NATIVE_GIT") {
        let executable = Path::new(&path);
        if !executable.is_absolute()
            || !executable
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("git.exe"))
        {
            return Err(denied("TIG_NATIVE_GIT must be an absolute path to git.exe"));
        }
        return native_program(&path);
    }
    native_program(OsStr::new("git.exe"))
}

pub(super) fn checked_config(exe: &Path, root: &Path) -> io::Result<File> {
    let _config = config_file(root)?;
    let config = git(exe, root)
        .args(["config", "--no-includes", "--null", "--list", "--file"])
        .arg(root.join(".git/config"))
        .stdin(Stdio::null())
        .output()?;
    if !config.status.success() {
        return Err(denied("cannot validate repository config"));
    }
    allowed_config(&config.stdout)?;
    Ok(_config)
}

pub(crate) fn run(args: &[OsString]) -> io::Result<ExitStatus> {
    let (verb, sub) = validate(args)?;
    if std::env::var_os("GIT_WORK_TREE").is_some() {
        return Err(denied("Git worktree overrides are unsupported"));
    }
    let cwd = std::env::current_dir()?;
    let (root, _directories) = repo(&cwd)?;
    let exe = git_executable()?;
    let _config = checked_config(&exe, &root)?;
    let git_dir = root.join(".git");
    let literal = usize::from(args.first().is_some_and(|arg| arg == "--literal-pathspecs"));
    let cwd = if sub > literal {
        let path = Path::new(&args[literal + 1]);
        if !path.is_absolute() || path.canonicalize()? != root.canonicalize()? {
            return Err(denied(
                "Git -C may only name the discovered working tree root",
            ));
        }
        &root
    } else {
        &cwd
    };
    let mut command = git(&exe, cwd);
    command
        .env("GIT_DIR", &git_dir)
        .env("GIT_COMMON_DIR", &git_dir)
        .env("GIT_WORK_TREE", &root);
    command.args(&args[..literal]).arg(verb);
    if matches!(verb, "diff" | "show" | "log") {
        command.args(["--no-ext-diff", "--no-textconv", "--ignore-submodules=all"]);
    } else if verb == "status" {
        command.arg("--ignore-submodules=all");
    }
    command.args(&args[sub + 1..]).status()
}
