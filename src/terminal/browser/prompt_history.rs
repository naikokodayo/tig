// SPDX-License-Identifier: GPL-3.0-or-later
use crate::config::Config;
use crate::platform::PrivateOpenOptions;
use std::{
    collections::{HashSet, VecDeque},
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct History {
    path: Option<PathBuf>,
    limit: usize,
    discarded: usize,
    entries: VecDeque<Vec<u8>>,
}

impl History {
    pub(super) fn load(config: &Config, cwd: &Path) -> Self {
        let Some(size) = config.value(b"history-size") else {
            return Self::default();
        };
        let limit = std::str::from_utf8(size)
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|size| *size <= 1024)
            .unwrap_or(500);
        if limit == 0 {
            return Self::default();
        }

        let home = crate::platform::home_directory()
            .filter(|home| !home.as_os_str().is_empty())
            .map(|home| cwd.join(home));
        let primary = if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|xdg| !xdg.is_empty())
        {
            let dir = cwd.join(xdg).join("tig");
            let _ = fs::create_dir(&dir);
            Some(dir.join("history"))
        } else {
            home.as_ref()
                .map(|home| home.join(".local/share/tig/history"))
        };
        let path = primary
            .filter(|path| {
                OpenOptions::new()
                    .read(true)
                    .append(true)
                    .create(true)
                    .private_nonblocking()
                    .open(path)
                    .and_then(|file| file.metadata())
                    .is_ok_and(|metadata| crate::platform::regular_metadata(&metadata))
            })
            .or_else(|| home.map(|home| home.join(".tig_history")));

        let mut history = Self {
            path,
            limit,
            discarded: 0,
            entries: VecDeque::new(),
        };
        if let Some(path) = &history.path {
            let result = File::options()
                .read(true)
                .private_nonblocking()
                .open(path)
                .and_then(|file| {
                    if !file.metadata()?.is_file() {
                        return Err(io::Error::other("history is not a regular file"));
                    }
                    history.read(BufReader::new(file))
                });
            if result.is_err_and(|error| error.kind() != io::ErrorKind::NotFound) {
                history.path = None;
            }
        }
        history
    }

    fn read(&mut self, mut input: impl BufRead) -> io::Result<()> {
        let mut line = Vec::new();
        let mut timestamps = None;
        while input.read_until(b'\n', &mut line)? > 0 {
            let Some(entry) = line.strip_suffix(b"\n") else {
                break;
            };
            let entry = entry.strip_suffix(b"\r").unwrap_or(entry);
            let entry = entry.split(|&byte| byte == 0).next().unwrap();
            let timestamp = matches!(entry, [b'#', b'0'..=b'9', ..]);
            // Readline recognizes timestamp records when the first line is a timestamp.
            if !(*timestamps.get_or_insert(timestamp) && timestamp) && !entry.is_empty() {
                self.push(entry);
            }
            line.clear();
        }
        Ok(())
    }

    pub(super) fn last_entry(&self) -> &[u8] {
        // C passes history_length to history_get, which indexes from the stifled history base.
        self.entries
            .len()
            .checked_sub(self.discarded + 1)
            .and_then(|index| self.entries.get(index))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn record(&mut self, line: &[u8]) {
        if self.limit > 0 && !line.is_empty() && self.last_entry() != line {
            self.push(line);
        }
    }

    fn push(&mut self, line: &[u8]) {
        if self.entries.len() == self.limit {
            self.entries.pop_front();
            self.discarded += 1;
        }
        self.entries.push_back(line.to_vec());
    }
}

impl Drop for History {
    fn drop(&mut self) {
        let Some(path) = &self.path else { return };
        // Resolve symlinks before replacing the file, and leave non-files alone.
        let path = match fs::canonicalize(path) {
            Ok(path) if path.is_file() => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
                path.clone()
            }
            _ => return,
        };
        let dedupe_count = self.entries.len().saturating_sub(self.discarded);
        let mut seen = HashSet::new();
        let unique: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(index, line)| {
                (index >= dedupe_count || seen.insert(line)).then_some(line)
            })
            .collect();
        let temp = path.with_extension(format!("tmp.{}", std::process::id()));
        let Ok(mut file) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .private_nonblocking()
            .open(&temp)
        else {
            return;
        };
        let result = unique
            .into_iter()
            .rev()
            .try_for_each(|line| file.write_all(line).and_then(|_| file.write_all(b"\n")));
        if result.and_then(|_| fs::rename(&temp, &path)).is_err() {
            let _ = fs::remove_file(temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_keeps_recent_entries_and_ignores_empty_or_consecutive_repeats() {
        let mut history = History::default();
        history.limit = 2;
        history.record(b"alpha");
        history.record(b"beta");
        history.record(b"beta");
        history.record(b"");
        assert_eq!(history.entries, [b"alpha".to_vec(), b"beta".to_vec()]);
        history.record(b"gamma");
        assert_eq!(history.entries, [b"beta".to_vec(), b"gamma".to_vec()]);
        assert_eq!(history.last_entry(), b"beta");
        history.record(b"delta");
        assert!(history.last_entry().is_empty());
    }

    #[test]
    fn reads_complete_history_lines_as_bytes() {
        let mut history = History::default();
        history.limit = 5;
        history
            .read(b"\nfirst\r\n#1234\n\xff\npartial".as_slice())
            .unwrap();
        assert_eq!(
            history.entries,
            [b"first".to_vec(), b"#1234".to_vec(), vec![0xff]]
        );
    }
}
