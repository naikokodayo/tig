// SPDX-License-Identifier: GPL-3.0-or-later
// Keymap order, request descriptions and toggle labels come from Tig by Jonas Fonseca.
use super::*;
use crate::config::Binding;
use ratatui::crossterm::event::{KeyEvent, KeyModifiers};
use std::collections::BTreeSet;

const REQUESTS: &str = include_str!("../../../include/tig/request.h");
const VIEWS: &str = include_str!("../../../include/tig/tig.h");
const TOGGLES: &str = include_str!("../../tig.c");

struct Entry {
    keys: String,
    action: String,
    description: String,
}

type Group = (&'static str, Vec<Entry>);

fn views() -> impl Iterator<Item = &'static str> {
    VIEWS
        .split_once("#define VIEW_INFO(_)")
        .unwrap()
        .1
        .lines()
        .skip(1)
        .map_while(|line| line.trim().strip_prefix("_("))
        .filter_map(|line| Some(line.split_once(',')?.1.split_once(')')?.0.trim()))
}

fn requests() -> Vec<(&'static str, String, String)> {
    let mut group = "";
    let mut requests = Vec::new();
    for line in REQUESTS.lines().map(str::trim) {
        if let Some(text) = line.strip_prefix("REQ_GROUP(\"") {
            group = text.split('"').next().unwrap();
        } else if line.starts_with("VIEW_INFO(VIEW_REQ)") {
            requests.extend(
                views().map(|view| (group, format!("view-{view}"), format!("Show {view} view"))),
            );
        } else if let Some(entry) = line.strip_prefix("REQ_(") {
            let (name, text) = entry.split_once(',').unwrap();
            if name != "NONE" {
                let description = text.split('"').nth(1).unwrap();
                requests.push((
                    group,
                    name.to_ascii_lowercase().replace('_', "-"),
                    description.into(),
                ));
            }
        }
    }
    requests
}

fn toggle_entries() -> Vec<Entry> {
    TOGGLES
        .split_once("#define TOGGLE_MENU_INFO(_)")
        .unwrap()
        .1
        .lines()
        .skip(1)
        .map_while(|line| line.trim().strip_prefix("_('"))
        .filter_map(|line| {
            let (key, entry) = line.split_once("',")?;
            let mut quoted = entry.split('"');
            let description = quoted.nth(1)?;
            let action = quoted.nth(1)?;
            Some(Entry {
                keys: key.into(),
                action: action.into(),
                description: description.into(),
            })
        })
        .collect()
}

fn key_name(key: &KeyEvent) -> String {
    match key.code {
        KeyCode::Char(ch) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            format!("<Ctrl-{}>", ch.to_ascii_uppercase())
        }
        KeyCode::Char(ch) if key.modifiers.contains(KeyModifiers::ALT) => format!("<Esc>{ch}"),
        KeyCode::Char(' ') => "<Space>".into(),
        KeyCode::Char(',') => "','".into(),
        KeyCode::Char(ch) => ch.to_string(),
        KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) => "<ScrollBack>".into(),
        KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) => "<ScrollFwd>".into(),
        KeyCode::Esc => "<Escape>".into(),
        KeyCode::F(number) => format!("<F{number}>"),
        code => format!("<{code:?}>"),
    }
}

fn keys(binding: &Binding) -> String {
    binding.keys.iter().map(key_name).collect()
}

fn command(binding: &Binding) -> Option<(&'static str, String)> {
    let [first, tail @ ..] = binding.request.as_slice() else {
        return None;
    };
    let (group, prefix, body) = if let Some(body) = first.strip_prefix(b":") {
        let group = if body == b"toggle" {
            "Option toggling:"
        } else {
            "Internal commands:"
        };
        (group, ":".to_owned(), body)
    } else {
        const FLAGS: &[u8] = b"!@?<+>";
        let body = first.trim_ascii_start();
        let end = body.iter().take_while(|byte| FLAGS.contains(byte)).count();
        if end == 0 {
            return None;
        }
        let flags = &body[..end];
        let prefix: String = FLAGS[1..]
            .iter()
            .filter(|flag| flags.contains(flag))
            .map(|&flag| char::from(flag))
            .collect();
        (
            "External commands:",
            if prefix.is_empty() {
                "!".into()
            } else {
                prefix
            },
            &body[end..],
        )
    };
    let words = std::iter::once(body)
        .filter(|body| !body.is_empty())
        .chain(tail.iter().map(Vec::as_slice))
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>();
    Some((group, prefix + &words.join(" ")))
}

pub(super) struct Help {
    pub(super) saved: Option<PaneState>,
    focus: usize,
    zoom: bool,
    collapsed: BTreeSet<&'static str>,
    all_collapsed: bool,
    sections: Vec<Option<&'static str>>,
}

impl Help {
    fn rows(&mut self, config: &Config) -> Vec<Row> {
        let requests = requests();
        let mut maps = Vec::<(&str, Vec<Group>)>::new();
        let mut key_width = 0;
        let mut name_width = 0;
        for map in ["generic", "search"].into_iter().chain(views()) {
            let bindings = config.bindings_for(map.as_bytes());
            let mut groups = Vec::<Group>::new();
            for (group, action, description) in &requests {
                let keys = bindings
                    .iter()
                    .filter(|b| b.request[0] == action.as_bytes())
                    .map(keys)
                    .collect::<Vec<_>>()
                    .join(", ");
                if !keys.is_empty() {
                    if groups.last().is_none_or(|(previous, _)| previous != group) {
                        groups.push((group, Vec::new()));
                    }
                    if !self.collapsed.contains(map) {
                        key_width = key_width.max(keys.len());
                        name_width = name_width.max(action.len());
                    }
                    groups.last_mut().unwrap().1.push(Entry {
                        keys,
                        action: action.clone(),
                        description: description.clone(),
                    });
                }
            }
            let mut commands = bindings
                .iter()
                .filter_map(|b| Some((b, command(b)?)))
                .collect::<Vec<_>>();
            commands.sort_by_key(|(binding, _)| binding.order);
            for group in [
                "Option toggling:",
                "Internal commands:",
                "External commands:",
            ] {
                let entries: Vec<_> = commands
                    .iter()
                    .filter(|(_, (category, _))| *category == group)
                    .map(|(binding, (_, action))| Entry {
                        keys: keys(binding),
                        action: action.clone(),
                        description: String::new(),
                    })
                    .collect();
                if !entries.is_empty() {
                    if !self.collapsed.contains(map) {
                        key_width = key_width
                            .max(entries.iter().map(|entry| entry.keys.len()).max().unwrap());
                    }
                    groups.push((group, entries));
                }
            }
            if !groups.is_empty() {
                maps.push((map, groups));
            }
        }
        let key_width = key_width + 2;
        let toggles = if self.collapsed.contains("toggle") {
            Vec::new()
        } else {
            toggle_entries()
        };
        name_width = name_width.max(
            toggles
                .iter()
                .map(|entry| entry.action.len())
                .max()
                .unwrap_or(0),
        );
        let mut rows = Vec::new();
        self.sections.clear();
        let mut push = |text: String, section| {
            rows.push(Row { oid: None, text });
            self.sections.push(section);
        };
        push("Quick reference for tig keybindings:".into(), None);
        let collapse = if self.all_collapsed {
            "[+] Expand"
        } else {
            "[-] Collapse"
        };
        push(format!("{collapse} all sections"), Some(""));
        push(String::new(), None);
        for (map, groups) in maps {
            let collapsed = self.collapsed.contains(map);
            let icon = if collapsed { '+' } else { '-' };
            push(format!("[{icon}] {map} bindings"), Some(map));
            if collapsed {
                continue;
            }
            for (group, entries) in groups {
                push(group.into(), None);
                for entry in entries {
                    let Entry {
                        keys,
                        action,
                        description,
                    } = entry;
                    let row = if description.is_empty() {
                        format!("{keys:>key_width$} {action}")
                    } else {
                        format!("{keys:>key_width$} {action:<name_width$} {description}")
                    };
                    push(row, None);
                }
            }
        }
        let collapsed = self.collapsed.contains("toggle");
        let icon = if collapsed { '+' } else { '-' };
        push(format!("[{icon}] toggle bindings"), Some("toggle"));
        if !collapsed {
            push("Toggle keys (enter: o <key>):".into(), None);
            for Entry {
                keys,
                action,
                description,
            } in toggles
            {
                push(
                    format!("{keys:>key_width$} {action:<name_width$} Toggle {description}"),
                    None,
                );
            }
        }
        rows
    }
}

impl Browser {
    pub(super) fn open_help(&mut self) {
        if self.help.is_none() {
            let previous = self.panes[self.focus].as_ref().unwrap().label;
            self.help = Some(Help {
                saved: self.panes[1].take(),
                focus: self.focus,
                zoom: self.zoom,
                collapsed: views().filter(|&name| name != previous).collect(),
                all_collapsed: false,
                sections: Vec::new(),
            });
            self.focus = 1;
            self.zoom = true;
            self.panes[1] = Some(PaneState::new("help", Format::Text, Source::Input));
        }
        self.refresh_help();
    }

    pub(super) fn refresh_help(&mut self) {
        let help = self.help.as_mut().unwrap();
        let pane = self.panes[1].as_mut().unwrap();
        pane.rows = help.rows(&self.config);
        pane.position = pane.position.min(pane.rows.len() - 1);
        pane.top = pane.top.min(pane.position);
        pane.status = None;
    }

    pub(super) fn enter_help(&mut self) {
        let help = self.help.as_mut().unwrap();
        let position = self.panes[1].as_ref().unwrap().position;
        match help.sections[position] {
            Some("") => {
                help.all_collapsed = !help.all_collapsed;
                help.collapsed.clear();
                if help.all_collapsed {
                    help.collapsed.extend(["generic", "search", "toggle"]);
                    help.collapsed.extend(views());
                }
            }
            Some(section) if !help.collapsed.remove(section) => {
                help.collapsed.insert(section);
            }
            Some(_) => {}
            None => return,
        }
        self.refresh_help();
    }

    pub(super) fn close_help(&mut self) {
        let help = self.help.take().unwrap();
        self.panes[1] = help.saved;
        self.focus = help.focus;
        self.zoom = help.zoom;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse_keys, words};

    #[test]
    fn help_rebuilds_from_runtime_bindings_and_restores_the_previous_pane() -> io::Result<()> {
        let mut config = Config::default();
        for binding in [
            "bind generic h view-help",
            "bind generic k move-up",
            "bind generic j move-down",
            "bind generic q view-close",
            "bind generic ? search-back",
            "bind generic # show-version",
        ] {
            assert!(config.set(&mut words(binding.as_bytes(), false)?));
        }
        let mut browser = Browser::new(
            crate::cli::parse([], false).unwrap(),
            Context::new(std::env::current_dir()?),
            Arc::new(|| {}),
            config,
            Rect::new(0, 0, 100, 30),
        )?;
        browser.panes[browser.focus]
            .as_mut()
            .unwrap()
            .line(b"original pager data");
        let area = Rect::new(0, 0, 100, 30);
        let press = |browser: &mut Browser, name: &[u8]| -> io::Result<()> {
            for key in parse_keys(name)? {
                assert!(!browser.dispatch_key(key, area)?);
            }
            Ok(())
        };
        press(&mut browser, b"h")?;
        assert_eq!(browser.panes[1].as_ref().unwrap().label, "help");
        press(&mut browser, b"jjk")?;
        assert_eq!(browser.panes[1].as_ref().unwrap().position, 1);
        browser.command_line(b":bind generic <Hash> none", area)?;
        browser.command_line(b":bind GENERIC xy !?@printf '%(file)'", area)?;
        browser.command_line(b":bind help <pagedown> move_page_down", area)?;
        let rows = &browser.panes[1].as_ref().unwrap().rows;
        assert!(rows
            .iter()
            .any(|row| row.text.trim() == "xy @?printf %(file)"));
        assert!(!rows.iter().any(|row| row.text.contains("show-version")));
        assert!(rows.iter().any(|row| row.text == "[+] help bindings"));
        browser.command_line(b":2", area)?;
        browser.command_line(b":enter", area)?;
        browser.command_line(b":enter", area)?;
        let rows = &browser.panes[1].as_ref().unwrap().rows;
        assert!(rows
            .iter()
            .any(|row| row.text.contains("<PageDown> move-page-down")));
        press(&mut browser, b"q")?;
        let pager = browser.panes[browser.focus].as_ref().unwrap();
        assert_eq!(pager.label, "pager");
        assert_eq!(pager.rows[0].text, "original pager data");
        assert_eq!(pager.position, 0);
        Ok(())
    }
}

impl PaneState {
    pub(super) fn help_title(&self, width: u16, height: usize) -> String {
        let len = self.rows.len();
        let percent = (self.top + height).min(len) * 100 / len.max(1);
        let percent = format!(" {percent}%");
        let width = usize::from(width).saturating_sub(percent.len());
        let title = format!("[help] - line {} of {len}", self.position + 1);
        let title = &title[..title.len().min(width)];
        format!("{title:<width$}{percent}")
    }
}
