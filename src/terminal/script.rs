// SPDX-License-Identifier: GPL-3.0-or-later
use crate::config::{home_path, parse_keys};
use ratatui::crossterm::event::KeyEvent;
use std::{
    collections::VecDeque,
    env,
    fs::File,
    io::{self, BufRead, BufReader},
    os::fd::AsFd,
    path::Path,
};

pub(super) enum Step {
    Key(KeyEvent),
    Command(Vec<u8>),
}

pub(super) struct Script {
    input: BufReader<File>,
    keys: VecDeque<KeyEvent>,
}

impl Script {
    pub(super) fn load(cwd: &Path) -> io::Result<Option<Self>> {
        let Some(path) = env::var_os("TIG_SCRIPT") else {
            return Ok(None);
        };
        Self::open(&path, cwd).map(Some)
    }

    pub(super) fn open(path: &std::ffi::OsStr, cwd: &Path) -> io::Result<Self> {
        let file = if path.is_empty() {
            File::from(io::stdin().as_fd().try_clone_to_owned()?)
        } else {
            File::open(home_path(path, cwd))?
        };
        Ok(Self {
            input: BufReader::new(file),
            keys: VecDeque::new(),
        })
    }

    pub(super) fn next(&mut self) -> io::Result<Option<Step>> {
        loop {
            if let Some(key) = self.keys.pop_front() {
                return Ok(Some(Step::Key(key)));
            }
            let mut line = Vec::new();
            if self.input.read_until(b'\n', &mut line)? == 0 {
                return Ok(None);
            }
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            }
            if line.trim_ascii_start().starts_with(b"#") {
                continue;
            }
            if line.starts_with(b":") {
                return Ok(Some(Step::Command(line)));
            }
            self.keys = parse_keys(&line)?.into();
        }
    }
}
