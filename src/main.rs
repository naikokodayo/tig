// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("tig requires Apple Silicon macOS");

mod cli;
mod config;
mod git;
mod graph;
mod terminal;

use std::{
    io::{self, IsTerminal},
    process::ExitCode,
};

fn run() -> io::Result<()> {
    let launch = cli::parse(
        std::env::args_os().skip(1),
        io::stdin().is_terminal()
            || std::env::var_os("TIG_SCRIPT").is_some_and(|path| path.is_empty()),
    )
    .map_err(io::Error::other)?;
    let context = launch.context(&std::env::current_dir()?)?;
    match launch.view {
        cli::View::Help => {
            println!(
                "tig {}\n\nUsage: tig [options] [revs] [--] [paths]\n       tig show [options] [revs] [--] [paths]\n       tig < [git command output]\n\nOptions: +<number>, -C <path>, -h/--help, -v/--version",
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        cli::View::Version => {
            println!("tig version {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            git::trace::configure(&context.cwd);
            terminal::run(launch, context)
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tig: {error}");
            ExitCode::FAILURE
        }
    }
}
