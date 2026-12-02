// SPDX-License-Identifier: GPL-3.0-or-later
use ratatui::style::{Color, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn width(text: &str) -> usize {
    if text.is_ascii() {
        return text.width();
    }
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

pub(super) fn truncate(text: &str, mut room: usize) -> &str {
    for (start, grapheme) in text.grapheme_indices(true) {
        let Some(remaining) = room.checked_sub(grapheme.width()) else {
            return &text[..start];
        };
        room = remaining;
    }
    text
}

// Tig expands tabs against the byte offset of the displayed fragment.
pub(super) fn clean(line: &str, tab_size: usize) -> String {
    if !line.chars().any(char::is_control) {
        return line.to_owned();
    }
    let mut display = String::with_capacity(line.len());
    let mut bytes = 0;
    for grapheme in line.graphemes(true) {
        if grapheme == "\t" {
            let spaces = tab_size - bytes % tab_size;
            display.extend(std::iter::repeat_n(' ', spaces));
            bytes += spaces;
        } else if grapheme.chars().any(char::is_control) {
            let spaces = grapheme.chars().count();
            display.extend(std::iter::repeat_n(' ', spaces));
            bytes += grapheme.len();
        } else {
            display.push_str(grapheme);
            bytes += grapheme.len();
        }
    }
    display
}

pub(super) struct Column {
    pub name: Vec<u8>,
    pub width: usize,
    pub maxwidth: usize,
    pub abbreviated: bool,
}

impl Column {
    pub fn resolve(&self, natural: usize) -> usize {
        if self.width > 0 {
            self.width
        } else if self.maxwidth > 0 {
            natural.min(self.maxwidth)
        } else {
            natural
        }
    }
}

pub(super) fn columns(
    config: &crate::config::Config,
    scope: &[u8],
    viewport: usize,
    defaults: &[&[u8]],
) -> Vec<Column> {
    let configured = config.values(scope);
    let names: Vec<_> = if configured.is_empty() {
        defaults.to_vec()
    } else {
        configured
            .iter()
            .filter_map(|word| word.split(|&b| b == b':').next())
            .collect()
    };
    names
        .into_iter()
        .filter_map(|name| {
            let setting = |key: &[u8]| config.column(scope, name, key);
            let display = setting(b"display");
            if matches!(display, Some(b"no" | b"off" | b"false" | b"0")) {
                return None;
            }
            let dimension = |key: &[u8]| {
                let Some(value) = setting(key).and_then(|bytes| std::str::from_utf8(bytes).ok())
                else {
                    return 0;
                };
                if let Some(percent) = value.strip_suffix('%') {
                    viewport.saturating_mul(percent.parse::<usize>().unwrap_or(0).min(100)) / 100
                } else {
                    value.parse::<usize>().unwrap_or(0).min(viewport.max(64))
                }
            };
            Some(Column {
                name: name.to_vec(),
                width: dimension(b"width"),
                maxwidth: dimension(b"maxwidth"),
                abbreviated: display == Some(b"abbreviated"),
            })
        })
        .collect()
}

pub(super) fn field(out: &mut String, text: &str, room: usize, right: bool, delimiter: &str) {
    let prefix = truncate(text, room);
    let truncated = prefix.len() < text.len() && !delimiter.is_empty() && width(delimiter) <= room;
    let prefix = if truncated {
        truncate(text, room - width(delimiter))
    } else {
        prefix
    };
    let padding = room - width(prefix) - if truncated { width(delimiter) } else { 0 };
    if right {
        out.extend(std::iter::repeat_n(' ', padding));
    }
    out.push_str(prefix);
    if truncated {
        out.push_str(delimiter);
    }
    if !right {
        out.extend(std::iter::repeat_n(' ', padding));
    }
    out.push(' ');
}

pub(super) fn author(
    text: &str,
    column: &Column,
    natural: usize,
    out: &mut String,
    delimiter: &str,
) {
    author_fit(text, column, natural, out, delimiter, usize::MAX, false);
}

pub(super) fn author_fit(
    text: &str,
    column: &Column,
    natural: usize,
    out: &mut String,
    delimiter: &str,
    available: usize,
    reserve_separator: bool,
) {
    let abbreviate = column.abbreviated || matches!(column.width.max(column.maxwidth), 1..=10);
    let mut abbreviated = String::new();
    let text = if abbreviate {
        let mut names = text
            .split(|ch: char| ch.is_ascii_whitespace() || ch.is_ascii_punctuation())
            .filter(|word| !word.is_empty())
            .peekable();
        while let Some(word) = names.next() {
            abbreviated.push_str(if names.peek().is_some() {
                word.graphemes(true).next().unwrap_or("")
            } else {
                word
            });
        }
        abbreviated.as_str()
    } else {
        text
    };
    let room = column.resolve(natural);
    if room > available && !reserve_separator {
        field(out, text, available.saturating_add(1), false, "");
    } else {
        field(
            out,
            text,
            room.min(available),
            false,
            if room > 10 { delimiter } else { "" },
        );
    }
}

#[cfg(unix)]
#[cfg_attr(target_os = "macos", link(name = "ncurses"))]
#[cfg_attr(
    all(target_os = "linux", not(target_env = "musl")),
    link(name = "tinfo")
)]
#[cfg_attr(all(target_os = "linux", target_env = "musl"), link(name = "ncursesw"))]
unsafe extern "C" {
    static mut cur_term: *mut libc::c_void;
    fn setupterm(
        term: *const libc::c_char,
        fd: libc::c_int,
        error: *mut libc::c_int,
    ) -> libc::c_int;
    fn tigetnum(name: *const libc::c_char) -> libc::c_int;
    fn del_curterm(term: *mut libc::c_void) -> libc::c_int;
}

#[cfg(unix)]
pub(super) fn color_count(fd: libc::c_int) -> u32 {
    if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return 0;
    }
    let mut error = 0;
    // The terminal host queries terminfo once on its main thread, without opening curses windows.
    unsafe {
        if setupterm(std::ptr::null(), fd, &mut error) != 0 {
            return 0;
        }
        let colors = tigetnum(c"colors".as_ptr());
        del_curterm(cur_term);
        colors.max(0) as u32
    }
}

pub(super) fn limit_colors(mut style: Style, count: u32) -> Style {
    let supported = |color: Color| match color {
        Color::Reset => true,
        Color::Indexed(index) => u32::from(index) < count,
        _ => count >= 8,
    };
    if style.fg.is_some_and(|color| !supported(color))
        || style.bg.is_some_and(|color| !supported(color))
    {
        style.fg = Some(Color::Reset);
        style.bg = Some(Color::Reset);
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_clips_whole_nsh_graphemes() {
        let text = "界e\u{301}👩‍💻x";
        assert_eq!(width(text), 6);
        assert_eq!(truncate(text, 4), "界e\u{301}");
        assert_eq!(truncate(text, 5), "界e\u{301}👩‍💻");
        assert_eq!(clean("界e\u{301}👩‍💻\tx", 8), "界e\u{301}👩‍💻       x");
        assert_eq!(clean("\x1b[2J\u{009b}1A", 8), " [2J 1A");
        assert_eq!(
            super::super::pager::wrap(text, 3, true, None),
            ["界e\u{301}", "+👩‍💻", "+x",]
        );
        assert_eq!(
            super::super::pager::wrap("a👩‍💻b", 2, true, None),
            ["a", "👩‍💻", "+b"]
        );
    }

    #[test]
    fn clips_fields_before_rendering_the_next_column() {
        let mut row = String::new();
        field(&mut row, "界👩‍💻e\u{301}", 4, false, "⋯");
        field(&mut row, "42", 4, true, "");
        assert_eq!(row, "界⋯    42 ");
    }

    #[test]
    fn limits_pairs_to_the_terminal_palette() {
        let style = Style::new().fg(Color::Red).bg(Color::Indexed(196));
        assert_eq!(limit_colors(style, 256), style);
        for count in [0, 8] {
            let limited = limit_colors(style, count);
            assert_eq!(limited.fg, Some(Color::Reset));
            assert_eq!(limited.bg, Some(Color::Reset));
        }
    }
}
