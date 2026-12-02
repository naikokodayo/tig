// SPDX-License-Identifier: GPL-3.0-or-later
use crate::platform::OsStringExt;
use std::ffi::OsString;

pub(super) const SHOW_ARGS: &[&str] = &[
    "show",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--pretty=fuller",
    "--decorate=short",
    "--root",
    "--patch-with-stat",
];

pub(super) fn refs(decoration: &str, formats: &[Vec<u8>]) -> String {
    let mut refs = decoration
        .strip_suffix(')')
        .unwrap_or(decoration)
        .split(", ")
        .map(|name| {
            if let Some(tag) = name.strip_prefix("tag: ") {
                (3, "tag", tag, ("<", ">"))
            } else if let Some(head) = name.strip_prefix("HEAD -> ") {
                (0, "branch", head, ("[", "]"))
            } else if name.contains('/') {
                (2, "remote", name, ("{", "}"))
            } else {
                (1, "branch", name, ("[", "]"))
            }
        })
        .collect::<Vec<_>>();
    refs.sort_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| {
            if a.0 == 1 {
                a.2.cmp(b.2)
            } else {
                std::cmp::Ordering::Equal
            }
        })
    });
    refs.into_iter()
        .filter_map(|(_, kind, name, fallback)| {
            let (left, right) = formats
                .iter()
                .rev()
                .find_map(|word| {
                    let index = word
                        .windows(kind.len())
                        .position(|part| part == kind.as_bytes())?;
                    let (left, right) = (&word[..index], &word[index + kind.len()..]);
                    Some((
                        std::str::from_utf8(left).ok()?,
                        std::str::from_utf8(right).ok()?,
                    ))
                })
                .unwrap_or(fallback);
            (left != "hide:" || !right.is_empty()).then(|| format!("{left}{name}{right}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// --long identifies exact tags without a separate lookup. Tig omits their description.
pub(super) fn describe(text: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(text.strip_suffix(b"\n").unwrap_or(text)).ok()?;
    let (tag_distance, hash) = text.rsplit_once("-g")?;
    let (_, distance) = tag_distance.rsplit_once('-')?;
    (distance.parse::<usize>().ok()? > 0
        && !hash.is_empty()
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(text)
}

pub(super) fn commit(line: &[u8]) -> Option<&str> {
    let oid = line
        .strip_prefix(b"commit ")?
        .split(|b| b.is_ascii_whitespace())
        .next()?;
    let oid = oid.strip_prefix(b"-").unwrap_or(oid);
    ((4..=64).contains(&oid.len()) && oid.iter().all(u8::is_ascii_hexdigit))
        .then(|| std::str::from_utf8(oid).unwrap())
}

#[derive(Default)]
pub(super) struct Patch {
    commits: Vec<Commit>,
}

#[derive(Default)]
struct Commit {
    oid: Option<String>,
    start: usize,
    stat: Vec<usize>,
    files: Vec<File>,
}

struct File {
    start: usize,
    old: Option<OsString>,
    new: Option<OsString>,
    lines: Vec<(usize, bool, usize)>,
    hunk: Option<[(usize, usize); 2]>,
    hunks: Vec<(usize, usize)>,
    combined: Option<(usize, usize)>,
}

impl Patch {
    pub(super) fn insert_row(&mut self, row: usize) {
        let shift = |index: &mut usize| *index += usize::from(*index >= row);
        for commit in &mut self.commits {
            shift(&mut commit.start);
            commit.stat.iter_mut().for_each(shift);
            for file in &mut commit.files {
                shift(&mut file.start);
                file.lines.iter_mut().for_each(|(index, _, _)| shift(index));
                file.hunks.iter_mut().for_each(|(index, _)| shift(index));
            }
        }
    }

    pub(super) fn read(&mut self, row: usize, line: &[u8]) {
        let oid = commit(line);
        if self.commits.is_empty() || oid.is_some() {
            self.commits.push(Commit {
                oid: oid.map(str::to_owned),
                start: row,
                ..Commit::default()
            });
        }
        let patch = self.commits.last_mut().unwrap();
        let header = line
            .strip_prefix(b"diff --git ")
            .map(same_path_header)
            .or_else(|| {
                line.strip_prefix(b"diff --cc ")
                    .or_else(|| line.strip_prefix(b"diff --combined "))
                    .map(|path| pathname(path, b""))
            });
        if let Some(path) = header {
            patch.files.push(File {
                start: row,
                old: path.clone(),
                new: path,
                lines: Vec::new(),
                hunk: None,
                hunks: Vec::new(),
                combined: None,
            });
        } else if let Some(file) = patch.files.last_mut() {
            if let Some(range) = line.strip_prefix(b"@@ ") {
                file.hunk = hunk(range);
                if let Some([_, (start, _)]) = file.hunk {
                    file.hunks.push((row, start));
                }
            } else if let Some(range) = line.strip_prefix(b"@@@ ") {
                file.combined = range
                    .split(|&byte| byte == b' ')
                    .take_while(|field| *field != b"@@@")
                    .find_map(|value| hunk_range(value, b'+'))
                    .filter(|&(_, remaining)| remaining != 0);
                if let Some((start, _)) = file.combined {
                    file.hunks.push((row, start));
                }
            } else if let Some((number, remaining)) = &mut file.combined {
                if !line.starts_with(b"-")
                    && !line.starts_with(b" -")
                    && line.first().is_some_and(|byte| matches!(byte, b' ' | b'+'))
                {
                    file.lines.push((row, false, *number));
                    *number += 1;
                    *remaining -= 1;
                    if *remaining == 0 {
                        file.combined = None;
                    }
                }
            } else if let Some(ranges) = &mut file.hunk {
                let sides = match line.first() {
                    Some(b'-') => [true, false],
                    Some(b'+') => [false, true],
                    Some(b' ') => [true, true],
                    _ => return,
                };
                let old = sides[0] && !sides[1];
                if sides
                    .iter()
                    .zip(ranges.iter())
                    .all(|(&used, &(_, remaining))| !used || remaining > 0)
                {
                    file.lines.push((row, old, ranges[usize::from(!old)].0));
                    for (used, (number, remaining)) in sides.into_iter().zip(ranges.iter_mut()) {
                        if used {
                            *number = number.saturating_add(1);
                            *remaining -= 1;
                        }
                    }
                }
                if ranges.iter().all(|&(_, remaining)| remaining == 0) {
                    file.hunk = None;
                }
            } else if let Some(path) = line.strip_prefix(b"--- ") {
                file.old = pathname(path, b"a/");
            } else if let Some(path) = line.strip_prefix(b"+++ ") {
                file.new = pathname(path, b"b/");
            } else if let Some(path) = line.strip_prefix(b"rename from ") {
                file.old = pathname(path, b"");
            } else if let Some(path) = line.strip_prefix(b"rename to ") {
                file.new = pathname(path, b"");
            }
        } else if stat_entry(line) {
            patch.stat.push(row);
        }
    }

    fn at(&self, row: usize) -> Option<&Commit> {
        self.commits.get(
            self.commits
                .partition_point(|commit| commit.start <= row)
                .checked_sub(1)?,
        )
    }

    pub(super) fn editor_location(&self, row: usize) -> Option<(&OsString, Option<usize>)> {
        let commit = self.at(row)?;
        if let Ok(index) = commit.stat.binary_search(&row) {
            return Some((commit.files.get(index)?.new.as_ref()?, None));
        }
        let file = commit.files.get(
            commit
                .files
                .partition_point(|file| file.start <= row)
                .checked_sub(1)?,
        )?;
        let line = file
            .hunks
            .partition_point(|(start, _)| *start <= row)
            .checked_sub(1)
            .and_then(|index| {
                let (start, number) = file.hunks[index];
                let end = file
                    .lines
                    .partition_point(|(previous, _, _)| *previous < row);
                let number = file.lines[..end]
                    .iter()
                    .rev()
                    .take_while(|(previous, _, _)| *previous > start)
                    .find(|(_, old, _)| !old)
                    .map_or(number, |(_, _, line)| line + 1);
                (number != 0).then_some(number)
            });
        Some((file.new.as_ref()?, line))
    }

    pub(super) fn file_at(&self, row: usize) -> Option<&std::ffi::OsStr> {
        let commit = self.at(row)?;
        let index = commit
            .files
            .partition_point(|file| file.start <= row)
            .checked_sub(1)?;
        let file = &commit.files[index];
        file.new.as_deref().or(file.old.as_deref())
    }

    pub(super) fn reload_anchor(
        &self,
        row: usize,
        deleted: impl Fn(usize) -> bool,
    ) -> Option<(OsString, usize)> {
        let commit = self.at(row)?;
        let file = commit.files.iter().rev().find(|file| file.start <= row)?;
        let &(header, line) = file
            .hunks
            .iter()
            .rev()
            .find(|&&(header, _)| header <= row)?;
        let distance = (header + 1..row).filter(|&row| !deleted(row)).count();
        Some((file.new.clone()?, line.saturating_add(distance)))
    }

    pub(super) fn restore_row(
        &self,
        path: &std::ffi::OsStr,
        target: usize,
        total: usize,
        deleted: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let (commit_index, commit, index, file) =
            self.commits
                .iter()
                .enumerate()
                .rev()
                .find_map(|(commit_index, commit)| {
                    commit
                        .files
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, file)| file.new.as_deref() == Some(path))
                        .map(|(index, file)| (commit_index, commit, index, file))
                })?;
        let end = commit
            .files
            .get(index + 1)
            .map(|next| next.start)
            .or_else(|| self.commits.get(commit_index + 1).map(|next| next.start))
            .unwrap_or(total);
        for (i, &(header, mut line)) in file.hunks.iter().enumerate() {
            let end = file.hunks.get(i + 1).map_or(end, |next| next.0);
            for row in header + 1..end {
                if line == target {
                    return Some(row);
                }
                if !deleted(row) {
                    line = line.saturating_add(1);
                }
            }
        }
        None
    }

    pub(super) fn is_deleted(text: &str) -> bool {
        text.starts_with('-')
    }

    pub(super) fn commit_at(&self, row: usize) -> Option<&str> {
        self.at(row)?.oid.as_deref()
    }

    pub(super) fn jump(&self, row: usize) -> Option<usize> {
        let commit = self.at(row)?;
        let index = commit.stat.binary_search(&row).ok()?;
        Some(commit.files.get(index)?.start)
    }

    pub(super) fn origin(&self, row: usize) -> Option<(String, &OsString, usize)> {
        let mut oid = self.at(row)?.oid.clone()?;
        let (path, old, line) = self.line_location(row)?;
        if old {
            oid.push('^');
        }
        Some((oid, path, line))
    }

    pub(super) fn line_location(&self, row: usize) -> Option<(&OsString, bool, usize)> {
        let commit = self.at(row)?;
        let (file, old, number) = if let Ok(index) = commit.stat.binary_search(&row) {
            (commit.files.get(index)?, false, 1)
        } else {
            let file = commit.files.get(
                commit
                    .files
                    .partition_point(|file| file.start <= row)
                    .checked_sub(1)?,
            )?;
            let index = file
                .lines
                .binary_search_by_key(&row, |&(row, _, _)| row)
                .ok()?;
            let (_, old, number) = file.lines[index];
            (file, old, number)
        };
        let path = if old {
            file.old.as_ref()
        } else {
            file.new.as_ref()
        }?;
        Some((path, old, number.saturating_sub(1)))
    }
}

fn stat_entry(line: &[u8]) -> bool {
    let Some(sep) = line.iter().rposition(|&b| b == b'|') else {
        return false;
    };
    let value = line[sep + 1..].trim_ascii();
    line.starts_with(b" ")
        && !line.starts_with(b"    ")
        && (value == b"Bin"
            || value.starts_with(b"Bin ")
            || value == b"Unmerged"
            || (value.first().is_some_and(u8::is_ascii_digit)
                && value
                    .iter()
                    .all(|b| b.is_ascii_digit() || matches!(b, b' ' | b'+' | b'-'))))
}

pub(super) fn hunk(range: &[u8]) -> Option<[(usize, usize); 2]> {
    let mut fields = range.split(|&byte| byte == b' ');
    let old = hunk_range(fields.next()?, b'-')?;
    let new = hunk_range(fields.next()?, b'+')?;
    (fields.next() == Some(b"@@")).then_some([old, new])
}

fn hunk_range(value: &[u8], sign: u8) -> Option<(usize, usize)> {
    let text = std::str::from_utf8(value.strip_prefix(&[sign])?).ok()?;
    let (start, len) = text.split_once(',').unwrap_or((text, "1"));
    Some((start.parse().ok()?, len.parse().ok()?))
}

fn same_path_header(header: &[u8]) -> Option<OsString> {
    // Identical paths have the same quoted length, including Git's a/ and b/ prefixes.
    let (left, right) = header.split_at(header.len() / 2);
    let right = right.strip_prefix(b" ")?;
    if left == right {
        return pathname(right, b"");
    }
    let old = pathname(left, b"a/")?;
    let new = pathname(right, b"b/")?;
    (old == new).then_some(new)
}

pub(super) fn pathname(path: &[u8], prefix: &[u8]) -> Option<OsString> {
    if path == b"/dev/null" {
        return None;
    }
    let decoded;
    let path = if let Some(quoted) = path.strip_prefix(b"\"") {
        let mut buf = Vec::new();
        let mut bytes = quoted.iter().copied();
        loop {
            match bytes.next()? {
                b'"' => break,
                b'\\' => buf.push(match bytes.next()? {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    b'a' => 7,
                    b'b' => 8,
                    b'v' => 11,
                    b'f' => 12,
                    b'\\' => b'\\',
                    b'"' => b'"',
                    first @ b'0'..=b'3' => {
                        let second = bytes.next()?;
                        let third = bytes.next()?;
                        if !(b'0'..=b'7').contains(&second) || !(b'0'..=b'7').contains(&third) {
                            return None;
                        }
                        (first - b'0') * 64 + (second - b'0') * 8 + (third - b'0')
                    }
                    _ => return None,
                }),
                byte => buf.push(byte),
            }
        }
        decoded = buf;
        &decoded
    } else {
        path.strip_suffix(b"\t").unwrap_or(path)
    };
    let path = path.strip_prefix(prefix).unwrap_or(path);
    (!path.is_empty() && !path.contains(&0)).then(|| OsString::from_vec(path.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn describe_omits_exact_tags_and_preserves_ref_order_after_filtering() {
        assert_eq!(describe(b"v1.0-13-g5cb3412\n"), Some("v1.0-13-g5cb3412"));
        assert_eq!(describe(b"v1.0-0-g5cb3412\n"), None);
        assert_eq!(describe(b""), None);
        assert_eq!(
            refs(
                "HEAD -> main, zzz, origin/main, aaa, tag: v1)",
                &[b"hide:remote".to_vec()]
            ),
            "[main], [aaa], [zzz], <v1>"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stat_jump_and_hunk_origins_preserve_git_path_bytes() {
        let mut patch = Patch::default();
        let input = b"commit 1234567890123456789012345678901234567890\n \"x\\377\" | 3 ++-\n\ndiff --git \"a/x\\377\" \"b/x\\377\"\n--- \"a/x\\377\"\n+++ \"b/x\\377\"\n@@ -2,2 +5,3 @@\n-old\n+new\n+details\n same\n\\ No newline at end of file";
        for (row, line) in input.split(|&b| b == b'\n').enumerate() {
            patch.read(row, line);
        }
        assert_eq!(patch.jump(1), Some(3));
        assert_eq!(patch.editor_location(1).unwrap().1, None);
        assert_eq!(patch.editor_location(6).unwrap().1, Some(5));
        assert_eq!(patch.editor_location(7).unwrap().1, Some(5));
        assert_eq!(patch.editor_location(9).unwrap().1, Some(6));
        let (oid, path, line) = patch.origin(7).unwrap();
        assert!(oid.ends_with('^'));
        assert_eq!((path.as_bytes(), line), (&b"x\xff"[..], 1));
        assert_eq!(patch.origin(10).unwrap().2, 6);
        let lines: Vec<_> = input.split(|&b| b == b'\n').collect();
        let deleted = |row: usize| lines[row].starts_with(b"-");
        let (path, line) = patch.reload_anchor(8, deleted).unwrap();
        assert_eq!(line, 5);
        assert_eq!(
            patch.restore_row(&path, line, lines.len(), deleted),
            Some(7)
        );
        assert!(patch.origin(11).is_none());
    }

    #[test]
    fn combined_diff_editor_uses_worktree_lines() {
        let mut patch = Patch::default();
        for (row, line) in b"diff --cc conflict
--- a/conflict
+++ b/conflict
@@@ -1,3 -1,2 +4,3 @@@ context
--old
++new
 +newer
  same"
            .split(|&byte| byte == b'\n')
            .enumerate()
        {
            patch.read(row, line);
        }
        assert_eq!(patch.editor_location(4).unwrap().1, Some(4));
        assert_eq!(patch.editor_location(5).unwrap().1, Some(4));
        assert_eq!(patch.editor_location(7).unwrap().1, Some(6));
    }
}

pub(super) fn view_cells(text: &str) -> (&'static str, Vec<&str>) {
    if stat_entry(text.as_bytes())
        && let Some(pipe) = text.rfind('|')
    {
        let (name, mut rest) = text.split_at(pipe);
        let mut cells = vec![name];
        let boundaries: &[char] = if rest.contains("Bin") {
            &['B', ' ', '-', ' ', 'b']
        } else {
            &['+', '-']
        };
        for &boundary in boundaries {
            if let Some(index) = rest.find(boundary) {
                let (cell, tail) = rest.split_at(index);
                if !cell.is_empty() {
                    cells.push(cell);
                }
                rest = tail;
            }
        }
        if !rest.is_empty() {
            cells.push(rest);
        }
        return ("diff-stat", cells);
    }
    let kind = if commit(text.as_bytes()).is_some() {
        "commit"
    } else if text == "---" {
        "diff-start"
    } else if text.starts_with("diff --") {
        "diff-header"
    } else if text.starts_with("Author:") || text.starts_with("Date:") {
        ""
    } else {
        "default"
    };
    (kind, vec![text])
}
