// SPDX-License-Identifier: GPL-3.0-or-later
// Patch selection follows Tig by Jonas Fonseca and contributors.
use super::{
    requests::Prompt,
    status::{Change, Group, Selection},
    *,
};
use crate::git::checked;
use crate::git::trace::TraceCommand as _;
use crate::platform::OsStrExt;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::{
    ffi::OsStr,
    fs::{self, FileTimes, OpenOptions},
    io::Write,
    path::PathBuf,
    process::Stdio,
};

pub(super) struct WriteSelection {
    selection: Selection,
    changes: Vec<Change>,
    #[cfg(unix)]
    preview: Option<Vec<u8>>,
    patch: Option<Vec<u8>>,
    discard: bool,
}

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

impl Browser {
    pub(super) fn stage_write_request(&mut self, request: &[u8], area: Rect) -> io::Result<()> {
        if request == b"stage-split-chunk" {
            let pane = self.panes[self.focus].as_mut().unwrap();
            if let Err(error) = split(pane) {
                self.report(Some(error.to_string()));
            }
            return Ok(());
        }
        let write = match self
            .prepare_stage_write(request, usize::from(self.areas(area)[self.focus].width))
        {
            Ok(write) => write,
            Err(error) => {
                self.report(Some(error.to_string()));
                return Ok(());
            }
        };
        if write.discard {
            self.prompt = Some(Prompt::Discard(write));
            self.report(Some(
                "Are you sure you want to revert changes? [y/N]".into(),
            ));
        } else {
            self.execute_stage_write(write)?;
        }
        Ok(())
    }

    fn prepare_stage_write(&self, request: &[u8], width: usize) -> io::Result<WriteSelection> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        let status = self
            .stage_status()
            .ok_or_else(|| invalid("Open the status view and select a file"))?;
        let selection = self
            .selected_change()
            .ok_or_else(|| invalid("Nothing to update"))?;
        #[cfg(windows)]
        if request != b"status-update"
            || pane.stage.is_some()
            || !selection.change.as_ref().is_some_and(|change| {
                change.old_path.is_none() && matches!(change.code, b'M' | b'A' | b'?')
            })
        {
            return Err(invalid("Windows supports staging or unstaging one regular file from status; discard and partial updates are disabled"));
        }
        let discard = request == b"status-revert";
        let partial = matches!(request, b"stage-update-line" | b"stage-update-part");
        if pane.loading() || self.panes[0].as_ref().unwrap().loading() {
            return Err(invalid("Wait for the changes to finish loading"));
        }
        if selection.group == Group::Untracked && pane.stage.is_some() && pane.rows.is_empty() {
            return Err(invalid("Nothing to update"));
        }
        if discard && selection.group != Group::Unstaged {
            return Err(invalid(if selection.group == Group::Staged {
                "Cannot revert changes to staged files"
            } else {
                "Cannot revert changes to untracked files"
            }));
        }
        let lines = patch_lines(&pane.stage_bytes);
        let chunk = (pane.stage.is_some() && selection.group != Group::Untracked)
            .then(|| chunk_at(&lines, pane.position))
            .flatten();
        let patch = match chunk {
            Some((file, start, end)) => {
                let path = pane
                    .patch
                    .file_at(pane.position)
                    .ok_or_else(|| invalid("Cannot determine the patch path"))?;
                if !status
                    .changes(selection.group)
                    .any(|change| change.path == path && change.code != b'U')
                    || selection
                        .change
                        .as_ref()
                        .is_some_and(|change| change.path != path)
                {
                    return Err(invalid("The patch does not match the selected change"));
                }
                if lines[file..start]
                    .iter()
                    .any(|line| line.starts_with(b"rename ") || line.starts_with(b"copy "))
                {
                    return Err(invalid("Select the file to update a rename or copy"));
                }
                if partial
                    && (pane.wrap
                        && (file..=pane.position).any(|row| pane.parts(row, width).len() > 1)
                        || lines[file..start].iter().any(|line| {
                            line.starts_with(b"new file mode ")
                                || line.starts_with(b"deleted file mode ")
                        }))
                {
                    return Err(invalid("Select an unwrapped change in an existing file"));
                }
                Some(make_patch(
                    &lines,
                    file,
                    start,
                    end,
                    pane.position,
                    request,
                    selection.group == Group::Staged,
                )?)
            }
            None if partial => return Err(invalid("Please select a change to stage")),
            None if discard && selection.change.is_none() => {
                return Err(invalid("Cannot revert changes to multiple files"));
            }
            None => None,
        };
        let changes = selection.change.clone().map_or_else(
            || status.changes(selection.group).cloned().collect(),
            |change| vec![change],
        );
        if changes.is_empty() {
            return Err(invalid("Nothing to update"));
        }
        if discard
            && changes
                .iter()
                .any(|change| change.code == b'U' || change.code == b'R')
        {
            return Err(invalid(
                "Resolve unmerged or renamed files in Git before discarding changes",
            ));
        }
        if changes
            .iter()
            .any(|change| change.path.as_bytes().ends_with(b"/"))
        {
            return Err(invalid("Expand untracked directories before staging"));
        }
        #[cfg(unix)]
        let preview = (pane.stage.is_some() && selection.group != Group::Untracked).then(|| {
            pane.stage_original
                .as_ref()
                .unwrap_or(&pane.stage_bytes)
                .clone()
        });
        Ok(WriteSelection {
            selection: selection.clone(),
            changes,
            #[cfg(unix)]
            preview,
            patch,
            discard,
        })
    }

    pub(super) fn execute_stage_write(&mut self, write: WriteSelection) -> io::Result<()> {
        let result = self.apply_stage_write(&write);
        let message = result.as_ref().err().map(ToString::to_string);
        let current = result
            .is_ok()
            .then(|| self.current_changes().ok())
            .flatten();
        if self.focus == 0
            && self.panes[0].as_ref().unwrap().status_data.is_some()
            && let Some(current) = &current
            && let Some(change) = &write.selection.change
        {
            let target = if change.group == Group::Staged {
                Group::Unstaged
            } else {
                Group::Staged
            };
            let group = &current[target as usize];
            if let Some(file) = group.iter().position(|item| item.path == change.path) {
                self.panes[0].as_mut().unwrap().position = 2
                    + file
                    + current[..target as usize]
                        .iter()
                        .map(|group| 1 + group.len().max(1))
                        .sum::<usize>();
            }
        }
        let selection = (result.is_ok() && self.focus == 1)
            .then(|| {
                let changes = current.as_ref()?;
                let group = &changes[write.selection.group as usize];
                let change = match &write.selection.change {
                    Some(old) => {
                        let next = group
                            .iter()
                            .find(|change| change.path == old.path)
                            .or_else(|| {
                                if old.group != Group::Untracked || self.zoom {
                                    return None;
                                }
                                let row = self
                                    .stage_status()?
                                    .changes(old.group)
                                    .position(|change| change.path == old.path)?;
                                group.get(row).or_else(|| group.last())
                            })?;
                        Some(next.clone())
                    }
                    None if group.is_empty() => return None,
                    None => None,
                };
                Some(Selection {
                    group: write.selection.group,
                    change,
                })
            })
            .flatten();
        if current.is_some()
            && self.focus == 1
            && selection.is_none()
            && write.selection.change.is_none()
            && let Some(parent) = self.panes[0].as_mut()
            && let Some(row) = parent
                .status_data
                .as_ref()
                .and_then(|status| status.section_row(write.selection.group))
        {
            parent.position = row;
        }
        let detail = if self.focus == 1 {
            self.panes[1].take().and_then(|mut pane| {
                let selection = selection?;
                if selection.group == Group::Untracked {
                    pane.position = 0;
                    pane.top = 0;
                }
                pane.stage = Some(selection);
                Some(pane)
            })
        } else {
            None
        };
        self.focus = 0;
        self.refresh()?;
        if let Some(detail) = detail {
            self.panes[1] = Some(detail);
            self.focus = 1;
            self.refresh_status_view()?;
        }
        self.report(message);
        Ok(())
    }

    fn current_changes(&self) -> io::Result<[Vec<Change>; 3]> {
        let status = self
            .stage_status()
            .ok_or_else(|| invalid("Open the status view and select a file"))?;
        let show_untracked = self.config.enabled(b"status-show-untracked-files", true);
        status.fresh_changes(&checked(
            self.status_command(show_untracked).traced_output()?,
        )?)
    }

    #[cfg(windows)]
    fn apply_stage_write(&self, write: &WriteSelection) -> io::Result<()> {
        let status = self
            .stage_status()
            .ok_or_else(|| invalid("Open the status view and select a file"))?;
        let [change] = write.changes.as_slice() else {
            return Err(invalid("Select one regular file to stage or unstage"));
        };
        if write.discard || write.patch.is_some() || write.selection.change.as_ref() != Some(change)
        {
            return Err(invalid("This Windows index operation is unsupported"));
        }
        let mut transaction = crate::platform::windows::index::Edit::begin(
            status.root(),
            std::path::Path::new(&change.path),
        )?;
        if !self.current_changes()?[write.selection.group as usize].contains(change) {
            return Err(invalid(
                "Selected changes are stale. Review the refreshed status",
            ));
        }
        transaction.apply(write.selection.group == Group::Staged)
    }

    #[cfg(unix)]
    fn apply_stage_write(&self, write: &WriteSelection) -> io::Result<()> {
        let status = self
            .stage_status()
            .ok_or_else(|| invalid("Open the status view and select a file"))?;
        let root = Context::new(status.root().to_path_buf());
        let index_path = checked(
            self.context
                .read_only_command(["rev-parse", "--path-format=absolute", "--git-path", "index"])
                .traced_output()?,
        )?;
        let index = PathBuf::from(OsStr::from_bytes(
            index_path
                .strip_suffix(b"\n")
                .ok_or_else(|| invalid("Invalid index path"))?,
        ));
        let mut transaction = IndexTransaction::new(index)?;
        let fresh = self.current_changes()?;
        let group = &fresh[write.selection.group as usize];
        if (write.selection.change.is_none() && group != &write.changes)
            || !write.changes.iter().all(|change| group.contains(change))
            || match &write.preview {
                Some(preview) => {
                    &checked(self.stage_command(&write.selection, true).traced_output()?)?
                        != preview
                }
                None => false,
            }
        {
            return Err(invalid(
                "Selected changes are stale. Review the refreshed status",
            ));
        }

        let staged = write.selection.group == Group::Staged;
        let mut command;
        if write.patch.is_some() {
            command = root.command(["apply", "--whitespace=nowarn", "--unidiff-zero"], false);
            if write.discard || staged {
                command.arg("--reverse");
            }
            if !write.discard {
                command.arg("--cached");
            }
            command.arg("-");
        } else {
            let paths = write.changes.iter().flat_map(|change| {
                change
                    .old_path
                    .iter()
                    .filter(|_| change.code == b'R')
                    .chain([&change.path])
            });
            command = root.literal_path_command(
                if write.discard {
                    &["restore", "--worktree"][..]
                } else if staged {
                    &["reset", "-q", "HEAD"][..]
                } else {
                    &["add", "-A"][..]
                },
                paths,
            );
        }
        command
            .env("GIT_INDEX_FILE", &transaction.copy)
            .env("GIT_DIR", status.git_dir())
            .env("GIT_WORK_TREE", status.root())
            .env("GIT_OPTIONAL_LOCKS", "0");
        if let Some(patch) = &write.patch {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .traced_spawn()?;
            let stdin = child.stdin.take().unwrap();
            let (output, written) = std::thread::scope(|scope| {
                let writer = scope.spawn(move || (&stdin).write_all(patch));
                (child.wait_with_output(), writer.join().unwrap())
            });
            checked(output?)?;
            written?;
        } else {
            checked(command.traced_output()?)?;
        }
        if !write.discard {
            transaction.commit()?;
        }
        Ok(())
    }
}

// Reserve Git's real lock before revalidation. Git mutates a private copy and
// retains its normal locking and failure semantics on that copy.
#[cfg(unix)]
struct IndexTransaction {
    index: PathBuf,
    lock: PathBuf,
    file: File,
    copy: PathBuf,
    committed: bool,
}

#[cfg(unix)]
impl IndexTransaction {
    fn new(index: PathBuf) -> io::Result<Self> {
        let index = match fs::canonicalize(&index) {
            Ok(resolved) => resolved,
            Err(error) if error.kind() == io::ErrorKind::NotFound => index,
            Err(error) => return Err(error),
        };
        let mut lock = index.clone().into_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&lock)?;
        let mut transaction = Self {
            index,
            lock,
            file,
            copy: PathBuf::new(),
            committed: false,
        };
        #[cfg(unix)]
        {
            use std::ffi::{CStr, CString};
            let template = transaction.index.parent().unwrap().join("tig-index.XXXXXX");
            let mut bytes = CString::new(template.as_os_str().as_bytes())?.into_bytes_with_nul();
            let dir = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
            if dir.is_null() {
                return Err(io::Error::last_os_error());
            }
            let name = unsafe { CStr::from_ptr(dir) }.to_bytes();
            transaction.copy = Path::new(OsStr::from_bytes(name)).join("index");
        }
        match File::open(&transaction.index) {
            Ok(mut existing) => {
                let metadata = existing.metadata()?;
                transaction.file.set_permissions(metadata.permissions())?;
                let mut copy = File::create(&transaction.copy)?;
                io::copy(&mut existing, &mut copy)?;
                // Git checks fields with racily clean timestamps against index mtime.
                copy.set_times(FileTimes::new().set_modified(metadata.modified()?))?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(transaction)
    }

    fn commit(&mut self) -> io::Result<()> {
        let mut copy = File::open(&self.copy)?;
        io::copy(&mut copy, &mut self.file)?;
        self.file
            .set_times(FileTimes::new().set_modified(copy.metadata()?.modified()?))?;
        self.file.sync_all()?;
        fs::rename(&self.lock, &self.index)?;
        self.committed = true;
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for IndexTransaction {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.lock);
        }
        if let Some(dir) = self.copy.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn patch_lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes
        .split_inclusive(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\n").unwrap_or(line))
        .collect()
}

fn chunk_at(lines: &[&[u8]], row: usize) -> Option<(usize, usize, usize)> {
    let file = lines
        .get(..=row)?
        .iter()
        .rposition(|line| line.starts_with(b"diff "))?;
    if !lines[file].starts_with(b"diff --git ") {
        return None;
    }
    let start = file
        + lines[file..=row]
            .iter()
            .rposition(|line| line.starts_with(b"@@ "))?;
    let end = (start + 1..lines.len())
        .find(|&at| !matches!(lines[at].first(), Some(b' ' | b'+' | b'-' | b'\\')))
        .unwrap_or(lines.len());
    (row < end).then_some((file, start, end))
}

fn append(bytes: &mut Vec<u8>, line: &[u8]) {
    bytes.extend_from_slice(line);
    bytes.push(b'\n');
}

fn make_patch(
    lines: &[&[u8]],
    file: usize,
    start: usize,
    end: usize,
    row: usize,
    request: &[u8],
    reverse: bool,
) -> io::Result<Vec<u8>> {
    let mut patch = Vec::new();
    append(&mut patch, lines[file]);
    for line in &lines[file + 1..start] {
        if [
            b"--- ".as_slice(),
            b"+++ ",
            b"new file mode ",
            b"deleted file mode ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        {
            append(&mut patch, line);
        }
        if line.starts_with(b"@@ ") {
            break;
        }
    }
    if !matches!(request, b"stage-update-line" | b"stage-update-part") {
        let [(old, _), (new, _)] =
            diff::hunk(&lines[start][3..]).ok_or_else(|| invalid("Invalid patch hunk"))?;
        let body = &lines[start + 1..end];
        let [old_len, new_len] = hunk_lengths(body);
        append(
            &mut patch,
            format!("@@ -{old},{old_len} +{new},{new_len} @@").as_bytes(),
        );
        for line in body {
            append(&mut patch, line);
        }
        return Ok(patch);
    }
    let is_change = |line: &[u8]| matches!(line.first(), Some(b'+' | b'-' | b'\\'));
    if !matches!(lines[row].first(), Some(b'+' | b'-')) {
        return Err(invalid("Please select a change to stage"));
    }
    let range = if request == b"stage-update-line" {
        row..row + 1
    } else {
        let first = (start + 1..row)
            .rev()
            .take_while(|&at| is_change(lines[at]))
            .last()
            .unwrap_or(row);
        let last = (row + 1..end)
            .take_while(|&at| is_change(lines[at]))
            .last()
            .unwrap_or(row);
        first..last + 1
    };
    let [(old, _), (new, _)] =
        diff::hunk(&lines[start][3..]).ok_or_else(|| invalid("Invalid patch hunk"))?;
    let mut body = Vec::new();
    let mut counts = [0, 0];
    let mut previous = false;
    for (offset, line) in lines[start + 1..end].iter().enumerate() {
        let flag = match line.first().copied() {
            Some(b'\\') => {
                if previous {
                    append(&mut body, line);
                }
                continue;
            }
            Some(b' ') => Some(b' '),
            Some(flag @ (b'+' | b'-')) if range.contains(&(start + 1 + offset)) => Some(flag),
            Some(b'+') if reverse => Some(b' '),
            Some(b'-') if !reverse => Some(b' '),
            _ => None,
        };
        previous = flag.is_some();
        if let Some(flag) = flag {
            counts[0] += usize::from(flag != b'+');
            counts[1] += usize::from(flag != b'-');
            body.push(flag);
            append(&mut body, &line[1..]);
        }
    }
    let [old_len, new_len] = counts;
    let old = if reverse {
        new + usize::from(new_len == 0) - usize::from(old_len == 0)
    } else {
        old
    };
    let new = if reverse {
        new
    } else {
        old + usize::from(old_len == 0) - usize::from(new_len == 0)
    };
    append(
        &mut patch,
        format!("@@ -{old},{old_len} +{new},{new_len} @@").as_bytes(),
    );
    patch.extend(body);
    Ok(patch)
}

fn split(pane: &mut PaneState) -> io::Result<()> {
    if pane.loading() {
        return Err(invalid("Wait for the changes to finish loading"));
    }
    let lines = patch_lines(&pane.stage_bytes);
    let (_, start, end) =
        chunk_at(&lines, pane.position).ok_or_else(|| invalid("No chunks to split in sight"))?;
    let [(mut old, _), (mut new, _)] =
        diff::hunk(&lines[start][3..]).ok_or_else(|| invalid("Invalid patch hunk"))?;
    let mut ranges = Vec::new();
    let mut begin = start + 1;
    let mut shared = None;
    let mut changed = false;
    for (offset, line) in lines[begin..end].iter().enumerate() {
        let at = start + 1 + offset;
        match line.first() {
            Some(b' ') if changed => {
                shared.get_or_insert(at);
            }
            Some(b'+' | b'-') => {
                if let Some(context) = shared.take() {
                    ranges.push((begin, at, at - context));
                    begin = context;
                }
                changed = true;
            }
            _ => {}
        }
    }
    if ranges.is_empty() {
        return Err(invalid("The chunk cannot be split"));
    }
    ranges.push((begin, end, 0));
    let mut bytes = Vec::new();
    for line in &lines[..start] {
        append(&mut bytes, line);
    }
    for (begin, end, overlap) in ranges {
        let body = &lines[begin..end];
        let until_marker = body
            .iter()
            .position(|line| line.starts_with(b"\\"))
            .unwrap_or(body.len());
        let [old_len, new_len] = hunk_lengths(&body[..until_marker]);
        append(
            &mut bytes,
            format!("@@ -{old},{old_len} +{new},{new_len} @@").as_bytes(),
        );
        for line in body {
            append(&mut bytes, line);
        }
        old += old_len - overlap;
        new += new_len - overlap;
    }
    for line in &lines[end..] {
        append(&mut bytes, line);
    }
    let original = std::mem::take(&mut pane.stage_bytes);
    pane.stage_original.get_or_insert(original);
    pane.patch = Patch::default();
    pane.rows.clear();
    pane.batch(&bytes);
    Ok(())
}

fn hunk_lengths(body: &[&[u8]]) -> [usize; 2] {
    [b'-', b'+'].map(|side| {
        body.iter()
            .filter(|line| matches!(line.first(), Some(&b' ')) || line.first() == Some(&side))
            .count()
    })
}
