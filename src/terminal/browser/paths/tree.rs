// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::git::NulFrames;
use std::collections::HashMap;

#[derive(Default)]
enum Field {
    #[default]
    Path,
    Author,
    Date,
    FirstPath,
}

#[derive(Default)]
pub(super) struct Notes {
    frames: NulFrames,
    field: Field,
    author: String,
    date: String,
    pending: HashMap<Vec<u8>, usize>,
}

impl Notes {
    pub(super) fn start(entries: &[Option<Entry>]) -> Self {
        let pending = entries
            .iter()
            .enumerate()
            .filter_map(|(row, entry)| {
                let entry = entry.as_ref()?;
                (entry.path != "..").then(|| (entry.path.as_bytes().to_vec(), row))
            })
            .collect();
        Self {
            pending,
            ..Self::default()
        }
    }

    pub(super) fn batch(&mut self, bytes: &[u8], notes: &mut [Option<(String, String)>]) -> bool {
        let Self {
            frames,
            field,
            author,
            date,
            pending,
        } = self;
        frames.push(bytes, |record| match field {
            Field::Author => {
                if let Some(name) = record.strip_prefix(b"A") {
                    *author = String::from_utf8_lossy(name).into_owned();
                    *field = Field::Date;
                }
            }
            Field::Date => {
                let text = String::from_utf8_lossy(record);
                *date = match (text.get(..16), text.get(19..)) {
                    (Some(date), Some(zone)) => format!("{date}{zone}"),
                    _ => text.into_owned(),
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
                        notes[row] = Some((author.clone(), date.clone()));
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

#[cfg(test)]
mod tests {
    use super::*;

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
            b"\0AAlice\x002026-11-01 15:01:33 +0800\0\ndir/file\n",
            &mut rows
        ));
        assert!(!notes.batch(b"\xff\0", &mut rows));
        assert!(notes.batch(
            b"\0\0ADana\x002025-01-02 18:32:11 -0500\0\ndir/file\n\xff\0other\0",
            &mut rows
        ));
        assert_eq!(
            rows[0],
            Some(("Alice".into(), "2026-11-01 15:01 +0800".into()))
        );
        assert_eq!(rows[1], rows[0]);
        assert_eq!(rows[2].as_ref().unwrap().0, "Dana");
    }
}
