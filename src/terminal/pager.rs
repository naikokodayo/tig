// SPDX-License-Identifier: GPL-3.0-or-later

use unicode_width::UnicodeWidthChar;

// shortcut: count scalar widths until K01 adds grapheme-aware terminal cells.
pub(super) fn wrap(line: String, width: usize, continuation: bool) -> Vec<String> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut cells = 0;
    let segment = |start, end| {
        let text = &line[start..end];
        if continuation && start != 0 {
            format!("+{text}")
        } else {
            text.to_owned()
        }
    };
    for (offset, ch) in line.char_indices() {
        let size = ch.width().unwrap_or(0);
        if offset > start && size > 0 && cells + size > width {
            rows.push(segment(start, offset));
            start = offset;
            cells = usize::from(continuation);
        }
        cells += size;
    }
    rows.push(segment(start, line.len()));
    rows
}
