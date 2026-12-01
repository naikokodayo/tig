// SPDX-License-Identifier: GPL-3.0-or-later
mod help;
mod requests;
pub(super) use requests::External;

use super::{
    history::{self, History, HistoryOptions},
    view::{clean, move_to, send_lines, send_rows},
};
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
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsFd, AsRawFd},
        unix::ffi::OsStringExt,
    },
    process::Command,
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
};

const SHOW_ARGS: &[&str] = &[
    "show",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--pretty=fuller",
    "--decorate=short",
    "--root",
    "--patch-with-stat",
];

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
}

enum Source {
    Git { args: Vec<OsString>, stdin: bool },
    Input,
}

struct PaneState {
    label: &'static str,
    format: Format,
    source: Source,
    command: Option<(u64, ReadProcess)>,
    input: Option<File>,
    partial: Vec<u8>,
    history: Option<History>,
    initial_history: bool,
    rows: Vec<Row>,
    position: usize,
    top: usize,
    pending_line: Option<usize>,
    pending_oid: Option<String>,
    status: Option<String>,
}

impl PaneState {
    fn new(label: &'static str, format: Format, source: Source) -> Self {
        Self {
            label,
            format,
            source,
            command: None,
            input: None,
            partial: Vec::new(),
            history: None,
            initial_history: false,
            rows: Vec::new(),
            position: 0,
            top: 0,
            pending_line: None,
            pending_oid: None,
            status: None,
        }
    }

    fn configure_history(&mut self, config: &Config, launch_args: &[OsString]) {
        let Source::Git { args, stdin } = &mut self.source else {
            return;
        };
        let key = match self.format {
            Format::History => b"main-options".as_slice(),
            Format::Log => b"log-options".as_slice(),
            _ => return,
        };
        let options = HistoryOptions::from_config(config);
        let input: Vec<_> = config
            .values(key)
            .iter()
            .cloned()
            .map(OsString::from_vec)
            .chain(launch_args.iter().cloned())
            .collect();
        if self.format == Format::History {
            let (history, command) = History::command(options, &input, *stdin);
            self.history = Some(history);
            *args = command;
        } else {
            *args = history::log_command(options, &input);
        }
    }

    fn loading(&self) -> bool {
        self.command.is_some() || self.input.is_some()
    }

    fn line(&mut self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(history) = &mut self.history {
            if let Some((oid, text)) = history.row(line) {
                self.rows.push(Row {
                    oid: Some(oid),
                    text,
                });
            }
            return;
        }
        let bytes = line;
        let line = String::from_utf8_lossy(bytes);
        match self.format {
            Format::History => unreachable!("history parser"),
            Format::Log => {
                let oid = history::commit_in_log(bytes)
                    .or_else(|| self.rows.last().and_then(|row| row.oid.clone()));
                self.rows.push(Row {
                    oid,
                    text: line.into_owned(),
                });
            }
            Format::Raw => {
                if let Some(oid) = line
                    .strip_prefix("commit ")
                    .and_then(|s| s.split_whitespace().next())
                    .filter(|oid| {
                        matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
                    })
                {
                    self.rows.push(Row {
                        oid: Some(oid.into()),
                        text: String::new(),
                    });
                } else if let Some(subject) = line.strip_prefix("    ")
                    && let Some(row) = self.rows.last_mut()
                    && row.text.is_empty()
                {
                    row.text = subject.into();
                }
            }
            Format::Diff | Format::Text => {
                if self.format == Format::Diff
                    && self.rows.is_empty()
                    && let Some((commit, refs)) = line.split_once(" (")
                    && commit.starts_with("commit ")
                {
                    self.rows.push(Row {
                        oid: None,
                        text: commit.into(),
                    });
                    self.rows.push(Row {
                        oid: None,
                        text: format!("Refs: ({refs}"),
                    });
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
        if self.pending_oid.is_none()
            && let Some(line) = self.pending_line
            && line < self.rows.len()
        {
            self.position = line;
            self.pending_line = None;
        }
    }

    fn finish(&mut self) {
        if !self.partial.is_empty() {
            self.batch(b"\n");
        }
        self.command = None;
        self.input = None;
        self.pending_oid = None;
        if let Some(line) = self.pending_line.take() {
            self.position = line.min(self.rows.len().saturating_sub(1));
        }
    }

    fn selected_oid(&self) -> Option<&str> {
        self.rows.get(self.position)?.oid.as_deref()
    }

    fn update(
        &mut self,
        view: &mut AppView,
        focused: bool,
        area: Rect,
        tab_size: usize,
    ) -> io::Result<()> {
        if self.label == "help" {
            let height = usize::from(area.height.saturating_sub(2));
            self.fit_selection(height);
            let mut lines = self
                .rows
                .iter()
                .skip(self.top)
                .take(height)
                .map(|row| clean(&row.text, tab_size))
                .collect::<Vec<_>>();
            lines.resize(height, String::new());
            lines.push(self.help_title(area.width, height));
            lines.extend(self.status.iter().map(|status| clean(status, tab_size)));
            return send_rows(view, focused, lines.into_iter());
        }
        let visible = usize::from(area.height.saturating_sub(1))
            .saturating_sub(usize::from(self.status.is_some()));
        self.fit_selection(visible);
        let rows = self
            .rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(visible)
            .map(|(i, row)| match &row.oid {
                Some(oid) if self.format != Format::Log => {
                    let marker = if i == self.position { '>' } else { ' ' };
                    format!(
                        "{marker} {} {}",
                        oid.get(..7).unwrap_or(oid),
                        clean(&row.text, tab_size)
                    )
                }
                _ => clean(&row.text, tab_size),
            });
        let report = self.status.iter().map(|status| clean(status, tab_size));
        send_lines(
            view,
            self.label,
            focused,
            self.position,
            self.rows.len(),
            report.chain(rows),
        )
    }

    fn fit_selection(&mut self, height: usize) {
        self.top = self.top.min(self.position);
        if height > 0 && self.position >= self.top.saturating_add(height) {
            self.top = self.position + 1 - height;
        }
    }
}

pub(super) struct Browser {
    panes: [Option<PaneState>; 2],
    pub(super) focus: usize,
    zoom: bool,
    linked_oid: Option<String>,
    context: Context,
    events: Receiver<ReadEvent>,
    sender: SyncSender<ReadEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    next_id: u64,
    pub(super) config: Config,
    launch_args: Vec<OsString>,
    command_keys: Vec<ratatui::crossterm::event::KeyEvent>,
    prompt: Option<requests::Prompt>,
    command_title: Option<String>,
    pub(super) requested_script: Option<OsString>,
    search: Option<regex::Regex>,
    pub(super) external: Option<External>,
    history_args: Vec<OsString>,
    help: Option<help::Help>,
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
    ) -> io::Result<Self> {
        let launch_args = launch.args.clone();
        let forward = launch.stdin == StdinRoute::Git;
        let history_args = if matches!(launch.view, View::Main | View::Log) {
            launch.args.clone()
        } else {
            Vec::new()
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
            (View::Diff, _) => (
                "diff",
                Format::Diff,
                git_source(SHOW_ARGS, launch.args, forward),
            ),
            _ => {
                return Err(io::Error::other(
                    "view is not available in this migration stage",
                ))
            }
        };
        let focus = usize::from(matches!(format, Format::Text | Format::Diff));
        let mut pane = PaneState::new(label, format, source);
        pane.configure_history(&config, &history_args);
        pane.initial_history = format == Format::History;
        pane.pending_line = launch.initial_line;
        let (sender, events) = sync_channel(8);
        let mut app = Self {
            panes: [None, None],
            focus,
            zoom: false,
            linked_oid: None,
            context,
            events,
            sender,
            wake,
            next_id: 0,
            config,
            launch_args,
            command_keys: Vec::new(),
            prompt: None,
            command_title: None,
            requested_script: None,
            search: None,
            external: None,
            history_args,
            help: None,
        };
        match &pane.source {
            Source::Input => {
                pane.input = Some(File::from(io::stdin().as_fd().try_clone_to_owned()?))
            }
            Source::Git { args, stdin } => {
                let command = app.context.command(args, *stdin);
                pane.command = Some(app.start(command)?);
            }
        }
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

    pub(super) fn input_fd(&self) -> libc::c_int {
        self.panes
            .iter()
            .flatten()
            .chain(self.help.iter().filter_map(|help| help.saved.as_ref()))
            .find_map(|pane| pane.input.as_ref())
            .map_or(-1, AsRawFd::as_raw_fd)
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
                Ok(0) => pane.finish(),
                Ok(n) => pane.batch(&bytes[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
            changed = true;
        }
        // Bound each pass so a full producer queue cannot starve keyboard input.
        for event in (0..8).map_while(|_| self.events.try_recv().ok()) {
            let Some(pane) = self
                .panes
                .iter_mut()
                .flatten()
                .chain(self.help.iter_mut().filter_map(|help| help.saved.as_mut()))
                .find(|pane| {
                    pane.command
                        .as_ref()
                        .is_some_and(|(id, _)| *id == event.request_id)
                })
            else {
                continue;
            };
            match event.kind {
                ReadEventKind::Batch(bytes) => pane.batch(&bytes),
                ReadEventKind::Finished(output) => {
                    pane.finish();
                    if !output.status.success() {
                        return Err(io::Error::other(output));
                    }
                    if std::mem::take(&mut pane.initial_history) && pane.rows.is_empty() {
                        return Err(io::Error::other("No revisions match the given arguments."));
                    }
                }
                ReadEventKind::Error(error) => return Err(error),
            }
            changed = true;
        }
        if changed
            && self.help.is_none()
            && self.panes[1].is_some()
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

    fn open_diff(&mut self, focus: bool) -> io::Result<()> {
        let focus_child = self.config.enabled(b"focus-child", true);
        if let Some(oid) = self.panes[0].as_ref().and_then(PaneState::selected_oid) {
            let oid = oid.to_owned();
            if !focus && self.linked_oid.as_deref() == Some(&oid) {
                return Ok(());
            }
            let mailmap = if HistoryOptions::from_config(&self.config).mailmap {
                "--use-mailmap"
            } else {
                "--no-use-mailmap"
            };
            let args = SHOW_ARGS
                .iter()
                .map(OsString::from)
                .chain([
                    mailmap.into(),
                    "--end-of-options".into(),
                    oid.clone().into(),
                    "--".into(),
                ])
                .collect::<Vec<_>>();
            let command = self.context.command(&args, false);
            let mut pane = PaneState::new("diff", Format::Diff, Source::Git { args, stdin: false });
            self.panes[1] = None;
            pane.command = Some(self.start(command)?);
            self.linked_oid = Some(oid);
            self.panes[1] = Some(pane);
            if focus && focus_child {
                self.focus = 1;
                self.zoom = false;
            }
        }
        Ok(())
    }

    fn refresh(&mut self) -> io::Result<()> {
        let pane = self.panes[self.focus].as_mut().unwrap();
        if matches!(pane.source, Source::Git { stdin: false, .. }) {
            pane.initial_history = false;
            pane.configure_history(&self.config, &self.history_args);
            let Source::Git { args, .. } = &pane.source else {
                unreachable!()
            };
            let command = self.context.command(args, false);
            pane.pending_oid = if pane.format == Format::Log {
                None
            } else {
                pane.selected_oid().map(str::to_owned)
            };
            pane.pending_line = Some(pane.position);
            pane.command = None;
            pane.position = 0;
            pane.rows.clear();
            pane.partial.clear();
            pane.status = None;
            let load = self.start(command)?;
            self.panes[self.focus].as_mut().unwrap().command = Some(load);
        } else {
            pane.status = Some("This view can not be refreshed".into());
        }
        Ok(())
    }

    fn switch_history_view(&mut self, format: Format) -> io::Result<()> {
        let Some(current) = self.panes[0].as_ref() else {
            return Ok(());
        };
        if !matches!(current.source, Source::Git { stdin: false, .. })
            || !matches!(current.format, Format::History | Format::Log)
        {
            return Ok(());
        }
        if current.format != format {
            let label = if format == Format::Log { "log" } else { "main" };
            let mut pane = PaneState::new(label, format, git_source(&[], Vec::new(), false));
            pane.configure_history(&self.config, &self.history_args);
            if let Source::Git { args, .. } = &pane.source {
                pane.command = Some(self.start(self.context.command(args, false))?);
            }
            self.panes[0] = Some(pane);
        }
        self.panes[1] = None;
        self.focus = 0;
        self.zoom = false;
        self.linked_oid = None;
        Ok(())
    }

    pub(super) fn closes_session(&self) -> bool {
        self.focus == 0 || self.panes[0].is_none()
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
            KeyCode::Char('l') => self.switch_history_view(Format::Log)?,
            KeyCode::Char('m') => self.switch_history_view(Format::History)?,
            KeyCode::Enter if self.focus == 0 => self.open_diff(true)?,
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
                    pane.command = None;
                    pane.partial.clear();
                    pane.finish();
                    pane.status = Some(format!("Stopped loading the {} view", pane.label));
                }
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Char('j' | 'k' | 'J' | 'K' | 'Z' | 'g') => {
                let reserved = if self.help.is_some() { 2 } else { 1 };
                let rows =
                    usize::from(self.areas(area)[self.focus].height.saturating_sub(reserved));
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
                    _ => key,
                };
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
                    if self.focus == 0 && self.panes[1].is_some() {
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
        let vertical = match self.config.value(b"vertical-split") {
            Some(b"vertical") => true,
            Some(b"horizontal") => false,
            _ => {
                area.width > 160
                    || u32::from(area.width) > 4 * u32::from(area.height.saturating_sub(1))
            }
        };
        let (total, option, default) = if vertical {
            (area.width, b"split-view-width".as_slice(), 50)
        } else {
            (area.height, b"split-view-height".as_slice(), 67)
        };
        let child = self
            .config
            .value(option)
            .and_then(|value| {
                let value = std::str::from_utf8(value).ok()?;
                if let Some(percent) = value.strip_suffix("%") {
                    let percent: u32 = percent.parse().ok()?;
                    Some((u32::from(total) * percent.min(99) / 100) as u16)
                } else {
                    value.parse().ok()
                }
            })
            .unwrap_or((u32::from(total) * default / 100) as u16);
        let child = child.clamp(1, total.saturating_sub(1).max(1));
        let constraints = [Constraint::Length(total - child), Constraint::Length(child)];
        if vertical {
            Layout::horizontal(constraints).areas(area)
        } else {
            Layout::vertical(constraints).areas(area)
        }
    }

    pub(super) fn update(&mut self, views: &mut [AppView; 2], area: Rect) -> io::Result<()> {
        let areas = self.areas(area);
        for (i, ((pane, view), area)) in self.panes.iter_mut().zip(views).zip(areas).enumerate() {
            if let Some(pane) = pane
                && !area.is_empty()
            {
                pane.update(view, i == self.focus, area, self.config.tab_size())?;
            } else {
                view.set_focused(false);
            }
        }
        Ok(())
    }

    pub(super) fn render(&self, views: &mut [AppView; 2], frame: &mut Frame<'_>) {
        for (i, (view, area)) in views.iter_mut().zip(self.areas(frame.area())).enumerate() {
            if let Some(pane) = &self.panes[i]
                && !area.is_empty()
            {
                view.render(frame, area);
                let title = if i == self.focus {
                    b"title-focus".as_slice()
                } else {
                    b"title-blur".as_slice()
                };
                let style = self.config.style(pane.label, title, "");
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
                    let style = self.config.style(pane.label, b"status", status);
                    let y = if help { area.bottom() - 1 } else { first_row };
                    frame
                        .buffer_mut()
                        .set_style(Rect::new(area.x, y, area.width, 1), style);
                    first_row += u16::from(!help);
                }
                let end = if help { title_y } else { area.bottom() };
                for (index, row) in pane
                    .rows
                    .iter()
                    .enumerate()
                    .skip(pane.top)
                    .take(usize::from(end.saturating_sub(first_row)))
                {
                    let name = if index == pane.position && i == self.focus {
                        b"cursor".as_slice()
                    } else if index == pane.position {
                        b"cursor-blur".as_slice()
                    } else {
                        b"".as_slice()
                    };
                    let style = self.config.style(pane.label, name, &row.text);
                    let y = first_row + (index - pane.top) as u16;
                    frame
                        .buffer_mut()
                        .set_style(Rect::new(area.x, y, area.width, 1), style);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            format!("{first}\0\0>\0Author\0immediate\n{second}\0\0>\0Author\0caf").as_bytes(),
        );
        pane.batch(b"\xc3");
        assert_eq!(pane.selected_oid(), Some(first.as_str()));
        pane.batch(b"\xa9\r");
        pane.batch(format!("\n{third}\0\0>\0Author\0").as_bytes());
        pane.batch(b"\xff");
        assert_eq!(pane.selected_oid(), Some(second.as_str()));
        assert!(pane.rows[1].text.ends_with("café"));
        pane.finish();
        assert!(pane.rows[2].text.ends_with("�"));
        assert_eq!(pane.selected_oid(), Some(second.as_str()));
    }
}
