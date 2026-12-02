// SPDX-License-Identifier: GPL-3.0-or-later
mod editor;
mod help;
mod local_changes;
mod paths;
mod prompt_history;
mod references;
mod requests;
mod stage_write;
mod status;
pub(super) use requests::External;

use super::{
    blob,
    cells::{self, clean},
    diff::{self, Patch, SHOW_ARGS},
    highlight,
    history::{self, History, HistoryOptions},
    view::{move_to, send_lines, send_rows},
};
use crate::platform::{OsStrExt, OsStringExt};
use crate::{
    cli::{Launch, StdinRoute, View},
    config::Config,
    git::{Context, ReadEvent, ReadEventKind, ReadProcess},
};
use nsh_platform_tui::AppView;
use ratatui::{
    crossterm::event::KeyCode,
    layout::{Constraint, Layout, Rect},
    Frame,
};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    process::Command,
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
};

struct Row {
    oid: Option<Arc<str>>,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    History,
    Log,
    Raw,
    Text,
    Diff,
    Blob,
    Tree,
    Grep,
    Blame,
}

enum Source {
    Git { args: Vec<OsString>, stdin: bool },
    Input,
    Status,
}

enum DiffRefRead {
    Refs(Vec<u8>),
    Symbols(Vec<crate::git::Reference>, Vec<u8>),
}

struct PaneState {
    paths: Option<paths::View>,
    center_selection: bool,
    label: &'static str,
    status_data: Option<status::Status>,
    status_untracked_only: bool,
    stage: Option<status::Selection>,
    stage_bytes: Vec<u8>,
    stage_original: Option<Vec<u8>>,
    external_pager: bool,
    format: Format,
    source: Source,
    command: Option<(u64, ReadProcess)>,
    input: Option<File>,
    partial: Vec<u8>,
    patch: Patch,
    highlight: Option<highlight::Output>,
    highlight_colors: std::collections::BTreeMap<usize, highlight::Colors>,
    diff_revision: Option<String>,
    blame_diff_path: Option<(std::path::PathBuf, OsString)>,
    pending_patch_line: Option<(OsString, usize, usize)>,
    blob_path: Option<OsString>,
    blob_origin: Option<(Option<String>, OsString)>,
    number_interval: Option<usize>,
    history_width: usize,
    ascii_numbers: bool,
    center_reference: bool,
    tab_size: usize,
    columns: Vec<cells::Column>,
    truncation: String,
    id_width: usize,
    path_separator: char,
    wrap: bool,
    segment: usize,
    top_segment: usize,
    history: Option<History>,
    local_changes: Option<local_changes::LocalChanges>,
    history_paths: Vec<OsString>,
    periodic_refs: Option<Vec<crate::git::Reference>>,
    raw_history: history::RawHistory,
    log_refs: std::collections::HashMap<Arc<str>, String>,
    history_diff_refs: Option<String>,
    diff_formats: Vec<Vec<u8>>,
    diff_has_tags: Option<bool>,
    diff_exact_tag: bool,
    diff_raw_refs: bool,
    diff_describe: Option<Vec<u8>>,
    diff_ref_read: Option<DiffRefRead>,
    main_back: Vec<(usize, usize, Option<Arc<str>>)>,
    references: Option<references::References>,
    reference_history_revision: Option<OsString>,
    initial_history: bool,
    rows: Vec<Row>,
    position: usize,
    top: usize,
    pending_line: Option<usize>,
    center_diff_selection: bool,
    pending_oid: Option<String>,
    status: Option<String>,
}

impl PaneState {
    fn new(label: &'static str, format: Format, source: Source) -> Self {
        Self {
            paths: None,
            center_selection: false,
            label,
            status_data: None,
            status_untracked_only: false,
            stage: None,
            stage_bytes: Vec::new(),
            stage_original: None,
            external_pager: false,
            format,
            source,
            command: None,
            input: None,
            partial: Vec::new(),
            patch: Patch::default(),
            highlight: None,
            highlight_colors: Default::default(),
            diff_revision: None,
            blame_diff_path: None,
            pending_patch_line: None,
            blob_path: None,
            blob_origin: None,
            number_interval: None,
            history_width: usize::MAX,
            ascii_numbers: false,
            center_reference: false,
            tab_size: 8,
            columns: Vec::new(),
            truncation: "~".into(),
            id_width: 7,
            path_separator: '|',
            wrap: false,
            segment: 0,
            top_segment: 0,
            history: None,
            local_changes: None,
            history_paths: Vec::new(),
            periodic_refs: None,
            raw_history: Default::default(),
            log_refs: Default::default(),
            history_diff_refs: None,
            diff_formats: Vec::new(),
            diff_has_tags: None,
            diff_exact_tag: false,
            diff_raw_refs: false,
            diff_describe: None,
            diff_ref_read: None,
            main_back: Vec::new(),
            references: None,
            reference_history_revision: None,
            initial_history: false,
            rows: Vec::new(),
            position: 0,
            top: 0,
            pending_line: None,
            center_diff_selection: false,
            pending_oid: None,
            status: None,
        }
    }

    fn configure_history(
        &mut self,
        context: &Context,
        config: &Config,
        launch_args: &[OsString],
        width: u16,
    ) -> io::Result<()> {
        let Source::Git { args, stdin } = &mut self.source else {
            return Ok(());
        };
        let key = match self.format {
            Format::History => b"main-options".as_slice(),
            Format::Log => b"log-options".as_slice(),
            _ => return Ok(()),
        };
        let options = HistoryOptions::from_config(config);
        let input: Vec<_> = config
            .values(key)
            .iter()
            .cloned()
            .map(OsString::from_vec)
            .chain(launch_args.iter().cloned())
            .collect();
        let filter = config.enabled(b"file-filter", true);
        let mut input = input;
        let mut path_start = input.iter().position(|arg| arg == "--").map(|at| at + 1);
        if path_start.is_none()
            && self.format == Format::History
            && !*stdin
            && (!filter || config.enabled(b"show-changes", true))
            && input.iter().any(|arg| !arg.as_bytes().starts_with(b"-"))
        {
            match context.implicit_path_start(&input) {
                Ok(start) => path_start = start,
                Err(error)
                    if self.initial_history
                        && error
                            .get_ref()
                            .and_then(|error| error.downcast_ref::<crate::git::OutputStatus>())
                            .is_some_and(crate::git::OutputStatus::unknown_revision) =>
                {
                    return Err(io::Error::other("No revisions match the given arguments."));
                }
                Err(_) => {} // The data query reports failures that are not argument classification.
            }
        }
        self.history_paths.clear();
        if let Some(start) = path_start {
            if filter {
                self.history_paths.extend_from_slice(&input[start..]);
            } else {
                input.truncate(start);
            }
        }
        if self.format == Format::History {
            let (mut history, command) = History::command(options.clone(), &input, *stdin);
            history.decorations = references::history_refs(context, config, Some(&mut history))?;
            self.history = Some(history);
            *args = command;
        } else {
            *args = history::log_command(options, &input, width);
            self.log_refs = references::history_decorations(context, config)?;
        }
        Ok(())
    }

    fn configure_raw_history(&mut self, config: &Config) {
        let mut history = history::RawHistory::layout(config);
        self.rows = self
            .raw_history
            .rows(&mut history)
            .map(|(oid, text)| Row {
                oid: Some(oid),
                text,
            })
            .collect();
        self.history = Some(history);
    }

    fn configure_display(&mut self, config: &Config, width: usize) {
        self.tab_size = config.tab_size();
        let (scope, defaults): (&[u8], &[&[u8]]) = match self.label {
            "tree" => (
                b"tree-view",
                &[b"mode", b"author", b"file-size", b"date", b"file-name"],
            ),
            "grep" => (b"grep-view", &[b"file-name", b"line-number", b"text"]),
            "refs" => (b"refs-view", &[b"date", b"author", b"ref", b"commit-title"]),
            "main" => (b"main-view", &[b"date", b"author", b"commit-title"]),
            _ => (b"", &[]),
        };
        if !scope.is_empty() {
            self.columns = cells::columns(config, scope, width, defaults);
            self.id_width = config
                .value(b"id-width")
                .and_then(|bytes| std::str::from_utf8(bytes).ok()?.parse::<usize>().ok())
                .filter(|&width| width > 0)
                .unwrap_or(7)
                .min(64);
            self.path_separator =
                if matches!(config.value(b"line-graphics"), Some(b"utf-8" | b"utf8")) {
                    '│'
                } else {
                    '|'
                };
            self.truncation = config
                .value(b"truncation-delimiter")
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .unwrap_or("~")
                .into();
        }
        if self.label == "help" {
            return;
        }
        self.history_width = width;
        let graphics = config.value(b"line-graphics");
        self.ascii_numbers = graphics == Some(b"ascii")
            || self.format == Format::Diff && !matches!(graphics, Some(b"utf-8" | b"utf8"));
        let wrap = matches!(
            self.format,
            Format::Text | Format::Diff | Format::Blob | Format::Log
        ) && config.enabled(b"wrap-lines", false);
        if self.wrap != wrap {
            self.wrap = wrap;
            self.segment = 0;
            self.top_segment = 0;
        }
        let scope = format!("{}-view", self.label);
        let number = |property| config.column(scope.as_bytes(), b"line-number", property);
        self.number_interval =
            matches!(number(b"display"), Some(b"yes" | b"true" | b"1")).then(|| {
                number(b"interval")
                    .and_then(|value| std::str::from_utf8(value).ok()?.parse().ok())
                    .filter(|&value| value > 0)
                    .unwrap_or(5)
            });
    }

    fn loading(&self) -> bool {
        self.command.is_some()
            || self.input.is_some()
            || self
                .local_changes
                .as_ref()
                .is_some_and(local_changes::LocalChanges::loading)
    }

    fn line(&mut self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(history) = &mut self.history {
            let row = if self.format == Format::Raw {
                self.raw_history.line(line, history)
            } else {
                history.row(line)
            };
            if let Some((oid, text)) = row {
                self.rows.push(Row {
                    oid: Some(oid),
                    text,
                });
            }
            return;
        }
        let sanitized;
        let line = if let Some(output) = &mut self.highlight {
            let (bytes, colors) = output.line(line);
            if !colors.is_empty() {
                self.highlight_colors.insert(self.rows.len(), colors);
            }
            sanitized = bytes;
            &sanitized
        } else {
            line
        };
        let bytes = line;
        let line = String::from_utf8_lossy(bytes);
        match self.format {
            Format::Tree | Format::Grep | Format::Blame => unreachable!("path view parser"),
            Format::History => unreachable!("history parser"),
            Format::Log => {
                let commit = history::commit_in_log(bytes);
                let oid = commit
                    .clone()
                    .or_else(|| self.rows.last().and_then(|row| row.oid.clone()));
                self.rows.push(Row {
                    oid,
                    text: line.into_owned(),
                });
                if let Some(oid) = commit
                    && let Some(refs) = self.log_refs.get(&oid)
                {
                    let text = format!("Refs: {}", History::ref_text(refs));
                    self.rows.push(Row {
                        oid: Some(oid),
                        text,
                    });
                }
            }
            Format::Raw => unreachable!("raw history parser"),
            Format::Diff | Format::Text | Format::Blob => {
                if self.format != Format::Blob {
                    self.patch.read(self.rows.len(), bytes);
                }
                if self.label == "diff" && diff::commit(bytes).is_some() {
                    let (commit, decoration) = line
                        .split_once(" (")
                        .map_or((line.as_ref(), None), |(commit, refs)| (commit, Some(refs)));
                    if self.rows.is_empty() {
                        self.diff_raw_refs = decoration.is_some();
                    }
                    let refs = if self.rows.is_empty() {
                        self.history_diff_refs.clone()
                    } else {
                        None
                    }
                    .unwrap_or_else(|| {
                        decoration
                            .map_or_else(String::new, |refs| diff::refs(refs, &self.diff_formats))
                    });
                    self.rows.push(Row {
                        oid: None,
                        text: commit.into(),
                    });
                    if !refs.is_empty() {
                        self.rows.push(Row {
                            oid: None,
                            text: format!("Refs: {refs}"),
                        });
                    }
                } else {
                    self.rows.push(Row {
                        oid: None,
                        text: line.into_owned(),
                    });
                }
            }
        }
    }

    fn batch(&mut self, bytes: &[u8]) {
        if self.stage.is_some() {
            self.stage_bytes.extend_from_slice(bytes);
        }
        if self.status_data.is_some() || self.paths.is_some() {
            self.partial.extend_from_slice(bytes);
            return;
        }
        let before = self.rows.len();
        for chunk in bytes.split_inclusive(|&byte| byte == b'\n') {
            if let Some(line) = chunk.strip_suffix(b"\n") {
                if self.partial.is_empty() {
                    self.line(line);
                } else {
                    let mut partial = std::mem::take(&mut self.partial);
                    partial.extend_from_slice(line);
                    self.line(&partial);
                    partial.clear();
                    self.partial = partial;
                }
            } else {
                self.partial.extend_from_slice(chunk);
            }
        }
        if let Some(oid) = &self.pending_oid
            && let Some(offset) = self.rows[before..]
                .iter()
                .position(|row| row.oid.as_deref() == Some(oid))
        {
            self.position = before + offset;
            self.pending_line = None;
            self.pending_oid = None;
        }
        if !(self.initial_history && self.center_selection)
            && self.pending_oid.is_none()
            && let Some(line) = self.pending_line
            && line < self.rows.len()
        {
            self.position = line;
            self.pending_line = None;
        }
    }

    fn finish(&mut self) {
        if self.paths.is_some() {
            self.finish_paths();
        } else if !self.partial.is_empty() {
            self.batch(b"\n");
        }
        if self.format == Format::Raw
            && let Some(history) = &mut self.history
            && let Some((oid, text)) = self.raw_history.finish(history)
        {
            self.rows.push(Row {
                oid: Some(oid),
                text,
            });
        }
        self.command = None;
        self.input = None;
        self.pending_oid = None;
        if !(self.initial_history && self.center_selection)
            && let Some(line) = self.pending_line.take()
        {
            self.position = line.min(self.rows.len().saturating_sub(1));
        }
        if let Some((path, line, offset)) = self.pending_patch_line.take()
            && let Some(row) = self.patch.restore_row(&path, line, self.rows.len(), |row| {
                Patch::is_deleted(&self.rows[row].text)
            })
        {
            self.position = row;
            self.top = row.saturating_sub(offset);
        }
    }

    fn cancel_load(&mut self) {
        if let Some(local) = &mut self.local_changes {
            local.cancel();
        }
        self.initial_history = false;
        self.diff_ref_read = None;
        self.partial.clear();
        self.finish();
    }

    fn needs_diff_refs(&self) -> bool {
        self.label == "diff"
            && self.diff_revision.is_none()
            && self.stage.is_none()
            && self
                .rows
                .first()
                .is_some_and(|row| diff::commit(row.text.as_bytes()).is_some())
            && matches!(&self.source, Source::Git { args, .. } if args.iter()
                .take_while(|arg| *arg != "--" && *arg != "--end-of-options")
                .filter(|arg| arg.as_encoded_bytes().starts_with(b"--decorate=")
                    || *arg == "--decorate" || *arg == "--no-decorate")
                .last()
                .is_some_and(|arg| arg == "--no-decorate" || arg == "--decorate=no"))
    }

    fn describe_command(&self, context: &Context) -> Option<Command> {
        if self.label != "diff"
            || self.stage.is_some()
            || self.diff_exact_tag
            // Parent navigation only supplements an existing refs row.
            || self.history_diff_refs.as_ref().is_some_and(String::is_empty)
            || self.diff_has_tags == Some(false) && std::env::var_os("TIG_LS_REMOTE").is_none()
            || self
                .rows
                .first()
                .and_then(|row| diff::commit(row.text.as_bytes()))
                .is_none()
        {
            return None;
        }
        let target = self.diff_revision.as_deref().unwrap_or("HEAD");
        let mut args = vec!["describe", "--tags"];
        if !self.needs_diff_refs() {
            args.push("--long");
        }
        args.push(target);
        let mut command = context.read_only_command(args);
        command.env("LC_ALL", "C");
        if let Some((root, _)) = &self.blame_diff_path {
            command.current_dir(root);
        }
        Some(command)
    }

    fn finish_describe(&mut self, data: &[u8], output: &crate::git::OutputStatus) {
        let text = if !output.status.success() {
            None
        } else if self.needs_diff_refs() {
            std::str::from_utf8(data.trim_ascii_end())
                .ok()
                .filter(|text| !text.is_empty())
        } else {
            diff::describe(data)
        };
        if let Some(row) = self
            .rows
            .get_mut(1)
            .filter(|row| row.text.starts_with("Refs: "))
        {
            if let Some(text) = text {
                row.text.push_str(", ");
                row.text.push_str(text);
            }
            return;
        }
        // C emits no refs row when the refs on this commit are all hidden.
        if self.diff_raw_refs
            || self
                .history_diff_refs
                .as_ref()
                .is_some_and(|refs| !refs.is_empty())
        {
            return;
        }
        let has_tags = self.diff_has_tags == Some(true)
            || output.status.success()
            || output
                .stderr
                .windows(b"No tags can describe".len())
                .any(|window| window == b"No tags can describe");
        if !has_tags {
            return;
        }
        self.insert_refs_row(1, text.unwrap_or_default());
    }

    fn insert_refs_row(&mut self, row: usize, refs: &str) {
        self.rows.insert(
            row,
            Row {
                oid: None,
                text: format!("Refs: {refs}"),
            },
        );
        self.patch.insert_row(row);
        self.highlight_colors = std::mem::take(&mut self.highlight_colors)
            .into_iter()
            .map(|(index, colors)| (index + usize::from(index >= row), colors))
            .collect();
        self.position += usize::from(self.position >= row);
        self.top += usize::from(self.top >= row);
    }

    fn reference(&self) -> Option<std::borrow::Cow<'_, str>> {
        self.path_reference().or_else(|| {
            self.reference_name()
                .or_else(|| {
                    self.blob_path
                        .as_deref()
                        .and_then(std::ffi::OsStr::to_str)
                        .or_else(|| self.patch.commit_at(self.position))
                        .or_else(|| self.selected_oid())
                        .or_else(|| {
                            (self.label == "diff"
                                && self.highlight.is_some()
                                && !self.rows.is_empty())
                            .then_some("HEAD")
                        })
                })
                .map(Into::into)
        })
    }

    fn selected_oid(&self) -> Option<&str> {
        let row = self.rows.get(self.position)?;
        if self.format == Format::Text && self.references.is_none() {
            diff::commit(row.text.as_bytes())
        } else {
            row.oid.as_deref()
        }
    }

    fn display_row(&self, i: usize) -> String {
        let row = &self.rows[i];
        if self.paths.is_some() {
            return self.display_path_row(i);
        }
        if self.label == "refs" {
            return self.display_ref_row(i);
        }
        if let Some(history) = &self.history {
            let mut text = String::new();
            let mut numbered = false;
            for column in &self.columns {
                match column.name.as_slice() {
                    b"id" => cells::field(
                        &mut text,
                        row.oid.as_deref().unwrap_or(
                            "0000000000000000000000000000000000000000000000000000000000000000",
                        ),
                        column.resolve(self.id_width),
                        false,
                        "",
                    ),
                    b"line-number" => {
                        numbered = true;
                        let number = i + 1;
                        let interval = self.number_interval.unwrap_or(5);
                        let width = column
                            .resolve(self.rows.len().to_string().len())
                            .clamp(3, 9);
                        let number = if number == 1 || number % interval == 0 {
                            number.to_string()
                        } else {
                            String::new()
                        };
                        let divider = if self.ascii_numbers { '|' } else { '│' };
                        use std::fmt::Write as _;
                        let _ = write!(text, "{number:>width$}{divider} ");
                    }
                    _ => history.display(
                        i,
                        &row.text,
                        column,
                        &mut text,
                        &self.truncation,
                        (self.history_width, numbered),
                    ),
                }
            }
            return clean(&text, self.tab_size);
        }
        let text = clean(&row.text, self.tab_size);
        match &row.oid {
            _ if self.number_interval.is_some() => {
                let number = i + 1;
                let width = self.rows.len().to_string().len().clamp(3, 9);
                let number = if number == 1 || number % self.number_interval.unwrap() == 0 {
                    number.to_string()
                } else {
                    String::new()
                };
                let divider = if self.ascii_numbers { '|' } else { '│' };
                format!("{number:>width$}{divider} {}", text)
            }
            _ => text,
        }
    }

    fn parts(&self, row: usize, width: usize) -> Vec<String> {
        let text = &self.rows[row].text;
        if (self.format == Format::Blob || self.label == "pager")
            && self.number_interval.is_none()
            && text.contains('\t')
        {
            return super::pager::wrap(text, width, row != 0, Some(self.tab_size));
        }
        super::pager::wrap(&self.display_row(row), width, row != 0, None)
    }

    fn move_wrapped(&mut self, width: usize, forward: bool, mut count: usize) {
        while count > 0 {
            let last = self.parts(self.position, width).len() - 1;
            self.segment = self.segment.min(last);
            let remain = if forward {
                last - self.segment
            } else {
                self.segment
            };
            let step = count.min(remain);
            if forward {
                self.segment += step;
            } else {
                self.segment -= step;
            }
            count -= step;
            if count == 0 {
                break;
            }
            if forward && self.position + 1 < self.rows.len() {
                self.position += 1;
                self.segment = 0;
            } else if !forward && self.position > 0 {
                self.position -= 1;
                self.segment = self.parts(self.position, width).len() - 1;
            } else {
                break;
            }
            count -= 1;
        }
    }

    fn center_on_diff_selection(&mut self, height: usize) {
        if self.position < self.top || self.position >= self.top.saturating_add(height) {
            self.top = self.position.saturating_sub(height / 2);
            self.top_segment = 0;
        }
    }

    fn center_on_selection(&mut self, height: usize) {
        if height > 0
            && self.pending_line.is_none()
            && std::mem::take(&mut self.center_selection)
            && (self.position < self.top || self.position >= self.top.saturating_add(height))
        {
            self.top = self.position.saturating_sub(height / 2);
            self.top_segment = 0;
        }
    }

    fn align_viewport(&mut self, width: usize, visible: usize) {
        if self.pending_line.is_some() && (self.paths.is_some() || self.center_selection) {
            return;
        }
        if self.center_diff_selection
            && visible > 0
            && self.pending_line.is_none()
            && self.pending_patch_line.is_none()
        {
            self.center_diff_selection = false;
            self.center_on_diff_selection(visible);
        }
        if std::mem::take(&mut self.center_reference) && self.rows.len() > visible {
            self.top = self.position.saturating_sub(visible.saturating_sub(1) / 2);
        }
        self.center_on_selection(visible);
        self.top = self.top.min(self.position);
        if visible > 0 && self.position >= self.top.saturating_add(visible) {
            self.top = if self.status_data.is_some() {
                self.position.saturating_sub(visible / 2)
            } else {
                self.position + 1 - visible
            };
            self.top_segment = 0;
        }
        if self.wrap && self.position < self.rows.len() && visible > 0 {
            self.segment = self.segment.min(self.parts(self.position, width).len() - 1);
            if self.top == self.position {
                self.top_segment = self.top_segment.min(self.segment);
            } else {
                self.top_segment = self.top_segment.min(self.parts(self.top, width).len() - 1);
            }
            let mut offset = self.segment;
            for row in self.top..self.position {
                offset = offset.saturating_add(self.parts(row, width).len());
            }
            offset = offset.saturating_sub(self.top_segment);
            while offset >= visible {
                let len = self.parts(self.top, width).len() - self.top_segment;
                let shift = offset + 1 - visible;
                if len > shift {
                    self.top_segment += shift;
                    break;
                }
                self.top += 1;
                self.top_segment = 0;
                offset -= len;
            }
        }
    }

    fn visible_rows(&self, width: usize, visible: usize) -> impl Iterator<Item = (usize, String)> {
        (self.top..self.rows.len())
            .flat_map(move |row| {
                let mut parts = if self.wrap {
                    self.parts(row, width)
                } else {
                    vec![self.display_row(row)]
                };
                if row == self.top && self.wrap {
                    parts.drain(..self.top_segment.min(parts.len()));
                }
                parts.into_iter().map(move |text| (row, text))
            })
            .take(visible)
    }

    fn status_title(&self) -> Option<String> {
        if let Some(selection) = self.local_selection() {
            return Some(selection.group.history_title().into());
        }
        if let Some(stage) = &self.stage {
            return Some(stage.preview_title(&self.patch, self.position));
        }
        if self.format == Format::Diff && self.patch.jump(self.position).is_some() {
            return Some("Press '<Enter>' to jump to file diff".into());
        }
        self.status_data.as_ref().map(|status| {
            status
                .selection(self.position)
                .map_or_else(|| "Nothing to update".into(), status::Selection::hint)
        })
    }

    fn update(&mut self, view: &mut AppView, focused: bool, area: Rect) -> io::Result<()> {
        if self.label == "help" {
            let height = usize::from(area.height.saturating_sub(2));
            let width = usize::from(area.width);
            self.align_viewport(width, height);
            let mut lines = self
                .visible_rows(width, height)
                .map(|(_, text)| text)
                .collect::<Vec<_>>();
            lines.resize(height, String::new());
            lines.push(self.help_title(area.width, height));
            lines.extend(
                self.status
                    .iter()
                    .map(|status| clean(status, self.tab_size)),
            );
            return send_rows(view, focused, lines.into_iter());
        }
        let visible = usize::from(area.height.saturating_sub(1))
            .saturating_sub(usize::from(self.status.is_some()));
        let width = usize::from(area.width);
        self.align_viewport(width, visible);
        let rows = self.visible_rows(width, visible).map(|(_, text)| text);
        let report = self
            .status
            .iter()
            .map(|status| clean(status, self.tab_size));
        let title = self
            .status_title()
            .map(|title| clean(&title, self.tab_size));
        send_lines(
            view,
            self.label,
            title.as_deref(),
            focused,
            self.position,
            self.rows.len(),
            report.chain(rows),
        )
    }
}

type StatusParent = ([Option<PaneState>; 2], usize, bool, Option<String>);

pub(in crate::terminal) struct FileSelection<'a> {
    pub path: &'a std::ffi::OsStr,
    pub line: Option<usize>,
    pub revision: Option<std::borrow::Cow<'a, str>>,
}

pub(super) struct Browser {
    panes: [Option<PaneState>; 2],
    pub(super) focus: usize,
    zoom: bool,
    linked_oid: Option<String>,
    previous_detail: Option<PaneState>,
    path_history: Vec<paths::LayoutState>,
    context: Context,
    events: Receiver<ReadEvent>,
    sender: SyncSender<ReadEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    next_id: u64,
    viewport: Rect,
    pub(super) config: Config,
    launch_args: Vec<OsString>,
    command_keys: Vec<ratatui::crossterm::event::KeyEvent>,
    prompt: Option<requests::Prompt>,
    command_title: Option<String>,
    pub(super) requested_script: Option<OsString>,
    search: Vec<u8>,
    search_regex: Option<regex::Regex>,
    prompt_history: prompt_history::History,
    pub(super) external: Option<External>,
    pub(super) picked: Option<String>,
    pending_pick: Option<usize>,
    history_args: Vec<OsString>,
    status_parent: Option<StatusParent>,
    status_cli: bool,
    status_cli_paths: Option<Vec<OsString>>,
    help: Option<help::Help>,
}

fn parse_split_step(input: &[u8]) -> Option<f64> {
    let text = std::str::from_utf8(input).ok()?;
    let step = match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()? / 100.0,
        None => text.parse().ok()?,
    };
    step.is_finite().then_some(step)
}

fn git_source(args: &[&str], extra: Vec<OsString>, stdin: bool) -> Source {
    Source::Git {
        args: args.iter().map(OsString::from).chain(extra).collect(),
        stdin,
    }
}

impl Browser {
    pub(super) fn new(
        launch: Launch,
        context: Context,
        wake: Arc<dyn Fn() + Send + Sync>,
        config: Config,
        viewport: Rect,
    ) -> io::Result<Self> {
        if matches!(launch.stdin, StdinRoute::Raw | StdinRoute::Diff)
            && context.discover()?.is_none()
        {
            return Err(io::Error::other(if launch.stdin == StdinRoute::Raw {
                "No revisions match the given arguments."
            } else {
                "Not a git repository"
            }));
        }
        let launch_args = launch.args.clone();
        let forward = launch.stdin == StdinRoute::Git;
        let history_args = if matches!(launch.view, View::Main | View::Log | View::Pager) {
            launch.args.clone()
        } else {
            Vec::new()
        };
        let references = match launch.view {
            View::Refs => Some(references::Kind::Refs),
            View::Reflog => Some(references::Kind::Reflog),
            View::Stash => Some(references::Kind::Stash),
            _ => None,
        };
        let (label, format, source) = match (launch.view, launch.stdin) {
            (_, StdinRoute::Pager) | (View::Pager, _) => ("pager", Format::Text, Source::Input),
            (View::Diff, StdinRoute::Diff) => ("diff", Format::Diff, Source::Input),
            (_, StdinRoute::Raw) => ("main", Format::Raw, Source::Input),
            (View::Main, _) => (
                "main",
                Format::History,
                Source::Git {
                    args: Vec::new(),
                    stdin: forward,
                },
            ),
            (View::Log, _) => (
                "log",
                Format::Log,
                Source::Git {
                    args: Vec::new(),
                    stdin: false,
                },
            ),
            (View::Status, _) => ("status", Format::Text, Source::Status),
            (View::Diff, _) => (
                "diff",
                Format::Diff,
                Self::diff_source(&config, None, &launch.args, forward, viewport.width),
            ),
            (View::Grep, _) => ("grep", Format::Grep, paths::grep_source(&launch.args)),
            (View::Blame, _) => (
                "blame",
                Format::Blame,
                paths::blame_source(&config, &launch.args),
            ),
            _ if references.is_some() => ("", Format::Text, Source::Input),
            _ => {
                return Err(io::Error::other(
                    "view is not available in this migration stage",
                ))
            }
        };
        let focus = usize::from(format == Format::Diff);
        let mut pane = PaneState::new(label, format, source);
        pane.paths = paths::View::initial(format, &launch.args);
        pane.initial_history = format == Format::History;
        pane.configure_history(&context, &config, &history_args, viewport.width)?;
        if format == Format::Raw {
            pane.configure_raw_history(&config);
        }
        pane.pending_line = launch.initial_line;
        pane.center_selection =
            matches!(format, Format::History | Format::Log) && launch.initial_line.is_some();
        pane.center_diff_selection = format == Format::Diff && launch.initial_line.is_some();
        if pane.label == "diff" {
            pane.diff_formats = config.values(b"reference-format").to_vec();
        }
        let (sender, events) = sync_channel(8);
        let prompt_history = prompt_history::History::load(&config, &context.cwd);
        let mut app = Self {
            panes: [None, None],
            focus,
            zoom: false,
            linked_oid: None,
            previous_detail: None,
            path_history: Vec::new(),
            context,
            events,
            sender,
            wake,
            next_id: 0,
            viewport,
            config,
            launch_args,
            command_keys: Vec::new(),
            prompt: None,
            command_title: None,
            requested_script: None,
            search: prompt_history.last_entry().to_vec(),
            search_regex: None,
            prompt_history,
            external: None,
            picked: None,
            pending_pick: None,
            history_args,
            status_parent: None,
            status_cli: launch.view == View::Status,
            status_cli_paths: None,
            help: None,
        };
        if let Some(kind) = references {
            app.open_references(kind, launch.args, launch.initial_line)?;
            return Ok(app);
        }
        app.setup_path_view(&mut pane, &app.launch_args);
        match &pane.source {
            Source::Status => app.load_status(&mut pane)?,
            Source::Input => {
                let input = crate::platform::duplicate_stdin()?;
                if let Some(mut filter) = app.diff_filter(&pane) {
                    filter.stdin(input);
                    app.start_highlight(&mut pane, None, filter)?;
                } else {
                    pane.input = Some(input);
                }
            }
            Source::Git { args, stdin } => {
                let command = app.context.command(args, *stdin);
                app.start_diff_read(&mut pane, command)?;
            }
        }
        app.start_local_changes(&mut pane, None)?;
        app.panes[focus] = Some(pane);
        Ok(app)
    }

    fn start(&mut self, command: Command) -> io::Result<(u64, ReadProcess)> {
        self.next_id += 1;
        let child = ReadProcess::spawn(
            self.next_id,
            command,
            self.sender.clone(),
            Arc::clone(&self.wake),
        )?;
        Ok((self.next_id, child))
    }

    fn diff_filter(&self, pane: &PaneState) -> Option<Command> {
        if pane.stage.is_some()
            || !matches!(pane.format, Format::Diff | Format::Text)
            || (pane.format == Format::Text && pane.label != "pager")
        {
            return None;
        }
        let word_diff = self.config.enabled(b"word-diff", false)
            || matches!(&pane.source, Source::Git { args, .. } if args.iter().take_while(|arg| *arg != "--").any(|arg| {
                let arg = arg.as_encoded_bytes();
                arg == b"--word-diff" || arg.starts_with(b"--word-diff=") && arg != b"--word-diff=none"
            }));
        (!word_diff)
            .then(|| {
                highlight::command(
                    &self.config,
                    &self.context,
                    self.panes[0]
                        .as_ref()
                        .is_some_and(|pane| pane.references.is_some()),
                )
            })
            .flatten()
    }

    fn start_highlight(
        &mut self,
        pane: &mut PaneState,
        command: Option<Command>,
        filter: Command,
    ) -> io::Result<()> {
        pane.highlight = Some(highlight::Output::default());
        self.next_id += 1;
        let id = self.next_id;
        let name = filter.get_program().to_string_lossy().into_owned();
        let result = ReadProcess::spawn_filtered(
            id,
            command,
            filter,
            self.sender.clone(),
            Arc::clone(&self.wake),
        );
        match result {
            Ok(process) => pane.command = Some((id, process)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                pane.status = Some(format!("Failed to run the diff-highlight program: {name}"));
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn start_diff_read(&mut self, pane: &mut PaneState, command: Command) -> io::Result<()> {
        pane.highlight = None;
        pane.highlight_colors.clear();
        if pane.label == "diff" {
            pane.diff_formats = self.config.values(b"reference-format").to_vec();
            pane.diff_raw_refs = false;
            pane.diff_describe = None;
            pane.diff_ref_read = None;
        }
        if let Some(filter) = self.diff_filter(pane) {
            self.start_highlight(pane, Some(command), filter)
        } else {
            pane.command = Some(self.start(command)?);
            Ok(())
        }
    }

    pub(super) fn input(&self) -> Option<&File> {
        self.panes
            .iter()
            .flatten()
            .chain(self.help.iter().filter_map(|help| help.saved.as_ref()))
            .find_map(|pane| pane.input.as_ref())
    }

    #[cfg(unix)]
    pub(super) fn input_fd(&self) -> libc::c_int {
        self.input().map_or(-1, AsRawFd::as_raw_fd)
    }

    #[cfg(windows)]
    pub(super) fn has_prompt(&self) -> bool {
        self.prompt.is_some()
    }

    pub(super) fn loading(&self) -> bool {
        self.panes
            .iter()
            .flatten()
            .chain(self.help.iter().filter_map(|help| help.saved.as_ref()))
            .any(PaneState::loading)
    }

    pub(super) fn receive(&mut self, input_ready: bool) -> io::Result<bool> {
        let previous = self.panes[0]
            .as_ref()
            .and_then(PaneState::selected_oid)
            .map(str::to_owned);
        let mut changed = false;
        let mut external_finished = false;
        if input_ready
            && let Some(pane) = self
                .panes
                .iter_mut()
                .flatten()
                .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
                .find(|pane| pane.input.is_some())
        {
            let mut bytes = [0; 64 * 1024];
            match pane.input.as_mut().unwrap().read(&mut bytes) {
                Ok(0) => {
                    pane.finish();
                    let describe = pane.describe_command(&self.context);
                    if pane.format == Format::Raw && pane.rows.is_empty() {
                        return Err(io::Error::other("No revisions match the given arguments."));
                    }
                    if let Some(command) = describe
                        && let Ok(process) = ReadProcess::spawn(
                            self.next_id + 1,
                            command,
                            self.sender.clone(),
                            Arc::clone(&self.wake),
                        )
                    {
                        self.next_id += 1;
                        pane.command = Some((self.next_id, process));
                        pane.diff_describe = Some(Vec::new());
                    }
                }
                Ok(n) => pane.batch(&bytes[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
            changed = true;
        }
        // Bound each pass so a full producer queue cannot starve keyboard input.
        for _ in 0..8 {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            let Some(index) = self
                .panes
                .iter_mut()
                .filter_map(Option::as_mut)
                .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
                .position(|pane| {
                    pane.command
                        .as_ref()
                        .is_some_and(|(id, _)| *id == event.request_id)
                })
            else {
                changed |= self.receive_local_changes(event.request_id, event.kind)?;
                continue;
            };
            let pane = self
                .panes
                .iter_mut()
                .flatten()
                .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
                .nth(index)
                .unwrap();
            if let Some(mut read) = pane.diff_ref_read.take() {
                if let ReadEventKind::Batch(bytes) = event.kind {
                    match &mut read {
                        DiffRefRead::Refs(data) | DiffRefRead::Symbols(_, data) => {
                            data.extend_from_slice(&bytes)
                        }
                    }
                    pane.diff_ref_read = Some(read);
                    continue;
                }
                pane.command = None;
                let mut next_read = None;
                let command = match (read, event.kind) {
                    (DiffRefRead::Refs(data), ReadEventKind::Finished(output))
                        if output.status.success() =>
                    {
                        if let Ok(refs) = Context::parse_refs(&data) {
                            next_read = Some(DiffRefRead::Symbols(refs, Vec::new()));
                            Some(self.context.read_only_command([
                                "rev-parse",
                                "--symbolic-full-name",
                                "HEAD",
                                "@{upstream}",
                            ]))
                        } else {
                            pane.describe_command(&self.context)
                        }
                    }
                    (DiffRefRead::Symbols(refs, data), ReadEventKind::Finished(_)) => {
                        references::apply_diff_refs(pane, &refs, &data, &self.config);
                        pane.describe_command(&self.context)
                    }
                    _ => pane.describe_command(&self.context),
                };
                if let Some(command) = command
                    && let Ok(process) = ReadProcess::spawn(
                        self.next_id + 1,
                        command,
                        self.sender.clone(),
                        Arc::clone(&self.wake),
                    )
                {
                    self.next_id += 1;
                    pane.command = Some((self.next_id, process));
                    if next_read.is_none() {
                        pane.diff_describe = Some(Vec::new());
                    }
                    pane.diff_ref_read = next_read;
                }
                changed = true;
                continue;
            }
            if let Some(data) = pane.diff_describe.as_mut() {
                match event.kind {
                    ReadEventKind::Batch(bytes) => data.extend_from_slice(&bytes),
                    ReadEventKind::Finished(output) => {
                        let data = pane.diff_describe.take().unwrap();
                        pane.finish();
                        pane.finish_describe(&data, &output);
                    }
                    ReadEventKind::Error(_) => {
                        pane.diff_describe = None;
                        pane.finish();
                    }
                }
                changed = true;
                continue;
            }
            match event.kind {
                ReadEventKind::Batch(bytes) => {
                    if !pane.tree_notes_batch(&bytes) {
                        pane.batch(&bytes);
                    }
                }
                ReadEventKind::Finished(output) => {
                    external_finished |= pane.external_pager;
                    if let Some(status) = &mut pane.status_data {
                        let bytes = std::mem::take(&mut pane.partial);
                        if output.status.success() {
                            pane.rows = status.read(&bytes, pane.status_untracked_only)?;
                            if let Some(line) = pane.pending_line {
                                pane.pending_line = Some(status.restored_row(line));
                            }
                        }
                    }
                    pane.finish();
                    if pane.format == Format::Grep && output.status.code() == Some(1) {
                        pane.status = Some("No matches found".into());
                    } else if !output.status.success() && pane.highlight.is_some() {
                        pane.status = Some("Failed to run the diff-highlight program".into());
                    } else if !output.status.success()
                        && (pane.format == Format::Blob
                            || pane.stage.is_some()
                            || pane.paths.is_some())
                    {
                        pane.status = Some(output.to_string());
                    } else if !output.status.success() && !pane.external_pager {
                        if pane.initial_history
                            && pane.rows.is_empty()
                            && (self.config.pick || output.unknown_revision())
                        {
                            return Err(io::Error::other(
                                "No revisions match the given arguments.",
                            ));
                        }
                        return Err(io::Error::other(output));
                    }
                    if output.status.success()
                        && pane.needs_diff_refs()
                        && let Ok(command) = self.context.refs_command()
                        && let Ok(process) = ReadProcess::spawn(
                            self.next_id + 1,
                            command,
                            self.sender.clone(),
                            Arc::clone(&self.wake),
                        )
                    {
                        self.next_id += 1;
                        pane.command = Some((self.next_id, process));
                        pane.diff_ref_read = Some(DiffRefRead::Refs(Vec::new()));
                        changed = true;
                        continue;
                    }
                    let extra = output
                        .status
                        .success()
                        .then(|| {
                            if let Some(command) = pane.describe_command(&self.context) {
                                Some((command, true))
                            } else {
                                pane.tree_notes_command(&self.context, &self.config)
                                    .map(|command| (command, false))
                            }
                        })
                        .flatten();
                    if let Some((command, describe)) = extra {
                        let load = match self.start(command) {
                            Ok(load) => Some(load),
                            Err(_) if describe => None,
                            Err(error) => return Err(error),
                        };
                        let pane = self
                            .panes
                            .iter_mut()
                            .flatten()
                            .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
                            .nth(index)
                            .unwrap();
                        if let Some(load) = load {
                            pane.command = Some(load);
                            if describe {
                                pane.diff_describe = Some(Vec::new());
                            }
                        }
                    }
                }
                ReadEventKind::Error(error) => return Err(error),
            }
            changed = true;
        }
        if external_finished {
            self.refresh_after_command()?;
        }
        for pane in self
            .panes
            .iter_mut()
            .flatten()
            .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
        {
            changed |= pane.project_local_changes();
            if pane.initial_history
                && pane.center_selection
                && let Some(line) = pane.pending_line
                && (!pane.loading()
                    || (line < pane.rows.len()
                        && pane
                            .local_changes
                            .as_ref()
                            .is_none_or(|local| !local.projection_pending())))
            {
                pane.position = line.min(pane.rows.len().saturating_sub(1));
                pane.pending_line = None;
                changed = true;
            }
            if !pane.loading() && std::mem::take(&mut pane.initial_history) && pane.rows.is_empty()
            {
                return Err(io::Error::other("No revisions match the given arguments."));
            }
        }
        if changed
            && self.panes[1]
                .as_ref()
                .is_some_and(|pane| pane.format == Format::Diff && pane.stage.is_none())
            && self.linked_oid.is_some()
            && let Some(main) = &self.panes[0]
            && main.pending_oid.is_none()
            && let Some(oid) = main.selected_oid()
            && previous.as_deref() != Some(oid)
            && self.linked_oid.as_deref() != Some(oid)
        {
            self.open_diff(false)?;
        }
        Ok(changed)
    }

    fn diff_source(
        config: &Config,
        oid: Option<&str>,
        extra: &[OsString],
        stdin: bool,
        width: u16,
    ) -> Source {
        let mailmap = if HistoryOptions::from_config(config).mailmap {
            "--use-mailmap"
        } else {
            "--no-use-mailmap"
        };
        let context = config
            .value(b"diff-context")
            .and_then(|value| std::str::from_utf8(value).ok()?.parse::<u32>().ok())
            .map(|value| OsString::from(format!("-U{value}")));
        let options = config
            .values(b"diff-options")
            .iter()
            .cloned()
            .map(OsString::from_vec);
        let args = SHOW_ARGS
            .iter()
            .map(OsString::from)
            .chain([format!("--stat={width}").into(), mailmap.into()])
            .chain(context)
            .chain(options);
        let args = if let Some(oid) = oid {
            args.chain(["--end-of-options".into(), oid.into(), "--".into()])
                .chain(extra.iter().skip_while(|arg| *arg != "--").skip(1).cloned())
                .collect()
        } else {
            args.chain(extra.iter().cloned()).collect()
        };
        Source::Git { args, stdin }
    }

    pub(super) fn open_blob(
        &mut self,
        oid: &str,
        path: Option<&std::ffi::OsStr>,
        line: usize,
    ) -> io::Result<()> {
        let args = blob::args(oid, path);
        let command = self.context.command(&args, false);
        let mut pane = PaneState::new("blob", Format::Blob, Source::Git { args, stdin: false });
        pane.blob_path = path.map(std::ffi::OsStr::to_os_string);
        pane.blob_origin = pane.blob_path.clone().map(|path| (Some(oid.into()), path));
        pane.pending_line = Some(line);
        pane.command = Some(self.start(command)?);
        if self.panes[1]
            .as_ref()
            .is_some_and(|pane| pane.format == Format::Diff && pane.stage.is_none())
        {
            let mut detail = self.panes[1].take().unwrap();
            if detail.loading() {
                detail.finish();
            }
            self.previous_detail = Some(detail);
        }
        self.panes[1] = Some(pane);
        self.focus = 1;
        self.zoom = false;
        Ok(())
    }

    fn selected_blob(&mut self) -> io::Result<()> {
        let pane = self.panes[self.focus].as_mut().unwrap();
        if let Some((oid, path, line)) = pane.patch.origin(pane.position) {
            let path = path.clone();
            self.open_blob(&oid, Some(&path), line)?;
        } else {
            pane.status = Some("Select a file statistic or a line inside a diff hunk".into());
        }
        Ok(())
    }

    fn open_diff(&mut self, focus: bool) -> io::Result<()> {
        if focus
            && self.panes[self.focus]
                .as_ref()
                .is_some_and(|pane| pane.local_selection().is_some())
        {
            return self.open_local_change(false);
        }
        if let Some(pane) = self.panes[0].as_mut()
            && let Some(oid) = pane.selected_oid()
        {
            if pane.format == Format::Text
                && pane.references.is_none()
                && self.context.discover()?.is_none()
            {
                pane.status = Some("The diff view is disabled in pager mode".into());
                return Ok(());
            }
            let oid = oid.to_owned();
            let resize_log = pane.format == Format::Log
                && self.panes[1].is_none()
                && self.split_areas(self.viewport)[0].width != self.viewport.width;
            self.open_diff_at(&oid, focus)?;
            if resize_log {
                let focus = std::mem::replace(&mut self.focus, 0);
                let result = self.refresh();
                self.focus = focus;
                result?;
            }
        } else if self.linked_oid.is_some()
            && self.panes[0]
                .as_ref()
                .is_some_and(|pane| pane.references.is_some())
        {
            self.panes[1] = None;
            self.linked_oid = None;
        }
        Ok(())
    }

    pub(super) fn open_diff_at(&mut self, oid: &str, focus: bool) -> io::Result<()> {
        if !focus && self.linked_oid.as_deref() == Some(oid) {
            return Ok(());
        }
        let width = if self.panes[0].is_some() && (!self.zoom || focus) {
            self.split_areas(self.viewport)[1].width
        } else {
            self.viewport.width
        };
        let source = if let Some(view) = self.panes[0]
            .as_ref()
            .and_then(|pane| pane.references.as_ref())
        {
            self.reference_diff_source(view.kind, oid)
        } else {
            Self::diff_source(&self.config, Some(oid), &self.launch_args, false, width)
        };
        let Source::Git { args, .. } = &source else {
            unreachable!()
        };
        let command = if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.references.is_some())
        {
            self.context.read_only_command(args)
        } else {
            self.context.command(args, false)
        };
        let mut pane = PaneState::new("diff", Format::Diff, source);
        let history = self.panes[0]
            .as_ref()
            .filter(|pane| pane.format == Format::History)
            .and_then(|pane| pane.history.as_ref());
        let history = history.filter(|history| history.tags_loaded);
        pane.diff_has_tags = history.map(|history| !history.tagged.is_empty());
        pane.diff_exact_tag = history.is_some_and(|history| history.tagged.contains(oid));
        pane.history_diff_refs = history.map(|history| {
            history
                .decorations
                .get(oid)
                .map_or_else(String::new, |refs| History::ref_text(refs))
        });
        pane.diff_revision = Some(oid.into());
        self.panes[1] = None;
        self.previous_detail = None;
        self.start_diff_read(&mut pane, command)?;
        self.linked_oid = Some(oid.into());
        self.panes[1] = Some(pane);
        if focus && self.config.enabled(b"focus-child", true) {
            self.focus = 1;
            self.zoom = false;
        }
        Ok(())
    }

    pub(super) fn refresh(&mut self) -> io::Result<()> {
        match self.refresh_references() {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                self.report(Some(error.to_string()));
                return Ok(());
            }
        }
        let reference_kind = self.panes[0]
            .as_ref()
            .and_then(|pane| pane.references.as_ref())
            .map(|view| view.kind);
        let reference_diff = reference_kind
            .zip(
                self.panes[self.focus]
                    .as_ref()
                    .and_then(|pane| pane.diff_revision.as_deref()),
            )
            .map(|(kind, oid)| self.reference_diff_source(kind, oid));
        if self.focus == 1
            && self.panes[1]
                .as_ref()
                .is_some_and(|pane| pane.stage.is_some())
            && self.panes[0]
                .as_ref()
                .is_some_and(|pane| pane.local_changes.is_some() && !pane.loading())
        {
            self.refresh_pane(0)?;
        }
        let areas = self.areas(self.viewport);
        let width = areas[self.focus].width;
        let pane = self.panes[self.focus].as_mut().unwrap();
        if matches!(pane.source, Source::Status) {
            return self.refresh_status_view();
        }
        if pane.format == Format::Blob {
            pane.status = Some("Cannot reload immutable blob".into());
        } else if matches!(pane.source, Source::Git { stdin: false, .. }) {
            let group = if pane.position == 0 {
                None
            } else {
                pane.local_selection().map(|selection| selection.group)
            };
            pane.initial_history = false;
            if pane.reference_history_revision.is_some() {
                pane.configure_reference_history(&self.context, &self.config)?;
            } else {
                pane.configure_history(&self.context, &self.config, &self.history_args, width)?;
            }
            if pane.format == Format::Diff {
                pane.source = reference_diff.unwrap_or_else(|| {
                    if let Some(((root, path), revision)) = pane
                        .blame_diff_path
                        .as_ref()
                        .zip(pane.diff_revision.as_deref())
                    {
                        return Self::blame_diff_source(&self.config, revision, root, path, width);
                    }
                    Self::diff_source(
                        &self.config,
                        pane.diff_revision.as_deref(),
                        &self.launch_args,
                        false,
                        width,
                    )
                });
            }
            let Source::Git { args, .. } = &pane.source else {
                unreachable!()
            };
            let command = if reference_kind.is_some() {
                self.context.read_only_command(args)
            } else {
                self.context.command(args, false)
            };
            pane.pending_oid = if pane.format == Format::Log
                || pane.paths.is_some()
                || pane.format == Format::History && pane.position == 0
            {
                None
            } else {
                pane.selected_oid().map(str::to_owned)
            };
            pane.pending_line = Some(pane.position);
            pane.pending_patch_line = pane
                .patch
                .reload_anchor(pane.position, |row| Patch::is_deleted(&pane.rows[row].text))
                .map(|(path, line)| (path, line, pane.position.saturating_sub(pane.top)));
            pane.command = None;
            pane.position = 0;
            pane.segment = 0;
            pane.top_segment = 0;
            pane.rows.clear();
            pane.local_changes = None;
            pane.clear_tree_notes();
            pane.partial.clear();
            pane.patch = Patch::default();
            pane.status = None;
            let mut pane = self.panes[self.focus].take().unwrap();
            self.start_diff_read(&mut pane, command)?;
            self.start_local_changes(&mut pane, group)?;
            self.panes[self.focus] = Some(pane);
        } else {
            pane.status = Some("This view can not be refreshed".into());
        }
        Ok(())
    }

    fn switch_history_view(&mut self, format: Format) -> io::Result<()> {
        let Some(current) = self.panes[0].as_ref() else {
            return Ok(());
        };
        if current.label == "pager" {
            if self.context.discover()?.is_none() {
                return Ok(());
            }
        } else if !matches!(
            current.source,
            Source::Git { stdin: false, .. } | Source::Status
        ) || (!matches!(current.format, Format::History | Format::Log)
            && current.label != "status")
        {
            return Ok(());
        }
        if current.format != format {
            let from_status = current.label == "status";
            let label = if format == Format::Log { "log" } else { "main" };
            let mut pane = PaneState::new(label, format, git_source(&[], Vec::new(), false));
            pane.configure_history(
                &self.context,
                &self.config,
                &self.history_args,
                self.viewport.width,
            )?;
            if let Source::Git { args, .. } = &pane.source {
                pane.command = Some(self.start(self.context.command(args, false))?);
            }
            self.start_local_changes(&mut pane, None)?;
            if from_status {
                if let Some(status) = &mut self.panes[0]
                    && status.loading()
                {
                    status.cancel_load();
                }
                self.status_parent = Some((
                    std::mem::replace(&mut self.panes, [Some(pane), None]),
                    self.focus,
                    self.zoom,
                    self.linked_oid.take(),
                ));
            } else {
                self.panes[0] = Some(pane);
            }
        }
        self.panes[1] = None;
        self.previous_detail = None;
        self.focus = 0;
        self.zoom = false;
        self.linked_oid = None;
        Ok(())
    }

    pub(super) fn closes_session(&self) -> bool {
        ((self.focus == 0 && self.status_parent.is_none())
            || (self.panes[0].is_none() && self.previous_detail.is_none()))
            && self.path_history.is_empty()
    }

    pub(super) fn key(&mut self, key: KeyCode, area: Rect) -> io::Result<bool> {
        if self.help.is_some() {
            match key {
                KeyCode::Enter => {
                    self.enter_help();
                    return Ok(true);
                }
                KeyCode::Char('R') => {
                    self.refresh_help();
                    return Ok(true);
                }
                KeyCode::Esc | KeyCode::Char('q' | 'm' | 'l') => self.close_help(),
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('O') => return Ok(false),
                _ => {}
            }
            if matches!(key, KeyCode::Esc | KeyCode::Char('q')) {
                return Ok(true);
            }
        }
        match key {
            KeyCode::Tab | KeyCode::BackTab
                if self.panes.iter().all(Option::is_some) && !self.zoom =>
            {
                self.focus ^= 1
            }
            KeyCode::Char('O') if self.panes.iter().all(Option::is_some) => self.zoom = !self.zoom,
            KeyCode::Enter if self.panes[self.focus].as_ref().unwrap().label == "status" => {
                self.show_stage(false)?;
            }
            KeyCode::Enter
                if self.panes[self.focus]
                    .as_ref()
                    .unwrap()
                    .local_selection()
                    .is_some() =>
            {
                self.open_local_change(false)?;
            }
            KeyCode::Enter => {
                if self.enter_path()? || (self.focus == 0 && self.references_history(false)?) {
                    return Ok(true);
                }
                let height = self.areas(area)[self.focus].height;
                let pane = self.panes[self.focus].as_mut().unwrap();
                if let Some(row) = pane.patch.jump(pane.position) {
                    pane.position = row;
                    pane.segment = 0;
                    pane.status = None;
                    if pane.stage.is_some() {
                        pane.center_on_diff_selection(usize::from(height.saturating_sub(2)));
                    }
                } else if self.focus == 0 && pane.selected_oid().is_some() {
                    self.open_diff(true)?;
                } else {
                    return self.key(KeyCode::Down, area);
                }
            }
            KeyCode::Char('m') if self.focus == 0 && self.references_history(true)? => {}
            KeyCode::Char('l' | 'm') => {
                while self.return_from_status() || self.restore_path_layout() {}
                self.switch_history_view(if key == KeyCode::Char('l') {
                    Format::Log
                } else {
                    Format::History
                })?;
            }
            KeyCode::Esc | KeyCode::Char('q')
                if self.focus == 0 && (self.return_from_status() || self.restore_path_layout()) => {
            }
            KeyCode::Esc | KeyCode::Char('q')
                if self.previous_detail.is_some()
                    && self.panes[0]
                        .as_ref()
                        .is_none_or(|pane| pane.status_data.is_none()) =>
            {
                self.panes[1] = self.previous_detail.take();
                self.focus = 1;
            }
            KeyCode::Esc | KeyCode::Char('q') if self.panes.iter().all(Option::is_some) => {
                self.panes[1] = None;
                self.focus = 0;
                self.zoom = false;
            }
            KeyCode::Char('R') | KeyCode::F(5) => self.refresh()?,
            KeyCode::Char('z') => {
                for pane in self
                    .panes
                    .iter_mut()
                    .flatten()
                    .filter(|pane| pane.loading())
                {
                    pane.cancel_load();
                    pane.status = Some(format!("Stopped loading the {} view", pane.label));
                }
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Char('j' | 'k' | 'J' | 'K' | 'Z' | 'g' | ' ') => {
                let viewport = self.areas(area)[self.focus];
                let reserved = if self.help.is_some() { 2 } else { 1 };
                let rows = usize::from(viewport.height.saturating_sub(reserved));
                let pane = self.panes[self.focus].as_mut().unwrap();
                pane.status = None;
                pane.pending_oid = None;
                let current = pane
                    .pending_line
                    .take()
                    .filter(|&n| n != usize::MAX)
                    .unwrap_or(pane.position);
                let key = match key {
                    KeyCode::Char('J') => KeyCode::Down,
                    KeyCode::Char('K') => KeyCode::Up,
                    KeyCode::Char(' ') => KeyCode::PageDown,
                    _ => key,
                };
                let width = usize::from(viewport.width);
                if pane.wrap && !pane.rows.is_empty() {
                    match key {
                        KeyCode::Up | KeyCode::Char('k') => pane.move_wrapped(width, false, 1),
                        KeyCode::Down | KeyCode::Char('j') => pane.move_wrapped(width, true, 1),
                        KeyCode::PageUp => pane.move_wrapped(width, false, rows),
                        KeyCode::PageDown => pane.move_wrapped(width, true, rows),
                        KeyCode::Home | KeyCode::Char('g') => {
                            pane.position = 0;
                            pane.segment = 0;
                        }
                        _ if !pane.loading() => {
                            pane.position = pane.rows.len() - 1;
                            pane.segment = pane.parts(pane.position, width).len() - 1;
                        }
                        _ => pane.pending_line = Some(usize::MAX),
                    }
                    return Ok(true);
                }
                let max = pane.rows.len().saturating_sub(1);
                let next = move_to(
                    key,
                    current,
                    rows,
                    if pane.loading() { usize::MAX } else { max },
                );
                if pane.loading() && next >= pane.rows.len() {
                    pane.pending_line = Some(next);
                } else if pane.position != next {
                    pane.position = next;
                    if self.focus == 0
                        && self.linked_oid.is_some()
                        && self.panes[1]
                            .as_ref()
                            .is_some_and(|pane| pane.format == Format::Diff && pane.stage.is_none())
                    {
                        self.open_diff(false)?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn areas(&self, area: Rect) -> [Rect; 2] {
        let mut panes = [Rect::ZERO; 2];
        if self.zoom || self.panes.iter().any(Option::is_none) || area.height < 4 {
            panes[self.focus] = area;
            return panes;
        }
        self.split_areas(area)
    }

    fn vertical_split(&self, area: Rect) -> bool {
        match self.config.value(b"vertical-split") {
            Some(b"vertical" | b"yes" | b"true" | b"1") => true,
            Some(b"horizontal" | b"no" | b"false" | b"0") => false,
            _ => {
                area.width > 160
                    || u32::from(area.width) > 4 * u32::from(area.height.saturating_sub(1))
            }
        }
    }

    fn split_step(&self, option: &[u8]) -> f64 {
        self.config
            .value(option)
            .and_then(parse_split_step)
            .unwrap_or(if option == b"split-view-width" {
                0.5
            } else {
                0.67
            })
    }

    fn split_areas(&self, area: Rect) -> [Rect; 2] {
        let vertical = self.vertical_split(area) && area.width >= 3;
        let (total, option, minimum) = if vertical {
            (area.width, b"split-view-width".as_slice(), 4)
        } else {
            (area.height, b"split-view-height".as_slice(), 4)
        };
        let step = self.split_step(option);
        let child = if step >= 1.0 {
            step
        } else {
            f64::from(total) * step
        } as u16;
        let minimum = minimum.min(total / 2);
        let child = child.clamp(minimum, total - minimum);
        if vertical {
            let child = child.max(2);
            let left = total - child;
            [
                Rect::new(area.x, area.y, left, area.height),
                Rect::new(area.x + left + 1, area.y, child - 1, area.height),
            ]
        } else {
            Layout::vertical([Constraint::Length(total - child), Constraint::Length(child)])
                .areas(area)
        }
    }

    pub(super) fn update(&mut self, views: &mut [AppView; 2], area: Rect) -> io::Result<()> {
        self.viewport = area;
        if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.label == "main" && pane.center_selection)
        {
            let height = self.areas(Rect {
                height: area.height.saturating_sub(1),
                ..area
            })[0]
                .height
                .saturating_sub(1);
            self.panes[0]
                .as_mut()
                .unwrap()
                .center_on_selection(usize::from(height));
        }
        let areas = self.areas(area);
        for (i, ((pane, view), area)) in self.panes.iter_mut().zip(views).zip(areas).enumerate() {
            if let Some(pane) = pane
                && !area.is_empty()
            {
                pane.configure_display(&self.config, usize::from(area.width));
                pane.update(view, i == self.focus, area)?;
            } else {
                view.set_focused(false);
            }
        }
        Ok(())
    }

    pub(super) fn render(&self, views: &mut [AppView; 2], frame: &mut Frame<'_>, colors: u32) {
        let areas = self.areas(frame.area());
        if !areas[0].is_empty() && !areas[1].is_empty() && areas[1].x > areas[0].right() {
            let divider = if matches!(
                self.config.value(b"line-graphics"),
                Some(b"utf-8" | b"utf8")
            ) {
                "│"
            } else {
                "|"
            };
            let x = areas[0].right();
            for y in areas[0].y..areas[0].bottom().saturating_sub(1) {
                frame
                    .buffer_mut()
                    .set_string(x, y, divider, ratatui::style::Style::default());
            }
        }
        for (i, (view, area)) in views.iter_mut().zip(areas).enumerate() {
            if let Some(pane) = &self.panes[i]
                && !area.is_empty()
            {
                view.render(frame, area);
                let title = if i == self.focus {
                    b"title-focus".as_slice()
                } else {
                    b"title-blur".as_slice()
                };
                let style = cells::limit_colors(self.config.style(pane.label, title, ""), colors);
                let help = pane.label == "help";
                let title_y = if help {
                    area.y + area.height.saturating_sub(2)
                } else {
                    area.y
                };
                frame
                    .buffer_mut()
                    .set_style(Rect::new(area.x, title_y, area.width, 1), style);
                let mut first_row = area.y + u16::from(!help);
                if let Some(status) = &pane.status {
                    let style = cells::limit_colors(
                        self.config.style(pane.label, b"status", status),
                        colors,
                    );
                    let y = if help { area.bottom() - 1 } else { first_row };
                    frame
                        .buffer_mut()
                        .set_style(Rect::new(area.x, y, area.width, 1), style);
                    first_row += u16::from(!help);
                }
                let end = if help { title_y } else { area.bottom() };
                let visible = usize::from(end.saturating_sub(first_row));
                let indices: Box<dyn Iterator<Item = usize>> = if pane.wrap {
                    Box::new(
                        pane.visible_rows(usize::from(area.width), visible)
                            .map(|(index, _)| index),
                    )
                } else {
                    Box::new((pane.top..pane.rows.len()).take(visible))
                };
                let mut previous = None;
                let mut segment = 0;
                for (screen_row, index) in indices.enumerate() {
                    segment = if previous == Some(index) {
                        segment + 1
                    } else if index == pane.top {
                        pane.top_segment
                    } else {
                        0
                    };
                    previous = Some(index);
                    let row = &pane.rows[index];
                    let name = if index == pane.position && i == self.focus {
                        b"cursor".as_slice()
                    } else if index == pane.position {
                        b"cursor-blur".as_slice()
                    } else {
                        b"".as_slice()
                    };
                    let style =
                        cells::limit_colors(self.config.style(pane.label, name, &row.text), colors);
                    let y = first_row + screen_row as u16;
                    frame
                        .buffer_mut()
                        .set_style(Rect::new(area.x, y, area.width, 1), style);
                    if let Some(spans) = pane.highlight_colors.get(&index) {
                        let width = usize::from(area.width);
                        let text_width = cells::width(&clean(&row.text, pane.tab_size));
                        let prefix_width =
                            cells::width(&pane.display_row(index)).saturating_sub(text_width);
                        let (from, to, marker) = if pane.wrap {
                            let parts = pane.parts(index, width);
                            let marker = |i: usize| {
                                usize::from(
                                    i > 0 && index > 0 && width > 1 && parts[i].starts_with('+'),
                                )
                            };
                            let from: usize = (0..segment)
                                .map(|i| cells::width(&parts[i]).saturating_sub(marker(i)))
                                .sum();
                            let marker = marker(segment);
                            let to = from + cells::width(&parts[segment]).saturating_sub(marker);
                            (from, to, marker)
                        } else {
                            (0, width, 0)
                        };
                        for (range, style) in spans {
                            let (Some(prefix), Some(end_prefix)) =
                                (row.text.get(..range.start), row.text.get(..range.end))
                            else {
                                continue;
                            };
                            let start = (prefix_width
                                + cells::width(&clean(prefix, pane.tab_size)))
                            .max(from);
                            let end = (prefix_width
                                + cells::width(&clean(end_prefix, pane.tab_size)))
                            .min(to);
                            if start < end {
                                frame.buffer_mut().set_style(
                                    Rect::new(
                                        area.x + (start - from + marker) as u16,
                                        y,
                                        (end - start) as u16,
                                        1,
                                    ),
                                    cells::limit_colors(*style, colors),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_steps_keep_units_and_signed_deltas() {
        assert_eq!(parse_split_step(b"50%"), Some(0.5));
        assert_eq!(parse_split_step(b"+25%"), Some(0.25));
        assert_eq!(parse_split_step(b"-17%"), Some(-0.17));
        assert_eq!(parse_split_step(b"24"), Some(24.0));
        assert_eq!(parse_split_step(b"NaN"), None);
    }

    #[test]
    fn history_batches_preserve_selection_and_unterminated_line() {
        let mut pane = PaneState::new("main", Format::History, Source::Input);
        let (history, _) = History::command(HistoryOptions::default(), &[], false);
        pane.history = Some(history);
        let first = "1".repeat(40);
        let second = "2".repeat(40);
        let third = "3".repeat(40);
        pane.pending_oid = Some(second.clone());
        pane.pending_line = Some(0);
        pane.batch(
            format!("{first}\0\0>\0\0Author\0\0\0\0immediate\n{second}\0\0>\0\0Author\0\0\0\0caf")
                .as_bytes(),
        );
        pane.batch(b"\xc3");
        assert_eq!(pane.selected_oid(), Some(first.as_str()));
        pane.batch(b"\xa9\r");
        pane.batch(format!("\n{third}\0\0>\0\0Author\0\0\0\0").as_bytes());
        pane.batch(b"\xff");
        assert_eq!(pane.selected_oid(), Some(second.as_str()));
        assert!(pane.rows[1].text.ends_with("café"));
        pane.finish();
        assert!(pane.rows[2].text.ends_with("�"));
        assert_eq!(pane.selected_oid(), Some(second.as_str()));
    }
    #[test]
    fn wrapped_keys_select_continuations_then_the_next_line() {
        let mut pane = PaneState::new("pager", Format::Text, Source::Input);
        pane.batch("abc界def\nnext\n".as_bytes());
        assert_eq!(pane.parts(0, 4), ["abc", "界de", "f"]);
        pane.move_wrapped(4, true, 2);
        assert_eq!((pane.position, pane.segment), (0, 2));
        pane.move_wrapped(4, true, 1);
        assert_eq!((pane.position, pane.segment), (1, 0));
        pane.move_wrapped(4, false, 2);
        assert_eq!((pane.position, pane.segment), (0, 1));
    }
}
