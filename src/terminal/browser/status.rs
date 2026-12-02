// SPDX-License-Identifier: GPL-3.0-or-later
// Status section and branch labels follow Tig by Jonas Fonseca and contributors.
use super::*;
use crate::git::trace::TraceCommand as _;
use crate::git::Repo;
use crate::platform::PrivateOpenOptions;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    path::Path,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Group {
    Staged,
    Unstaged,
    Untracked,
}

impl Group {
    pub(super) fn history_title(self) -> &'static str {
        match self {
            Self::Untracked => "Untracked changes",
            _ => self.title(),
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Staged => "Staged changes",
            Self::Unstaged => "Unstaged changes",
            Self::Untracked => "Untracked file",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Staged => "Changes to be committed:",
            Self::Unstaged => "Changes not staged for commit:",
            Self::Untracked => "Untracked files:",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Change {
    pub group: Group,
    pub code: u8,
    pub path: OsString,
    pub old_path: Option<OsString>,
    version: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Selection {
    pub group: Group,
    pub change: Option<Change>,
}

impl Selection {
    pub(super) fn title(&self) -> String {
        let title = self.group.title();
        match &self.change {
            Some(change) if self.group == Group::Untracked => {
                format!("{title} {}", change.path.to_string_lossy())
            }
            Some(change) => format!("{title} to {}", change.path.to_string_lossy()),
            None => title.into(),
        }
    }

    pub(super) fn preview_title(&self, patch: &Patch, row: usize) -> String {
        if patch.jump(row).is_some() {
            "Press '<Enter>' to jump to file diff".into()
        } else if let Some(path) = patch.file_at(row) {
            format!("{} to '{}'", self.group.title(), path.to_string_lossy())
        } else {
            self.title()
        }
    }

    pub(super) fn hint(&self) -> String {
        let file = self.change.as_ref().map_or_else(
            || "all files".into(),
            |change| format!("'{}'", change.path.to_string_lossy()),
        );
        match self.group {
            Group::Staged => format!("Press u to unstage {file} for commit"),
            Group::Unstaged => format!("Press u to stage {file} for commit"),
            Group::Untracked => format!("Press u to stage {file} for addition"),
        }
    }
}

pub(super) struct Status {
    repo: Repo,
    show_untracked: bool,
    selections: Vec<Option<Selection>>,
}

impl Status {
    pub(super) fn new(repo: Repo, show_untracked: bool) -> Self {
        Self {
            repo,
            show_untracked,
            selections: Vec::new(),
        }
    }

    pub(super) fn read_history(
        &mut self,
        bytes: &[u8],
    ) -> io::Result<(String, Vec<Selection>, [bool; 3])> {
        let (headers, groups) = self.snapshot(bytes)?;
        let changed = [Group::Staged, Group::Unstaged, Group::Untracked]
            .map(|group| !self.changes(group).eq(&groups[group as usize]));
        let mut sections = Vec::new();
        self.selections.clear();
        for (group, changes) in [Group::Staged, Group::Unstaged, Group::Untracked]
            .into_iter()
            .zip(groups)
        {
            if !changes.is_empty() {
                sections.push(Selection {
                    group,
                    change: None,
                });
            }
            self.selections.extend(changes.into_iter().map(|change| {
                Some(Selection {
                    group,
                    change: Some(change),
                })
            }));
        }
        sections.reverse();
        Ok((headers.oid.into(), sections, changed))
    }

    fn branch(&self, headers: &Headers<'_>) -> String {
        if headers.oid == "(initial)" {
            return "Initial commit".into();
        }
        let git_dir = &self.repo.git_dir;
        for (marker, name, prefix) in [
            (
                "rebase-apply/rebasing",
                Some("rebase-apply/head-name"),
                "Rebasing",
            ),
            (
                "rebase-apply/applying",
                Some("rebase-apply/head-name"),
                "Applying mailbox to",
            ),
            (
                "rebase-apply",
                Some("rebase-apply/head-name"),
                "Rebasing mailbox onto",
            ),
            (
                "rebase-merge/interactive",
                Some("rebase-merge/head-name"),
                "Interactive rebase",
            ),
            (
                "rebase-merge",
                Some("rebase-merge/head-name"),
                "Rebase merge",
            ),
            ("MERGE_HEAD", None, "Merging"),
            ("BISECT_LOG", None, "Bisecting"),
        ] {
            if git_dir.join(marker).exists() {
                let branch = name
                    .and_then(|name| read_regular(&git_dir.join(name)).ok())
                    .and_then(|file| {
                        let mut name = String::new();
                        file.take(4096).read_to_string(&mut name).ok()?;
                        Some(name)
                    });
                let branch = branch.as_deref().map(str::trim_end).unwrap_or(headers.head);
                let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
                return format!("{prefix} {branch}");
            }
        }
        if headers.head == "(detached)" {
            let tag = Context::new(self.repo.work_tree.clone().unwrap())
                .read_only_command(["describe", "--exact-match", "--tags", "HEAD"])
                .traced_output()
                .ok()
                .filter(|out| out.status.success());
            return format!(
                "HEAD detached at {}",
                tag.as_ref().map_or_else(
                    || headers.oid.into(),
                    |out| String::from_utf8_lossy(&out.stdout).trim_end().to_owned(),
                ),
            );
        }
        let mut branch = format!("On branch {}", headers.head);
        if let (Some(upstream), Some((ahead, behind))) = (headers.upstream, headers.ab) {
            let plural = |count| if count == 1 { "" } else { "s" };
            let tracking = match (ahead, behind) {
                (0, 0) => format!("Your branch is up-to-date with '{upstream}'."),
                (0, n) => format!("Your branch is behind '{upstream}' by {n} commit{}.", plural(n)),
                (n, 0) => format!("Your branch is ahead of '{upstream}' by {n} commit{}.", plural(n)),
                (a, b) => format!(
                    "Your branch and '{upstream}' have diverged, and have {a} and {b} different commits each, respectively"
                ),
            };
            branch.push_str(". ");
            branch.push_str(&tracking);
        }
        branch
    }

    pub(super) fn selection(&self, row: usize) -> Option<&Selection> {
        self.selections.get(row)?.as_ref()
    }

    pub(super) fn changes(&self, group: Group) -> impl Iterator<Item = &Change> {
        self.selections
            .iter()
            .flatten()
            .filter_map(move |selection| {
                selection
                    .change
                    .as_ref()
                    .filter(|change| change.group == group)
            })
    }

    pub(super) fn read(&mut self, bytes: &[u8], untracked_only: bool) -> io::Result<Vec<Row>> {
        let (headers, groups) = self.snapshot(bytes)?;
        let branch = self.branch(&headers);
        let mut rows = Vec::new();
        let mut push = |text, selection| {
            rows.push(Row { oid: None, text });
            self.selections.push(selection);
        };
        push(branch, None);
        for (group, changes) in [Group::Staged, Group::Unstaged, Group::Untracked]
            .into_iter()
            .zip(groups)
        {
            if untracked_only && group != Group::Untracked {
                continue;
            }
            let section = (!changes.is_empty() && group != Group::Untracked).then_some(Selection {
                group,
                change: None,
            });
            push(group.heading().into(), section);
            if changes.is_empty() {
                let placeholder = if group == Group::Untracked && !self.show_untracked {
                    "  (not shown)"
                } else {
                    "  (no files)"
                };
                push(placeholder.into(), None);
            }
            for change in changes {
                let text = format!(
                    "{} {}",
                    char::from(change.code),
                    change.path.to_string_lossy()
                );
                push(
                    text,
                    Some(Selection {
                        group,
                        change: Some(change),
                    }),
                );
            }
        }
        Ok(rows)
    }

    fn snapshot<'a>(&self, bytes: &'a [u8]) -> io::Result<(Headers<'a>, [Vec<Change>; 3])> {
        let (headers, mut groups) = parse(bytes)?;
        let root = self.repo.work_tree.as_ref().unwrap();
        for change in groups.iter_mut().flatten() {
            change.version.extend_from_slice(headers.oid.as_bytes());
            for path in change.old_path.iter().chain([&change.path]) {
                let path = OsStr::from_bytes(
                    path.as_bytes()
                        .strip_suffix(b"/")
                        .unwrap_or(path.as_bytes()),
                );
                match fs::symlink_metadata(root.join(path)) {
                    Ok(metadata) => {
                        #[cfg(unix)]
                        let fingerprint = [
                            metadata.dev() as u64,
                            metadata.ino(),
                            metadata.mode() as u64,
                            metadata.size(),
                            metadata.mtime() as u64,
                            metadata.mtime_nsec() as u64,
                            metadata.ctime() as u64,
                            metadata.ctime_nsec() as u64,
                        ];
                        #[cfg(windows)]
                        let fingerprint = [
                            metadata.file_attributes() as u64,
                            metadata.file_size(),
                            metadata.creation_time(),
                            metadata.last_write_time(),
                        ];
                        for value in fingerprint {
                            change.version.extend_from_slice(&value.to_ne_bytes());
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => change.version.push(0),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok((headers, groups))
    }

    pub(super) fn fresh_changes(&self, bytes: &[u8]) -> io::Result<[Vec<Change>; 3]> {
        Ok(self.snapshot(bytes)?.1)
    }

    pub(super) fn root(&self) -> &Path {
        self.repo.work_tree.as_ref().unwrap()
    }

    #[cfg(unix)]
    pub(super) fn git_dir(&self) -> &Path {
        &self.repo.git_dir
    }

    pub(super) fn restored_row(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let start = line.min(self.selections.len().saturating_sub(1));
        (start..self.selections.len())
            .chain((0..start).rev())
            .find(|&row| {
                self.selection(row)
                    .is_some_and(|selection| selection.change.is_some())
            })
            .unwrap_or(0)
    }

    pub(super) fn section_row(&self, group: Group) -> Option<usize> {
        self.selections.iter().position(|selection| {
            selection
                .as_ref()
                .is_some_and(|selection| selection.group == group && selection.change.is_none())
        })
    }
}

#[derive(Default)]
struct Headers<'a> {
    head: &'a str,
    oid: &'a str,
    upstream: Option<&'a str>,
    ab: Option<(u64, u64)>,
}

fn status_path(bytes: &[u8]) -> io::Result<OsString> {
    #[cfg(unix)]
    return Ok(OsString::from_vec(bytes.to_vec()));
    #[cfg(windows)]
    std::str::from_utf8(bytes).map(OsString::from).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Git status contains a path that Windows cannot represent",
        )
    })
}

fn parse(bytes: &[u8]) -> io::Result<(Headers<'_>, [Vec<Change>; 3])> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid Git status record");
    let mut headers = Headers::default();
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    let mut records = bytes
        .strip_suffix(b"\0")
        .ok_or_else(invalid)?
        .split(|&byte| byte == 0);
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix(b"# ") {
            let Ok(header) = std::str::from_utf8(header) else {
                continue;
            };
            if let Some(value) = header.strip_prefix("branch.head ") {
                headers.head = value;
            } else if let Some(value) = header.strip_prefix("branch.oid ") {
                headers.oid = value;
            } else if let Some(value) = header.strip_prefix("branch.upstream ") {
                headers.upstream = Some(value);
            } else if let Some((ahead, behind)) = header
                .strip_prefix("branch.ab +")
                .and_then(|value| value.split_once(" -"))
            {
                headers.ab = ahead.parse().ok().zip(behind.parse().ok());
            }
            continue;
        }
        let (fields, codes) = match record.first() {
            Some(b'1') => (9, None),
            Some(b'2') => (10, None),
            Some(b'u') => (11, Some([b'.', b'U'])),
            Some(b'?') => (2, Some([b'.', b'?'])),
            _ => return Err(invalid()),
        };
        let mut parts = record.splitn(fields, |&byte| byte == b' ');
        parts.next();
        let codes = match codes {
            Some(codes) => codes,
            None => parts
                .next()
                .and_then(|xy| xy.try_into().ok())
                .ok_or_else(invalid)?,
        };
        let path = parts
            .nth(fields - if matches!(fields, 2 | 11) { 2 } else { 3 })
            .ok_or_else(invalid)?;
        if path.is_empty() || !record.contains(&b' ') {
            return Err(invalid());
        }
        let old_path = if fields == 10 {
            let old = records
                .next()
                .filter(|old| !old.is_empty())
                .ok_or_else(invalid)?;
            Some(status_path(old)?)
        } else {
            None
        };
        let path = status_path(path)?;
        for (code, group, target) in [
            (codes[0], Group::Staged, 0),
            (codes[1], Group::Unstaged, if fields == 2 { 2 } else { 1 }),
        ] {
            if code != b'.' {
                groups[target].push(Change {
                    group: if fields == 2 { Group::Untracked } else { group },
                    code,
                    path: path.clone(),
                    old_path: old_path.clone(),
                    version: record.to_vec(),
                });
            }
        }
    }
    // Porcelain emits unmerged records after regular entries, even when their paths sort first.
    for changes in &mut groups {
        changes.sort_by(|left, right| left.path.cmp(&right.path));
    }
    Ok((headers, groups))
}

fn read_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).no_follow().open(path)?;
    if !crate::platform::regular_metadata(&file.metadata()?) {
        return Err(io::Error::other("Cannot display a non-regular file"));
    }
    Ok(file)
}

impl Browser {
    fn status_paths(&self) -> &[OsString] {
        if !self.config.enabled(b"file-filter", true) {
            return &[];
        }
        if let Some(pane) = self.panes[0]
            .as_ref()
            .filter(|pane| pane.local_changes.is_some())
            .or_else(|| self.status_parent.as_ref()?.0[0].as_ref())
            .filter(|pane| pane.local_changes.is_some())
        {
            return &pane.history_paths;
        }
        self.status_cli_paths.as_deref().unwrap_or_else(|| {
            self.launch_args
                .iter()
                .position(|arg| arg == "--")
                .map_or(&[], |at| &self.launch_args[at + 1..])
        })
    }

    pub(super) fn status_command(&self, show_untracked: bool) -> Command {
        self.status_command_for(show_untracked, self.status_paths())
    }

    pub(super) fn status_command_for(&self, show_untracked: bool, paths: &[OsString]) -> Command {
        let untracked = if !show_untracked {
            "--untracked-files=no"
        } else if self.config.enabled(b"status-show-untracked-dirs", true) {
            "--untracked-files=all"
        } else {
            "--untracked-files=normal"
        };
        let mut command = self.context.read_only_command([
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ahead-behind",
            "--renames",
            untracked,
            "--",
        ]);
        command.args(paths);
        command
    }

    pub(super) fn load_status(&mut self, pane: &mut PaneState) -> io::Result<()> {
        let repo = self
            .context
            .discover()?
            .filter(|repo| repo.work_tree.is_some())
            .ok_or_else(|| io::Error::other("The status view requires a working tree"))?;
        if self.status_cli
            && self.status_cli_paths.is_none()
            && self.config.enabled(b"file-filter", true)
        {
            let args = &self.launch_args;
            let start = if let Some(separator) = args.iter().position(|arg| arg == "--") {
                separator + 1
            } else if args.is_empty() {
                0
            } else {
                self.context
                    .implicit_path_start(args)?
                    .unwrap_or(args.len())
            };
            self.status_cli_paths = Some(args[start..].to_vec());
        }
        let show_untracked =
            pane.status_untracked_only || self.config.enabled(b"status-show-untracked-files", true);
        let command = self.status_command(show_untracked);
        let load = self.start(command)?;
        pane.status_data = Some(Status::new(repo, show_untracked));
        pane.command = Some(load);
        Ok(())
    }

    pub(super) fn open_local_change(&mut self, maximize: bool) -> io::Result<()> {
        let group = self.panes[self.focus]
            .as_ref()
            .unwrap()
            .local_selection()
            .unwrap()
            .group;
        if self.focus == 1 {
            self.panes[0] = self.panes[1].take();
            self.focus = 0;
        }
        self.linked_oid = None;
        self.previous_detail = None;
        if group != Group::Untracked {
            return self.show_stage(maximize);
        }
        if maximize {
            return self.open_status();
        }
        let mut pane = PaneState::new("status", Format::Text, Source::Status);
        pane.status_untracked_only = true;
        self.load_status(&mut pane)?;
        self.panes[1] = Some(pane);
        self.focus = usize::from(self.config.enabled(b"focus-child", true));
        self.zoom = false;
        Ok(())
    }

    pub(super) fn open_status(&mut self) -> io::Result<()> {
        if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.label == "status")
        {
            self.focus = 0;
            self.zoom = true;
            return Ok(());
        }
        let mut pane = PaneState::new("status", Format::Text, Source::Status);
        if let Err(error) = self.load_status(&mut pane) {
            self.report(Some(error.to_string()));
            return Ok(());
        }
        for old in self.panes.iter_mut().flatten().filter(|old| old.loading()) {
            old.cancel_load();
        }
        self.status_parent = Some((
            std::mem::replace(&mut self.panes, [Some(pane), None]),
            self.focus,
            self.zoom,
            self.linked_oid.take(),
        ));
        self.focus = 0;
        self.zoom = false;
        Ok(())
    }

    pub(super) fn return_from_status(&mut self) -> bool {
        if let Some((panes, focus, zoom, linked_oid)) = self.status_parent.take() {
            self.panes = panes;
            self.focus = focus;
            self.zoom = zoom;
            self.linked_oid = linked_oid;
            return true;
        }
        false
    }

    pub(super) fn selected_change(&self) -> Option<&Selection> {
        let pane = self.panes[self.focus].as_ref()?;
        pane.stage
            .as_ref()
            .or_else(|| pane.status_data.as_ref()?.selection(pane.position))
            .or_else(|| {
                pane.local_selection()
                    .filter(|selection| selection.group != Group::Untracked)
            })
    }

    pub(super) fn stage_status(&self) -> Option<&Status> {
        let pane = self.panes[0].as_ref()?;
        pane.status_data
            .as_ref()
            .or_else(|| pane.local_changes.as_ref().map(|local| &local.status))
    }

    pub(super) fn show_stage(&mut self, maximize: bool) -> io::Result<()> {
        let Some(selection) = self.selected_change().cloned() else {
            self.report(Some("No file to diff".into()));
            return Ok(());
        };
        self.show_stage_selection(selection, maximize)
    }

    pub(super) fn show_conflict_diff(&mut self) -> io::Result<bool> {
        if self
            .selected_change()
            .and_then(|selection| selection.change.as_ref())
            .is_some_and(|change| change.code == b'U')
        {
            self.show_stage(true)?;
            return Ok(true);
        }
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.label != "main" || pane.position != 0 || !self.config.enabled(b"show-changes", true)
        {
            return Ok(false);
        }
        let output = self
            .context
            .read_only_command(["ls-files", "--unmerged", "-z"])
            .traced_output()?;
        if !output.status.success() || output.stdout.is_empty() {
            return Ok(false);
        }
        self.open_status()?;
        if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.status_data.is_some())
        {
            self.show_stage_selection(
                Selection {
                    group: Group::Unstaged,
                    change: None,
                },
                true,
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    fn show_stage_selection(&mut self, selection: Selection, maximize: bool) -> io::Result<()> {
        if self.panes[1]
            .as_ref()
            .is_some_and(|pane| pane.stage.as_ref() == Some(&selection))
        {
            if maximize || self.config.enabled(b"focus-child", true) {
                self.focus = 1;
            }
            self.zoom = maximize;
            return Ok(());
        }
        let mut pane = PaneState::new("stage", Format::Diff, Source::Status);
        pane.stage = Some(selection);
        match self.load_stage(&mut pane) {
            Ok(()) => {
                self.panes[1] = Some(pane);
                if maximize || self.config.enabled(b"focus-child", true) {
                    self.focus = 1;
                }
                self.zoom = maximize;
            }
            Err(error) => self.report(Some(error.to_string())),
        }
        Ok(())
    }

    pub(super) fn load_stage(&mut self, pane: &mut PaneState) -> io::Result<()> {
        let status = self
            .stage_status()
            .ok_or_else(|| io::Error::other("Open the status view and select a file"))?;
        let root = status.repo.work_tree.as_ref().unwrap();
        let selection = pane.stage.as_ref().unwrap();
        let change = selection.change.as_ref();
        if selection.group == Group::Untracked {
            let path = &change.unwrap().path;
            if path.as_bytes().ends_with(b"/") {
                return Err(io::Error::other("Cannot display a directory"));
            }
            pane.format = Format::Text;
            pane.input = Some(read_regular(&root.join(path))?);
            return Ok(());
        }

        pane.command = Some(self.start(self.stage_command(selection, false))?);
        Ok(())
    }

    pub(super) fn stage_command(&self, selection: &Selection, for_write: bool) -> Command {
        let change = selection.change.as_ref();
        let mut command = self.context.read_only_command(std::iter::empty::<&str>());
        if change.is_some() {
            for key in [
                "GIT_LITERAL_PATHSPECS",
                "GIT_GLOB_PATHSPECS",
                "GIT_NOGLOB_PATHSPECS",
                "GIT_ICASE_PATHSPECS",
            ] {
                command.env_remove(key);
            }
        }
        command.args(["diff", "--patch-with-stat", "--no-color"]);
        if selection.group == Group::Staged {
            command.args(["--cached", "-C", "--diff-filter=ACDMRTXB"]);
        }
        if let Some(value) = self.config.value(b"diff-context")
            && let Ok(value) = std::str::from_utf8(value)
            && let Ok(value) = value.parse::<u32>()
        {
            command.arg(format!("-U{value}"));
        }
        command.args(
            self.config
                .values(b"diff-options")
                .iter()
                .map(|arg| OsStr::from_bytes(arg)),
        );
        command.args(["--no-ext-diff", "--no-textconv"]);
        if for_write {
            command.args([
                "--no-color",
                "--word-diff=none",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--output-indicator-new=+",
                "--output-indicator-old=-",
                "--output-indicator-context= ",
            ]);
        }
        command.arg("--");
        if let Some(change) = change {
            for path in change.old_path.iter().chain([&change.path]) {
                let mut pathspec = OsString::from(":(top,literal)");
                pathspec.push(path);
                command.arg(pathspec);
            }
        } else {
            command.args(self.status_paths());
        }
        command
    }

    pub(super) fn refresh_status_view(&mut self) -> io::Result<()> {
        let mut pane = self.panes[self.focus].take().unwrap();
        let stage = pane.stage.is_some();
        let result = if stage {
            self.load_stage(&mut pane)
        } else {
            self.load_status(&mut pane)
        };
        match result {
            Ok(()) => {
                pane.pending_line = Some(pane.position);
                pane.rows.clear();
                pane.partial.clear();
                pane.patch = Patch::default();
                pane.stage_bytes.clear();
                pane.stage_original = None;
                pane.status = None;
                pane.segment = 0;
                pane.top_segment = 0;
                if !stage
                    && self.panes[1]
                        .as_ref()
                        .is_some_and(|detail| detail.stage.is_some())
                {
                    self.panes[1] = None;
                    self.zoom = false;
                }
            }
            Err(error) => pane.status = Some(error.to_string()),
        }
        self.panes[self.focus] = Some(pane);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_preserves_paths_and_collapses_conflicts_into_unstaged() {
        let mut bytes = concat!(
            "# branch.head main\0",
            "1 MM N... 100644 100644 100644 a b both\0",
            "2 R. N... 100644 100644 100644 a b R100 new name\0old\0",
            "u UU N... 100644 100644 100644 100644 a b c conflict\0",
        )
        .as_bytes()
        .to_vec();
        #[cfg(unix)]
        let path = b"byte\xff\n".as_slice();
        #[cfg(windows)]
        let path = "文件 😀.txt".as_bytes();
        bytes.extend([b"? ".as_slice(), path, b"\0"].concat());
        let (_, groups) = parse(&bytes).unwrap();
        assert_eq!(groups[0].len(), 2);
        assert_eq!(groups[0][1].path, "new name");
        assert_eq!(groups[0][1].old_path.as_deref(), Some(OsStr::new("old")));
        assert_eq!(
            groups[1]
                .iter()
                .map(|change| change.code)
                .collect::<Vec<_>>(),
            b"MU"
        );
        assert_eq!(groups[1][1].path, "conflict");
        assert_eq!(groups[2][0].path.as_bytes(), path);
        assert!(parse(b"2 R. N... 100644 100644 100644 a b R100 new name\0").is_err());
        assert!(parse(b"1 M. something\0").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn porcelain_with_unrepresentable_names_produces_no_selectable_changes() {
        // Include the representable name that lossy decoding would collide with.
        let real = "? byte�.txt\0".as_bytes();
        let mut status = Status::new(
            Repo {
                git_dir: ".git".into(),
                work_tree: Some(".".into()),
                bare: false,
            },
            true,
        );
        for invalid in [
            b"? byte\xff.txt\0".as_slice(),
            b"2 R. N... 100644 100644 100644 a b R100 new name\0byte\xff.txt\0",
        ] {
            let snapshot = [real, invalid].concat();
            let display = status
                .read(&snapshot, false)
                .err()
                .expect("status must not expose a selection");
            let write = status
                .fresh_changes(&snapshot)
                .err()
                .expect("stage revalidation must refuse the snapshot");
            for error in [display, write] {
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                assert!(error.to_string().contains("Windows cannot represent"));
            }
            assert!(status.selections.is_empty());
        }
    }
}
