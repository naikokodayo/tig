// SPDX-License-Identifier: GPL-3.0-or-later

use unicode_width::UnicodeWidthChar;

pub(super) fn display(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut column = 0;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = 8 - column % 8;
            text.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            let ch = if ch.is_control() { '�' } else { ch };
            text.push(ch);
            column += ch.width().unwrap_or(0);
        }
    }
    text
}

// shortcut: count scalar widths until K01 adds grapheme-aware terminal cells.
pub(super) fn wrap(line: String, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut cells = 0;
    for (offset, ch) in line.char_indices() {
        let size = ch.width().unwrap_or(0);
        if offset > start && size > 0 && cells + size > width {
            rows.push(line[start..offset].to_owned());
            start = offset;
            cells = 0;
        }
        cells += size;
    }
    rows.push(line[start..].to_owned());
    rows
}
