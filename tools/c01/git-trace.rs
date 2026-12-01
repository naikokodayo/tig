// SPDX-License-Identifier: GPL-2.0-or-later
//! Fixture-only Git proxy. Record byte-exact argv, cwd and selected environment, then exec Git.
use std::{
    env,
    ffi::OsStr,
    fmt::Write as _,
    fs::OpenOptions,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::PathBuf,
    process::{Command, ExitCode},
};

fn hex(value: &OsStr) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn trace() -> io::Result<()> {
    let log = env::var_os("TIG_C01_TRACE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("TIG_C01_TRACE must be an absolute fixture path"))?;
    let argv: Vec<_> = env::args_os().skip(1).collect();
    let mut row = format!(
        "pid={}\tcwd={}",
        std::process::id(),
        hex(env::current_dir()?.as_os_str())
    );
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_LITERAL_PATHSPECS",
    ] {
        if let Some(value) = env::var_os(name) {
            write!(row, "\t{name}={}", hex(&value)).unwrap();
        }
    }
    for arg in &argv {
        write!(row, "\targ={}", hex(arg)).unwrap();
    }
    row.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?
        .write_all(row.as_bytes())?;
    Err(Command::new("/usr/bin/git").args(argv).exec())
}

fn main() -> ExitCode {
    if let Err(error) = trace() {
        eprintln!("c01 git trace: {error}");
    }
    ExitCode::FAILURE
}
