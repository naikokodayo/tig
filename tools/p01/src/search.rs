// SPDX-License-Identifier: GPL-2.0-or-later
use super::{sized_pty, spawn_session, termios, tty_restored};
use std::{
    fs::{self, File},
    io,
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    process::Command,
    time::Duration,
};

const SEARCH: &[&str] = &[
    "main-search-author.screen",
    "main-search-author-empty.screen",
    "main-search-author-find-next.screen",
    "main-search-title.screen",
    "main-search-title-no-match.screen",
    "main-search-refs.screen",
    "main-search-time.screen",
    "main-search-smart-case.screen",
];

fn require(ok: bool, message: impl FnOnce() -> String) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(message()))
    }
}

fn replay(
    binary: &Path,
    fixture: &Path,
    case: &Path,
    rows: u16,
    screens: &[&str],
) -> io::Result<()> {
    let label = case.display();
    fs::create_dir_all(case)?;
    let repo = case.join("work-dir");
    let copy = Command::new("/bin/cp")
        .arg("-R")
        .arg(fixture.join("work-dir"))
        .arg(&repo)
        .status()?;
    require(copy.success(), || {
        format!("{label}: copying frozen repository failed")
    })?;
    fs::copy(fixture.join(".gitconfig"), case.join(".gitconfig"))?;
    if rows == 3 {
        for name in [".tigrc", ".tig_history"] {
            fs::copy(fixture.join(name), case.join(name))?;
        }
    }

    let steps = fs::read_to_string(fixture.join("steps"))?;
    let mut rewritten = String::new();
    let mut remaining = screens.to_vec();
    for line in steps.split_inclusive('\n') {
        if let Some(path) = line
            .strip_suffix('\n')
            .and_then(|line| line.strip_prefix(":save-display "))
        {
            let name = Path::new(path).file_name().and_then(|name| name.to_str());
            require(Path::new(path).is_absolute() && name.is_some(), || {
                format!("{label}: unexpected save-display path {path:?}")
            })?;
            let index = remaining
                .iter()
                .position(|screen| Some(*screen) == name)
                .ok_or_else(|| {
                    io::Error::other(format!("{label}: unexpected save-display path {path:?}"))
                })?;
            rewritten.push_str(&format!(
                ":save-display {}\n",
                case.join(remaining.remove(index)).display()
            ));
        } else {
            rewritten.push_str(line);
        }
    }
    require(remaining.is_empty(), || {
        format!("{label}: missing save-display steps for {remaining:?}")
    })?;
    fs::write(case.join("steps"), rewritten)?;

    let (master, slave) = sized_pty(rows, 80)?;
    let before = termios(&slave)?;
    let (control, peer) = UnixStream::pair()?;
    control.set_nonblocking(true)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--supervise")
        .arg(peer.as_raw_fd().to_string())
        .arg("--redirect")
        .arg(case.join("stdout"))
        .arg(binary)
        .current_dir(&repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", case)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("TIGRC_SYSTEM", "")
        .env("TIG_NO_DISPLAY", "")
        .env("TIG_SCRIPT", case.join("steps"))
        .env("LC_ALL", "en_US.UTF-8")
        .env("TZ", "UTC")
        .env("TERM", "dumb")
        .env("LINES", rows.to_string())
        .env("COLUMNS", "80")
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(File::create(case.join("stderr"))?);
    let (mut session, _) =
        spawn_session(cmd, master, control, peer, Duration::from_secs(10), false)?;
    let exit = session.finish(false)?;
    let restored = tty_restored(&before, &termios(&slave)?);
    fs::write(case.join("tty.bin"), &session.transcript)?;
    fs::write(case.join("termios.txt"), format!("restored={restored}\n"))?;
    require(
        exit.is_some_and(|status| status.success()) && restored && session.transcript.is_empty(),
        || {
            format!(
                "{label}: exit {exit:?}, tty restored {restored}, tty bytes {}",
                session.transcript.len()
            )
        },
    )?;
    session.control.shutdown(Shutdown::Write)?;
    require(session.child.wait()?.success(), || {
        format!("{label}: supervisor failed")
    })?;

    for name in ["stdout", "stderr", ".tig_history"] {
        let expected = if name == "stderr" && rows == 3 {
            fixture.join("expected/stderr")
        } else {
            fixture.join(name)
        };
        require(fs::read(case.join(name))? == fs::read(expected)?, || {
            format!("{label}: {name} differs")
        })?;
    }
    for name in screens {
        let actual = case.join(name);
        let expected = fixture.join("expected").join(name);
        require(actual.is_file() && expected.is_file(), || {
            format!("{label}: missing screen or expectation {name}")
        })?;
        let diff = Command::new("/usr/bin/git")
            .args(["diff", "--no-index", "-w", "--"])
            .arg(expected)
            .arg(actual)
            .env_clear()
            .env("HOME", case)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()?;
        fs::write(case.join(format!("{name}.diff")), &diff.stdout)?;
        require(diff.status.success(), || {
            format!("{label}: {name} differs, see evidence")
        })?;
    }
    Ok(())
}

pub(super) fn run(c: &Path, rust: &Path, frozen_main: &Path, root: &Path) -> io::Result<()> {
    let c = c.canonicalize()?;
    let rust = rust.canonicalize()?;
    let frozen_main = frozen_main.canonicalize()?;
    fs::create_dir(root)?;
    let root = root.canonicalize()?;
    require(
        root.to_str()
            .is_some_and(|path| !path.chars().any(char::is_whitespace)),
        || "evidence path needs UTF-8 and no whitespace for frozen save-display syntax".into(),
    )?;
    for (name, rows, screens) in [
        ("search-preload-test", 3, &["main.screen"][..]),
        ("search-test", 16, SEARCH),
    ] {
        let fixture = frozen_main.join(name);
        let mut original_assertions = String::new();
        for screen in screens {
            original_assertions.push_str(&format!("  [OK] {screen} assertion\n"));
        }
        if rows == 3 {
            original_assertions.push_str("  [OK] stderr assertion\n");
        }
        require(
            fs::read_to_string(fixture.join(".test-result"))? == original_assertions
                && fs::read_to_string(fixture.join(".k02-exit"))?.trim() == "0",
            || format!("{name}: frozen C assertion records incomplete or unsuccessful"),
        )?;
        for (side, binary) in [("c", &c), ("rust", &rust)] {
            replay(binary, &fixture, &root.join(side).join(name), rows, screens)?;
            println!(
                "{side} {name}: {} frozen expectations matched in supplemental PTY replay",
                if rows == 3 { 2 } else { 8 }
            );
        }
    }
    Ok(())
}
