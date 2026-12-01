// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("P02 requires Apple Silicon macOS");
mod history;
mod terminal;

use history::HistoryLoad;

use nsh_core::{prelude::*, JsonValue};
use nsh_platform_tui::{AppView, Input, Modifiers};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout},
};
use std::{
    ffi::OsStr,
    io::{self, IsTerminal, Read},
    process::{Command, ExitCode, Stdio},
};

#[component]
fn Pane() -> impl IntoElement {
    let lines = signal(Vec::<SharedString>::new());
    on_host_event("lines", move |data| {
        if let Some(rows) = data.as_array() {
            lines.set(
                rows.iter()
                    .filter_map(JsonValue::as_str)
                    .map(str::to_owned)
                    .map(SharedString::from)
                    .collect(),
            );
        }
    });
    view()
        .flex_col()
        .w_full()
        .h_full()
        .overflow_hidden()
        .child(dynamic(move || {
            lines
                .get()
                .into_iter()
                .map(|line| text(line).whitespace_nowrap().flex_shrink_0())
                .collect::<Vec<_>>()
        }))
}

const HISTORY_ARGS: [&str; 3] = ["log", "--no-color", "--format=%H %s"];

fn git_command(args: &[impl AsRef<OsStr>], pipe: bool) -> Command {
    let mut command = Command::new("git");
    command.arg("--no-pager").args(args).stdin(if pipe {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    command
}

// shortcut: diff and pipe output are still materialized, replace with streaming in C01/R02.
fn git(args: &[&OsStr], pipe: bool) -> io::Result<String> {
    let output = git_command(args, pipe).output()?;
    git_status(output.status, &output.stderr)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_status(status: std::process::ExitStatus, stderr: &[u8]) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "git {status}: {}",
            String::from_utf8_lossy(stderr).trim_end()
        )))
    }
}

fn show(revision: &OsStr) -> io::Result<Vec<String>> {
    let output = git(
        &[
            "show".as_ref(),
            "--no-color".as_ref(),
            "--no-ext-diff".as_ref(),
            "--no-textconv".as_ref(),
            "--pretty=fuller".as_ref(),
            "--decorate=short".as_ref(),
            "--root".as_ref(),
            "--patch-with-stat".as_ref(),
            "--end-of-options".as_ref(),
            revision,
            "--".as_ref(),
        ],
        false,
    )?;
    let mut rows = output.lines().map(str::to_owned).collect::<Vec<_>>();
    if let Some((commit, refs)) = rows.first().and_then(|line| line.split_once(" (")) {
        let refs = format!("Refs: ({refs}");
        rows[0] = commit.to_owned();
        rows.insert(1, refs);
    }
    Ok(rows)
}

fn raw_history(input: &str) -> Vec<(String, String)> {
    input.lines().fold(Vec::new(), |mut history, line| {
        if let Some(oid) = line
            .strip_prefix("commit ")
            .and_then(|line| line.split_whitespace().next())
            .filter(|oid| {
                matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            history.push((oid.to_owned(), String::new()));
        } else if let Some(subject) = line.strip_prefix("    ")
            && let Some((_, current)) = history.last_mut()
            && current.is_empty()
        {
            *current = subject.to_owned();
        }
        history
    })
}

struct Browser {
    history: Option<Vec<(String, String)>>,
    detail: Option<Vec<String>>,
    load: Option<HistoryLoad>,
    pending_selection: Option<usize>,
    selected: usize,
    top: usize,
    scroll: usize,
    detail_focused: bool,
    label: &'static str,
}

impl Browser {
    fn new() -> io::Result<(Self, bool)> {
        let args = std::env::args_os().skip(1).collect::<Vec<_>>();
        let pipe = !io::stdin().is_terminal();
        let mut load_history = false;
        let mut app = Self {
            history: None,
            detail: None,
            load: None,
            pending_selection: None,
            selected: 0,
            top: 0,
            scroll: 0,
            detail_focused: false,
            label: "diff",
        };
        match args.as_slice() {
            [] if pipe => {
                let mut data = Vec::new();
                io::stdin().read_to_end(&mut data)?;
                app.detail = Some(
                    String::from_utf8_lossy(&data)
                        .lines()
                        .map(str::to_owned)
                        .collect(),
                );
                app.label = "pager";
            }
            [raw] if pipe && raw == "--pretty=raw" => {
                let mut data = Vec::new();
                io::stdin().read_to_end(&mut data)?;
                app.history = Some(raw_history(&String::from_utf8_lossy(&data)));
            }
            [command, revision] if !pipe && command == "show" => {
                app.detail = Some(show(revision)?);
            }
            [] => {
                app.history = Some(Vec::new());
                load_history = true;
            }
            [arg] if pipe && arg == "--stdin" => {
                app.history = Some(
                    git(
                        &[
                            OsStr::new(HISTORY_ARGS[0]),
                            OsStr::new(HISTORY_ARGS[1]),
                            OsStr::new(HISTORY_ARGS[2]),
                            arg,
                        ],
                        true,
                    )?
                    .lines()
                    .filter_map(|line| line.split_once(' '))
                    .map(|(oid, subject)| (oid.to_owned(), subject.to_owned()))
                    .collect(),
                );
            }
            _ => {
                return Err(io::Error::other(
                    "usage: tig-nsh-prototype [show REV | --stdin | --pretty=raw]",
                ))
            }
        }
        app.detail_focused = app.history.is_none();
        Ok((app, load_history))
    }

    fn read_history(&mut self, stdout: bool, stderr: bool) -> io::Result<bool> {
        let load = self.load.as_mut().unwrap();
        let history = self.history.as_mut().unwrap();
        let before = history.len();
        load.read_ready(stdout, stderr, history)?;
        let finished = load.finished()?;
        let count = history.len();
        if finished {
            self.load = None;
        }
        if let Some(target) = self.pending_selection
            && (finished || target < count)
        {
            self.pending_selection = None;
            self.select(target.min(count.saturating_sub(1)))?;
            return Ok(true);
        }
        Ok(finished || count != before)
    }

    fn select(&mut self, selected: usize) -> io::Result<()> {
        if selected != self.selected {
            self.selected = selected;
            if self.detail.is_some() {
                self.open_diff()?;
            }
        }
        Ok(())
    }

    fn open_diff(&mut self) -> io::Result<()> {
        if let Some((oid, _)) = self
            .history
            .as_ref()
            .and_then(|rows| rows.get(self.selected))
        {
            self.detail = Some(show(oid.as_ref())?);
            self.scroll = 0;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode, rows: usize) -> io::Result<bool> {
        match key {
            KeyCode::Tab | KeyCode::BackTab if self.history.is_some() && self.detail.is_some() => {
                self.detail_focused = !self.detail_focused;
            }
            KeyCode::Enter if !self.detail_focused => self.open_diff()?,
            KeyCode::Esc if self.history.is_some() && self.detail.is_some() => {
                self.detail = None;
                self.detail_focused = false;
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Char('j' | 'k' | 'Z' | 'g') => {
                if self.detail_focused {
                    let last = self
                        .detail
                        .as_ref()
                        .map_or(0, |data| data.len().saturating_sub(rows));
                    self.scroll = move_to(key, self.scroll, rows, last);
                } else if let Some(history) = &self.history {
                    let current = self
                        .pending_selection
                        .take()
                        .filter(|&target| target != usize::MAX)
                        .unwrap_or(self.selected);
                    let last = history.len().saturating_sub(1);
                    let loading = self.load.is_some();
                    let selected =
                        move_to(key, current, rows, if loading { usize::MAX } else { last });
                    if loading && selected >= history.len() {
                        self.pending_selection = Some(selected);
                    } else {
                        self.select(selected)?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn update(&mut self, views: &mut [AppView; 2], rows: usize) -> io::Result<()> {
        if rows > 0 && self.selected >= self.top + rows {
            self.top = self.selected + 1 - rows;
        }
        self.top = self.top.min(self.selected);
        if let Some(history) = &self.history {
            let lines =
                history
                    .iter()
                    .enumerate()
                    .skip(self.top)
                    .take(rows)
                    .map(|(i, (oid, subject))| {
                        let marker = if i == self.selected { '>' } else { ' ' };
                        format!(
                            "{marker} {} {}",
                            oid.get(..7).unwrap_or(oid),
                            clean(subject)
                        )
                    });
            send_lines(
                &mut views[0],
                "main",
                !self.detail_focused,
                self.selected,
                history.len(),
                lines,
            )?;
        }
        if let Some(detail) = &self.detail {
            self.scroll = self.scroll.min(detail.len().saturating_sub(rows));
            let lines = detail
                .iter()
                .skip(self.scroll)
                .take(rows)
                .map(|line| clean(line));
            send_lines(
                &mut views[1],
                self.label,
                self.detail_focused,
                self.scroll,
                detail.len(),
                lines,
            )?;
        }
        Ok(())
    }

    fn render(&self, views: &mut [AppView; 2], frame: &mut ratatui::Frame<'_>) {
        let area = frame.area();
        match (self.history.is_some(), self.detail.is_some()) {
            (true, true) => {
                let [left, right] =
                    Layout::horizontal([Constraint::Percentage(43), Constraint::Fill(1)])
                        .areas(area);
                views[0].render(frame, left);
                views[1].render(frame, right);
            }
            (true, false) => views[0].render(frame, area),
            _ => views[1].render(frame, area),
        }
    }
}

fn move_to(key: KeyCode, pos: usize, page: usize, last: usize) -> usize {
    match key {
        KeyCode::Up | KeyCode::Char('k') => pos.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => pos.saturating_add(1).min(last),
        KeyCode::PageUp => pos.saturating_sub(page),
        KeyCode::PageDown => pos.saturating_add(page).min(last),
        KeyCode::Home | KeyCode::Char('g') => 0,
        _ => last,
    }
}

fn clean(line: &str) -> String {
    let mut display = String::with_capacity(line.len());
    for ch in line.chars() {
        match ch {
            '\t' => display.push_str("    "),
            ch if ch.is_control() => display.push('�'),
            ch => display.push(ch),
        }
    }
    display
}

fn send_lines(
    view: &mut AppView,
    label: &str,
    focused: bool,
    pos: usize,
    len: usize,
    lines: impl Iterator<Item = String>,
) -> io::Result<()> {
    view.set_focused(focused);
    let focus = if focused { '*' } else { ' ' };
    let line = if len == 0 { 0 } else { pos + 1 };
    let title = format!("[{label}{focus}] line {line} of {len}");
    view.host()
        .send(
            "lines",
            JsonValue::Array(
                std::iter::once(title)
                    .chain(lines)
                    .map(|line| JsonValue::String(if line.is_empty() { " ".into() } else { line }))
                    .collect(),
            ),
        )
        .map_err(io::Error::other)
}

fn forward(view: &mut AppView, key: KeyEvent) {
    let name = match key.code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Esc => "Escape".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Tab | KeyCode::BackTab => "Tab".into(),
        KeyCode::Left => "ArrowLeft".into(),
        KeyCode::Right => "ArrowRight".into(),
        KeyCode::Up => "ArrowUp".into(),
        KeyCode::Down => "ArrowDown".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::Delete => "Delete".into(),
        _ => return,
    };
    let modifiers = Modifiers {
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        shift: key.modifiers.contains(KeyModifiers::SHIFT),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        cmd: key.modifiers.contains(KeyModifiers::SUPER),
        ..Modifiers::default()
    };
    let input = if key.kind == KeyEventKind::Repeat {
        Input::KeyRepeat {
            key: name,
            modifiers,
        }
    } else {
        Input::Key {
            key: name,
            modifiers,
            release: key.kind == KeyEventKind::Release,
        }
    };
    view.handle(input);
}

fn main() -> ExitCode {
    match terminal::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tig-nsh-prototype: {error}");
            ExitCode::FAILURE
        }
    }
}
