// SPDX-License-Identifier: GPL-3.0-or-later
// Compatibility names and diagnostics follow Tig's src/options.c.
use super::builtin::{
    option_kind, OptionKind, BIND_ALIASES, COLOR_ALIASES, OBSOLETE_OPTIONS, REQUEST_GROUPS, VIEWS,
};
use super::{color, normalize_option, Config};
use unicode_width::UnicodeWidthStr;

const COLUMNS: &[&str] = &[
    "author",
    "committer",
    "date",
    "id",
    "file-name",
    "file-size",
    "line-number",
    "mode",
    "ref",
    "commit-title",
    "section",
    "status",
    "text",
];

fn remap<'a>(from: &str, entries: &'a [(&str, &str)]) -> Option<&'a str> {
    entries
        .iter()
        .find_map(|&(key, value)| (key == from).then_some(value))
}

fn known_request(name: &str) -> bool {
    REQUEST_GROUPS
        .iter()
        .any(|(_, requests)| requests.iter().any(|&(request, _)| request == name))
        || name
            .strip_prefix("view-")
            .is_some_and(|view| VIEWS.contains(&view))
}

fn flags(action: &[u8]) -> Result<(), String> {
    match action.first() {
        Some(flag) if b":!?@<+>".contains(flag) => Ok(()),
        Some(&flag) => Err(format!(
            "Unknown command flag '{}'; expected one of :!?@<+>",
            char::from(flag)
        )),
        None => Err("Invalid key binding: bind keymap key action".into()),
    }
}

pub(super) fn bad_words(line: &[u8], error: std::io::Error) -> String {
    let mut tokens = line.trim_ascii().splitn(3, u8::is_ascii_whitespace);
    if tokens.next() == Some(b"bind") {
        let rest = line.trim_ascii_start()[4..].trim_ascii_start();
        if let Some(i) = rest.iter().position(u8::is_ascii_whitespace) {
            let key = rest[i..].trim_ascii_start();
            if let [quote @ (b'\'' | b'"'), tail @ ..] = key
                && let Some(end) = tail.iter().position(|byte| byte == quote)
            {
                return flags(
                    tail[end + 1..]
                        .split(u8::is_ascii_whitespace)
                        .skip(1)
                        .find(|part| !part.is_empty())
                        .unwrap_or_default(),
                )
                .err()
                .unwrap_or_else(|| "Invalid key binding: bind keymap key action".into());
            }
        }
        return "Invalid key binding: bind keymap key action".into();
    }
    error.to_string()
}

pub(super) fn validate(config: &Config, args: &mut [Vec<u8>]) -> Result<Option<String>, String> {
    let command = args[0].as_slice();
    match command {
        b"set" => validate_set(config, &mut args[1..]),
        b"bind" => validate_bind(&mut args[1..]),
        b"color" => validate_color(&mut args[1..]),
        _ => Err(format!(
            "Unknown option command: {}",
            String::from_utf8_lossy(command)
        )),
    }
}

fn validate_set(config: &Config, args: &mut [Vec<u8>]) -> Result<Option<String>, String> {
    let [key, op, values @ ..] = args else {
        return Err("Invalid set command: set option = value".into());
    };
    normalize_option(key);
    let name = String::from_utf8_lossy(key).into_owned();
    if !matches!(op.as_slice(), b"=" | b"+=") {
        return Err(format!("No value assigned to {name}"));
    }
    if let Some(column) = remap(&name, OBSOLETE_OPTIONS) {
        return Err(format!(
            "{name} is obsolete; see tigrc(5) for how to set the {column} column option"
        ));
    }
    let mut warning = None;
    match name.as_str() {
        "read-git-colors" => {
            return Err("read-git-colors has been obsoleted by the git-colors option".into())
        }
        "cmdline-args" => {
            return Err(
                "cmdline-args is obsolete; use view-specific options instead, e.g. main-options"
                    .into(),
            )
        }
        "status-untracked-dirs" => {
            *key = b"status-show-untracked-dirs".to_vec();
            warning =
                Some("status-untracked-dirs has been renamed to status-show-untracked-dirs".into());
        }
        _ => {}
    }
    let normalized =
        std::str::from_utf8(key).map_err(|_| format!("Unknown option name: {name}"))?;
    let column = option_kind(normalized)
        .is_none()
        .then(|| normalized.split_once("-view-"))
        .flatten();
    let view = column.map(|(view, _)| format!("{view}-view"));
    let kind = option_kind(view.as_deref().unwrap_or(normalized))
        .ok_or_else(|| format!("Unknown option name: {name}"))?;
    if op == b"+=" && kind != OptionKind::Args {
        return Err(format!("Option {name} does not support +="));
    }
    if kind == OptionKind::Args {
        return Ok(warning);
    }
    let Some(value) = values.first_mut() else {
        return Err("Invalid set command: set option = value".into());
    };
    let text = String::from_utf8_lossy(value);
    if let (Some((view_name, field)), Some(view)) = (column, view) {
        let (column, property) = COLUMNS
            .iter()
            .find_map(|&column| {
                if field == column {
                    Some((column, "display"))
                } else {
                    field
                        .strip_prefix(column)?
                        .strip_prefix('-')
                        .map(|suffix| (column, suffix))
                }
            })
            .ok_or_else(|| format!("Failed to parse view column type: {text}"))?;
        if !config.values(view.as_bytes()).is_empty()
            && !config
                .values(view.as_bytes())
                .iter()
                .any(|word| word.split(|&byte| byte == b':').next() == Some(column.as_bytes()))
        {
            return Err(format!(
                "The {view_name} view does not have a {column} column configured"
            ));
        }
        if !matches!(
            property,
            "display"
                | "width"
                | "maxwidth"
                | "interval"
                | "local"
                | "format"
                | "use-author"
                | "graph"
                | "refs"
                | "overflow"
                | "commit-title-overflow"
        ) {
            return Err(format!("Unknown option `{property}' for column {column}"));
        }
        if column == "date" && property == "display" {
            match value.as_slice() {
                b"local" => return Err("'local' is no longer supported for date-display, use the 'date-local' column option".into()),
                b"short" => return Err("'short' is no longer supported for date-display, use the 'custom' display mode and set 'date-format'".into()),
                _ => {}
            }
        }
    } else if kind == OptionKind::Scalar {
        match normalized {
            "tab-size" => {
                if !text.parse::<i32>().is_ok_and(|n| (1..=1024).contains(&n)) {
                    return Err("Value must be between 1 and 1024".into());
                }
            }
            "split-view-height" | "split-view-width" | "horizontal-scroll" => {
                let percent = text.strip_suffix('%');
                let number = percent
                    .unwrap_or(&text)
                    .parse::<i32>()
                    .map_err(|_| "Invalid double or percentage".to_owned())?;
                if percent.is_some() && number >= 100 {
                    *value = b"99%".to_vec();
                    warning = Some("Percentage is larger than 100%".into());
                } else if percent.is_some() && number < 0 {
                    *value = b"1".to_vec();
                    warning = Some("Percentage is less than 0%".into());
                }
            }
            "ignore-space"
                if !matches!(
                    value.as_slice(),
                    b"no"
                        | b"all"
                        | b"some"
                        | b"at-eol"
                        | b"yes"
                        | b"true"
                        | b"false"
                        | b"0"
                        | b"1"
                ) =>
            {
                warning = Some(format!(
                    "'{text}' is not a valid value for ignore-space; using no"
                ));
                *value = b"no".to_vec();
            }
            "truncation-delimiter" => {
                if matches!(value.as_slice(), b"utf-8" | b"utf8") {
                    *value = "⋯".as_bytes().to_vec();
                } else if std::str::from_utf8(value)
                    .map_or(true, |delimiter| delimiter.width() != 1)
                {
                    *value = b"~".to_vec();
                }
            }
            _ => {}
        }
        if values.len() != 1 {
            return Err(format!("Option {name} only takes one value"));
        }
    }
    Ok(warning)
}

pub(super) fn column_assignment(key: &[u8]) -> bool {
    column_suffix(key).is_some_and(|field| COLUMNS.iter().any(|column| field == column.as_bytes()))
}

fn column_suffix(key: &[u8]) -> Option<&[u8]> {
    let at = key.windows(6).position(|window| window == b"-view-")?;
    Some(&key[at + 6..])
}

fn validate_bind(args: &mut [Vec<u8>]) -> Result<Option<String>, String> {
    let [_, keys, action, ..] = args else {
        return Err("Invalid key binding: bind keymap key action".into());
    };
    let text = String::from_utf8_lossy(keys);
    if let Some(rest) = text.strip_prefix("^[") {
        return Err(format!(
            "Escape key combo must now use '<Esc>{rest}' instead of '{text}'"
        ));
    }
    if let Some(rest) = text
        .strip_prefix('^')
        .filter(|rest| rest.chars().count() == 1)
    {
        return Err(format!(
            "Control key mapping must now use '<Ctrl-{rest}>' instead of '{text}'"
        ));
    }
    if text.starts_with('<') && !text.contains('>') {
        return Err(format!("Missing '>' from key mapping: {text}"));
    }
    if text.eq_ignore_ascii_case("enter")
        || (text.len() > 1
            && text.starts_with('F')
            && text[1..].bytes().all(|b| b.is_ascii_digit()))
    {
        *keys = format!("<{text}>").into_bytes();
    }
    if action.first().is_some_and(u8::is_ascii_alphabetic) {
        normalize_option(action);
    }
    let name = String::from_utf8_lossy(action).into_owned();
    if name == "view-branch" {
        *action = b"view-refs".to_vec();
        return Ok(Some("view-branch has been renamed to view-refs".into()));
    }
    if name == "none" || known_request(&name) {
        return Ok(None);
    }
    if let Some(mapped) = remap(&name, BIND_ALIASES) {
        let replacement = match name.as_str() {
            "diff-context-down" => ":toggle diff-context -1".into(),
            "diff-context-up" => ":toggle diff-context +1".into(),
            _ if mapped.starts_with(':') => mapped.to_owned(),
            _ => format!(":toggle {mapped}"),
        };
        *action = replacement.as_bytes().to_vec();
        return Ok(Some(format!("{name} has been replaced by `{replacement}'")));
    }
    flags(action)?;
    Ok(None)
}

fn validate_color(args: &mut [Vec<u8>]) -> Result<Option<String>, String> {
    let [name, fg, bg, attrs @ ..] = args else {
        return Err("Invalid color mapping: color area fgcolor bgcolor [attrs]".into());
    };
    for value in [fg, bg] {
        value.make_ascii_lowercase();
        if color(value).is_none() {
            return Err(format!("Unknown color: {}", String::from_utf8_lossy(value)));
        }
    }
    for value in attrs {
        value.make_ascii_lowercase();
        if !matches!(
            value.as_slice(),
            b"normal" | b"blink" | b"bold" | b"dim" | b"reverse" | b"standout" | b"underline"
        ) {
            return Err(format!(
                "Unknown color attribute: {}",
                String::from_utf8_lossy(value)
            ));
        }
    }
    let old = String::from_utf8_lossy(name).into_owned();
    match remap(&old, COLOR_ALIASES) {
        Some("") => Err(format!("{old} is obsolete")),
        Some(new) => {
            *name = new.trim_matches('\'').as_bytes().to_vec();
            Ok(Some(format!("{old} has been replaced by {new}")))
        }
        None => Ok(None),
    }
}
