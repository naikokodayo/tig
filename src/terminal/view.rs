// SPDX-License-Identifier: GPL-3.0-or-later
use nsh_core::{prelude::*, JsonValue};
use nsh_platform_tui::AppView;
use ratatui::crossterm::event::KeyCode;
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

pub(super) fn clean(line: &str, tab_size: usize) -> String {
    let mut display = String::with_capacity(line.len());
    let mut column = 0;
    for ch in line.chars() {
        match ch {
            '\t' => {
                let spaces = tab_size - column % tab_size;
                display.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
                continue;
            }
            ch if ch.is_control() => display.push('�'),
            ch => display.push(ch),
        }
        column += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
    }
    display
}

pub(super) fn send_lines(
    view: &mut AppView,
    label: &str,
    reference: Option<&str>,
    focused: bool,
    pos: usize,
    len: usize,
    lines: impl Iterator<Item = String>,
) -> io::Result<()> {
    let focus = if focused { '*' } else { ' ' };
    let line = if len == 0 { 0 } else { pos + 1 };
    let reference = reference.map_or(String::new(), |text| format!(" {text}"));
    let title = format!("[{label}{focus}]{reference} line {line} of {len}");
    send_rows(view, focused, std::iter::once(title).chain(lines))
}

pub(super) fn send_rows(
    view: &mut AppView,
    focused: bool,
    lines: impl Iterator<Item = String>,
) -> io::Result<()> {
    view.set_focused(focused);
    view.host()
        .send(
            "lines",
            JsonValue::Array(
                lines
                    .map(|line| JsonValue::String(if line.is_empty() { " ".into() } else { line }))
                    .collect(),
            ),
        )
        .map_err(io::Error::other)
}
