// SPDX-License-Identifier: GPL-2.0-or-later
use crate::platform::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::path::Path;
use std::{
    ffi::{OsStr, OsString},
    io,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

mod read;
#[cfg(target_os = "linux")]
mod sandbox;
pub(crate) mod trace;
pub use read::{OutputStatus, ReadEvent, ReadEventKind, ReadProcess};
use trace::TraceCommand as _;

#[derive(Debug)]
pub struct Context {
    pub cwd: PathBuf,
    alias_work_tree: Option<PathBuf>,
}

impl Context {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            alias_work_tree: None,
        }
    }

    pub fn from_invocation(cwd: PathBuf, git_prefix: Option<&OsStr>) -> io::Result<Self> {
        if let Some(prefix) = git_prefix.filter(|prefix| !prefix.is_empty()) {
            let cwd = cwd.canonicalize()?;
            let subdir = cwd.join(prefix).canonicalize()?;
            if !subdir.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            Ok(Self {
                cwd: subdir,
                alias_work_tree: Some(cwd),
            })
        } else {
            Ok(Self::new(cwd))
        }
    }

    pub fn command(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        forward_stdin: bool,
    ) -> Command {
        #[cfg(unix)]
        let command = Command::new("git");
        #[cfg(windows)]
        let command = crate::platform::windows::git::command();
        let mut command = self.git_process(command, forward_stdin);
        command.args(args);
        command
    }

    pub(crate) fn read_only_command(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Command {
        #[cfg(windows)]
        return self.command(args, false);
        #[cfg(unix)]
        {
            let mut command = self.git_process(self.sandboxed_command("git"), false);
            let count = match std::env::var_os("GIT_CONFIG_COUNT") {
                None => Some(0),
                Some(count) => count.to_str().and_then(|value| value.parse::<u32>().ok()),
            }
            .and_then(|count| count.checked_add(1));
            if let Some(next) = count
                && std::env::var_os("GIT_CONFIG_PARAMETERS").is_none_or(|value| value.is_empty())
            {
                let slot = next - 1;
                command
                    .env("GIT_CONFIG_COUNT", next.to_string())
                    .env(format!("GIT_CONFIG_KEY_{slot}"), "core.fsmonitor")
                    .env(format!("GIT_CONFIG_VALUE_{slot}"), "false");
            } else {
                // Git applies GIT_CONFIG_PARAMETERS after the numbered entries.
                command.args(["-c", "core.fsmonitor=false"]);
            }
            command
                .args(args)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env("GIT_NO_LAZY_FETCH", "1");
            command
        }
    }

    pub(crate) fn sandboxed_command(&self, program: impl AsRef<OsStr>) -> Command {
        #[cfg(windows)]
        {
            let _ = program;
            Command::new(crate::platform::windows::git::HELPER)
        }
        #[cfg(unix)]
        {
            // Git config can invoke filters and helpers even during a read.
            #[cfg(target_os = "macos")]
            let mut command = {
                let mut command = Command::new("/usr/bin/sandbox-exec");
                command.args([
                "-p",
                r#"(version 1) (allow default) (deny file-write*) (allow file-write* (literal "/dev/null"))"#,
            ]);
                command.arg(program);
                command
            };
            #[cfg(target_os = "linux")]
            let mut command = sandbox::command(program, &self.cwd);

            command.current_dir(&self.cwd).stdin(Stdio::null());
            command
        }
    }

    fn git_process(&self, mut command: Command, forward_stdin: bool) -> Command {
        command.current_dir(&self.cwd).env("GIT_PAGER", "cat");
        command.stdin(if forward_stdin {
            Stdio::inherit()
        } else {
            Stdio::null()
        });
        if let Some(work_tree) = &self.alias_work_tree {
            command
                .env("GIT_WORK_TREE", work_tree)
                .env("GIT_PREFIX", "");
        }
        command
    }

    /// Use for paths from Git output or a view selection. CLI pathspecs use command().
    pub fn literal_path_command(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        paths: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Command {
        let mut command = self.command(["--literal-pathspecs"], false);
        command.args(args).arg("--").args(paths);
        // Git rejects combinations of the global pathspec modes.
        for key in [
            "GIT_GLOB_PATHSPECS",
            "GIT_NOGLOB_PATHSPECS",
            "GIT_ICASE_PATHSPECS",
        ] {
            command.env_remove(key);
        }
        command
    }

    /// Classify a suffix of original argv using Git's revision/path rules.
    pub(crate) fn implicit_path_start(&self, input: &[OsString]) -> io::Result<Option<usize>> {
        let output = self
            .read_only_command(["rev-parse", "--no-revs", "--no-flags"])
            .args(input)
            .env("LC_ALL", "C")
            .traced_output()?;
        let bytes = checked(output)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        path_suffix(input, &bytes).map(Some).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Git path output does not match argv",
            )
        })
    }

    pub fn discover(&self) -> io::Result<Option<Repo>> {
        let output = self
            .command(
                [
                    "rev-parse",
                    "--is-bare-repository",
                    "--is-inside-work-tree",
                    "--absolute-git-dir",
                ],
                false,
            )
            .env("LC_ALL", "C")
            .traced_output()?;
        if output.status.code() == Some(128)
            && [
                &b"fatal: not a git repository (or any of the parent directories"[..],
                &b"fatal: not a git repository (or any parent up to mount point "[..],
            ]
            .iter()
            .any(|prefix| output.stderr.starts_with(prefix))
        {
            return Ok(None);
        }
        let stdout = checked(output)?;
        let mut fields = stdout.splitn(3, |&byte| byte == b'\n');
        let bare = parse_bool(fields.next())?;
        let inside_work_tree = parse_bool(fields.next())?;
        let git_dir = as_path(fields.next().ok_or_else(invalid_repo_output)?.to_vec())?;
        let work_tree = if inside_work_tree {
            Some(as_path(self.rev_parse("--show-toplevel")?)?)
        } else {
            None
        };
        Ok(Some(Repo {
            git_dir,
            work_tree,
            bare,
        }))
    }

    fn rev_parse(&self, option: &str) -> io::Result<Vec<u8>> {
        checked(self.command(["rev-parse", option], false).traced_output()?)
    }

    /// Fresh reference snapshot. Git prohibits spaces and newlines in ref names.
    pub fn refs(&self) -> io::Result<Vec<Reference>> {
        let output = self.refs_command()?.traced_output()?;
        if std::env::var_os("TIG_LS_REMOTE").is_none_or(|value| value.is_empty())
            && output.status.code() == Some(1)
            && output.stdout.is_empty()
            && output.stderr.is_empty()
        {
            return Ok(Vec::new());
        }
        Self::parse_refs(&checked(output)?)
    }

    pub(crate) fn refs_command(&self) -> io::Result<Command> {
        if let Some(value) = std::env::var_os("TIG_LS_REMOTE").filter(|value| !value.is_empty()) {
            let args = crate::config::words(value.as_bytes(), false)?;
            let (program, args) = args
                .split_first()
                .ok_or_else(|| io::Error::other("Empty TIG_LS_REMOTE command"))?;
            let mut command = self.sandboxed_command(OsStr::from_bytes(program));
            command
                .args(args.iter().map(|arg| OsStr::from_bytes(arg)))
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env("GIT_NO_LAZY_FETCH", "1");
            Ok(command)
        } else {
            Ok(self.read_only_command(["show-ref", "--head", "--dereference"]))
        }
    }

    pub(crate) fn parse_refs(bytes: &[u8]) -> io::Result<Vec<Reference>> {
        bytes
            .split_inclusive(|&byte| byte == b'\n')
            .map(|line| {
                let line = line.strip_suffix(b"\n").unwrap_or(line);
                let mut fields = line.splitn(2, |&byte| matches!(byte, b' ' | b'\t'));
                let oid = fields.next().unwrap();
                let name = fields.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid Git ref record")
                })?;
                let name = name.trim_ascii_start();
                if !matches!(oid.len(), 40 | 64)
                    || !oid.iter().all(u8::is_ascii_hexdigit)
                    || name.is_empty()
                    || name.iter().any(u8::is_ascii_whitespace)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid Git ref record",
                    ));
                }
                Ok(Reference {
                    oid: oid.to_vec(),
                    name: OsString::from_vec(name.to_vec()),
                })
            })
            .collect()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Repo {
    pub git_dir: PathBuf,
    pub work_tree: Option<PathBuf>,
    pub bare: bool,
}

#[cfg(unix)]
impl Repo {
    pub fn discover(cwd: &Path) -> io::Result<Option<Self>> {
        Context::new(cwd.to_path_buf()).discover()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Reference {
    pub oid: Vec<u8>,
    pub name: OsString,
}

pub(crate) fn checked(output: Output) -> io::Result<Vec<u8>> {
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(OutputStatus {
            status: output.status,
            stderr: output.stderr,
        }))
    }
}

pub(crate) fn path_suffix(input: &[OsString], mut output: &[u8]) -> Option<usize> {
    // Match Git output to the original operands, including embedded newlines.
    for (i, arg) in input.iter().enumerate().rev() {
        output = output.strip_suffix(b"\n")?.strip_suffix(arg.as_bytes())?;
        if output.is_empty() {
            return Some(i);
        }
    }
    None
}

fn invalid_repo_output() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Git repository discovery output",
    )
}

fn parse_bool(value: Option<&[u8]>) -> io::Result<bool> {
    match value {
        Some(b"true") => Ok(true),
        Some(b"false") => Ok(false),
        _ => Err(invalid_repo_output()),
    }
}

fn as_path(mut bytes: Vec<u8>) -> io::Result<PathBuf> {
    // Git appends one LF even when the Unix path already contains one.
    if bytes.pop() != Some(b'\n') || bytes.is_empty() {
        return Err(invalid_repo_output());
    }
    Ok(OsString::from_vec(bytes).into())
}

/// Accumulate NUL-delimited Git machine output across arbitrary pipe boundaries.
#[derive(Default)]
pub struct NulFrames {
    partial: Vec<u8>,
}

impl NulFrames {
    pub fn push(&mut self, bytes: &[u8], mut record: impl FnMut(&[u8])) {
        for part in bytes.split_inclusive(|&byte| byte == 0) {
            if let Some(complete) = part.strip_suffix(b"\0") {
                if self.partial.is_empty() {
                    record(complete);
                } else {
                    self.partial.extend_from_slice(complete);
                    record(&self.partial);
                    self.partial.clear();
                }
            } else {
                self.partial.extend_from_slice(part);
            }
        }
    }

    #[cfg(unix)]
    pub fn finish(self) -> io::Result<()> {
        if self.partial.is_empty() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete Git NUL record",
            ))
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
