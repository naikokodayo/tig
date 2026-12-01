// SPDX-License-Identifier: GPL-3.0-or-later
// View semantics adapted from Tig's refs.c, reflog.c and stash.c (Jonas Fonseca).
use super::*;
use crate::git::trace::{self, TraceCommand as _};
use std::{collections::HashMap, ffi::OsStr, os::unix::ffi::OsStrExt};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Refs,
    Reflog,
    Stash,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Refs => "refs",
            Self::Reflog => "reflog",
            Self::Stash => "stash",
        }
    }
}

struct Entry {
    key: OsString,
    short: OsString,
    name: String,
    oid: Arc<str>,
    date: String,
    author: String,
    subject: String,
}

fn git(context: &Context, args: &[OsString]) -> io::Result<Vec<u8>> {
    let output = context.read_only_command(args).traced_output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(crate::git::OutputStatus {
            status: output.status,
            stderr: output.stderr,
        }))
    }
}

const DEFAULT_FORMAT: &str = "%H%x00%ci%x00%an%x00%s";
const MAILMAP_FORMAT: &str = "%H%x00%ci%x00%aN%x00%s";

fn entry(line: &[u8]) -> Option<Entry> {
    let mut fields = line.splitn(5, |&byte| byte == 0);
    let oid = fields.next()?;
    if !matches!(oid.len(), 40 | 64) || !oid.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
    let date = text(fields.next()?);
    let date = match (date.get(..16), date.get(19..)) {
        (Some(minutes), Some(zone)) => format!("{minutes}{zone}"),
        _ => date,
    };
    let author = text(fields.next()?);
    let subject = text(fields.next()?);
    let key = fields.next().unwrap_or_default();
    Some(Entry {
        name: text(key),
        key: OsString::from_vec(key.to_vec()),
        short: OsString::from_vec(key.to_vec()),
        oid: std::str::from_utf8(oid).ok()?.into(),
        date,
        author,
        subject,
    })
}

fn reflog_branch(mut refs: &[u8]) -> OsString {
    let mut branch: Option<&[u8]> = None;
    let mut remote: Option<&[u8]> = None;
    loop {
        let end = refs.windows(2).position(|pair| pair == b", ");
        let name = end.map_or(refs, |end| &refs[..end]);
        if let Some(head) = name.strip_prefix(b"HEAD -> refs/heads/") {
            return OsStr::from_bytes(head).to_owned();
        }
        if let Some(local) = name.strip_prefix(b"refs/heads/")
            && branch.is_none_or(|other| ref_order(local, other).is_lt())
        {
            branch = Some(local);
        }
        if let Some(name) = name.strip_prefix(b"refs/remotes/")
            && remote.is_none_or(|other| ref_order(name, other).is_lt())
        {
            remote = Some(name);
        }
        let Some(end) = end else { break };
        refs = &refs[end + 2..];
    }
    OsStr::from_bytes(
        branch
            .or_else(|| remote?.splitn(2, |&byte| byte == b'/').nth(1))
            .unwrap_or_default(),
    )
    .to_owned()
}

fn ref_order(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    let number = |bytes: &[u8]| {
        bytes
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .fold(0u64, |value, b| {
                value.saturating_mul(10).saturating_add(u64::from(b - b'0'))
            })
    };
    number(b)
        .cmp(&number(a))
        .then_with(|| a.is_empty().cmp(&b.is_empty()))
        .then_with(|| a.cmp(b))
}

struct NamedRef {
    rank: u8,
    key: OsString,
    name: OsString,
    oid: Arc<str>,
    visible: bool,
}

fn named_refs(context: &Context, config: &Config) -> io::Result<Vec<NamedRef>> {
    let refs = context.refs()?;
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let symbolic = |args: &[&str]| -> io::Result<Vec<u8>> {
        let output = context.read_only_command(args).traced_output()?;
        Ok(output.stdout)
    };
    let head = symbolic(&["symbolic-ref", "-q", "HEAD"])?;
    let head = head.strip_suffix(b"\n").unwrap_or(&head);
    // Upstream only ranks remote refs. Keep the diagnostic query when tracing.
    let upstream = if trace::enabled()
        || refs
            .iter()
            .any(|reference| reference.name.as_bytes().starts_with(b"refs/remotes/"))
    {
        symbolic(&["rev-parse", "--symbolic-full-name", "@{upstream}"])?
    } else {
        Vec::new()
    };
    let upstream = upstream.strip_suffix(b"\n").unwrap_or(&upstream);
    Ok(classify_refs(&refs, head, upstream, config))
}

fn classify_refs(
    refs: &[crate::git::Reference],
    head: &[u8],
    upstream: &[u8],
    config: &Config,
) -> Vec<NamedRef> {
    let by_name: HashMap<_, _> = refs
        .iter()
        .map(|r| (r.name.as_bytes(), r.oid.as_slice()))
        .collect();
    let replaced: std::collections::HashSet<_> = refs
        .iter()
        .filter_map(|reference| reference.name.as_bytes().strip_prefix(b"refs/replace/"))
        .collect();
    let mut names = Vec::new();
    for reference in refs {
        let name = reference.name.as_bytes();
        if name.ends_with(b"^{}")
            || (name == b"HEAD" && !head.is_empty())
            || name.starts_with(b"refs/replace/")
        {
            continue;
        }
        let hidden = |kind: &str| {
            let key = format!("hide:{kind}");
            config
                .values(b"reference-format")
                .iter()
                .any(|word| word == key.as_bytes())
        };
        let (mut rank, short, oid, mut show) =
            if let Some(branch) = name.strip_prefix(b"refs/heads/") {
                (
                    if name == head { 0 } else { 1 },
                    branch,
                    reference.oid.as_slice(),
                    !hidden("branch"),
                )
            } else if let Some(tag) = name.strip_prefix(b"refs/tags/") {
                let peeled = [name, b"^{}"].concat();
                let oid = by_name.get(peeled.as_slice()).copied();
                let collision = [b"refs/heads/".as_slice(), tag].concat();
                (
                    if oid.is_some() { 5 } else { 6 },
                    if by_name.contains_key(collision.as_slice()) {
                        name
                    } else {
                        tag
                    },
                    oid.unwrap_or(&reference.oid),
                    !hidden("tag"),
                )
            } else if let Some(remote) = name.strip_prefix(b"refs/remotes/") {
                (
                    if name == upstream { 2 } else { 3 },
                    remote,
                    reference.oid.as_slice(),
                    !hidden("remote"),
                )
            } else {
                let show = name != b"refs/stash"
                    && !name.starts_with(b"refs/notes/")
                    && !name.starts_with(b"refs/prefetch/");
                let short = if show {
                    name
                } else {
                    name.strip_prefix(b"refs/").unwrap_or(name)
                };
                (
                    if name == b"HEAD" { 0 } else { 9 },
                    short,
                    reference.oid.as_slice(),
                    show,
                )
            };
        if replaced.contains(oid) && rank <= 3 {
            rank = 8;
            show = !hidden("replace");
        }
        names.push(NamedRef {
            rank,
            key: reference.name.clone(),
            name: OsString::from_vec(short.to_vec()),
            oid: std::str::from_utf8(oid)
                .expect("validated Git object id")
                .into(),
            visible: show,
        });
    }
    for id in replaced {
        if matches!(id.len(), 40 | 64)
            && id.iter().all(u8::is_ascii_hexdigit)
            && !names
                .iter()
                .any(|item| item.rank == 8 && item.oid.as_bytes() == id)
        {
            names.push(NamedRef {
                rank: 8,
                key: OsString::new(),
                name: "replaced".into(),
                oid: std::str::from_utf8(id)
                    .expect("validated replacement object id")
                    .into(),
                visible: !config
                    .values(b"reference-format")
                    .iter()
                    .any(|word| word == b"hide:replace"),
            });
        }
    }
    names.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| ref_order(a.name.as_bytes(), b.name.as_bytes()))
    });
    names
}

pub(in crate::terminal) fn history_decorations(
    context: &Context,
    config: &Config,
) -> io::Result<HashMap<Arc<str>, String>> {
    history_refs(context, config, None)
}

pub(super) fn history_refs(
    context: &Context,
    config: &Config,
    history: Option<&mut History>,
) -> io::Result<HashMap<Arc<str>, String>> {
    Ok(format_refs(
        named_refs(context, config)?,
        config,
        history,
        " ",
    ))
}

fn format_refs(
    names: Vec<NamedRef>,
    config: &Config,
    mut history: Option<&mut History>,
    separator: &str,
) -> HashMap<Arc<str>, String> {
    let mut decorations = HashMap::<_, String>::new();
    let mut replaced = std::collections::HashSet::new();
    for item in names {
        let branch = match item.rank {
            0 | 1 if item.key.as_bytes().starts_with(b"refs/heads/") => Some(item.name.as_os_str()),
            2 | 3 => item
                .name
                .as_bytes()
                .splitn(2, |&b| b == b'/')
                .nth(1)
                .map(OsStr::from_bytes),
            _ => None,
        };
        if let Some(history) = history.as_deref_mut() {
            if let Some(branch) = branch {
                history
                    .selected_branches
                    .entry(item.oid.clone())
                    .or_insert_with(|| branch.to_owned());
            }
            if matches!(item.rank, 5 | 6) {
                history.tagged.insert(item.oid.clone());
            }
        }
        if !item.visible || (item.rank == 8 && !replaced.insert(item.oid.clone())) {
            continue;
        }
        let (kind, fallback): (&[u8], (&str, &str)) = match item.rank {
            2 | 3 => (b"remote", ("{", "}")),
            5 | 6 => (b"tag", ("<", ">")),
            8 => (b"replace", ("~", "~")),
            _ => (b"branch", ("[", "]")),
        };
        let (left, right) = config
            .values(b"reference-format")
            .iter()
            .rev()
            .find_map(|word| {
                let index = word.windows(kind.len()).position(|part| part == kind)?;
                let (left, right) = (&word[..index], &word[index + kind.len()..]);
                Some((
                    std::str::from_utf8(left).ok()?,
                    std::str::from_utf8(right).ok()?,
                ))
            })
            .unwrap_or(fallback);
        if left == "hide:" && right.is_empty() {
            continue;
        }
        let text = decorations.entry(item.oid).or_default();
        if separator != " " && !text.is_empty() {
            text.push_str(separator);
        }
        text.push_str(left);
        text.push_str(&item.name.to_string_lossy());
        text.push_str(right);
        if separator == " " {
            text.push(' ');
        }
    }
    if let Some(history) = history {
        history.tags_loaded = true;
    }
    decorations
}

pub(super) fn apply_diff_refs(
    pane: &mut PaneState,
    refs: &[crate::git::Reference],
    symbols: &[u8],
    config: &Config,
) {
    let mut symbols = symbols.split(|&byte| byte == b'\n');
    let head = symbols
        .next()
        .filter(|name| name.starts_with(b"refs/"))
        .unwrap_or_default();
    let upstream = symbols.next().unwrap_or_default();
    let names = classify_refs(refs, head, upstream, config);
    pane.diff_has_tags = Some(names.iter().any(|item| matches!(item.rank, 5 | 6)));
    pane.diff_raw_refs = pane
        .rows
        .first()
        .and_then(|row| diff::commit(row.text.as_bytes()))
        .is_some_and(|oid| names.iter().any(|item| item.oid.as_ref() == oid));
    let decorations = format_refs(names, config, None, ", ");
    for index in (0..pane.rows.len()).rev() {
        if let Some(oid) = diff::commit(pane.rows[index].text.as_bytes())
            && let Some(refs) = decorations.get(oid)
        {
            pane.insert_refs_row(index + 1, refs);
        }
    }
}

fn list(
    context: &Context,
    config: &Config,
    args: &[OsString],
    format: &str,
) -> io::Result<(String, Vec<Entry>)> {
    let filter = args
        .iter()
        .rev()
        .find(|arg| {
            matches!(
                arg.as_bytes().split(|&byte| byte == b'=').next().unwrap(),
                b"--tags" | b"--branches" | b"--remotes" | b"--all"
            )
        })
        .and_then(|arg| arg.as_bytes().split(|&byte| byte == b'=').next());
    let title = match filter {
        Some(b"--tags") => "All tags",
        Some(b"--branches") => "All branches",
        Some(b"--remotes") => "All remotes",
        _ => "All references",
    };
    let names = named_refs(context, config)?;
    if names.is_empty() {
        return Ok((title.into(), Vec::new()));
    }
    let metadata = git(
        context,
        &[
            "log".into(),
            "--all".into(),
            "--no-color".into(),
            "--no-show-signature".into(),
            "--no-notes".into(),
            "--decorate-refs=".into(),
            "--simplify-by-decoration".into(),
            format!("--format={format}").into(),
        ],
    )?;
    let metadata: HashMap<_, _> = metadata
        .split(|&byte| byte == b'\n')
        .filter_map(entry)
        .map(|item| (item.oid.clone(), item))
        .collect();
    let mut entries = Vec::new();
    for NamedRef {
        rank,
        key,
        name: short,
        oid,
        visible: show,
    } in names
    {
        if key.is_empty() {
            continue;
        }
        if !match filter {
            Some(b"--tags") => matches!(rank, 5 | 6),
            Some(b"--branches") => rank <= 1,
            Some(b"--remotes") => matches!(rank, 2 | 3),
            Some(b"--all") => true,
            _ => show,
        } {
            continue;
        }
        let commit = metadata.get(oid.as_ref());
        entries.push(Entry {
            key,
            name: short.to_string_lossy().into_owned(),
            short,
            oid,
            date: commit.map_or_else(String::new, |r| r.date.clone()),
            author: commit.map_or_else(String::new, |r| r.author.clone()),
            subject: commit.map_or_else(String::new, |r| r.subject.clone()),
        });
    }
    Ok((title.into(), entries))
}

pub(super) struct References {
    pub(super) kind: Kind,
    args: Vec<OsString>,
    title: String,
    entries: Vec<Entry>,
    name_width: usize,
    author_width: usize,
}

impl References {
    fn read(
        context: &Context,
        config: &Config,
        kind: Kind,
        args: Vec<OsString>,
    ) -> io::Result<Self> {
        let format = if config.enabled(b"mailmap", true) {
            MAILMAP_FORMAT
        } else {
            DEFAULT_FORMAT
        };
        let (title, entries) = if kind == Kind::Refs {
            list(context, config, &args, format)?
        } else {
            if kind == Kind::Stash
                && context
                    .discover()?
                    .is_none_or(|repo| repo.work_tree.is_none())
            {
                return Err(io::Error::other("The stash view requires a working tree"));
            }
            let mut command: Vec<OsString> = if kind == Kind::Stash {
                vec!["stash".into(), "list".into()]
            } else {
                vec!["reflog".into(), "show".into()]
            };
            let format = if kind == Kind::Reflog {
                format!("{format}%x00%gD%x00%D%x00%gs")
            } else {
                format!("{format}%x00%gd")
            };
            command.extend([
                "--no-color".into(),
                "--no-show-signature".into(),
                "--no-notes".into(),
                format!("--format={format}").into(),
            ]);
            if kind == Kind::Reflog {
                command.push("--decorate=full".into());
            }
            // Only pass list-safe options. Git log also accepts options that write files.
            for arg in &args {
                let bytes = arg.as_bytes();
                if bytes
                    .strip_prefix(b"-")
                    .is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
                    || [b"--max-count=".as_slice(), b"--skip="]
                        .iter()
                        .any(|prefix| {
                            bytes
                                .strip_prefix(*prefix)
                                .is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
                        })
                    || (kind == Kind::Reflog
                        && matches!(
                            bytes,
                            b"--all" | b"--branches" | b"--remotes" | b"--single-worktree"
                        ))
                {
                    command.push(arg.clone());
                } else if kind == Kind::Reflog {
                    if bytes.starts_with(b"-") {
                        return Err(io::Error::other("Unsupported reflog option"));
                    }
                    command.extend(["--end-of-options".into(), arg.clone(), "--".into()]);
                    break;
                }
            }
            let decorated = config
                .values(b"reflog-view")
                .iter()
                .find_map(|word| word.strip_prefix(b"commit-title:"))
                .is_some_and(|settings| {
                    settings
                        .split(|&byte| byte == b',')
                        .any(|word| matches!(word, b"refs" | b"refs=yes"))
                });
            let decorations = if decorated && kind == Kind::Reflog {
                history_decorations(context, config)?
            } else {
                HashMap::new()
            };
            let output = git(context, &command)?;
            (
                String::new(),
                output
                    .split(|&byte| byte == b'\n')
                    .filter_map(|line| {
                        if kind == Kind::Reflog {
                            let mut parts = line.rsplitn(3, |&byte| byte == 0);
                            let subject = parts.next()?;
                            let refs = parts.next()?;
                            let mut item = entry(parts.next()?)?;
                            item.short = reflog_branch(refs);
                            item.subject = decorations.get(&item.oid).cloned().unwrap_or_default();
                            item.subject.push_str(&String::from_utf8_lossy(subject));
                            Some(item)
                        } else {
                            entry(line)
                        }
                    })
                    .collect(),
            )
        };
        let name_width = entries
            .iter()
            .map(|entry| cells::width(&entry.name))
            .max()
            .unwrap_or(0)
            .max(cells::width(&title));
        let author_width = entries
            .iter()
            .map(|entry| cells::width(&entry.author))
            .max()
            .unwrap_or(0);
        Ok(Self {
            kind,
            args,
            title,
            entries,
            name_width,
            author_width,
        })
    }

    fn selected(&self, position: usize) -> Option<&Entry> {
        self.entries
            .get(position.checked_sub(usize::from(self.kind == Kind::Refs))?)
    }

    fn rows(&self, config: &Config) -> Vec<Row> {
        let scope = format!("{}-view", self.kind.label());
        let columns = config.values(scope.as_bytes());
        let enabled = |name: &str, fallback| {
            let option = format!("{scope}-{name}");
            if let Some(value) = config.value(option.as_bytes()) {
                return !matches!(value, b"no" | b"false" | b"off" | b"0");
            }
            if columns.is_empty() {
                return fallback;
            }
            columns.iter().any(|word| {
                let mut fields = word.splitn(2, |&byte| byte == b':');
                fields.next() == Some(name.as_bytes())
                    && !matches!(
                        fields
                            .next()
                            .and_then(|settings| settings.split(|&b| b == b',').next()),
                        Some(b"no" | b"false" | b"off" | b"0")
                    )
            })
        };
        let width = |field: fn(&Entry) -> &str| {
            self.entries
                .iter()
                .map(|entry| field(entry).width())
                .max()
                .unwrap_or(0)
        };
        let author = width(|entry| &entry.author);
        let name = width(|entry| &entry.name).max(self.title.width());
        let mut rows = Vec::new();
        if self.kind == Kind::Refs {
            let padding = usize::from(enabled("id", false)) * 8
                + usize::from(enabled("date", true)) * 23
                + if enabled("author", true) {
                    author + 1
                } else {
                    0
                };
            rows.push(Row {
                oid: None,
                text: format!("{:padding$}{}", "", self.title),
            });
        }
        rows.extend(self.entries.iter().map(|entry| {
            let mut text = String::new();
            if enabled("id", self.kind == Kind::Reflog) {
                text.push_str(&entry.oid[..7]);
                text.push(' ');
            }
            if enabled("date", self.kind != Kind::Reflog) {
                text.push_str(&entry.date);
                text.push(' ');
            }
            if enabled("author", self.kind != Kind::Reflog) {
                text.push_str(&entry.author);
                text.extend(std::iter::repeat_n(' ', author - entry.author.width() + 1));
            }
            if self.kind == Kind::Refs {
                text.push_str(&entry.name);
                text.extend(std::iter::repeat_n(' ', name - entry.name.width() + 1));
            }
            text.push_str(&entry.subject);
            Row {
                oid: Some(entry.oid.clone()),
                text,
            }
        }));
        rows
    }
}

impl PaneState {
    pub(super) fn display_ref_row(&self, row: usize) -> String {
        let view = self.references.as_ref().unwrap();
        let entry = view.selected(row);
        let mut out = String::new();
        for column in &self.columns {
            let (text, natural) = match column.name.as_slice() {
                b"id" => (entry.map_or("", |entry| entry.oid.as_ref()), self.id_width),
                b"date" => (entry.map_or("", |entry| entry.date.as_str()), 22),
                b"author" => {
                    let author = entry.map_or("", |entry| entry.author.as_str());
                    cells::author(
                        &clean(author, self.tab_size),
                        column,
                        view.author_width,
                        &mut out,
                        &self.truncation,
                    );
                    continue;
                }
                b"ref" => (
                    entry.map_or(view.title.as_str(), |entry| entry.name.as_str()),
                    view.name_width,
                ),
                b"line-number" => {
                    self.path_line_number(
                        &mut out,
                        row + 1,
                        column.resolve(self.rows.len().to_string().len()),
                    );
                    continue;
                }
                b"commit-title" => {
                    if let Some(entry) = entry {
                        out.push_str(&clean(&entry.subject, self.tab_size));
                    }
                    continue;
                }
                _ => continue,
            };
            cells::field(
                &mut out,
                &clean(text, self.tab_size),
                column.resolve(natural),
                false,
                "",
            );
            if entry.is_none() && column.name == b"ref" {
                break;
            }
        }
        out.trim_end().to_owned()
    }

    pub(super) fn configure_reference_history(
        &mut self,
        context: &Context,
        config: &Config,
    ) -> io::Result<()> {
        let Some(revision) = &self.reference_history_revision else {
            return Ok(());
        };
        let options = HistoryOptions::from_config(config);
        let (mut parser, args) =
            History::command(options.clone(), &[revision.clone(), "--".into()], false);
        if options.refs {
            parser.decorations = history_refs(context, config, Some(&mut parser))?;
        }
        self.history = Some(parser);
        self.source = Source::Git { args, stdin: false };
        Ok(())
    }

    pub(super) fn reference_name(&self) -> Option<&str> {
        let view = self.references.as_ref()?;
        match view.kind {
            Kind::Refs if self.position == 0 => Some(&view.title),
            Kind::Refs => None,
            _ => view
                .selected(self.position)
                .map(|entry| entry.name.as_str()),
        }
    }

    pub(super) fn reference_key(&self) -> Option<&OsStr> {
        self.references
            .as_ref()?
            .selected(self.position)
            .map(|entry| entry.key.as_os_str())
    }

    pub(super) fn reference_variable(&self, variable: &[u8]) -> Option<OsString> {
        let view = self.references.as_ref()?;
        let entry = view.selected(self.position);
        if view.kind == Kind::Stash && variable == b"stash" {
            return Some(entry.map_or_else(OsString::new, |entry| entry.key.clone()));
        }
        if view.kind == Kind::Reflog && variable == b"branch" {
            return Some(entry.map_or_else(OsString::new, |entry| entry.short.clone()));
        }
        if view.kind != Kind::Refs {
            return None;
        }
        let short = entry.map_or(OsStr::new(""), |entry| entry.short.as_os_str());
        let full = entry.map_or(b"".as_slice(), |entry| entry.key.as_bytes());
        let value = match variable {
            b"ref" | b"refname" => short,
            b"head" => {
                return Some(entry.map_or_else(OsString::new, |entry| entry.oid.as_ref().into()))
            }
            b"branch" if full.starts_with(b"refs/heads/") => short,
            b"tag" if full.starts_with(b"refs/tags/") => short,
            b"remote" if full.starts_with(b"refs/remotes/") => {
                OsStr::from_bytes(short.as_bytes().split(|&byte| byte == b'/').next().unwrap())
            }
            b"branch" if full.starts_with(b"refs/remotes/") => OsStr::from_bytes(
                short
                    .as_bytes()
                    .splitn(2, |&byte| byte == b'/')
                    .nth(1)
                    .unwrap_or_default(),
            ),
            b"tag" | b"branch" | b"remote" => OsStr::new(""),
            _ => return None,
        };
        Some(value.into())
    }
}

impl Browser {
    pub(super) fn reference_diff_source(&self, kind: Kind, oid: &str) -> Source {
        let mut args: Vec<OsString> = if kind == Kind::Stash {
            [
                "stash",
                "show",
                "--patch-with-stat",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
            ]
            .into_iter()
            .map(Into::into)
            .collect()
        } else {
            SHOW_ARGS.iter().map(Into::into).collect()
        };
        // Git diff options can request file output or invoke external programs.
        if let Some(context) = self
            .config
            .value(b"diff-context")
            .and_then(|bytes| std::str::from_utf8(bytes).ok()?.parse::<u32>().ok())
        {
            args.push(format!("-U{context}").into());
        }
        args.extend(["--end-of-options".into(), oid.into(), "--".into()]);
        Source::Git { args, stdin: false }
    }

    pub(super) fn open_references(
        &mut self,
        kind: Kind,
        args: Vec<OsString>,
        line: Option<usize>,
    ) -> io::Result<()> {
        self.replace_references(kind, args, line, false)
    }

    fn replace_references(
        &mut self,
        kind: Kind,
        args: Vec<OsString>,
        line: Option<usize>,
        preserve_key: bool,
    ) -> io::Result<()> {
        let selection = self.panes[0]
            .as_ref()
            .filter(|pane| preserve_key && pane.label == kind.label())
            .and_then(PaneState::reference_key);
        let references = References::read(&self.context, &self.config, kind, args)?;
        let mut pane = PaneState::new(kind.label(), Format::Text, Source::Input);
        pane.rows = references.rows(&self.config);
        // Reflog selectors are ordinal and can be reused when new entries arrive.
        let selected = selection.filter(|_| kind == Kind::Refs).and_then(|key| {
            references
                .entries
                .iter()
                .position(|item| item.key == key)
                .map(|i| i + 1)
        });
        pane.position = selected
            .or(line)
            .unwrap_or(0)
            .min(pane.rows.len().saturating_sub(1));
        pane.center_reference = kind == Kind::Refs && line.is_some();
        pane.references = Some(references);
        self.panes = [Some(pane), None];
        self.status_parent = None;
        self.focus = 0;
        self.zoom = false;
        self.linked_oid = None;
        self.previous_detail = None;
        Ok(())
    }

    pub(super) fn refresh_references_after_command(&mut self) -> io::Result<()> {
        self.reload_references(false)?;
        Ok(())
    }

    pub(super) fn refresh_references(&mut self) -> io::Result<bool> {
        self.reload_references(true)
    }

    fn reload_references(&mut self, preserve_key: bool) -> io::Result<bool> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        let Some(view) = &pane.references else {
            return Ok(false);
        };
        let linked = self.linked_oid.is_some();
        let previous = pane.top;
        self.replace_references(
            view.kind,
            view.args.clone(),
            Some(pane.position),
            preserve_key,
        )?;
        let pane = self.panes[0].as_mut().unwrap();
        pane.top = previous;
        pane.center_reference = false;
        if linked {
            self.open_diff(false)?;
        }
        Ok(true)
    }

    pub(super) fn references_history(&mut self, standalone: bool) -> io::Result<bool> {
        let Some(pane) = self.panes[0].as_ref() else {
            return Ok(false);
        };
        let Some(view) = &pane.references else {
            return Ok(false);
        };
        if view.kind == Kind::Stash {
            return Ok(false);
        }
        let revision = if standalone {
            OsString::from("HEAD")
        } else if view.kind == Kind::Refs && pane.position == 0 {
            OsString::from("--all")
        } else if let Some(entry) = view.selected(pane.position) {
            OsString::from(entry.oid.as_ref())
        } else {
            return Ok(true);
        };
        let mut history =
            PaneState::new("main", Format::History, git_source(&[], Vec::new(), false));
        history.reference_history_revision = Some(revision);
        history.configure_reference_history(&self.context, &self.config)?;
        if let Source::Git { args, .. } = &history.source {
            history.command = Some(self.start(self.context.read_only_command(args))?);
        }
        self.start_local_changes(&mut history, None)?;
        self.panes[1] = Some(history);
        self.linked_oid = None;
        if self.config.enabled(b"focus-child", true) {
            self.focus = 1;
        }
        self.zoom = standalone;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_diff_inserts_snapshot_refs_for_each_commit() {
        let data = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa HEAD\naaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa refs/heads/zzz\naaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa refs/heads/main\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb refs/tags/v1\n";
        let refs = Context::parse_refs(data).unwrap();
        let mut pane = PaneState::new("diff", Format::Diff, Source::Input);
        pane.batch(b"commit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\ncommit bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n");
        apply_diff_refs(&mut pane, &refs, b"refs/heads/main\n", &Config::default());
        assert_eq!(pane.rows[1].text, "Refs: [main], [zzz]");
        assert_eq!(pane.rows[3].text, "Refs: <v1>");
        assert_eq!(pane.diff_has_tags, Some(true));
    }

    #[test]
    fn descending_numeric_ref_suffixes_follow_tig_order() {
        let mut labels = [b"ref-1".as_slice(), b"ref-9", b"ref-10", b"ref-9.1"];
        labels.sort_by(|a, b| ref_order(a, b));
        assert_eq!(
            labels,
            [b"ref-10".as_slice(), b"ref-9.1", b"ref-9", b"ref-1"]
        );
    }
}
