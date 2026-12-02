// SPDX-License-Identifier: GPL-3.0-or-later
use std::{ffi::OsString, io};

pub(super) fn denied(reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("Windows Git read policy: {reason}"),
    )
}

pub(super) fn allowed_config(output: &[u8]) -> io::Result<()> {
    if output.is_empty() {
        return Err(denied("empty Git repository config"));
    }
    let records = output
        .strip_suffix(&[0])
        .ok_or_else(|| denied("unterminated Git configuration output"))?;
    for entry in records.split(|&byte| byte == 0) {
        let mut parts = entry.splitn(2, |&byte| byte == b'\n');
        let key = parts.next().unwrap();
        let value = parts.next().unwrap_or_default();
        let safe = match key {
            b"core.repositoryformatversion" | b"core.bare" => {
                if key == b"core.bare" {
                    value.eq_ignore_ascii_case(b"false")
                } else {
                    value == b"0"
                }
            }
            b"core.filemode"
            | b"core.symlinks"
            | b"core.ignorecase"
            | b"core.logallrefupdates"
            | b"core.quotepath"
            | b"core.autocrlf"
            | b"core.eol"
            | b"core.safecrlf"
            | b"core.editor"
            | b"user.name"
            | b"user.email" => true,
            key => {
                key.starts_with(b"tig.")
                    || key.starts_with(b"branch.")
                    || key.starts_with(b"remote.")
                        && (key.ends_with(b".url")
                            || key.ends_with(b".fetch")
                            || key.ends_with(b".pushurl"))
            }
        };
        if !safe {
            return Err(denied(format!(
                "unsupported configuration key {}",
                String::from_utf8_lossy(key)
            )));
        }
    }
    Ok(())
}

pub(super) fn validate(args: &[OsString]) -> io::Result<(&str, usize)> {
    let literal = usize::from(args.first().is_some_and(|arg| arg == "--literal-pathspecs"));
    let sub = if args.get(literal).is_some_and(|arg| arg == "-C") {
        literal + 2
    } else {
        literal
    };
    let verb = args.get(sub).and_then(|arg| arg.to_str()).unwrap_or("");
    let params = &args[sub.saturating_add(1).min(args.len())..];
    let approved = match verb {
        "config" => {
            matches!(params, [a,b] if a=="--null" && b=="--list")
                || matches!(params, [a,b] if a=="--get" && matches!(b.to_str(), Some("core.editor"|"core.worktree")))
                || matches!(params, [a,b,c] if a=="--type=bool" && b=="--get" && c=="core.quotePath")
        }
        "symbolic-ref" => {
            matches!(params.last(), Some(arg) if arg == "HEAD")
                && params[..params.len() - 1]
                    .iter()
                    .all(|arg| matches!(arg.to_str(), Some("-q" | "--quiet" | "--short")))
                && params.iter().any(|arg| arg == "-q" || arg == "--quiet")
        }
        "cat-file" => matches!(params.first(), Some(arg) if arg == "blob" || arg == "-p"),
        "rev-parse" | "log" | "show" | "diff" | "status" | "show-ref" | "describe" | "ls-files"
        | "ls-tree" => true,
        _ => false,
    };
    if !approved {
        return Err(denied(format!("unsupported command {verb:?}")));
    }
    let mut options = true;
    for arg in params {
        let Some(text) = arg.to_str().filter(|text| !text.contains('\0')) else {
            return Err(denied("invalid Unicode Git argument"));
        };
        if text == "--" {
            options = false;
        } else if options && text.starts_with('-') && !safe_option(verb, text) {
            return Err(denied(format!("unsupported {verb} option {text:?}")));
        }
        if text != "--" && !text.starts_with('-') {
            let path = if options {
                match text.split_once(':') {
                    Some((name, path))
                        if !name.is_empty() && name.len() != 1 && !path.is_empty() =>
                    {
                        path
                    }
                    Some(_) => {
                        return Err(denied(
                            "absolute paths and ambiguous object expressions are unsupported",
                        ))
                    }
                    None => text,
                }
            } else {
                text
            };
            if !relative_path(path) {
                return Err(denied(format!("invalid repository pathspec {text:?}")));
            }
        } else if !options && text != "--" && !relative_path(text) {
            return Err(denied(format!("invalid repository pathspec {text:?}")));
        }
    }
    Ok((verb, sub))
}

pub(super) fn relative_path(text: &str) -> bool {
    !text.is_empty()
        && !text.contains([':', '\0'])
        && !text.starts_with(['/', '\\'])
        && !text.split(['/', '\\']).any(|part| {
            if part == "." {
                return false;
            }
            let stem = part
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            part.ends_with([' ', '.'])
                || matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                || (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.get(3..).is_some_and(|suffix| {
                        matches!(
                            suffix,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    })
        })
}

fn safe_format(format: &str) -> bool {
    !format
        .split('%')
        .skip(1)
        .any(|field| field.trim_start_matches(['+', '-', ' ']).starts_with('G'))
}

fn safe_option(verb: &str, arg: &str) -> bool {
    if matches!(verb, "log" | "show" | "diff") {
        // Git's pretty %G fields can start a signature verifier.
        if let Some(format) = arg.strip_prefix("--format=") {
            return safe_format(format);
        }
        if let Some(format) = arg.strip_prefix("--pretty=") {
            return matches!(
                format,
                "oneline" | "short" | "medium" | "full" | "fuller" | "reference" | "raw"
            ) || format
                .strip_prefix("format:")
                .or_else(|| format.strip_prefix("tformat:"))
                .is_some_and(safe_format);
        }
    }
    let exact = match verb {
        "rev-parse" => &[
            "--is-bare-repository",
            "--is-inside-work-tree",
            "--absolute-git-dir",
            "--show-toplevel",
            "--path-format=absolute",
            "--git-path",
            "--verify",
            "--no-revs",
            "--no-flags",
            "--end-of-options",
            "--symbolic-full-name",
            "--abbrev-ref",
            "--show-cdup",
            "--show-prefix",
            "--git-dir",
        ][..],
        "status" => &[
            "--porcelain=v2",
            "--porcelain",
            "-z",
            "--branch",
            "--ahead-behind",
            "--renames",
            "--untracked-files=no",
            "--untracked-files=normal",
            "--untracked-files=all",
        ],
        "show-ref" => &["--head", "--dereference"],
        "describe" => &[
            "--tags",
            "--exact-match",
            "--long",
            "--always",
            "--end-of-options",
        ],
        "ls-files" => &["--unmerged", "-z"],
        "ls-tree" => &["-z", "-l", "-r", "--end-of-options"],
        "config" => &["--null", "--list", "--get", "--type=bool"],
        "symbolic-ref" => &["-q", "--quiet", "--short"],
        "cat-file" => &["-p", "--end-of-options"],
        _ => &[
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-show-signature",
            "--no-notes",
            "--root",
            "--patch-with-stat",
            "--stat",
            "--cached",
            "-C",
            "--reverse",
            "--parents",
            "--topo-order",
            "--date-order",
            "--author-date-order",
            "--boundary",
            "--first-parent",
            "--follow",
            "--no-merges",
            "--all",
            "--branches",
            "--remotes",
            "--tags",
            "--end-of-options",
            "--use-mailmap",
            "--no-use-mailmap",
            "--decorate",
            "--no-decorate",
            "--simplify-by-decoration",
            "--name-only",
            "--name-status",
            "--cc",
            "-z",
            "-p",
        ],
    };
    exact.contains(&arg)
        || matches!(verb, "log" | "show" | "diff")
            && ([
                "--decorate=",
                "--decorate-refs=",
                "--stat=",
                "--skip=",
                "--max-count=",
                "--diff-filter=",
                "--author=",
                "--grep=",
            ]
            .iter()
            .any(|prefix| arg.starts_with(prefix))
                || ["-U", "-n", "-"].iter().any(|prefix| {
                    arg.strip_prefix(prefix)
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admits_builtins_and_refuses_helper_and_write_options() {
        let check =
            |args: &[&str]| validate(&args.iter().map(OsString::from).collect::<Vec<_>>()).is_ok();
        assert!(check(&["log", "--format=%H", "HEAD", "--", "文件.txt"]));
        assert!(check(&["status", "--porcelain=v2", "--"]));
        assert!(!check(&["diff", "--", r"\server\share\file"]));
        assert!(!check(&["diff", "--", r"C:\file"]));
        assert!(!check(&["diff", "--", r"dir\..\file"]));
        for args in [
            &["log", "--ext-diff"][..],
            &["log", "--output=outside"][..],
            &["log", "--stdin"][..],
            &["log", "--format=%H %G?"][..],
            &["log", "--format=%+G?"][..],
            &["show", "--pretty=tformat:% G?"][..],
            &["show", "--pretty=format:%GG"][..],
            &["diff", "--", "NUL.txt"][..],
            &["diff", "--no-index", "one", "two"][..],
            &["status", "--", "../other"][..],
            &["config", "--list", "--file=other"][..],
            &["reset", "--hard"][..],
        ] {
            assert!(!check(args), "{args:?}");
        }
        assert!(allowed_config(b"core.repositoryformatversion\n0\0core.bare\nfalse\0").is_ok());
        for config in [
            b"filter.x.clean\nhelper\0".as_slice(),
            b"include.path\nother\0",
            b"core.fsmonitor\nhelper\0",
            b"diff.external\nhelper\0",
            b"remote.origin.promisor\ntrue\0",
        ] {
            assert!(allowed_config(config).is_err(), "{config:?}");
        }
    }
}
