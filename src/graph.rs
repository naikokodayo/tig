// SPDX-License-Identifier: GPL-2.0-or-later
// Graph layout and glyph rules adapted from Tig graph-v1.c and graph-v2.c.
// Copyright (c) 2006-2026 Jonas Fonseca <jonas.fonseca@gmail.com>

use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Mode {
    Off,
    V1,
    #[default]
    V2,
}

#[derive(Clone, Default)]
struct Lane {
    id: Option<Arc<[u8]>>,
    boundary: bool,
    shifted: bool,
    initial: bool,
}

pub struct Graph {
    mode: Mode,
    lanes: Vec<Lane>,
    previous: Vec<Lane>,
    next: Vec<Lane>,
    previous_commit: usize,
}

impl Graph {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            lanes: Vec::new(),
            previous: Vec::new(),
            next: Vec::new(),
            previous_commit: 0,
        }
    }

    pub fn render(&mut self, id: &[u8], parents: &[&[u8]], boundary: bool, ascii: bool) -> String {
        if self.mode == Mode::Off {
            return String::new();
        }
        let position = self
            .lanes
            .iter()
            .position(|lane| lane.id.as_deref() == Some(id))
            .or_else(|| {
                if self.mode == Mode::V1 {
                    self.lanes.iter().rposition(|lane| lane.id.is_none())
                } else {
                    self.lanes.iter().position(|lane| lane.id.is_none())
                }
            })
            .unwrap_or(self.lanes.len());
        let parents: Vec<_> = parents
            .iter()
            .map(|&id| Lane {
                id: Some(Arc::from(id)),
                boundary,
                ..Lane::default()
            })
            .collect();
        let width = self.lanes.len().max(position + parents.len().max(1));
        let filler = Lane {
            boundary,
            ..Lane::default()
        };
        let mut output = String::new();
        if self.mode == Mode::V1 {
            self.render_v1(id, parents, position, width, filler, ascii, &mut output);
        } else {
            self.render_v2(id, &parents, position, width, filler, ascii, &mut output);
        }
        while self.lanes.len() > 1 && self.lanes.last().is_some_and(|lane| lane.id.is_none()) {
            self.lanes.pop();
        }
        self.previous.truncate(self.lanes.len());
        self.next.truncate(self.lanes.len());
        output
    }

    fn render_v1(
        &mut self,
        id: &[u8],
        mut parents: Vec<Lane>,
        position: usize,
        width: usize,
        filler: Lane,
        ascii: bool,
        output: &mut String,
    ) {
        if parents.is_empty() {
            parents.push(filler.clone());
        }
        let added = width - self.lanes.len();
        self.lanes
            .splice(position..position, std::iter::repeat_n(filler, added));
        let mut branched = false;
        for i in 0..position {
            let lane = &mut self.lanes[i];
            let glyph = match (branched, lane.id.is_some()) {
                (true, true) => ("─│", "-|"),
                (true, false) => ("──", "--"),
                (false, true) => (" │", " |"),
                _ => ("  ", "  "),
            };
            if lane.id.is_some()
                && parents
                    .iter()
                    .any(|parent| parent.id.is_none() || parent.id == lane.id)
            {
                lane.initial = true;
            }
            if lane.id.as_deref() == Some(id) {
                branched = true;
                lane.id = None;
            }
            push(output, glyph, i, ascii);
        }
        let merge = parents.len() > 1;
        let end = position + parents.len();
        for (i, parent) in (position..end).zip(parents) {
            let old = &mut self.lanes[i];
            let glyph = if i == position {
                node(
                    old.boundary || parent.boundary,
                    old.initial || parent.id.is_none(),
                    merge,
                )
            } else if old.id == parent.id {
                ("━┪", "-+")
            } else if i + 1 < end {
                ("━┯", "-.")
            } else {
                ("━┑", "-.")
            };
            push(output, glyph, i, ascii);
            *old = parent;
        }
        for i in end..width {
            let across = self.lanes[width - 1].id.as_deref() == Some(id);
            let lane = &mut self.lanes[i];
            let glyph = if lane.id.as_deref() == Some(id) {
                lane.id = None;
                if across && i + 1 != width {
                    ("─┴", "-+")
                } else {
                    ("─┘", "-'")
                }
            } else {
                match (across, lane.id.is_some()) {
                    (true, true) => ("─│", "-|"),
                    (false, true) => (" │", " |"),
                    (true, false) => ("──", "--"),
                    _ => ("  ", "  "),
                }
            };
            push(output, glyph, i, ascii);
        }
    }

    fn render_v2(
        &mut self,
        id: &[u8],
        parents: &[Lane],
        position: usize,
        width: usize,
        filler: Lane,
        ascii: bool,
        output: &mut String,
    ) {
        self.lanes.resize(width, filler.clone());
        self.previous.resize(width, filler.clone());
        self.next.resize(width, filler.clone());
        for lane in &mut self.next {
            if lane.id.as_deref() == Some(id) {
                lane.id = None;
            }
        }
        let mut vacancies = self.next.iter_mut().filter(|lane| lane.id.is_none());
        let mut parents_left = parents.iter();
        for (vacancy, parent) in vacancies.by_ref().zip(parents_left.by_ref()) {
            *vacancy = parent.clone();
        }
        for parent in parents_left {
            self.next.push(parent.clone());
            self.lanes.push(filler.clone());
            self.previous.push(filler.clone());
        }
        let width = self.lanes.len();
        for i in (1..width).rev() {
            let lane = &self.next[i];
            if i != position
                && i != position + 1
                && lane.id.as_deref() != Some(id)
                && lane.id == self.next[i - 1].id
                && !(has_parent(parents, lane) && self.previous[i].id.is_none())
                && (self.next[i - 1].id != self.previous[i - 1].id || self.previous[i - 1].shifted)
            {
                self.next[i] = self.next.get(i + 1).cloned().unwrap_or_default();
            }
        }
        for i in (0..width - 1).rev() {
            if self.next[i].id.is_none() {
                self.next[i] = self.next[i + 1].clone();
            }
        }
        for i in 0..width {
            let lane = &self.lanes[i];
            let prev = &self.previous[i];
            let next = &self.next[i];
            let left = if i < position { 0 } else { position };
            let right = if i < position { position } else { width };
            let shifted = shift_left(&self.lanes, &self.previous, i);
            let glyph = if i == position {
                node(next.boundary, parents.is_empty(), parents.len() > 1)
            } else {
                let flanks = if i < position {
                    &self.lanes[..i]
                } else {
                    &self.lanes[i + 1..]
                };
                Edges {
                    empty: lane.id.is_none(),
                    up: continues(prev, lane),
                    down: continues(lane, next),
                    right: self.lanes[i + 1..right]
                        .iter()
                        .any(|other| other.id == lane.id),
                    left: lane.id.is_some()
                        && self.lanes[left..i].iter().any(|other| other.id == lane.id),
                    up_left: prev.id.is_some()
                        && self.previous[..i].iter().any(|other| other.id == prev.id),
                    parent: has_parent(parents, next),
                    parent_right: i > position
                        && self.next[i + 1..]
                            .iter()
                            .zip(&self.lanes[i + 1..])
                            .any(|(next, old)| next.id != old.id && has_parent(parents, next)),
                    under_commit: i == self.previous_commit && lane.id == prev.id,
                    flanked: flanks.iter().any(|other| other.id.as_deref() == Some(id)),
                    next_right: self.next[i + 1..].iter().any(|other| other.id == next.id),
                    matches_commit: lane.id.as_deref() == Some(id),
                    shifted,
                    next_shifts: i + 1 < width && shift_left(&self.lanes, &self.previous, i + 1),
                    below_shift: prev.shifted,
                    new: prev.id.is_none()
                        || !self.previous[i..].iter().any(|other| other.id == lane.id),
                    merge: parents.len() > 1,
                }
                .glyph()
            };
            push(output, glyph, i, ascii);
            self.lanes[i].shifted = shifted;
        }
        for i in 0..width {
            self.previous[i] =
                if (i == position && !parents.is_empty()) || self.lanes[i].id.is_none() {
                    self.next[i].clone()
                } else {
                    self.lanes[i].clone()
                };
        }
        self.lanes.clone_from(&self.next);
        self.previous_commit = position;
    }
}

fn continues(from: &Lane, to: &Lane) -> bool {
    from.id == to.id && !from.shifted
}

fn has_parent(parents: &[Lane], lane: &Lane) -> bool {
    lane.id.is_some() && parents.iter().any(|parent| parent.id == lane.id)
}

fn shift_left(row: &[Lane], previous: &[Lane], i: usize) -> bool {
    row[i].id.is_some()
        && row[..i]
            .iter()
            .rposition(|lane| lane.id == row[i].id)
            .is_some_and(|left| !continues(&previous[left], &row[left]))
}

type Glyph = (&'static str, &'static str);

fn node(boundary: bool, initial: bool, merge: bool) -> Glyph {
    if boundary {
        (" ◯", " o")
    } else if initial {
        (" ◎", " I")
    } else if merge {
        (" ●", " M")
    } else {
        (" ∙", " *")
    }
}

fn push(output: &mut String, glyph: Glyph, column: usize, ascii: bool) {
    let text = if ascii { glyph.1 } else { glyph.0 };
    output.push_str(if column == 0 {
        &text[text.chars().next().unwrap().len_utf8()..]
    } else {
        text
    });
}

struct Edges {
    empty: bool,
    up: bool,
    down: bool,
    right: bool,
    left: bool,
    up_left: bool,
    parent: bool,
    parent_right: bool,
    under_commit: bool,
    flanked: bool,
    next_right: bool,
    matches_commit: bool,
    shifted: bool,
    next_shifts: bool,
    below_shift: bool,
    new: bool,
    merge: bool,
}

impl Edges {
    fn glyph(self) -> Glyph {
        let connected = self.up || self.new || self.under_commit;
        let turn_left = connected && (self.matches_commit || self.shifted);
        let crosses = self.flanked || (self.parent_right && self.merge);
        let joins = !self.empty
            && !(self.shifted && self.up_left)
            && !self.next_right
            && self.merge
            && self.up
            && self.left
            && self.parent;
        if joins && self.right {
            ("─┼", "-+")
        } else if joins && self.matches_commit {
            ("─┤", "-|")
        } else if !self.empty && self.down && connected && !self.shifted && crosses {
            ("─│", "-|")
        } else if !self.empty
            && !self.shifted
            && self.down
            && (self.up || !(self.parent_right || self.flanked || self.right))
        {
            (" │", " |")
        } else if turn_left
            && !self.next_shifts
            && !(self.matches_commit && self.right && !self.down)
        {
            ("─╯", "-'")
        } else if !self.down && self.right && !self.below_shift && turn_left {
            ("─┴", "-+")
        } else if self.next_right
            && (self.shifted
                || (!self.down
                    && (self.parent_right || self.right)
                    && (!self.up || self.up_left)
                    && !self.under_commit))
        {
            ("──", "--")
        } else if self.down && self.right && self.up {
            (" ├", " +")
        } else if self.down && self.right && crosses {
            ("─╭", "-.")
        } else if self.down && self.right {
            (" ╭", " .")
        } else if !self.down && self.parent && !self.parent_right && !self.right {
            ("─╮", "-.")
        } else if self.parent && (self.parent_right || self.right) {
            ("─┬", "-+")
        } else {
            ("  ", "  ")
        }
    }
}
