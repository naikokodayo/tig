// SPDX-License-Identifier: GPL-3.0-or-later
mod tree;
use super::*;
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
};

pub(super) struct LayoutState {
    panes: [Option<PaneState>; 2],
    focus: usize,
    zoom: bool,
    linked_oid: Option<String>,
    previous_detail: Option<PaneState>,
    status_parent: Option<StatusParent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    Submodule,
    File,
}

#[derive(Clone)]
struct Entry {
    path: OsString,
    rev: Option<String>,
    line: usize,
    parent: Option<(String, OsString)>,
    kind: Kind,
}

struct BlameLocation {
    source: Source,
    path: OsString,
    revision: Option<String>,
    line: usize,
    top: usize,
}

pub(super) struct View {
    entries: Vec<Option<Entry>>,
    revision: Option<String>,
    path: OsString,
    ancestors: Vec<BlameLocation>,
    tree_positions: Vec<usize>,
    tree_notes: Vec<Option<tree::Note>>,
    tree_numbers: Vec<usize>,
    tree_sort: usize,
    tree_reverse: bool,
    quote_high: bool,
    tree_loader: Option<tree::Notes>,
    tree_author_width: usize,
    tree_committer_width: usize,
    tree_name_width: usize,
    tree_size_width: usize,
    grep_width: usize,
    grep_digits: usize,
    title: String,
    grouped: bool,
    revisions: Vec<OsString>,
    root: OsString,
    options: Vec<OsString>,
    author_width: usize,
    blame_path_width: usize,
    blame_columns: Vec<Vec<u8>>,
    blame_column: usize,
    blame_separator: char,
    author_date: bool,
}

impl View {
    fn new(revision: Option<String>, path: OsString) -> Self {
        let title = match &revision {
            Some(revision) if !path.is_empty() => format!("{revision}:{}", path.to_string_lossy()),
            _ => path.to_string_lossy().into(),
        };
        Self {
            entries: Vec::new(),
            revision,
            path,
            ancestors: Vec::new(),
            tree_positions: Vec::new(),
            tree_notes: Vec::new(),
            tree_numbers: Vec::new(),
            tree_sort: 0,
            tree_reverse: false,
            quote_high: true,
            tree_loader: None,
            tree_author_width: 0,
            tree_committer_width: 0,
            tree_name_width: 0,
            tree_size_width: 0,
            grep_width: 0,
            grep_digits: 3,
            title,
            grouped: true,
            revisions: Vec::new(),
            root: OsString::new(),
            options: Vec::new(),
            author_width: 0,
            blame_path_width: 0,
            blame_columns: Vec::new(),
            blame_column: 0,
            blame_separator: '|',
            author_date: false,
        }
    }

    pub(super) fn initial(format: Format, args: &[OsString]) -> Option<Self> {
        match format {
            Format::Grep => Some(Self::new(None, OsString::new())),
            Format::Blame => {
                let (rev, path) = blame_target(args);
                let mut view = Self::new(rev.clone(), path);
                view.options = args
                    .iter()
                    .take(args.len().saturating_sub(1))
                    .take_while(|arg| *arg != "--")
                    .filter_map(|arg| {
                        let bytes = arg.as_bytes();
                        if bytes.starts_with(b"-") || bytes.starts_with(b"^") {
                            return Some(arg.clone());
                        }
                        let (start, _) =
                            bytes.split_at(bytes.windows(2).position(|pair| pair == b"..")?);
                        let mut limit = OsString::from("^");
                        limit.push(OsStr::from_bytes(start));
                        Some(limit)
                    })
                    .collect();
                Some(view)
            }
            _ => None,
        }
    }
}

fn blame_target(args: &[OsString]) -> (Option<String>, OsString) {
    let path = args.last().cloned().unwrap_or_default();
    let rev = args
        .iter()
        .take(args.len().saturating_sub(1))
        .take_while(|arg| *arg != "--")
        .find(|arg| !arg.as_bytes().starts_with(b"-") && !arg.as_bytes().starts_with(b"^"))
        .map(|arg| {
            let value = arg.to_string_lossy();
            value
                .split_once("..")
                .map_or(value.as_ref(), |(_, end)| end)
                .to_owned()
        });
    (rev, path)
}

pub(super) fn blame_source(config: &Config, args: &[OsString]) -> Source {
    let mut input: Vec<_> = config
        .values(b"blame-options")
        .iter()
        .cloned()
        .map(OsString::from_vec)
        .chain(args.iter().cloned())
        .collect();
    if !input.is_empty() && !input.iter().any(|arg| arg == "--") {
        input.insert(input.len() - 1, "--".into());
    }
    git_source(&["blame", "--line-porcelain"], input, false)
}

pub(super) fn grep_source(args: &[OsString]) -> Source {
    git_source(
        &["grep", "--no-color", "-I", "-n", "-z", "--full-name"],
        args.to_vec(),
        false,
    )
}

fn add(pane: &mut PaneState, text: String, entry: Option<Entry>) {
    pane.paths.as_mut().unwrap().entries.push(entry);
    pane.rows.push(Row { oid: None, text });
}

fn field<'a>(bytes: &mut &'a [u8], separator: u8) -> Option<&'a [u8]> {
    let at = bytes.iter().position(|&byte| byte == separator)?;
    let (head, tail) = bytes.split_at(at);
    *bytes = &tail[1..];
    Some(head)
}

fn number(bytes: &[u8]) -> Option<usize> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn grep_record<'a>(bytes: &mut &'a [u8]) -> Option<(&'a [u8], usize, &'a [u8])> {
    let name = field(bytes, 0)?;
    let line = number(field(bytes, 0)?)?;
    let text = field(bytes, b'\n').unwrap_or_else(|| std::mem::take(bytes));
    Some((name, line.saturating_sub(1), text))
}

impl PaneState {
    pub(super) fn path_reference(&self) -> Option<std::borrow::Cow<'_, str>> {
        let view = self.paths.as_ref()?;
        let Some(Some(entry)) = view
            .entries
            .get(self.position)
            .filter(|_| self.position < self.rows.len())
        else {
            return Some(view.title.as_str().into());
        };
        match self.format {
            Format::Tree if entry.path == ".." => Some("Open parent directory".into()),
            Format::Tree => entry.rev.as_deref().map(Into::into),
            Format::Grep => Some(
                self.rows[self.position]
                    .text
                    .split('\0')
                    .next()
                    .unwrap_or("")
                    .into(),
            ),
            Format::Blame => {
                let path = entry.path.to_string_lossy();
                match entry
                    .rev
                    .as_deref()
                    .filter(|oid| !oid.bytes().all(|b| b == b'0'))
                {
                    Some(oid) => Some(format!("{oid}:{path}").into()),
                    None => Some(path),
                }
            }
            _ => None,
        }
    }

    pub(super) fn display_path_row(&self, i: usize) -> String {
        let row = &self.rows[i].text;
        if self.format == Format::Tree {
            let mut fields = row.splitn(3, '\0');
            if let (Some(mode), Some(size), Some(name)) =
                (fields.next(), fields.next(), fields.next())
            {
                let view = self.paths.as_ref().unwrap();
                let note = view.tree_notes.get(i).and_then(Option::as_ref);
                let mut out = String::new();
                for column in &self.columns {
                    let (text, natural, right, marker) = match column.name.as_slice() {
                        b"id" => (
                            note.map_or("", |note| note.oid.as_str()),
                            self.id_width,
                            false,
                            "",
                        ),
                        b"mode" => (mode, 10, false, ""),
                        b"file-size" => (size, view.tree_size_width, true, ""),
                        b"date" => (note.map_or("", |note| note.date.as_str()), 22, false, ""),
                        b"author" | b"committer" => {
                            let name = note.map_or("", |note| {
                                if column.name == b"author" {
                                    note.author.as_str()
                                } else {
                                    note.committer.as_str()
                                }
                            });
                            cells::author(
                                &clean(name, self.tab_size),
                                column,
                                if column.name == b"author" {
                                    view.tree_author_width
                                } else {
                                    view.tree_committer_width
                                },
                                &mut out,
                                &self.truncation,
                            );
                            continue;
                        }
                        b"line-number" => {
                            self.path_line_number(
                                &mut out,
                                i + 1,
                                column.resolve(self.rows.len().to_string().len()),
                            );
                            continue;
                        }
                        b"file-name" => {
                            (name, view.tree_name_width, false, self.truncation.as_str())
                        }
                        _ => continue,
                    };
                    if column.name != b"file-size" || column.resolve(natural) > 0 {
                        cells::field(
                            &mut out,
                            &clean(text, self.tab_size),
                            column.resolve(natural),
                            right,
                            marker,
                        );
                    }
                }
                return out.trim_end().to_owned();
            }
        }
        if self.format == Format::Grep
            && let Some((file, text)) = row.split_once('\0')
        {
            let view = self.paths.as_ref().unwrap();
            let number = view.entries[i].as_ref().unwrap().line + 1;
            let mut out = String::new();
            for column in &self.columns {
                match column.name.as_slice() {
                    b"file-name" if !view.grouped => cells::field(
                        &mut out,
                        &clean(file, self.tab_size),
                        column.resolve(view.grep_width),
                        false,
                        &self.truncation,
                    ),
                    b"line-number" => {
                        self.path_line_number(&mut out, number, column.resolve(view.grep_digits))
                    }
                    b"text" => out.push_str(&clean(text, self.tab_size)),
                    _ => {}
                }
            }
            return out;
        }
        if self.format == Format::Blame {
            let mut fields = row.splitn(4, '\0');
            let view = self.paths.as_ref().unwrap();
            if let (Some(oid), Some(author), Some(date), Some(content)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            {
                let entry = view.entries[i].as_ref().unwrap();
                let mut out = String::new();
                for column in &view.blame_columns {
                    let mut fields = column.splitn(2, |&byte| byte == b':');
                    let name = fields.next().unwrap();
                    let value = fields
                        .next()
                        .unwrap_or_default()
                        .split(|&byte| byte == b',')
                        .next();
                    if value == Some(b"no") {
                        continue;
                    }
                    match name {
                        b"id" => out.push_str(&format!("{oid} ")),
                        b"file-name" if view.blame_path_width > 0 || value == Some(b"yes") => {
                            let path = entry.path.to_string_lossy();
                            let padding = view.blame_path_width.saturating_sub(cells::width(&path));
                            out.push_str(&format!("{path}{:padding$} ", ""));
                        }
                        b"author" => {
                            let padding = view.author_width.saturating_sub(cells::width(author));
                            out.push_str(&format!("{author}{:padding$} ", ""));
                        }
                        b"date" => out.push_str(&format!("{date} ")),
                        b"line-number" => {
                            let divider = view.blame_separator;
                            out.push_str(&format!("{:>3}{divider} ", i + 1));
                        }
                        b"text" => out.push_str(&clean(content, self.tab_size)),
                        _ => {}
                    }
                }
                let out = out.trim_end();
                return out[cells::truncate(out, view.blame_column).len()..].into();
            }
        }
        clean(row, self.tab_size)
    }

    pub(super) fn path_line_number(&self, out: &mut String, number: usize, width: usize) {
        use std::fmt::Write as _;
        let width = width.clamp(3, 9);
        let text = if number == 1 || number % self.number_interval.unwrap_or(5) == 0 {
            number.to_string()
        } else {
            String::new()
        };
        let _ = write!(out, "{text:>width$}{} ", self.path_separator);
    }

    pub(super) fn tree_title_positions(&self) -> Option<(usize, usize)> {
        let view = self.paths.as_ref()?;
        let header_rows = 1 + usize::from(!view.path.is_empty());
        Some((
            view.tree_numbers.get(self.position).copied().unwrap_or(0),
            self.rows.len().saturating_sub(header_rows),
        ))
    }

    pub(super) fn tree_notes_batch(&mut self, bytes: &[u8]) -> bool {
        let Some(view) = &mut self.paths else {
            return false;
        };
        let Some(notes) = &mut view.tree_loader else {
            return false;
        };
        let complete = notes.batch(bytes, &mut view.tree_notes);
        view.tree_author_width = view
            .tree_notes
            .iter()
            .flatten()
            .map(|note| cells::width(&note.author))
            .max()
            .unwrap_or(0);
        view.tree_committer_width = view
            .tree_notes
            .iter()
            .flatten()
            .map(|note| cells::width(&note.committer))
            .max()
            .unwrap_or(0);
        if complete {
            view.tree_loader = None;
            self.command = None;
        }
        true
    }

    pub(super) fn clear_tree_notes(&mut self) {
        if let Some(view) = &mut self.paths {
            view.tree_loader = None;
            view.tree_notes.clear();
            view.tree_author_width = 0;
            view.tree_committer_width = 0;
            view.tree_size_width = 0;
            view.tree_name_width = 0;
        }
    }

    pub(super) fn tree_notes_command(
        &mut self,
        context: &Context,
        config: &Config,
    ) -> Option<Command> {
        let view = self.paths.as_mut()?;
        if self.format != Format::Tree || !view.tree_notes.is_empty() || self.rows.len() < 2 {
            return None;
        }
        view.tree_notes.resize(self.rows.len(), None);
        view.tree_loader = Some(tree::Notes::start(
            &view.entries,
            view.path.as_bytes().len(),
            view.quote_high,
        ));
        let format = if config.enabled(b"tree-view-date-use-author", false) {
            "--format=%x00A%H %aN%x00%cN%x00%at %ai"
        } else {
            "--format=%x00A%H %aN%x00%cN%x00%ct %ci"
        };
        let paths = if view.path.is_empty() {
            None
        } else {
            let mut directory = view.path.clone();
            directory.push("/");
            Some(directory)
        };
        Some(context.literal_path_command(
            [
                OsStr::new("-C"),
                &view.root,
                OsStr::new("log"),
                OsStr::new("--cc"),
                OsStr::new("-z"),
                OsStr::new("--name-only"),
                OsStr::new(format),
                OsStr::new(view.revision.as_deref()?),
            ],
            paths,
        ))
    }

    pub(super) fn finish_paths(&mut self) {
        if self.paths.as_mut().unwrap().tree_loader.take().is_some() {
            return;
        }
        let data = std::mem::take(&mut self.partial);
        if data.is_empty() && !self.rows.is_empty() {
            return;
        }
        self.center_selection = self.pending_line.is_some();
        let view = self.paths.as_mut().unwrap();
        view.entries.clear();
        view.author_width = 0;
        view.blame_path_width = 0;
        match self.format {
            Format::Tree => self.read_tree(&data),
            Format::Grep => self.read_grep(&data),
            Format::Blame => self.read_blame(&data),
            _ => unreachable!(),
        }
    }

    fn read_grep(&mut self, mut bytes: &[u8]) {
        let mut previous = None;
        let view = self.paths.as_mut().unwrap();
        view.grep_width = 0;
        view.grep_digits = 3;
        while !bytes.is_empty() {
            if let Some(rest) = bytes.strip_prefix(b"--\n") {
                add(self, "--".into(), None);
                bytes = rest;
                continue;
            }
            let Some((name, line, text)) = grep_record(&mut bytes) else {
                break;
            };
            let (rev, path) = name
                .iter()
                .position(|&b| b == b':')
                .and_then(|at| std::str::from_utf8(&name[..at]).ok().map(|r| (r, at)))
                .filter(|(r, _)| {
                    self.paths
                        .as_ref()
                        .unwrap()
                        .revisions
                        .iter()
                        .any(|rev| rev == *r)
                })
                .map_or((None, name), |(r, at)| (Some(r.into()), &name[at + 1..]));
            let entry = Entry {
                path: OsStr::from_bytes(path).into(),
                rev,
                line,
                parent: None,
                kind: Kind::File,
            };
            let name_text = String::from_utf8_lossy(name);
            let view = self.paths.as_mut().unwrap();
            view.grep_width = view
                .grep_width
                .max(cells::width(&clean(&name_text, self.tab_size)));
            view.grep_digits = view.grep_digits.max((line + 1).to_string().len());
            if previous != Some(name) && view.grouped {
                add(
                    self,
                    name_text.to_string(),
                    Some(Entry {
                        line: 0,
                        ..entry.clone()
                    }),
                );
            }
            add(
                self,
                format!("{name_text}\0{}", String::from_utf8_lossy(text)),
                Some(entry),
            );
            previous = Some(name);
        }
    }

    fn read_tree(&mut self, data: &[u8]) {
        let view = self.paths.as_ref().unwrap();
        let directory = view.path.clone();
        add(
            self,
            format!(
                "Directory path /{}{}",
                directory.to_string_lossy(),
                if directory.is_empty() { "" } else { "/" }
            ),
            None,
        );
        if !directory.is_empty() {
            add(
                self,
                "drwxr-xr-x\0\0..".into(),
                Some(Entry {
                    path: "..".into(),
                    rev: None,
                    line: 0,
                    parent: None,
                    kind: Kind::Directory,
                }),
            );
        }
        let mut entries = Vec::new();
        for mut record in data.split(|&byte| byte == 0) {
            let Some(meta) = field(&mut record, b'\t') else {
                continue;
            };
            let meta = String::from_utf8_lossy(meta);
            let mut fields = meta.split_whitespace();
            let (Some(mode), Some(kind), Some(oid), Some(size)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (kind, permissions) = match (kind, mode) {
                ("tree", _) => (Kind::Directory, "drwxr-xr-x"),
                ("commit", _) => (Kind::Submodule, "m---------"),
                (_, "120000") => (Kind::File, "lrwxrwxrwx"),
                (_, "100755") => (Kind::File, "-rwxr-xr-x"),
                _ => (Kind::File, "-rw-r--r--"),
            };
            let mut path = directory.clone();
            if !path.is_empty() {
                path.push("/");
            }
            path.push(OsStr::from_bytes(record));
            let size = if size == "-" { "" } else { size };
            let view = self.paths.as_mut().unwrap();
            view.tree_size_width = view.tree_size_width.max(size.len());
            let prefix = directory.as_bytes().len() + usize::from(!directory.is_empty());
            let (name, _) = tree::display_name(&path, prefix, view.quote_high);
            view.tree_name_width = view.tree_name_width.max(cells::width(&name));
            let text = format!("{permissions}\0{size}\0{name}");
            entries.push((
                record,
                text,
                Entry {
                    path,
                    rev: Some(oid.into()),
                    line: 0,
                    parent: None,
                    kind,
                },
            ));
        }
        entries.sort_by_key(|(name, _, entry)| (entry.kind != Kind::Directory, *name));
        for (_, text, entry) in entries {
            add(self, text, Some(entry));
        }
        let header = 1 + usize::from(!directory.is_empty());
        self.paths.as_mut().unwrap().tree_numbers = (0..self.rows.len())
            .map(|index| index.saturating_add(1).saturating_sub(header))
            .collect();
        if self.pending_line.is_none() && self.rows.len() > 1 {
            self.pending_line = Some(1);
        }
    }

    fn read_blame(&mut self, data: &[u8]) {
        let mut lines = data.split(|&byte| byte == b'\n');
        let mut rename = false;
        let mut path_width = 0;
        while let Some(header) = lines.next() {
            let mut fields = header.split(|&byte| byte == b' ');
            let Some(oid) = fields
                .next()
                .and_then(|s| std::str::from_utf8(s).ok())
                .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            else {
                continue;
            };
            let Some(line) = fields.next().and_then(number) else {
                continue;
            };
            let mut path = self.paths.as_ref().unwrap().path.clone();
            let (mut author, mut time, mut zone) = (b"".as_slice(), b"".as_slice(), b"".as_slice());
            let (mut commit_time, mut commit_zone) = (b"".as_slice(), b"".as_slice());
            let mut parent = None;
            for metadata in lines.by_ref() {
                if let Some(content) = metadata.strip_prefix(b"\t") {
                    let view = self.paths.as_mut().unwrap();
                    rename |= path != view.path;
                    path_width = path_width.max(cells::width(&path.to_string_lossy()));
                    let date = if view.author_date {
                        blame_date(time, zone)
                    } else {
                        blame_date(commit_time, commit_zone)
                    };
                    let author = String::from_utf8_lossy(author);
                    view.author_width = view
                        .author_width
                        .max(unicode_width::UnicodeWidthStr::width(author.as_ref()));
                    let text = format!(
                        "{}\0{author}\0{date}\0{}",
                        &oid[..7],
                        String::from_utf8_lossy(content)
                    );
                    add(
                        self,
                        text,
                        Some(Entry {
                            path,
                            rev: Some(oid.into()),
                            line: line.saturating_sub(1),
                            parent,
                            kind: Kind::File,
                        }),
                    );
                    break;
                }
                if let Some(name) = metadata.strip_prefix(b"filename ") {
                    if let Some(name) = diff::pathname(name, b"") {
                        path = name;
                    }
                } else if let Some(mut previous) = metadata.strip_prefix(b"previous ") {
                    parent = field(&mut previous, b' ').and_then(|id| {
                        Some((
                            std::str::from_utf8(id).ok()?.into(),
                            diff::pathname(previous, b"")?,
                        ))
                    });
                } else if let Some(value) = metadata.strip_prefix(b"author ") {
                    author = value;
                } else if let Some(value) = metadata.strip_prefix(b"author-time ") {
                    time = value;
                } else if let Some(value) = metadata.strip_prefix(b"author-tz ") {
                    zone = value;
                } else if let Some(value) = metadata.strip_prefix(b"committer-time ") {
                    commit_time = value;
                } else if let Some(value) = metadata.strip_prefix(b"committer-tz ") {
                    commit_zone = value;
                }
            }
        }
        let view = self.paths.as_mut().unwrap();
        if rename
            || view
                .blame_columns
                .iter()
                .any(|column| column.starts_with(b"file-name:yes"))
        {
            view.blame_path_width = path_width;
        }
    }
}

fn blamed_origin(data: &[u8]) -> Option<(String, OsString, usize)> {
    let mut lines = data.split(|&byte| byte == b'\n');
    let mut header = lines.next()?.split(|&byte| byte == b' ');
    let oid = std::str::from_utf8(header.next()?).ok()?;
    let line = number(header.next()?)?.checked_sub(1)?;
    let filename = lines.find_map(|row| row.strip_prefix(b"filename "))?;
    Some((oid.into(), diff::pathname(filename, b"")?, line))
}

fn blame_date(time: &[u8], zone: &[u8]) -> String {
    let parse = |value: &[u8]| std::str::from_utf8(value).ok()?.parse::<i64>().ok();
    let (Some(time), Some(offset)) = (parse(time), parse(zone)) else {
        return String::new();
    };
    let time = time.saturating_add((offset / 100 * 60 + offset % 100) * 60);
    let mut tm = std::mem::MaybeUninit::uninit();
    let mut output = [0; 32];
    // gmtime_r uses caller-owned storage and does not modify the process timezone.
    unsafe {
        if libc::gmtime_r(&time, tm.as_mut_ptr()).is_null() {
            return String::new();
        }
        let len = libc::strftime(
            output.as_mut_ptr().cast(),
            output.len(),
            c"%Y-%m-%d %H:%M".as_ptr(),
            tm.as_ptr(),
        );
        format!(
            "{} {}",
            String::from_utf8_lossy(&output[..len]),
            String::from_utf8_lossy(zone)
        )
    }
}

fn tree_source(root: &OsStr, revision: &str, path: &OsStr, recursive: bool) -> Source {
    let mut object = OsString::from(revision);
    if !path.is_empty() {
        object.push(":");
        object.push(path);
    }
    let mut args = vec![
        "-C".into(),
        root.into(),
        "ls-tree".into(),
        "-z".into(),
        "-l".into(),
    ];
    if recursive {
        args.push("-r".into());
    }
    args.extend(["--end-of-options".into(), object]);
    Source::Git { args, stdin: false }
}

fn object(revision: &str, path: &OsStr) -> OsString {
    let mut name = OsString::from(revision);
    name.push(":");
    name.push(path);
    name
}

fn diff_range(field: &[u8]) -> Option<(usize, usize)> {
    let mut fields = field.get(1..)?.split(|&b| b == b',');
    let start = number(fields.next()?)?;
    let count = fields.next().map_or(Some(1), number)?;
    Some((
        if count == 0 {
            start
        } else {
            start.saturating_sub(1)
        },
        count,
    ))
}

fn parent_line(diff: &[u8], line: usize) -> usize {
    let (mut old_end, mut new_end) = (0, 0);
    for header in diff
        .split(|&b| b == b'\n')
        .filter_map(|line| line.strip_prefix(b"@@ "))
    {
        let mut fields = header.split(|&b| b == b' ');
        let Some((old, old_count)) = fields.next().and_then(diff_range) else {
            continue;
        };
        let Some((new, new_count)) = fields.next().and_then(diff_range) else {
            continue;
        };
        if line < new {
            break;
        }
        if line < new + new_count {
            return if old_count == 0 {
                old.saturating_sub(1)
            } else {
                old + (line - new).min(old_count - 1)
            };
        }
        old_end = old + old_count;
        new_end = new + new_count;
    }
    old_end + line.saturating_sub(new_end)
}

impl Browser {
    fn current_entry(&self) -> Option<&Entry> {
        let pane = self.panes[self.focus].as_ref()?;
        pane.rows.get(pane.position)?;
        pane.paths.as_ref()?.entries.get(pane.position)?.as_ref()
    }

    fn root(&self) -> io::Result<std::path::PathBuf> {
        let repo = self
            .repository_context()
            .discover()?
            .ok_or_else(|| io::Error::other("Not a git repository"))?;
        Ok(repo.work_tree.unwrap_or_else(|| self.context.cwd.clone()))
    }

    fn path_slot(&mut self, pane: PaneState) {
        let mut saved = std::mem::replace(&mut self.panes, [Some(pane), None]);
        for previous in saved.iter_mut().flatten() {
            if previous.loading() {
                previous.finish();
            }
        }
        self.path_history.push(LayoutState {
            panes: saved,
            focus: self.focus,
            zoom: self.zoom,
            linked_oid: self.linked_oid.take(),
            previous_detail: self.previous_detail.take(),
            status_parent: self.status_parent.take(),
        });
        self.focus = 0;
        self.zoom = false;
    }

    pub(super) fn restore_path_layout(&mut self) -> bool {
        let Some(saved) = self.path_history.pop() else {
            return false;
        };
        self.panes = saved.panes;
        self.focus = saved.focus;
        self.zoom = saved.zoom;
        self.linked_oid = saved.linked_oid;
        self.previous_detail = saved.previous_detail;
        self.status_parent = saved.status_parent;
        true
    }

    fn start_path(&mut self, mut pane: PaneState) -> io::Result<PaneState> {
        if let Source::Git { args, stdin } = &pane.source {
            let command = self.context.command(args, *stdin);
            self.start_diff_read(&mut pane, command)?;
        }
        Ok(pane)
    }

    pub(super) fn setup_path_view(&self, pane: &mut PaneState, args: &[OsString]) {
        let Some(view) = &mut pane.paths else { return };
        view.author_date = self.config.enabled(b"blame-view-date-use-author", false);
        let columns = self.config.values(b"blame-view");
        view.blame_columns = if columns.is_empty() {
            [
                "id",
                "file-name:auto",
                "author",
                "date",
                "line-number",
                "text",
            ]
            .map(|column| column.as_bytes().to_vec())
            .into()
        } else {
            columns.to_vec()
        };
        view.blame_separator = match self.config.value(b"line-graphics") {
            Some(b"ascii") => '|',
            Some(b"utf-8" | b"utf8") => '│',
            _ => 'x',
        };
        if pane.format == Format::Grep {
            view.grouped = matches!(
                self.config.column(b"grep-view", b"file-name", b"display"),
                Some(b"no" | b"off" | b"false" | b"0")
            );
            // Git writes named trees as ref:path. Resolve only candidate arguments that name a tree.
            for arg in args.iter().take_while(|arg| *arg != "--") {
                if arg.as_bytes().starts_with(b"-") {
                    continue;
                }
                let mut object = arg.clone();
                object.push("^{tree}");
                if self
                    .context
                    .command(
                        [
                            OsStr::new("rev-parse"),
                            OsStr::new("--verify"),
                            OsStr::new("--end-of-options"),
                            &object,
                        ],
                        false,
                    )
                    .output()
                    .is_ok_and(|output| output.status.success())
                {
                    view.revisions.push(arg.clone());
                }
            }
        }
    }

    pub(super) fn open_grep(&mut self, args: Vec<Vec<u8>>) -> io::Result<()> {
        if args.is_empty() {
            return Ok(());
        }
        let args: Vec<_> = args.into_iter().map(OsString::from_vec).collect();
        let mut pane = PaneState::new("grep", Format::Grep, grep_source(&args));
        pane.paths = View::initial(Format::Grep, &args);
        self.setup_path_view(&mut pane, &args);
        let pane = self.start_path(pane)?;
        if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.format == Format::Grep)
        {
            self.panes = [Some(pane), None];
            self.focus = 0;
            self.zoom = false;
        } else {
            self.path_slot(pane);
        }
        Ok(())
    }

    fn open_tree(&mut self) -> io::Result<()> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.format == Format::Tree {
            return Ok(());
        }
        let revision = pane
            .selected_oid()
            .or_else(|| pane.patch.commit_at(pane.position))
            .unwrap_or("HEAD")
            .to_owned();
        let root = self.root()?;
        let prefix = self
            .context
            .cwd
            .strip_prefix(&root)
            .unwrap_or(Path::new(""));
        let mut view = View::new(Some(revision.clone()), prefix.as_os_str().into());
        view.quote_high = !self
            .context
            .command(["config", "--type=bool", "--get", "core.quotePath"], false)
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout == b"false\n");
        view.root = root.into_os_string();
        let source = tree_source(
            &view.root,
            &revision,
            &view.path,
            self.config.enabled(b"recurse-tree", false),
        );
        let mut pane = PaneState::new("tree", Format::Tree, source);
        pane.paths = Some(view);
        let pane = self.start_path(pane)?;
        self.path_slot(pane);
        Ok(())
    }

    fn change_tree(&mut self, directory: OsString, position: Option<usize>) -> io::Result<()> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        let view = pane.paths.as_ref().unwrap();
        let source = tree_source(
            &view.root,
            view.revision.as_deref().unwrap(),
            &directory,
            self.config.enabled(b"recurse-tree", false),
        );
        let command = match &source {
            Source::Git { args, .. } => self.context.command(args, false),
            Source::Input | Source::Status => unreachable!(),
        };
        let load = self.start(command)?;
        let pane = self.panes[self.focus].as_mut().unwrap();
        pane.paths.as_mut().unwrap().path = directory;
        pane.clear_tree_notes();
        pane.source = source;
        pane.command = Some(load);
        pane.partial.clear();
        pane.rows.clear();
        pane.position = 0;
        pane.top = 0;
        pane.pending_line = position;
        pane.status = None;
        Ok(())
    }

    fn tree_parent(&mut self) -> io::Result<bool> {
        let pane = self.panes[self.focus].as_mut().unwrap();
        let view = pane.paths.as_mut().unwrap();
        if view.path.is_empty() {
            if self.closes_session() {
                return Ok(true);
            }
            self.key(KeyCode::Char('q'), Rect::ZERO)?;
        } else {
            let parent = Path::new(&view.path)
                .parent()
                .unwrap_or(Path::new(""))
                .as_os_str()
                .to_owned();
            let position = view.tree_positions.pop();
            self.change_tree(parent, position)?;
        }
        Ok(false)
    }

    fn trace_blame(&mut self, rev: &str, path: &OsStr, line: usize) -> io::Result<()> {
        let root = self.root()?;
        let range = OsString::from(format!("-L{},+1", line + 1));
        let output = self
            .context
            .command(
                [
                    OsStr::new("-C"),
                    root.as_os_str(),
                    OsStr::new("blame"),
                    OsStr::new("--line-porcelain"),
                    &range,
                    OsStr::new(rev),
                    OsStr::new("--"),
                    path,
                ],
                false,
            )
            .output()?;
        if output.status.success()
            && let Some((oid, path, original)) = blamed_origin(&output.stdout)
        {
            self.open_blame(Some(oid), path, original)?;
        } else {
            self.report(Some("Failed to read blame data".into()));
        }
        Ok(())
    }

    fn open_blame(&mut self, rev: Option<String>, path: OsString, line: usize) -> io::Result<()> {
        let root = self.root()?;
        let source = self.blame_at(&root, rev.as_deref(), &path, &[]);
        let mut pane = PaneState::new("blame", Format::Blame, source);
        let mut view = View::new(rev, path);
        view.root = root.into_os_string();
        pane.paths = Some(view);
        self.setup_path_view(&mut pane, &[]);
        pane.pending_line = Some(line);
        let pane = self.start_path(pane)?;
        self.path_slot(pane);
        Ok(())
    }

    fn blame_at(
        &self,
        root: &Path,
        rev: Option<&str>,
        path: &OsStr,
        options: &[OsString],
    ) -> Source {
        let mut args = options.to_vec();
        args.extend(rev.map(OsString::from));
        args.extend(["--".into(), path.into()]);
        let Source::Git { mut args, stdin } = blame_source(&self.config, &args) else {
            unreachable!()
        };
        args.splice(..0, ["-C".into(), root.as_os_str().into()]);
        Source::Git { args, stdin }
    }

    fn blame_walk(&mut self, parent: bool) -> io::Result<()> {
        let Some(entry) = self.current_entry().cloned() else {
            return Ok(());
        };
        let Some(oid) = entry.rev else {
            return Ok(());
        };
        let (revision, path, line) = if parent {
            let Some((revision, path)) = entry.parent else {
                self.report(Some(
                    "The selected commit has no parents with this file".into(),
                ));
                return Ok(());
            };
            let output = self
                .context
                .command(
                    [
                        OsString::from("diff"),
                        "--no-ext-diff".into(),
                        "--no-textconv".into(),
                        "--no-color".into(),
                        "-U0".into(),
                        "--end-of-options".into(),
                        object(&revision, &path),
                        object(&oid, &entry.path),
                        "--".into(),
                    ],
                    false,
                )
                .output()?;
            if !output.status.success() {
                self.report(Some(
                    String::from_utf8_lossy(&output.stderr).trim_end().into(),
                ));
                return Ok(());
            }
            (revision, path, parent_line(&output.stdout, entry.line))
        } else {
            if oid.bytes().all(|byte| byte == b'0') {
                self.report(Some("No commit exist for the selected line".into()));
                return Ok(());
            }
            (oid, entry.path, entry.line)
        };
        let pane = self.panes[self.focus].as_ref().unwrap();
        let view = pane.paths.as_ref().unwrap();
        if view.revision.as_deref() == Some(&revision) && view.path == path {
            self.report(Some("The selected commit is already displayed".into()));
            return Ok(());
        }
        let root = self.root()?;
        let source = self.blame_at(&root, Some(&revision), &path, &view.options);
        self.change_blame(source, path, Some(revision), line, None)
    }

    fn change_blame(
        &mut self,
        source: Source,
        path: OsString,
        revision: Option<String>,
        line: usize,
        restore_top: Option<usize>,
    ) -> io::Result<()> {
        let Source::Git { args, stdin } = &source else {
            unreachable!()
        };
        let load = self.start(self.context.command(args, *stdin))?;
        let pane = self.panes[self.focus].as_mut().unwrap();
        let view = pane.paths.as_mut().unwrap();
        if restore_top.is_none() {
            view.ancestors.push(BlameLocation {
                source: std::mem::replace(&mut pane.source, source),
                path: view.path.clone(),
                revision: view.revision.clone(),
                line: pane.position,
                top: pane.top,
            });
        } else {
            pane.source = source;
        }
        view.title = View::new(revision.clone(), path.clone()).title;
        view.revision = revision;
        view.path = path;
        pane.command = Some(load);
        pane.partial.clear();
        pane.rows.clear();
        pane.position = 0;
        pane.top = restore_top.unwrap_or(pane.top);
        pane.pending_line = Some(line);
        pane.status = None;
        Ok(())
    }

    pub(super) fn path_request(
        &mut self,
        name: &[u8],
        args: &[Vec<u8>],
    ) -> io::Result<Option<bool>> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        match name {
            b"scroll-left" | b"scroll-right" | b"scroll-first-col"
                if pane.format == Format::Blame =>
            {
                let width = usize::from(self.areas(self.viewport)[self.focus].width);
                let value = self
                    .config
                    .value(b"horizontal-scroll")
                    .and_then(|s| std::str::from_utf8(s).ok())
                    .unwrap_or("50%");
                let step = if let Some(percent) = value.strip_suffix('%') {
                    width.saturating_mul(percent.parse::<usize>().unwrap_or(50)) / 100
                } else {
                    value.parse::<usize>().unwrap_or(width / 2)
                };
                let view = self.panes[self.focus]
                    .as_mut()
                    .unwrap()
                    .paths
                    .as_mut()
                    .unwrap();
                view.blame_column = match name {
                    b"scroll-right" => view.blame_column.saturating_add(step),
                    b"scroll-left" => view.blame_column.saturating_sub(step),
                    _ => 0,
                };
            }
            b"view-tree" => self.open_tree()?,
            b"view-grep" if !args.is_empty() => self.open_grep(args.to_vec())?,
            b"view-grep" => {
                self.prompt = Some(requests::Prompt::Input(b"grep: ".to_vec()));
                self.report(Some("grep: ".into()));
            }
            b"view-blame" if pane.format == Format::Blame => self.blame_walk(false)?,
            b"view-blame" => {
                if let Some(entry) = self
                    .current_entry()
                    .cloned()
                    .filter(|entry| entry.kind == Kind::File)
                {
                    let rev = if pane.format == Format::Tree {
                        pane.paths.as_ref().unwrap().revision.clone()
                    } else {
                        entry.rev
                    };
                    self.open_blame(rev, entry.path, entry.line)?;
                } else if let Some((oid, path, line)) = pane.patch.origin(pane.position)
                    && pane.patch.jump(pane.position).is_none()
                {
                    let path = path.clone();
                    self.trace_blame(&oid, &path, line)?;
                } else if let Some((revision, path)) = pane.blob_origin.clone() {
                    self.open_blame(revision, path, pane.position)?;
                } else if pane.format == Format::Diff
                    && self.panes[0]
                        .as_ref()
                        .is_some_and(|parent| parent.label == "stash")
                    && let Some(rev) = &pane.diff_revision
                    && let Some((path, old, line)) = pane.patch.line_location(pane.position)
                    && pane.patch.jump(pane.position).is_none()
                {
                    let rev = if old { format!("{rev}^1") } else { rev.clone() };
                    let path = path.clone();
                    self.trace_blame(&rev, &path, line)?;
                } else {
                    self.report(Some("No file chosen, press t to open tree view".into()));
                }
            }
            b"back" | b"parent" if pane.format == Format::Tree => {
                return self.tree_parent().map(Some)
            }
            b"parent" if pane.format == Format::Blame => self.blame_walk(true)?,
            b"back" if pane.format == Format::Blame => {
                let view = self.panes[self.focus]
                    .as_mut()
                    .unwrap()
                    .paths
                    .as_mut()
                    .unwrap();
                if let Some(saved) = view.ancestors.pop() {
                    self.change_blame(
                        saved.source,
                        saved.path,
                        saved.revision,
                        saved.line,
                        Some(saved.top),
                    )?;
                } else {
                    self.report(Some("Already at start of history".into()));
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(false))
    }

    pub(super) fn enter_path(&mut self) -> io::Result<bool> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.paths.is_none() {
            return Ok(false);
        }
        let Some(entry) = self.current_entry().cloned() else {
            return Ok(true);
        };
        match (pane.format, entry.kind) {
            (Format::Tree, Kind::Directory) if entry.path == ".." => {
                self.tree_parent()?;
            }
            (Format::Tree, Kind::Directory) => {
                let pane = self.panes[self.focus].as_mut().unwrap();
                pane.paths
                    .as_mut()
                    .unwrap()
                    .tree_positions
                    .push(pane.position);
                self.change_tree(entry.path, None)?;
            }
            (Format::Tree, Kind::Submodule) => {
                self.report(Some(format!(
                    "Submodule {} at {}",
                    entry.path.to_string_lossy(),
                    entry.rev.as_deref().unwrap_or("")
                )));
            }
            (Format::Blame, _) => {
                let Some(oid) = entry
                    .rev
                    .filter(|oid| !oid.bytes().all(|byte| byte == b'0'))
                else {
                    self.report(Some("No commit exist for the selected line".into()));
                    return Ok(true);
                };
                let width = if self.panes[0].is_some() && self.viewport.height >= 4 {
                    let [parent, child] = self.split_areas(self.viewport);
                    child.width.saturating_sub(u16::from(child.x > parent.x))
                } else {
                    self.viewport.width
                };
                let root = self.root()?;
                let source = Self::blame_diff_source(&self.config, &oid, &root, &entry.path, width);
                let mut detail = PaneState::new("diff", Format::Diff, source);
                detail.blame_diff_path = Some((root, entry.path.clone()));
                detail.diff_revision = Some(oid);
                // Blame stores a zero-based source line; patch hunk coordinates are one-based.
                detail.pending_patch_line =
                    Some((entry.path, entry.line.saturating_add(1), usize::MAX));
                detail.center_diff_selection = true;
                let detail = self.start_path(detail)?;
                self.open_path_child(detail);
            }
            _ => {
                self.selected_path_blob()?;
            }
        }
        Ok(true)
    }

    pub(super) fn blame_diff_source(
        config: &Config,
        oid: &str,
        root: &Path,
        path: &OsStr,
        width: u16,
    ) -> Source {
        let mut source = Self::diff_source(config, Some(oid), &[], false, width);
        if let Source::Git { args, .. } = &mut source {
            args.splice(..0, ["-C".into(), root.as_os_str().into()]);
            if config.enabled(b"file-filter", true) {
                args.insert(0, "--literal-pathspecs".into());
                args.push(path.to_owned());
            }
        }
        source
    }

    fn open_path_child(&mut self, pane: PaneState) {
        self.panes[1] = Some(pane);
        self.focus = usize::from(self.config.enabled(b"focus-child", true));
        self.zoom = false;
        self.linked_oid = None;
        self.previous_detail = None;
    }

    pub(super) fn step_path_parent(&mut self, forward: bool) -> io::Result<bool> {
        if self.focus != 1 {
            return Ok(false);
        }
        let Some(parent) = self.panes[0].as_mut().filter(|pane| pane.paths.is_some()) else {
            return Ok(false);
        };
        let next = if forward {
            (parent.position + 1).min(parent.rows.len().saturating_sub(1))
        } else {
            parent.position.saturating_sub(1)
        };
        if next != parent.position {
            parent.position = next;
            self.focus = 0;
            if self
                .current_entry()
                .is_some_and(|entry| entry.kind == Kind::File)
            {
                self.enter_path()?;
            }
            self.focus = 1;
        }
        Ok(true)
    }

    pub(in crate::terminal) fn repository_context(&self) -> &Context {
        &self.context
    }

    pub(in crate::terminal) fn file_selection(&self) -> Option<FileSelection<'_>> {
        let pane = self.panes[self.focus].as_ref()?;
        if let Some(change) = self
            .selected_change()
            .and_then(|selection| selection.change.as_ref())
        {
            let line = pane
                .patch
                .line_location(pane.position)
                .filter(|(path, old, _)| !old && path.as_os_str() == change.path)
                .map(|(_, _, line)| line);
            return Some(FileSelection {
                path: &change.path,
                line,
                revision: None,
            });
        }
        if let Some((revision, path, line)) = pane.patch.origin(pane.position) {
            return Some(FileSelection {
                path,
                line: Some(line),
                revision: Some(revision.into()),
            });
        }
        if pane.stage.is_some()
            && let Some((path, old, line)) = pane.patch.line_location(pane.position)
        {
            return Some(FileSelection {
                path,
                line: (!old).then_some(line),
                revision: None,
            });
        }
        if let Some(path) = pane.patch.file_at(pane.position) {
            return Some(FileSelection {
                path,
                line: None,
                revision: pane.patch.commit_at(pane.position).map(Into::into),
            });
        }
        if let Some((revision, path)) = &pane.blob_origin {
            return Some(FileSelection {
                path,
                line: Some(pane.position),
                revision: revision.as_deref().map(Into::into),
            });
        }
        let entry = self
            .current_entry()
            .filter(|entry| entry.kind == Kind::File)?;
        let view = pane.paths.as_ref()?;
        let (path, line, revision) = match pane.format {
            Format::Tree => (entry.path.as_os_str(), None, view.revision.as_deref()),
            Format::Grep => (
                entry.path.as_os_str(),
                Some(entry.line),
                entry.rev.as_deref(),
            ),
            Format::Blame => (
                entry.path.as_os_str(),
                Some(entry.line),
                entry
                    .rev
                    .as_deref()
                    .filter(|oid| !oid.bytes().all(|byte| byte == b'0')),
            ),
            _ => return None,
        };
        Some(FileSelection {
            path,
            line,
            revision: revision.map(Into::into),
        })
    }

    pub(super) fn selected_path_blob(&mut self) -> io::Result<bool> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.paths.is_none() {
            return Ok(false);
        }
        let Some(entry) = self
            .current_entry()
            .cloned()
            .filter(|entry| entry.kind == Kind::File)
        else {
            return Ok(true);
        };
        let rev = if pane.format == Format::Tree {
            pane.paths.as_ref().unwrap().revision.clone()
        } else {
            entry
                .rev
                .filter(|oid| !oid.bytes().all(|byte| byte == b'0'))
        };
        let line = if matches!(pane.format, Format::Grep | Format::Blame) {
            entry.line
        } else {
            0
        };
        let path = entry.path;
        if let Some(detail) = &mut self.panes[1]
            && detail
                .blob_origin
                .as_ref()
                .is_some_and(|(revision, previous)| revision == &rev && previous == &path)
        {
            if detail.loading() {
                detail.pending_line = Some(line);
            } else {
                detail.position = line.min(detail.rows.len().saturating_sub(1));
                detail.segment = 0;
                detail.center_selection = true;
            }
            return Ok(true);
        }
        let mut detail = if let Some(rev) = &rev {
            let args = blob::args(rev, Some(&path));
            self.start_path(PaneState::new(
                "blob",
                Format::Blob,
                Source::Git { args, stdin: false },
            ))?
        } else {
            let mut detail = PaneState::new("blob", Format::Blob, Source::Input);
            let file = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(self.root()?.join(&path))
            {
                Ok(file) => file,
                Err(error) => {
                    self.report(Some(error.to_string()));
                    return Ok(true);
                }
            };
            // A selected worktree path must be a regular file before entering the input loop.
            if !file.metadata()?.is_file() {
                self.report(Some("Selected path is not a regular file".into()));
                return Ok(true);
            }
            detail.input = Some(file);
            detail
        };
        detail.blob_path = Some(path.clone());
        detail.blob_origin = Some((rev, path));
        detail.pending_line = Some(line);
        detail.center_selection = true;
        self.open_path_child(detail);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grep_paths_and_parent_offsets_use_git_record_boundaries() {
        let mut record = b"a\nb\xff\x0043\0match\n".as_slice();
        assert_eq!(
            grep_record(&mut record),
            Some((b"a\nb\xff".as_slice(), 42, b"match".as_slice()))
        );
        assert!(record.is_empty());
        assert_eq!(parent_line(b"@@ -1,4 +0,0 @@\n", 35), 39);
        assert_eq!(parent_line(b"@@ -7,0 +8,2 @@\n", 12), 10);
        assert_eq!(parent_line(b"@@ -40,0 +41 @@\n", 40), 39);
    }
}
