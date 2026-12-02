// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(unix)]
use crate::git::trace::TraceCommand as _;
#[cfg(unix)]
use crate::platform::OsStringExt;
#[cfg(unix)]
use crate::{
    config::{home_path, Config},
    git::Context,
};
use ratatui::style::{Color, Modifier, Style};
use std::ops::Range;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(unix)]
pub(super) fn command(config: &Config, context: &Context, read_only: bool) -> Option<Command> {
    let (configured, args) = config.values(b"diff-highlight").split_first()?;
    let mut prefix = Vec::new();
    let program = match configured.as_slice() {
        b"" | b"false" | b"no" | b"0" => return None,
        b"true" | b"yes" | b"1" | b"diff-highlight" => match default_program(&context.cwd) {
            Some(path) if path.file_name() == Some(OsStr::new("diff-highlight.perl")) => {
                let mut include = OsString::from("-I");
                include.push(path.parent().unwrap());
                prefix.extend(["-MDiffHighlight".into(), include, path.into_os_string()]);
                "perl".into()
            }
            Some(path) => path.into_os_string(),
            None => "diff-highlight".into(),
        },
        path => OsString::from_vec(path.to_vec()),
    };
    let program = if program.as_encoded_bytes().contains(&b'/') {
        home_path(&program, &context.cwd).into_os_string()
    } else {
        program
    };
    let mut command = if read_only {
        context.sandboxed_command(program)
    } else {
        Command::new(program)
    };
    command
        .current_dir(&context.cwd)
        .env("GIT_CONFIG", "/dev/null")
        .args(prefix)
        .args(args.iter().cloned().map(OsString::from_vec));
    Some(command)
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(unix)]
fn default_program(cwd: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path)
        .map(|dir| cwd.join(dir))
        .collect();
    if let Some(program) = dirs
        .iter()
        .map(|dir| dir.join("diff-highlight"))
        .find(|path| executable(path))
    {
        return Some(program);
    }
    if let Ok(output) = Command::new("git")
        .arg("--exec-path")
        .current_dir(cwd)
        .traced_output()
        && output.status.success()
        && let Some(path) = output.stdout.strip_suffix(b"\n")
    {
        let path = PathBuf::from(OsString::from_vec(path.to_vec()));
        for base in ["..", "../.."] {
            for package in ["git-core", "git"] {
                dirs.push(
                    path.join(base)
                        .join("share")
                        .join(package)
                        .join("contrib/diff-highlight"),
                );
            }
        }
    }
    dirs.iter()
        .map(|dir| dir.join("diff-highlight"))
        .find(|path| executable(path))
        .or_else(|| {
            dirs.into_iter()
                .map(|dir| dir.join("diff-highlight.perl"))
                .find(|path| path.is_file())
        })
}

#[cfg(windows)]
pub(super) fn command(
    _: &crate::config::Config,
    _: &crate::git::Context,
    _: bool,
) -> Option<std::process::Command> {
    // Automatic filters are disabled until their entire process tree is isolated.
    None
}

pub(super) type Colors = Vec<(Range<usize>, Style)>;

#[derive(Default)]
pub(super) struct Output {
    style: Style,
    string: bool,
}

impl Output {
    pub(super) fn line(&mut self, line: &[u8]) -> (Vec<u8>, Colors) {
        let input = String::from_utf8_lossy(line);
        let mut chars = input.chars();
        let mut text = String::with_capacity(input.len());
        let mut colors = Vec::new();
        let mut start = 0;
        loop {
            let Some(ch) = chars.next() else { break };
            if self.string {
                if matches!(ch, '\x07' | '\u{9c}')
                    || ch == '\x1b' && chars.clone().next() == Some('\\')
                {
                    if ch == '\x1b' {
                        chars.next();
                    }
                    self.string = false;
                }
                continue;
            }
            let control = if ch == '\x1b' {
                match chars.next() {
                    Some('[') => '\u{9b}',
                    Some(']' | 'P' | 'X' | '^' | '_') => '\u{9d}',
                    Some(mut byte) => {
                        while (' '..='/').contains(&byte) {
                            let Some(next) = chars.next() else { break };
                            byte = next;
                        }
                        continue;
                    }
                    None => break,
                }
            } else {
                ch
            };
            match control {
                '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => self.string = true,
                '\u{9b}' => {
                    let mut params = String::new();
                    for byte in chars.by_ref() {
                        if ('@'..='~').contains(&byte) {
                            if byte == 'm'
                                && params.len() <= 64
                                && let Some(next) = sgr(self.style, &params)
                            {
                                if start < text.len() && self.style != Style::default() {
                                    colors.push((start..text.len(), self.style));
                                }
                                start = text.len();
                                self.style = next;
                            }
                            break;
                        }
                        if params.len() <= 64 {
                            params.push(byte);
                        }
                    }
                }
                ch if ch.is_control() && ch != '\t' => {}
                ch => text.push(ch),
            }
        }
        if start < text.len() && self.style != Style::default() {
            colors.push((start..text.len(), self.style));
        }
        (text.into_bytes(), colors)
    }
}

fn sgr(mut style: Style, params: &str) -> Option<Style> {
    let mut values = params.split(';').map(|value| {
        if value.is_empty() {
            Some(0)
        } else {
            value.parse::<u8>().ok()
        }
    });
    let basic = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::White,
    ];
    let bright = [
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::Gray,
    ];
    while let Some(value) = values.next() {
        style = match value? {
            0 => Style::default(),
            1 => style.add_modifier(Modifier::BOLD),
            2 => style.add_modifier(Modifier::DIM),
            4 => style.add_modifier(Modifier::UNDERLINED),
            7 => style.add_modifier(Modifier::REVERSED),
            22 => style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            24 => style.remove_modifier(Modifier::UNDERLINED),
            27 => style.remove_modifier(Modifier::REVERSED),
            n @ 30..=37 => style.fg(basic[(n - 30) as usize]),
            n @ 40..=47 => style.bg(basic[(n - 40) as usize]),
            n @ 90..=97 => style.fg(bright[(n - 90) as usize]),
            n @ 100..=107 => style.bg(bright[(n - 100) as usize]),
            n @ (38 | 48) => {
                let color = match values.next()?? {
                    5 => Color::Indexed(values.next()??),
                    2 => Color::Rgb(values.next()??, values.next()??, values.next()??),
                    _ => return None,
                };
                if n == 38 {
                    style.fg(color)
                } else {
                    style.bg(color)
                }
            }
            39 => style.fg(Color::Reset),
            49 => style.bg(Color::Reset),
            _ => return None,
        };
    }
    Some(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_sgr_styles_survive_terminal_sequences() {
        let mut output = Output::default();
        let (text, spans) = output.line(b"\x1b[31mred\x1b[2J\x1b]0;hidden");
        assert_eq!(text, b"red");
        assert_eq!(spans, vec![(0..3, Style::new().fg(Color::Red))]);
        let (text, spans) = output.line(b"title\x1b\\\x1b[48;5;52mcolor\x1b[m plain");
        assert_eq!(text, b"color plain");
        assert_eq!(
            spans,
            vec![(0..5, Style::new().fg(Color::Red).bg(Color::Indexed(52)))]
        );
    }
}
