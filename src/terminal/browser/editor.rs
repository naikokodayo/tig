// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::git::trace::TraceCommand as _;
#[cfg(unix)]
use std::os::fd::FromRawFd;
#[cfg(unix)]
use std::path::PathBuf;
use std::{ffi::OsStr, io::Write, path::Path};

impl Browser {
    pub(in crate::terminal) fn disable_editor_line_number(&mut self) {
        self.config.set(&mut [
            b"set".to_vec(),
            b"editor-line-number".to_vec(),
            b"=".to_vec(),
            b"no".to_vec(),
        ]);
    }

    // Editor precedence and historical blob handling follow display.c and tree.c.
    pub(super) fn prepare_editor(&mut self) -> io::Result<()> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        let selection = self.file_selection();
        let diff = matches!(pane.format, Format::Diff | Format::Log);
        let diff_location = diff
            .then(|| pane.patch.editor_location(pane.position))
            .flatten();
        let (path, mut line, revision) = if let Some((path, line)) = diff_location {
            (path.as_os_str(), line, None)
        } else {
            if diff && pane.stage.is_none() {
                return Err(io::Error::other("No working tree file to edit"));
            }
            let selection = selection
                .as_ref()
                .ok_or_else(|| io::Error::other("Nothing to edit"))?;
            (
                selection.path,
                selection.line.map(|line| line + 1),
                selection.revision.as_deref(),
            )
        };
        if let Some(change) = self
            .selected_change()
            .and_then(|selection| selection.change.as_ref())
        {
            if change.code == b'D' {
                return Err(io::Error::other("File has been deleted."));
            }
            if pane.stage.is_some() && change.group == status::Group::Untracked {
                line = Some(pane.position + 1);
            }
        }
        let root = self.context.discover()?.and_then(|repo| repo.work_tree);
        let history = revision.filter(|_| matches!(pane.format, Format::Tree | Format::Blob));
        let head = if history.is_some() {
            let output = self
                .context
                .command(["rev-parse", "--verify", "HEAD"], false)
                .traced_output()?;
            output.status.success().then_some(output.stdout)
        } else {
            None
        };
        let at_head = history.is_some_and(|revision| {
            revision == "HEAD"
                || head
                    .as_deref()
                    .is_some_and(|head| head.strip_suffix(b"\n") == Some(revision.as_bytes()))
        });
        let path = Path::new(path);
        let regular = root.as_ref().is_some_and(|root| {
            root.join(path)
                .metadata()
                .is_ok_and(|metadata| metadata.is_file())
        });
        let modified_blob = at_head && pane.format == Format::Blob && regular && {
            #[cfg(unix)]
            let mut status = self.context.literal_path_command(
                ["-c", "core.fsmonitor=false", "status", "--porcelain"],
                [root.as_ref().unwrap().join(path)],
            );
            #[cfg(windows)]
            let mut status = self
                .context
                .literal_path_command(["status", "--porcelain"], [path]);
            let output = status.env("GIT_OPTIONAL_LOCKS", "0").traced_output()?;
            !output.status.success() || !output.stdout.is_empty()
        };
        let historical = history
            .filter(|_| !at_head || (pane.format == Format::Blob && (!regular || modified_blob)));
        let editor = std::env::var_os("TIG_EDITOR")
            .or_else(|| std::env::var_os("GIT_EDITOR"))
            .or_else(|| {
                if cfg!(windows) {
                    return None;
                }
                let output = self
                    .context
                    .command(["config", "--get", "core.editor"], false)
                    .traced_output()
                    .ok()?;
                let value = output.stdout.strip_suffix(b"\n")?;
                (output.status.success() && !value.is_empty())
                    .then(|| OsStr::from_bytes(value).to_owned())
            })
            .or_else(|| std::env::var_os("VISUAL"))
            .or_else(|| std::env::var_os("EDITOR"))
            .unwrap_or_else(|| if cfg!(windows) { "notepad.exe" } else { "vi" }.into());
        if editor.is_empty() {
            return Err(io::Error::other("Editor command is empty"));
        }

        let mut temp_file = None;
        let file = if let Some(revision) = historical {
            let output = self
                .context
                .read_only_command(blob::args(revision, Some(path.as_os_str())))
                .traced_output()?;
            if !output.status.success() {
                return Err(io::Error::other(crate::git::OutputStatus {
                    status: output.status,
                    stderr: output.stderr,
                }));
            }
            let name = path.file_name().unwrap_or(OsStr::new("unknown"));
            #[cfg(unix)]
            let (path, mut file) = {
                let suffix_len = i32::try_from(name.len() + 1).map_err(io::Error::other)?;
                let mut template = std::env::temp_dir()
                    .join("tigblob.XXXXXX.")
                    .into_os_string()
                    .into_vec();
                template.extend_from_slice(name.as_bytes());
                template.push(0);
                // SAFETY: the mutable NUL-terminated template has six Xs before the suffix.
                let fd = unsafe { libc::mkstemps(template.as_mut_ptr().cast(), suffix_len) };
                if fd == -1 {
                    return Err(io::Error::last_os_error());
                }
                template.pop();
                let path = PathBuf::from(OsString::from_vec(template));
                (path, unsafe { File::from_raw_fd(fd) })
            };
            #[cfg(windows)]
            let (path, mut file) = crate::platform::windows::temp::file(name)?;
            if let Err(error) = file.write_all(&output.stdout) {
                let _ = std::fs::remove_file(&path);
                return Err(error);
            }
            temp_file = Some(path.clone());
            path
        } else {
            if !regular {
                return Err(io::Error::other(format!(
                    "Failed to open file: {}",
                    path.display()
                )));
            }
            #[cfg(windows)]
            {
                crate::platform::windows::git::editable_path(root.as_ref().unwrap(), path)?
            }
            #[cfg(unix)]
            if matches!(path.as_os_str().as_bytes().first(), Some(b'-' | b'+')) {
                Path::new(".").join(path)
            } else {
                path.to_owned()
            }
        };
        #[cfg(unix)]
        let mut command = {
            let mut shell = editor;
            shell.push(" \"$@\"");
            let mut command = Command::new("/bin/sh");
            command.args([OsStr::new("-c"), &shell, OsStr::new("tig-editor")]);
            command
        };
        #[cfg(windows)]
        let mut command = crate::platform::windows::editor(&editor)?;
        command.current_dir(root.as_ref().unwrap_or(&self.context.cwd));
        if self.config.enabled(b"editor-line-number", true)
            && let Some(line) = line
        {
            command.arg(format!("+{line}"));
        }
        command.arg(file);
        self.external = Some(External {
            command,
            silent: false,
            echo: false,
            quick: true,
            exit: false,
            editor: true,
            temp_file,
        });
        Ok(())
    }
}
