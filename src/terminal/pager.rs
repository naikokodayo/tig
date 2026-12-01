// SPDX-License-Identifier: GPL-3.0-or-later

use super::cells;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn wrap(line: String, width: usize, continuation: bool) -> Vec<String> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut cells = 0;
    let mut marker = false;
    let segment = |start, end, marker| {
        let text = cells::truncate(&line[start..end], width - usize::from(marker));
        if marker {
            format!("+{text}")
        } else {
            text.to_owned()
        }
    };
    for (offset, grapheme) in line.grapheme_indices(true) {
        let size = grapheme.width();
        if offset > start && size > 0 && cells + size > width {
            rows.push(segment(start, offset, marker));
            start = offset;
            marker = continuation && size < width;
            cells = usize::from(marker);
        }
        cells += size;
    }
    rows.push(segment(start, line.len(), marker));
    rows
}
