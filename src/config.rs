// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(unix)]
use crate::git::trace::TraceCommand as _;
use crate::git::Context;

pub(crate) mod builtin;
mod syntax;
use crate::platform::OsStrExt;
#[cfg(all(test, unix))]
use crate::platform::OsStringExt;
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    style::{Color, Modifier, Style},
};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

type Words = Vec<Vec<u8>>;

#[derive(Default)]
pub(crate) struct Config {
    pub(crate) pick: bool,
    settings: BTreeMap<Vec<u8>, Words>,
    colors: BTreeMap<Vec<u8>, Words>,
    bindings: BTreeMap<Vec<u8>, Vec<Binding>>,
    generic_unbinds: Vec<(Vec<KeyEvent>, Vec<u8>)>,
    binding_order: usize,
}

pub(crate) struct Binding {
    spelling: Vec<u8>,
    pub(crate) keys: Vec<KeyEvent>,
    pub(crate) request: Words,
    pub(crate) order: usize,
}

pub(crate) fn home_path(path: &OsStr, cwd: &Path) -> PathBuf {
    let tail = match path.as_bytes() {
        [b'~', b'/', tail @ ..] => Some(tail),
        #[cfg(windows)]
        [b'~', b'\\', tail @ ..] => Some(tail),
        _ => None,
    };
    if let Some(tail) = tail {
        if let Some(home) = crate::platform::home_directory() {
            // SAFETY: tail comes from this OsStr and starts after an ASCII prefix.
            return home.join(unsafe { OsStr::from_encoded_bytes_unchecked(tail) });
        }
    }
    cwd.join(path)
}

pub(crate) const PICK_COMMIT: &[u8] = b"\0pick-commit";

impl Config {
    pub(crate) fn load(context: &Context, pick: bool) -> io::Result<Self> {
        let cwd = &context.cwd;
        let mut config = Self {
            pick,
            ..Self::default()
        };
        let builtin = match env::var_os("TIGRC_SYSTEM") {
            Some(path) if path.is_empty() => true,
            Some(path) => {
                let _ = config.file(Path::new(&path), cwd, 0);
                false
            }
            #[cfg(windows)]
            None => true,
            #[cfg(unix)]
            None => matches!(
                config.file(Path::new("/usr/local/etc/tigrc"), cwd, 0),
                Ok(false)
            ),
        };
        if builtin && config.read(include_bytes!("../tigrc"), Path::new("<built-in>"), cwd, 0) {
            return Err(io::Error::other("Error in built-in config"));
        }
        if pick {
            // The upstream helper sources TIGRC_USER or ~/.tigrc and bypasses XDG.
            let path = env::var_os("TIGRC_USER")
                .filter(|path| !path.is_empty())
                .unwrap_or_else(|| "~/.tigrc".into());
            let _ = config.file(Path::new(&path), cwd, 0);
            config.store(&mut [
                b"bind".to_vec(),
                b"main".to_vec(),
                b"<Enter>".to_vec(),
                PICK_COMMIT.to_vec(),
            ]);
        } else if let Some(path) = env::var_os("TIGRC_USER") {
            if !path.is_empty() {
                let _ = config.file(Path::new(&path), cwd, 0);
            }
        } else {
            let xdg = env::var_os("XDG_CONFIG_HOME")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "~/.config".into());
            let path = Path::new(&xdg).join("tig/config");
            if matches!(config.file(&path, cwd, 0), Ok(false)) {
                let _ = config.file(Path::new("~/.tigrc"), cwd, 0);
            }
        }
        if let Some(diff) = env::var_os("TIG_DIFF_OPTS").filter(|value| !value.is_empty()) {
            config
                .settings
                .insert(b"diff-options".to_vec(), words(diff.as_bytes(), false)?);
        }
        #[cfg(unix)]
        config.read_git(context)?;
        Ok(config)
    }

    #[cfg(unix)]
    fn read_git(&mut self, context: &Context) -> io::Result<()> {
        let output = context
            .command(["config", "--null", "--list"], false)
            .traced_output()?;
        if !output.status.success() {
            return Ok(());
        }
        for entry in output.stdout.split(|&byte| byte == 0) {
            let Some(i) = entry.iter().position(|&byte| byte == b'\n') else {
                continue;
            };
            let (key, value) = (&entry[..i], &entry[i + 1..]);
            if let Some(name) = key.strip_prefix(b"tig.color.") {
                let mut args = vec![b"color".to_vec(), name.to_vec()];
                if let Ok(values) = words(value, false) {
                    args.extend(values);
                    self.set(&mut args);
                }
            } else if let Some(scope) = key.strip_prefix(b"tig.bind.") {
                let mut args = vec![b"bind".to_vec(), scope.to_vec()];
                if let Ok(values) = words(value, false) {
                    args.extend(values);
                    self.set(&mut args);
                }
            } else if let Some(name) = key.strip_prefix(b"tig.") {
                if let Ok(mut values) = words(value, false) {
                    if values.is_empty() {
                        values.push(Vec::new());
                    }
                    let mut args = vec![b"set".to_vec(), name.to_vec(), b"=".to_vec()];
                    args.extend(values);
                    self.set(&mut args);
                }
            }
        }
        Ok(())
    }

    fn file(&mut self, origin: &Path, cwd: &Path, depth: usize) -> io::Result<bool> {
        if origin.as_os_str().is_empty() {
            return Ok(true);
        }
        if depth >= 32 {
            return Err(io::Error::other("too many nested tigrc sources"));
        }
        let path = home_path(origin.as_os_str(), cwd);
        match fs::read(&path) {
            Ok(bytes) => {
                if self.read(&bytes, origin, cwd, depth) {
                    eprintln!("tig warning: Errors while loading {}.", path.display());
                }
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io::Error::other(format!(
                "Error loading file {}: {error}",
                path.display()
            ))),
        }
    }

    fn read(&mut self, bytes: &[u8], origin: &Path, cwd: &Path, depth: usize) -> bool {
        let mut line = Vec::new();
        let mut errors = false;
        let mut lineno = 0;
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            lineno += 1;
            if let Some(part) = part
                .strip_suffix(b"\\\n")
                .or_else(|| part.strip_suffix(b"\\\r\n"))
            {
                line.extend_from_slice(part);
                line.extend_from_slice(b"  ");
                continue;
            }
            line.extend_from_slice(part);
            let result = self.read_line(&line, cwd, depth);
            line.clear();
            if let Err(error) = result {
                eprintln!("tig warning: {}:{lineno}: {error}", origin.display());
                errors = true;
            }
        }
        if !line.trim_ascii().is_empty() {
            if let Err(error) = self.read_line(&line, cwd, depth) {
                eprintln!("tig warning: {}:{}: {error}", origin.display(), lineno + 1);
                errors = true;
            }
        }
        errors
    }

    fn read_line(&mut self, line: &[u8], cwd: &Path, depth: usize) -> Result<(), String> {
        let line = line.split(|&byte| byte == b'#').next().unwrap();
        let mut args = words(line, false).map_err(|error| syntax::bad_words(line, error))?;
        if args.first().is_some_and(|command| command == b"source") {
            let (path, quiet) = match args.as_slice() {
                [_, path] => (path, false),
                [_, flag, path] if flag == b"-q" => (path, true),
                [_, flag, _] => {
                    return Err(format!(
                        "Invalid source option: {}",
                        String::from_utf8_lossy(flag)
                    ))
                }
                _ => return Err("Invalid source command: source [-q] <path>".into()),
            };
            let origin = Path::new(OsStr::from_bytes(path));
            if !self
                .file(origin, cwd, depth + 1)
                .map_err(|error| error.to_string())?
                && !quiet
            {
                return Err(format!("File does not exist: {}", origin.display()));
            }
            return Ok(());
        }
        self.set_checked(&mut args)
    }

    pub(crate) fn set(&mut self, args: &mut [Vec<u8>]) -> bool {
        self.set_checked(args).is_ok()
    }

    pub(crate) fn set_split_step(&mut self, key: &[u8], step: f64) {
        debug_assert!(matches!(key, b"split-view-width" | b"split-view-height"));
        self.settings
            .insert(key.to_vec(), vec![step.to_string().into_bytes()]);
    }

    pub(crate) fn set_checked(&mut self, args: &mut [Vec<u8>]) -> Result<(), String> {
        if args.is_empty() {
            return Ok(());
        }
        let warning = syntax::validate(self, args)?;
        if !self.store(args) {
            return Err("Invalid configuration command".into());
        }
        warning.map_or(Ok(()), Err)
    }

    fn store(&mut self, args: &mut [Vec<u8>]) -> bool {
        match args {
            [command, name, op, value @ ..] if command == b"set" && op == b"=" => {
                normalize_option(name);
                if name.ends_with(b"-view") {
                    self.settings.retain(|key, _| {
                        !key.strip_prefix(name.as_slice())
                            .is_some_and(|tail| tail.starts_with(b"-"))
                    });
                } else if syntax::column_assignment(name)
                    && let Some(bundle) = value.first()
                {
                    for (i, expr) in bundle.split(|&byte| byte == b',').enumerate() {
                        let (property, setting) = column_expression(i, expr);
                        let key = [name.as_slice(), b"-", property].concat();
                        self.settings.insert(key, vec![setting.to_vec()]);
                    }
                    return true;
                }
                self.settings.insert(std::mem::take(name), value.to_vec());
            }
            [command, name, op, value @ ..] if command == b"set" && op == b"+=" => {
                normalize_option(name);
                self.settings
                    .entry(std::mem::take(name))
                    .or_default()
                    .extend_from_slice(value);
            }
            [command, name, value @ ..] if command == b"color" && value.len() >= 2 => {
                self.colors.insert(std::mem::take(name), value.to_vec());
            }
            [command, scope, keys, request @ ..] if command == b"bind" && !request.is_empty() => {
                let Ok(parsed) = parse_keys(keys) else {
                    return false;
                };
                if parsed.is_empty() {
                    return false;
                }
                scope.make_ascii_lowercase();
                if scope == b"branch" {
                    *scope = b"refs".to_vec();
                }
                if request[0].first().is_some_and(u8::is_ascii_alphabetic) {
                    normalize_option(&mut request[0]);
                    if request[0] == b"view-branch" {
                        request[0] = b"view-refs".to_vec();
                    }
                }
                if scope == b"generic" && request[0] == b"none" {
                    for bindings in self.bindings.values_mut() {
                        bindings.retain(|binding| binding.keys != parsed);
                    }
                    if !self.generic_unbinds.iter().any(|(keys, _)| *keys == parsed) {
                        self.generic_unbinds.push((parsed.clone(), keys.clone()));
                    }
                }
                let bindings = self.bindings.entry(std::mem::take(scope)).or_default();
                self.binding_order += 1;
                let binding = Binding {
                    spelling: std::mem::take(keys),
                    keys: parsed,
                    request: if request[0].starts_with(b":toggle ") {
                        request[0]
                            .split(|&byte| byte == b' ')
                            .map(<[u8]>::to_vec)
                            .collect()
                    } else {
                        request.to_vec()
                    },
                    order: self.binding_order,
                };
                if let Some(current) = bindings.iter_mut().find(|old| old.keys == binding.keys) {
                    *current = binding;
                } else {
                    bindings.push(binding);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn value(&self, name: &[u8]) -> Option<&[u8]> {
        let values = self.settings.get(name).or_else(|| {
            if syntax::column_assignment(name) {
                self.settings.get(&[name, b"-display"].concat())
            } else {
                None
            }
        })?;
        values.first().map(Vec::as_slice)
    }

    pub(crate) fn column(&self, view: &[u8], name: &[u8], property: &[u8]) -> Option<&[u8]> {
        let key = [view, b"-", name, b"-", property].concat();
        self.value(&key).or_else(|| {
            self.values(view).iter().find_map(|word| {
                let mut parts = word.splitn(2, |&byte| byte == b':');
                if parts.next()? != name {
                    return None;
                }
                parts
                    .next()
                    .unwrap_or_default()
                    .split(|&byte| byte == b',')
                    .enumerate()
                    .map(|(i, expr)| column_expression(i, expr))
                    .filter(|(key, _)| *key == property)
                    .map(|(_, value)| value)
                    .last()
            })
        })
    }

    pub(crate) fn enabled(&self, name: &[u8], default: bool) -> bool {
        self.value(name)
            .map_or(default, |value| matches!(value, b"yes" | b"true" | b"1"))
    }

    pub(crate) fn tab_size(&self) -> usize {
        self.value(b"tab-size")
            .and_then(|value| std::str::from_utf8(value).ok()?.parse().ok())
            .filter(|size| (1..=1024).contains(size))
            .unwrap_or(8)
    }

    pub(crate) fn values(&self, name: &[u8]) -> &[Vec<u8>] {
        self.settings.get(name).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn binding(&self, scope: &str, keys: &[KeyEvent]) -> (Option<&[Vec<u8>]>, bool) {
        let mut request = None;
        let mut prefix = false;
        for scope in [scope.as_bytes(), b"generic"] {
            for binding in self.bindings_for(scope) {
                if binding.keys == keys && request.is_none() {
                    request = Some(binding.request.as_slice());
                }
                prefix |= binding.keys.len() > keys.len() && binding.keys.starts_with(keys);
            }
        }
        (request, prefix)
    }

    pub(crate) fn bindings_for(&self, scope: &[u8]) -> &[Binding] {
        self.bindings.get(scope).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn style(&self, scope: &str, name: &[u8], text: &str) -> Style {
        let scoped = [scope.as_bytes(), b".", name].concat();
        let Some(values) = self
            .colors
            .get(&scoped)
            .or_else(|| self.colors.get(name))
            .or_else(|| {
                self.colors
                    .iter()
                    .filter(|(prefix, _)| text.as_bytes().starts_with(prefix))
                    .max_by_key(|(prefix, _)| prefix.len())
                    .map(|(_, values)| values)
            })
            .or_else(|| self.colors.get(b"default".as_slice()))
        else {
            return Style::default();
        };
        let mut style = Style::default();
        if let Some(color) = color(&values[0]) {
            style = style.fg(color);
        }
        if let Some(color) = color(&values[1]) {
            style = style.bg(color);
        }
        for attribute in &values[2..] {
            style = style.add_modifier(match attribute.as_slice() {
                b"blink" => Modifier::SLOW_BLINK,
                b"bold" => Modifier::BOLD,
                b"dim" => Modifier::DIM,
                b"reverse" | b"standout" => Modifier::REVERSED,
                b"underline" => Modifier::UNDERLINED,
                _ => Modifier::empty(),
            });
        }
        style
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        use io::Write;
        let mut out = io::BufWriter::new(fs::File::create(path)?);
        for (command, name, words) in self
            .settings
            .iter()
            .map(|(name, words)| ("set", name, words))
            .chain(
                self.colors
                    .iter()
                    .map(|(name, words)| ("color", name, words)),
            )
        {
            write!(out, "{command} ")?;
            write_word(&mut out, name)?;
            if command == "set" {
                write!(out, " =")?;
            }
            for word in words {
                write!(out, " ")?;
                if command == "set"
                    && matches!(name.as_slice(), b"split-view-width" | b"split-view-height")
                    && let Some(step) = std::str::from_utf8(word)
                        .ok()
                        .and_then(|word| word.parse::<f64>().ok())
                {
                    if step >= 1.0 {
                        write!(out, "{}", step as u64)?;
                    } else {
                        write!(out, "{:.0}%", step * 100.0)?;
                    }
                } else {
                    write_word(&mut out, word)?;
                }
            }
            writeln!(out)?;
        }
        for (_, spelling) in &self.generic_unbinds {
            write!(out, "bind generic ")?;
            write_word(&mut out, spelling)?;
            writeln!(out, " none")?;
        }
        for (scope, bindings) in &self.bindings {
            for binding in bindings {
                if scope == b"generic" && binding.request[0] == b"none" {
                    continue;
                }
                write!(out, "bind ")?;
                for word in [scope, &binding.spelling]
                    .into_iter()
                    .chain(&binding.request)
                {
                    write_word(&mut out, word)?;
                    write!(out, " ")?;
                }
                writeln!(out)?;
            }
        }
        out.flush()
    }
}

fn column_expression(index: usize, expr: &[u8]) -> (&[u8], &[u8]) {
    if let Some(eq) = expr.iter().position(|&byte| byte == b'=') {
        (&expr[..eq], &expr[eq + 1..])
    } else if index == 0 && !matches!(expr, b"graph" | b"refs" | b"local" | b"use-author") {
        (b"display", expr)
    } else {
        (expr, b"yes")
    }
}

fn normalize_option(name: &mut [u8]) {
    for byte in name {
        *byte = if *byte == b'_' {
            b'-'
        } else {
            byte.to_ascii_lowercase()
        };
    }
}

fn color(value: &[u8]) -> Option<Color> {
    Some(match value {
        b"default" => Color::Reset,
        b"black" => Color::Indexed(0),
        b"blue" => Color::Indexed(4),
        b"cyan" => Color::Indexed(6),
        b"green" => Color::Indexed(2),
        b"magenta" => Color::Indexed(5),
        b"red" => Color::Indexed(1),
        b"white" => Color::Indexed(7),
        b"yellow" => Color::Indexed(3),
        number => Color::Indexed(
            std::str::from_utf8(number.strip_prefix(b"color").unwrap_or(number))
                .ok()?
                .parse()
                .ok()?,
        ),
    })
}

fn write_word(out: &mut impl io::Write, word: &[u8]) -> io::Result<()> {
    if word.is_empty()
        || word
            .iter()
            .any(|b| b.is_ascii_whitespace() || b"'\x22#".contains(b))
    {
        out.write_all(b"\"")?;
        for &byte in word {
            if matches!(byte, b'\x22' | b'\\') {
                out.write_all(b"\\")?;
            }
            out.write_all(&[byte])?;
        }
        out.write_all(b"\"")
    } else {
        out.write_all(word)
    }
}

pub(crate) fn words(mut bytes: &[u8], comments: bool) -> io::Result<Words> {
    let mut result = Vec::new();
    while let Some(&first) = bytes.trim_ascii_start().first() {
        bytes = bytes.trim_ascii_start();
        if comments && first == b'#' {
            break;
        }
        let mut word = Vec::new();
        let mut quote = None;
        while let Some((&byte, rest)) = bytes.split_first() {
            if quote.is_none() && byte.is_ascii_whitespace() {
                break;
            }
            bytes = rest;
            match quote {
                Some(delimiter) if byte == delimiter => quote = None,
                Some(_) if byte == b'\\' && !rest.is_empty() => {
                    word.push(rest[0]);
                    bytes = &rest[1..];
                }
                None if matches!(byte, b'\'' | b'\x22') => quote = Some(byte),
                _ => word.push(byte),
            }
        }
        if quote.is_some() {
            return Err(io::Error::other("unclosed quote"));
        }
        result.push(word);
    }
    Ok(result)
}

pub(crate) fn parse_keys(bytes: &[u8]) -> io::Result<Vec<KeyEvent>> {
    let mut text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    let mut keys = Vec::new();
    while !text.is_empty() {
        let mut modifiers = KeyModifiers::NONE;
        let code = if let Some((name, rest)) =
            text.strip_prefix('<').and_then(|s| s.split_once('>'))
        {
            text = rest;
            let lower = name.to_ascii_lowercase();
            let mut name = lower.as_str();
            for (prefix, flag) in [
                ("ctrl-", KeyModifiers::CONTROL),
                ("c-", KeyModifiers::CONTROL),
                ("esc-", KeyModifiers::ALT),
                ("m-", KeyModifiers::ALT),
            ] {
                if let Some(rest) = name.strip_prefix(prefix) {
                    name = rest;
                    modifiers |= flag;
                }
            }
            match name {
                "enter" | "return" => KeyCode::Enter,
                "esc" | "escape" => KeyCode::Esc,
                "tab" => KeyCode::Tab,
                "backtab" | "shifttab" => KeyCode::BackTab,
                "backspace" | "back" => KeyCode::Backspace,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                "home" => KeyCode::Home,
                "end" => KeyCode::End,
                "pgdown" | "pagedown" => KeyCode::PageDown,
                "pgup" | "pageup" => KeyCode::PageUp,
                "del" | "delete" => KeyCode::Delete,
                "ins" | "insert" => KeyCode::Insert,
                "scrollback" | "sback" | "scrollfwd" | "sfwd" => {
                    modifiers |= KeyModifiers::SHIFT;
                    if matches!(name, "scrollback" | "sback") {
                        KeyCode::Up
                    } else {
                        KeyCode::Down
                    }
                }
                "space" => KeyCode::Char(' '),
                "hash" => KeyCode::Char('#'),
                "lt" | "lessthan" => KeyCode::Char('<'),
                "singlequote" => KeyCode::Char('\''),
                "doublequote" => KeyCode::Char('"'),
                name if name.chars().count() == 1 => KeyCode::Char(name.chars().next().unwrap()),
                name if name.starts_with('f') => {
                    KeyCode::F(name[1..].parse().map_err(io::Error::other)?)
                }
                _ => return Err(io::Error::other(format!("unknown key <{name}>"))),
            }
        } else {
            let ch = text.chars().next().unwrap();
            text = &text[ch.len_utf8()..];
            KeyCode::Char(ch)
        };
        keys.push(KeyEvent::new(code, modifiers));
    }
    Ok(keys)
}

pub(crate) fn expand(
    arg: &[u8],
    mut lookup: impl FnMut(&[u8]) -> Option<OsString>,
) -> io::Result<OsString> {
    let mut result = OsString::new();
    let mut bytes = arg;
    while let Some(i) = bytes.iter().position(|&b| b == b'%') {
        result.push(OsStr::from_bytes(&bytes[..i]));
        bytes = &bytes[i + 1..];
        match bytes {
            [b'%', rest @ ..] => {
                result.push("%");
                bytes = rest;
            }
            [b'(', rest @ ..] => {
                let end = rest
                    .iter()
                    .position(|&b| b == b')')
                    .ok_or_else(|| io::Error::other("unclosed command variable"))?;
                let value = lookup(&rest[..end])
                    .ok_or_else(|| io::Error::other("unknown command variable"))?;
                result.push(value);
                bytes = &rest[end + 1..];
            }
            _ => result.push("%"),
        }
    }
    result.push(OsStr::from_bytes(bytes));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_continues_lines_with_lf_or_crlf() {
        let lf = include_str!("../tigrc").replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        let origin = Path::new("<built-in>");
        let cwd = Path::new(".");
        let mut expected = Config::default();
        let mut windows = Config::default();
        assert!(!expected.read(lf.as_bytes(), origin, cwd, 0));
        assert!(!windows.read(crlf.as_bytes(), origin, cwd, 0));
        let colors = windows.values(b"git-colors");
        assert_eq!(colors, expected.values(b"git-colors"));
        assert_eq!(
            colors.first().map(Vec::as_slice),
            Some(&b"branch.current=main-head"[..])
        );
        assert_eq!(
            colors.last().map(Vec::as_slice),
            Some(&b"status.untracked=stat-untracked"[..])
        );
    }

    #[test]
    fn option_updates_preserve_argument_bytes_and_column_precedence() -> io::Result<()> {
        let mut config = Config::default();
        let mut set = |line: &[u8]| config.set_checked(&mut words(line, false).unwrap());
        set(b"set log-options = '--grep=\xff subject'").unwrap();
        set(b"set log-options += --minimal").unwrap();
        set(b"set mailmap = yes").unwrap();
        assert_eq!(
            set(b"set mailmap += no").unwrap_err(),
            "Option mailmap does not support +="
        );
        set(b"set main-view = author:full,width=5 commit-title:yes,graph,refs").unwrap();
        set(b"set main-view-commit-title-refs = yes").unwrap();
        set(b"set main-view-commit-title = yes,refs=no").unwrap();
        assert_eq!(
            config.values(b"log-options"),
            [b"--grep=\xff subject".to_vec(), b"--minimal".to_vec()]
        );
        assert!(config.enabled(b"mailmap", false));
        assert_eq!(
            config.column(b"main-view", b"commit-title", b"refs"),
            Some(b"no".as_slice())
        );
        assert_eq!(
            config.column(b"main-view", b"commit-title", b"graph"),
            Some(b"yes".as_slice())
        );
        assert!(config.set(&mut words(b"set main-view = commit-title:yes,refs", false)?));
        assert_eq!(
            config.column(b"main-view", b"commit-title", b"refs"),
            Some(b"yes".as_slice())
        );
        assert_eq!(config.column(b"main-view", b"author", b"width"), None);
        assert!(config.set(&mut words(b"set refs-view-id = no", false)?));
        assert_eq!(config.value(b"refs-view-id"), Some(b"no".as_slice()));
        assert!(config.set(&mut words(
            b"set grep-view = file-name:yes,width=5,maxwidth=10% text",
            false
        )?));
        assert_eq!(
            config.column(b"grep-view", b"file-name", b"width"),
            Some(b"5".as_slice())
        );
        assert_eq!(
            config.column(b"grep-view", b"file-name", b"maxwidth"),
            Some(b"10%".as_slice())
        );
        for (setting, delimiter) in [("utf-8", "⋯"), ("''", "~"), ("ab", "~"), ("_", "_")] {
            assert!(config.set(&mut words(
                format!("set truncation-delimiter = {setting}").as_bytes(),
                false
            )?));
            assert_eq!(
                config.value(b"truncation-delimiter"),
                Some(delimiter.as_bytes())
            );
        }
        assert_eq!(
            config
                .set_checked(&mut words(b"bind diff [ diff-context-down", false)?)
                .unwrap_err(),
            "diff-context-down has been replaced by `:toggle diff-context -1'"
        );
        let (request, _) = config.binding("diff", &parse_keys(b"[")?);
        assert_eq!(
            request.unwrap(),
            [
                b":toggle".to_vec(),
                b"diff-context".to_vec(),
                b"-1".to_vec()
            ]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn quotes_and_variable_expansion_preserve_argument_bytes() {
        let args = words(b"echo '' \"two words\" '%(file)' %%(file) # comment", true).unwrap();
        let expanded = args
            .iter()
            .map(|arg| {
                expand(arg, |name| {
                    (name == b"file").then(|| OsString::from_vec(b"-a \xff\n".to_vec()))
                })
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            expanded
                .iter()
                .map(|arg| arg.as_bytes())
                .collect::<Vec<_>>(),
            [
                b"echo".as_slice(),
                b"",
                b"two words",
                b"-a \xff\n",
                b"%(file)"
            ]
        );
    }
}
