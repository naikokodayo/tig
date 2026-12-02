// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ),
    all(windows, any(target_arch = "x86_64", target_arch = "aarch64"))
)))]
compile_error!("tig requires Apple Silicon macOS or 64-bit Arm/x86 Linux or Windows");

mod cli;
mod config;
mod git;
mod graph;
mod platform;
mod terminal;

use std::{
    io::{self, IsTerminal, Write},
    process::ExitCode,
};

fn run(args: impl Iterator<Item = std::ffi::OsString>, pick: bool) -> io::Result<bool> {
    let mut launch = cli::parse(
        args,
        io::stdin().is_terminal()
            || (!pick && std::env::var_os("TIG_SCRIPT").is_some_and(|path| path.is_empty())),
    )
    .map_err(io::Error::other)?;
    launch.pick = pick;
    let context = launch.context(&std::env::current_dir()?)?;
    let info = match launch.view {
        cli::View::Help => format!(
            "tig {}\n\nUsage: tig [options] [revs] [--] [paths]\n       tig show [options] [revs] [--] [paths]\n       tig < [git command output]\n\nOptions: +<number>, -C <path>, -h/--help, -v/--version",
            env!("CARGO_PKG_VERSION")
        ),
        cli::View::Version => format!("tig version {}", env!("CARGO_PKG_VERSION")),
        _ => {
            git::trace::configure(&context.cwd);
            if let Some(oid) = terminal::run(launch, context)? {
                writeln!(io::stdout().lock(), "{oid}")?;
                return Ok(true);
            }
            if pick {
                writeln!(io::stderr().lock())?;
            }
            return Ok(!pick);
        }
    };
    if pick {
        writeln!(io::stderr().lock(), "{info}\n")?;
    } else {
        writeln!(io::stdout().lock(), "{info}")?;
    }
    Ok(!pick)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    #[cfg(windows)]
    if args
        .next_if(|arg| arg == platform::windows::git::LAUNCH)
        .is_some()
    {
        return match platform::windows::git::run(&args.collect::<Vec<_>>()) {
            Ok(status) => ExitCode::from(
                status
                    .code()
                    .and_then(|code| u8::try_from(code).ok())
                    .unwrap_or(1),
            ),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && error.to_string() == "not a git repository" =>
            {
                eprintln!("fatal: not a git repository (or any of the parent directories): .git");
                ExitCode::from(128)
            }
            Err(error) => {
                eprintln!("tig: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let pick =
        env!("CARGO_BIN_NAME") == "tig-pick" || args.next_if(|arg| arg == "--tig-pick").is_some();
    match run(args, pick) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        #[cfg(windows)]
        Err(error) if error.kind() == io::ErrorKind::Interrupted => ExitCode::from(130),
        Err(error) => {
            eprintln!("tig: {error}");
            ExitCode::FAILURE
        }
    }
}
