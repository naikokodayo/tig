// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::config::{expand, home_path, words};
use crate::git::trace::TraceCommand as _;
use ratatui::crossterm::event::{KeyEvent, KeyModifiers};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    ffi::OsStr,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};

pub(in crate::terminal) struct External {
    pub command: Command,
    pub silent: bool,
    pub echo: bool,
    pub quick: bool,
    pub exit: bool,
    pub editor: bool,
    pub(super) temp_file: Option<PathBuf>,
}

pub(super) enum Prompt {
    Input(Vec<u8>),
    Confirm(External),
    Discard(stage_write::WriteSelection),
    Variable {
        args: Vec<Vec<u8>>,
        pager: bool,
        answers: Vec<OsString>,
        label: String,
        input: String,
    },
}

impl Browser {
    pub(in crate::terminal) fn dispatch_key(
        &mut self,
        mut key: KeyEvent,
        area: Rect,
    ) -> io::Result<bool> {
        if let Some(prompt) = self.prompt.take() {
            return match prompt {
                Prompt::Confirm(command) => {
                    if key.code == KeyCode::Char('y') || key.code == KeyCode::Char('Y') {
                        self.external = Some(command);
                    } else if !matches!(
                        key.code,
                        KeyCode::Char('n' | 'N') | KeyCode::Esc | KeyCode::Enter
                    ) && !(key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL))
                    {
                        self.prompt = Some(Prompt::Confirm(command));
                        return Ok(false);
                    }
                    self.report(None);
                    Ok(false)
                }
                Prompt::Discard(selection) => {
                    self.report(None);
                    if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                        self.execute_stage_write(selection)?;
                    }
                    Ok(false)
                }
                Prompt::Variable {
                    args,
                    pager,
                    mut answers,
                    label,
                    mut input,
                } => {
                    match key.code {
                        KeyCode::Enter => {
                            self.report(None);
                            answers.push(input.into());
                            self.prepare_external(&args, pager, answers)?;
                            return Ok(false);
                        }
                        KeyCode::Esc => {
                            self.report(None);
                            return Ok(false);
                        }
                        KeyCode::Backspace => {
                            input.pop();
                        }
                        KeyCode::Char(ch)
                            if !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            input.push(ch)
                        }
                        _ => {}
                    }
                    self.report(Some(format!("{label}{input}")));
                    self.prompt = Some(Prompt::Variable {
                        args,
                        pager,
                        answers,
                        label,
                        input,
                    });
                    Ok(false)
                }
                Prompt::Input(mut input) => {
                    match key.code {
                        KeyCode::Enter => {
                            self.report(None);
                            if let Some(pattern) = input.strip_prefix(b"grep: ") {
                                self.open_grep(words(pattern, false)?)?;
                                return Ok(false);
                            }
                            self.prompt_history.record(&input[1..]);
                            return self.command_line(&input, area);
                        }
                        KeyCode::Esc => {
                            self.report(None);
                            return Ok(false);
                        }
                        KeyCode::Backspace
                            if input.len() > if input.starts_with(b"grep: ") { 6 } else { 1 } =>
                        {
                            while input.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                        }
                        KeyCode::Char(ch)
                            if !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            input.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        _ => {}
                    }
                    self.report(Some(String::from_utf8_lossy(&input).into_owned()));
                    self.prompt = Some(Prompt::Input(input));
                    Ok(false)
                }
            };
        }
        if matches!(key.code, KeyCode::Char(_) | KeyCode::BackTab) {
            key.modifiers.remove(KeyModifiers::SHIFT);
        }
        self.command_keys
            .push(KeyEvent::new(key.code, key.modifiers));
        let scope = self.panes[self.focus].as_ref().unwrap().label;
        let (request, pending) = self.config.binding(scope, &self.command_keys);
        let request = request.map(<[_]>::to_vec);
        if pending {
            return Ok(false);
        }
        self.command_keys.clear();
        if let Some(request) = request {
            if self.config.pick && request[0] == crate::config::PICK_COMMIT {
                self.pending_pick = Some(self.focus);
                return Ok(self.finish_pick());
            }
            return self.request(&request, area);
        }
        if key.modifiers.is_empty()
            && matches!(
                key.code,
                KeyCode::Esc | KeyCode::BackTab | KeyCode::Char('Z')
            )
        {
            self.key(key.code, area)?;
        }
        Ok(false)
    }

    pub(in crate::terminal) fn finish_pick(&mut self) -> bool {
        let Some(index) = self.pending_pick else {
            return false;
        };
        let Some(pane) = &self.panes[index] else {
            self.pending_pick = None;
            return false;
        };
        // Startup row numbers count the local-change rows, which may arrive after history.
        if pane.initial_history && pane.center_selection && pane.pending_line.is_some() {
            return false;
        }
        self.pending_pick = None;
        self.picked = if pane.local_selection().is_some() {
            // The upstream main view exposes a null commit ID for local changes.
            Some("0".repeat(40))
        } else {
            pane.selected_oid()
                .filter(|oid| oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .map(str::to_owned)
        };
        true
    }

    pub(in crate::terminal) fn command_line(
        &mut self,
        line: &[u8],
        area: Rect,
    ) -> io::Result<bool> {
        if matches!(self.prompt, Some(Prompt::Discard(_))) {
            self.prompt = None;
            self.report(None);
        }
        let input = line.strip_prefix(b":").unwrap_or(line);
        if matches!(input.first(), Some(b'/' | b'?')) {
            return self.search_input(&input[1..], input[0] == b'?', area);
        }
        let args = words(input, false)?;
        if input.starts_with(b"!") && input.len() > 1 {
            self.prepare_external(&args, true, Vec::new())?;
            return Ok(false);
        }
        self.request(&args, area)
    }

    fn request(&mut self, args: &[Vec<u8>], area: Rect) -> io::Result<bool> {
        let Some(first) = args.first() else {
            return Ok(false);
        };
        let name = match first.as_slice() {
            b"g" => b"view-grep",
            name => name,
        };
        let key = match name {
            b"back" if self.help.is_some() => {
                self.close_help();
                return Ok(false);
            }
            b"goto" if self.panes[self.focus].as_ref().unwrap().label == "main" => {
                if let Some(revision) = args.get(1) {
                    self.goto_main(revision, area)?;
                } else {
                    self.report(Some("goto requires an argument".into()));
                }
                return Ok(false);
            }
            b"parent" | b"back"
                if self.panes[self.focus].as_ref().unwrap().format == Format::History =>
            {
                let pane = self.panes[self.focus].as_mut().unwrap();
                if name == b"back" {
                    if let Some((position, top, oid)) = pane.main_back.pop() {
                        let restored = match oid {
                            Some(oid) => pane
                                .rows
                                .iter()
                                .position(|row| row.oid.as_ref() == Some(&oid)),
                            None => pane
                                .local_changes
                                .as_ref()
                                .and_then(|local| local.selection(position))
                                .map(|_| position),
                        };
                        if let Some(position) = restored {
                            pane.top = top;
                            self.select(position, area)?;
                        }
                    } else {
                        self.report(Some("Already at start of history".into()));
                    }
                } else if let Some(row) = pane.rows.get(pane.position) {
                    let oid = row.oid.clone();
                    pane.main_back.push((pane.position, pane.top, oid.clone()));
                    if let Some(oid) = oid {
                        self.goto_main(format!("{oid}^").as_bytes(), area)?;
                    } else if pane.position + 1 < pane.rows.len() {
                        let next = pane.position + 1;
                        self.select(next, area)?;
                    }
                }
                return Ok(false);
            }
            b"move-next-merge" | b"move-prev-merge"
                if self.panes[self.focus].as_ref().unwrap().format == Format::History =>
            {
                let pane = self.panes[self.focus].as_ref().unwrap();
                let backwards = name == b"move-prev-merge";
                let length = pane.rows.len();
                let span = if self.config.enabled(b"wrap-search", true) {
                    length.saturating_sub(1)
                } else if backwards {
                    pane.position
                } else {
                    length.saturating_sub(pane.position + 1)
                };
                let found = (1..=span)
                    .map(|step| {
                        (pane.position + if backwards { length - step } else { step }) % length
                    })
                    .find(|&index| {
                        pane.history
                            .as_ref()
                            .is_some_and(|history| history.merge_at(index))
                    });
                if let Some(index) = found {
                    self.select(index, area)?;
                } else {
                    self.report(Some("No merge commit found".into()));
                }
                return Ok(false);
            }
            b"view-tree" | b"view-blame" | b"view-grep" | b"parent" | b"back" => {
                if matches!(name, b"view-tree" | b"view-blame" | b"view-grep")
                    && self.help.is_some()
                {
                    self.close_help();
                }
                if let Some(quit) = self.path_request(name, &args[1..])? {
                    return Ok(quit);
                }
                if name != b"back" {
                    return Ok(false);
                }
                KeyCode::Char('q')
            }
            b"scroll-left" | b"scroll-right" | b"scroll-first-col" => {
                self.path_request(name, &args[1..])?;
                return Ok(false);
            }
            b"quit" => return Ok(true),
            b"view-help" => {
                self.open_help();
                return Ok(false);
            }
            b"view-close" | b"view-close-no-quit" if self.help.is_some() => {
                self.close_help();
                return Ok(false);
            }
            b"view-close" if self.closes_session() => return Ok(true),
            b"view-close-no-quit" if self.closes_session() => return Ok(false),
            b"view-refs" | b"view-reflog" | b"view-stash" => {
                if self.help.is_some() {
                    self.close_help();
                }
                let kind = match name {
                    b"view-refs" => references::Kind::Refs,
                    b"view-reflog" => references::Kind::Reflog,
                    _ => references::Kind::Stash,
                };
                let args = args[1..].iter().cloned().map(OsString::from_vec).collect();
                if let Err(error) = self.open_references(kind, args, None) {
                    self.report(Some(error.to_string()));
                }
                return Ok(false);
            }
            b"view-main" => KeyCode::Char('m'),
            b"view-log" => KeyCode::Char('l'),
            b"view-status" => {
                if self.help.is_some() {
                    self.close_help();
                }
                self.open_status()?;
                return Ok(false);
            }
            b"view-stage" => {
                if self.help.is_some() {
                    self.close_help();
                }
                if self.panes[self.focus]
                    .as_ref()
                    .is_some_and(|pane| pane.local_selection().is_some())
                {
                    self.open_local_change(true)?;
                } else {
                    self.show_stage(true)?;
                }
                return Ok(false);
            }
            b"view-close" | b"view-close-no-quit" => KeyCode::Char('q'),
            b"view-next" => KeyCode::Tab,
            b"maximize" => KeyCode::Char('O'),
            b"enter" => KeyCode::Enter,
            b"view-diff" => {
                if self.help.is_some() {
                    self.close_help();
                }
                if self.panes[self.focus].as_ref().unwrap().format == Format::Blame {
                    self.enter_path()?;
                    return Ok(false);
                }
                if self.show_conflict_diff()? {
                    return Ok(false);
                }
                if self.focus == 0 {
                    self.open_diff(true)?;
                } else if self.panes[self.focus].as_ref().unwrap().format != Format::Diff
                    && let Some(detail) = self.previous_detail.take()
                {
                    self.panes[1] = Some(detail);
                }
                if self.panes[1]
                    .as_ref()
                    .is_some_and(|pane| pane.format == Format::Diff)
                {
                    self.focus = 1;
                    self.zoom = self.panes[0].is_some();
                    self.linked_oid = None;
                }
                return Ok(false);
            }
            b"view-blob" => {
                if self.help.is_some() {
                    self.close_help();
                }
                if self.panes[self.focus].as_ref().unwrap().format != Format::Blob {
                    let from_tree = self.panes[self.focus].as_ref().unwrap().format == Format::Tree
                        && self.file_selection().is_some();
                    if !self.selected_path_blob()? {
                        self.selected_blob()?;
                    } else if from_tree
                        && self.panes[1]
                            .as_ref()
                            .is_some_and(|pane| pane.format == Format::Blob)
                    {
                        self.focus = 1;
                        self.zoom = true;
                    }
                }
                return Ok(false);
            }
            b"edit" => {
                if let Err(error) = self.prepare_editor() {
                    self.report(Some(error.to_string()));
                }
                return Ok(false);
            }
            b"status-update" | b"status-revert" | b"stage-update-line" | b"stage-update-part"
            | b"stage-split-chunk"
                if self.selected_change().is_some()
                    || matches!(
                        self.panes[self.focus].as_ref().unwrap().label,
                        "status" | "stage"
                    ) =>
            {
                self.stage_write_request(name, area)?;
                return Ok(false);
            }
            b"scroll-line-down" | b"scroll-line-up"
                if matches!(
                    self.panes[self.focus].as_ref().unwrap().format,
                    Format::Diff | Format::Log
                ) =>
            {
                let height = usize::from(self.areas(area)[self.focus].height.saturating_sub(2));
                let pane = self.panes[self.focus].as_mut().unwrap();
                let next = if name == b"scroll-line-down" {
                    if pane.top + height >= pane.rows.len() {
                        return Ok(false);
                    }
                    pane.top += 1;
                    pane.position + 1
                } else {
                    if pane.top == 0 {
                        return Ok(false);
                    }
                    pane.top -= 1;
                    pane.position.saturating_sub(1)
                };
                pane.top_segment = 0;
                self.select(next, area)?;
                return Ok(false);
            }
            b"refresh" => KeyCode::Char('R'),
            b"stop-loading" => KeyCode::Char('z'),
            b"next" | b"previous" if self.step_path_parent(name == b"next")? => return Ok(false),
            b"next" | b"previous"
                if self.focus == 1
                    && self.linked_oid.is_some()
                    && self.panes[1]
                        .as_ref()
                        .is_some_and(|pane| pane.format == Format::Diff)
                    && self.panes[0].is_some() =>
            {
                let parent = self.panes[0].as_mut().unwrap();
                let next = if name == b"next" {
                    (parent.position + 1).min(parent.rows.len().saturating_sub(1))
                } else {
                    parent.position.saturating_sub(1)
                };
                if next != parent.position {
                    parent.position = next;
                    self.open_diff(false)?;
                }
                return Ok(false);
            }
            b"next" | b"move-down" => KeyCode::Down,
            b"previous" | b"move-up" => KeyCode::Up,
            b"move-page-up" => KeyCode::PageUp,
            b"move-page-down" => KeyCode::PageDown,
            b"move-first-line" => KeyCode::Home,
            b"move-last-line" => KeyCode::End,
            b"move-half-page-up" | b"move-half-page-down" => {
                let pane = self.panes[self.focus].as_ref().unwrap();
                let reserved = if self.help.is_some() { 2 } else { 1 };
                let count =
                    usize::from(self.areas(area)[self.focus].height.saturating_sub(reserved)) / 2;
                let next = if name == b"move-half-page-up" {
                    pane.position.saturating_sub(count)
                } else {
                    pane.position.saturating_add(count)
                };
                self.select(next, area)?;
                return Ok(false);
            }
            b"search" | b"search-back" | b"prompt" => {
                let prefix = match name {
                    b"search" => b'/',
                    b"search-back" => b'?',
                    _ => b':',
                };
                self.prompt = Some(Prompt::Input(vec![prefix]));
                self.report(Some(char::from(prefix).to_string()));
                return Ok(false);
            }
            b"find-next" | b"find-prev" => {
                self.find(name == b"find-prev", area)?;
                return Ok(false);
            }
            b"set" | b"bind" | b"color" => {
                let mut setting = args.to_vec();
                if let Err(error) = self.config.set_checked(&mut setting) {
                    self.report(Some(error));
                } else {
                    if name == b"bind" && self.help.is_some() {
                        self.refresh_help();
                    }
                    if name == b"set"
                        && let Some(option) = args.get(1)
                    {
                        self.refresh_for_setting(option)?;
                    }
                }
                return Ok(false);
            }
            b"exec" => {
                if args.len() > 1 {
                    self.prepare_external(&args[1..], false, Vec::new())?;
                }
                return Ok(false);
            }
            b"script" => {
                self.requested_script = Some(
                    args.get(1)
                        .cloned()
                        .map_or_else(OsString::new, OsString::from_vec),
                );
                return Ok(false);
            }
            b"toggle" => {
                if let Some(option) = args.get(1) {
                    let pane = self.panes[self.focus].as_mut().unwrap();
                    if pane.format == Format::Tree
                        && !pane.loading()
                        && matches!(option.as_slice(), b"sort-field" | b"sort-order")
                    {
                        pane.sort_tree(option == b"sort-field");
                        return Ok(false);
                    }
                    if option == b"log-options" && pane.format == Format::Log {
                        let old = self.config.values(option);
                        let toggles = &args[2..];
                        let values = if toggles.iter().all(|arg| old.contains(arg)) {
                            old.iter()
                                .filter(|arg| !toggles.is_empty() && !toggles.contains(arg))
                                .cloned()
                                .collect()
                        } else {
                            toggles.to_vec()
                        };
                        let mut assignment = vec![b"set".to_vec(), option.clone(), b"=".to_vec()];
                        assignment.extend(values);
                        self.config.set(&mut assignment);
                        self.refresh_for_setting(option)?;
                        return Ok(false);
                    }
                    let (key, value) = if option == b"vertical-split" {
                        let value: &[u8] = match self.config.value(option) {
                            Some(b"horizontal" | b"no" | b"false" | b"0") => b"vertical",
                            Some(b"vertical" | b"yes" | b"true" | b"1") => b"auto",
                            _ => b"horizontal",
                        };
                        (option.clone(), value.to_vec())
                    } else if matches!(
                        option.as_slice(),
                        b"split-view-width" | b"split-view-height"
                    ) {
                        let delta = args.get(2).map_or(Some(1.0), |arg| parse_split_step(arg));
                        let Some(delta) = delta else { return Ok(false) };
                        let step = self.split_step(option) + delta;
                        if step.is_finite() {
                            self.config.set_split_step(option, step);
                        }
                        return Ok(false);
                    } else if pane.label == "main"
                        && matches!(
                            option.as_slice(),
                            b"date" | b"date-local" | b"commit-title-refs" | b"commit-title-graph"
                        )
                    {
                        let (column, property, fallback) = match option.as_slice() {
                            b"date" => (
                                b"date".as_slice(),
                                b"display".as_slice(),
                                b"default".as_slice(),
                            ),
                            b"date-local" => {
                                (b"date".as_slice(), b"local".as_slice(), b"no".as_slice())
                            }
                            b"commit-title-refs" => (
                                b"commit-title".as_slice(),
                                b"refs".as_slice(),
                                b"yes".as_slice(),
                            ),
                            _ => (
                                b"commit-title".as_slice(),
                                b"graph".as_slice(),
                                b"v2".as_slice(),
                            ),
                        };
                        let current = self
                            .config
                            .column(b"main-view", column, property)
                            .unwrap_or(fallback);
                        let value: &[u8] = match (option.as_slice(), current) {
                            (b"date", b"default" | b"yes") => b"relative",
                            (b"date", b"relative") => b"relative-compact",
                            (b"date", b"relative-compact") => b"custom",
                            (b"date", b"custom") => b"no",
                            (b"date", _) => b"default",
                            (b"commit-title-graph", b"yes" | b"true" | b"v2") => b"v1",
                            (_, b"yes" | b"true" | b"1" | b"v1") => b"no",
                            _ => b"yes",
                        };
                        (
                            [b"main-view-".as_slice(), column, b"-", property].concat(),
                            value.to_vec(),
                        )
                    } else if option == b"line-number" {
                        let pane = self.panes[self.focus].as_mut().unwrap();
                        pane.configure_display(&self.config, usize::from(area.width));
                        let value: &[u8] = if pane.number_interval.is_some() {
                            b"no"
                        } else {
                            b"yes"
                        };
                        (
                            format!("{}-view-line-number-display", pane.label).into_bytes(),
                            value.to_vec(),
                        )
                    } else if option == b"diff-context" {
                        let current = self
                            .config
                            .value(option)
                            .and_then(|value| std::str::from_utf8(value).ok()?.parse::<u32>().ok())
                            .unwrap_or(3);
                        let delta = args
                            .get(2)
                            .and_then(|value| std::str::from_utf8(value).ok()?.parse::<i32>().ok())
                            .unwrap_or(1);
                        (
                            option.clone(),
                            current
                                .saturating_add_signed(delta)
                                .to_string()
                                .into_bytes(),
                        )
                    } else {
                        let value = match self.config.value(option) {
                            Some(b"yes" | b"true" | b"1") => b"no".to_vec(),
                            Some(b"no" | b"false" | b"0") => b"yes".to_vec(),
                            None if option == b"wrap-lines" => b"yes".to_vec(),
                            None if matches!(
                                option.as_slice(),
                                b"file-filter"
                                    | b"show-changes"
                                    | b"show-untracked"
                                    | b"status-show-untracked-files"
                                    | b"status-show-untracked-dirs"
                            ) =>
                            {
                                b"no".to_vec()
                            }
                            _ => return Ok(false),
                        };
                        (option.clone(), value)
                    };
                    self.config
                        .set(&mut [b"set".to_vec(), key.clone(), b"=".to_vec(), value]);
                    self.refresh_for_setting(&key)?;
                }
                return Ok(false);
            }
            b"save-display" | b"save-view" | b"save-options" => {
                let default = match name {
                    b"save-options" => b"tig-options.txt".as_slice(),
                    b"save-view" => b"tig-view.txt".as_slice(),
                    _ => b"tig-display.txt".as_slice(),
                };
                let path = args.get(1).map_or(default, Vec::as_slice);
                let path = home_path(OsStr::from_bytes(path), &self.context.cwd);
                let result = match name {
                    b"save-options" => self.config.save(&path),
                    b"save-view" => self.save_view(&path, area),
                    _ => self.save_display(&path, area),
                };
                if let Err(error) = result {
                    self.report(Some(error.to_string()));
                }
                return Ok(false);
            }
            [b':', rest @ ..] => {
                let mut command = args.to_vec();
                command[0] = rest.to_vec();
                if matches!(rest.first(), Some(b'/' | b'?')) {
                    let pattern = command.join(&b' ');
                    return self.search_input(&pattern[1..], pattern[0] == b'?', area);
                }
                if rest.starts_with(b"!") {
                    self.prepare_external(&command, true, Vec::new())?;
                    return Ok(false);
                }
                return self.request(&command, area);
            }
            [b'!' | b'@' | b'?' | b'<' | b'+' | b'>', ..] => {
                self.prepare_external(args, false, Vec::new())?;
                return Ok(false);
            }
            _ => {
                let pane = self.panes[self.focus].as_ref().unwrap();
                if name.iter().all(u8::is_ascii_digit) && !name.is_empty() {
                    if let Ok(line) = std::str::from_utf8(name).unwrap_or("").parse::<usize>()
                        && line <= pane.rows.len()
                        && !pane.rows.is_empty()
                    {
                        if pane.paths.is_some() {
                            self.panes[self.focus].as_mut().unwrap().center_selection = true;
                        }
                        self.select(line.saturating_sub(1), area)?;
                    } else {
                        self.report(Some(format!(
                            "Unable to parse '{}' as a line number",
                            String::from_utf8_lossy(name)
                        )));
                    }
                } else if pane.label == "main"
                    && (4..=64).contains(&name.len())
                    && name.iter().all(u8::is_ascii_hexdigit)
                {
                    self.goto_main(name, area)?;
                }
                return Ok(false);
            }
        };
        self.key(key, area)?;
        Ok(false)
    }

    fn refresh_for_setting(&mut self, option: &[u8]) -> io::Result<()> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.format == Format::Raw && option.starts_with(b"main-view-") {
            self.panes[self.focus]
                .as_mut()
                .unwrap()
                .configure_raw_history(&self.config);
            return Ok(());
        }
        if pane.label == "status"
            && matches!(
                option,
                b"file-filter" | b"status-show-untracked-files" | b"status-show-untracked-dirs"
            )
            || pane.label == "stage" && matches!(option, b"diff-context" | b"diff-options")
            || pane.blame_diff_path.is_some() && option == b"file-filter"
            || pane.format == Format::Diff
                && matches!(pane.source, Source::Git { stdin: false, .. })
                && matches!(
                    option,
                    b"diff-context" | b"diff-options" | b"mailmap" | b"diff-highlight"
                )
        {
            self.refresh()?;
        } else if matches!(pane.label, "main" | "log")
            && matches!(pane.source, Source::Git { stdin: false, .. })
            && (matches!(
                option,
                b"commit-order"
                    | b"file-filter"
                    | b"show-changes"
                    | b"show-untracked"
                    | b"refresh-mode"
                    | b"mailmap"
                    | b"main-options"
                    | b"log-options"
                    | b"main-view"
                    | b"log-view"
                    | b"line-graphics"
                    | b"reference-format"
            ) || option.starts_with(b"main-view-")
                || option.starts_with(b"log-view-"))
        {
            self.refresh()?;
        }
        Ok(())
    }

    pub(in crate::terminal) fn report(&mut self, message: Option<String>) {
        self.panes[self.focus].as_mut().unwrap().status = message;
    }

    fn goto_main(&mut self, revision: &[u8], area: Rect) -> io::Result<()> {
        let peeled = OsString::from_vec([revision, b"^{commit}"].concat());
        let output = self
            .context
            .read_only_command([
                OsStr::new("rev-parse"),
                OsStr::new("--verify"),
                OsStr::new("--end-of-options"),
                &peeled,
            ])
            .traced_output()?;
        let oid = output.stdout.trim_ascii_end();
        let pane = self.panes[self.focus].as_ref().unwrap();
        if output.status.success()
            && let Some(index) = pane
                .rows
                .iter()
                .position(|row| row.oid.as_ref().is_some_and(|id| id.as_bytes() == oid))
        {
            self.select(index, area)?;
        } else {
            self.report(Some(format!(
                "Unable to find commit '{}'",
                String::from_utf8_lossy(revision)
            )));
        }
        Ok(())
    }

    fn select(&mut self, next: usize, area: Rect) -> io::Result<()> {
        let height = usize::from(self.areas(area)[self.focus].height.saturating_sub(2));
        let pane = self.panes[self.focus].as_mut().unwrap();
        pane.position = next.min(pane.rows.len().saturating_sub(1));
        pane.status = None;
        if pane.label == "main" {
            pane.pending_line = None;
            pane.pending_oid = None;
            pane.center_selection = true;
        }
        if pane.stage.is_some() && next < pane.rows.len() {
            pane.pending_line = None;
        }
        pane.segment = 0;
        if pane.label == "diff" {
            pane.center_on_diff_selection(height);
        }
        if pane.label == "help" && (pane.position < pane.top || pane.position >= pane.top + height)
        {
            pane.top = pane.position.saturating_sub(height / 2);
        }
        if self.focus == 0
            && self.linked_oid.is_some()
            && self.panes[1]
                .as_ref()
                .is_some_and(|pane| pane.format == Format::Diff)
        {
            self.open_diff(false)?;
        }
        Ok(())
    }

    fn search_input(&mut self, pattern: &[u8], backward: bool, area: Rect) -> io::Result<bool> {
        if !pattern.is_empty() {
            self.search = pattern.to_vec();
            self.search_regex = None;
        } else if self.search.is_empty() {
            return Ok(false);
        }
        self.find(backward, area)?;
        Ok(false)
    }

    fn find(&mut self, backward: bool, area: Rect) -> io::Result<()> {
        if self.search.is_empty() {
            self.report(Some("No previous search".into()));
            return Ok(());
        }
        if self.search_regex.is_none() {
            let pattern = String::from_utf8_lossy(&self.search);
            let insensitive = match self.config.value(b"ignore-case") {
                Some(b"yes" | b"true" | b"1") => true,
                Some(b"smart-case") => !pattern.chars().any(char::is_uppercase),
                _ => false,
            };
            match regex::RegexBuilder::new(&pattern)
                .case_insensitive(insensitive)
                .build()
            {
                Ok(pattern) => self.search_regex = Some(pattern),
                Err(error) => {
                    self.report(Some(error.to_string()));
                    return Ok(());
                }
            }
        }
        let pattern = self.search_regex.as_ref().unwrap();
        let pane = self.panes[self.focus].as_ref().unwrap();
        let length = pane.rows.len();
        let span = if self.config.enabled(b"wrap-search", true) {
            length
        } else if backward {
            pane.position
        } else {
            length.saturating_sub(pane.position + 1)
        };
        let index = (1..=span)
            .map(|step| {
                if backward {
                    (pane.position + length - step) % length
                } else {
                    (pane.position + step) % length
                }
            })
            .find(|&i| {
                pattern.is_match(&pane.rows[i].text)
                    || pane.rows[i]
                        .oid
                        .as_deref()
                        .is_some_and(|oid| pattern.is_match(oid))
            });
        if let Some(index) = index {
            self.report(None);
            self.select(index, area)?;
        } else {
            self.report(Some(format!("No match found for '{}'", pattern.as_str())));
        }
        Ok(())
    }

    fn prepare_external(
        &mut self,
        args: &[Vec<u8>],
        pager: bool,
        answers: Vec<OsString>,
    ) -> io::Result<()> {
        if args.is_empty() || args[0].is_empty() || !b"!@?<+>".contains(&args[0][0]) {
            self.report(Some("Invalid external command flags".into()));
            return Ok(());
        }
        #[cfg(windows)]
        if matches!(args.first().map(Vec::as_slice), Some(b"?git" | b"!git"))
            && args.get(1).is_some_and(|verb| {
                matches!(
                    verb.as_slice(),
                    b"checkout"
                        | b"reset"
                        | b"commit"
                        | b"cherry-pick"
                        | b"stash"
                        | b"branch"
                        | b"mergetool"
                )
            })
        {
            self.report(Some("This Git write binding is disabled on Windows".into()));
            return Ok(());
        }
        let prefix = args[0]
            .iter()
            .take_while(|&&byte| b"!@?<+>".contains(&byte))
            .count();
        let flags = &args[0][..prefix];
        #[cfg(unix)]
        let repo = self.context.discover()?;
        #[cfg(windows)]
        let repo = self.context.discover().ok().flatten();
        let root = repo
            .as_ref()
            .and_then(|repo| repo.work_tree.clone())
            .unwrap_or_else(|| self.context.cwd.clone());
        let git_value = |args: &[&str]| {
            self.context
                .command(args, false)
                .traced_output()
                .ok()
                .filter(|output| output.status.success())
                .map_or_else(OsString::new, |mut output| {
                    if output.stdout.last() == Some(&b'\n') {
                        output.stdout.pop();
                    }
                    OsString::from_vec(output.stdout)
                })
        };
        let upstream = || {
            git_value(&[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ])
        };
        let remote = || {
            let upstream = upstream();
            let bytes = upstream.as_bytes();
            OsString::from_vec(
                bytes
                    .split(|&byte| byte == b'/')
                    .next()
                    .unwrap_or_default()
                    .to_vec(),
            )
        };
        let pane = self.panes[self.focus].as_ref().unwrap();
        let diff_file = pane.patch.editor_location(pane.position);
        let selected_file = self.file_selection();
        let oid = pane
            .selected_oid()
            .or_else(|| pane.patch.commit_at(pane.position))
            .or(self.linked_oid.as_deref())
            .or_else(|| {
                selected_file
                    .as_ref()
                    .and_then(|file| file.revision.as_deref())
            })
            .unwrap_or("HEAD");
        let branch = git_value(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
        let cut = self
            .launch_args
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(self.launch_args.len());
        let (revs, files) = self.launch_args.split_at(cut);
        let files = files.get(1..).unwrap_or_default();
        let mut expanded = Vec::new();
        let mut used_answers = answers.iter();
        let mut pending = None;
        for arg in std::iter::once(&args[0][prefix..])
            .filter(|arg| !arg.is_empty())
            .chain(args[1..].iter().map(Vec::as_slice))
        {
            let option = match arg {
                b"%(diffargs)" => Some(b"diff-options".as_slice()),
                b"%(blameargs)" => Some(b"blame-options".as_slice()),
                b"%(logargs)" => Some(b"log-options".as_slice()),
                b"%(mainargs)" => Some(b"main-options".as_slice()),
                _ => None,
            };
            if let Some(option) = option {
                expanded.extend(
                    self.config
                        .values(option)
                        .iter()
                        .cloned()
                        .map(OsString::from_vec),
                );
                continue;
            }
            let list = match arg {
                b"%(revargs)" => Some(revs),
                b"%(fileargs)" => Some(files),
                b"%(cmdlineargs)" => Some(self.launch_args.as_slice()),
                _ => None,
            };
            if let Some(list) = list {
                if list.is_empty() {
                    if (pager && expanded.is_empty()) || (!pager && arg != b"%(cmdlineargs)") {
                        expanded.push(OsString::new());
                    }
                } else {
                    expanded.extend_from_slice(list);
                }
                continue;
            }
            let result = expand(arg, |name| {
                if let Some(label) = name.strip_prefix(b"prompt") {
                    if let Some(answer) = used_answers.next() {
                        return Some(answer.clone());
                    }
                    pending = Some(String::from_utf8_lossy(label.trim_ascii_start()).into_owned());
                    return None;
                }
                if let Some(value) = pane.reference_variable(name) {
                    return Some(value);
                }
                Some(match name {
                    b"commit" if pane.local_selection().is_some() => "0".repeat(40).into(),
                    b"commit" | b"ref" => oid.into(),
                    b"revargs" => OsString::from_vec(
                        revs.iter()
                            .map(|arg| arg.as_bytes())
                            .collect::<Vec<_>>()
                            .join(&b' '),
                    ),
                    b"fileargs" => OsString::from_vec(
                        files
                            .iter()
                            .map(|arg| arg.as_bytes())
                            .collect::<Vec<_>>()
                            .join(&b' '),
                    ),
                    b"head" => "HEAD".into(),
                    b"branch" if pane.format == Format::History => pane
                        .history
                        .as_ref()
                        .and_then(|history| history.selected_branches.get(oid))
                        .cloned()
                        .unwrap_or_default(),
                    b"branch" | b"refname" | b"repo:head" => branch.clone(),
                    b"repo:head-id" => git_value(&["rev-parse", "--verify", "HEAD"]),
                    b"repo:upstream" => upstream(),
                    b"repo:remote" => remote(),
                    b"repo:cdup" => git_value(&["rev-parse", "--show-cdup"]),
                    b"repo:exec-dir"
                        if repo.as_ref().is_some_and(|repo| repo.work_tree.is_some()) =>
                    {
                        git_value(&["rev-parse", "--show-cdup"])
                    }
                    b"repo:exec-dir" => OsString::new(),
                    b"repo:prefix" => git_value(&["rev-parse", "--show-prefix"]),
                    b"repo:git-dir" => git_value(&["rev-parse", "--git-dir"]),
                    b"repo:worktree" => git_value(&["config", "--get", "core.worktree"]),
                    b"repo:is-inside-work-tree" => {
                        git_value(&["rev-parse", "--is-inside-work-tree"])
                    }
                    b"lineno" => diff_file
                        .and_then(|(_, line)| line)
                        .or_else(|| {
                            selected_file
                                .as_ref()
                                .and_then(|file| file.line)
                                .map(|line| line + 1)
                        })
                        .unwrap_or(pane.position + 1)
                        .to_string()
                        .into(),
                    b"file" => diff_file
                        .map(|(path, _)| path.clone())
                        .or_else(|| selected_file.as_ref().map(|file| file.path.to_owned()))
                        .or_else(|| pane.blob_path.clone())
                        .unwrap_or_default(),
                    b"text" => pane
                        .rows
                        .get(pane.position)
                        .map_or("", |row| {
                            if pane.paths.is_some() {
                                row.text.rsplit('\0').next().unwrap_or("")
                            } else {
                                &row.text
                            }
                        })
                        .into(),
                    b"directory" => ".".into(),
                    b"remote" => {
                        let remote = remote();
                        if remote.is_empty() {
                            "origin".into()
                        } else {
                            remote
                        }
                    }
                    b"file_old" => self
                        .selected_change()
                        .and_then(|selection| selection.change.as_ref())
                        .map(|change| change.old_path.as_ref().unwrap_or(&change.path).clone())
                        .unwrap_or_default(),
                    b"status" => self
                        .selected_change()
                        .map(|selection| selection.title())
                        .unwrap_or_default()
                        .into(),
                    b"blob" | b"stash" | b"tag" => OsString::new(),
                    _ => return None,
                })
            });
            if let Some(label) = pending.take() {
                let label = if label.is_empty() {
                    "Command argument: ".into()
                } else {
                    label
                };
                self.report(Some(label.clone()));
                self.prompt = Some(Prompt::Variable {
                    args: args.to_vec(),
                    pager,
                    answers,
                    label,
                    input: String::new(),
                });
                return Ok(());
            }
            match result {
                Ok(value) => expanded.push(value),
                Err(error) => {
                    self.report(Some(error.to_string()));
                    return Ok(());
                }
            }
        }
        // The built-in branch action must never fall back to Git's checkout-path mode.
        if matches!(pane.label, "refs" | "reflog")
            && matches!(args, [git, checkout, branch]
                if git == b"?git" && checkout == b"checkout" && branch == b"%(branch)")
        {
            let branch = expanded[2].as_bytes();
            if repo.as_ref().is_none_or(|repo| repo.work_tree.is_none())
                || branch.is_empty()
                || branch.starts_with(b"-")
            {
                self.report(Some("No branch to check out in this working tree".into()));
                return Ok(());
            }
            expanded.push("--".into());
        }
        let program = expanded.first().filter(|program| !program.is_empty());
        if pager {
            let mut pane = PaneState::new("pager", Format::Text, Source::Input);
            pane.external_pager = true;
            if let Some(program) = program {
                #[cfg(unix)]
                let mut command = Command::new(program);
                #[cfg(windows)]
                let mut command = Command::new(crate::platform::windows::native_program(program)?);
                command
                    .args(&expanded[1..])
                    .current_dir(&self.context.cwd)
                    .stdin(Stdio::null());
                #[cfg(unix)]
                // SAFETY: the child pipe is installed before this async-signal-safe dup2.
                unsafe {
                    command.pre_exec(|| {
                        if libc::dup2(libc::STDOUT_FILENO, libc::STDERR_FILENO) == -1 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                match self.start(command) {
                    Ok(child) => pane.command = Some(child),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
            self.command_title = Some(
                expanded
                    .iter()
                    .map(|arg| arg.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            self.panes[1] = Some(pane);
            self.focus = 1;
            self.zoom = self.panes[0].is_some();
            return Ok(());
        }
        let Some(program) = program else {
            return Ok(());
        };
        #[cfg(unix)]
        let mut command = Command::new(program);
        #[cfg(windows)]
        let mut command = Command::new(crate::platform::windows::native_program(program)?);
        command.args(&expanded[1..]).current_dir(root);
        let external = External {
            command,
            silent: flags.contains(&b'@'),
            echo: flags.contains(&b'+'),
            quick: flags.contains(&b'>'),
            exit: flags.contains(&b'<'),
            editor: false,
            temp_file: None,
        };
        if flags.contains(&b'?') {
            let suffix = if external.exit { " and exit" } else { "" };
            self.report(Some(format!("Run {expanded:?}{suffix}? [y/N]")));
            self.prompt = Some(Prompt::Confirm(external));
        } else {
            self.external = Some(external);
        }
        Ok(())
    }

    fn save_view(&self, path: &Path, area: Rect) -> io::Result<()> {
        let pane = self.panes[self.focus].as_ref().unwrap();
        let area = self.areas(export_area(area))[self.focus];
        let mut out = io::BufWriter::new(File::create(path)?);
        writeln!(out, "View: {}", pane.label)?;
        if self.focus == 1
            && let Some(parent) = &self.panes[0]
        {
            writeln!(out, "Prev: {0}\nParent: {0}", parent.label)?;
        }
        writeln!(
            out,
            "Ref: {}",
            pane.reference()
                .or_else(|| self.linked_oid.as_deref().map(Into::into))
                .unwrap_or_default()
        )?;
        writeln!(
            out,
            "Dimensions: height={} width={}",
            area.height.saturating_sub(1),
            area.width
        )?;
        writeln!(
            out,
            "Position: offset={} column=0 lineno={}",
            pane.top, pane.position
        )?;
        for (i, row) in pane.rows.iter().enumerate() {
            let (kind, cells) = if pane.format == Format::Diff {
                diff::view_cells(&row.text)
            } else {
                (
                    if row.oid.is_some() {
                        "commit"
                    } else {
                        "default"
                    },
                    vec![row.text.as_str()],
                )
            };
            writeln!(
                out,
                "line[{i:3}] type={kind} selected={}",
                u8::from(i == pane.position)
            )?;
            write!(out, "line[{i:3}] cells={} text=", cells.len())?;
            for cell in cells {
                write!(out, "[{cell}]")?;
            }
            writeln!(out)?;
        }
        out.flush()
    }

    fn save_display(&mut self, path: &Path, area: Rect) -> io::Result<()> {
        let mut out = io::BufWriter::new(File::create(path)?);
        let areas = self.areas(export_area(area));
        let history = self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.history.is_some());
        let export_acs = matches!(self.config.value(b"line-graphics"), None | Some(b"default"));
        let mut panes = [Vec::new(), Vec::new()];
        for (i, pane) in self.panes.iter_mut().enumerate() {
            if let Some(pane) = pane
                && !areas[i].is_empty()
            {
                let height = usize::from(areas[i].height.saturating_sub(1));
                let width = usize::from(areas[i].width);
                pane.configure_display(&self.config, width);
                pane.align_viewport(width, height);
                let divider = if pane.ascii_numbers { '|' } else { '│' };
                panes[i].extend(pane.visible_rows(width, height).map(|(_, mut text)| {
                    // History exports use the upstream ACS source byte for the divider.
                    if history
                        && export_acs
                        && pane.number_interval.is_some()
                        && let Some(offset) = text.find(divider)
                    {
                        text.replace_range(offset..offset + divider.len_utf8(), "x");
                    }
                    text
                }));
                panes[i].resize(height, String::new());
                if pane.label == "help" {
                    panes[i].push(pane.help_title(areas[i].width, height));
                    continue;
                }
                let changes = (pane.format == Format::Diff)
                    .then(|| pane.patch.file_at(pane.position))
                    .flatten()
                    .map(|path| format!("Changes to '{}'", path.to_string_lossy()));
                let status_title = pane.status_title();
                let reference = if let Some(title) = status_title.as_deref() {
                    title.into()
                } else if let Some(changes) = &changes {
                    changes.as_str().into()
                } else if pane.label == "pager" {
                    self.command_title.as_deref().unwrap_or("").into()
                } else {
                    pane.reference()
                        .or_else(|| self.linked_oid.as_deref().map(Into::into))
                        .unwrap_or_default()
                };
                let label = match pane.label {
                    "main" => "commit",
                    "refs" | "reflog" => "reference",
                    "stash" => "stash",
                    _ => "line",
                };
                let mut title = format!("[{}]", pane.label);
                if !reference.is_empty() {
                    title.push_str(&format!(" {reference}"));
                }
                let (top, position, total) = if pane.wrap {
                    let mut top = pane.top_segment;
                    let mut position = pane.segment;
                    let mut total = 0;
                    for row in 0..pane.rows.len() {
                        let count = pane.parts(row, width).len();
                        total += count;
                        if row < pane.top {
                            top += count;
                        }
                        if row < pane.position {
                            position += count;
                        }
                    }
                    (top, position, total)
                } else {
                    (pane.top, pane.position, pane.rows.len())
                };
                if pane.format == Format::Tree {
                    if let Some((file, files)) =
                        pane.tree_title_positions().filter(|(file, _)| *file > 0)
                    {
                        title.push_str(&format!(" - file {file} of {files}"));
                    }
                } else if pane.label == "refs" && position != 0 {
                    title.push_str(&format!(" - {label} {position} of {}", total - 1));
                } else if total > 0
                    && pane.label != "refs"
                    && pane.status_data.is_none()
                    && pane.local_selection().is_none()
                {
                    let local_before = |row| {
                        pane.local_changes
                            .as_ref()
                            .map_or(0, |local| local.count_before(row))
                    };
                    title.push_str(&format!(
                        " - {label} {} of {}",
                        position + 1 - local_before(position),
                        total - local_before(total)
                    ));
                }
                let percent = (top + height).min(total) * 100 / total.max(1);
                let percent = format!(" {percent}%");
                let width = width.saturating_sub(percent.len());
                let title = clean(&title, self.config.tab_size());
                let title = cells::truncate(&title, width);
                let padding = width - cells::width(title);
                panes[i].push(format!("{title}{:padding$}{percent}", ""));
            }
        }
        if !areas[0].is_empty() && !areas[1].is_empty() && areas[1].x > areas[0].right() {
            for (left, right) in panes[0].iter().zip(&panes[1]) {
                let left = cells::truncate(left, usize::from(areas[0].width));
                let padding = usize::from(areas[0].width) - cells::width(left);
                writeln!(
                    out,
                    "{left}{:padding$}|{}",
                    "",
                    cells::truncate(right, usize::from(areas[1].width)).trim_end()
                )?;
            }
        } else {
            for (pane, area) in panes.iter().zip(areas) {
                for line in pane {
                    let line = cells::truncate(line, usize::from(area.width)).trim_end();
                    writeln!(out, "{}", if line.is_empty() { " " } else { line })?;
                }
            }
        }
        out.flush()
    }
}

fn export_area(area: Rect) -> Rect {
    Rect {
        height: area.height.saturating_sub(1),
        ..area
    }
}

impl External {
    pub(in crate::terminal) fn run(&mut self, script: bool) -> io::Result<Option<String>> {
        if self.echo {
            let output = self.command.stdin(Stdio::null()).traced_output()?;
            let text = if output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            let text = String::from_utf8_lossy(text);
            let text = text.trim_end();
            return Ok(Some(if output.status.success() {
                text.into()
            } else {
                format!("Command failed ({}): {text}", output.status)
            }));
        }
        if script || self.silent {
            self.command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        let status = self.command.traced_status()?;
        Ok((!status.success()).then(|| format!("Command failed ({status})")))
    }
}

impl Drop for External {
    fn drop(&mut self) {
        if let Some(path) = &self.temp_file {
            let _ = std::fs::remove_file(path);
        }
    }
}
