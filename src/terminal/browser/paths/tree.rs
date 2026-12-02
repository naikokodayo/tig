// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::git::NulFrames;
use std::collections::HashMap;

#[derive(Default)]
enum Field {
    #[default]
    Path,
    Author,
    Committer,
    Date,
    FirstPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Note {
    pub oid: String,
    pub author: String,
    pub committer: String,
    pub timestamp: i64,
    pub date: String,
}

#[derive(Default)]
pub(super) struct Notes {
    frames: NulFrames,
    field: Field,
    note: Note,
    pending: HashMap<Vec<u8>, usize>,
}

impl Notes {
    pub(super) fn start(entries: &[Option<Entry>], directory_len: usize, quote_high: bool) -> Self {
        let pending = entries
            .iter()
            .enumerate()
            .filter_map(|(row, entry)| {
                let entry = entry.as_ref()?;
                (entry.path != ".."
                    && (directory_len == 0 || !display_name(&entry.path, 0, quote_high).1))
                    .then(|| (entry.path.as_bytes().to_vec(), row))
            })
            .collect();
        Self {
            pending,
            ..Self::default()
        }
    }

    pub(super) fn batch(&mut self, bytes: &[u8], notes: &mut [Option<Note>]) -> bool {
        let Self {
            frames,
            field,
            note,
            pending,
        } = self;
        frames.push(bytes, |record| match field {
            Field::Author => {
                if let Some(name) = record.strip_prefix(b"A") {
                    let header = String::from_utf8_lossy(name);
                    let (oid, author) = header.split_once(' ').unwrap_or_default();
                    note.oid = oid.into();
                    note.author = author.into();
                    *field = Field::Committer;
                }
            }
            Field::Committer => {
                note.committer = String::from_utf8_lossy(record).into_owned();
                *field = Field::Date;
            }
            Field::Date => {
                let text = String::from_utf8_lossy(record);
                let (stamp, text) = text.split_once(' ').unwrap_or_default();
                note.timestamp = stamp.parse().unwrap_or_default();
                note.date = match (text.get(..16), text.get(19..)) {
                    (Some(date), Some(zone)) => format!("{date}{zone}"),
                    _ => text.into(),
                };
                *field = Field::FirstPath;
            }
            Field::Path | Field::FirstPath if record.is_empty() => *field = Field::Author,
            Field::Path | Field::FirstPath => {
                let mut path = if matches!(field, Field::FirstPath) {
                    record.strip_prefix(b"\n").unwrap_or(record)
                } else {
                    record
                };
                *field = Field::Path;
                loop {
                    if let Some(row) = pending.remove(path) {
                        notes[row] = Some(note.clone());
                    }
                    let Some(separator) = path.iter().rposition(|&byte| byte == b'/') else {
                        break;
                    };
                    path = &path[..separator];
                }
            }
        });
        pending.is_empty()
    }
}

pub(super) fn display_name(path: &OsStr, prefix: usize, quote_high: bool) -> (String, bool) {
    let bytes = path.as_bytes();
    let valid_utf8 = std::str::from_utf8(bytes).is_ok();
    if !bytes
        .iter()
        .any(|&b| b < 32 || b == 127 || b == b'"' || b == b'\\' || quote_high && b >= 128)
        && valid_utf8
    {
        return (
            String::from_utf8_lossy(&bytes[prefix..]).into_owned(),
            false,
        );
    }
    let mut name = vec![b'"'];
    for &byte in bytes {
        let escaped = match byte {
            b'\n' => b'n',
            b'\r' => b'r',
            b'\t' => b't',
            b'\\' | b'"' => byte,
            7 => b'a',
            8 => b'b',
            11 => b'v',
            12 => b'f',
            _ => {
                if byte < 32 || byte == 127 || byte >= 128 && (quote_high || !valid_utf8) {
                    name.extend(format!("\\{byte:03o}").bytes());
                } else {
                    name.push(byte);
                }
                continue;
            }
        };
        name.extend([b'\\', escaped]);
    }
    name.push(b'"');
    (String::from_utf8_lossy(&name[prefix..]).into_owned(), true)
}

impl PaneState {
    pub(in crate::terminal::browser) fn sort_tree(&mut self, change_field: bool) {
        let view = self.paths.as_mut().unwrap();
        if change_field {
            view.tree_sort = (view.tree_sort + 1) % 7;
        } else {
            view.tree_reverse = !view.tree_reverse;
        }
        let start = 1 + usize::from(!view.path.is_empty());
        let mut order: Vec<_> = (start..self.rows.len()).collect();
        let note = |row: usize| view.tree_notes.get(row).and_then(Option::as_ref);
        let mode = |row: usize| match self.rows[row].text.as_bytes().first() {
            Some(b'd') => 0o40000,
            Some(b'l') => 0o120000,
            Some(b'm') => 0o160000,
            _ if self.rows[row].text.as_bytes().get(3) == Some(&b'x') => 0o100755,
            _ => 0o100644,
        };
        let size = |row: usize| self.rows[row].text.split('\0').nth(1)?.parse::<u64>().ok();
        let path = |row: usize| view.entries[row].as_ref().unwrap().path.as_bytes();
        order.sort_by(|&a, &b| {
            let cmp = match view.tree_sort {
                0 => view.tree_numbers[a].cmp(&view.tree_numbers[b]),
                1 => mode(a).cmp(&mode(b)),
                2 => note(a).map(|n| &n.author).cmp(&note(b).map(|n| &n.author)),
                3 => note(a)
                    .map(|n| &n.committer)
                    .cmp(&note(b).map(|n| &n.committer)),
                4 => size(b)
                    .is_some()
                    .cmp(&size(a).is_some())
                    .then_with(|| size(a).cmp(&size(b))),
                5 => note(a)
                    .map(|n| n.timestamp)
                    .cmp(&note(b).map(|n| n.timestamp)),
                _ => (mode(a) != 0o40000).cmp(&(mode(b) != 0o40000)),
            }
            .then_with(|| path(a).cmp(path(b)));
            if view.tree_reverse {
                cmp.reverse()
            } else {
                cmp
            }
        });
        if view.tree_notes.len() < self.rows.len() {
            view.tree_notes.resize(self.rows.len(), None);
        }
        let mut rows: Vec<_> = self
            .rows
            .drain(start.min(self.rows.len())..)
            .map(Some)
            .collect();
        let mut entries: Vec<_> = view
            .entries
            .drain(start.min(view.entries.len())..)
            .collect();
        let mut notes: Vec<_> = view
            .tree_notes
            .drain(start.min(view.tree_notes.len())..)
            .collect();
        let numbers: Vec<_> = view
            .tree_numbers
            .drain(start.min(view.tree_numbers.len())..)
            .collect();
        for index in order {
            let index = index - start;
            self.rows.push(rows[index].take().unwrap());
            view.entries.push(entries[index].take());
            view.tree_notes.push(notes[index].take());
            view.tree_numbers.push(numbers[index]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn tree_quotes_display_bytes_without_changing_the_selected_path() {
        let path = OsStr::from_bytes(b"dir/a\xff");
        assert_eq!(display_name(path, 4, true), ("/a\\377\"".into(), true));
        assert_eq!(display_name(path, 4, false), ("/a\\377\"".into(), true));
        assert_eq!(path.as_bytes(), b"dir/a\xff");
        assert_eq!(
            display_name(OsStr::new("dir/测试"), 4, false),
            ("测试".into(), false)
        );
    }

    #[test]
    fn first_commit_for_file_and_directory_wins_across_batches() {
        let mut notes = Notes {
            pending: [
                (b"dir".to_vec(), 0),
                (b"dir/file\n\xff".to_vec(), 1),
                (b"other".to_vec(), 2),
            ]
            .into(),
            ..Notes::default()
        };
        let mut rows = [None, None, None];
        assert!(!notes.batch(
            b"\0Aabc Alice\0Alice\0-2 2026-11-01 15:01:33 +0800\0\ndir/file\n",
            &mut rows
        ));
        assert!(!notes.batch(b"\xff\0", &mut rows));
        assert!(notes.batch(
            b"\0\0Adef Dana\0Dana\0-3 2025-01-02 18:32:11 -0500\0\ndir/file\n\xff\0other\0",
            &mut rows
        ));
        assert_eq!(rows[0].as_ref().unwrap().date, "2026-11-01 15:01 +0800");
        assert_eq!(rows[0].as_ref().unwrap().timestamp, -2);
        assert_eq!(rows[0].as_ref().unwrap().oid, "abc");
        assert_eq!(rows[1], rows[0]);
        assert_eq!(rows[2].as_ref().unwrap().author, "Dana");
    }
}
