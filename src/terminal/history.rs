// SPDX-License-Identifier: GPL-3.0-or-later
mod columns;

use super::cells;
use crate::platform::OsStrExt;
use crate::{
    config::Config,
    graph::{Graph, Mode},
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    sync::Arc,
};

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
    committer: Box<[u8]>,
    id: bool,
    pub(super) refs: bool,
    utf8: bool,
    first_parent: bool,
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
            committer: b"no".as_slice().into(),
            id: false,
            refs: true,
            utf8: false,
            first_parent: false,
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
        options.author = column(b"author", b"display").unwrap_or(b"full").into();
        options.committer = column(b"committer", b"display").unwrap_or(b"no").into();
        options.id = matches!(
            column(b"id", b"display"),
            Some(b"" | b"yes" | b"true" | b"1")
        );
        let default_layout = config.values(b"main-view").is_empty();
        options.refs =
            column(b"commit-title", b"refs").map_or(default_layout, |value| !disabled(Some(value)));
        if !default_layout && column(b"commit-title", b"graph").is_none() {
            options.graph = Mode::Off;
        }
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
    merges: Vec<bool>,
    pub(super) tagged: std::collections::HashSet<Arc<str>>,
    pub(super) selected_branches: HashMap<Arc<str>, OsString>,
    local_widths: [usize; 3],
    widths: [usize; 3],
    pub(super) decorations: HashMap<Arc<str>, String>,
    pub(super) tags_loaded: bool,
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
        self.merges.splice(index..index, synthetic.merges);
        self.local_widths = synthetic.widths;
        rows
    }

    pub(super) fn merge_at(&self, index: usize) -> bool {
        self.options.graph == Mode::Off || self.merges.get(index) == Some(&true)
    }

    fn graph_column(&self, index: usize) -> usize {
        self.columns[index].1
    }

    pub(super) fn remove_local(&mut self, index: usize, count: usize) {
        self.columns.drain(index..index + count);
        self.merges.drain(index..index + count);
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
        Self {
            graph: Graph::new(options.graph),
            options,
            columns: Vec::new(),
            merges: Vec::new(),
            tagged: Default::default(),
            selected_branches: HashMap::new(),
            local_widths: [0; 3],
            widths: [0; 3],
            decorations: HashMap::new(),
            tags_loaded: false,
        }
    }

    pub(super) fn row(&mut self, line: &[u8]) -> Option<(Arc<str>, String)> {
        let mut fields = line.splitn(9, |&byte| byte == 0);
        let name = fields.next()?;
        let oid = oid(name).or_else(|| {
            let short = std::str::from_utf8(name).ok()?;
            ((4..40).contains(&short.len()) && short.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| Arc::from(short))
        })?;
        let parents = fields.next()?;
        let mark = fields.next()?;
        let date = String::from_utf8_lossy(fields.next()?);
        let author = String::from_utf8_lossy(fields.next()?);
        let email = String::from_utf8_lossy(fields.next()?);
        let committer = String::from_utf8_lossy(fields.next()?);
        let committer_email = String::from_utf8_lossy(fields.next()?);
        let subject = String::from_utf8_lossy(fields.next()?);
        let mut text = String::with_capacity(date.len() + author.len() + subject.len() + 8);
        let disabled = |mode: &[u8]| matches!(mode, b"no" | b"false" | b"off" | b"0");
        let mut positions = [(0, 0); 3];
        if self.options.id {
            text.push_str(&oid[..oid.len().min(7)]);
            text.push(' ');
        }
        if !disabled(&self.options.date) {
            let date = columns::date(
                &self.options.date,
                self.options.date_local,
                &self.options.date_format,
                &date,
            );
            let start = text.len();
            text.push_str(&date);
            positions[0] = (start, text.len());
            text.push(' ');
            self.widths[0] = self.widths[0].max(cells::width(&date));
        }
        for (column, mode, name, email) in [
            (1, &self.options.author, &author, &email),
            (2, &self.options.committer, &committer, &committer_email),
        ] {
            if !disabled(mode) {
                let name = columns::author(mode, name, email);
                let start = text.len();
                text.push_str(&name);
                positions[column] = (start, text.len());
                text.push(' ');
                self.widths[column] = self.widths[column].max(cells::width(&name));
            }
        }
        self.columns.push((positions, text.len()));
        self.merges
            .push(!self.options.first_parent && parents.contains(&b' '));
        if self.options.graph != Mode::Off {
            let parents: Vec<_> = parents
                .split(|&byte| byte == b' ')
                .filter(|p| !p.is_empty())
                .take(if self.options.first_parent {
                    1
                } else {
                    usize::MAX
                })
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

    pub(super) fn display(
        &self,
        row: usize,
        text: &str,
        column: &cells::Column,
        output: &mut String,
        delimiter: &str,
        (viewport, numbered): (usize, bool),
    ) {
        let Some((positions, title)) = self.columns.get(row) else {
            return;
        };
        let index = match column.name.as_slice() {
            b"date" => 0,
            b"author" => 1,
            b"committer" => 2,
            b"commit-title" => {
                output.push_str(&text[*title..]);
                return;
            }
            _ => return,
        };
        let (start, end) = positions[index];
        let value = &text[start..end];
        let width = self.widths[index].max(self.local_widths[index]);
        let available = viewport.saturating_sub(cells::width(output) + 1);
        if index == 0 {
            cells::field(
                output,
                value,
                column.resolve(width).min(available),
                matches!(
                    self.options.date.as_ref(),
                    b"relative" | b"relative-compact"
                ),
                "",
            );
        } else {
            let mode = if index == 1 {
                &self.options.author
            } else {
                &self.options.committer
            };
            if matches!(mode.as_ref(), b"email" | b"email-user") {
                cells::field(
                    output,
                    value,
                    column.resolve(width).min(available),
                    false,
                    delimiter,
                );
            } else {
                cells::author_fit(value, column, width, output, delimiter, available, numbered);
            }
        }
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
            crate::platform::gmtime(&now, &mut local)
        } else {
            crate::platform::localtime(&now, &mut local)
        };
        if !tm.is_null() {
            let len = crate::platform::strftime(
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
            b"--merge" if main => {
                revisions.push(arg.clone());
                revisions.push("--boundary".into());
            }
            b"--first-parent" if main => {
                options.first_parent = true;
                revisions.push(arg.clone());
            }
            b"--follow" | b"--no-merges" if main => {
                options.graph = Mode::Off;
                revisions.push(arg.clone());
            }
            arg if main
                && (arg.starts_with(b"--author=")
                    || arg.starts_with(b"--grep=")
                    || matches!(arg, b"-G" | b"-S" | b"-L")) =>
            {
                options.graph = Mode::Off;
                revisions.push(OsStr::from_bytes(arg).to_os_string());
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
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;

    #[cfg(unix)]
    #[test]
    fn implicit_paths_match_original_bytes() {
        let input = [
            "HEAD".into(),
            OsString::from_vec(b"one\nfile".to_vec()),
            "two".into(),
        ];
        assert_eq!(
            crate::git::path_suffix(&input, b"one\nfile\ntwo\n"),
            Some(1)
        );
        assert_eq!(crate::git::path_suffix(&input, b""), None);
        assert_eq!(crate::git::path_suffix(&input, b"file\ntwo\n"), None);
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
        let mut rendered = String::new();
        for column in cells::columns(
            &Config::default(),
            b"main-view",
            100,
            &[b"date", b"author", b"commit-title"],
        ) {
            history.display(0, &first, &column, &mut rendered, "~", (100, false));
        }
        assert_eq!(
            rendered,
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
        if let Some(record) = line
            .strip_prefix(b"commit ")
            .filter(|record| record.contains(&0))
        {
            let mut fields = record.splitn(4, |&byte| byte == 0);
            let mut header = fields.next()?.split(|byte| byte.is_ascii_whitespace());
            let marker = header.next()?;
            let name = if matches!(marker, b">" | b"<" | b"-") {
                header.next()?
            } else {
                marker
            };
            let oid = std::str::from_utf8(name).ok()?.to_owned();
            let record = RawCommit {
                oid,
                author: fields.next()?.into(),
                committer: fields.next()?.into(),
                subject: fields.next()?.into(),
            };
            let row = record.row(history)?;
            self.records.push(record);
            return Some(row);
        }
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
