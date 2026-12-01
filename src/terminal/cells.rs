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

pub(super) fn clean(line: &str, tab_size: usize) -> String {
    if !line.chars().any(char::is_control) {
        return line.to_owned();
    }
    let mut display = String::with_capacity(line.len());
    let mut column = 0;
    for grapheme in line.graphemes(true) {
        if grapheme == "\t" {
            let spaces = tab_size - column % tab_size;
            display.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else if grapheme.chars().any(char::is_control) {
            let spaces = grapheme.chars().count();
            display.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            display.push_str(grapheme);
            column += grapheme.width();
        }
    }
    display
}

#[link(name = "ncurses")]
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
        assert_eq!(clean("界e\u{301}👩‍💻\tx", 8), "界e\u{301}👩‍💻   x");
        assert_eq!(clean("\x1b[2J\u{009b}1A", 8), " [2J 1A");
        assert_eq!(
            super::super::pager::wrap(text.to_owned(), 3, true),
            ["界e\u{301}", "+👩‍💻", "+x",]
        );
        assert_eq!(
            super::super::pager::wrap("a👩‍💻b".into(), 2, true),
            ["a", "👩‍💻", "+b"]
        );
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
