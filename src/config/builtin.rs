// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (c) 2006-2026 Jonas Fonseca <jonas.fonseca@gmail.com>
//
// Data from Tig d0e095978f15f90f273cb3dc7c496d65d290afe6:
// include/tig/options.h (option names), src/options.c (aliases),
// include/tig/{tig,request}.h (views/requests), src/tig.c (toggle menu).

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OptionKind {
    Args,
    View,
    References,
    Scalar,
}

pub(super) fn option_kind(name: &str) -> Option<OptionKind> {
    use OptionKind::*;

    // Include column declarations accepted by the old lookup, using the first match.
    Some(match name {
        "blame-options" | "diff-options" | "file-args" | "git-colors" | "log-options"
        | "main-options" | "rev-args" => Args,
        "blame-view" | "blob-view" | "diff-view" | "grep-view" | "log-view" | "reflog-view"
        | "main-view" | "pager-view" | "refs-view" | "stage-view" | "stash-view"
        | "status-view" | "tree-view" => View,
        "commit-order"
        | "diff-context"
        | "diff-indicator"
        | "diff-noprefix"
        | "diff-highlight"
        | "word-diff"
        | "editor-line-number"
        | "file-filter"
        | "focus-child"
        | "history-size"
        | "horizontal-scroll"
        | "id-width"
        | "ignore-case"
        | "ignore-space"
        | "line-graphics"
        | "mailmap"
        | "mouse"
        | "mouse-scroll"
        | "mouse-wheel-cursor"
        | "pager-autoscroll"
        | "pgrp"
        | "recurse-tree"
        | "refresh-interval"
        | "refresh-mode"
        | "rev-filter"
        | "send-child-enter"
        | "show-changes"
        | "show-notes"
        | "show-untracked"
        | "split-view-height"
        | "split-view-width"
        | "start-on-head"
        | "status-show-untracked-dirs"
        | "status-show-untracked-files"
        | "tab-size"
        | "truncation-delimiter"
        | "vertical-split"
        | "wrap-lines"
        | "wrap-search"
        | "display"
        | "width"
        | "maxwidth"
        | "graph"
        | "refs"
        | "overflow"
        | "use-author"
        | "local"
        | "format"
        | "color"
        | "interval"
        | "type"
        | "text"
        | "commit-title-overflow"
        | "author"
        | "committer"
        | "commit-title"
        | "date"
        | "file-name"
        | "file-size"
        | "id"
        | "line-number"
        | "mode"
        | "ref"
        | "section"
        | "status" => Scalar,
        "reference-format" => References,
        _ => return None,
    })
}

pub(super) const OBSOLETE_OPTIONS: &[(&str, &str)] = &[
    ("author-width", "author"),
    ("filename-width", "file-name"),
    ("line-number-interval", "line-number"),
    ("show-author", "author"),
    ("show-date", "date"),
    ("show-file-size", "file-size"),
    ("show-filename", "file-name"),
    ("show-id", "id"),
    ("show-line-numbers", "line-number"),
    ("show-refs", "commit-title"),
    ("show-rev-graph", "commit-title"),
    ("title-overflow", "commit-title and text"),
];

pub(super) const COLOR_ALIASES: &[(&str, &str)] = &[
    ("acked", "'    Acked-by'"),
    ("diff-copy-from", "'copy from '"),
    ("diff-copy-to", "'copy to '"),
    ("diff-deleted-file-mode", "'deleted file mode '"),
    ("diff-dissimilarity", "'dissimilarity '"),
    ("diff-rename-from", "'rename from '"),
    ("diff-rename-to", "'rename to '"),
    ("diff-tree", "'diff-tree '"),
    ("filename", "file"),
    ("help-keymap", "help.section"),
    ("main-revgraph", ""),
    ("pp-adate", "'AuthorDate: '"),
    ("pp-author", "'Author: '"),
    ("pp-cdate", "'CommitDate: '"),
    ("pp-commit", "'Commit: '"),
    ("pp-date", "'Date: '"),
    ("reviewed", "'    Reviewed-by'"),
    ("signoff", "'    Signed-off-by'"),
    ("stat-head", "status.header"),
    ("stat-section", "status.section"),
    ("tested", "'    Tested-by'"),
    ("tree-dir", "tree.directory"),
    ("tree-file", "tree.file"),
    ("tree-head", "tree.header"),
];

pub(super) const BIND_ALIASES: &[(&str, &str)] = &[
    ("diff-context-down", "diff-context"),
    ("diff-context-up", "diff-context"),
    ("stage-next", ":/^@@"),
    ("status-untracked-dirs", "status-show-untracked-dirs"),
    ("toggle-author", "author"),
    ("toggle-changes", "show-changes"),
    ("toggle-commit-order", "show-commit-order"),
    ("toggle-date", "date"),
    ("toggle-files", "file-filter"),
    ("toggle-file-filter", "file-filter"),
    ("toggle-rev-filter", "rev-filter"),
    ("toggle-file-size", "file-size"),
    ("toggle-filename", "filename"),
    ("toggle-graphic", "show-graphic"),
    ("toggle-id", "id"),
    ("toggle-ignore-space", "show-ignore-space"),
    ("toggle-lineno", "line-number"),
    ("toggle-refs", "commit-title-refs"),
    ("toggle-rev-graph", "commit-title-graph"),
    ("toggle-show-changes", "show-changes"),
    ("toggle-sort-field", "sort-field"),
    ("toggle-sort-order", "sort-order"),
    ("toggle-title-overflow", "commit-title-overflow"),
    ("toggle-untracked-dirs", "status-show-untracked-dirs"),
    ("toggle-vertical-split", "show-vertical-split"),
];

pub(crate) const VIEWS: &[&str] = &[
    "main", "diff", "log", "reflog", "tree", "blob", "blame", "refs", "status", "stage", "stash",
    "grep", "pager", "help",
];

pub(crate) const REQUEST_GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "View manipulation",
        &[
            ("enter", "Enter and open selected line"),
            ("back", "Go back to the previous view state"),
            ("next", "Move to next"),
            ("previous", "Move to previous"),
            ("parent", "Move to parent"),
            ("view-next", "Move focus to the next view"),
            ("refresh", "Reload and refresh view"),
            ("maximize", "Maximize the current view"),
            ("view-close", "Close the current view"),
            (
                "view-close-no-quit",
                "Close the current view without quitting",
            ),
            ("quit", "Close all views and quit"),
        ],
    ),
    (
        "View-specific actions",
        &[
            ("status-update", "Stage/unstage chunk or file changes"),
            ("status-revert", "Revert chunk or file changes"),
            ("status-merge", "Merge file using external tool"),
            ("stage-update-line", "Stage/unstage single line"),
            ("stage-update-part", "Stage/unstage part of a chunk"),
            ("stage-split-chunk", "Split current diff chunk"),
        ],
    ),
    (
        "Cursor navigation",
        &[
            ("move-up", "Move cursor one line up"),
            ("move-down", "Move cursor one line down"),
            ("move-page-up", "Move cursor one page up"),
            ("move-page-down", "Move cursor one page down"),
            ("move-half-page-up", "Move cursor half a page up"),
            ("move-half-page-down", "Move cursor half a page down"),
            ("move-first-line", "Move cursor to first line"),
            ("move-last-line", "Move cursor to last line"),
            ("move-next-merge", "Move cursor to next merge commit"),
            ("move-prev-merge", "Move cursor to previous merge commit"),
        ],
    ),
    (
        "Scrolling",
        &[
            ("scroll-line-up", "Scroll one line up"),
            ("scroll-line-down", "Scroll one line down"),
            ("scroll-page-up", "Scroll one page up"),
            ("scroll-page-down", "Scroll one page down"),
            ("scroll-half-page-up", "Scroll half a page up"),
            ("scroll-half-page-down", "Scroll half a page down"),
            ("scroll-first-col", "Scroll to the first line columns"),
            ("scroll-left", "Scroll two columns left"),
            ("scroll-right", "Scroll two columns right"),
        ],
    ),
    (
        "Searching",
        &[
            ("search", "Search the view"),
            ("search-back", "Search backwards in the view"),
            ("find-next", "Find next search match"),
            ("find-prev", "Find previous search match"),
        ],
    ),
    (
        "Misc",
        &[
            ("edit", "Open in editor"),
            ("prompt", "Open the prompt"),
            ("options", "Open the options menu"),
            ("screen-redraw", "Redraw the screen"),
            ("stop-loading", "Stop all loading views"),
            ("show-version", "Show version information"),
        ],
    ),
];

pub(crate) const TOGGLE_MENU: &[(&str, &str, &str)] = &[
    (".", "line numbers", "line-number"),
    ("D", "dates", "date"),
    ("A", "author", "author"),
    ("T", "committer", "committer"),
    ("~", "graphics", "line-graphics"),
    ("g", "revision graph", "commit-title-graph"),
    ("#", "file names", "file-name"),
    ("*", "file sizes", "file-size"),
    ("W", "space changes", "ignore-space"),
    ("l", "commit order", "commit-order"),
    ("F", "reference display", "commit-title-refs"),
    ("C", "local change display", "show-changes"),
    ("X", "commit ID display", "id"),
    ("%", "file filtering", "file-filter"),
    ("^", "revision filtering", "rev-filter"),
    (
        "$",
        "commit title overflow display",
        "commit-title-overflow",
    ),
    (
        "d",
        "untracked directory info",
        "status-show-untracked-dirs",
    ),
    ("|", "view split", "vertical-split"),
];
