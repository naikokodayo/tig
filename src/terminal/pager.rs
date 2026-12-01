// SPDX-License-Identifier: GPL-3.0-or-later

use super::cells;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn wrap(
    line: &str,
    width: usize,
    continuation: bool,
    tabs: Option<usize>,
) -> Vec<String> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut cells = 0;
    let mut marker = false;
    let segment = |start, end, marker| {
        let raw = &line[start..end];
        // Tig wraps using display cells before expanding tabs in each drawn fragment.
        let expanded;
        let text = if let Some(tabs) = tabs {
            expanded = cells::clean(raw, tabs);
            expanded.as_str()
        } else {
            raw
        };
        let text = cells::truncate(text, width - usize::from(marker));
        if marker {
            format!("+{text}")
        } else {
            text.to_owned()
        }
    };
    for (offset, grapheme) in line.grapheme_indices(true) {
        let size = |column| match tabs {
            Some(tab) if grapheme == "\t" => tab - column % tab,
            Some(_) if grapheme.chars().any(char::is_control) => grapheme.chars().count(),
            _ => grapheme.width(),
        };
        let mut glyph = size(cells - usize::from(marker));
        if offset > start && glyph > 0 && cells + glyph > width {
            rows.push(segment(start, offset, marker));
            start = offset;
            glyph = size(0);
            marker = continuation && glyph < width;
            cells = usize::from(marker);
        }
        cells += glyph;
    }
    rows.push(segment(start, line.len(), marker));
    rows
}
