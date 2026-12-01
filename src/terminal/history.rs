// SPDX-License-Identifier: GPL-3.0-or-later
mod columns;

use super::cells;
use crate::{
    config::Config,
    graph::{Graph, Mode},
};
use std::{borrow::Cow, collections::HashMap, ffi::OsString, os::unix::ffi::OsStrExt, sync::Arc};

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

#[derive(Clone)]
pub(super) struct HistoryOptions {
    pub graph: Mode,
    pub ascii: bool,
    pub mailmap: bool,
    pub order: Order,
    date: Box<[u8]>,
    date_local: bool,
    date_format: String,
    author_date: bool,
    author: Box<[u8]>,
    author_width: usize,
    committer: Box<[u8]>,
    committer_width: usize,
    id: bool,
    pub(super) refs: bool,
    utf8: bool,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self {
            graph: Mode::V2,
            ascii: false,
            mailmap: true,
            order: Order::Auto,
            date: b"default".as_slice().into(),
            date_local: false,
            date_format: String::new(),
            author_date: false,
            author: b"full".as_slice().into(),
            author_width: 0,
            committer: b"no".as_slice().into(),
            committer_width: 0,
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
        let column = |name, property| config.column(b"main-view", name, property);
        let disabled =
            |option: Option<&[u8]>| matches!(option, Some(b"no" | b"false" | b"off" | b"0"));
        options.date = column(b"date", b"display").unwrap_or(b"default").into();
        options.date_local = matches!(column(b"date", b"local"), Some(b"yes" | b"true" | b"1"));
        options.date_format =
            String::from_utf8_lossy(column(b"date", b"format").unwrap_or_default()).into_owned();
        options.author_date = matches!(
            column(b"date", b"use-author"),
            Some(b"yes" | b"true" | b"1")
        );
        let width = |name| {
            column(name, b"width")
                .and_then(|n| std::str::from_utf8(n).ok()?.parse::<usize>().ok())
                .unwrap_or(0)
                .min(1024)
        };
        options.author = column(b"author", b"display").unwrap_or(b"full").into();
        options.author_width = width(b"author");
        options.committer = column(b"committer", b"display").unwrap_or(b"no").into();
        options.committer_width = width(b"committer");
        options.id = matches!(
            column(b"id", b"display"),
            Some(b"" | b"yes" | b"true" | b"1")
        );
        options.refs = !disabled(column(b"commit-title", b"refs"));
        options.mailmap = !matches!(value(b"mailmap"), Some(b"no" | b"false" | b"off" | b"0"));
        options.order = match value(b"commit-order") {
            Some(b"default") => Order::Default,
            Some(b"topo") => Order::Topo,
            Some(b"date") => Order::Date,
            Some(b"author-date") => Order::AuthorDate,
            Some(b"reverse") => Order::Reverse,
            _ => Order::Auto,
        };
        if let Some(graph) = column(b"commit-title", b"graph") {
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
    columns: Vec<([(usize, usize); 3], usize)>,
    local_widths: [usize; 3],
    widths: [usize; 3],
    pub(super) decorations: HashMap<Arc<str>, String>,
}

impl History {
    pub(super) fn insert_local<'a>(
        &mut self,
        index: usize,
        anchor: Option<(&str, &str)>,
        titles: impl ExactSizeIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut synthetic = Self::new(self.options.clone());
        let hash_len = anchor.map_or(40, |(oid, _)| oid.len());
        let left_lanes = if self.options.graph == Mode::Off {
            ""
        } else {
            anchor
                .and_then(|(_, text)| text.get(self.graph_column(index)..))
                .and_then(|graph| {
                    graph
                        .find(['*', 'o', 'I', 'M', '◯', '∙', '◎', '●'])
                        .map(|at| &graph[..at])
                })
                .unwrap_or("")
        };
        let date = local_change_date();
        let mut rows = Vec::new();
        let count = titles.len();
        for (i, title) in titles.enumerate() {
            let remaining = count - i - 1;
            let oid = format!("{remaining:0>hash_len$}");
            let parent = if remaining == 0 {
                anchor.map_or_else(|| "f".repeat(hash_len), |(oid, _)| oid.to_owned())
            } else {
                format!("{:0>hash_len$}", remaining - 1)
            };
            let line = format!(
                "{oid}\0{parent}\0>\0{date}\0Not Committed Yet\0\0Not Committed Yet\0\0{title}"
            );
            let (_, mut text) = synthetic.row(line.as_bytes()).unwrap();
            if self.options.id {
                text.replace_range(..7, "0000000");
            }
            if !left_lanes.is_empty() {
                text.insert_str(synthetic.graph_column(i), left_lanes);
            }
            rows.push(text);
        }
        self.columns.splice(index..index, synthetic.columns);
        self.local_widths = synthetic.widths;
        rows
    }

    fn graph_column(&self, index: usize) -> usize {
        self.columns[index].1
    }

    pub(super) fn remove_local(&mut self, index: usize, count: usize) {
        self.columns.drain(index..index + count);
        self.local_widths = [0; 3];
    }

    pub(super) fn command(
        options: HistoryOptions,
        args: &[OsString],
        forward: bool,
    ) -> (Self, Vec<OsString>) {
        let (options, mut command, mut revisions, paths) = start(options, args, true);
        let needs_email = |mode: &[u8]| matches!(mode, b"email" | b"email-user");
        let needs_name = |mode: &[u8]| {
            !matches!(
                mode,
                b"no" | b"false" | b"off" | b"0" | b"email" | b"email-user"
            )
        };
        let author = if !needs_name(&options.author) {
            ""
        } else if options.mailmap {
            "%aN"
        } else {
            "%an"
        };
        let email = if !needs_email(&options.author) {
            ""
        } else if options.mailmap {
            "%aE"
        } else {
            "%ae"
        };
        let committer = if !needs_name(&options.committer) {
            ""
        } else if options.mailmap {
            "%cN"
        } else {
            "%cn"
        };
        let committer_email = if !needs_email(&options.committer) {
            ""
        } else if options.mailmap {
            "%cE"
        } else {
            "%ce"
        };
        let needs_epoch = options.date_local
            || matches!(
                options.date.as_ref(),
                b"custom" | b"relative" | b"relative-compact"
            );
        let date = match (options.author_date, needs_epoch) {
            (true, true) => "%at %ai",
            (true, false) => "%ai",
            (false, true) => "%ct %ci",
            (false, false) => "%ci",
        };
        // stdin revisions use Git's own line protocol on the inherited pipe.
        if forward && !revisions.iter().any(|arg| arg == "--stdin") {
            revisions.push("--stdin".into());
        }
        // --parents makes Git rewrite parents when a pathspec simplifies history.
        command.push("--parents".into());
        command.push(format!("--format=%H%x00%P%x00%m%x00{date}%x00{author}%x00{email}%x00{committer}%x00{committer_email}%x00%s").into());
        command.append(&mut revisions);
        command.extend_from_slice(paths);
        (Self::new(options), command)
    }

    pub(super) fn ref_text(refs: &str) -> String {
        refs.split_ascii_whitespace().collect::<Vec<_>>().join(", ")
    }

    fn new(options: HistoryOptions) -> Self {
        let widths = [0, options.author_width, options.committer_width];
        Self {
            graph: Graph::new(options.graph),
            options,
            columns: Vec::new(),
            local_widths: [0; 3],
            widths,
            decorations: HashMap::new(),
        }
    }

    pub(super) fn row(&mut self, line: &[u8]) -> Option<(Arc<str>, String)> {
        let mut fields = line.splitn(9, |&byte| byte == 0);
        let oid = oid(fields.next()?)?;
        let parents = fields.next()?;
        let mark = fields.next()?;
        let date = String::from_utf8_lossy(fields.next()?);
        let author = String::from_utf8_lossy(fields.next()?);
        let email = String::from_utf8_lossy(fields.next()?);
        let committer = String::from_utf8_lossy(fields.next()?);
        let committer_email = String::from_utf8_lossy(fields.next()?);
        let subject = String::from_utf8_lossy(fields.next()?);
        let mut text = String::with_capacity(date.len() + author.len() + subject.len() + 8);
        if self.options.id {
            text.push_str(&oid[..7]);
            text.push(' ');
        }
        let disabled = |mode: &[u8]| matches!(mode, b"no" | b"false" | b"off" | b"0");
        let mut positions = [(0, 0); 3];
        if !disabled(&self.options.date) {
            let date = columns::date(
                &self.options.date,
                self.options.date_local,
                &self.options.date_format,
                &date,
            );
            let date_start = text.len();
            positions[0] = (
                if self.options.date.as_ref() == b"relative" {
                    date_start
                } else {
                    date_start + date.len()
                },
                cells::width(&date),
            );
            text.push_str(&date);
            text.push(' ');
        }
        for (column, mode, name, email, width) in [
            (
                1,
                &self.options.author,
                &author,
                &email,
                self.options.author_width,
            ),
            (
                2,
                &self.options.committer,
                &committer,
                &committer_email,
                self.options.committer_width,
            ),
        ] {
            if !disabled(mode) {
                let name = columns::author(mode, name, email);
                let name = if width > 0 {
                    cells::truncate(&name, width)
                } else {
                    &name
                };
                text.push_str(name);
                positions[column] = (text.len(), cells::width(name));
                text.push(' ');
            }
        }
        for (width, (_, measured)) in self.widths.iter_mut().zip(positions) {
            *width = (*width).max(measured);
        }
        self.columns.push((positions, text.len()));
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
        if self.options.refs
            && let Some(refs) = self.decorations.get(&oid)
        {
            text.push_str(refs);
        }
        text.push_str(&subject);
        Some((oid, text))
    }

    pub(super) fn display<'a>(&self, index: usize, text: &'a str) -> Cow<'a, str> {
        let Some((positions, _)) = self.columns.get(index) else {
            return Cow::Borrowed(text);
        };
        let mut result = String::new();
        let mut offset = 0;
        for (column, &(index, width)) in positions.iter().enumerate() {
            let padding = self.widths[column]
                .max(self.local_widths[column])
                .saturating_sub(width);
            if padding > 0 && index >= offset {
                result.push_str(&text[offset..index]);
                result.extend(std::iter::repeat_n(' ', padding));
                offset = index;
            }
        }
        if result.is_empty() {
            return Cow::Borrowed(text);
        }
        result.push_str(&text[offset..]);
        Cow::Owned(result)
    }
}

fn local_change_date() -> String {
    let mut output = [0; 32];
    // SAFETY: the timestamp, tm and output are valid storage for libc.
    unsafe {
        let fixed = std::env::var("TEST_TIME_NOW")
            .ok()
            .and_then(|value| value.parse::<libc::time_t>().ok());
        let now = fixed.unwrap_or_else(|| libc::time(std::ptr::null_mut()));
        let mut local = std::mem::zeroed();
        let tm = if fixed.is_some() {
            libc::gmtime_r(&now, &mut local)
        } else {
            libc::localtime_r(&now, &mut local)
        };
        if !tm.is_null() {
            let len = libc::strftime(
                output.as_mut_ptr().cast(),
                output.len(),
                c"%Y-%m-%d %H:%M:%S %z".as_ptr(),
                tm,
            );
            return format!("{now} {}", String::from_utf8_lossy(&output[..len]));
        }
    }
    String::new()
}

pub(super) fn log_command(options: HistoryOptions, args: &[OsString], width: u16) -> Vec<OsString> {
    let (_, mut command, revisions, paths) = start(options, args, false);
    command.push("--pretty=medium".into());
    command.extend(revisions.into_iter().map(|argument| {
        if argument == "--submodule" {
            "--submodule=log".into()
        } else if argument == "--stat" {
            format!("--stat={width}").into()
        } else {
            argument
        }
    }));
    command.extend_from_slice(paths);
    command
}

pub(super) fn implicit_path_start(
    context: &crate::git::Context,
    input: &[OsString],
) -> Option<usize> {
    let output = context
        .read_only_command(["rev-parse", "--no-revs", "--no-flags"])
        .args(input)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    path_suffix(input, &output.stdout)
}

fn path_suffix(input: &[OsString], mut output: &[u8]) -> Option<usize> {
    // Match Git output to the original operands, including embedded newlines.
    for (i, arg) in input.iter().enumerate().rev() {
        output = output.strip_suffix(b"\n")?.strip_suffix(arg.as_bytes())?;
        if output.is_empty() {
            return Some(i);
        }
    }
    None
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
    let mut no_walk = false;
    for arg in &args[..separator] {
        match arg.as_bytes() {
            b"--topo-order" => options.order = Order::Topo,
            b"--date-order" => options.order = Order::Date,
            b"--author-date-order" => options.order = Order::AuthorDate,
            b"--reverse" => options.order = Order::Reverse,
            b"--no-walk" | b"--no-walk=sorted" | b"--no-walk=unsorted" if main => {
                no_walk = true;
                revisions.push(arg.clone());
            }
            b"--do-walk" if main => {
                no_walk = false;
                revisions.push(arg.clone());
            }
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
    if no_walk || options.order == Order::Reverse {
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
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn implicit_paths_match_original_bytes() {
        let input = [
            "HEAD".into(),
            OsString::from_vec(b"one\nfile".to_vec()),
            "two".into(),
        ];
        assert_eq!(path_suffix(&input, b"one\nfile\ntwo\n"), Some(1));
        assert_eq!(path_suffix(&input, b""), None);
        assert_eq!(path_suffix(&input, b"file\ntwo\n"), None);
    }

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
        let fields = |author: &str| {
            let date = "2010-04-07 05:37:40 -0500";
            format!("{oid}\0{oid}\0>\0{date}\0{author}\0\0\0\0Subject")
        };
        history
            .decorations
            .insert(oid.as_str().into(), "[master] {origin/HEAD} <v1.0> ".into());
        let (_, first) = history.row(fields("作者").as_bytes()).unwrap();
        history.row(fields("Author").as_bytes()).unwrap();
        assert_eq!(
            history.display(0, &first),
            "2010-04-07 05:37 -0500 作者   o [master] {origin/HEAD} <v1.0> Subject"
        );
        assert_eq!(cells::truncate("作者 a", 4), "作者");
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

#[derive(Default)]
pub(super) struct RawHistory {
    records: Vec<RawCommit>,
    pending: Option<RawCommit>,
}

struct RawCommit {
    oid: String,
    author: Vec<u8>,
    committer: Vec<u8>,
    subject: Vec<u8>,
}

impl RawCommit {
    fn row(&self, history: &mut History) -> Option<(Arc<str>, String)> {
        fn ident(line: &[u8]) -> [&[u8]; 3] {
            let Some(end) = line.iter().rposition(|&byte| byte == b'>') else {
                return [b"", b"", b""];
            };
            let Some(start) = line[..end].iter().rposition(|&byte| byte == b'<') else {
                return [b"", b"", b""];
            };
            [
                line[..start].trim_ascii_end(),
                &line[start + 1..end],
                line[end + 1..].trim_ascii(),
            ]
        }
        let [author, email, author_date] = ident(&self.author);
        let [committer, committer_email, commit_date] = ident(&self.committer);
        let date = if history.options.author_date {
            author_date
        } else {
            commit_date
        };
        let record = [
            self.oid.as_bytes(),
            b"",
            b"",
            date,
            author,
            email,
            committer,
            committer_email,
            &self.subject,
        ]
        .join(&0);
        history.row(&record)
    }
}

impl RawHistory {
    pub(super) fn line(
        &mut self,
        line: &[u8],
        history: &mut History,
    ) -> Option<(Arc<str>, String)> {
        if let Some(oid) = super::diff::commit(line) {
            let previous = self.finish(history);
            self.pending = Some(RawCommit {
                oid: oid.into(),
                author: Vec::new(),
                committer: Vec::new(),
                subject: Vec::new(),
            });
            return previous;
        }
        let pending = self.pending.as_mut()?;
        if let Some(author) = line.strip_prefix(b"author ") {
            pending.author = author.into();
        } else if let Some(committer) = line.strip_prefix(b"committer ") {
            pending.committer = committer.into();
        } else if let Some(subject) = line
            .strip_prefix(b"    ")
            .filter(|subject| !subject.is_empty())
        {
            pending.subject = subject.into();
            return self.finish(history);
        }
        None
    }

    pub(super) fn finish(&mut self, history: &mut History) -> Option<(Arc<str>, String)> {
        let record = self.pending.take()?;
        let row = record.row(history);
        self.records.push(record);
        row
    }

    pub(super) fn layout(config: &Config) -> History {
        let mut options = HistoryOptions::from_config(config);
        options.graph = Mode::Off;
        History::new(options)
    }

    pub(super) fn rows(&self, history: &mut History) -> impl Iterator<Item = (Arc<str>, String)> {
        self.records.iter().filter_map(|record| record.row(history))
    }
}
