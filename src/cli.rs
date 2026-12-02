// SPDX-License-Identifier: GPL-2.0-or-later
use crate::git::Context;
use crate::platform::OsStrExt;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    Main,
    Pager,
    Diff,
    Status,
    Blame,
    Grep,
    Log,
    Reflog,
    Stash,
    Refs,
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StdinRoute {
    None,
    Pager,
    Raw,
    Git,
    Diff,
    Ignored,
}

pub type CliError = std::convert::Infallible;

#[derive(Debug, Eq, PartialEq)]
pub struct Launch {
    pub view: View,
    pub pick: bool,
    pub args: Vec<OsString>,
    pub directories: Vec<PathBuf>,
    pub stdin: StdinRoute,
    pub initial_line: Option<usize>,
}

impl Launch {
    pub fn context(&self, cwd: &Path) -> io::Result<Context> {
        let mut cwd = cwd.to_path_buf();
        for directory in &self.directories {
            let resolved = if directory.as_os_str().is_empty() {
                Err(io::ErrorKind::NotFound.into())
            } else {
                cwd.join(directory).canonicalize().and_then(|path| {
                    if path.is_dir() {
                        Ok(path)
                    } else {
                        Err(io::ErrorKind::NotADirectory.into())
                    }
                })
            };
            cwd = resolved.map_err(|error| {
                if self.pick {
                    io::Error::other(format!(
                        "Failed to change directory to {}",
                        directory.display()
                    ))
                } else {
                    error
                }
            })?;
        }
        if matches!(self.view, View::Help | View::Version) {
            return Ok(Context::new(cwd));
        }
        Context::from_invocation(cwd, std::env::var_os("GIT_PREFIX").as_deref())
    }
}

/// Parse argv after the executable name. Git arguments retain their original order and bytes.
pub fn parse(
    args: impl IntoIterator<Item = OsString>,
    stdin_is_tty: bool,
) -> Result<Launch, CliError> {
    let mut args = args.into_iter().peekable();
    let mut launch = Launch {
        view: if stdin_is_tty {
            View::Main
        } else {
            View::Pager
        },
        pick: false,
        args: Vec::new(),
        directories: Vec::new(),
        stdin: StdinRoute::None,
        initial_line: None,
    };
    while args.peek().is_some_and(|arg| arg == "-C") {
        let option = args.next().unwrap();
        match args.peek() {
            Some(dir) if !dir.as_bytes().starts_with(b"-") => {
                launch.directories.push(args.next().unwrap().into());
            }
            _ => {
                launch.args.push(option);
                break;
            }
        }
    }
    if launch.args.is_empty()
        && let Some(view) = args.peek().and_then(|arg| {
            Some(match arg.as_bytes() {
                b"show" => View::Diff,
                b"status" => View::Status,
                b"blame" => View::Blame,
                b"grep" => View::Grep,
                b"log" => View::Log,
                b"reflog" => View::Reflog,
                b"stash" => View::Stash,
                b"refs" => View::Refs,
                _ => return None,
            })
        })
    {
        args.next();
        launch.view = view;
    }

    let mut forward = false;
    let mut raw = false;
    while let Some(arg) = args.next() {
        match arg.as_bytes() {
            b"--" => {
                launch.args.push(arg);
                launch.args.extend(args);
                break;
            }
            b"-v" | b"--version" => {
                launch.view = View::Version;
                return Ok(launch);
            }
            b"-h" | b"--help" => {
                launch.view = View::Help;
                return Ok(launch);
            }
            b"--stdin" => forward = true,
            b"--pretty=raw" => raw = true,
            [b'+', digits @ ..] if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => {
                let line = digits.iter().fold(0usize, |n, digit| {
                    n.saturating_mul(10)
                        .saturating_add(usize::from(*digit - b'0'))
                });
                launch.initial_line = Some(line.saturating_sub(1));
                continue;
            }
            _ => {}
        }
        launch.args.push(arg);
    }
    if !stdin_is_tty {
        launch.stdin = match launch.view {
            View::Pager | View::Diff if forward => StdinRoute::Git,
            View::Pager if raw => StdinRoute::Raw,
            View::Pager => StdinRoute::Pager,
            View::Diff => StdinRoute::Diff,
            _ => StdinRoute::Ignored,
        };
        if matches!(launch.stdin, StdinRoute::Raw | StdinRoute::Git) && launch.view == View::Pager {
            launch.view = View::Main;
        }
    }
    Ok(launch)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;

    fn launch(args: &[&str], tty: bool) -> Launch {
        parse(args.iter().map(OsString::from), tty).unwrap()
    }

    #[test]
    fn pipe_routes_match_open_pager_mode() {
        for (args, view, route) in [
            (&[][..], View::Pager, StdinRoute::Pager),
            (&["--pretty=raw"], View::Main, StdinRoute::Raw),
            (&["--pretty=raw", "--stdin"], View::Main, StdinRoute::Git),
            (&["show"], View::Diff, StdinRoute::Diff),
            (&["show", "--stdin"], View::Diff, StdinRoute::Git),
            (&["log", "--stdin"], View::Log, StdinRoute::Ignored),
            (&["--", "--stdin"], View::Pager, StdinRoute::Pager),
        ] {
            let result = launch(args, false);
            assert_eq!((result.view, result.stdin), (view, route));
        }
        assert_eq!(launch(&["--stdin"], true).stdin, StdinRoute::None);
    }

    #[cfg(unix)]
    #[test]
    fn options_leave_git_arguments_byte_exact() {
        let path = OsString::from_vec(b"-path\xFF\n".to_vec());
        let result = parse(
            [
                "-C", "base", "-C", "nested", "show", "+0", "+8", "HEAD", "--", "--help",
            ]
            .map(OsString::from)
            .into_iter()
            .chain([path.clone()]),
            true,
        )
        .unwrap();
        assert_eq!(result.view, View::Diff);
        assert_eq!(result.initial_line, Some(7));
        assert_eq!(
            result.directories,
            [PathBuf::from("base"), PathBuf::from("nested")]
        );
        assert_eq!(
            result.args,
            [OsString::from("HEAD"), "--".into(), "--help".into(), path]
        );
        assert_eq!(launch(&["-C", "-v"], true).view, View::Version);
        assert_eq!(launch(&["show", "-h"], true).view, View::Help);
    }
}
