// SPDX-License-Identifier: GPL-3.0-or-later
use nsh_core::{prelude::*, JsonValue};
use nsh_platform_tui::{AppView, Input, Modifiers};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::io;

#[component]
pub(super) fn Pane() -> impl IntoElement {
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

pub(super) fn move_to(key: KeyCode, pos: usize, page: usize, last: usize) -> usize {
    match key {
        KeyCode::Up | KeyCode::Char('k') => pos.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => pos.saturating_add(1).min(last),
        KeyCode::PageUp => pos.saturating_sub(page),
        KeyCode::PageDown => pos.saturating_add(page).min(last),
        KeyCode::Home | KeyCode::Char('g') => 0,
        _ => last,
    }
}

pub(super) fn clean(line: &str) -> String {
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

pub(super) fn send_lines(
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

pub(super) fn forward(view: &mut AppView, key: KeyEvent) {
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
