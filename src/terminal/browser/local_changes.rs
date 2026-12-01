// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    status::{Group, Selection, Status},
    *,
};

pub(super) struct LocalChanges {
    pub status: Status,
    request: Option<(u64, ReadProcess)>,
    bytes: Vec<u8>,
    head: String,
    scanned: usize,
    filtered: bool,
    groups: Vec<Selection>,
    shown: Option<(usize, Vec<Selection>)>,
    restore: Option<Group>,
}

impl LocalChanges {
    pub(super) fn loading(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn projection_pending(&self) -> bool {
        self.loading() || (!self.groups.is_empty() && self.shown.is_none())
    }

    pub(super) fn cancel(&mut self) {
        self.request = None;
        self.bytes.clear();
    }

    pub(super) fn selection(&self, row: usize) -> Option<&Selection> {
        let (start, groups) = self.shown.as_ref()?;
        groups.get(row.checked_sub(*start)?)
    }

    pub(super) fn count_before(&self, row: usize) -> usize {
        self.shown.as_ref().map_or(0, |(start, groups)| {
            row.saturating_sub(*start).min(groups.len())
        })
    }

    pub(super) fn remove(&mut self, rows: &mut Vec<Row>, history: &mut History) {
        if let Some((start, groups)) = self.shown.take() {
            rows.drain(start..start + groups.len());
            history.remove_local(start, groups.len());
        }
    }
}

impl PaneState {
    pub(super) fn local_selection(&self) -> Option<&Selection> {
        self.local_changes.as_ref()?.selection(self.position)
    }

    pub(super) fn project_local_changes(&mut self) -> bool {
        let Some(local) = &mut self.local_changes else {
            return false;
        };
        if local.groups.is_empty() && local.shown.is_none() {
            return false;
        }
        if local
            .shown
            .as_ref()
            .is_some_and(|(_, groups)| *groups == local.groups)
        {
            return false;
        }
        let selected = local
            .selection(self.position)
            .filter(|_| self.position != 0)
            .map(|selection| selection.group);
        let old = local.shown.as_ref().map(|(at, groups)| (*at, groups.len()));
        let anchor = if let Some((at, _)) = old {
            at
        } else {
            let start = local.scanned.min(self.rows.len());
            if let Some(at) = self.rows[start..]
                .iter()
                .position(|row| row.oid.as_deref() == Some(&local.head))
            {
                start + at
            } else if self.command.is_none() && (local.filtered || local.head == "(initial)") {
                0
            } else {
                local.scanned = self.rows.len();
                return false;
            }
        };
        let history = self.history.as_mut().unwrap();
        local.remove(&mut self.rows, history);
        let count = local.groups.len();
        if count != 0 {
            let parent = self
                .rows
                .get(anchor)
                .and_then(|row| Some((row.oid.as_deref()?, row.text.as_str())));
            let lines = history.insert_local(
                anchor,
                parent,
                local
                    .groups
                    .iter()
                    .map(|selection| selection.group.history_title()),
            );
            self.rows.splice(
                anchor..anchor,
                lines.into_iter().map(|text| Row { oid: None, text }),
            );
            local.shown = Some((anchor, local.groups.clone()));
        }
        let translate = |row: usize| {
            if let Some((at, len)) = old {
                if row >= at + len {
                    return row - len + count;
                }
                if row >= at {
                    return at;
                }
            } else if row >= anchor && row != 0 {
                return row + count;
            }
            row
        };
        let group = local.restore.take().or(selected);
        let restored = group.and_then(|group| {
            local
                .groups
                .iter()
                .position(|selection| selection.group == group)
        });
        if restored.is_some() {
            self.pending_line = None;
        }
        self.position = restored
            .map_or_else(|| translate(self.position), |offset| anchor + offset)
            .min(self.rows.len().saturating_sub(1));
        self.top = translate(self.top);
        true
    }
}

impl Browser {
    pub(super) fn start_local_changes(
        &mut self,
        pane: &mut PaneState,
        restore: Option<Group>,
    ) -> io::Result<()> {
        if pane.format != Format::History
            || !matches!(pane.source, Source::Git { stdin: false, .. })
        {
            return Ok(());
        }
        pane.periodic_refs = self
            .refresh_interval()
            .map(|_| self.context.refs())
            .transpose()?;
        if !self.config.enabled(b"show-changes", true) {
            return Ok(());
        }
        let Some(repo) = self
            .context
            .discover()?
            .filter(|repo| repo.work_tree.is_some())
        else {
            return Ok(());
        };
        let show_untracked = self.config.enabled(b"show-untracked", true);
        let paths = &pane.history_paths;
        let filtered = !paths.is_empty();
        let request = self.start(self.status_command_for(show_untracked, paths))?;
        pane.local_changes = Some(LocalChanges {
            status: Status::new(repo, show_untracked),
            request: Some(request),
            bytes: Vec::new(),
            head: String::new(),
            scanned: 0,
            filtered,
            groups: Vec::new(),
            shown: None,
            restore,
        });
        Ok(())
    }

    pub(super) fn receive_local_changes(
        &mut self,
        id: u64,
        kind: ReadEventKind,
    ) -> io::Result<bool> {
        let matches = |pane: &PaneState| {
            pane.local_changes.as_ref().is_some_and(|local| {
                local
                    .request
                    .as_ref()
                    .is_some_and(|(request, _)| *request == id)
            })
        };
        let index = self
            .panes
            .iter()
            .position(|pane| pane.as_ref().is_some_and(matches));
        let pane = match index {
            Some(index) => self.panes[index].as_mut(),
            None => self
                .help
                .as_mut()
                .and_then(|help| help.saved.as_mut())
                .filter(|pane| matches(pane)),
        };
        let Some(pane) = pane else { return Ok(false) };
        let local = pane.local_changes.as_mut().unwrap();
        match kind {
            ReadEventKind::Batch(bytes) => {
                local.bytes.extend_from_slice(&bytes);
                Ok(false)
            }
            ReadEventKind::Finished(output) if output.status.success() => {
                local.request = None;
                let (head, groups, changed) = local
                    .status
                    .read_history(&std::mem::take(&mut local.bytes))?;
                let polling = !local.head.is_empty();
                let moved = polling && local.head != head;
                local.head = head;
                local.groups = groups;
                if moved && let Some(index) = index {
                    self.refresh_pane(index)?;
                    Ok(true)
                } else {
                    let refreshed = pane.project_local_changes();
                    if polling
                        && index == Some(0)
                        && let Some(stage) =
                            self.panes[1].as_ref().and_then(|pane| pane.stage.as_ref())
                        && changed[stage.group as usize]
                    {
                        self.refresh_stage_child()?;
                        return Ok(true);
                    }
                    Ok(refreshed)
                }
            }
            ReadEventKind::Finished(output) => {
                local.request = None;
                pane.status = Some(output.to_string());
                Ok(true)
            }
            ReadEventKind::Error(error) => Err(error),
        }
    }

    pub(super) fn refresh_pane(&mut self, index: usize) -> io::Result<()> {
        let focus = self.focus;
        self.focus = index;
        let result = self.refresh();
        self.focus = focus;
        result
    }

    fn refresh_stage_child(&mut self) -> io::Result<()> {
        let focus = self.focus;
        self.focus = 1;
        let result = self.refresh_status_view();
        self.focus = focus;
        result
    }

    pub(in crate::terminal) fn refresh_after_command(&mut self) -> io::Result<()> {
        if self.config.value(b"refresh-mode") == Some(b"manual") {
            return Ok(());
        }
        if self.panes[0]
            .as_ref()
            .is_some_and(|pane| pane.format == Format::History)
            && self.focus == 1
        {
            self.refresh_pane(0)?;
        }
        let pane = self.panes[self.focus].as_ref().unwrap();
        if pane.references.is_some() {
            self.refresh_references_after_command()?;
        } else if matches!(pane.source, Source::Status)
            || pane.format == Format::History
                && matches!(pane.source, Source::Git { stdin: false, .. })
        {
            self.refresh()?;
        }
        Ok(())
    }

    pub(in crate::terminal) fn refresh_interval(&self) -> Option<std::time::Duration> {
        (self.config.value(b"refresh-mode") == Some(b"periodic")).then(|| {
            let seconds = self
                .config
                .value(b"refresh-interval")
                .and_then(|value| std::str::from_utf8(value).ok()?.parse::<u32>().ok())
                .unwrap_or(10)
                .max(1);
            std::time::Duration::from_secs(seconds.into())
        })
    }

    pub(in crate::terminal) fn refresh_periodic(&mut self) -> io::Result<()> {
        if self.loading() {
            return Ok(());
        }
        let Some(index) = self.panes.iter().position(|pane| {
            pane.as_ref().is_some_and(|pane| {
                pane.format == Format::History
                    && matches!(pane.source, Source::Git { stdin: false, .. })
            })
        }) else {
            return Ok(());
        };
        let refs = self.context.refs()?;
        let pane = self.panes[index].as_mut().unwrap();
        if pane
            .periodic_refs
            .as_ref()
            .is_some_and(|previous| previous != &refs)
        {
            return self.refresh_pane(index);
        }
        pane.periodic_refs = Some(refs);
        let pane = self.panes[index].as_ref().unwrap();
        let Some(local) = &pane.local_changes else {
            return Ok(());
        };
        let command = self.status_command_for(
            self.config.enabled(b"show-untracked", true),
            &pane.history_paths,
        );
        debug_assert!(local.request.is_none());
        let request = self.start(command)?;
        self.panes[index]
            .as_mut()
            .unwrap()
            .local_changes
            .as_mut()
            .unwrap()
            .request = Some(request);
        Ok(())
    }
}
