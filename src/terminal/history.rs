// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    config::Config,
    graph::{Graph, Mode},
};
use ratatui::{style::Style, text::Span};
use std::{borrow::Cow, ffi::OsString, os::unix::ffi::OsStrExt, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Auto,
    Default,
    Topo,
    Date,
    AuthorDate,
    Reverse,
}

impl Order {
    fn flag(self) -> Option<&'static str> {
        match self {
            Self::Auto | Self::Default => None,
            Self::Topo => Some("--topo-order"),
            Self::Date => Some("--date-order"),
            Self::AuthorDate => Some("--author-date-order"),
            Self::Reverse => Some("--reverse"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct HistoryOptions {
    pub graph: Mode,
    pub ascii: bool,
    pub mailmap: bool,
    pub order: Order,
    date: bool,
    author_date: bool,
    author: bool,
    id: bool,
    refs: bool,
    utf8: bool,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self {
            graph: Mode::V2,
            ascii: false,
            mailmap: true,
            order: Order::Auto,
            date: true,
            author_date: false,
            author: true,
            id: false,
            refs: true,
            utf8: false,
        }
    }
}

impl HistoryOptions {
    pub(super) fn from_config(config: &Config) -> Self {
        let value = |name: &[u8]| config.value(name);
        let mut options = Self::default();
        options.ascii = value(b"line-graphics") == Some(b"ascii");
        options.utf8 = match value(b"line-graphics") {
            Some(b"utf-8" | b"utf8") => true,
            Some(b"auto") => ["LC_ALL", "LC_CTYPE", "LANG"]
                .into_iter()
                .find_map(|key| std::env::var_os(key).filter(|locale| !locale.is_empty()))
                .is_some_and(|locale| {
                    let locale = locale.to_string_lossy();
                    locale.contains("UTF") || locale.contains("utf")
                }),
            _ => false,
        };
        let column_value = |column: &[u8]| {
            config.values(b"main-view").iter().find_map(|word| {
                let mut parts = word.splitn(2, |&byte| byte == b':');
                let name = parts.next().unwrap();
                let settings = parts.next().unwrap_or_default();
                (name == column).then_some(settings)
            })
        };
        let column_option = |column, name: &[u8]| {
            column_value(column)?
                .split(|&byte| byte == b',')
                .find_map(|option| option.strip_prefix(name))
        };
        let column_display = |column| column_value(column)?.split(|&b| b == b',').next();
        let disabled =
            |option: Option<&[u8]>| matches!(option, Some(b"no" | b"false" | b"off" | b"0"));
        options.date = !disabled(column_display(b"date"));
        options.author_date = matches!(
            value(b"main-view-date-use-author").or_else(|| column_option(b"date", b"use-author=")),
            Some(b"yes" | b"true" | b"1")
        );
        options.author = !disabled(column_display(b"author"));
        options.id = matches!(column_display(b"id"), Some(b"" | b"yes" | b"true"));
        options.refs = !disabled(
            value(b"main-view-commit-title-refs")
                .or_else(|| column_option(b"commit-title", b"refs=")),
        );
        options.mailmap = !matches!(value(b"mailmap"), Some(b"no" | b"false" | b"off" | b"0"));
        options.order = match value(b"commit-order") {
            Some(b"default") => Order::Default,
            Some(b"topo") => Order::Topo,
            Some(b"date") => Order::Date,
            Some(b"author-date") => Order::AuthorDate,
            Some(b"reverse") => Order::Reverse,
            _ => Order::Auto,
        };
        if let Some(graph) = value(b"main-view-commit-title-graph").or_else(|| {
            config
                .values(b"main-view")
                .iter()
                .find_map(|column| column.strip_prefix(b"commit-title:"))?
                .split(|&byte| byte == b',')
                .find_map(|option| {
                    option
                        .strip_prefix(b"graph=")
                        .or_else(|| (option == b"graph").then_some(b"v2"))
                })
        }) {
            options.graph = match graph {
                b"v1" => Mode::V1,
                b"no" | b"false" | b"off" | b"0" => Mode::Off,
                _ => Mode::V2,
            };
        }
        options
    }
}

pub(super) struct History {
    options: HistoryOptions,
    graph: Graph,
    author_columns: Vec<(usize, usize)>,
    author_width: usize,
}

impl History {
    pub(super) fn command(
        options: HistoryOptions,
        args: &[OsString],
        forward: bool,
    ) -> (Self, Vec<OsString>) {
        let (options, mut command, mut revisions, paths) = start(options, args, true);
        let author = if options.mailmap { "%aN" } else { "%an" };
        let date = if options.author_date { "%ai" } else { "%ci" };
        let refs = if options.refs { "%D" } else { "" };
        // stdin revisions use Git's own line protocol on the inherited pipe.
        if forward && !revisions.iter().any(|arg| arg == "--stdin") {
            revisions.push("--stdin".into());
        }
        // --parents makes Git rewrite parents when a pathspec simplifies history.
        command.push("--parents".into());
        if options.refs {
            command.push("--decorate=full".into());
        }
        command
            .push(format!("--format=%H%x00%P%x00%m%x00{date}%x00{author}%x00{refs}%x00%s").into());
        command.append(&mut revisions);
        command.extend_from_slice(paths);
        (
            Self {
                graph: Graph::new(options.graph),
                options,
                author_columns: Vec::new(),
                author_width: 0,
            },
            command,
        )
    }

    pub(super) fn row(&mut self, line: &[u8]) -> Option<(Arc<str>, String)> {
        let mut fields = line.splitn(7, |&byte| byte == 0);
        let oid = oid(fields.next()?)?;
        let parents = fields.next()?;
        let mark = fields.next()?;
        let date = String::from_utf8_lossy(fields.next()?);
        let author = String::from_utf8_lossy(fields.next()?);
        let refs = String::from_utf8_lossy(fields.next()?);
        let subject = String::from_utf8_lossy(fields.next()?);
        let mut text =
            String::with_capacity(date.len() + author.len() + refs.len() + subject.len() + 8);
        if self.options.id {
            text.push_str(&oid[..7]);
            text.push(' ');
        }
        if self.options.date {
            // Git's ISO form carries the original offset. Tig's default column omits seconds.
            if let (Some(minutes), Some(zone)) = (date.get(..16), date.get(19..)) {
                text.push_str(minutes);
                text.push_str(zone);
                text.push(' ');
            }
        }
        if self.options.author {
            text.push_str(&author);
            let width = Span::raw(author.as_ref()).width();
            self.author_width = self.author_width.max(width);
            self.author_columns.push((text.len(), width));
            text.push(' ');
        }
        if self.options.graph != Mode::Off {
            let parents: Vec<_> = parents
                .split(|&byte| byte == b' ')
                .filter(|p| !p.is_empty())
                .collect();
            let graph =
                self.graph
                    .render(oid.as_bytes(), &parents, mark == b"-", self.options.ascii);
            if !self.options.ascii && !self.options.utf8 {
                text.extend(graph.chars().map(|ch| match ch {
                    '∙' | '◯' => 'o',
                    '◎' => 'I',
                    '●' => 'M',
                    '╭' => '┌',
                    '╮' => '┐',
                    '╯' => '┘',
                    _ => ch,
                }));
            } else {
                text.push_str(&graph);
            }
            text.push(' ');
        }
        if self.options.refs {
            for reference in refs.split(", ") {
                let reference = reference.strip_prefix("HEAD -> ").unwrap_or(reference);
                let (name, delimiters) = if let Some(branch) = reference.strip_prefix("refs/heads/")
                {
                    (branch, ('[', ']'))
                } else if let Some(remote) = reference.strip_prefix("refs/remotes/") {
                    (remote, ('{', '}'))
                } else if let Some(tag) = reference.strip_prefix("tag: refs/tags/") {
                    (tag, ('<', '>'))
                } else if reference == "HEAD" {
                    (reference, ('[', ']'))
                } else {
                    continue;
                };
                text.push(delimiters.0);
                text.push_str(name);
                text.push(delimiters.1);
                text.push(' ');
            }
        }
        text.push_str(&subject);
        Some((oid, text))
    }

    pub(super) fn display<'a>(&self, index: usize, text: &'a str) -> Cow<'a, str> {
        if let Some(&(end, width)) = self.author_columns.get(index)
            && width < self.author_width
        {
            let (prefix, suffix) = text.split_at(end);
            let padding = self.author_width - width;
            Cow::Owned(format!("{prefix}{:padding$}{suffix}", ""))
        } else {
            Cow::Borrowed(text)
        }
    }
}

pub(super) fn truncate(text: &str, width: usize) -> String {
    let span = Span::raw(text);
    let mut remaining = width;
    span.styled_graphemes(Style::default())
        .map_while(|grapheme| {
            remaining = remaining.checked_sub(Span::raw(grapheme.symbol).width())?;
            Some(grapheme.symbol)
        })
        .collect()
}

pub(super) fn log_command(options: HistoryOptions, args: &[OsString]) -> Vec<OsString> {
    let (_, mut command, revisions, paths) = start(options, args, false);
    command.extend(revisions);
    command.extend_from_slice(paths);
    command
}

fn start<'a>(
    mut options: HistoryOptions,
    args: &'a [OsString],
    main: bool,
) -> (HistoryOptions, Vec<OsString>, Vec<OsString>, &'a [OsString]) {
    let separator = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let mut revisions = Vec::new();
    for arg in &args[..separator] {
        match arg.as_bytes() {
            b"--topo-order" => options.order = Order::Topo,
            b"--date-order" => options.order = Order::Date,
            b"--author-date-order" => options.order = Order::AuthorDate,
            b"--reverse" => options.order = Order::Reverse,
            b"--graph" if main => options.graph = Mode::V2,
            b"--no-graph" if main => options.graph = Mode::Off,
            b"--use-mailmap" | b"--mailmap" => options.mailmap = true,
            b"--no-use-mailmap" | b"--no-mailmap" => options.mailmap = false,
            b"--follow" if main => {
                options.graph = Mode::Off;
                revisions.push(arg.clone());
            }
            b"--pretty" | b"--format" if main => {}
            arg if main && (arg.starts_with(b"--pretty=") || arg.starts_with(b"--format=")) => {}
            b"--color" | b"--no-color" => {}
            arg if arg.starts_with(b"--color=") => {}
            _ => revisions.push(arg.clone()),
        }
    }
    if options.order == Order::Reverse {
        options.graph = Mode::Off;
    }
    let mut command = vec!["log".into(), "--no-color".into()];
    if let Some(order) = options.order.flag() {
        command.push(order.into());
    } else if main && options.order == Order::Auto && options.graph != Mode::Off {
        command.push("--topo-order".into());
    }
    command.push(
        if options.mailmap {
            "--use-mailmap"
        } else {
            "--no-use-mailmap"
        }
        .into(),
    );
    (options, command, revisions, &args[separator..])
}

pub(super) fn commit_in_log(line: &[u8]) -> Option<Arc<str>> {
    let offset = line.iter().position(|byte| !b" |*/\\_o".contains(byte))?;
    if offset != 0
        && (line.starts_with(b"    ")
            || !line[..offset]
                .iter()
                .any(|byte| matches!(byte, b'*' | b'o')))
    {
        return None;
    }
    let header = line[offset..].strip_prefix(b"commit ")?;
    let name = header.split(u8::is_ascii_whitespace).next()?;
    oid(name.strip_prefix(b"-").unwrap_or(name))
}

fn oid(bytes: &[u8]) -> Option<Arc<str>> {
    if matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit) {
        Some(Arc::from(std::str::from_utf8(bytes).ok()?))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_options_keep_git_paths_and_override_default_order() {
        let mut config = Config::default();
        let mut setting = ["set", "main-view", "=", "date", "commit-title:yes,graph=v1"]
            .map(|arg| arg.as_bytes().to_vec());
        assert!(config.set(&mut setting));
        let options = HistoryOptions::from_config(&config);
        assert_eq!(options.graph, Mode::V1);
        let path = OsString::from("--date-order");
        let (history, args) = History::command(
            options,
            &["--reverse".into(), "--".into(), path.clone()],
            false,
        );
        assert_eq!(history.options.graph, Mode::Off);
        assert!(args.iter().any(|arg| arg == "--reverse"));
        assert_eq!(&args[args.len() - 2..], ["--".into(), path]);
    }

    #[test]
    fn history_columns_keep_ref_names_dates_and_display_widths() {
        let (mut history, _) = History::command(HistoryOptions::default(), &[], false);
        let oid = "a".repeat(40);
        let fields = |author: &str, refs: &str| {
            format!("{oid}\0{oid}\0>\02010-04-07 05:37:40 -0500\0{author}\0{refs}\0Subject")
        };
        let (_, first) = history
            .row(
                fields(
                    "作者",
                    "HEAD -> refs/heads/master, refs/remotes/origin/HEAD, tag: refs/tags/v1.0",
                )
                .as_bytes(),
            )
            .unwrap();
        history.row(fields("Author", "").as_bytes()).unwrap();
        assert_eq!(
            history.display(0, &first),
            "2010-04-07 05:37 -0500 作者   o [master] {origin/HEAD} <v1.0> Subject"
        );
        assert_eq!(truncate("作者 a", 4), "作者");
    }

    #[test]
    fn log_header_reads_graph_commits_and_ignores_indented_messages() {
        let oid = "a".repeat(40);
        let line = format!("| * commit {oid} (HEAD)");
        assert_eq!(
            commit_in_log(line.as_bytes()).as_deref(),
            Some(oid.as_str())
        );
        let boundary = format!("o | commit {oid}");
        assert_eq!(
            commit_in_log(boundary.as_bytes()).as_deref(),
            Some(oid.as_str())
        );
        let message = format!("    * commit {oid}");
        assert_eq!(commit_in_log(message.as_bytes()), None);
    }
}
